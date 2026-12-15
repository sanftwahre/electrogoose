//! SSH handshake and session channels.
//!
//! Callers provide the exact host key approved for this connection. The key
//! comparison occurs during the handshake, before any authentication request.

use crate::remote_workspace::{EntryKind, RemoteEntry, RemotePath};
use russh::{client, keys::PublicKeyOrCertificate};
use russh_sftp::client::{SftpSession, error::Error as SftpError};
use std::{error::Error, fmt, future::Future, sync::Arc, time::Duration};

pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

macro_rules! auth_request {
    ($connection:ident, $request:expr) => {{
        if $connection.poisoned {
            return Err(TransportError::Timeout);
        }
        match tokio::time::timeout(REQUEST_TIMEOUT, $request).await {
            Ok(result) => result,
            Err(_) => {
                $connection.poisoned = true;
                return Err(TransportError::Timeout);
            }
        }
    }};
}

#[derive(Debug)]
pub enum TransportError {
    Ssh(russh::Error),
    Sftp(russh_sftp::client::error::Error),
    Agent(String),
    AuthenticationRejected,
    InvalidListing,
    ListingLimit,
    RedirectedDirectory(RemotePath),
    Timeout,
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ssh(error) => {
                write!(f, "SSH connection failed: {error}")?;
                #[cfg(target_os = "macos")]
                if let russh::Error::IO(io) = error
                    && io.kind() == std::io::ErrorKind::HostUnreachable
                {
                    f.write_str(
                        ". For a local server, check System Settings → Privacy & Security → Local Network for elgo or the app that launched it, then retry.",
                    )?;
                }
                Ok(())
            }
            Self::Sftp(error) => write!(f, "SFTP failed: {error}"),
            Self::Agent(error) => write!(f, "SSH agent failed: {error}"),
            Self::AuthenticationRejected => f.write_str("SSH authentication was rejected"),
            Self::InvalidListing => f.write_str("Server returned an invalid directory entry"),
            Self::ListingLimit => f.write_str("Remote directory exceeds the listing limit"),
            Self::RedirectedDirectory(path) => write!(
                f,
                "Remote directory changed or resolves through a symlink: {}",
                String::from_utf8_lossy(path.as_bytes())
            ),
            Self::Timeout => f.write_str("SSH connection timed out"),
        }
    }
}

impl Error for TransportError {}

struct HostVerifier {
    policy: HostPolicy,
    accepted_key: Option<russh::keys::ssh_key::PublicKey>,
}

enum HostPolicy {
    Pinned(russh::keys::ssh_key::PublicKey),
    Prompt(tokio::sync::mpsc::Sender<HostKeyRequest>),
}

/// A trust decision for a single handshake. Dropping the reply rejects it.
pub struct HostKeyRequest {
    pub key: russh::keys::ssh_key::PublicKey,
    pub reply: tokio::sync::oneshot::Sender<bool>,
}

impl client::Handler for HostVerifier {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        presented: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // Certificate validation requires additional trust policy and is not
        // equivalent to accepting its embedded public key.
        if presented.certificate().is_some() {
            return Ok(false);
        }
        let key = presented.public_key();
        if let Some(accepted) = &self.accepted_key {
            return Ok(key.key_data() == accepted.key_data());
        }
        let accepted = match &self.policy {
            HostPolicy::Pinned(approved) => key.key_data() == approved.key_data(),
            HostPolicy::Prompt(sender) => {
                let (reply, result) = tokio::sync::oneshot::channel();
                if sender
                    .send(HostKeyRequest {
                        key: key.clone(),
                        reply,
                    })
                    .await
                    .is_err()
                {
                    return Ok(false);
                }
                result.await.unwrap_or(false)
            }
        };
        if accepted {
            self.accepted_key = Some(key);
        }
        Ok(accepted)
    }
}

/// A live connection whose host key has been verified, ready for authentication.
pub struct VerifiedConnection {
    session: client::Handle<HostVerifier>,
    authenticated: bool,
    poisoned: bool,
}

/// An authenticated SSH connection and its SFTP channel.
pub struct RemoteSession {
    _session: client::Handle<HostVerifier>,
    sftp: SftpSession,
}

impl RemoteSession {
    /// Close the SSH connection and interrupt its outstanding channels.
    pub async fn disconnect(&self) -> Result<(), TransportError> {
        tokio::time::timeout(
            REQUEST_TIMEOUT,
            self._session
                .disconnect(russh::Disconnect::ByApplication, "Disconnected", ""),
        )
        .await
        .map_err(|_| TransportError::Timeout)?
        .map_err(TransportError::Ssh)
    }

    pub fn sftp(&self) -> &SftpSession {
        &self.sftp
    }

    /// Space available to an unprivileged user on the filesystem containing
    /// this path. Servers without the SFTP statvfs extension return no value.
    pub async fn available_bytes(&self, path: &RemotePath) -> Result<Option<u64>, TransportError> {
        let info = sftp_request(self.sftp.fs_info(path.as_bytes().to_vec())).await?;
        Ok(info.and_then(|fs| fs.blocks_avail.checked_mul(fs.fragment_size)))
    }

    /// Open an independent channel on this authenticated connection.
    /// The caller must close the channel when finished.
    pub async fn open_session_channel(
        &self,
    ) -> Result<russh::Channel<client::Msg>, TransportError> {
        tokio::time::timeout(REQUEST_TIMEOUT, self._session.channel_open_session())
            .await
            .map_err(|_| TransportError::Timeout)?
            .map_err(TransportError::Ssh)
    }

    /// Remove a listed child entry. Directories are removed after their children.
    /// Links are removed as entries and are never used to traverse a subtree.
    pub async fn delete_entry(
        &self,
        parent: &RemotePath,
        entry: &RemoteEntry,
    ) -> Result<(), TransportError> {
        if parent.child(&entry.name).as_ref() != Some(&entry.path) {
            return Err(TransportError::InvalidListing);
        }
        enum Step {
            Visit {
                parent: RemotePath,
                path: RemotePath,
                directory: bool,
            },
            RemoveDirectory(RemotePath),
        }

        let mut pending = vec![Step::Visit {
            parent: parent.clone(),
            path: entry.path.clone(),
            directory: entry.kind == EntryKind::Directory,
        }];
        while let Some(step) = pending.pop() {
            match step {
                Step::Visit {
                    path,
                    directory: true,
                    ..
                } => {
                    let children = self.list_checked_directory(&path).await?;
                    pending.push(Step::RemoveDirectory(path.clone()));
                    for child in children {
                        let child_path = path
                            .child(child.filename.as_bytes())
                            .ok_or(TransportError::InvalidListing)?;
                        pending.push(Step::Visit {
                            parent: path.clone(),
                            path: child_path,
                            directory: child.attrs.is_dir(),
                        });
                    }
                }
                Step::Visit {
                    parent,
                    path,
                    directory: false,
                } => {
                    self.check_directory(&parent).await?;
                    sftp_request(self.sftp.remove_file(path.as_bytes().to_vec())).await?;
                }
                Step::RemoveDirectory(path) => {
                    self.check_directory(&path).await?;
                    sftp_request(self.sftp.remove_dir(path.as_bytes().to_vec())).await?;
                }
            }
        }
        Ok(())
    }

    pub(crate) async fn list_checked_directory(
        &self,
        path: &RemotePath,
    ) -> Result<Vec<russh_sftp::protocol::File>, TransportError> {
        self.check_directory(path).await?;
        self.list_directory(path.as_bytes().to_vec(), 100_000).await
    }

    async fn check_directory(&self, path: &RemotePath) -> Result<(), TransportError> {
        // Check resolution close to each path-based request.
        let resolved = sftp_request(self.sftp.canonicalize(path.as_bytes().to_vec())).await?;
        if resolved.as_bytes() != path.as_bytes() {
            return Err(TransportError::RedirectedDirectory(path.clone()));
        }
        Ok(())
    }

    /// Open a dedicated raw SFTP channel for transfers and return its capabilities.
    pub async fn raw_sftp(
        &self,
    ) -> Result<
        (
            russh_sftp::client::rawsession::RawSftpSession,
            russh_sftp::protocol::Version,
        ),
        TransportError,
    > {
        use russh_sftp::client::rawsession::RawSftpSession;
        tokio::time::timeout(REQUEST_TIMEOUT, async {
            // Dropping a raw session queues its close asynchronously. Give the
            // server time to reclaim that slot. Never replay an SFTP request.
            use russh::ChannelOpenFailure::{ConnectFailed, ResourceShortage};
            let mut delays = [25, 75, 200, 500].into_iter();
            let channel = loop {
                match self._session.channel_open_session().await {
                    Ok(channel) => break channel,
                    Err(
                        error @ russh::Error::ChannelOpenFailure(ConnectFailed | ResourceShortage),
                    ) => {
                        let Some(ms) = delays.next() else {
                            return Err(TransportError::Ssh(error));
                        };
                        tokio::time::sleep(Duration::from_millis(ms)).await;
                    }
                    Err(error) => return Err(TransportError::Ssh(error)),
                }
            };
            channel
                .request_subsystem(true, "sftp")
                .await
                .map_err(TransportError::Ssh)?;
            let config = russh_sftp::client::Config {
                max_packet_len: 262_144,
                ..Default::default()
            };
            let sftp = RawSftpSession::new_with_config(channel.into_stream(), config);
            let version = sftp.init().await.map_err(TransportError::Sftp)?;
            Ok((sftp, version))
        })
        .await
        .map_err(|_| TransportError::Timeout)?
    }

    /// Read directory pages incrementally and bound the total entries retained.
    /// Dropping this future drops its dedicated channel and cancels the request.
    pub async fn list_directory(
        &self,
        path: Vec<u8>,
        max_entries: usize,
    ) -> Result<Vec<russh_sftp::protocol::File>, TransportError> {
        tokio::time::timeout(
            REQUEST_TIMEOUT,
            self.list_directory_inner(path, max_entries),
        )
        .await
        .map_err(|_| TransportError::Timeout)?
    }

    async fn list_directory_inner(
        &self,
        path: Vec<u8>,
        max_entries: usize,
    ) -> Result<Vec<russh_sftp::protocol::File>, TransportError> {
        let mut directory = DirectoryReader::open(self, path, max_entries).await?;
        let mut entries = Vec::new();
        while let Some(batch) = directory.read().await? {
            entries.extend(batch);
        }
        Ok(entries)
    }
}

/// A dedicated SFTP channel owns one directory handle. Dropping the raw
/// session closes the channel even if a request is cancelled mid-read.
pub(super) struct DirectoryReader {
    sftp: russh_sftp::client::rawsession::RawSftpSession,
    handle: russh_sftp::protocol::SftpHandle,
    names: std::collections::HashSet<Vec<u8>>,
    limit: usize,
}

impl DirectoryReader {
    pub(super) async fn open(
        session: &RemoteSession,
        path: Vec<u8>,
        limit: usize,
    ) -> Result<Self, TransportError> {
        let (sftp, _) = session.raw_sftp().await?;
        let handle = sftp
            .opendir(path)
            .await
            .map_err(TransportError::Sftp)?
            .handle;
        Ok(Self {
            sftp,
            handle,
            names: Default::default(),
            limit,
        })
    }

    pub(super) async fn read(
        &mut self,
    ) -> Result<Option<Vec<russh_sftp::protocol::File>>, TransportError> {
        use russh_sftp::protocol::StatusCode;
        let mut files = match self.sftp.readdir(self.handle.clone()).await {
            Ok(batch) => batch.files,
            Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => {
                self.sftp
                    .close(self.handle.clone())
                    .await
                    .map_err(TransportError::Sftp)?;
                return Ok(None);
            }
            Err(error) => return Err(TransportError::Sftp(error)),
        };
        files.retain(|file| !matches!(file.filename.as_bytes(), b"." | b".."));
        for file in &files {
            let name = file.filename.as_bytes();
            if name.is_empty()
                || name.contains(&b'/')
                || name.contains(&0)
                || !self.names.insert(name.to_vec())
            {
                return Err(TransportError::InvalidListing);
            }
            if self.names.len() > self.limit {
                return Err(TransportError::ListingLimit);
            }
        }
        Ok(Some(files))
    }
}

async fn sftp_request<T>(
    request: impl Future<Output = Result<T, SftpError>>,
) -> Result<T, TransportError> {
    tokio::time::timeout(REQUEST_TIMEOUT, request)
        .await
        .map_err(|_| TransportError::Timeout)?
        .map_err(|error| match error {
            SftpError::Timeout => TransportError::Timeout,
            error => TransportError::Sftp(error),
        })
}

// macOS can reject the first TCP connection while the Local Network prompt
// is still open. Only retry the socket, never a handshake or authentication.
#[cfg(target_os = "macos")]
async fn connect_with_privacy_prompt<T, F: Future<Output = std::io::Result<T>>>(
    mut connect: impl FnMut() -> F,
) -> std::io::Result<T> {
    let mut delays = [500, 1000, 2000].into_iter();
    loop {
        match connect().await {
            Err(error) if error.kind() == std::io::ErrorKind::HostUnreachable => {
                let Some(ms) = delays.next() else {
                    return Err(error);
                };
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            result => return result,
        }
    }
}

impl VerifiedConnection {
    /// Verify the exact approved server key before returning the session.
    pub async fn connect(
        host: &str,
        port: u16,
        approved_key: russh::keys::ssh_key::PublicKey,
        timeout: Duration,
    ) -> Result<Self, TransportError> {
        Self::handshake(host, port, HostPolicy::Pinned(approved_key), timeout).await
    }

    /// Ask the caller to verify the key while the handshake is in progress.
    /// The caller must check saved trust and block changed keys before accepting.
    pub async fn connect_prompt(
        host: &str,
        port: u16,
        requests: tokio::sync::mpsc::Sender<HostKeyRequest>,
        timeout: Duration,
    ) -> Result<Self, TransportError> {
        Self::handshake(host, port, HostPolicy::Prompt(requests), timeout).await
    }

    async fn handshake(
        host: &str,
        port: u16,
        policy: HostPolicy,
        timeout: Duration,
    ) -> Result<Self, TransportError> {
        let handler = HostVerifier {
            policy,
            accepted_key: None,
        };
        let config = Arc::new(client::Config::default());
        #[cfg(target_os = "macos")]
        let connection = async {
            let socket =
                connect_with_privacy_prompt(|| tokio::net::TcpStream::connect((host, port)))
                    .await?;
            client::connect_stream(config, socket, handler).await
        };
        #[cfg(not(target_os = "macos"))]
        let connection = client::connect(config, (host, port), handler);
        let session = tokio::time::timeout(timeout, connection)
            .await
            .map_err(|_| TransportError::Timeout)?
            .map_err(TransportError::Ssh)?;
        Ok(Self {
            session,
            authenticated: false,
            poisoned: false,
        })
    }

    /// Attempt a key previously decoded on a background worker.
    pub async fn authenticate_key(
        &mut self,
        username: &str,
        key: Arc<russh::keys::PrivateKey>,
    ) -> Result<client::AuthResult, TransportError> {
        let hash = auth_request!(self, self.session.best_supported_rsa_hash())
            .map_err(TransportError::Ssh)?
            .flatten();
        let result = auth_request!(
            self,
            self.session.authenticate_publickey(
                username,
                russh::keys::PrivateKeyWithHashAlg::new(key, hash)
            )
        )
        .map_err(TransportError::Ssh)?;
        self.authenticated = result.success();
        Ok(result)
    }

    /// Sign with a selected agent identity. The caller chooses the identity
    /// after inspecting the agent's available keys.
    #[cfg(unix)]
    pub async fn authenticate_agent(
        &mut self,
        username: &str,
        key: russh::keys::ssh_key::PublicKey,
        agent: &mut russh::keys::agent::client::AgentClient<tokio::net::UnixStream>,
    ) -> Result<client::AuthResult, TransportError> {
        let binding = self.session.agent_session_binding().ok_or_else(|| {
            TransportError::Agent("SSH session binding is unavailable".to_owned())
        })?;
        auth_request!(self, agent.bind_session(binding, false))
            .map_err(|error| TransportError::Agent(error.to_string()))?;
        let hash = auth_request!(self, self.session.best_supported_rsa_hash())
            .map_err(TransportError::Ssh)?
            .flatten();
        let result = auth_request!(
            self,
            self.session
                .authenticate_publickey_with(username, key, hash, agent)
        )
        .map_err(|error| TransportError::Agent(error.to_string()))?;
        self.authenticated = result.success();
        Ok(result)
    }

    pub async fn authenticate_password(
        &mut self,
        username: &str,
        password: String,
    ) -> Result<client::AuthResult, TransportError> {
        let result = auth_request!(self, self.session.authenticate_password(username, password))
            .map_err(TransportError::Ssh)?;
        self.authenticated = result.success();
        Ok(result)
    }

    /// Begin a keyboard-interactive exchange. Each server challenge is returned
    /// to the caller so that responses can be collected from the user.
    pub async fn keyboard_start(
        &mut self,
        username: &str,
    ) -> Result<client::KeyboardInteractiveAuthResponse, TransportError> {
        let response = auth_request!(
            self,
            self.session
                .authenticate_keyboard_interactive_start(username, None::<String>)
        )
        .map_err(TransportError::Ssh)?;
        self.authenticated = matches!(response, client::KeyboardInteractiveAuthResponse::Success);
        Ok(response)
    }

    pub async fn keyboard_respond(
        &mut self,
        responses: Vec<String>,
    ) -> Result<client::KeyboardInteractiveAuthResponse, TransportError> {
        let response = auth_request!(
            self,
            self.session
                .authenticate_keyboard_interactive_respond(responses)
        )
        .map_err(TransportError::Ssh)?;
        self.authenticated = matches!(response, client::KeyboardInteractiveAuthResponse::Success);
        Ok(response)
    }

    /// Open a subsystem only after the server reports full authentication.
    pub async fn open_sftp(self) -> Result<RemoteSession, TransportError> {
        if self.poisoned || !self.authenticated {
            return Err(TransportError::AuthenticationRejected);
        }
        tokio::time::timeout(REQUEST_TIMEOUT, async move {
            let channel = self
                .session
                .channel_open_session()
                .await
                .map_err(TransportError::Ssh)?;
            channel
                .request_subsystem(true, "sftp")
                .await
                .map_err(TransportError::Ssh)?;
            let sftp = SftpSession::new(channel.into_stream())
                .await
                .map_err(TransportError::Sftp)?;
            Ok(RemoteSession {
                _session: self.session,
                sftp,
            })
        })
        .await
        .map_err(|_| TransportError::Timeout)?
    }

    /// Authenticate using SSH's password method, then open the SFTP subsystem.
    pub async fn password(
        mut self,
        username: &str,
        password: String,
        timeout: Duration,
    ) -> Result<RemoteSession, TransportError> {
        tokio::time::timeout(timeout, async move {
            let result = self
                .session
                .authenticate_password(username, password)
                .await
                .map_err(TransportError::Ssh)?;
            if !result.success() {
                return Err(TransportError::AuthenticationRejected);
            }
            let channel = self
                .session
                .channel_open_session()
                .await
                .map_err(TransportError::Ssh)?;
            channel
                .request_subsystem(true, "sftp")
                .await
                .map_err(TransportError::Ssh)?;
            let sftp = SftpSession::new(channel.into_stream())
                .await
                .map_err(TransportError::Sftp)?;
            Ok(RemoteSession {
                _session: self.session,
                sftp,
            })
        })
        .await
        .map_err(|_| TransportError::Timeout)?
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::future::ready;
    use std::io::{self, ErrorKind};

    #[tokio::test(start_paused = true)]
    async fn local_network_access_can_be_granted_during_connect() {
        let mut attempts = 0;
        let result = connect_with_privacy_prompt(|| {
            attempts += 1;
            ready(if attempts == 1 {
                Err(io::Error::from_raw_os_error(65))
            } else {
                Ok(())
            })
        })
        .await;
        assert!(result.is_ok());
        assert_eq!(attempts, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn persistent_route_failure_keeps_os_error_and_suggests_local_network() {
        let mut attempts = 0;
        let error = connect_with_privacy_prompt(|| {
            attempts += 1;
            ready(Err::<(), _>(io::Error::from_raw_os_error(65)))
        })
        .await
        .unwrap_err();
        assert_eq!(attempts, 4);
        let message = TransportError::Ssh(error.into()).to_string();
        assert!(message.contains("os error 65"));
        assert!(message.contains("Privacy & Security → Local Network"));
    }

    #[tokio::test(start_paused = true)]
    async fn connection_refused_is_immediate_and_has_no_privacy_hint() {
        let mut attempts = 0;
        let error = connect_with_privacy_prompt(|| {
            attempts += 1;
            ready(Err::<(), _>(io::Error::from(ErrorKind::ConnectionRefused)))
        })
        .await
        .unwrap_err();
        assert_eq!(attempts, 1);
        assert!(
            !TransportError::Ssh(error.into())
                .to_string()
                .contains("Local Network")
        );
    }
}
