//! User-owned settings and atomic YAML persistence.

use crate::FileView;
use config::{Config, File, FileFormat};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    Light,
    Dark,
    System,
    Graphite,
    Arctic,
    GoldenHour,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    Compact,
    #[default]
    Comfortable,
    Spacious,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FontFamily {
    #[default]
    Plex,
    System,
    Mono,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FontSize {
    Small,
    #[default]
    Medium,
    Large,
}

/// Appearance, new workspace defaults and Media Mode preferences.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub show_hidden_files: bool,
    pub file_view: FileView,
    pub show_preview: bool,
    pub theme: Appearance,
    pub font_family: FontFamily,
    pub font_size: FontSize,
    pub video_json: bool,
    pub density: Density,
    pub reduce_motion: bool,
    pub folder_covers: bool,
    pub sftp_upload_batch_size: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            show_hidden_files: false,
            file_view: FileView::List,
            show_preview: false,
            theme: Appearance::Light,
            font_family: FontFamily::Plex,
            font_size: FontSize::Medium,
            video_json: true,
            density: Density::default(),
            reduce_motion: false,
            folder_covers: false,
            sftp_upload_batch_size: 5,
        }
    }
}

/// The exact file read at startup, used to detect edits made outside the app.
#[derive(Clone)]
pub struct SettingsFile {
    path: PathBuf,
    contents: String,
}

/// Locate and create the application's private directory in the current user's home.
pub fn user_data_directory() -> io::Result<PathBuf> {
    let home = std::env::home_dir()
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No user home directory found"))?;
    let directory = home.join(".eg");
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .recursive(true)
        .create(&directory)
        .map_err(|error| {
            io::Error::new(error.kind(), format!("{} · {error}", directory.display()))
        })?;
    Ok(directory)
}

impl Settings {
    /// Seed a missing config and read it as YAML, preserving any existing file.
    pub fn load(directory: &Path) -> io::Result<Self> {
        SettingsFile::open(directory).map(|(_, settings)| settings)
    }

    fn yaml(self) -> io::Result<String> {
        // The flat schema contains only scalars. JSON scalar
        // quoting is valid YAML and keeps the config editable line by line.
        let values = serde_json::to_value(self)?;
        let fields = values.as_object().ok_or(io::ErrorKind::InvalidData)?;
        Ok(fields
            .iter()
            .map(|(key, value)| format!("{key}: {value}\n"))
            .collect())
    }
}

impl SettingsFile {
    pub fn open(directory: &Path) -> io::Result<(Self, Settings)> {
        let path = directory.join("config.yml");
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let mut defaults = tempfile::NamedTempFile::new_in(directory)?;
                let yaml = Settings::default().yaml()?;
                defaults.write_all(yaml.as_bytes())?;
                defaults.as_file().sync_all()?;
                match defaults.persist_noclobber(&path) {
                    Ok(_) => yaml,
                    Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                        fs::read_to_string(&path)?
                    }
                    Err(error) => return Err(error.error),
                }
            }
            Err(error) => return Err(error),
        };
        // Read through Path first so a non-UTF-8 home path also works.
        let settings: Settings = Config::builder()
            .add_source(File::from_str(&contents, FileFormat::Yaml))
            .build()
            .and_then(Config::try_deserialize)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if !(1..=8).contains(&settings.sftp_upload_batch_size) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "sftp_upload_batch_size must be between 1 and 8",
            ));
        }
        Ok((Self { path, contents }, settings))
    }

    pub fn save(mut self, settings: Settings) -> io::Result<Self> {
        let directory = self.path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let mut temp = tempfile::NamedTempFile::new_in(directory)?;
        let yaml = settings.yaml()?;
        temp.write_all(yaml.as_bytes())?;
        temp.as_file().sync_all()?;
        if self.path.symlink_metadata()?.is_symlink()
            || fs::read_to_string(&self.path)? != self.contents
        {
            return Err(io::Error::other(
                "config.yml changed or is a symbolic link. Check the file and restart Elgo.",
            ));
        }
        temp.persist(&self.path).map_err(|error| error.error)?;
        self.contents = yaml;
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tabs;

    #[test]
    fn upload_batches_default_to_five_and_validate_saved_sizes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.yml");
        fs::write(&path, "show_hidden_files: true\n").unwrap();
        let (file, mut settings) = SettingsFile::open(directory.path()).unwrap();
        assert_eq!(settings.sftp_upload_batch_size, 5);
        settings.sftp_upload_batch_size = 3;
        file.save(settings).unwrap();
        assert_eq!(Settings::load(directory.path()).unwrap(), settings);
        for invalid in [0, 9] {
            fs::write(&path, format!("sftp_upload_batch_size: {invalid}")).unwrap();
            assert!(Settings::load(directory.path()).is_err());
        }
    }

    #[test]
    fn seeds_defaults_and_applies_user_config_to_each_new_workspace() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.yml");
        assert_eq!(
            Settings::load(directory.path()).unwrap(),
            Settings::default()
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            Settings::default().yaml().unwrap()
        );

        let custom = "# My preferences\nshow_hidden_files: true\nfile_view: icons\n";
        fs::write(&path, custom).unwrap();
        let mut tabs = Tabs::with_settings(Settings::load(directory.path()).unwrap());
        tabs.active_mut().unwrap().explorer.toggle_hidden();
        assert!(!tabs.active().unwrap().explorer.show_hidden);
        tabs.open();
        let tab = tabs.active().unwrap();
        assert!(tab.explorer.show_hidden);
        assert_eq!(tab.file_view, FileView::Icons);
        assert_eq!(fs::read_to_string(path).unwrap(), custom);
    }

    #[test]
    fn defaults_omitted_fields_and_preserves_invalid_yaml() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.yml");
        fs::write(&path, "file_view: icons\n").unwrap();
        assert_eq!(
            Settings::load(directory.path()).unwrap(),
            Settings {
                file_view: FileView::Icons,
                ..Settings::default()
            }
        );
        let invalid = "file_view: [\n";
        fs::write(&path, invalid).unwrap();
        assert_eq!(
            Settings::load(directory.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read_to_string(path).unwrap(), invalid);
    }

    #[test]
    fn round_trip_and_reject_external_changes() {
        let directory = tempfile::tempdir().unwrap();
        let (file, _) = SettingsFile::open(directory.path()).unwrap();
        let custom = Settings {
            theme: Appearance::System,
            font_family: FontFamily::Mono,
            font_size: FontSize::Large,
            video_json: false,
            show_preview: true,
            ..Settings::default()
        };
        let file = file.save(custom).unwrap();
        assert_eq!(Settings::load(directory.path()).unwrap(), custom);
        let path = directory.path().join("config.yml");
        fs::write(&path, "theme: dark").unwrap();
        assert!(file.save(Settings::default()).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "theme: dark");
    }
}
