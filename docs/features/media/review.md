# Media Mode review and playback

Use [Toggle Media Mode](../shortcuts/files.md#media-mode) to review local
photos and videos and copy picks to an album. elgo previews the original and
can save [merge instructions](compy.md). Compy assembles the album video.

## The two workspaces

| Event | Expected behavior |
| --- | --- |
| First entry | Use the horizontal dock. Put **Source** with its preview on the left and **Destination** on the right. Label roles in the existing headers. Keep paths and progress in breadcrumbs and status. |
| Choose a source | Start from the active local folder, falling back to a local starting folder when necessary. Keep a single eligible selection. Otherwise, select the first eligible file when the listing is ready. Repeat on opening a new source folder. |
| Choose an album | Destination initially matches Source. Run **Choose Destination Folder** for the native picker. F8 requires distinct usable directories, even through aliases. |
| Change focus | The panes browse independently. F8 always copies from Source. F7 and F8 work in either pane and the preview. Ignore repeats, overlapping media operations and keys inside modals. Keep the actions in the palette. |
| Leave and return | Restore the normal dock, active workspace and focus. Release the preview immediately. Resume the media workspaces and undo stack on reentry in this window. Submitted jobs finish against captured paths and report status without changing a newer selection. |

On Mac, ⇧⌘M toggles Media Mode. **Minimize Workspace** remains in the tab
menu and palette. [Media Mode state](../../../src/media_mode.rs) coordinates
the existing [tabs and dock](../../../src/tabs.rs) and [explorer](../../../src/explorer.rs).

## Which item is next

Use single selection in Source. The [shared classifier](../../../src/media.rs)
recognizes visible regular photos and videos by case-insensitive extension.
Follow displayed order and hidden-file settings. Keep folders and other files
navigable. Skip links, directories, audio, JSON and other non-media entries
during review. Explain ineligible selections in the preview and disable copy.
Recognized videos with unsupported codecs can still use Default or Whole video.

After a [committed copy or verified duplicate](copy.md), reveal and preview
the next eligible row and focus Source for repeated copies. Keep the last
selection at the end. A failed or cancelled copy leaves the item available
for retry. Preserve any newer navigation or selection. The [review counters](../../guides/interactions.md#media-review)
distinguish reaching the last row from reviewing every item.

## Photos

Fit the image without changing its aspect ratio. Support zoom and show
available metadata. Decode off the UI thread. Bound input size, decoded
dimensions, memory and cache use. Invalidate results when the selection,
file or tab changes or the preview closes. Display distinct loading,
unsupported and failure messages. Offer **Open in Default Application**
in the context menu on failure.

## Video

Start from the beginning when ready. Provide play/pause, seek, elapsed and
total time, volume and mute. Carry sound settings across videos in the window.
The [macOS player](../../../src/media_preview/macos.rs) delivers AVFoundation
frames to GPUI through Core Video. See the [spike results](../../../spikes/media/README.md)
for format overlap with Compy, verified combinations and packaging requirements.

Keep one active player per Media Mode window. Tag loads, frames, duration and
callbacks with workspace, file identity and preview generation. Stop playback,
detach observers and release frame output when switching selection, closing
the tab or window, exiting the mode or quitting. Respect platform thread
requirements for player and surface updates. Run scans, I/O and decoding
away from GPUI and bound decoder and thumbnail concurrency.

## Acceptance checks

- Toggle out and back with both panes populated. Try an absent destination,
  aliases, destination focus, playback focus, repeated keys and completion
  after another navigation or mode change.
- Mix visible and hidden media, folders, JSON, non-Unicode names, large and
  corrupt images and unsupported videos. Check ordering, offscreen reveal,
  duplicate advance, end of list and fallback messages.
- Exercise fit, zoom, autoplay, pause, seek, volume and mute. Change selection
  quickly and hide the preview. Check audio, callbacks and teardown on macOS
  in GPUI. Include a manual playback and transfer pass alongside [repository checks](../architecture.md#release-checks).
