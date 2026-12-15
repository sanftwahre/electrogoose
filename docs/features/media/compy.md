# Compy video selections

F8 always copies the original bytes. The playhead controls playback.
**Include in Compy merge** controls the excerpt Compy will use later.
Turning off **Settings → Media Mode → Create video JSON files** hides the
controls and copies without generating JSON. Existing files stay intact.

## Choose the output

| Choice | Effect during the album merge | Output alongside the copied video |
| --- | --- | --- |
| **Default** | Use Compy's `timeline.video_max_duration`. A positive value limits the clip to the first N seconds and `0` uses the full clip. | None |
| **Whole video** | Use the full video regardless of Compy's configured limit. | `{"version": 1, "mode": "whole"}` |
| **Start–end** | Use the selected interval of the video and its source audio. | `{"version": 1, "mode": "range", "start": 2.5, "end": 12.0}` |

A new video starts at Default. Store the draft in memory by window and file
identity. Restore it on revisit and discard it if the file changes. F8 captures
the current draft. Copy and undo leave the source folder untouched.

## Set and validate a range

Use the two handles on one slider, enter seconds in the numeric fields or
choose **Use playhead** for either boundary. When handles meet, the moving
handle pushes the other and seeks to the new position. Show the selected
length and outline the range over sampled frames.

Initialize the full range when the video duration arrives. Explain why
Start–end is unavailable until then. Keep Default and Whole video available.
Preserve invalid input for correction. Require finite seconds satisfying
`0 <= start < end <= duration` and recheck before serialization. Use video
track duration for this check. [Playback duration can include trailing audio](../../../spikes/media/README.md#media-mode-verification).

## Pair the files

The [serializer](../../../src/media.rs) emits UTF-8 version 1 JSON. Use the
final video stem in the destination, so `holiday_2.mov` gets `holiday_2.json`.
Photos and Default videos produce only media. Compy also accepts
`"mode": "default"`, but elgo expresses that choice by omitting the sidecar.
See [stem reservations and publication order](copy.md#choose-a-name) before
changing the naming logic.

Compy rounds durations down to whole output frames. An interval shorter than
one output frame may fail. For details, see “Per-video merge selection” in
Compy's README.

## Verify the handoff

Copy one video per mode to a temporary Compy input folder. Set a positive
timeline limit and inspect `compy preview --format json`. Confirm the default
limit, whole-video bypass and selected offset and length. Render to check the
source audio interval. Repeat with a numbered video and matching JSON. Check
unknown duration, invalid bounds and disabled JSON generation in elgo.
