//! The GPUI foreground executor owns the player, its item, and the frame output.
use std::{
    ffi::{CString, c_void},
    os::unix::ffi::OsStrExt,
    path::Path,
    ptr::{self, NonNull},
    time::{Duration, Instant},
};

use block2::RcBlock;
use core_foundation::{
    base::{CFType, TCFType},
    boolean::CFBoolean,
    dictionary::CFDictionary,
    number::CFNumber,
    string::CFString,
};
use core_video::pixel_buffer::{
    CVPixelBuffer, CVPixelBufferRef, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
};
use objc2::{
    Encode, Encoding, RefEncode, class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, Bool},
    sel,
};
use objc2_foundation::{NSString, NSURL};
use tokio::sync::mpsc;

use super::PreviewError;

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

// These encodings match the CoreMedia C definition and Objective-C method signatures.
unsafe impl Encode for CMTime {
    const ENCODING: Encoding = Encoding::Struct(
        "?",
        &[
            Encoding::LongLong,
            Encoding::Int,
            Encoding::UInt,
            Encoding::LongLong,
        ],
    );
}
unsafe impl RefEncode for CMTime {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
}

#[repr(C)]
struct CMTimeRange {
    start: CMTime,
    duration: CMTime,
}

// CMTimeRange is an anonymous C structure containing two anonymous CMTimes.
unsafe impl Encode for CMTimeRange {
    const ENCODING: Encoding = Encoding::Struct("?", &[CMTime::ENCODING, CMTime::ENCODING]);
}

#[repr(C)]
struct CVBuffer {
    _opaque: [u8; 0],
}

// Objective-C returns these opaque Core Video buffers by pointer.
unsafe impl RefEncode for CVBuffer {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CVBuffer", &[]));
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMTimeMakeWithSeconds(seconds: f64, preferred_timescale: i32) -> CMTime;
    fn CMTimeGetSeconds(time: CMTime) -> f64;
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVPixelBufferGetIOSurface(buffer: CVPixelBufferRef) -> *const c_void;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TrackSize(f64, f64);
unsafe impl Encode for TrackSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[Encoding::Double, Encoding::Double]);
}
struct Composition(Retained<AnyObject>);

// AVVideoComposition's immutable instances are Sendable. The callback passes
// the composition across executors once, to the foreground player.
unsafe impl Send for Composition {}

pub(super) struct PreparedVideo {
    asset: Option<Retained<AnyObject>>,
    composition: Option<mpsc::Receiver<Result<Composition, PreviewError>>>,
}

impl PreparedVideo {
    pub(super) fn begin(path: &Path) -> Result<Self, PreviewError> {
        autoreleasepool(|_| {
            let asset = url_asset(path)?;
            let class = class!(AVVideoComposition);
            let available: Bool = unsafe {
                msg_send![class, respondsToSelector: sel!(videoCompositionWithPropertiesOfAsset:completionHandler:)]
            };
            let composition = if available.as_bool() {
                let (sender, receiver) = mpsc::channel(1);
                let callback = RcBlock::new(move |value: *mut AnyObject, error: *mut AnyObject| {
                    // AVFoundation owns the callback parameters for this invocation.
                    let result = unsafe { Retained::retain(value) }
                        .map(Composition)
                        .ok_or_else(|| playback_error(error, "Could not open the video."));
                    let _ = sender.try_send(result);
                });
                let _: () = unsafe {
                    msg_send![class, videoCompositionWithPropertiesOfAsset: &*asset, completionHandler: &*callback]
                };
                Some(receiver)
            } else {
                None
            };
            Ok(Self {
                asset: Some(asset),
                composition,
            })
        })
    }

    pub(super) async fn finish(
        mut self,
        executor: &gpui::BackgroundExecutor,
    ) -> Result<VideoSetup, PreviewError> {
        let composition = match &mut self.composition {
            Some(receiver) => {
                let started = Instant::now();
                loop {
                    match receiver.try_recv() {
                        Ok(result) => break Some(result?),
                        Err(mpsc::error::TryRecvError::Empty)
                            if started.elapsed() < Duration::from_secs(8) =>
                        {
                            executor.timer(Duration::from_millis(25)).await;
                        }
                        Err(_) => {
                            return Err(PreviewError::Failed(
                                "Video preparation did not complete.".into(),
                            ));
                        }
                    }
                }
            }
            None => None,
        };
        Ok(VideoSetup {
            asset: self.asset.take().expect("the prepared asset is taken once"),
            composition,
        })
    }
}

fn url_asset(path: &Path) -> Result<Retained<AnyObject>, PreviewError> {
    let name = CString::new(path.as_os_str().as_bytes()).map_err(PreviewError::read)?;
    // The URL copies this nul-terminated filesystem representation and
    // retains the original bytes, including non-Unicode names.
    let url = unsafe {
        NSURL::fileURLWithFileSystemRepresentation_isDirectory_relativeToURL(
            NonNull::new_unchecked(name.as_ptr().cast_mut()),
            false,
            None,
        )
    };
    let asset: Option<Retained<AnyObject>> = unsafe {
        msg_send![class!(AVURLAsset), URLAssetWithURL: &*url, options: ptr::null::<AnyObject>()]
    };
    asset.ok_or_else(|| PreviewError::Failed("Could not create a video asset.".into()))
}

// Track enumeration and timing can require synchronous I/O. Run this on a
// background executor with an asset independent of the foreground player.
pub(super) fn track_details(path: &Path) -> Option<(Option<f64>, String)> {
    autoreleasepool(|_| {
        let asset = url_asset(path).ok()?;
        let media_type = NSString::from_str("vide");
        let tracks: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*asset, tracksWithMediaType: &*media_type] };
        let track: Option<Retained<AnyObject>> = unsafe { msg_send![&*tracks?, firstObject] };
        let track = track?;
        let range: CMTimeRange = unsafe { msg_send![&*track, timeRange] };
        let fps: f32 = unsafe { msg_send![&*track, nominalFrameRate] };
        let size: TrackSize = unsafe { msg_send![&*track, naturalSize] };
        let mut details = format!("{:.0} × {:.0}", size.0, size.1);
        if fps.is_finite() && fps > 0. {
            details.push_str(&format!(" · {fps:.2} fps"));
        }
        Some((compy_seconds(range.duration), details))
    })
}

fn compy_seconds(time: CMTime) -> Option<f64> {
    if time.timescale <= 0 || time.value <= 0 || seconds(time).is_none() {
        return None;
    }
    // FFprobe emits six decimal places for stream durations. Quantize down
    // while still using the exact native rational to avoid a rejected end.
    let micros = i128::from(time.value) * 1_000_000 / i128::from(time.timescale);
    (micros > 0).then_some(micros as f64 / 1_000_000.0)
}

impl Drop for PreparedVideo {
    fn drop(&mut self) {
        if let Some(asset) = &self.asset {
            let _: () = unsafe { msg_send![&**asset, cancelLoading] };
        }
    }
}

pub(super) struct VideoSetup {
    asset: Retained<AnyObject>,
    composition: Option<Composition>,
}

pub(super) struct Video {
    player: Retained<AnyObject>,
    item: Retained<AnyObject>,
    output: Retained<AnyObject>,
}

pub(super) struct VideoTick {
    pub elapsed: f64,
    pub duration: Option<f64>,
    pub playing: bool,
    pub frame: Option<CVPixelBuffer>,
}

impl Video {
    pub(super) fn open(setup: VideoSetup, volume: f32, muted: bool) -> Result<Self, PreviewError> {
        autoreleasepool(|_| {
            let attributes = pixel_attributes();
            // Every object is retained before leaving the pool. The renderer
            // expects full-range NV12 in an IOSurface-backed pixel buffer.
            let output: Option<Retained<AnyObject>> = unsafe {
                let allocated = msg_send![class!(AVPlayerItemVideoOutput), alloc];
                msg_send![allocated, initWithPixelBufferAttributes: attributes.as_concrete_TypeRef().cast::<AnyObject>()]
            };
            let item: Option<Retained<AnyObject>> =
                unsafe { msg_send![class!(AVPlayerItem), playerItemWithAsset: &*setup.asset] };
            let (Some(output), Some(item)) = (output, item) else {
                return Err(PreviewError::Failed(
                    "Could not create video output.".into(),
                ));
            };
            if let Some(composition) = setup.composition {
                let instructions: *mut AnyObject =
                    unsafe { msg_send![&*composition.0, instructions] };
                let count: usize = unsafe { msg_send![instructions, count] };
                if count == 0 {
                    return Err(PreviewError::Unsupported(
                        "The file has no video track.".into(),
                    ));
                }
                let _: () = unsafe { msg_send![&*item, setVideoComposition: &*composition.0] };
            }
            let _: () = unsafe { msg_send![&*item, addOutput: &*output] };
            let player: Option<Retained<AnyObject>> =
                unsafe { msg_send![class!(AVPlayer), playerWithPlayerItem: &*item] };
            let player = player
                .ok_or_else(|| PreviewError::Failed("Could not create the video player.".into()))?;
            let video = Self {
                player,
                item,
                output,
            };
            video.set_volume(volume);
            video.set_muted(muted);
            video.play();
            Ok(video)
        })
    }

    pub(super) fn tick(&self) -> Result<VideoTick, PreviewError> {
        autoreleasepool(|_| {
            // AVPlayer/AVPlayerItem status enum uses NSInteger, failed = 2.
            let item_status: isize = unsafe { msg_send![&*self.item, status] };
            let player_status: isize = unsafe { msg_send![&*self.player, status] };
            if item_status == 2 || player_status == 2 {
                let failed = if item_status == 2 {
                    &self.item
                } else {
                    &self.player
                };
                let error: *mut AnyObject = unsafe { msg_send![&**failed, error] };
                return Err(playback_error(error, "Video playback failed."));
            }

            let item_time: CMTime = unsafe { msg_send![&*self.player, currentTime] };
            let item_duration: CMTime = unsafe { msg_send![&*self.item, duration] };
            let duration = seconds(item_duration).filter(|seconds| *seconds > 0.0);
            let elapsed = seconds(item_time).unwrap_or(0.0);
            // timeControlStatus includes buffering after play is requested.
            let status: isize = unsafe { msg_send![&*self.player, timeControlStatus] };
            let frame_time = match duration {
                Some(end) if elapsed >= end => unsafe {
                    CMTimeMakeWithSeconds((end - 0.001).max(0.0), 60_000)
                },
                _ => item_time,
            };
            let has_frame: Bool =
                unsafe { msg_send![&*self.output, hasNewPixelBufferForItemTime: frame_time] };
            let frame = if has_frame.as_bool() {
                let pixel_buffer: *mut CVBuffer = unsafe {
                    msg_send![&*self.output, copyPixelBufferForItemTime: frame_time, itemTimeForDisplay: ptr::null_mut::<CMTime>()]
                };
                let pixel_buffer: CVPixelBufferRef = pixel_buffer.cast();
                if pixel_buffer.is_null() {
                    None
                } else {
                    // The Copy naming rule transfers one owned reference.
                    let frame = unsafe { CVPixelBuffer::wrap_under_create_rule(pixel_buffer) };
                    if frame.get_pixel_format() != kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
                        || frame.get_plane_count() != 2
                        || unsafe { CVPixelBufferGetIOSurface(pixel_buffer) }.is_null()
                    {
                        return Err(PreviewError::Unsupported(
                            "The decoder returned a video frame the preview cannot display.".into(),
                        ));
                    }
                    Some(frame)
                }
            } else {
                None
            };
            Ok(VideoTick {
                elapsed,
                duration,
                playing: status != 0,
                frame,
            })
        })
    }

    pub(super) fn seek(&self, seconds: f64) {
        unsafe {
            let time = CMTimeMakeWithSeconds(seconds, 60_000);
            let zero = CMTimeMakeWithSeconds(0.0, 60_000);
            let _: () = msg_send![&*self.player, seekToTime: time, toleranceBefore: zero, toleranceAfter: zero];
        }
    }

    pub(super) fn play(&self) {
        let _: () = unsafe { msg_send![&*self.player, play] };
    }

    pub(super) fn pause(&self) {
        let _: () = unsafe { msg_send![&*self.player, pause] };
    }

    pub(super) fn set_volume(&self, volume: f32) {
        let _: () = unsafe { msg_send![&*self.player, setVolume: volume] };
    }

    pub(super) fn set_muted(&self, muted: bool) {
        let _: () = unsafe { msg_send![&*self.player, setMuted: Bool::new(muted)] };
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        self.pause();
        unsafe {
            let _: () = msg_send![&*self.item, cancelPendingSeeks];
            let _: () = msg_send![&*self.item, removeOutput: &*self.output];
            let _: () = msg_send![&*self.player, replaceCurrentItemWithPlayerItem: ptr::null::<AnyObject>()];
        }
    }
}

fn pixel_attributes() -> CFDictionary<CFType, CFType> {
    let io_surface = CFDictionary::<CFType, CFType>::from_CFType_pairs(&[]);
    unsafe {
        CFDictionary::from_CFType_pairs(&[
            (
                CFString::wrap_under_get_rule(kCVPixelBufferPixelFormatTypeKey).as_CFType(),
                CFNumber::from(i64::from(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange))
                    .as_CFType(),
            ),
            (
                CFString::wrap_under_get_rule(kCVPixelBufferMetalCompatibilityKey).as_CFType(),
                CFBoolean::true_value().as_CFType(),
            ),
            (
                CFString::wrap_under_get_rule(kCVPixelBufferIOSurfacePropertiesKey).as_CFType(),
                io_surface.as_CFType(),
            ),
        ])
    }
}

fn seconds(time: CMTime) -> Option<f64> {
    let value = unsafe { CMTimeGetSeconds(time) };
    (value.is_finite() && value >= 0.0).then_some(value)
}

fn playback_error(error: *mut AnyObject, fallback: &str) -> PreviewError {
    if error.is_null() {
        return PreviewError::Failed(fallback.into());
    }
    // NSError is valid for the caller's autorelease pool or callback scope.
    let code: isize = unsafe { msg_send![error, code] };
    let description: Option<Retained<NSString>> = unsafe { msg_send![error, localizedDescription] };
    let message =
        description.map_or_else(|| fallback.into(), |description| description.to_string());
    if matches!(code, -11828 | -11833 | -11835 | -11838) {
        PreviewError::Unsupported(format!("This video cannot be previewed. {message}"))
    } else {
        PreviewError::Failed(format!("{fallback} {message}"))
    }
}

// AVAssetImageGenerator owns the decode. The returned CGImage has copy ownership.
// Only pass a bounded BGRA frame back to GPUI, never the asset or generator.
pub(super) fn thumbnail(path: &Path, fraction: f64) -> Option<(image::RgbaImage, f64)> {
    #[repr(C)]
    struct Image {
        _private: [u8; 0],
    }
    unsafe impl RefEncode for Image {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
    }
    autoreleasepool(|_| {
        let asset = url_asset(path).ok()?;
        // The local asset, generator and output all live inside this pool.
        unsafe {
            let duration = seconds(msg_send![&*asset, duration])?;
            let maker: Option<Retained<AnyObject>> =
                msg_send![class!(AVAssetImageGenerator),assetImageGeneratorWithAsset:&*asset];
            let maker = maker?;
            let _: () = msg_send![&*maker,setAppliesPreferredTrackTransform:Bool::YES];
            let _: () = msg_send![&*maker,setMaximumSize:TrackSize(192.,192.)];
            // A single keyframe may otherwise satisfy every slot in a short clip.
            let zero = CMTimeMakeWithSeconds(0.0, 600);
            let _: () = msg_send![&*maker, setRequestedTimeToleranceBefore: zero];
            let _: () = msg_send![&*maker, setRequestedTimeToleranceAfter: zero];
            let time = CMTimeMakeWithSeconds(duration * fraction, 600);
            let raw: *mut Image = msg_send![&*maker,copyCGImageAtTime:time, actualTime:ptr::null_mut::<CMTime>(), error:ptr::null_mut::<*mut AnyObject>()];
            let frame = CFType::wrap_under_create_rule(NonNull::new(raw)?.as_ptr().cast());
            Some((
                super::imageio::render_thumbnail(&frame, 192).ok()?,
                duration,
            ))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compy_duration_does_not_exceed_the_reported_stream_precision() {
        let frame_time = CMTime {
            value: 94,
            timescale: 30,
            flags: 1,
            epoch: 0,
        };
        assert_eq!(compy_seconds(frame_time), Some(3.133333));
        let unavailable = CMTime {
            flags: 0,
            ..frame_time
        };
        assert_eq!(compy_seconds(unavailable), None);
    }
}
