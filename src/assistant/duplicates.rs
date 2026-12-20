//! Hash only size collisions. Never use provider-supplied paths or return digests.
use super::{Folder, agent::Observation};
use crate::media::FileIdentity;
use std::{fs, path::PathBuf};

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn report(
    folder: &Folder,
    files: Vec<(PathBuf, fs::Metadata)>,
    observation: &mut Observation,
    cancelled: &dyn Fn() -> bool,
) -> Result<String, String> {
    use rustix::fs::{Mode, OFlags, openat};
    use sha2::{Digest, Sha256};
    use std::{collections::BTreeMap, io::Read, os::unix::fs::MetadataExt};
    let root = fs::File::open(&folder.path).map_err(|e| e.to_string())?;
    if crate::media::DirectoryIdentity::from_metadata(&root.metadata().map_err(|e| e.to_string())?)
        != folder.identity
    {
        return Err("Folder changed.".into());
    }
    let mut sizes = BTreeMap::<_, Vec<_>>::new();
    let mut skipped = 0;
    for (path, meta) in files {
        if meta.nlink() > 1 {
            skipped += 1;
            continue;
        }
        sizes
            .entry(meta.len())
            .or_default()
            .push((path, FileIdentity::from_metadata(&meta)));
    }
    let mut buffer = vec![0; 128 * 1024];
    let mut lines = Vec::new();
    let mut copies = 0;
    let mut savings = 0u128;
    for (size, candidates) in sizes.into_iter().rev().filter(|(_, v)| v.len() > 1) {
        let mut hashes = BTreeMap::<[u8; 32], Vec<_>>::new();
        for (path, expected) in candidates {
            if cancelled() {
                return Err("Scan cancelled.".into());
            }
            let relative = path
                .strip_prefix(&folder.path)
                .map_err(|_| "Unexpected path.")?;
            let mut file = root.try_clone().map_err(|e| e.to_string())?;
            for component in relative.iter() {
                file = openat(
                    &file,
                    component,
                    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|e| format!("Cannot open {relative:?} · {e}"))?
                .into();
            }
            let check = |file: &fs::File| -> Result<(), String> {
                let meta = file.metadata().map_err(|e| e.to_string())?;
                if !meta.is_file() || FileIdentity::from_metadata(&meta) != expected {
                    return Err(format!("File changed · {relative:?}"));
                }
                Ok(())
            };
            check(&file)?;
            let mut hash = Sha256::new();
            let mut remaining = size;
            while remaining > 0 {
                if cancelled() {
                    return Err("Scan cancelled.".into());
                }
                let n = remaining.min(buffer.len() as u64) as usize;
                file.read_exact(&mut buffer[..n])
                    .map_err(|e| format!("Cannot read {relative:?} · {e}"))?;
                hash.update(&buffer[..n]);
                remaining -= n as u64;
            }
            check(&file)?;
            hashes
                .entry(hash.finalize().into())
                .or_default()
                .push(relative.to_owned());
        }
        for mut paths in hashes.into_values().filter(|v| v.len() > 1) {
            paths.sort();
            copies += paths.len() - 1;
            savings += size as u128 * (paths.len() - 1) as u128;
            observation.total_rows += 1;
            if observation.rows.len() < 20 {
                observation
                    .rows
                    .push((paths.len(), size as u128 * paths.len() as u128));
            }
            for path in paths.into_iter().take(200 - lines.len()) {
                lines.push(format!(
                    "Group {} · {size} bytes · {path:?}",
                    observation.total_rows
                ));
            }
        }
    }
    observation.duplicate_bytes = Some(savings);
    let mut summary = format!(
        "{} duplicate group{} · {copies} extra {} · {savings} potentially recoverable bytes",
        observation.total_rows,
        if observation.total_rows == 1 { "" } else { "s" },
        if copies == 1 { "copy" } else { "copies" }
    );
    if skipped > 0 {
        summary.push_str(&format!(" · skipped {skipped} hard-linked files"));
    }
    if copies + observation.total_rows > lines.len() {
        summary.push_str(" · showing 200 files");
    }
    for line in lines {
        summary.push('\n');
        summary.push_str(&line);
    }
    Ok(summary)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn report(
    _: &Folder,
    _: Vec<(PathBuf, fs::Metadata)>,
    _: &mut Observation,
    _: &dyn Fn() -> bool,
) -> Result<String, String> {
    Err("Duplicate scans require macOS or Linux.".into())
}
