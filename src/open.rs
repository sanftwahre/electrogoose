//! File-list activation and the system default application.
use crate::{ExplorerShell, MediaRole, TabId};
use electro_goose::media::FileIdentity;
use gpui::{AppContext, Context, Window};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

impl ExplorerShell {
    pub(super) fn open_selected_item(
        &mut self,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.remote.contains(id) {
            self.open_remote_item(id, window, cx);
            return;
        }
        let Some(tab) = self.tabs.get(id) else {
            return;
        };
        if tab.explorer.selection_count() != 1 {
            return;
        }
        let Some(entry) = tab.explorer.selected_entries().next() else {
            return;
        };
        if entry.is_dir {
            self.navigate(id, entry.path.clone(), cx);
        } else {
            self.open_local_file(id, entry.path.clone(), entry.identity.clone(), cx);
        }
    }

    pub(super) fn open_local_file(
        &mut self,
        id: TabId,
        path: PathBuf,
        identity: Option<FileIdentity>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(id) else {
            return;
        };
        let generation = tab.explorer.listing_generation();
        let task = cx.background_spawn(async move {
            open_default(&path, identity.as_ref())
                .map_err(|error| format!("Could not open {}. {error}", path.display()))
        });
        cx.spawn(async move |this, cx| {
            let Err(message) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this
                    .tabs
                    .get(id)
                    .is_none_or(|tab| tab.explorer.listing_generation() != generation)
                {
                    return;
                }
                if this.media.role(id) == Some(MediaRole::Source) {
                    this.media_message(message, cx);
                } else {
                    this.file_message(id, message, cx);
                }
            });
        })
        .detach();
    }
}

fn open_default(path: &Path, identity: Option<&FileIdentity>) -> io::Result<()> {
    let mut command = default_command(path, identity)?;
    #[cfg(target_os = "windows")]
    return command.spawn().map(|_| ());
    #[cfg(not(target_os = "windows"))]
    if command.status()?.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            "The default application could not open this file.",
        ))
    }
}

pub(super) fn default_command(path: &Path, identity: Option<&FileIdentity>) -> io::Result<Command> {
    let Some(identity) = identity else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Only regular files can be opened in a default application.",
        ));
    };
    let path = std::path::absolute(path)?;
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.is_file() || FileIdentity::from_metadata(&metadata) != *identity {
        return Err(io::Error::other("The file changed. Refresh and try again."));
    }
    #[cfg(target_os = "macos")]
    let command = "/usr/bin/open";
    #[cfg(target_os = "linux")]
    let command = "xdg-open";
    #[cfg(target_os = "windows")]
    let command = "explorer.exe";
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    {
        let mut launcher = Command::new(command);
        launcher.arg(path);
        Ok(launcher)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "No default launcher on this platform.",
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        ffi::OsStr,
        os::unix::{ffi::OsStrExt, fs::symlink},
    };

    #[test]
    fn launcher_preserves_the_exact_filename_and_rejects_replacements() {
        let dir = tempfile::tempdir().unwrap();
        let name = if cfg!(target_os = "macos") {
            OsStr::new("-a $(ignored) 文.txt")
        } else {
            OsStr::from_bytes(b"-a $(ignored) \xff.txt")
        };
        let path = dir.path().join(name);
        fs::write(&path, "original").unwrap();
        let identity = FileIdentity::from_metadata(&fs::symlink_metadata(&path).unwrap());
        let command = default_command(&path, Some(&identity)).unwrap();
        assert!(command.get_args().eq([path.as_os_str()]));
        #[cfg(target_os = "macos")]
        assert_eq!(command.get_program(), "/usr/bin/open");
        #[cfg(target_os = "linux")]
        assert_eq!(command.get_program(), "xdg-open");

        let moved = dir.path().join("moved");
        fs::rename(&path, &moved).unwrap();
        assert_eq!(
            default_command(&path, Some(&identity)).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        symlink(&moved, &path).unwrap();
        assert!(default_command(&path, Some(&identity)).is_err());
        assert!(default_command(&path, None).is_err());
    }
}
