mod journal;
#[cfg(test)]
mod tests;

use super::{
    super::{
        MutationPhase, at, entry_name, invalid_path,
        transfer::{
            COPY_BUFFER_SIZE, DIRECTORY_FLAGS, preserve_file_metadata, rename_exclusive_at,
            stream_file,
        },
    },
    DirectoryIdentity, FileIdentity, MediaCopyRequest, MediaMutationOutcome, MediaUndoRecord,
    MutationOutcome, OperationError, Reporter,
};
use crate::media::MediaKind;
use journal::{CopyPlan, Stage, State, recover_locked};
#[cfg(any(target_os = "macos", test))]
use journal::{Item, UndoPlan};
use rustix::fs::{self as unix, AtFlags, CWD, Dir, FileType, Mode, OFlags, Stat};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, Metadata, TryLockError},
    io::{self, Seek, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

const READ_ENTRY: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK);

struct Directory {
    requested: PathBuf,
    location: Folder,
    identity: DirectoryIdentity,
}

struct Folder {
    path: PathBuf,
    fd: File,
}

impl Directory {
    fn open(path: &Path, expected: &DirectoryIdentity) -> Result<Self, OperationError> {
        let absolute = at(fs::canonicalize(path), path, "resolve folder")?;
        let location = Folder::open(CWD, absolute.as_os_str(), absolute.clone())?;
        let folder = Self {
            requested: path.to_owned(),
            location,
            identity: expected.clone(),
        };
        if folder.location.identity()? != folder.identity {
            return changed(path, "use folder", "the folder was replaced");
        }
        folder.verify()?;
        Ok(folder)
    }

    fn verify(&self) -> Result<(), OperationError> {
        for path in [&self.requested, &self.location.path] {
            let metadata = at(fs::metadata(path), path, "recheck folder")?;
            if !metadata.is_dir() || DirectoryIdentity::from_metadata(&metadata) != self.identity {
                return changed(path, "use folder", "the folder changed");
            }
        }
        Ok(())
    }

    fn lock(&self, wait: bool, reporter: &Reporter) -> Result<bool, OperationError> {
        loop {
            reporter.check_cancelled()?;
            match self.location.fd.try_lock() {
                Ok(()) => {
                    self.verify()?;
                    return Ok(true);
                }
                Err(TryLockError::WouldBlock) if !wait => return Ok(false),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(25)),
                Err(TryLockError::Error(error)) => {
                    return at(
                        Err(error),
                        &self.location.path,
                        "lock folder for media operations",
                    );
                }
            }
        }
    }
}

impl Folder {
    fn open(
        parent: impl rustix::fd::AsFd,
        name: &OsStr,
        path: PathBuf,
    ) -> Result<Self, OperationError> {
        let fd = at(
            unix::openat(
                parent,
                name,
                DIRECTORY_FLAGS | OFlags::NOFOLLOW,
                Mode::empty(),
            ),
            &path,
            "open folder",
        )?;
        Ok(Self {
            path,
            fd: File::from(fd),
        })
    }

    fn open_child(&self, name: &OsStr) -> Result<Self, OperationError> {
        Self::open(&self.fd, name, self.path.join(name))
    }

    fn identity(&self) -> Result<DirectoryIdentity, OperationError> {
        at(self.fd.metadata(), &self.path, "inspect open folder")
            .map(|metadata| DirectoryIdentity::from_metadata(&metadata))
    }

    fn entry_type(&self, name: &OsStr) -> Result<Option<FileType>, OperationError> {
        Ok(self
            .stat(name)?
            .map(|stat| FileType::from_raw_mode(stat.st_mode)))
    }

    fn stat(&self, name: &OsStr) -> Result<Option<Stat>, OperationError> {
        match unix::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => Ok(Some(stat)),
            Err(error) if error == rustix::io::Errno::NOENT => Ok(None),
            Err(error) => at(Err(error), &self.path.join(name), "inspect entry"),
        }
    }

    fn open_entry(&self, name: &OsStr) -> Result<Opened, OperationError> {
        let path = self.path.join(name);
        if self
            .entry_type(name)?
            .is_some_and(|kind| kind != FileType::RegularFile)
        {
            return invalid_path(&path, "expected a regular file");
        }
        let fd = at(
            unix::openat(&self.fd, name, READ_ENTRY, Mode::empty()),
            &path,
            "open media file",
        )?;
        let file = File::from(fd);
        let metadata = at(file.metadata(), &path, "inspect open media file")?;
        if !metadata.is_file() {
            return invalid_path(&path, "expected a regular file");
        }
        let identity = FileIdentity::from_metadata(&metadata);
        Ok(Opened {
            path,
            file,
            metadata,
            identity,
        })
    }

    fn create_file(&self, name: &OsStr) -> Result<File, OperationError> {
        at(
            unix::openat(
                &self.fd,
                name,
                OFlags::CREATE | OFlags::EXCL | OFlags::RDWR | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            ),
            &self.path.join(name),
            "create staged file",
        )
        .map(File::from)
    }

    fn entries(&self) -> Result<Dir, OperationError> {
        at(Dir::read_from(&self.fd), &self.path, "read folder")
    }

    fn sync(&self) -> Result<(), OperationError> {
        at(self.fd.sync_all(), &self.path, "flush folder changes in")
    }

    fn remove(&self, name: &OsStr, flags: AtFlags) -> Result<(), OperationError> {
        match unix::unlinkat(&self.fd, name, flags) {
            Ok(()) => Ok(()),
            Err(error) if error == rustix::io::Errno::NOENT => Ok(()),
            Err(error) => at(Err(error), &self.path.join(name), "remove staging entry"),
        }
    }
}

struct Opened {
    path: PathBuf,
    file: File,
    metadata: Metadata,
    identity: FileIdentity,
}

impl Opened {
    fn verify(&self, folder: &Folder, name: &OsStr) -> Result<(), OperationError> {
        let descriptor = at(self.file.metadata(), &self.path, "recheck open media file")?;
        let current = folder.open_entry(name)?;
        if FileIdentity::from_metadata(&descriptor) != self.identity
            || current.identity != self.identity
        {
            return changed(
                &self.path,
                "verify media file",
                "the file changed during the operation",
            );
        }
        Ok(())
    }

    fn hash(
        &mut self,
        reporter: &mut Reporter,
        buffer: &mut [u8],
    ) -> Result<[u8; 32], OperationError> {
        at(self.file.rewind(), &self.path, "rewind media file")?;
        let mut digest = Sha256::new();
        stream_file(
            &mut self.file,
            &self.path,
            self.metadata.len(),
            reporter,
            buffer,
            |chunk| {
                digest.update(chunk);
                Ok(())
            },
        )?;
        Ok(digest.finalize().into())
    }

    fn verify_fingerprint(
        &mut self,
        folder: &Folder,
        name: &OsStr,
        expected: &Fingerprint,
        reporter: &mut Reporter,
        buffer: &mut [u8],
    ) -> Result<(), OperationError> {
        if !expected.matches_metadata(&self.metadata)
            || self.hash(reporter, buffer)? != expected.digest
        {
            return changed(
                &self.path,
                "verify media bytes",
                "the file was replaced or edited",
            );
        }
        self.verify(folder, name)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
struct Fingerprint {
    device: u64,
    inode: u64,
    size: u64,
    mode: u32,
    modified_seconds: i64,
    modified_nanoseconds: i64,
    digest: [u8; 32],
}

impl Fingerprint {
    fn new(metadata: &Metadata, digest: [u8; 32]) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.size(),
            mode: metadata.mode(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
            digest,
        }
    }

    fn matches_metadata(&self, metadata: &Metadata) -> bool {
        metadata.is_file() && *self == Self::new(metadata, self.digest)
    }
}

#[derive(Debug)]
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(super) struct CommittedFiles {
    media: CommittedFile,
    sidecar: Option<CommittedFile>,
}

#[derive(Debug)]
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
struct CommittedFile {
    fingerprint: Fingerprint,
    expected: Mutex<ExpectedFile>,
}

#[derive(Debug)]
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
struct ExpectedFile {
    // A failed undo can restore this inode with a new ctime. Track which files were relocated
    // so a retry still verifies the original node, modification time, permissions and bytes.
    identity: FileIdentity,
    relocated: bool,
}

fn changed<T>(
    path: &Path,
    action: &'static str,
    message: &'static str,
) -> Result<T, OperationError> {
    at(Err(io::Error::other(message)), path, action)
}

fn is_exists(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::AlreadyExists || error.kind() == io::ErrorKind::DirectoryNotEmpty
}

fn combined(failure: OperationError, cleanup: OperationError) -> OperationError {
    OperationError::Cleanup {
        failure: Box::new(failure),
        cleanup: Box::new(cleanup),
    }
}

fn finish<T>(
    result: Result<T, OperationError>,
    cleanup: Result<(), OperationError>,
) -> Result<(T, Option<OperationError>), OperationError> {
    match (result, cleanup) {
        (Ok(value), cleanup) => Ok((value, cleanup.err())),
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(cleanup)) => Err(combined(error, cleanup)),
    }
}

pub(super) fn recover(
    path: &Path,
    identity: &DirectoryIdentity,
    reporter: &mut Reporter,
) -> Result<MutationOutcome, OperationError> {
    let destination = Directory::open(path, identity)?;
    let recovered = destination.lock(false, reporter)? && recover_locked(&destination, reporter)?;
    Ok(MutationOutcome {
        path: recovered.then_some(destination.location.path),
        cleanup_warning: None,
        history_warning: None,
        media: None,
    })
}

pub(super) fn copy(
    request: &MediaCopyRequest,
    reporter: &mut Reporter,
) -> Result<MutationOutcome, OperationError> {
    let name = entry_name(&request.source)?;
    let kind = MediaKind::from_path(&request.source)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "select a photo or video"));
    let kind = at(kind, &request.source, "copy media file")?;
    let parent = request
        .source
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let source = Directory::open(parent, &request.source_directory)?;
    let destination = Directory::open(&request.destination, &request.destination_directory)?;
    if source.identity == destination.identity {
        return invalid_path(&request.destination, "Source and Destination match");
    }
    let mut input = source.location.open_entry(name)?;
    if input.identity != request.source_identity {
        return changed(
            &request.source,
            "copy media file",
            "the selected file changed",
        );
    }
    destination.lock(true, reporter)?;
    recover_locked(&destination, reporter)?;
    let sidecar_required = kind == MediaKind::Video
        && !matches!(request.selection, crate::media::MergeSelection::Default);
    let mut buffer = vec![0; COPY_BUFFER_SIZE];
    let mut selection = CopySelection {
        input: &mut input,
        source: &source,
        destination: &destination,
        name,
        kind,
        sidecar_required,
    };
    let mut number = 0;
    let first = loop {
        let candidate = selection.candidate(number, reporter, &mut buffer)?;
        match candidate {
            Candidate::Duplicate(path) => return Ok(duplicate(path)),
            Candidate::Available(name) => break name,
            Candidate::Occupied => number = next_number(number, &destination.location.path)?,
        }
    };

    let settings = if kind == MediaKind::Video {
        at(
            request.selection.sidecar().map_err(io::Error::other),
            &request.source,
            "validate merge settings for",
        )?
    } else {
        None
    };
    let stage = Stage::create(&destination.location)?;
    let result = selection.copy_staged(
        &stage,
        settings.as_deref(),
        first,
        number,
        reporter,
        &mut buffer,
    );
    let cleanup = match &result {
        Ok(_) => stage.cleanup(),
        Err(_) => stage.recover(reporter),
    };
    let (result, warning) = finish(result, cleanup)?;
    match result {
        CopyResult::Duplicate(path) => {
            let mut outcome = duplicate(path);
            outcome.cleanup_warning = warning;
            Ok(outcome)
        }
        CopyResult::Published(published) => {
            let PublishedFiles {
                plan,
                files,
                commit_warning,
            } = *published;
            let media = destination.location.path.join(&plan.media.name);
            let sidecar = plan
                .sidecar
                .as_ref()
                .map(|item| destination.location.path.join(&item.name));
            let mut warning = join_warnings(commit_warning, warning);
            let committed = CommittedFiles {
                media: files.media.record(&media, &mut warning),
                sidecar: files
                    .sidecar
                    .zip(sidecar.as_ref())
                    .map(|(file, path)| file.record(path, &mut warning)),
            };
            let record = MediaUndoRecord {
                media: media.clone(),
                sidecar,
                directory: destination.identity,
                committed: Arc::new(committed),
            };
            let mut outcome = MutationOutcome::at(media);
            outcome.media = Some(MediaMutationOutcome::Copied(record));
            outcome.cleanup_warning = warning;
            Ok(outcome)
        }
    }
}

fn duplicate(path: PathBuf) -> MutationOutcome {
    let mut outcome = MutationOutcome::at(path);
    outcome.media = Some(MediaMutationOutcome::AlreadyExists);
    outcome
}

fn next_number(number: u32, destination: &Path) -> Result<u32, OperationError> {
    at(
        number
            .checked_add(1)
            .ok_or_else(|| io::Error::other("no unused media filename")),
        destination,
        "find filename in",
    )
}

fn join_warnings(
    first: Option<OperationError>,
    second: Option<OperationError>,
) -> Option<OperationError> {
    match (first, second) {
        (Some(first), Some(second)) => Some(combined(first, second)),
        (warning, None) | (None, warning) => warning,
    }
}

enum Candidate {
    Duplicate(PathBuf),
    Available(OsString),
    Occupied,
}

struct CopySelection<'a> {
    input: &'a mut Opened,
    source: &'a Directory,
    destination: &'a Directory,
    name: &'a OsStr,
    kind: MediaKind,
    sidecar_required: bool,
}

impl CopySelection<'_> {
    fn verify(&self) -> Result<(), OperationError> {
        self.source.verify()?;
        self.destination.verify()?;
        self.input.verify(&self.source.location, self.name)
    }

    fn candidate(
        &mut self,
        number: u32,
        reporter: &mut Reporter,
        buffer: &mut [u8],
    ) -> Result<Candidate, OperationError> {
        self.verify()?;
        reporter.check_cancelled()?;
        let candidate = numbered(self.name, number);
        let folder = &self.destination.location;
        if let Some(kind) = folder.entry_type(&candidate)? {
            if number == 0 && kind == FileType::RegularFile {
                let mut existing = folder.open_entry(&candidate)?;
                reporter.phase(
                    MutationPhase::Hashing,
                    self.input
                        .metadata
                        .len()
                        .checked_add(existing.metadata.len()),
                );
                let source_digest = self.input.hash(reporter, buffer)?;
                let existing_digest = existing.hash(reporter, buffer)?;
                #[cfg(test)]
                tests::during_comparison(&self.input.path, &existing.path);
                self.verify()?;
                existing.verify(folder, &candidate)?;
                reporter.check_cancelled()?;
                if source_digest == existing_digest {
                    return Ok(Candidate::Duplicate(existing.path));
                }
            }
            return Ok(Candidate::Occupied);
        }
        if self.stem_conflict(&candidate, None, reporter)? {
            return Ok(Candidate::Occupied);
        }
        Ok(Candidate::Available(candidate))
    }

    fn stem_conflict(
        &self,
        candidate: &OsStr,
        own_sidecar: Option<&Fingerprint>,
        reporter: &Reporter,
    ) -> Result<bool, OperationError> {
        if self.kind != MediaKind::Video {
            return Ok(false);
        }
        let folder = &self.destination.location;
        let filename = Path::new(candidate);
        let json = filename.with_extension("json");
        if folder.entry_type(json.as_os_str())?.is_some() {
            match own_sidecar {
                Some(own)
                    if own.matches_metadata(&folder.open_entry(json.as_os_str())?.metadata) => {}
                _ => return Ok(true),
            }
        } else if own_sidecar.is_some() {
            return changed(
                &folder.path.join(json),
                "verify published settings",
                "the sidecar went missing",
            );
        }
        if !self.sidecar_required {
            return Ok(false);
        }
        for entry in folder.entries()? {
            reporter.check_cancelled()?;
            let entry = at(entry, &folder.path, "read sibling name")?;
            let sibling = OsStr::from_bytes(entry.file_name().to_bytes());
            let sibling_path = Path::new(sibling);
            let Some(extension) = sibling_path.extension() else {
                continue;
            };
            // The filesystem performs the case and Unicode-equivalence comparison. Unknown
            // extensions reserve a stem too because Compy's video extensions are configurable.
            let lookup = filename.with_extension(extension);
            if lookup == filename || known_nonvideo(extension, sibling_path) {
                continue;
            }
            let Some(alias) = folder.stat(lookup.as_os_str())? else {
                continue;
            };
            if FileType::from_raw_mode(alias.st_mode) != FileType::Directory
                && folder.stat(sibling)?.is_some_and(|entry| {
                    entry.st_dev == alias.st_dev && entry.st_ino == alias.st_ino
                })
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn copy_staged(
        &mut self,
        stage: &Stage<'_>,
        sidecar: Option<&[u8]>,
        mut candidate: OsString,
        mut number: u32,
        reporter: &mut Reporter,
        buffer: &mut [u8],
    ) -> Result<CopyResult, OperationError> {
        let files = PreparedFiles::write(stage, self.input, sidecar, reporter, buffer)?;
        loop {
            reporter.phase(MutationPhase::Publishing, None);
            let plan = CopyPlan::new(candidate, &files);
            stage.record(State::Copy(plan.clone()))?;
            stage.folder.sync()?;
            self.verify()?;
            reporter.check_cancelled()?;
            #[cfg(test)]
            tests::before_publish(&self.destination.location.path, &plan, false);
            match self.publish(stage, &plan, reporter, buffer)? {
                true => {
                    // Once the commit marker has replaced the in-progress manifest, both
                    // outputs are committed. A later staging flush is a cleanup warning.
                    reporter.check_cancelled()?;
                    stage.record(State::Settled)?;
                    return Ok(CopyResult::Published(Box::new(PublishedFiles {
                        plan,
                        files,
                        commit_warning: stage.folder.sync().err(),
                    })));
                }
                false => {
                    stage.rollback_copy(&plan, reporter)?;
                    // The previous attempt is fully rolled back before another candidate can
                    // publish. A collision at the original name still qualifies for hashing.
                    stage.record(State::Preparing)?;
                    stage.folder.sync()?;
                }
            }
            loop {
                match self.candidate(number, reporter, buffer)? {
                    Candidate::Duplicate(path) => return Ok(CopyResult::Duplicate(path)),
                    Candidate::Available(next) => {
                        candidate = next;
                        break;
                    }
                    Candidate::Occupied => {
                        number = next_number(number, &self.destination.location.path)?
                    }
                }
            }
        }
    }

    fn publish(
        &self,
        stage: &Stage<'_>,
        plan: &CopyPlan,
        reporter: &mut Reporter,
        buffer: &mut [u8],
    ) -> Result<bool, OperationError> {
        let folder = &self.destination.location;
        if folder.entry_type(&plan.media.name)?.is_some()
            || self.stem_conflict(&plan.media.name, None, reporter)?
        {
            return Ok(false);
        }
        if let Some(sidecar) = &plan.sidecar {
            self.verify()?;
            reporter.check_cancelled()?;
            if !stage.publish(journal::SETTINGS, &sidecar.name)? {
                return Ok(false);
            }
            folder.sync()?;
            #[cfg(test)]
            tests::before_publish(&folder.path, plan, true);
            self.verify()?;
            if self.stem_conflict(&plan.media.name, Some(&sidecar.fingerprint), reporter)? {
                return Ok(false);
            }
            let mut settings = folder.open_entry(&sidecar.name)?;
            settings.verify_fingerprint(
                folder,
                &sidecar.name,
                &sidecar.fingerprint,
                reporter,
                buffer,
            )?;
        }
        self.verify()?;
        reporter.check_cancelled()?;
        if !stage.publish(journal::MEDIA, &plan.media.name)? {
            return Ok(false);
        }
        let mut verified = Vec::with_capacity(2);
        for item in std::iter::once(&plan.media).chain(&plan.sidecar) {
            let mut current = folder.open_entry(&item.name)?;
            current.verify_fingerprint(folder, &item.name, &item.fingerprint, reporter, buffer)?;
            verified.push((&item.name, current));
        }
        folder.sync()?;
        stage.folder.sync()?;
        self.verify()?;
        if self.stem_conflict(
            &plan.media.name,
            plan.sidecar.as_ref().map(|item| &item.fingerprint),
            reporter,
        )? {
            return Ok(false);
        }
        for (name, file) in verified {
            file.verify(folder, name)?;
        }
        Ok(true)
    }
}

fn known_nonvideo(extension: &OsStr, path: &Path) -> bool {
    MediaKind::from_path(path) == Some(MediaKind::Photo)
        || [
            "json", "mp3", "wav", "flac", "aac", "m4a", "opus", "aiff", "txt", "md", "pdf",
        ]
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
}

fn numbered(original: &OsStr, number: u32) -> OsString {
    if number == 0 {
        return original.to_owned();
    }
    let path = Path::new(original);
    let mut name = path.file_stem().unwrap_or(original).to_owned();
    name.push("_");
    name.push(number.to_string());
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    name
}

enum CopyResult {
    Published(Box<PublishedFiles>),
    Duplicate(PathBuf),
}

struct PublishedFiles {
    plan: CopyPlan,
    files: PreparedFiles,
    commit_warning: Option<OperationError>,
}

struct PreparedFiles {
    media: PreparedFile,
    sidecar: Option<PreparedFile>,
}

struct PreparedFile {
    file: File,
    fingerprint: Fingerprint,
    identity: FileIdentity,
}

impl PreparedFile {
    fn new(file: File, path: &Path, digest: [u8; 32]) -> Result<Self, OperationError> {
        let metadata = at(file.metadata(), path, "inspect staged file")?;
        Ok(Self {
            file,
            fingerprint: Fingerprint::new(&metadata, digest),
            identity: FileIdentity::from_metadata(&metadata),
        })
    }

    fn record(self, path: &Path, warning: &mut Option<OperationError>) -> CommittedFile {
        let (identity, relocated) = match at(
            self.file.metadata(),
            path,
            "capture committed file identity",
        ) {
            Ok(metadata) if self.fingerprint.matches_metadata(&metadata) => {
                (FileIdentity::from_metadata(&metadata), warning.is_some())
            }
            result => {
                let error = result.err().unwrap_or_else(|| OperationError::Filesystem {
                    action: "capture committed file identity",
                    path: path.to_owned(),
                    source: io::Error::other("the output changed after publication"),
                });
                *warning = join_warnings(warning.take(), Some(error));
                (self.identity, false)
            }
        };
        CommittedFile {
            fingerprint: self.fingerprint,
            expected: Mutex::new(ExpectedFile {
                identity,
                relocated,
            }),
        }
    }
}

impl PreparedFiles {
    fn write(
        stage: &Stage<'_>,
        source: &mut Opened,
        sidecar: Option<&[u8]>,
        reporter: &mut Reporter,
        buffer: &mut [u8],
    ) -> Result<Self, OperationError> {
        let staged_path = stage.folder.path.join(journal::MEDIA);
        let mut file = stage.folder.create_file(OsStr::new(journal::MEDIA))?;
        let mut digest = Sha256::new();
        reporter.phase(MutationPhase::Copying, Some(source.metadata.len()));
        at(source.file.rewind(), &source.path, "rewind source file")?;
        stream_file(
            &mut source.file,
            &source.path,
            source.metadata.len(),
            reporter,
            buffer,
            |chunk| {
                digest.update(chunk);
                at(
                    file.write_all(chunk),
                    &staged_path,
                    "write staged media file",
                )
            },
        )?;
        preserve_file_metadata(
            &source.file,
            &source.path,
            &file,
            &staged_path,
            source.metadata.mode(),
        )?;
        stage.anchor(journal::MEDIA, journal::MEDIA_ANCHOR)?;
        let media = PreparedFile::new(file, &staged_path, digest.finalize().into())?;
        let sidecar = sidecar
            .map(|contents| {
                let name = OsStr::new(journal::SETTINGS);
                let path = stage.folder.path.join(name);
                let mut file = stage.folder.create_file(name)?;
                at(file.write_all(contents), &path, "write merge settings")?;
                at(file.sync_all(), &path, "flush merge settings")?;
                stage.anchor(journal::SETTINGS, journal::SETTINGS_ANCHOR)?;
                PreparedFile::new(file, &path, Sha256::digest(contents).into())
            })
            .transpose()?;
        stage.folder.sync()?;
        Ok(Self { media, sidecar })
    }
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn undo(
    record: &MediaUndoRecord,
    reporter: &mut Reporter,
    trash: impl FnOnce(&Path, &Reporter) -> Result<(), OperationError>,
) -> Result<MutationOutcome, OperationError> {
    let path = record.media_path();
    let folder_path = path
        .parent()
        .ok_or_else(|| io::Error::other("missing destination folder"));
    let folder_path = at(folder_path, path, "resolve undo destination for")?;
    let destination = Directory::open(folder_path, record.directory_identity())?;
    destination.lock(true, reporter)?;
    recover_locked(&destination, reporter)?;

    let records = std::iter::once((&record.media, &record.committed.media)).chain(
        record
            .sidecar
            .as_ref()
            .zip(record.committed.sidecar.as_ref()),
    );
    let mut buffer = vec![0; COPY_BUFFER_SIZE];
    let mut verified = Vec::with_capacity(2);
    reporter.phase(MutationPhase::Hashing, None);
    for (path, output) in records {
        let name = entry_name(path)?;
        let mut current = destination.location.open_entry(name)?;
        let mut expected = output
            .expected
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !output.fingerprint.matches_metadata(&current.metadata)
            || (current.identity != expected.identity && !expected.relocated)
            || current.hash(reporter, &mut buffer)? != output.fingerprint.digest
        {
            return changed(path, "undo media copy", "the file was replaced or edited");
        }
        current.verify(&destination.location, name)?;
        expected.identity = current.identity.clone();
        expected.relocated = false;
        verified.push((
            Item {
                name: name.to_owned(),
                fingerprint: output.fingerprint.clone(),
            },
            current,
            output,
        ));
    }
    destination.verify()?;
    reporter.check_cancelled()?;
    let stage = Stage::create(&destination.location)?;
    let result = (|| {
        reporter.phase(MutationPhase::Undoing, None);
        let payload = stage.create_payload()?;
        let plan = UndoPlan::new(
            &payload,
            verified.iter().map(|(item, _, _)| item.clone()).collect(),
        )?;
        stage.record(State::Undo(plan.clone()))?;
        stage.folder.sync()?;
        for (item, opened, output) in &verified {
            destination.verify()?;
            opened.verify(&destination.location, &item.name)?;
            reporter.check_cancelled()?;
            at(
                rename_exclusive_at(
                    &destination.location.fd,
                    &item.name,
                    &payload.fd,
                    &item.name,
                ),
                &opened.path,
                "stage file for Trash",
            )?;
            let relocated = payload.open_entry(&item.name)?;
            if !item.fingerprint.matches_metadata(&relocated.metadata) {
                // If a replacement raced the exclusive move, put that exact entry back when
                // possible. A failed restore leaves it in the private folder for recovery.
                restore_unexpected(&destination.location, &payload, item, &relocated)?;
                return changed(
                    &opened.path,
                    "undo media copy",
                    "the file was replaced during staging",
                );
            }
            output
                .expected
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .relocated = true;
        }
        destination.location.sync()?;
        payload.sync()?;
        stage.record(State::TrashReady(plan.clone()))?;
        stage.folder.sync()?;
        #[cfg(test)]
        tests::before_trash(&payload.path);
        let mut staged = Vec::with_capacity(verified.len());
        for (item, _, _) in &verified {
            let mut relocated = payload.open_entry(&item.name)?;
            relocated.verify_fingerprint(
                &payload,
                &item.name,
                &item.fingerprint,
                reporter,
                &mut buffer,
            )?;
            staged.push((&item.name, relocated));
        }
        destination.verify()?;
        stage.verify()?;
        stage.verify_payload(&payload, staged.len())?;
        for (name, relocated) in staged {
            relocated.verify(&payload, name)?;
        }
        reporter.check_cancelled()?;
        let trash_path = if let [(item, _, _)] = verified.as_slice() {
            payload.path.join(&item.name)
        } else {
            payload.path.clone()
        };
        trash(&trash_path, reporter)?;
        Ok(stage
            .record(State::Settled)
            .and_then(|()| stage.folder.sync())
            .err())
    })();
    let cleanup = match &result {
        Ok(_) => stage.cleanup(),
        Err(_) => stage.recover(reporter),
    };
    if result.is_err() && cleanup.is_ok() {
        for (item, _, output) in &verified {
            let mut expected = output
                .expected
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if expected.relocated
                && let Ok(current) = destination.location.open_entry(&item.name)
                && item.fingerprint.matches_metadata(&current.metadata)
            {
                expected.identity = current.identity;
                expected.relocated = false;
            }
        }
    }
    let (warning, cleanup) = finish(result, cleanup)?;
    let mut outcome = MutationOutcome::at(path.to_owned());
    outcome.media = Some(MediaMutationOutcome::Undone);
    outcome.cleanup_warning = join_warnings(warning, cleanup);
    Ok(outcome)
}

#[cfg(any(target_os = "macos", test))]
fn restore_unexpected(
    destination: &Folder,
    payload: &Folder,
    item: &Item,
    relocated: &Opened,
) -> Result<(), OperationError> {
    relocated.verify(payload, &item.name)?;
    at(
        rename_exclusive_at(&payload.fd, &item.name, &destination.fd, &item.name),
        &relocated.path,
        "restore replaced entry from staging at",
    )?;
    destination.sync()?;
    payload.sync()
}
