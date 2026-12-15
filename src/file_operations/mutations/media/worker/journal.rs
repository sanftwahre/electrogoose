use super::{
    COPY_BUFFER_SIZE, Directory, Fingerprint, Folder, MutationPhase, OperationError, PreparedFiles,
    Reporter, at, changed, entry_name, is_exists, rename_exclusive_at,
};
use crate::file_operations::RecordedPath;
use rustix::fs::{self as unix, AtFlags, FileType, Mode};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const PREFIX: &str = ".electro-goose-media-";
const MANIFEST: &str = "transaction.json";
const NEXT_MANIFEST: &str = "transaction-next.json";
const PAYLOAD: &str = "payload";
pub(super) const MEDIA: &str = "media";
pub(super) const SETTINGS: &str = "settings";
pub(super) const MEDIA_ANCHOR: &str = "media-owner";
pub(super) const SETTINGS_ANCHOR: &str = "settings-owner";
const MAX_MANIFEST_BYTES: u64 = 128 * 1024;
static NEXT_STAGE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Item {
    #[serde(with = "native_name")]
    pub(super) name: OsString,
    pub(super) fingerprint: Fingerprint,
}

mod native_name {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(name: &OsStr, serializer: S) -> Result<S::Ok, S::Error> {
        RecordedPath(PathBuf::from(name)).serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<OsString, D::Error> {
        let RecordedPath(path) = RecordedPath::deserialize(input)?;
        if entry_name(&path).ok() != Some(path.as_os_str()) {
            return Err(serde::de::Error::custom(
                "expected a single native filename",
            ));
        }
        Ok(path.into_os_string())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct CopyPlan {
    pub(super) media: Item,
    pub(super) sidecar: Option<Item>,
}

impl CopyPlan {
    pub(super) fn new(name: OsString, files: &PreparedFiles) -> Self {
        let sidecar = files.sidecar.as_ref().map(|file| Item {
            name: Path::new(&name).with_extension("json").into_os_string(),
            fingerprint: file.fingerprint.clone(),
        });
        Self {
            media: Item {
                name,
                fingerprint: files.media.fingerprint.clone(),
            },
            sidecar,
        }
    }

    fn valid(&self) -> bool {
        let name = Path::new(&self.media.name);
        crate::media::MediaKind::from_path(name).is_some()
            && self.sidecar.as_ref().is_none_or(|sidecar| {
                crate::media::MediaKind::from_path(name) == Some(crate::media::MediaKind::Video)
                    && name.with_extension("json").as_os_str() == sidecar.name
            })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct UndoPlan {
    files: Vec<Item>,
    payload: Node,
}

impl UndoPlan {
    #[cfg(any(target_os = "macos", test))]
    pub(super) fn new(payload: &Folder, files: Vec<Item>) -> Result<Self, OperationError> {
        Ok(Self {
            files,
            payload: Node::inspect(payload)?,
        })
    }

    fn valid(&self) -> bool {
        match self.files.as_slice() {
            [media] => crate::media::MediaKind::from_path(Path::new(&media.name)).is_some(),
            [media, sidecar] => {
                let name = Path::new(&media.name);
                crate::media::MediaKind::from_path(name) == Some(crate::media::MediaKind::Video)
                    && name.with_extension("json").as_os_str() == sidecar.name
            }
            _ => false,
        }
    }
}

/// Every move out of or into the staging directory is preceded by a durable intent.
/// If the process exits during a move, the pinned inode or the private payload indicates
/// which names must be restored. We never remove an unrelated destination entry.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "state", content = "plan", rename_all = "snake_case")]
pub(super) enum State {
    Preparing,
    Copy(CopyPlan),
    Undo(UndoPlan),
    TrashReady(UndoPlan),
    Settled,
}

#[derive(Deserialize, Serialize)]
struct Manifest {
    version: u8,
    stage: Node,
    destination: Node,
    state: State,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
struct Node {
    device: u64,
    inode: u64,
}

impl Node {
    fn inspect(folder: &Folder) -> Result<Self, OperationError> {
        let metadata = at(
            folder.fd.metadata(),
            &folder.path,
            "inspect staging identity",
        )?;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
}

pub(super) struct Stage<'a> {
    pub(super) folder: Folder,
    parent: &'a Folder,
    name: OsString,
}

impl<'a> Stage<'a> {
    pub(super) fn create(parent: &'a Folder) -> Result<Self, OperationError> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let name = loop {
            let sequence = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
            let name = OsString::from(format!(
                "{PREFIX}{stamp:x}-{:x}-{sequence:x}",
                std::process::id()
            ));
            match unix::mkdirat(&parent.fd, &name, Mode::RWXU) {
                Ok(()) => break name,
                Err(error) if is_exists(&io::Error::from(error)) => continue,
                Err(error) => {
                    return at(
                        Err(error),
                        &parent.path.join(name),
                        "create media staging folder",
                    );
                }
            }
        };
        let stage = Self::open(parent, name)?;
        let result = stage
            .record(State::Preparing)
            .and_then(|()| stage.folder.sync())
            .and_then(|()| parent.sync());
        if let Err(error) = result {
            return super::finish::<()>(Err(error), stage.cleanup()).map(|_| stage);
        }
        Ok(stage)
    }

    fn open(parent: &'a Folder, name: OsString) -> Result<Self, OperationError> {
        let folder = parent.open_child(&name)?;
        let metadata = at(
            folder.fd.metadata(),
            &folder.path,
            "inspect private staging folder",
        )?;
        if metadata.mode() & 0o077 != 0 || metadata.uid() != rustix::process::geteuid().as_raw() {
            return changed(
                &folder.path,
                "recover media staging at",
                "the staging folder has unverified ownership or permissions",
            );
        }
        Ok(Self {
            folder,
            parent,
            name,
        })
    }

    pub(super) fn verify(&self) -> Result<(), OperationError> {
        let current = Self::open(self.parent, self.name.clone())?;
        if Node::inspect(&current.folder)? != Node::inspect(&self.folder)? {
            return changed(
                &self.folder.path,
                "verify media staging at",
                "the staging folder was replaced",
            );
        }
        Ok(())
    }

    #[cfg(any(target_os = "macos", test))]
    pub(super) fn create_payload(&self) -> Result<Folder, OperationError> {
        at(
            unix::mkdirat(&self.folder.fd, PAYLOAD, Mode::RWXU),
            &self.folder.path.join(PAYLOAD),
            "create staging folder for Trash",
        )?;
        self.folder.open_child(OsStr::new(PAYLOAD))
    }

    #[cfg(any(target_os = "macos", test))]
    pub(super) fn verify_payload(
        &self,
        payload: &Folder,
        count: usize,
    ) -> Result<(), OperationError> {
        let current = self.folder.open_child(OsStr::new(PAYLOAD))?;
        if Node::inspect(&current)? != Node::inspect(payload)? {
            return changed(
                &payload.path,
                "verify staged items",
                "the Trash staging folder was replaced",
            );
        }
        let mut actual = 0;
        for entry in payload.entries()? {
            let entry = at(entry, &payload.path, "inspect staged Trash entries in")?;
            if !matches!(entry.file_name().to_bytes(), b"." | b"..") {
                actual += 1;
            }
        }
        if actual != count {
            return changed(
                &payload.path,
                "verify staged items",
                "the Trash staging folder has unexpected entries",
            );
        }
        Ok(())
    }

    pub(super) fn anchor(&self, source: &str, anchor: &str) -> Result<(), OperationError> {
        at(
            unix::linkat(
                &self.folder.fd,
                source,
                &self.folder.fd,
                anchor,
                AtFlags::empty(),
            ),
            &self.folder.path.join(anchor),
            "pin staged file identity",
        )
    }

    pub(super) fn record(&self, state: State) -> Result<(), OperationError> {
        self.verify()?;
        let manifest = Manifest {
            version: 1,
            stage: Node::inspect(&self.folder)?,
            destination: Node::inspect(self.parent)?,
            state,
        };
        let destination = self.folder.path.join(MANIFEST);
        let bytes = at(
            serde_json::to_vec(&manifest),
            &destination,
            "encode media recovery record",
        )?;
        let mut file = self.folder.create_file(OsStr::new(NEXT_MANIFEST))?;
        at(
            file.write_all(&bytes),
            &destination,
            "write media recovery record",
        )?;
        at(file.sync_all(), &destination, "flush media recovery record")?;
        at(
            unix::renameat(&self.folder.fd, NEXT_MANIFEST, &self.folder.fd, MANIFEST),
            &destination,
            "publish media recovery record",
        )
    }

    fn read(&self) -> Result<State, OperationError> {
        self.verify()?;
        let path = self.folder.path.join(MANIFEST);
        let manifest = self.folder.open_entry(OsStr::new(MANIFEST))?;
        if manifest.metadata.len() > MAX_MANIFEST_BYTES
            || manifest.metadata.uid() != rustix::process::geteuid().as_raw()
            || manifest.metadata.mode() & 0o077 != 0
        {
            return changed(
                &path,
                "verify media staging record at",
                "unrecognized staging record",
            );
        }
        let mut bytes = Vec::new();
        at(
            (&manifest.file)
                .take(MAX_MANIFEST_BYTES + 1)
                .read_to_end(&mut bytes),
            &path,
            "read media recovery record",
        )?;
        manifest.verify(&self.folder, OsStr::new(MANIFEST))?;
        let manifest: Manifest = at(
            serde_json::from_slice(&bytes),
            &path,
            "decode media recovery record",
        )?;
        let valid_plan = match &manifest.state {
            State::Copy(plan) => plan.valid(),
            State::Undo(plan) | State::TrashReady(plan) => plan.valid(),
            State::Preparing | State::Settled => true,
        };
        if manifest.version != 1
            || manifest.stage != Node::inspect(&self.folder)?
            || manifest.destination != Node::inspect(self.parent)?
            || !valid_plan
        {
            return changed(
                &path,
                "verify media recovery record",
                "unrecognized transaction or ownership",
            );
        }
        Ok(manifest.state)
    }

    pub(super) fn recover(&self, reporter: &mut Reporter) -> Result<(), OperationError> {
        let result = reporter.finish_cleanup(|reporter| {
            if self.folder.entry_type(OsStr::new(MANIFEST))?.is_none() {
                return self.recover_uninitialized();
            }
            let state = self.read()?;
            match &state {
                State::Copy(plan) => self.rollback_copy(plan, reporter)?,
                State::Undo(plan) => self.rollback_undo(plan, false, reporter)?,
                State::TrashReady(plan) => self.rollback_undo(plan, true, reporter)?,
                State::Preparing | State::Settled => {}
            }
            if !matches!(state, State::Preparing | State::Settled) {
                self.folder
                    .remove(OsStr::new(NEXT_MANIFEST), AtFlags::empty())?;
                self.record(State::Settled)?;
                self.folder.sync()?;
            }
            self.cleanup()
        });
        result.map_err(|error| {
            super::combined(
                error,
                OperationError::Filesystem {
                    action: "complete recovery of media staging at",
                    path: self.folder.path.clone(),
                    source: io::Error::other("staged entries were preserved"),
                },
            )
        })
    }

    fn recover_uninitialized(&self) -> Result<(), OperationError> {
        // A crash can precede the first manifest rename or follow removal of the last
        // manifest. Neither case can leave a payload or an ownership anchor in the folder.
        let mut uncommitted = None;
        for entry in self.folder.entries()? {
            let entry = at(
                entry,
                &self.folder.path,
                "inspect incomplete media staging at",
            )?;
            match entry.file_name().to_bytes() {
                b"." | b".." => {}
                name if name == NEXT_MANIFEST.as_bytes() => {
                    let file = self.folder.open_entry(OsStr::new(NEXT_MANIFEST))?;
                    if file.metadata.uid() != rustix::process::geteuid().as_raw()
                        || file.metadata.mode() & 0o077 != 0
                    {
                        return changed(
                            &file.path,
                            "recover initial media staging record",
                            "the record's ownership is unknown",
                        );
                    }
                    uncommitted = Some(file);
                }
                _ => {
                    return changed(
                        &self.folder.path,
                        "recover incomplete media staging at",
                        "the transaction record is missing",
                    );
                }
            }
        }
        if let Some(record) = uncommitted {
            let name = OsStr::new(NEXT_MANIFEST);
            record.verify(&self.folder, name)?;
            self.folder.remove(name, AtFlags::empty())?;
        }
        self.remove_empty()
    }

    pub(super) fn publish(&self, entry: &str, name: &OsStr) -> Result<bool, OperationError> {
        self.verify()?;
        let published =
            rename_exclusive_at(&self.folder.fd, OsStr::new(entry), &self.parent.fd, name);
        match published {
            Err(error) if is_exists(&error) => Ok(false),
            result => {
                at(
                    result,
                    &self.parent.path.join(name),
                    "publish media output at",
                )?;
                Ok(true)
            }
        }
    }

    pub(super) fn rollback_copy(
        &self,
        plan: &CopyPlan,
        reporter: &mut Reporter,
    ) -> Result<(), OperationError> {
        reporter.finish_cleanup(|reporter| {
            self.reclaim_copy(&plan.media, MEDIA, MEDIA_ANCHOR, reporter)?;
            if let Some(settings) = &plan.sidecar {
                self.reclaim_copy(settings, SETTINGS, SETTINGS_ANCHOR, reporter)?;
            }
            Ok(())
        })
    }

    fn reclaim_copy(
        &self,
        output: &Item,
        staged: &str,
        anchor: &str,
        reporter: &mut Reporter,
    ) -> Result<(), OperationError> {
        let staged = OsStr::new(staged);
        let anchor = self.folder.open_entry(OsStr::new(anchor))?;
        if !output.fingerprint.matches_metadata(&anchor.metadata) {
            return changed(
                &anchor.path,
                "verify staged ownership",
                "the recovery anchor changed",
            );
        }
        let mut buffer = vec![0; COPY_BUFFER_SIZE];
        if self.folder.entry_type(staged)?.is_some() {
            // Our output is still private. Any competing destination name belongs to somebody else.
            let mut original = self.folder.open_entry(staged)?;
            return original.verify_fingerprint(
                &self.folder,
                staged,
                &output.fingerprint,
                reporter,
                &mut buffer,
            );
        }

        let mut published = self.parent.open_entry(&output.name).map_err(|failure| {
            super::combined(
                failure,
                OperationError::Filesystem {
                    action: "recover private media staging at",
                    path: self.folder.path.clone(),
                    source: io::Error::other("the published output could not be verified"),
                },
            )
        })?;
        published.verify_fingerprint(
            self.parent,
            &output.name,
            &output.fingerprint,
            reporter,
            &mut buffer,
        )?;
        self.verify()?;
        at(
            rename_exclusive_at(&self.parent.fd, &output.name, &self.folder.fd, staged),
            &published.path,
            "return published media to private staging",
        )?;
        let mut restored = self.folder.open_entry(staged)?;
        if let Err(failure) = restored.verify_fingerprint(
            &self.folder,
            staged,
            &output.fingerprint,
            reporter,
            &mut buffer,
        ) {
            let put_back = restored.verify(&self.folder, staged).and_then(|()| {
                at(
                    rename_exclusive_at(&self.folder.fd, staged, &self.parent.fd, &output.name),
                    &restored.path,
                    "restore changed entry from staging at",
                )
            });
            return match put_back {
                Ok(()) => Err(failure),
                Err(error) => Err(super::combined(failure, error)),
            };
        }
        self.parent.sync()?;
        self.folder.sync()
    }

    fn rollback_undo(
        &self,
        plan: &UndoPlan,
        trash_ready: bool,
        reporter: &mut Reporter,
    ) -> Result<(), OperationError> {
        let payload_name = OsStr::new(PAYLOAD);
        let payload = match self.folder.entry_type(payload_name)? {
            Some(FileType::Directory) => self.folder.open_child(payload_name)?,
            None if trash_ready && plan.files.len() == 2 => return Ok(()),
            _ => {
                return changed(
                    &self.folder.path.join(PAYLOAD),
                    "recover interrupted undo at",
                    "the Trash staging folder is unavailable",
                );
            }
        };
        if Node::inspect(&payload)? != plan.payload {
            return changed(
                &payload.path,
                "recover interrupted undo at",
                "the Trash staging folder was replaced",
            );
        }
        let mut buffer = vec![0; COPY_BUFFER_SIZE];
        let mut failure = None;
        for output in plan.files.iter().rev() {
            if let Err(error) = self.restore_undo_entry(
                &payload,
                output,
                trash_ready && plan.files.len() == 1,
                reporter,
                &mut buffer,
            ) {
                failure = super::join_warnings(failure, Some(error));
            }
        }
        failure.map_or(Ok(()), Err)
    }

    fn restore_undo_entry(
        &self,
        payload: &Folder,
        output: &Item,
        single_trash_ready: bool,
        reporter: &mut Reporter,
        buffer: &mut [u8],
    ) -> Result<(), OperationError> {
        let name = &output.name;
        if payload.entry_type(name)?.is_none() {
            if self.parent.entry_type(name)?.is_some() || single_trash_ready {
                // This entry is still public, was restored earlier, or was handed to Trash.
                return Ok(());
            }
            return changed(
                &payload.path.join(name),
                "recover interrupted media undo",
                "the file is missing from both staging and its original location",
            );
        }
        let mut entry = payload.open_entry(name)?;
        entry.verify_fingerprint(payload, name, &output.fingerprint, reporter, buffer)?;
        at(
            rename_exclusive_at(&payload.fd, name, &self.parent.fd, name),
            &entry.path,
            "restore staged file with its original name from",
        )?;
        let restored = self.parent.open_entry(name)?;
        if !output.fingerprint.matches_metadata(&restored.metadata) {
            at(
                rename_exclusive_at(&self.parent.fd, name, &payload.fd, name),
                &restored.path,
                "return changed entry to staging from",
            )?;
            return changed(
                &entry.path,
                "recover interrupted media undo",
                "the staged file changed during the move",
            );
        }
        self.parent.sync()?;
        payload.sync()
    }

    pub(super) fn cleanup(&self) -> Result<(), OperationError> {
        self.verify()?;
        // Limit cleanup to our known staging files. Never recursively remove a changed folder.
        for entry in self.folder.entries()? {
            let entry = at(entry, &self.folder.path, "inspect media staging at")?;
            let name = entry.file_name().to_bytes();
            match name {
                b"." | b".." => {}
                _ if name == PAYLOAD.as_bytes() => {
                    if self.folder.entry_type(OsStr::new(PAYLOAD))? != Some(FileType::Directory) {
                        return changed(
                            &self.folder.path.join(PAYLOAD),
                            "clean media staging",
                            "unexpected staging payload",
                        );
                    }
                }
                _ => {
                    let known = [
                        MEDIA,
                        MEDIA_ANCHOR,
                        SETTINGS,
                        SETTINGS_ANCHOR,
                        MANIFEST,
                        NEXT_MANIFEST,
                    ]
                    .iter()
                    .any(|known| known.as_bytes() == name);
                    if !known
                        || self.folder.entry_type(OsStr::from_bytes(name))?
                            != Some(FileType::RegularFile)
                    {
                        return changed(
                            &self.folder.path.join(OsStr::from_bytes(name)),
                            "clean media staging",
                            "unexpected staging entry",
                        );
                    }
                }
            }
        }
        self.folder
            .remove(OsStr::new(PAYLOAD), AtFlags::REMOVEDIR)?;
        for entry in [
            MEDIA,
            SETTINGS,
            MEDIA_ANCHOR,
            SETTINGS_ANCHOR,
            NEXT_MANIFEST,
            MANIFEST,
        ] {
            self.folder.remove(OsStr::new(entry), AtFlags::empty())?;
        }
        self.remove_empty()
    }

    fn remove_empty(&self) -> Result<(), OperationError> {
        self.folder.sync()?;
        self.verify()?;
        self.parent.remove(&self.name, AtFlags::REMOVEDIR)?;
        self.parent.sync()
    }
}

pub(super) fn recover_locked(
    destination: &Directory,
    reporter: &mut Reporter,
) -> Result<bool, OperationError> {
    let parent = &destination.location;
    let mut recovered = false;
    reporter.phase(MutationPhase::Recovering, None);
    for entry in parent.entries()? {
        reporter.check_cancelled()?;
        let entry = at(entry, &parent.path, "inspect folder for media staging")?;
        let name = entry.file_name().to_bytes();
        if let Some(suffix) = name.strip_prefix(PREFIX.as_bytes())
            && is_stage_name(suffix)
        {
            destination.verify()?;
            let stage = Stage::open(parent, OsStr::from_bytes(name).to_owned())?;
            stage.recover(reporter)?;
            recovered = true;
        }
    }
    Ok(recovered)
}

fn is_stage_name(suffix: &[u8]) -> bool {
    let mut parts = suffix.split(|byte| *byte == b'-');
    (0..3).all(|_| {
        parts
            .next()
            .is_some_and(|part| !part.is_empty() && part.iter().all(u8::is_ascii_hexdigit))
    }) && parts.next().is_none()
}
