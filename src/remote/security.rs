//! Storage primitives for remote connection profiles and SSH server trust.

use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[cfg(unix)]
pub(super) fn validate_private(metadata: &fs::Metadata, directory: bool) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    if metadata.uid() != unsafe { geteuid() }
        || metadata.mode() & 0o077 != 0
        || if directory {
            !metadata.is_dir()
        } else {
            !metadata.is_file()
        }
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Remote security storage must be private and owned by the current user",
        ));
    }
    Ok(())
}

pub(super) fn open_directory(path: &Path) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, open};
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let directory = File::from(fd);
    validate_private(&directory.metadata()?, true)?;
    Ok(directory)
}

fn private_open(directory: &File, name: &std::ffi::OsStr, create: bool) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, openat};
    let mut flags = OFlags::NOFOLLOW | OFlags::CLOEXEC;
    flags |= if create {
        OFlags::RDWR | OFlags::CREATE
    } else {
        OFlags::RDONLY
    };
    let fd = openat(directory, name, flags, Mode::RUSR | Mode::WUSR)?;
    let file = File::from(fd);
    validate_private(&file.metadata()?, false)?;
    Ok(file)
}

fn atomic_write(directory: &File, name: &std::ffi::OsStr, bytes: &[u8]) -> io::Result<()> {
    use rustix::fs::{AtFlags, Mode, OFlags, openat, renameat, unlinkat};
    let mut random = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let staging = format!(".eg-security-{suffix}");
    let fd = openat(
        directory,
        staging.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?;
    let mut file = File::from(fd);
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        renameat(directory, staging.as_str(), directory, name)?;
        directory.sync_all()
    })();
    if result.is_err() {
        let _ = unlinkat(directory, staging.as_str(), AtFlags::empty());
    }
    result
}

struct StorageGuard {
    directory: File,
    _lock: File,
}

/// Connection metadata. Secrets belong in the operating system credential store.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ConnectionProfile {
    pub id: String,
    pub revision: u64,
    pub label: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub authentication: Authentication,
    pub initial_directory: Option<Vec<u8>>,
    pub credential_reference: Option<String>,
    #[serde(default)]
    pub credential_host_key: Option<String>,
}

impl ConnectionProfile {
    /// Return the credential reference only for the host key it was saved for.
    pub fn credential_for_host_key(&self, verified_key: &str) -> Option<&str> {
        (self.credential_host_key.as_deref() == Some(verified_key))
            .then_some(self.credential_reference.as_deref())
            .flatten()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum Authentication {
    Agent { identity: Option<String> },
    KeyFile { path: PathBuf },
    Password,
    KeyboardInteractive,
}

#[derive(Default, Deserialize, Serialize)]
struct ProfileFile {
    version: u32,
    profiles: Vec<ConnectionProfile>,
    #[serde(default)]
    retired_ids: Vec<String>,
    #[serde(default)]
    pending_credentials: Vec<String>,
}

/// Serializes read-modify-write operations across application processes.
pub struct ProfileStore {
    directory: PathBuf,
}

impl ProfileStore {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    pub fn list(&self) -> io::Result<Vec<ConnectionProfile>> {
        let guard = self.lock()?;
        Ok(self.read(&guard.directory)?.profiles)
    }

    /// References requiring manual inspection after an interrupted save.
    pub fn pending_credentials(&self) -> io::Result<Vec<String>> {
        let guard = self.lock()?;
        Ok(self.read(&guard.directory)?.pending_credentials)
    }

    /// Load a credential only while the saved profile still matches the captured endpoint.
    pub fn load_credential(
        &self,
        expected: &ConnectionProfile,
        host_key: &str,
        credentials: &impl CredentialStore,
    ) -> io::Result<Option<Vec<u8>>> {
        let guard = self.lock()?;
        let file = self.read(&guard.directory)?;
        let current = file
            .profiles
            .iter()
            .find(|profile| profile.id == expected.id)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "Connection profile not found")
            })?;
        if current.revision != expected.revision
            || current.host != expected.host
            || current.port != expected.port
            || current.username != expected.username
            || current.authentication != expected.authentication
            || current.credential_reference != expected.credential_reference
            || current.credential_host_key != expected.credential_host_key
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Connection profile changed during authentication",
            ));
        }
        match current.credential_for_host_key(host_key) {
            Some(reference) => credentials.load(reference),
            None => Ok(None),
        }
    }

    /// Save under a fresh reference, recording it before the Keychain write.
    pub fn save_credential(
        &self,
        expected: &ConnectionProfile,
        host_key: String,
        secret: &[u8],
        credentials: &impl CredentialStore,
    ) -> io::Result<()> {
        self.write_credential(expected, host_key, secret, credentials, false)
            .map(|_| ())
    }

    /// Replace a saved credential after confirming the profile has not changed.
    /// A returned reference identifies an old item that still needs cleanup.
    pub fn replace_credential(
        &self,
        expected: &ConnectionProfile,
        host_key: String,
        secret: &[u8],
        credentials: &impl CredentialStore,
    ) -> io::Result<Option<String>> {
        self.write_credential(expected, host_key, secret, credentials, true)
    }

    fn write_credential(
        &self,
        expected: &ConnectionProfile,
        host_key: String,
        secret: &[u8],
        credentials: &impl CredentialStore,
        replacing: bool,
    ) -> io::Result<Option<String>> {
        if host_key.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Credential reference and host key are required",
            ));
        }
        let guard = self.lock()?;
        let mut file = self.read(&guard.directory)?;
        let mut random = [0u8; 32];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        let reference: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let profile = file
            .profiles
            .iter()
            .find(|profile| profile.id == expected.id)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "Connection profile not found")
            })?;
        if profile.revision != expected.revision
            || profile.host != expected.host
            || profile.port != expected.port
            || profile.username != expected.username
            || profile.authentication != expected.authentication
            || profile.credential_reference != expected.credential_reference
            || profile.credential_host_key != expected.credential_host_key
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Connection profile changed during authentication",
            ));
        }
        if (!replacing && profile.credential_reference.is_some())
            || (replacing && profile.credential_reference.is_none())
            || file.pending_credentials.contains(&reference)
            || file
                .profiles
                .iter()
                .any(|profile| profile.credential_reference.as_ref() == Some(&reference))
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Credential reference is already in use",
            ));
        }
        let old_reference = profile.credential_reference.clone();
        file.pending_credentials.push(reference.clone());
        self.write(&guard.directory, &file)?;
        credentials.save(&reference, secret)?;
        let profile = file
            .profiles
            .iter_mut()
            .find(|profile| profile.id == expected.id)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "Connection profile not found")
            })?;
        profile.credential_reference = Some(reference.clone());
        profile.credential_host_key = Some(host_key);
        file.pending_credentials
            .retain(|pending| pending != &reference);
        if let Some(old) = &old_reference {
            file.pending_credentials.push(old.clone());
        }
        self.write(&guard.directory, &file)?;
        if let Some(old) = old_reference {
            if credentials.delete(&old).is_err() {
                return Ok(Some(old));
            }
            file.pending_credentials.retain(|pending| pending != &old);
            if self.write(&guard.directory, &file).is_err() {
                return Ok(Some(old));
            }
        }
        Ok(None)
    }

    /// Acknowledge a manually reconciled interrupted save without deleting an item.
    pub fn acknowledge_pending_credential(&self, reference: &str) -> io::Result<()> {
        let guard = self.lock()?;
        let mut file = self.read(&guard.directory)?;
        let Some(index) = file
            .pending_credentials
            .iter()
            .position(|item| item == reference)
        else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Pending credential not found",
            ));
        };
        if file
            .profiles
            .iter()
            .any(|profile| profile.credential_reference.as_deref() == Some(reference))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Credential is in use",
            ));
        }
        file.pending_credentials.remove(index);
        self.write(&guard.directory, &file)
    }

    /// Delete the credential first, retaining its reference if deletion fails.
    pub fn forget_credential(
        &self,
        id: &str,
        credentials: &impl CredentialStore,
    ) -> io::Result<()> {
        let guard = self.lock()?;
        let mut file = self.read(&guard.directory)?;
        let profile = file
            .profiles
            .iter_mut()
            .find(|profile| profile.id == id)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "Connection profile not found")
            })?;
        if let Some(reference) = &profile.credential_reference {
            credentials.delete(reference)?;
            profile.credential_reference = None;
            profile.credential_host_key = None;
            self.write(&guard.directory, &file)?;
        }
        Ok(())
    }

    /// Update an authenticated endpoint without transferring its previous password.
    /// The caller must clean up the retired credential after the write commits.
    pub fn edit_endpoint(
        &self,
        expected: &ConnectionProfile,
        host: String,
        port: u16,
        username: String,
        authentication: Authentication,
    ) -> io::Result<ConnectionProfile> {
        if host.is_empty() || username.is_empty() || port == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid connection profile",
            ));
        }
        let guard = self.lock()?;
        let mut file = self.read(&guard.directory)?;
        let current = file
            .profiles
            .iter_mut()
            .find(|item| **item == *expected)
            .ok_or_else(|| {
                io::Error::other("Saved connection changed. Reopen the connection dialog.")
            })?;
        current.revision = current
            .revision
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Connection revision exhausted"))?;
        if current.label == current.host {
            current.label.clone_from(&host);
        }
        current.host = host;
        current.port = port;
        current.username = username;
        current.authentication = authentication;
        if let Some(reference) = current.credential_reference.take() {
            file.pending_credentials.push(reference);
        }
        current.credential_host_key = None;
        let updated = current.clone();
        self.write(&guard.directory, &file)?;
        Ok(updated)
    }

    pub fn put(&self, profile: ConnectionProfile) -> io::Result<()> {
        if profile.id.is_empty()
            || profile.host.is_empty()
            || profile.username.is_empty()
            || profile.port == 0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid connection profile",
            ));
        }
        if profile.credential_reference.is_some() != profile.credential_host_key.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "A saved credential requires its verified host key",
            ));
        }
        let guard = self.lock()?;
        let mut file = self.read(&guard.directory)?;
        if let Some(existing) = file.profiles.iter_mut().find(|item| item.id == profile.id) {
            if profile.revision < existing.revision {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Connection profile revision cannot decrease",
                ));
            }
            if existing.credential_reference != profile.credential_reference {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Delete the saved credential before changing its reference",
                ));
            }
            if existing.credential_reference.is_some()
                && existing.credential_host_key != profile.credential_host_key
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Delete the saved credential before changing its host key",
                ));
            }
            let endpoint_changed = existing.host != profile.host
                || existing.port != profile.port
                || existing.username != profile.username
                || existing.authentication != profile.authentication;
            if endpoint_changed
                && (profile.revision <= existing.revision
                    || profile.credential_reference.is_some()
                    || existing.credential_reference.is_some())
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Endpoint changes require a new revision and cleared credential",
                ));
            }
            *existing = profile;
        } else {
            if file.retired_ids.iter().any(|id| id == &profile.id) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "A deleted connection profile ID cannot be reused",
                ));
            }
            if profile.credential_reference.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Use save_credential to attach credentials",
                ));
            }
            file.profiles.push(profile);
        }
        self.write(&guard.directory, &file)
    }

    pub fn remove(&self, id: &str) -> io::Result<Option<ConnectionProfile>> {
        let guard = self.lock()?;
        let mut file = self.read(&guard.directory)?;
        let Some(index) = file.profiles.iter().position(|profile| profile.id == id) else {
            return Ok(None);
        };
        if file.profiles[index].credential_reference.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Delete the saved credential before removing this profile",
            ));
        }
        let removed = file.profiles.remove(index);
        file.retired_ids.push(removed.id.clone());
        self.write(&guard.directory, &file)?;
        Ok(Some(removed))
    }

    fn lock(&self) -> io::Result<StorageGuard> {
        let directory = open_directory(&self.directory)?;
        let lock = private_open(&directory, "connections.lock".as_ref(), true)?;
        lock.lock()?;
        Ok(StorageGuard {
            directory,
            _lock: lock,
        })
    }

    fn read(&self, directory: &File) -> io::Result<ProfileFile> {
        let mut file = match private_open(directory, "connections.json".as_ref(), false) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(ProfileFile {
                    version: 1,
                    profiles: Vec::new(),
                    retired_ids: Vec::new(),
                    pending_credentials: Vec::new(),
                });
            }
            Err(error) => return Err(error),
        };
        let mut contents = Vec::new();
        file.read_to_end(&mut contents)?;
        let file: ProfileFile = serde_json::from_slice(&contents).map_err(io::Error::other)?;
        if file.version != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unsupported connection profile version",
            ));
        }
        Ok(file)
    }

    fn write(&self, directory: &File, profiles: &ProfileFile) -> io::Result<()> {
        let mut contents = serde_json::to_vec_pretty(profiles).map_err(io::Error::other)?;
        contents.push(b'\n');
        atomic_write(directory, "connections.json".as_ref(), &contents)
    }
}

/// Match a server key against an app-owned OpenSSH known-hosts file.
#[derive(Debug, PartialEq, Eq)]
pub enum HostTrust {
    Unknown,
    Trusted,
    Changed,
}

/// Access to passwords in the operating system's credential store.
pub trait CredentialStore {
    fn load(&self, account: &str) -> io::Result<Option<Vec<u8>>>;
    fn save(&self, account: &str, secret: &[u8]) -> io::Result<()>;
    fn delete(&self, account: &str) -> io::Result<()>;
}

#[cfg(target_os = "macos")]
pub struct MacKeychain;

#[cfg(target_os = "macos")]
mod keychain {
    use super::*;
    use std::ffi::c_void;
    use std::ptr;

    const SERVICE: &[u8] = b"io.github.sanftwahre.elgo.sftp";
    const SERVICES: [&[u8]; 3] = [
        SERVICE,
        b"io.github.sanftwahre.eg.sftp",
        b"com.electro-goose.sftp",
    ];
    const NOT_FOUND: i32 = -25300;
    type Item = *mut c_void;

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainFindGenericPassword(
            keychain: *mut c_void,
            service_len: u32,
            service: *const u8,
            account_len: u32,
            account: *const u8,
            password_len: *mut u32,
            password: *mut *mut c_void,
            item: *mut Item,
        ) -> i32;
        fn SecKeychainAddGenericPassword(
            keychain: *mut c_void,
            service_len: u32,
            service: *const u8,
            account_len: u32,
            account: *const u8,
            password_len: u32,
            password: *const u8,
            item: *mut Item,
        ) -> i32;
        fn SecKeychainItemFreeContent(attributes: *mut c_void, data: *mut c_void) -> i32;
        fn SecKeychainItemDelete(item: Item) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: *const c_void);
    }

    fn length(bytes: &[u8]) -> io::Result<u32> {
        u32::try_from(bytes.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Keychain value too large"))
    }

    fn status(code: i32) -> io::Result<()> {
        if code == 0 {
            Ok(())
        } else {
            Err(io::Error::other(format!("Keychain error {code}")))
        }
    }

    // Older profiles still reference items under previous names. Never
    // retry an access denial or other Keychain error against another service.
    fn find_saved_item(mut find: impl FnMut(&[u8]) -> i32) -> i32 {
        for service in SERVICES {
            let result = find(service);
            if result != NOT_FOUND {
                return result;
            }
        }
        NOT_FOUND
    }

    impl CredentialStore for MacKeychain {
        fn load(&self, account: &str) -> io::Result<Option<Vec<u8>>> {
            let account_len = length(account.as_bytes())?;
            let mut size = 0;
            let mut data = ptr::null_mut();
            // The returned buffer is owned by Keychain and must be freed with its API.
            let result = find_saved_item(|service| unsafe {
                SecKeychainFindGenericPassword(
                    ptr::null_mut(),
                    service.len() as u32,
                    service.as_ptr(),
                    account_len,
                    account.as_ptr(),
                    &mut size,
                    &mut data,
                    ptr::null_mut(),
                )
            });
            if result == NOT_FOUND {
                return Ok(None);
            }
            status(result)?;
            let value = if size == 0 {
                Vec::new()
            } else {
                unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size as usize) }.to_vec()
            };
            status(unsafe { SecKeychainItemFreeContent(ptr::null_mut(), data) })?;
            Ok(Some(value))
        }

        fn save(&self, account: &str, secret: &[u8]) -> io::Result<()> {
            let account_len = length(account.as_bytes())?;
            let secret_len = length(secret)?;
            status(unsafe {
                SecKeychainAddGenericPassword(
                    ptr::null_mut(),
                    SERVICE.len() as u32,
                    SERVICE.as_ptr(),
                    account_len,
                    account.as_ptr(),
                    secret_len,
                    secret.as_ptr(),
                    ptr::null_mut(),
                )
            })
        }

        fn delete(&self, account: &str) -> io::Result<()> {
            let account_len = length(account.as_bytes())?;
            let mut item = ptr::null_mut();
            let found = find_saved_item(|service| unsafe {
                SecKeychainFindGenericPassword(
                    ptr::null_mut(),
                    service.len() as u32,
                    service.as_ptr(),
                    account_len,
                    account.as_ptr(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut item,
                )
            });
            if found == NOT_FOUND {
                return Ok(());
            }
            status(found)?;
            let result = unsafe { SecKeychainItemDelete(item) };
            unsafe { CFRelease(item) };
            status(result)
        }
    }

    #[test]
    fn only_missing_items_trigger_a_legacy_keychain_lookup() {
        for (index, target) in SERVICES.iter().enumerate() {
            for result in [0, -1] {
                let mut services = Vec::new();
                let found = find_saved_item(|service| {
                    services.push(service.to_vec());
                    if service == *target {
                        result
                    } else {
                        NOT_FOUND
                    }
                });
                assert_eq!(services, SERVICES[..=index]);
                assert_eq!(found, result);
            }
        }
        assert_eq!(find_saved_item(|_| NOT_FOUND), NOT_FOUND);
    }
}

/// Host tokens use OpenSSH's bracketed form for non-default ports.
fn host_token(host: &str, port: u16) -> io::Result<String> {
    if host.is_empty()
        || port == 0
        || host
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, ',' | '[' | ']' | '!' | '*' | '?'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid SSH host",
        ));
    }
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let host = host
        .parse::<std::net::IpAddr>()
        .map(|ip| ip.to_string())
        .unwrap_or(host);
    if host.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid SSH host",
        ));
    }
    Ok(if port == 22 {
        host
    } else {
        format!("[{host}]:{port}")
    })
}

/// Check a known-hosts file containing records created by this application.
pub fn check_host_key(
    path: &Path,
    host: &str,
    port: u16,
    algorithm: &str,
    key: &str,
) -> io::Result<HostTrust> {
    let directory_path = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Missing trust file name"))?;
    let directory = open_directory(directory_path)?;
    check_host_key_at(&directory, name, host, port, algorithm, key)
}

fn check_host_key_at(
    directory: &File,
    name: &std::ffi::OsStr,
    host: &str,
    port: u16,
    algorithm: &str,
    key: &str,
) -> io::Result<HostTrust> {
    let token = host_token(host, port)?;
    let mut file = match private_open(directory, name, false) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HostTrust::Unknown),
        Err(error) => return Err(error),
    };
    let mut contents = String::new();
    file.read_to_string(&mut contents)?;
    let mut found = false;
    let mut matched = false;
    for line in contents.lines() {
        let mut fields = line.split_whitespace();
        let Some(names) = fields.next() else { continue };
        if names.starts_with('#') {
            continue;
        }
        if names.starts_with('@')
            || names.starts_with('|')
            || names.contains('*')
            || names.contains('?')
            || names.contains('!')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unsupported known-hosts record",
            ));
        }
        let (Some(saved_algorithm), Some(saved_key)) = (fields.next(), fields.next()) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Malformed known-hosts record",
            ));
        };
        if names.split(',').any(|name| name == token) {
            found = true;
            if saved_algorithm == algorithm && saved_key == key {
                matched = true;
            }
        }
    }
    Ok(if matched {
        HostTrust::Trusted
    } else if found {
        HostTrust::Changed
    } else {
        HostTrust::Unknown
    })
}

/// Add a new host pin. Existing pins require an explicit separate rotation flow.
pub fn save_host_key(
    directory: &Path,
    host: &str,
    port: u16,
    algorithm: &str,
    key: &str,
) -> io::Result<()> {
    let token = host_token(host, port)?;
    if [algorithm, key]
        .iter()
        .any(|value| value.is_empty() || value.chars().any(char::is_whitespace))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid host key",
        ));
    }
    let directory = open_directory(directory)?;
    let lock = private_open(&directory, "known_hosts.lock".as_ref(), true)?;
    lock.lock()?;
    match check_host_key_at(
        &directory,
        "known_hosts".as_ref(),
        host,
        port,
        algorithm,
        key,
    )? {
        HostTrust::Trusted => return Ok(()),
        HostTrust::Changed => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Host key changed",
            ));
        }
        HostTrust::Unknown => {}
    }
    let mut contents = Vec::new();
    match private_open(&directory, "known_hosts".as_ref(), false) {
        Ok(mut file) => {
            file.read_to_end(&mut contents)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    };
    if !contents.is_empty() && !contents.ends_with(b"\n") {
        contents.push(b'\n');
    }
    writeln!(contents, "{token} {algorithm} {key}")?;
    atomic_write(&directory, "known_hosts".as_ref(), &contents)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;

    fn private_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        dir
    }

    #[test]
    fn writes_remain_in_open_directory_after_path_is_replaced() {
        use std::os::unix::fs::symlink;

        let root = private_dir();
        let original = root.path().join("original");
        let moved = root.path().join("moved");
        let replacement = root.path().join("replacement");
        fs::create_dir(&original).unwrap();
        fs::create_dir(&replacement).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&original, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&replacement, fs::Permissions::from_mode(0o700)).unwrap();

        let directory = open_directory(&original).unwrap();
        fs::rename(&original, &moved).unwrap();
        symlink(&replacement, &original).unwrap();
        atomic_write(
            &directory,
            "known_hosts".as_ref(),
            b"example.com key value\n",
        )
        .unwrap();

        assert!(moved.join("known_hosts").is_file());
        assert!(!replacement.join("known_hosts").exists());
        assert!(open_directory(&original).is_err());
    }

    #[test]
    fn trust_file_symlink_is_rejected() {
        use std::os::unix::fs::symlink;

        let dir = private_dir();
        let target = dir.path().join("target");
        fs::write(&target, "example.com ssh-ed25519 AAAA\n").unwrap();
        symlink(&target, dir.path().join("known_hosts")).unwrap();
        assert!(
            check_host_key(
                &dir.path().join("known_hosts"),
                "example.com",
                22,
                "ssh-ed25519",
                "AAAA"
            )
            .is_err()
        );
    }

    #[test]
    fn profiles_round_trip_and_unknown_versions_fail() {
        let dir = private_dir();
        let store = ProfileStore::new(dir.path().to_owned());
        let profile = ConnectionProfile {
            id: "one".into(),
            revision: 1,
            label: "Server".into(),
            host: "example.com".into(),
            port: 22,
            username: "alice".into(),
            authentication: Authentication::Password,
            initial_directory: Some(vec![255]),
            credential_reference: None,
            credential_host_key: None,
        };
        let mut forged = profile.clone();
        forged.credential_reference = Some("foreign".into());
        forged.credential_host_key = Some("key".into());
        assert!(store.put(forged).is_err());
        store.put(profile.clone()).unwrap();
        assert_eq!(store.list().unwrap(), vec![profile.clone()]);
        assert_eq!(store.remove("one").unwrap(), Some(profile));
        fs::write(
            dir.path().join("connections.json"),
            br#"{"version":2,"profiles":[]}"#,
        )
        .unwrap();
        assert_eq!(store.list().unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn host_keys_are_scoped_to_host_and_port() {
        let dir = private_dir();
        let path = dir.path().join("known_hosts");
        fs::write(
            &path,
            "example.com ssh-ed25519 AAAA\n[example.com]:2222 ssh-ed25519 BBBB\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert_eq!(
            check_host_key(&path, "EXAMPLE.com.", 22, "ssh-ed25519", "AAAA").unwrap(),
            HostTrust::Trusted
        );
        assert_eq!(
            check_host_key(&path, "example.com", 22, "ssh-ed25519", "BBBB").unwrap(),
            HostTrust::Changed
        );
        assert_eq!(
            check_host_key(&path, "example.com", 2222, "ssh-ed25519", "BBBB").unwrap(),
            HostTrust::Trusted
        );
        assert_eq!(
            check_host_key(&path, "example.com", 2223, "ssh-ed25519", "BBBB").unwrap(),
            HostTrust::Unknown
        );
    }

    #[test]
    fn saved_host_rejects_a_different_key() {
        let dir = private_dir();
        save_host_key(dir.path(), "example.com", 22, "ssh-ed25519", "AAAA").unwrap();
        assert_eq!(
            save_host_key(dir.path(), "example.com", 22, "ssh-ed25519", "BBBB")
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            check_host_key(
                &dir.path().join("known_hosts"),
                "example.com",
                22,
                "ssh-ed25519",
                "AAAA"
            )
            .unwrap(),
            HostTrust::Trusted
        );
    }

    #[test]
    fn later_revoked_record_fails_closed() {
        let dir = private_dir();
        save_host_key(dir.path(), "example.com", 22, "ssh-ed25519", "AAAA").unwrap();
        let path = dir.path().join("known_hosts");
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "@revoked example.com ssh-ed25519 AAAA").unwrap();
        assert_eq!(
            check_host_key(&path, "example.com", 22, "ssh-ed25519", "AAAA")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn credential_reference_survives_failed_deletion() {
        struct FailingStore;
        impl CredentialStore for FailingStore {
            fn load(&self, _: &str) -> io::Result<Option<Vec<u8>>> {
                Ok(None)
            }
            fn save(&self, _: &str, _: &[u8]) -> io::Result<()> {
                Ok(())
            }
            fn delete(&self, _: &str) -> io::Result<()> {
                Err(io::Error::other("denied"))
            }
        }
        let dir = private_dir();
        let store = ProfileStore::new(dir.path().to_owned());
        let profile = ConnectionProfile {
            id: "one".into(),
            revision: 1,
            label: "server".into(),
            host: "example.com".into(),
            port: 22,
            username: "alice".into(),
            authentication: Authentication::Password,
            initial_directory: None,
            credential_reference: None,
            credential_host_key: None,
        };
        store.put(profile.clone()).unwrap();
        store
            .save_credential(&profile, "key-one".into(), b"secret", &FailingStore)
            .unwrap();
        let profile = store.list().unwrap().remove(0);
        assert_eq!(profile.credential_for_host_key("other"), None);
        assert!(store.remove("one").is_err());
        assert!(store.forget_credential("one", &FailingStore).is_err());
        assert_eq!(store.list().unwrap(), vec![profile]);
    }

    #[test]
    fn ambiguous_save_keeps_pending_reference() {
        struct AmbiguousStore;
        impl CredentialStore for AmbiguousStore {
            fn load(&self, _: &str) -> io::Result<Option<Vec<u8>>> {
                Ok(None)
            }
            fn save(&self, _: &str, _: &[u8]) -> io::Result<()> {
                Err(io::Error::other("unknown result"))
            }
            fn delete(&self, _: &str) -> io::Result<()> {
                panic!("ambiguous credentials must not be deleted")
            }
        }
        let dir = private_dir();
        let store = ProfileStore::new(dir.path().to_owned());
        let profile = ConnectionProfile {
            id: "one".into(),
            revision: 1,
            label: "server".into(),
            host: "example.com".into(),
            port: 22,
            username: "alice".into(),
            authentication: Authentication::Password,
            initial_directory: None,
            credential_reference: None,
            credential_host_key: None,
        };
        store.put(profile.clone()).unwrap();
        assert!(
            store
                .save_credential(&profile, "key".into(), b"secret", &AmbiguousStore)
                .is_err()
        );
        let pending = store.pending_credentials().unwrap();
        assert_eq!(pending.len(), 1);
        assert!(store.acknowledge_pending_credential("unrelated").is_err());
        store.acknowledge_pending_credential(&pending[0]).unwrap();
        assert!(store.pending_credentials().unwrap().is_empty());
    }

    #[test]
    fn changed_profile_cannot_receive_password_from_prior_login() {
        struct UnusedStore;
        impl CredentialStore for UnusedStore {
            fn load(&self, _: &str) -> io::Result<Option<Vec<u8>>> {
                unreachable!()
            }
            fn save(&self, _: &str, _: &[u8]) -> io::Result<()> {
                panic!("stale credentials must not be saved")
            }
            fn delete(&self, _: &str) -> io::Result<()> {
                unreachable!()
            }
        }
        let dir = private_dir();
        let store = ProfileStore::new(dir.path().to_owned());
        let original = ConnectionProfile {
            id: "one".into(),
            revision: 1,
            label: "server".into(),
            host: "old.example".into(),
            port: 22,
            username: "alice".into(),
            authentication: Authentication::Password,
            initial_directory: None,
            credential_reference: None,
            credential_host_key: None,
        };
        store.put(original.clone()).unwrap();
        store.remove(&original.id).unwrap();
        assert!(store.put(original.clone()).is_err());
        assert!(
            store
                .save_credential(&original, "key".into(), b"secret", &UnusedStore)
                .is_err()
        );
        let mut replacement = original.clone();
        replacement.id = "replacement".into();
        store.put(replacement.clone()).unwrap();
        let mut changed = replacement.clone();
        changed.host = "new.example".into();
        changed.revision += 1;
        store.put(changed).unwrap();
        assert!(
            store
                .save_credential(&replacement, "key".into(), b"secret", &UnusedStore)
                .is_err()
        );
        assert!(store.pending_credentials().unwrap().is_empty());
    }

    #[test]
    fn credential_load_requires_current_profile_and_matching_host_key() {
        #[derive(Default)]
        struct FakeStore {
            secret: std::cell::RefCell<Option<Vec<u8>>>,
            reads: std::cell::Cell<usize>,
        }
        impl CredentialStore for FakeStore {
            fn load(&self, _: &str) -> io::Result<Option<Vec<u8>>> {
                self.reads.set(self.reads.get() + 1);
                Ok(self.secret.borrow().clone())
            }
            fn save(&self, _: &str, secret: &[u8]) -> io::Result<()> {
                self.secret.replace(Some(secret.to_vec()));
                Ok(())
            }
            fn delete(&self, _: &str) -> io::Result<()> {
                self.secret.take();
                Ok(())
            }
        }
        let dir = private_dir();
        let store = ProfileStore::new(dir.path().to_owned());
        let credentials = FakeStore::default();
        let profile = ConnectionProfile {
            id: "id".into(),
            revision: 1,
            label: "server".into(),
            host: "example.com".into(),
            port: 22,
            username: "alice".into(),
            authentication: Authentication::Password,
            initial_directory: None,
            credential_reference: None,
            credential_host_key: None,
        };
        store.put(profile.clone()).unwrap();
        store
            .save_credential(&profile, "key".into(), b"secret", &credentials)
            .unwrap();
        let captured = store.list().unwrap().remove(0);
        assert_eq!(
            store
                .load_credential(&captured, "key", &credentials)
                .unwrap(),
            Some(b"secret".to_vec())
        );
        assert_eq!(credentials.reads.get(), 1);
        assert_eq!(
            store
                .load_credential(&captured, "other", &credentials)
                .unwrap(),
            None
        );
        store.forget_credential(&captured.id, &credentials).unwrap();
        assert!(
            store
                .load_credential(&captured, "key", &credentials)
                .is_err()
        );
        assert_eq!(credentials.reads.get(), 1);
    }

    #[test]
    fn endpoint_edit_updates_one_profile_and_retires_the_previous_credential() {
        struct Credentials;
        impl CredentialStore for Credentials {
            fn load(&self, _: &str) -> io::Result<Option<Vec<u8>>> {
                unreachable!()
            }
            fn save(&self, _: &str, _: &[u8]) -> io::Result<()> {
                Ok(())
            }
            fn delete(&self, _: &str) -> io::Result<()> {
                unreachable!()
            }
        }
        let dir = private_dir();
        let store = ProfileStore::new(dir.path().to_owned());
        let profile = ConnectionProfile {
            id: "id".into(),
            revision: 1,
            label: "old".into(),
            host: "old".into(),
            port: 22,
            username: "alice".into(),
            authentication: Authentication::Password,
            initial_directory: None,
            credential_reference: None,
            credential_host_key: None,
        };
        store.put(profile.clone()).unwrap();
        store
            .save_credential(&profile, "key".into(), b"secret", &Credentials)
            .unwrap();
        let original = store.list().unwrap().remove(0);
        let update = || {
            store.edit_endpoint(
                &original,
                "new".into(),
                2222,
                "bob".into(),
                Authentication::Password,
            )
        };
        let edited = update().unwrap();
        assert_eq!(edited.id, original.id);
        assert_eq!(edited.revision, 2);
        assert_eq!(edited.label, "new");
        assert!(edited.credential_reference.is_none() && edited.credential_host_key.is_none());
        assert!(update().is_err());
        assert_eq!(store.list().unwrap(), vec![edited]);
        assert_eq!(
            store.pending_credentials().unwrap(),
            vec![original.credential_reference.unwrap()]
        );
    }

    #[test]
    fn replacement_keeps_old_secret_until_new_profile_is_committed() {
        use std::collections::HashMap;
        use std::sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
        };

        struct Store {
            values: Mutex<HashMap<String, Vec<u8>>>,
            fail_save: AtomicBool,
            fail_delete: AtomicBool,
        }
        impl CredentialStore for Store {
            fn load(&self, account: &str) -> io::Result<Option<Vec<u8>>> {
                Ok(self.values.lock().unwrap().get(account).cloned())
            }
            fn save(&self, account: &str, secret: &[u8]) -> io::Result<()> {
                if self.fail_save.load(Ordering::SeqCst) {
                    return Err(io::Error::other("save failed"));
                }
                self.values
                    .lock()
                    .unwrap()
                    .insert(account.into(), secret.into());
                Ok(())
            }
            fn delete(&self, account: &str) -> io::Result<()> {
                if self.fail_delete.load(Ordering::SeqCst) {
                    return Err(io::Error::other("delete failed"));
                }
                self.values.lock().unwrap().remove(account);
                Ok(())
            }
        }

        let dir = private_dir();
        let profiles = ProfileStore::new(dir.path().to_owned());
        let credentials = Store {
            values: Mutex::new(HashMap::new()),
            fail_save: AtomicBool::new(false),
            fail_delete: AtomicBool::new(false),
        };
        let profile = ConnectionProfile {
            id: "replacement".into(),
            revision: 1,
            label: "server".into(),
            host: "example.com".into(),
            port: 22,
            username: "alice".into(),
            authentication: Authentication::Password,
            initial_directory: None,
            credential_reference: None,
            credential_host_key: None,
        };
        profiles.put(profile.clone()).unwrap();
        profiles
            .save_credential(&profile, "key".into(), b"old", &credentials)
            .unwrap();
        let captured = profiles.list().unwrap().remove(0);
        credentials.fail_save.store(true, Ordering::SeqCst);
        assert!(
            profiles
                .replace_credential(&captured, "key".into(), b"new", &credentials)
                .is_err()
        );
        assert_eq!(
            profiles
                .load_credential(&captured, "key", &credentials)
                .unwrap(),
            Some(b"old".to_vec())
        );
        credentials.fail_save.store(false, Ordering::SeqCst);
        credentials.fail_delete.store(true, Ordering::SeqCst);
        let pending = profiles
            .replace_credential(&captured, "key".into(), b"new", &credentials)
            .unwrap()
            .unwrap();
        assert_eq!(Some(&pending), captured.credential_reference.as_ref());
        assert!(profiles.pending_credentials().unwrap().contains(&pending));
        let updated = profiles.list().unwrap().remove(0);
        assert_eq!(
            profiles
                .load_credential(&updated, "key", &credentials)
                .unwrap(),
            Some(b"new".to_vec())
        );
        assert!(
            profiles
                .replace_credential(&captured, "key".into(), b"stale", &credentials)
                .is_err()
        );
        credentials.fail_delete.store(false, Ordering::SeqCst);
        assert!(
            profiles
                .replace_credential(&updated, "key".into(), b"final", &credentials)
                .unwrap()
                .is_none()
        );
        assert!(
            credentials
                .load(updated.credential_reference.as_ref().unwrap())
                .unwrap()
                .is_none()
        );
        let final_profile = profiles.list().unwrap().remove(0);
        assert_eq!(
            profiles
                .load_credential(&final_profile, "key", &credentials)
                .unwrap(),
            Some(b"final".to_vec())
        );
    }
}
