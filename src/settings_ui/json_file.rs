//! Independent JSON preferences with stale-write protection.
use crate::shortcuts::Shortcuts;
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub(crate) struct JsonFile {
    path: PathBuf,
    contents: Option<Vec<u8>>,
}

impl JsonFile {
    pub(crate) fn open(directory: &Path) -> io::Result<(Self, Shortcuts)> {
        Self::load(directory.join("shortcuts.json"))
    }

    pub(crate) fn open_ai(
        directory: &Path,
    ) -> io::Result<(Self, electro_goose::assistant::Config)> {
        Self::load(directory.join("ai.json"))
    }

    fn load<T: serde::de::DeserializeOwned + Default>(path: PathBuf) -> io::Result<(Self, T)> {
        let contents = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let value = contents
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
            .unwrap_or_default();
        Ok((Self { path, contents }, value))
    }

    pub(super) fn save(mut self, value: &impl serde::Serialize) -> io::Result<Self> {
        let directory = self.path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        let mut json = serde_json::to_vec_pretty(value)?;
        json.push(b'\n');
        file.write_all(&json)?;
        file.as_file().sync_all()?;
        if let Some(original) = &self.contents {
            if !self.path.symlink_metadata()?.is_file() || fs::read(&self.path)? != *original {
                return Err(io::Error::other(
                    "The preferences file changed or is a symbolic link. Check the file and restart Elgo.",
                ));
            }
            file.persist(&self.path).map_err(|e| e.error)?;
        } else {
            file.persist_noclobber(&self.path).map_err(|e| e.error)?;
        }
        self.contents = Some(json);
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command;

    #[test]
    fn creates_only_on_save_and_protects_external_changes() {
        let temp = tempfile::tempdir().unwrap();
        let load = || JsonFile::open(temp.path());
        let path = temp.path().join("shortcuts.json");
        let (file, mut keys) = load().unwrap();
        assert!(!path.exists());
        keys.clear(Command::NewTab);
        let file = file.save(&keys).unwrap();
        assert_eq!(load().unwrap().1, keys);
        let file = file.save(&Shortcuts::default()).unwrap();
        assert_eq!(load().unwrap().1, Shortcuts::default());
        fs::write(&path, b"invalid").unwrap();
        assert!(load().is_err());
        assert!(file.save(&keys).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"invalid");
    }

    #[test]
    fn never_replaces_an_unexpected_new_file() {
        let temp = tempfile::tempdir().unwrap();
        let (file, keys) = JsonFile::open(temp.path()).unwrap();
        let path = temp.path().join("shortcuts.json");
        fs::write(&path, b"external file").unwrap();
        assert!(file.save(&keys).is_err());
        assert_eq!(fs::read(path).unwrap(), b"external file");
    }
}
