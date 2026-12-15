//! Private, append-only SFTP results. Never serialize session or authentication state.
use super::security::{open_directory, validate_private};
use rustix::fs::{Mode, OFlags, openat};
use std::{
    fs::File,
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};

pub const FILE_NAME: &str = "transfers.log";

/// Append one JSON line. Call on a blocking worker, including for failed transfers.
pub fn append(directory: &Path, route: &str, summary: &str, details: &[String]) -> io::Result<()> {
    let directory = open_directory(directory)?;
    let mut file = File::from(openat(
        &directory,
        FILE_NAME,
        OFlags::WRONLY
            | OFlags::CREATE
            | OFlags::APPEND
            | OFlags::NOFOLLOW
            | OFlags::CLOEXEC
            | OFlags::NONBLOCK,
        Mode::RUSR | Mode::WUSR,
    )?);
    let metadata = file.metadata()?;
    validate_private(&metadata, false)?;
    if metadata.nlink() != 1 {
        return Err(io::Error::other(
            "refusing to log to a multiply linked file",
        ));
    }
    let mut line = serde_json::to_vec(&serde_json::json!({
        "time": chrono::Utc::now().to_rfc3339(),
        "route": route,
        "result": summary,
        "details": details,
    }))?;
    line.push(b'\n');
    file.lock()?;
    file.write_all(&line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    #[test]
    fn results_are_private_append_only_and_escape_untrusted_names() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join(FILE_NAME);
        append(dir.path(), "a → server", "Uploaded", &[]).unwrap();
        let detail = "Failed nested/a\nfile · write at byte 123 · Permission denied";
        append(dir.path(), "b → server", "1 failed", &[detail.into()]).unwrap();
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        let log = fs::read_to_string(path).unwrap();
        let lines: Vec<serde_json::Value> = log
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["result"], "Uploaded");
        assert_eq!(lines[1]["details"][0], detail);
        assert!(lines[1]["time"].is_string());
    }

    #[test]
    fn refuses_symlinks_and_public_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let other = dir.path().join("other");
        fs::write(&other, b"original").unwrap();
        fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
        let log = dir.path().join(FILE_NAME);
        symlink(&other, &log).unwrap();
        assert!(append(dir.path(), "", "", &[]).is_err());
        assert_eq!(fs::read(&other).unwrap(), b"original");
        fs::remove_file(&log).unwrap();
        fs::write(&log, b"").unwrap();
        fs::set_permissions(&log, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(append(dir.path(), "", "", &[]).is_err());
        assert_eq!(fs::read(&log).unwrap(), b"");
    }
}
