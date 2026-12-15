# Media spike (macOS)

This directory contains the standalone experiments that preceded Media Mode's
native preview. The production backend is in
[src/media_preview](../../src/media_preview).

## Media Mode verification

On Apple Silicon with macOS 26.7.3, the GPUI window rendered generated H.264
video with AAC audio in MP4 and MOV containers. The MOV had a 90-degree track
rotation and rendered as portrait. Both clips auto-started, reported duration,
paused, sought to a requested playback time, and resumed. The window test read
back volume and mute from the native player and checked that clearing the
preview or closing the window stops playback and detaches the item and output.

A clip with audio extending past the video confirmed the difference between
the playback timeline and the Compy interval. Start–end uses the video track
duration, rounded down to FFprobe's six decimal places. The playback slider
uses AVFoundation's item duration.

The same GPUI check displayed PNG and HEIC photos. A generated H.264/AAC MKV
and a VP9/Opus WebM produced a visible unsupported state. Compy's default photo
extensions are JPG, JPEG, PNG, WebP, GIF, and HEIC. Electro Goose uses the image
decoder for JPG, JPEG, PNG, WebP, and GIF and macOS Image I/O for HEIC.
GIF preview shows the first frame. Compy's default video extensions are MP4,
MOV, MKV, and WebM. All four are eligible for copy, and the supported playback
formats depend on the installed system decoders.

The macOS app links AVFoundation, CoreMedia, CoreVideo, ImageIO, and
CoreGraphics and uses GPUI's Metal renderer. Release builds use the system
frameworks. Swift and FFmpeg are used only by the experiments and fixture
generation. macOS 13 and later can prepare track transforms through the
asynchronous AVFoundation composition API. Older systems fall back to direct
player output. Integrated playback on older macOS versions and on other
platforms has not been verified.

## Original spike findings

- GPUI 0.2.2 has an asynchronous image element and, on macOS, a `surface`
  element that accepts a Core Video pixel buffer. It does not provide a local
  video player. `examples/image_spike.rs` exercises image loading with visible
  loading and failure states. The user confirmed that the image displayed.
- AVFoundation is the leading macOS candidate. The standalone Swift probe
  creates an `AVPlayer`, requests BGRA pixel buffers from
  `AVPlayerItemVideoOutput`, plays, seeks, and requests another frame. On an
  Apple Silicon Mac with macOS 26, it decoded an H.264 MP4 and obtained frames
  before and after a 1.5-second seek. It then paused and detached its output
  and item. This tests frame delivery and explicit teardown, not leak-free
  cleanup, audio, rendering in GPUI, or an interactive player.
- `player_window.swift` adds a standalone AVKit window with native playback
  controls, playback error reporting and explicit close cleanup. It compiles and
  starts; the user confirmed that video displayed. Interactive seeking and
  window-close cleanup have not been independently verified. It is separate
  from GPUI.
- The same probe failed to decode in the command sandbox with AVFoundation
  error -11821 / OSStatus -12911, and succeeded outside it. A failure under a
  restricted environment does not establish that the file format is unsupported.
- The proposed integration route was an isolated macOS adapter delivering Core
  Video buffers to GPUI's surface, with playback and callbacks tied to the
  selected preview's lifetime. Rust/Objective-C bindings, pixel-buffer type
  compatibility, main-thread ownership, frame scheduling, audio, error
  reporting, and release behavior still need an integrated prototype before
  adopting it. No promise is made for other platforms.
- AVFoundation is supplied by macOS; a release would use system frameworks
  rather than bundle a separate decoder, subject to Apple's platform and
  distribution terms. The successful H.264/MP4 sample is the only tested
  codec/container combination; do not infer a complete support matrix.
- GStreamer is a cross-platform alternative, but packaging its runtime and
  plugins and reviewing the license and codec implications of the chosen
  components would add work. It has not been tested here. See
  [GStreamer licensing](https://gstreamer.freedesktop.org/documentation/frequently-asked-questions/licensing.html)
  and [Apple's video output documentation](https://developer.apple.com/documentation/avfoundation/avplayeritemvideooutput).
- The design called for a visible failure and a context-menu action to open
  the file in its system default application.

## Reproduce

The image example accepts a local path without converting it to UTF-8:

```sh
cargo run --example image_spike -- /absolute/path/to/image.png
```

On macOS with Xcode command-line tools, compile and run the native probe:

```sh
swiftc -parse-as-library spikes/media/avplayer_probe.swift -o /tmp/electro-goose-avplayer-probe
/tmp/electro-goose-avplayer-probe /absolute/path/to/video.mp4
```

To launch the separate interactive native window, compile and run:

```sh
swiftc spikes/media/player_window.swift -o /tmp/electro-goose-player-window
/tmp/electro-goose-player-window /absolute/path/to/video.mp4
```

The video used by the frame probe must be longer than two seconds and contain a video track. To create
an expendable test fixture, if FFmpeg with libx264 is installed:

```sh
ffmpeg -f lavfi -i testsrc2=size=320x180:rate=30 -t 4 -c:v libx264 -pix_fmt yuv420p /tmp/electro-goose-spike.mp4
/tmp/electro-goose-avplayer-probe /tmp/electro-goose-spike.mp4
```

The probe is intentionally time-limited and returns an error if playback or
frame delivery fails. Run outside restrictive sandboxes when testing native
video services. Neither Swift nor FFmpeg is an application runtime dependency.
