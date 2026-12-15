use super::{MutationOutcome, OperationError, Reporter};
use crate::media::{DirectoryIdentity, FileIdentity, MergeSelection};
use std::{
    fmt,
    path::{Path, PathBuf},
};

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod worker;

/// The immutable selection and folder identities captured when the copy was submitted.
#[derive(Debug)]
pub struct MediaCopyRequest {
    pub source: PathBuf,
    pub source_identity: FileIdentity,
    pub source_directory: DirectoryIdentity,
    pub destination: PathBuf,
    pub destination_directory: DirectoryIdentity,
    pub selection: MergeSelection,
}

/// Session-only authority to undo the outputs of one committed media copy.
#[derive(Clone)]
pub struct MediaUndoRecord {
    media: PathBuf,
    sidecar: Option<PathBuf>,
    directory: DirectoryIdentity,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    committed: std::sync::Arc<worker::CommittedFiles>,
}

impl fmt::Debug for MediaUndoRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaUndoRecord")
            .field("media", &self.media)
            .field("sidecar", &self.sidecar)
            .finish_non_exhaustive()
    }
}

impl MediaUndoRecord {
    pub fn media_path(&self) -> &Path {
        &self.media
    }

    pub fn sidecar_path(&self) -> Option<&Path> {
        self.sidecar.as_deref()
    }

    pub fn directory_identity(&self) -> &DirectoryIdentity {
        &self.directory
    }
}

#[derive(Debug)]
pub enum MediaMutationOutcome {
    Copied(MediaUndoRecord),
    AlreadyExists,
    Undone,
}

pub(super) fn copy(
    request: &MediaCopyRequest,
    reporter: &mut Reporter,
) -> Result<MutationOutcome, OperationError> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    return worker::copy(request, reporter);
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = reporter;
        super::unsupported(&request.destination, "copy media to")
    }
}

pub(super) fn undo(
    record: &MediaUndoRecord,
    reporter: &mut Reporter,
) -> Result<MutationOutcome, OperationError> {
    #[cfg(target_os = "macos")]
    return worker::undo(record, reporter, |path, reporter| {
        super::trash::trash(path, reporter).map(|_| ())
    });
    #[cfg(not(target_os = "macos"))]
    {
        let _ = reporter;
        #[cfg(target_os = "linux")]
        let _ = &record.committed;
        super::unsupported(record.media_path(), "undo media copy in")
    }
}

pub(super) fn recover(
    destination: &Path,
    identity: &DirectoryIdentity,
    reporter: &mut Reporter,
) -> Result<MutationOutcome, OperationError> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    return worker::recover(destination, identity, reporter);
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (identity, reporter);
        super::unsupported(destination, "recover media operations in")
    }
}
