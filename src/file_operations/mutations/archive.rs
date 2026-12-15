//! Archive only sibling entries. Never follow a source link or materialize links from an archive.
use super::{MutationOutcome, OperationError, Reporter, at, entry_name, invalid_path, transfer};
use crate::archive::{ArchiveOptions, Format};
use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
use rustix::fs::{self as unix, Dir, Mode, OFlags};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
};
use zip::{AesMode, CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(super) fn run(
    sources: &[PathBuf],
    destination: &Path,
    options: &ArchiveOptions,
    reporter: &mut Reporter,
) -> Result<MutationOutcome, OperationError> {
    entry_name(destination)?;
    if sources.is_empty() || (options.extract && sources.len() != 1) {
        return invalid_path(
            destination,
            "select items to compress or a single archive to uncompress",
        );
    }
    for source in sources {
        entry_name(source)?;
        if source.parent() != destination.parent() {
            return invalid_path(destination, "archive operations require a common parent");
        }
    }
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = at(fs::canonicalize(parent), parent, "resolve archive folder")?;
    transfer::reject_existing_destination(destination)?;
    transfer::staged(destination, &parent, reporter, |output, _, reporter| {
        let folder = at(File::open(&parent), &parent, "open archive folder")?;
        let result = if options.extract {
            let source = &sources[0];
            let input = at(open(&folder, entry_name(source)?), source, "open archive")?;
            unpack(input, output, options, reporter)
        } else {
            pack(&folder, sources, output, options, reporter)
        };
        reporter.check_cancelled()?;
        at(
            result,
            destination,
            if options.extract {
                "uncompress to"
            } else {
                "compress to"
            },
        )
    })
}

fn open(folder: &File, name: &OsStr) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    Ok(File::from(unix::openat(
        folder,
        name,
        flags,
        Mode::empty(),
    )?))
}

struct Progress<'a, R>(R, &'a mut Reporter);

impl<R: Read> Read for Progress<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.1.check_cancelled().map_err(io::Error::other)?;
        let n = self.0.read(buf)?;
        if n > 0 {
            self.1.copied(n as u64);
        }
        Ok(n)
    }
}

fn walk(
    folder: &File,
    path: &Path,
    reporter: &mut Reporter,
    add: &mut impl FnMut(&Path, &fs::Metadata, Progress<&File>) -> io::Result<()>,
) -> io::Result<()> {
    reporter.check_cancelled().map_err(io::Error::other)?;
    if path.components().count() > 128 {
        return Err(io::Error::other("folder nesting exceeds 128 levels"));
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("missing filename"))?;
    let file = open(folder, name)?;
    let meta = file.metadata()?;
    if !meta.is_dir() && !meta.is_file() {
        return Err(io::Error::other(
            "only regular files and folders can be compressed",
        ));
    }
    add(path, &meta, Progress(&file, reporter))?;
    if meta.is_dir() {
        for child in Dir::read_from(&file)? {
            let child = child?;
            let name = child.file_name().to_bytes();
            if name != b"." && name != b".." {
                walk(&file, &path.join(OsStr::from_bytes(name)), reporter, add)?;
            }
        }
    }
    let after = file.metadata()?;
    if meta.len() != after.len() || meta.modified()? != after.modified()? {
        return Err(io::Error::other(format!(
            "{} changed during compression",
            path.display()
        )));
    }
    Ok(())
}

fn pack(
    folder: &File,
    sources: &[PathBuf],
    output: &Path,
    options: &ArchiveOptions,
    reporter: &mut Reporter,
) -> io::Result<()> {
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(output)?;
    let names = sources
        .iter()
        .filter_map(|path| path.file_name().map(Path::new));
    match options.format {
        Format::Zip | Format::StoredZip => {
            let mut zip = ZipWriter::new(&mut file);
            let method = if options.format == Format::Zip {
                CompressionMethod::Deflated
            } else {
                CompressionMethod::Stored
            };
            for name in names {
                walk(folder, name, reporter, &mut |path, meta, mut input| {
                    let name = path.to_str().ok_or_else(|| {
                        io::Error::other("ZIP requires UTF-8 filenames. Choose TAR.GZ instead.")
                    })?;
                    let settings =
                        SimpleFileOptions::default().unix_permissions(meta.mode() & 0o777);
                    if meta.is_dir() {
                        zip.add_directory(name, settings)?;
                    } else {
                        let mut settings = settings
                            .compression_method(method)
                            .large_file(meta.len() >= u32::MAX as u64);
                        if let Some(password) = options.password() {
                            settings = settings.with_aes_encryption(AesMode::Aes256, password);
                        }
                        zip.start_file(name, settings)?;
                        io::copy(&mut input, &mut zip)?;
                    }
                    Ok(())
                })?;
            }
            zip.finish()?;
        }
        Format::TarGz | Format::Tar => {
            let mut gzip = (options.format == Format::TarGz)
                .then(|| GzEncoder::new(&file, Compression::default()));
            let writer: &mut dyn Write = match &mut gzip {
                Some(encoder) => encoder,
                None => &mut &file,
            };
            let mut tar = tar::Builder::new(writer);
            for name in names {
                walk(folder, name, reporter, &mut |path, meta, input| {
                    let mut header = tar::Header::new_gnu();
                    header.set_metadata(meta);
                    if meta.is_dir() {
                        tar.append_data(&mut header, path, io::empty())
                    } else {
                        tar.append_data(&mut header, path, input)
                    }
                })?;
            }
            tar.into_inner()?;
            if let Some(gzip) = gzip {
                gzip.finish()?;
            }
        }
    }
    file.sync_all()
}

struct Extraction<'a> {
    root: &'a Path,
    reporter: &'a mut Reporter,
    bytes_left: u64,
    entries_left: usize,
}

impl Extraction<'_> {
    fn entry(
        &mut self,
        name: &Path,
        directory: bool,
        size: u64,
        input: impl Read,
    ) -> io::Result<()> {
        self.reporter.check_cancelled().map_err(io::Error::other)?;
        if name.as_os_str().is_empty()
            || name
                .components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(io::Error::other("unsafe archive path"));
        }
        if self.entries_left == 0 || size > self.bytes_left {
            return Err(io::Error::other(
                "archive exceeds 100,000 entries or 64 GiB",
            ));
        }
        self.entries_left -= 1;
        self.bytes_left -= size;
        let path = self.root.join(name);
        if directory {
            return fs::create_dir_all(path);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = File::create_new(path)?;
        if io::copy(
            &mut Progress(input.take(size + 1), self.reporter),
            &mut file,
        )? != size
        {
            return Err(io::Error::other("archive entry size mismatch"));
        }
        Ok(())
    }
}

fn unpack(
    input: File,
    root: &Path,
    options: &ArchiveOptions,
    reporter: &mut Reporter,
) -> io::Result<()> {
    let metadata = input.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("expected a regular archive file"));
    }
    if metadata.len() == 0 {
        return Err(io::Error::other("archive is empty or incomplete"));
    }
    fs::DirBuilder::new().mode(0o700).create(root)?;
    let mut extraction = Extraction {
        root,
        reporter,
        bytes_left: 64 << 30,
        entries_left: 100_000,
    };
    match options.format {
        Format::Zip | Format::StoredZip => {
            let mut zip = ZipArchive::new(input)?;
            if zip.len() > extraction.entries_left {
                return Err(io::Error::other("archive exceeds 100,000 entries"));
            }
            for index in 0..zip.len() {
                let entry = match options.password() {
                    Some(password) => zip.by_index_decrypt(index, password.as_bytes())?,
                    None => zip.by_index(index)?,
                };
                if let Some(mode) = entry.unix_mode()
                    && !matches!(mode & 0o170000, 0 | 0o040000 | 0o100000)
                {
                    return Err(io::Error::other("archive contains a link or special file"));
                }
                let path = PathBuf::from(entry.name());
                extraction.entry(&path, entry.is_dir(), entry.size(), entry)?;
            }
        }
        Format::TarGz | Format::Tar => {
            let reader: Box<dyn Read> = if options.format == Format::TarGz {
                Box::new(MultiGzDecoder::new(input))
            } else {
                Box::new(input)
            };
            let mut tar = tar::Archive::new(reader);
            for entry in tar.entries()? {
                let entry = entry?;
                let kind = entry.header().entry_type();
                if !kind.is_dir() && !kind.is_file() {
                    return Err(io::Error::other("archive contains a link or special file"));
                }
                let path = entry.path()?.into_owned();
                extraction.entry(&path, kind.is_dir(), entry.size(), entry)?;
            }
            // Read the gzip trailer too, so a damaged checksum cannot publish a partial tree.
            let mut padding = Vec::new();
            tar.into_inner().take(1_048_577).read_to_end(&mut padding)?;
            if padding.len() > 1_048_576 || padding.iter().any(|&byte| byte != 0) {
                return Err(io::Error::other("unexpected data after TAR archive"));
            }
        }
    }
    Ok(())
}
