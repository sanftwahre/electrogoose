//! One locally owned preview in each Media Mode window.
#[cfg(target_os = "macos")]
mod imageio;
#[cfg(target_os = "macos")]
mod macos;
mod photo;
#[cfg(test)]
mod tests;
pub(crate) mod thumbnails;

use std::{
    fs::{self, File},
    io,
    path::PathBuf,
    sync::Arc,
};

use electro_goose::{
    TabId,
    media::{FileIdentity, MediaKind},
};
use gpui::{AnyElement, Context, ObjectFit, RenderImage, Task, div, img, prelude::*};
use tokio::sync::Semaphore;

#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct PreviewKey {
    pub workspace: TabId,
    pub path: PathBuf,
    pub identity: FileIdentity,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Playback {
    pub duration: Option<f64>,
    pub merge_duration: Option<f64>,
    pub elapsed: f64,
    pub playing: bool,
    pub available: bool,
    pub volume: f32,
    pub muted: bool,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            duration: None,
            merge_duration: None,
            elapsed: 0.0,
            playing: false,
            available: false,
            volume: 1.0,
            muted: false,
        }
    }
}

#[derive(Debug)]
enum PreviewError {
    Unsupported(String),
    Failed(String),
}

impl PreviewError {
    fn read(error: impl std::fmt::Display) -> Self {
        Self::Failed(format!("Could not read the preview file. {error}"))
    }

    fn changed() -> Self {
        Self::Failed("The file changed. Refresh the source folder to preview it.".into())
    }

    fn message(&self) -> &str {
        match self {
            Self::Unsupported(message) | Self::Failed(message) => message,
        }
    }
}

#[derive(Default)]
enum Content {
    #[default]
    Empty,
    Loading(MediaKind),
    Photo(Arc<RenderImage>),
    #[cfg(target_os = "macos")]
    Video(core_video::pixel_buffer::CVPixelBuffer),
    Error(PreviewError),
}

pub(super) struct MediaPreview {
    key: Option<PreviewKey>,
    details: Option<String>,
    content: Content,
    playback: Playback,
    work: Option<Task<()>>,
    decode_slot: Arc<Semaphore>,
    #[cfg(target_os = "macos")]
    player: Option<macos::Video>,
    #[cfg(target_os = "macos")]
    seek_target: Option<(f64, Instant)>,
}

impl Default for MediaPreview {
    fn default() -> Self {
        Self {
            key: None,
            details: None,
            content: Content::default(),
            playback: Playback::default(),
            work: None,
            decode_slot: Arc::new(Semaphore::new(1)),
            #[cfg(target_os = "macos")]
            player: None,
            #[cfg(target_os = "macos")]
            seek_target: None,
        }
    }
}

impl MediaPreview {
    pub(super) fn select(
        &mut self,
        target: Option<(PreviewKey, MediaKind)>,
        cx: &mut Context<Self>,
    ) {
        if self.key.as_ref() == target.as_ref().map(|(key, _)| key) {
            return;
        }
        self.work = None;
        self.details = None;
        self.stop_playback();
        if let Content::Photo(image) = std::mem::take(&mut self.content) {
            // The window is back in the app when the deferred effect runs.
            cx.defer(move |cx| cx.drop_image(image, None));
        }
        self.key = target.as_ref().map(|(key, _)| key.clone());
        let Some((key, kind)) = target else {
            cx.notify();
            return;
        };
        self.content = Content::Loading(kind);
        match kind {
            MediaKind::Photo => self.load_photo(key, cx),
            MediaKind::Video => self.load_video(key, cx),
        }
        cx.notify();
    }

    fn load_photo(&mut self, key: PreviewKey, cx: &mut Context<Self>) {
        let input = key.clone();
        let slot = self.decode_slot.clone();
        let decode = cx.background_executor().spawn(async move {
            // A decode already running can finish when its result is dropped.
            // The permit bounds memory use during rapid selection changes.
            let _permit = slot.acquire().await.map_err(PreviewError::read)?;
            let file = open_file(&input)?;
            photo::full(&input, file)
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let decoded = decode.await;
            let _ = this.update(cx, |preview, cx| {
                if preview.key.as_ref() == Some(&key) {
                    preview.content = match decoded {
                        Ok((image, details)) => {
                            preview.details = details;
                            Content::Photo(image)
                        }
                        Err(error) => Content::Error(error),
                    };
                    cx.notify();
                }
            });
        }));
    }

    #[cfg(target_os = "macos")]
    fn load_video(&mut self, key: PreviewKey, cx: &mut Context<Self>) {
        let input = key.clone();
        let verify = cx
            .background_executor()
            .spawn(async move { open_file(&input).map(drop) });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = async {
                verify.await?;
                if !this
                    .read_with(cx, |preview, _| preview.key.as_ref() == Some(&key))
                    .unwrap_or(false)
                {
                    return Ok(());
                }
                let input = key.clone();
                let (report_duration, mut merge_duration) = tokio::sync::oneshot::channel();
                let _read_duration = cx.background_executor().spawn(async move {
                    let result = open_file(&input).and_then(|file| {
                        let duration = macos::track_details(&input.path);
                        validate_file(&input, &file)?;
                        Ok(duration)
                    });
                    let _ = report_duration.send(result);
                });
                let setup = macos::PreparedVideo::begin(&key.path)?
                    .finish(cx.background_executor())
                    .await?;
                let input = key.clone();
                cx.background_executor()
                    .spawn(async move { open_file(&input).map(drop) })
                    .await?;
                let opened = this
                    .update(cx, |preview, cx| {
                        if preview.key.as_ref() != Some(&key) {
                            return Ok(false);
                        }
                        let Playback { volume, muted, .. } = preview.playback;
                        preview.player = Some(macos::Video::open(setup, volume, muted)?);
                        preview.playback.available = true;
                        preview.playback.playing = true;
                        cx.notify();
                        Ok(true)
                    })
                    .unwrap_or(Ok(false))?;
                if !opened {
                    return Ok(());
                }

                let started = Instant::now();
                let mut last_identity_check = started;
                loop {
                    if let Ok(duration) = merge_duration.try_recv() {
                        let duration = duration?;
                        let _ = this.update(cx, |preview, cx| {
                            if preview.key.as_ref() == Some(&key) {
                                preview.playback.merge_duration =
                                    duration.as_ref().and_then(|d| d.0);
                                preview.details = duration.map(|d| d.1);
                                cx.notify();
                            }
                        });
                    }
                    let delay = this
                        .update(cx, |preview, cx| preview.poll_video(&key, started, cx))
                        .unwrap_or(Ok(None))?;
                    let Some(delay) = delay else { return Ok(()) };
                    cx.background_executor().timer(delay).await;
                    if last_identity_check.elapsed() >= Duration::from_secs(1) {
                        let input = key.clone();
                        cx.background_executor()
                            .spawn(async move { open_file(&input).map(drop) })
                            .await?;
                        last_identity_check = Instant::now();
                    }
                }
            }
            .await;
            if let Err(error) = result {
                let _ = this.update(cx, |preview, cx| {
                    if preview.key.as_ref() == Some(&key) {
                        preview.stop_playback();
                        preview.content = Content::Error(error);
                        cx.notify();
                    }
                });
            }
        }));
    }

    #[cfg(not(target_os = "macos"))]
    fn load_video(&mut self, _: PreviewKey, _: &mut Context<Self>) {
        self.content = Content::Error(PreviewError::Unsupported(
            "Video preview is unavailable on this platform.".into(),
        ));
    }

    #[cfg(target_os = "macos")]
    fn poll_video(
        &mut self,
        key: &PreviewKey,
        started: Instant,
        cx: &mut Context<Self>,
    ) -> Result<Option<Duration>, PreviewError> {
        if self.key.as_ref() != Some(key) {
            return Ok(None);
        }
        let Some(player) = &self.player else {
            return Ok(None);
        };
        let tick = player.tick()?;
        let loading = matches!(self.content, Content::Loading(_));
        if loading && tick.frame.is_none() && started.elapsed() >= Duration::from_secs(8) {
            return Err(PreviewError::Failed(
                "The video did not produce a preview frame.".into(),
            ));
        }
        let mut elapsed = tick
            .duration
            .map_or(tick.elapsed, |end| tick.elapsed.min(end));
        if let Some((target, requested_at)) = self.seek_target {
            if (target - elapsed).abs() < 0.12 || requested_at.elapsed() >= Duration::from_secs(2) {
                self.seek_target = None;
            } else {
                elapsed = target;
            }
        }
        let controls_changed = self.playback.duration != tick.duration
            || self.playback.playing != tick.playing
            || (self.playback.elapsed - elapsed).abs() >= 0.05;
        let has_frame = tick.frame.is_some();
        if let Some(frame) = tick.frame {
            self.content = Content::Video(frame);
        }
        self.playback.playing = tick.playing;
        self.playback.duration = tick.duration;
        if controls_changed || has_frame {
            self.playback.elapsed = elapsed;
            cx.notify();
        }
        let delay = if tick.playing || loading || self.seek_target.is_some() {
            Duration::from_millis(16)
        } else {
            Duration::from_millis(150)
        };
        Ok(Some(delay))
    }

    pub(crate) fn target(&self) -> Option<&PreviewKey> {
        self.key.as_ref()
    }
    pub(crate) fn is_picture(&self) -> bool {
        matches!(self.content, Content::Photo(_))
    }
    pub(crate) fn has_frame(&self) -> bool {
        match self.content {
            Content::Photo(_) => true,
            #[cfg(target_os = "macos")]
            Content::Video(_) => true,
            _ => false,
        }
    }
    pub(crate) fn metadata(&self) -> String {
        let mut text = self
            .key
            .as_ref()
            .map(|k| crate::operations::amount(k.identity.size_bytes()))
            .unwrap_or_default();
        if let Some(details) = &self.details {
            text.push_str(" · ");
            text.push_str(details);
        }
        if let Some(duration) = self.playback.duration {
            text.push_str(&format!(
                " · {:.1} / {duration:.1} s",
                self.playback.elapsed
            ));
        }
        text
    }
    pub(super) fn content(&self) -> AnyElement {
        match &self.content {
            // Use the pane's final bounds so the photo's intrinsic size cannot affect layout.
            Content::Photo(image) => img(image.clone())
                .debug_selector(|| "media-preview-photo".into())
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            #[cfg(target_os = "macos")]
            Content::Video(frame) => gpui::surface(frame.clone())
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Content::Empty => message("Select a photo or video to preview."),
            Content::Loading(MediaKind::Photo) => message("Loading photo…"),
            Content::Loading(MediaKind::Video) => message("Loading video…"),
            Content::Error(error) => message(error.message()),
        }
    }

    pub(super) fn can_open_externally(&self) -> bool {
        matches!(self.content, Content::Error(_))
    }

    pub(super) fn playback(&self) -> Playback {
        self.playback
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(super) fn set_test_merge_duration(&mut self, duration: f64, cx: &mut Context<Self>) {
        self.work = None;
        self.playback.merge_duration = Some(duration);
        cx.notify();
    }

    pub(super) fn seek(&mut self, #[allow(unused_variables)] seconds: f64, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if let Some(player) = &self.player
            && seconds.is_finite()
            && (seconds == 0.0 || self.playback.duration.is_some())
        {
            let target = seconds.clamp(0.0, self.playback.duration.unwrap_or(0.0));
            player.seek(target);
            self.seek_target = Some((target, Instant::now()));
            self.playback.elapsed = target;
            cx.notify();
        }
        #[cfg(not(target_os = "macos"))]
        let _ = cx;
    }

    pub(super) fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if let Some(player) = &self.player {
            if self.playback.playing {
                player.pause();
            } else {
                if self
                    .playback
                    .duration
                    .is_some_and(|duration| self.playback.elapsed >= duration - 0.001)
                {
                    player.seek(0.0);
                    self.seek_target = Some((0.0, Instant::now()));
                    self.playback.elapsed = 0.0;
                }
                player.play();
            }
            self.playback.playing = !self.playback.playing;
            cx.notify();
        }
        #[cfg(not(target_os = "macos"))]
        let _ = cx;
    }

    pub(super) fn stop(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if let Some(player) = &self.player {
            player.pause();
            self.playback.playing = false;
            self.seek(0.0, cx);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = cx;
    }

    pub(super) fn set_volume(&mut self, level: f32, cx: &mut Context<Self>) {
        if level.is_finite() {
            self.playback.volume = level.clamp(0.0, 1.0);
            #[cfg(target_os = "macos")]
            if let Some(player) = &self.player {
                player.set_volume(self.playback.volume);
            }
            cx.notify();
        }
    }

    pub(super) fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        self.playback.muted = muted;
        #[cfg(target_os = "macos")]
        if let Some(player) = &self.player {
            player.set_muted(muted);
        }
        cx.notify();
    }

    fn stop_playback(&mut self) {
        #[cfg(target_os = "macos")]
        {
            self.player = None;
            self.seek_target = None;
        }
        self.playback = Playback {
            volume: self.playback.volume,
            muted: self.playback.muted,
            ..Playback::default()
        };
    }
}

fn message(text: &str) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_center()
        .p_3()
        .child(text.to_owned())
        .into_any_element()
}

fn open_file(key: &PreviewKey) -> Result<File, PreviewError> {
    let metadata = fs::symlink_metadata(&key.path).map_err(PreviewError::read)?;
    if !matches_identity(key, &metadata) {
        return Err(PreviewError::changed());
    }
    let file = open_regular_path(key).map_err(PreviewError::read)?;
    validate_file(key, &file)?;
    Ok(file)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn open_regular_path(key: &PreviewKey) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, open};
    // A replacement symlink or FIFO must not redirect or block the worker.
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    Ok(File::from(open(&key.path, flags, Mode::empty())?))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn open_regular_path(key: &PreviewKey) -> io::Result<File> {
    File::open(&key.path)
}

fn validate_file(key: &PreviewKey, file: &File) -> Result<(), PreviewError> {
    let opened = file.metadata().map_err(PreviewError::read)?;
    let current = fs::symlink_metadata(&key.path).map_err(PreviewError::read)?;
    if matches_identity(key, &opened) && matches_identity(key, &current) {
        Ok(())
    } else {
        Err(PreviewError::changed())
    }
}

fn matches_identity(key: &PreviewKey, metadata: &fs::Metadata) -> bool {
    metadata.is_file() && FileIdentity::from_metadata(metadata) == key.identity
}

pub(crate) fn comparison_digest(key: &PreviewKey) -> Result<[u8; 32], String> {
    cancellable_digest(key, || false)
}

pub(crate) fn cancellable_digest(
    key: &PreviewKey,
    cancelled: impl Fn() -> bool,
) -> Result<[u8; 32], String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let file = open_file(key).map_err(|e| e.message().to_owned())?;
    let mut hash = Sha256::new();
    let mut input = (&file).take(key.identity.size_bytes());
    let mut buffer = [0_u8; 64 * 1024];
    while input.limit() != 0 {
        if cancelled() {
            return Err("Cancelled".into());
        }
        match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hash.update(&buffer[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    validate_file(key, &file).map_err(|e| e.message().to_owned())?;
    if input.limit() != 0 {
        return Err("Unexpected file length".into());
    }
    Ok(hash.finalize().into())
}
