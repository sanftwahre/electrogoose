use super::{MutationOutcome, OperationError, Reporter, at, entry_name};
use rustix::{
    fd::{AsFd, BorrowedFd},
    fs::{self as unix, AtFlags, CWD, Dir, FileType, Mode, OFlags, RenameFlags, Stat},
};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{PermissionsExt, symlink},
    },
    path::Path,
};

pub(super) const COPY_BUFFER_SIZE: usize = 256 * 1024;
pub(super) const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);

pub(super) fn move_entry(source: &Path, destination: &Path) -> Result<(), OperationError> {
    let renamed = rename_exclusive(source, destination);
    let action = if renamed
        .as_ref()
        .is_err_and(|err| err.kind() == io::ErrorKind::CrossesDevices)
    {
        "move across volumes to"
    } else {
        "move or rename to"
    };
    at(renamed, destination, action)
}

fn rename_exclusive(source: &Path, destination: &Path) -> io::Result<()> {
    // A separate existence check cannot protect against a destination created by another app.
    rename_exclusive_at(CWD, source.as_os_str(), CWD, destination.as_os_str())
}

pub(super) fn rename_exclusive_at(
    source_folder: impl AsFd,
    source: &OsStr,
    destination_folder: impl AsFd,
    destination: &OsStr,
) -> io::Result<()> {
    unix::renameat_with(
        source_folder,
        source,
        destination_folder,
        destination,
        RenameFlags::NOREPLACE,
    )
    .map_err(Into::into)
}

pub(super) fn copy(
    source: &Path,
    destination: &Path,
    reporter: &mut Reporter,
) -> Result<MutationOutcome, OperationError> {
    let source_parent = parent(source);
    let source_dir = at(
        unix::open(source_parent, DIRECTORY_FLAGS, Mode::empty()),
        source_parent,
        "open source folder",
    )?;
    let source = SourceEntry::read(source_dir.as_fd(), source)?;
    let requested_parent = parent(destination);
    let destination_parent = at(
        fs::canonicalize(requested_parent),
        requested_parent,
        "resolve destination folder",
    )?;
    reject_existing_destination(destination)?;
    match source.kind() {
        FileType::Directory => {
            // Compare inode identity so aliases and case-insensitive paths also match.
            for ancestor in destination_parent.ancestors() {
                let stat = at(unix::stat(ancestor), ancestor, "inspect destination folder")?;
                if same_entry(&source.stat, &stat) {
                    return super::invalid_path(
                        destination,
                        "a folder cannot be copied into itself",
                    );
                }
            }
        }
        FileType::RegularFile => reporter.set_total(file_size(&source)?),
        _ => {}
    }
    staged(
        destination,
        &destination_parent,
        reporter,
        |path, stage, reporter| {
            let mut buffer = vec![0; COPY_BUFFER_SIZE];
            copy_entry(&source, path, stage, reporter, &mut buffer)
        },
    )
}

/// Build a file or tree privately on the destination volume, then publish without replacement.
pub(super) fn staged(
    destination: &Path,
    destination_parent: &Path,
    reporter: &mut Reporter,
    build: impl FnOnce(&Path, &Stat, &mut Reporter) -> Result<(), OperationError>,
) -> Result<MutationOutcome, OperationError> {
    let requested_parent = parent(destination);
    let destination_folder = at(
        unix::stat(destination_parent),
        requested_parent,
        "inspect destination folder",
    )?;
    reporter.check_cancelled()?;
    let stage = at(
        tempfile::Builder::new()
            .prefix(".electro-goose-copy-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(destination_parent),
        destination_parent,
        "create staging folder in",
    )?;
    let staged_entry = stage.path().join("item");
    let stage_stat = at(
        unix::stat(stage.path()),
        stage.path(),
        "inspect staging folder",
    );
    let copied = stage_stat.and_then(|stage_stat| {
        build(&staged_entry, &stage_stat, reporter)?;
        let current_folder = at(
            unix::stat(requested_parent),
            requested_parent,
            "recheck destination folder",
        )?;
        if !same_entry(&destination_folder, &current_folder) {
            return at(
                Err(io::Error::other(
                    "destination folder changed during the operation",
                )),
                destination,
                "publish at",
            );
        }
        reporter.check_cancelled()?;
        // Publish the finished tree atomically on the destination volume.
        let name = entry_name(destination)?;
        at(
            rename_exclusive(&staged_entry, &destination_parent.join(name)),
            destination,
            "publish at",
        )
    });
    let stage_path = stage.path().to_owned();
    let cleanup = at(stage.close(), &stage_path, "remove staging folder");
    match (copied, cleanup) {
        (Ok(()), cleanup) => Ok(MutationOutcome {
            path: Some(destination.to_owned()),
            cleanup_warning: cleanup.err(),
            history_warning: None,
            media: None,
        }),
        (Err(failure), Ok(())) => Err(failure),
        (Err(failure), Err(cleanup)) => Err(OperationError::Cleanup {
            failure: Box::new(failure),
            cleanup: Box::new(cleanup),
        }),
    }
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

pub(super) fn reject_existing_destination(path: &Path) -> Result<(), OperationError> {
    match fs::symlink_metadata(path) {
        Ok(_) => at(
            Err(io::Error::from(io::ErrorKind::AlreadyExists)),
            path,
            "create",
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => at(Err(error), path, "inspect destination"),
    }
}

struct SourceEntry<'a> {
    parent: BorrowedFd<'a>,
    name: &'a OsStr,
    path: &'a Path,
    stat: Stat,
}

impl<'a> SourceEntry<'a> {
    fn read(parent: BorrowedFd<'a>, path: &'a Path) -> Result<Self, OperationError> {
        let name = entry_name(path)?;
        let stat = at(
            unix::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW),
            path,
            "inspect source",
        )?;
        Ok(Self {
            parent,
            name,
            path,
            stat,
        })
    }

    fn kind(&self) -> FileType {
        FileType::from_raw_mode(self.stat.st_mode)
    }

    fn verify(&self, stat: &Stat) -> Result<(), OperationError> {
        if same_entry(&self.stat, stat)
            && self.stat.st_size == stat.st_size
            && self.stat.st_mtime == stat.st_mtime
            && self.stat.st_mtime_nsec == stat.st_mtime_nsec
            && self.stat.st_ctime == stat.st_ctime
            && self.stat.st_ctime_nsec == stat.st_ctime_nsec
        {
            return Ok(());
        }
        at(
            Err(io::Error::other("source changed during the copy")),
            self.path,
            "copy",
        )
    }
}

fn same_entry(first: &Stat, second: &Stat) -> bool {
    first.st_dev == second.st_dev && first.st_ino == second.st_ino
}

#[allow(
    clippy::useless_conversion,
    reason = "st_mode is u16 on macOS and u32 on Linux"
)]
fn mode_bits(stat: &Stat) -> u32 {
    u32::from(stat.st_mode)
}

fn copy_entry(
    source: &SourceEntry<'_>,
    destination: &Path,
    stage: &Stat,
    reporter: &mut Reporter,
    buffer: &mut [u8],
) -> Result<(), OperationError> {
    reporter.check_cancelled()?;
    match source.kind() {
        FileType::Directory => copy_directory(source, destination, stage, reporter, buffer),
        FileType::RegularFile => copy_file(source, destination, reporter, buffer),
        FileType::Symlink => {
            let target = at(
                unix::readlinkat(source.parent, source.name, Vec::new()),
                source.path,
                "read link",
            )?;
            let stat = at(
                unix::statat(source.parent, source.name, AtFlags::SYMLINK_NOFOLLOW),
                source.path,
                "recheck link",
            )?;
            source.verify(&stat)?;
            at(
                symlink(OsStr::from_bytes(target.to_bytes()), destination),
                destination,
                "copy link to",
            )
        }
        _ => at(
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "unsupported source entry type",
            )),
            source.path,
            "copy",
        ),
    }
}

fn copy_directory(
    source: &SourceEntry<'_>,
    destination: &Path,
    stage: &Stat,
    reporter: &mut Reporter,
    buffer: &mut [u8],
) -> Result<(), OperationError> {
    let fd = at(
        unix::openat(
            source.parent,
            source.name,
            DIRECTORY_FLAGS | OFlags::NOFOLLOW,
            Mode::empty(),
        ),
        source.path,
        "open source folder",
    )?;
    let stat = at(unix::fstat(&fd), source.path, "inspect open folder")?;
    source.verify(&stat)?;
    if same_entry(&stat, stage) {
        return super::invalid_path(source.path, "the copy staging folder is inside the source");
    }
    // Keep staged directories removable if a later child fails or the copy is cancelled.
    let permissions = (mode_bits(&stat) & 0o777) | 0o700;
    at(
        fs::create_dir(destination),
        destination,
        "create staged folder",
    )?;
    at(
        fs::set_permissions(destination, fs::Permissions::from_mode(permissions)),
        destination,
        "set folder permissions",
    )?;
    let mut directory = at(Dir::read_from(&fd), source.path, "read source folder")?;
    while let Some(entry) = directory.read() {
        let entry = at(entry, source.path, "read folder entry")?;
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        let name = OsStr::from_bytes(name);
        let child_path = source.path.join(name);
        let child = SourceEntry::read(fd.as_fd(), &child_path)?;
        copy_entry(&child, &destination.join(name), stage, reporter, buffer)?;
    }
    let stat = at(unix::fstat(&fd), source.path, "recheck source folder")?;
    source.verify(&stat)
}

fn file_size(source: &SourceEntry<'_>) -> Result<u64, OperationError> {
    at(
        u64::try_from(source.stat.st_size)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
        source.path,
        "read file size",
    )
}

fn copy_file(
    source: &SourceEntry<'_>,
    destination: &Path,
    reporter: &mut Reporter,
    buffer: &mut [u8],
) -> Result<(), OperationError> {
    let fd = at(
        unix::openat(
            source.parent,
            source.name,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        ),
        source.path,
        "open source file",
    )?;
    let stat = at(unix::fstat(&fd), source.path, "inspect open file")?;
    source.verify(&stat)?;
    let mut input = File::from(fd);
    let mut output = at(
        File::create_new(destination),
        destination,
        "create staged file",
    )?;
    stream_file(
        &mut input,
        source.path,
        file_size(source)?,
        reporter,
        buffer,
        |bytes| at(output.write_all(bytes), destination, "write staged file"),
    )?;
    let stat = at(unix::fstat(&input), source.path, "recheck source file")?;
    source.verify(&stat)?;
    preserve_file_metadata(&input, source.path, &output, destination, mode_bits(&stat))
}

/// Stream only the captured length even if a concurrent writer appends to the file.
pub(super) fn stream_file(
    input: &mut File,
    path: &Path,
    mut remaining: u64,
    reporter: &mut Reporter,
    buffer: &mut [u8],
    mut consume: impl FnMut(&[u8]) -> Result<(), OperationError>,
) -> Result<(), OperationError> {
    while remaining > 0 {
        reporter.check_cancelled()?;
        let chunk = remaining.min(buffer.len() as u64) as usize;
        at(
            input.read_exact(&mut buffer[..chunk]),
            path,
            "read source file",
        )?;
        consume(&buffer[..chunk])?;
        reporter.copied(chunk as u64);
        remaining -= chunk as u64;
    }
    Ok(())
}

pub(super) fn preserve_file_metadata(
    input: &File,
    source: &Path,
    output: &File,
    destination: &Path,
    mode: u32,
) -> Result<(), OperationError> {
    let modified = at(
        input.metadata().and_then(|metadata| metadata.modified()),
        source,
        "read modification time",
    )?;
    at(
        output.set_modified(modified),
        destination,
        "set modification time",
    )?;
    at(
        output.set_permissions(fs::Permissions::from_mode(mode & 0o777)),
        destination,
        "set file permissions",
    )?;
    at(output.sync_all(), destination, "flush staged file")
}
