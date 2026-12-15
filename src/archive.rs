//! Shared archive settings. Paths stay in the namespace of the originating workspace.
use std::fmt;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Zip,
    StoredZip,
    TarGz,
    Tar,
}

impl Format {
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Zip | Self::StoredZip => ".zip",
            Self::TarGz => ".tar.gz",
            Self::Tar => ".tar",
        }
    }

    pub fn supports_password(self) -> bool {
        matches!(self, Self::Zip | Self::StoredZip)
    }

    /// Match only the suffix, preserving arbitrary bytes in the base name.
    pub fn detect(name: &[u8]) -> Option<(Self, &[u8])> {
        [
            (".tar.gz", Self::TarGz),
            (".tgz", Self::TarGz),
            (".tar", Self::Tar),
            (".zip", Self::Zip),
        ]
        .into_iter()
        .find_map(|(suffix, format)| {
            let (base, end) = name.split_at_checked(name.len().checked_sub(suffix.len())?)?;
            (!base.is_empty() && end.eq_ignore_ascii_case(suffix.as_bytes()))
                .then_some((format, base))
        })
    }
}

pub struct ArchiveOptions {
    pub format: Format,
    pub extract: bool,
    password: Zeroizing<String>,
}

impl ArchiveOptions {
    pub fn new(format: Format, extract: bool, password: String) -> Result<Self, &'static str> {
        let password = Zeroizing::new(password);
        if !password.is_empty() && !format.supports_password() {
            return Err("Only ZIP supports a password.");
        }
        Ok(Self {
            format,
            extract,
            password,
        })
    }

    pub fn password(&self) -> Option<&str> {
        (!self.password.is_empty()).then_some(&self.password)
    }
}

// The mutation queue logs Debug output.
impl fmt::Debug for ArchiveOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArchiveOptions")
            .field("format", &self.format)
            .field("extract", &self.extract)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_only_supported_suffixes_and_keep_native_name_bytes() {
        for (name, format) in [
            (b"file.ZIP".as_slice(), Format::Zip),
            (b"file.Tar.GZ", Format::TarGz),
            (b"file.TGZ", Format::TarGz),
            (b"file.tar", Format::Tar),
        ] {
            assert_eq!(Format::detect(name), Some((format, b"file".as_slice())));
        }
        assert_eq!(
            Format::detect(b"\xff.tar.gz"),
            Some((Format::TarGz, b"\xff".as_slice()))
        );
        for name in [b"".as_slice(), b".zip", b"file.zip.bak", b"file.gz"] {
            assert_eq!(Format::detect(name), None);
        }
    }
}
