//! Run against the authenticated host's filesystem. The fixed command receives only
//! settings and byte-preserving path components on stdin, never archive contents.
use super::transport::{REQUEST_TIMEOUT, RemoteSession};
use crate::{
    archive::{ArchiveOptions, Format},
    remote_workspace::RemotePath,
};
use russh::ChannelMsg;
use zeroize::Zeroizing;

fn command() -> String {
    let script = include_str!("archive.py").replace('\'', "'\\''");
    format!("python3 -I -c '{script}'")
}

#[derive(serde::Serialize)]
struct Request<'a> {
    folder: &'a [u8],
    names: &'a [Vec<u8>],
    destination: &'a [u8],
    format: Format,
    extract: bool,
    password: Option<&'a str>,
}

fn encode(
    folder: &RemotePath,
    names: &[Vec<u8>],
    destination: &[u8],
    options: &ArchiveOptions,
) -> Result<Zeroizing<Vec<u8>>, String> {
    if names.is_empty()
        || (options.extract && names.len() != 1)
        || folder.child(destination).is_none()
        || names.iter().any(|name| folder.child(name).is_none())
    {
        return Err("Invalid remote archive selection".into());
    }
    serde_json::to_vec(&Request {
        folder: folder.as_bytes(),
        names,
        destination,
        format: options.format,
        extract: options.extract,
        password: options.password(),
    })
    .map(Zeroizing::new)
    .map_err(|error| error.to_string())
}

/// Run a single archive operation in the SFTP folder on a separate SSH exec channel.
pub async fn run(
    session: &RemoteSession,
    folder: &RemotePath,
    names: &[Vec<u8>],
    destination: &[u8],
    options: &ArchiveOptions,
) -> Result<(), String> {
    let request = encode(folder, names, destination, options)?;
    let mut channel = session
        .open_session_channel()
        .await
        .map_err(|e| e.to_string())?;
    let start = async {
        channel
            .exec(true, command())
            .await
            .map_err(|e| e.to_string())?;
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => break,
                Some(ChannelMsg::Failure | ChannelMsg::Close | ChannelMsg::Eof) | None => {
                    return Err(
                        "Server refused SSH commands. Archives require shell access and Python 3."
                            .to_string(),
                    );
                }
                _ => {}
            }
        }
        channel
            .data(request.as_slice())
            .await
            .map_err(|e| e.to_string())?;
        channel.eof().await.map_err(|e| e.to_string())
    };
    let result = match tokio::time::timeout(REQUEST_TIMEOUT, start).await {
        Ok(Ok(())) => {
            let mut error = Vec::new();
            let mut reply = Vec::new();
            let mut status = None;
            while let Some(message) = channel.wait().await {
                match message {
                    ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                    ChannelMsg::Data { data } => reply.extend(data.iter().take(1024 - reply.len())),
                    ChannelMsg::ExtendedData { data, .. } => {
                        error.extend(data.iter().take(1024 - error.len()))
                    }
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            match status {
                Some(0) if reply.ends_with(b"EG_ARCHIVE_OK\n") => Ok(()),
                Some(0) => Err("Server did not confirm the archive. Check the destination and SSH shell access.".into()),
                Some(127) => Err("Remote archives require Python 3 on the server.".into()),
                Some(_) if error.is_empty() => Err("Remote archive command failed. Check SSH shell access and Python 3.".into()),
                Some(code) => Err(format!(
                    "Remote archive failed ({code}) · {}",
                    String::from_utf8_lossy(&error).trim()
                )),
                None => Err("Lost SSH connection. Check the destination before retrying.".into()),
            }
        }
        Ok(Err(error)) => Err(error),
        Err(_) => Err("Remote archive startup timed out. Check the destination.".into()),
    };
    let _ = channel.close().await;
    result
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use std::{
        fs,
        io::Write,
        process::{Command, Stdio},
    };

    // Exercise the exact SSH command and stdin protocol against an isolated folder.
    fn invoke(
        folder: &RemotePath,
        names: &[Vec<u8>],
        destination: &[u8],
        format: Format,
        extract: bool,
    ) -> Result<(), String> {
        let options = ArchiveOptions::new(format, extract, String::new()).unwrap();
        let input = encode(folder, names, destination, &options)?;
        let mut process = Command::new("/bin/sh")
            .args(["-c", &command()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        process.stdin.take().unwrap().write_all(&input).unwrap();
        let output = process.wait_with_output().unwrap();
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        assert_eq!(output.stdout, b"EG_ARCHIVE_OK\n");
        Ok(())
    }

    #[test]
    fn remote_archive_command_round_trip_and_conflicts() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let folder = RemotePath::new(root.as_os_str().as_encoded_bytes().to_vec()).unwrap();
        let name = "a 'quote' $(echo x)\n";
        fs::create_dir_all(root.join(name).join("empty")).unwrap();
        fs::write(root.join(name).join("note"), "contents").unwrap();
        fs::write(root.join("extra"), "another").unwrap();
        let sources = [name.as_bytes().to_vec(), b"extra".to_vec()];
        for format in [Format::Zip, Format::TarGz, Format::Tar, Format::StoredZip] {
            let archive = format!("archive{}", format.suffix());
            let output = format!("out-{format:?}");
            let archive = format!("{format:?}-{archive}").into_bytes();
            invoke(&folder, &sources, &archive, format, false).unwrap();
            assert!(
                invoke(&folder, &sources, &archive, format, false)
                    .unwrap_err()
                    .contains("already exists")
            );
            invoke(&folder, &[archive], output.as_bytes(), format, true).unwrap();
            let tree = root.join(output);
            assert_eq!(fs::read(tree.join(name).join("note")).unwrap(), b"contents");
            assert!(tree.join(name).join("empty").is_dir());
            assert_eq!(fs::read(tree.join("extra")).unwrap(), b"another");
        }
    }

    #[test]
    fn remote_archive_rejects_invalid_names_and_escaping_entries() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let folder = RemotePath::new(root.as_os_str().as_encoded_bytes().to_vec()).unwrap();
        let options = ArchiveOptions::new(Format::Zip, false, "secret-marker".into()).unwrap();
        assert!(!command().contains("secret-marker"));
        assert!(encode(&folder, &[b"../source".to_vec()], b"out", &options).is_err());
        assert!(encode(&folder, &[b"source".to_vec()], b"../out", &options).is_err());
        let mut zip = zip::ZipWriter::new(fs::File::create_new(root.join("bad.zip")).unwrap());
        zip.start_file("../../escaped", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"unsafe").unwrap();
        zip.finish().unwrap();
        assert!(
            invoke(
                &folder,
                &[b"bad.zip".to_vec()],
                b"output",
                Format::Zip,
                true
            )
            .unwrap_err()
            .contains("Unsafe")
        );
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }
}
