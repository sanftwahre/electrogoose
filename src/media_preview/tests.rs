use std::path::Path;

use electro_goose::Tabs;
use gpui::TestAppContext;

use super::*;

fn key(path: &Path, generation: u64) -> PreviewKey {
    PreviewKey {
        workspace: Tabs::default().active_id().unwrap(),
        path: path.to_owned(),
        identity: FileIdentity::from_metadata(&fs::symlink_metadata(path).unwrap()),
        generation,
    }
}

fn photo_fixture(directory: &Path, name: &str, width: u32, height: u32) -> PathBuf {
    let path = directory.join(name);
    image::RgbaImage::from_pixel(width, height, image::Rgba([255, 16, 40, 255]))
        .save(&path)
        .unwrap();
    path
}

#[test]
fn photo_preview_bounds_dimensions_and_reorders_color_channels() {
    let folder = tempfile::tempdir().unwrap();
    let path = photo_fixture(folder.path(), "wide.png", 3_200, 32);
    let key = key(&path, 0);
    let decoded = photo::decode(&key, open_file(&key).unwrap()).unwrap();
    let dimensions = decoded.size(0);
    assert_eq!(dimensions.width, 2_560.into());
    assert_eq!(dimensions.height, 26.into());
    assert_eq!(&decoded.as_bytes(0).unwrap()[..4], &[40, 16, 255, 255]);
}

#[test]
fn corrupt_and_oversized_photos_have_distinct_states() {
    let folder = tempfile::tempdir().unwrap();
    let corrupt = folder.path().join("corrupt.png");
    fs::write(&corrupt, b"not a PNG").unwrap();
    let corrupt = key(&corrupt, 0);
    assert!(matches!(
        photo::decode(&corrupt, open_file(&corrupt).unwrap()),
        Err(PreviewError::Failed(_))
    ));

    let oversized = photo_fixture(folder.path(), "oversized.png", 16_385, 1);
    let oversized = key(&oversized, 0);
    assert!(matches!(
        photo::decode(&oversized, open_file(&oversized).unwrap()),
        Err(PreviewError::Unsupported(_))
    ));
}

#[test]
fn rejects_a_preview_identity_after_same_path_replacement() {
    let folder = tempfile::tempdir().unwrap();
    let path = photo_fixture(folder.path(), "image.png", 4, 4);
    let selected = key(&path, 0);
    let file = open_file(&selected).unwrap();
    let replacement = photo_fixture(folder.path(), "new.png", 4, 4);
    fs::rename(replacement, &path).unwrap();
    assert!(matches!(open_file(&selected), Err(PreviewError::Failed(_))));
    assert!(matches!(
        photo::decode(&selected, file),
        Err(PreviewError::Failed(_))
    ));
}

#[gpui::test]
fn rapid_selection_and_clear_keep_the_current_preview_and_audio_preferences(
    cx: &mut TestAppContext,
) {
    let folder = tempfile::tempdir().unwrap();
    let first = key(&photo_fixture(folder.path(), "one.png", 8, 4), 1);
    let second = key(&photo_fixture(folder.path(), "two.png", 4, 8), 2);
    let preview = cx.update(|cx| cx.new(|_| MediaPreview::default()));
    cx.update(|cx| {
        preview.update(cx, |preview, cx| {
            preview.set_volume(0.25, cx);
            preview.set_muted(true, cx);
            preview.select(Some((first.clone(), MediaKind::Photo)), cx);
            preview.select(Some((second.clone(), MediaKind::Photo)), cx);
        })
    });
    cx.run_until_parked();
    cx.update(|cx| {
        preview.update(cx, |preview, cx| {
            assert_eq!(preview.key, Some(second));
            let Content::Photo(image) = &preview.content else {
                panic!("selection did not produce an image");
            };
            assert_eq!(image.size(0).width, 4.into());
            let reopening = PreviewKey {
                generation: 3,
                ..first
            };
            preview.select(Some((reopening, MediaKind::Photo)), cx);
            preview.select(None, cx);
        })
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let preview = preview.read(cx);
        assert!(preview.key.is_none());
        assert!(matches!(preview.content, Content::Empty));
        assert_eq!(preview.playback().volume, 0.25);
        assert!(preview.playback().muted);
    });
}

#[test]
fn icon_decoding_respects_a_smaller_size_and_file_identity() {
    let dir = tempfile::tempdir().unwrap();
    let path = photo_fixture(dir.path(), "large.png", 512, 256);
    let key = key(&path, 0);
    let picture = photo::sized(&key, open_file(&key).unwrap(), 192).unwrap();
    assert_eq!(picture.size(0).width, 192.into());
    assert_eq!(picture.size(0).height, 96.into());
    std::fs::write(path, b"replacement").unwrap();
    assert!(open_file(&key).is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn sample_video_thumbnail() {
    let Some(path) = std::env::var_os("EG_VIDEO_FIXTURE") else {
        return;
    };
    assert!(
        macos::track_details(Path::new(&path))
            .unwrap()
            .1
            .contains("fps")
    );
    for fraction in [0.05, 0.55, 0.95] {
        let (image, duration) =
            macos::thumbnail(Path::new(&path), fraction).expect("video thumbnail");
        assert!(duration > 0. && image.width() <= 192 && image.height() <= 192);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn scrub_and_trim_sample_distinct_frames_of_a_changing_clip() {
    // An arbitrary EG_VIDEO_FIXTURE may be a static shot. Use a changing test pattern here.
    let Some(path) = std::env::var_os("EG_MOTION_FIXTURE") else {
        return;
    };
    let frames: std::collections::HashSet<_> = (0..10)
        .map(|s| {
            macos::thumbnail(Path::new(&path), (s as f64 + 0.5) / 10.0)
                .unwrap()
                .0
                .into_raw()
        })
        .collect();
    assert_eq!(frames.len(), 10, "expected a different frame in each slot");
}
