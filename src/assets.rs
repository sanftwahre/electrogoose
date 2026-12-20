use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

pub const APP_ICON: &str = "icons/electro-goose.svg";
pub const APP_ICON_BLINK: &str = "icons/electro-goose-blink.svg";
const APP_ART: &str = include_str!("../assets/electro-goose.svg");

pub const CARET_RIGHT_ICON: &str = "icons/phosphor/caret-right.svg";
pub const CLOSE_TAB_ICON: &str = "icons/phosphor/x-circle.svg";
pub const SQUARE_HALF_ICON: &str = "icons/phosphor/square-half.svg";
pub const SQUARE_HALF_BOTTOM_ICON: &str = "icons/phosphor/square-half-bottom.svg";
pub const CUT_ICON: &str = "icons/phosphor/scissors.svg";
pub const COPY_ICON: &str = "icons/phosphor/copy.svg";
pub const PASTE_ICON: &str = "icons/phosphor/clipboard.svg";
pub const RENAME_ICON: &str = "icons/phosphor/pencil-simple.svg";
pub const NEW_FOLDER_ICON: &str = "icons/phosphor/folder-plus.svg";
pub const TRASH_ICON: &str = "icons/phosphor/trash.svg";
pub const DISCONNECT_ICON: &str = "icons/phosphor/plugs.svg";
pub const RECONNECT_ICON: &str = "icons/phosphor/plugs-connected.svg";
pub const PLAY_ICON: &str = "icons/phosphor/play-fill.svg";
pub const PAUSE_ICON: &str = "icons/phosphor/pause-fill.svg";
pub const STOP_ICON: &str = "icons/phosphor/stop-fill.svg";
pub const SPEAKER_HIGH_ICON: &str = "icons/phosphor/speaker-high.svg";
pub const SPEAKER_LOW_ICON: &str = "icons/phosphor/speaker-low.svg";
pub const SPEAKER_NONE_ICON: &str = "icons/phosphor/speaker-none.svg";
pub const SPEAKER_SLASH_ICON: &str = "icons/phosphor/speaker-slash.svg";

pub const GEAR_ICON: &str = "icons/explorer/gear.svg";
pub const SEARCH_ICON: &str = "icons/explorer/search.svg";
pub const AI_ICON: &str = "icons/phosphor/sparkle.svg";
pub const LOGS_ICON: &str = "icons/explorer/logs.svg";
pub const TERMINAL_ICON: &str = "icons/explorer/terminal.svg";
pub const FOLDER_ICON: &str = "icons/explorer/folder.svg";
pub const FILE_ICON: &str = "icons/explorer/file.svg";

// Keep the extension mapping and embedded asset paths in sync.
macro_rules! file_format_icons {
    ($($icon:literal => $($extension:literal)|+),+ $(,)?) => {
        const FILE_FORMAT_ICONS: &[(&str, &[u8])] = &[
            $(
                (
                    concat!("icons/phosphor/", $icon, ".svg"),
                    include_bytes!(concat!("../assets/icons/phosphor/", $icon, ".svg")),
                ),
            )+
        ];

        fn icon_for_extension(extension: &str) -> &'static str {
            match extension {
                $($($extension)|+ => concat!("icons/phosphor/", $icon, ".svg"),)+
                _ => FILE_ICON,
            }
        }
    };
}

file_format_icons! {
    "file-archive" => "7z" | "bz2" | "gz" | "rar" | "tar" | "tbz" | "tbz2" | "tgz" | "txz" | "xz" | "zst",
    "file-audio" => "aac" | "aif" | "aiff" | "alac" | "flac" | "m4a" | "m4b" | "mp3" | "ogg" | "opus" | "wav" | "wma",
    "file-c" => "c" | "h",
    "file-c-sharp" => "cs",
    "file-code" => "bash" | "go" | "java" | "kt" | "kts" | "lua" | "php" | "pl" | "rb" | "sh" | "swift" | "zsh",
    "file-cpp" => "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx",
    "file-css" => "css",
    "file-csv" => "csv",
    "file-doc" => "doc" | "docx",
    "file-html" => "htm" | "html" | "xhtml",
    "file-image" => "avif" | "bmp" | "gif" | "heic" | "heif" | "ico" | "tif" | "tiff" | "webp",
    "file-ini" => "ini",
    "file-jpg" => "jfif" | "jpeg" | "jpg",
    "file-js" => "cjs" | "js" | "mjs",
    "file-jsx" => "jsx",
    "file-md" => "markdown" | "md" | "mdx",
    "file-pdf" => "pdf",
    "file-png" => "png",
    "file-ppt" => "ppt" | "pptx",
    "file-py" => "py" | "pyi" | "pyw",
    "file-rs" => "rs",
    "file-sql" => "sql",
    "file-svg" => "svg" | "svgz",
    "file-text" => "json" | "jsonc" | "log" | "odt" | "rtf" | "toml" | "tsv" | "xml" | "yaml" | "yml",
    "file-ts" => "cts" | "mts" | "ts",
    "file-tsx" => "tsx",
    "file-txt" => "txt",
    "file-video" => "3g2" | "3gp" | "asf" | "avi" | "flv" | "m2ts" | "m4v" | "mkv" | "mov" | "mp4" | "mpeg" | "mpg" | "ogv" | "vob" | "webm" | "wmv",
    "file-vue" => "vue",
    "file-xls" => "xls" | "xlsm" | "xlsx",
    "file-zip" => "zip",
}

/// Choose an icon using the original filename bytes, including for SFTP entries.
pub(super) fn file_icon(name: &[u8], is_dir: bool) -> &'static str {
    if is_dir {
        return FOLDER_ICON;
    }

    let Some(dot) = name
        .iter()
        .rposition(|&byte| byte == b'.')
        .filter(|&dot| dot > 0)
    else {
        return FILE_ICON;
    };
    let Ok(extension) = std::str::from_utf8(&name[dot + 1..]) else {
        return FILE_ICON;
    };
    icon_for_extension(&extension.to_ascii_lowercase())
}

pub const GOOSE_BOX: &str = "icons/goose/box.svg";
pub const GOOSE_SEARCH: &str = "icons/goose/search.svg";
pub const GOOSE_CABLE: &str = "icons/goose/cable.svg";
pub const GOOSE_PHOTO: &str = "icons/goose/photo.svg";
pub const GOOSE_DONE: &str = "icons/goose/done.svg";

const GOOSE_ART: &[(&str, &[u8])] = &[
    (GOOSE_BOX, include_bytes!("../assets/icons/goose/box.svg")),
    (
        GOOSE_SEARCH,
        include_bytes!("../assets/icons/goose/search.svg"),
    ),
    (
        GOOSE_CABLE,
        include_bytes!("../assets/icons/goose/cable.svg"),
    ),
    (
        GOOSE_PHOTO,
        include_bytes!("../assets/icons/goose/photo.svg"),
    ),
    (GOOSE_DONE, include_bytes!("../assets/icons/goose/done.svg")),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(match path {
            APP_ICON => Some(Cow::Borrowed(APP_ART.as_bytes())),
            // Hide the eye facet so both frames use the same application artwork.
            APP_ICON_BLINK => Some(Cow::Owned(
                APP_ART.replace("url(#eye)", "none").into_bytes(),
            )),
            GEAR_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/explorer/gear.svg"
            ))),
            SEARCH_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/explorer/search.svg"
            ))),
            AI_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/sparkle.svg"
            ))),
            LOGS_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/explorer/logs.svg"
            ))),
            TERMINAL_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/explorer/terminal.svg"
            ))),
            FOLDER_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/explorer/folder.svg"
            ))),
            FILE_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/explorer/file.svg"
            ))),
            CARET_RIGHT_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/caret-right.svg"
            ))),
            CLOSE_TAB_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/x-circle.svg"
            ))),
            SQUARE_HALF_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/square-half.svg"
            ))),
            SQUARE_HALF_BOTTOM_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/square-half-bottom.svg"
            ))),
            CUT_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/scissors.svg"
            ))),
            COPY_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/copy.svg"
            ))),
            PASTE_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/clipboard.svg"
            ))),
            RENAME_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/pencil-simple.svg"
            ))),
            NEW_FOLDER_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/folder-plus.svg"
            ))),
            TRASH_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/trash.svg"
            ))),
            DISCONNECT_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/plugs.svg"
            ))),
            RECONNECT_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/plugs-connected.svg"
            ))),
            PLAY_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/play-fill.svg"
            ))),
            PAUSE_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/pause-fill.svg"
            ))),
            STOP_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/stop-fill.svg"
            ))),
            SPEAKER_HIGH_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/speaker-high.svg"
            ))),
            SPEAKER_LOW_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/speaker-low.svg"
            ))),
            SPEAKER_NONE_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/speaker-none.svg"
            ))),
            SPEAKER_SLASH_ICON => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/phosphor/speaker-slash.svg"
            ))),
            _ => FILE_FORMAT_ICONS
                .iter()
                .chain(GOOSE_ART)
                .find_map(|&(asset_path, bytes)| {
                    (asset_path == path).then_some(Cow::Borrowed(bytes))
                }),
        })
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(if path == "icons/explorer" {
            vec![
                GEAR_ICON.into(),
                SEARCH_ICON.into(),
                AI_ICON.into(),
                LOGS_ICON.into(),
                TERMINAL_ICON.into(),
                FOLDER_ICON.into(),
                FILE_ICON.into(),
            ]
        } else if path == "icons/goose" {
            GOOSE_ART.iter().map(|&(file, _)| file.into()).collect()
        } else if path == "icons/phosphor" {
            vec![
                CARET_RIGHT_ICON.into(),
                CLOSE_TAB_ICON.into(),
                SQUARE_HALF_ICON.into(),
                SQUARE_HALF_BOTTOM_ICON.into(),
                CUT_ICON.into(),
                COPY_ICON.into(),
                PASTE_ICON.into(),
                RENAME_ICON.into(),
                NEW_FOLDER_ICON.into(),
                TRASH_ICON.into(),
                DISCONNECT_ICON.into(),
                RECONNECT_ICON.into(),
                PLAY_ICON.into(),
                PAUSE_ICON.into(),
                STOP_ICON.into(),
                SPEAKER_HIGH_ICON.into(),
                SPEAKER_LOW_ICON.into(),
                SPEAKER_NONE_ICON.into(),
                SPEAKER_SLASH_ICON.into(),
            ]
            .into_iter()
            .chain(FILE_FORMAT_ICONS.iter().map(|&(path, _)| path.into()))
            .collect()
        } else {
            Vec::new()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_icon_blinks_using_the_embedded_artwork() {
        let open = Assets.load(APP_ICON).unwrap().unwrap();
        let closed = Assets.load(APP_ICON_BLINK).unwrap().unwrap();
        assert!(open.starts_with(b"<svg "));
        assert_ne!(open, closed);
        assert!(!std::str::from_utf8(&closed).unwrap().contains("url(#eye)"));
    }

    #[test]
    fn selects_format_icons_from_original_filename_bytes() {
        for (name, expected) in [
            (b"source.CPP".as_slice(), "icons/phosphor/file-cpp.svg"),
            (b"style.css", "icons/phosphor/file-css.svg"),
            (b"archive.tar.gz", "icons/phosphor/file-archive.svg"),
            (b"archive.ZIP", "icons/phosphor/file-zip.svg"),
            (b"photo\xff.JPEG", "icons/phosphor/file-jpg.svg"),
            (b".config.json", "icons/phosphor/file-text.svg"),
            (b".css", FILE_ICON),
            (b"README", FILE_ICON),
            (b"name.", FILE_ICON),
            (b"name.unknown", FILE_ICON),
            (b"name.\xff", FILE_ICON),
        ] {
            assert_eq!(file_icon(name, false), expected);
        }
        assert_eq!(file_icon(b"folder.css", true), FOLDER_ICON);
    }

    #[test]
    fn empty_states_have_distinct_embedded_illustrations() {
        let paths = Assets.list("icons/goose").unwrap();
        let unique: std::collections::HashSet<_> = paths
            .iter()
            .map(|path| Assets.load(path).unwrap().unwrap())
            .collect();
        assert_eq!(unique.len(), 5);
    }

    #[test]
    fn format_icons_are_listed_and_embedded() {
        let paths = Assets.list("icons/phosphor").unwrap();
        for &(path, _) in FILE_FORMAT_ICONS {
            assert!(paths.iter().any(|listed| listed.as_ref() == path));
            let svg = Assets.load(path).unwrap().unwrap();
            assert!(svg.starts_with(b"<svg "), "{path}");
        }
    }
}
