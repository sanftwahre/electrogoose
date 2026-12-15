use super::{MutationOutcome, OperationError, Reporter, at};
use objc2::rc::autoreleasepool;
use objc2_foundation::{NSFileManager, NSURL};
use std::{
    ffi::{CStr, CString, OsStr},
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::NonNull,
};

pub(super) fn trash(path: &Path, reporter: &Reporter) -> Result<MutationOutcome, OperationError> {
    let absolute = at(std::path::absolute(path), path, "resolve path for Trash")?;
    let metadata = at(
        fs::symlink_metadata(&absolute),
        path,
        "inspect item for Trash",
    )?;
    let location = at(
        CString::new(absolute.as_os_str().as_bytes()).map_err(io::Error::from),
        path,
        "encode path for Trash",
    )?;

    autoreleasepool(|_| {
        // The filesystem representation keeps the path in native bytes and lives through the call.
        let url = unsafe {
            NSURL::fileURLWithFileSystemRepresentation_isDirectory_relativeToURL(
                NonNull::from(location.as_c_str()).cast(),
                metadata.is_dir(),
                None,
            )
        };
        let mut trashed_url = None;
        reporter.check_cancelled()?;
        at(
            NSFileManager::defaultManager()
                .trashItemAtURL_resultingItemURL_error(&url, Some(&mut trashed_url))
                .map_err(|error| io::Error::other(error.localizedDescription().to_string())),
            path,
            "move to Trash",
        )?;
        Ok(MutationOutcome {
            path: trashed_url.map(|url| {
                // The file URL owns this NUL-terminated representation. Copy it before dropping the URL.
                let location = unsafe { CStr::from_ptr(url.fileSystemRepresentation().as_ptr()) };
                PathBuf::from(OsStr::from_bytes(location.to_bytes()))
            }),
            cleanup_warning: None,
            history_warning: None,
            media: None,
        })
    })
}
