//! Build a single shell command for OpenSSH scp's SFTP mode. Never execute it.
use super::transfers::{Server, Source};
use electro_goose::{explorer::UploadIdentity, remote_workspace::EntryKind};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

fn quote(text: &str) -> Result<String, &'static str> {
    if text.contains(char::is_control) {
        return Err("Cannot copy a command containing control characters.");
    }
    Ok(format!("'{}'", text.replace('\'', "'\\''")))
}

fn path_text(path: &Path) -> Result<&str, &'static str> {
    path.to_str()
        .ok_or("Cannot copy a non-UTF-8 path to the clipboard.")
}

impl Server {
    pub(super) fn command(&self, source: &Source, folder: &Path) -> Result<String, &'static str> {
        let host = if self.host.parse::<std::net::Ipv6Addr>().is_ok() {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if host.starts_with('-')
            || host.contains(['@', '/', ' '])
            || self.username.contains([':', '/', '@'])
            || self.username.starts_with('-')
        {
            return Err("This SSH address cannot be represented as an SCP command.");
        }
        let address = format!("{}@{host}", self.username);
        let mut command = format!("scp -P {}", self.port);
        if let Some(key) = &self.key {
            command.push_str(&format!(" -i {}", quote(key)?));
        }
        // A trailing slash requires an existing destination directory.
        let folder = format!("{}/", path_text(folder)?.trim_end_matches('/'));
        let (recursive, from, to) = match source {
            Source::Local(file) => (
                matches!(file.identity, Some(UploadIdentity::Directory(_))),
                quote(path_text(&file.path)?)?,
                quote(&format!("{address}:{folder}"))?,
            ),
            Source::Remote(entry) => {
                if !matches!(entry.kind, EntryKind::Directory | EntryKind::File) {
                    return Err("Only files and folders support SCP.");
                }
                // scp also expands globs on the server side of a download.
                let path = Path::new(OsStr::from_bytes(entry.path.as_bytes()));
                let mut literal = String::new();
                for ch in path_text(path)?.chars() {
                    if matches!(ch, '*' | '?' | '[' | ']' | '\\' | '{' | '}') {
                        literal.push('\\');
                    }
                    literal.push(ch);
                }
                (
                    entry.kind == EntryKind::Directory,
                    quote(&format!("{address}:{literal}"))?,
                    quote(&folder)?,
                )
            }
        };
        if recursive {
            command.push_str(" -r");
        }
        Ok(format!("{command} -- {from} {to}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use electro_goose::{
        Tabs,
        explorer::UploadSource,
        remote_workspace::{RemoteEntry, RemotePath},
    };

    fn server() -> Server {
        Server {
            tab: Tabs::default().open(),
            host: "example.org".into(),
            username: "alice".into(),
            port: 2202,
            key: Some("/keys/my key".into()),
            fingerprint: "never copied".into(),
        }
    }

    #[test]
    fn upload_quotes_arguments_and_omits_secrets() {
        let file = Source::Local(UploadSource {
            path: "/tmp/it's $(date).txt".into(),
            identity: None,
        });
        assert_eq!(
            server().command(&file, Path::new("/two words")).unwrap(),
            r"scp -P 2202 -i '/keys/my key' -- '/tmp/it'\''s $(date).txt' 'alice@example.org:/two words/'"
        );
        for path in [b"/tmp/file\n".as_slice(), b"/tmp/file\xff"] {
            let file = Source::Local(UploadSource {
                path: OsStr::from_bytes(path).into(),
                identity: None,
            });
            assert!(server().command(&file, Path::new("/")).is_err());
        }
    }

    #[test]
    fn download_uses_literal_remote_paths_and_bracketed_ipv6() {
        let server = Server {
            host: "2001:db8::1".into(),
            key: None,
            ..server()
        };
        let folder = Source::Remote(RemoteEntry {
            name: b"a[*]?".to_vec(),
            path: RemotePath::new(b"/docs/a[*]?".to_vec()).unwrap(),
            size: None,
            modified: None,
            access: Default::default(),
            kind: EntryKind::Directory,
        });
        assert_eq!(
            server.command(&folder, Path::new("/")).unwrap(),
            r"scp -P 2202 -r -- 'alice@[2001:db8::1]:/docs/a\[\*\]\?' '/'"
        );
    }
}
