# Interaction record

The December 14, 2026 UX review recorded the following 44 proposals as
implemented. Numbers preserve the original proposal IDs. See the separate
[verification record](verification.md) for what was exercised and what
still needs a device.

## Visual identity

| ID | Observed behavior |
| --- | --- |
| 1 | Electric blue marks actions, focus and selection in Paper and Midnight. |
| 2 | The rounded tab underline travels between measured positions in 135 ms. A second switch redirects it from its current position. The dot marks the focused group. |
| 3 | Amber marks the beak, search matches and completed arrivals. |
| 4 | The original two-tone folder has a folded lower corner. |
| 5 | Filenames follow the configured family, defaulting to IBM Plex Sans. Extensions use secondary ink. Sizes and local modification times use tabular digits. Narrow panes hide Modified. |
| 6 | Midnight places a lighter working surface over deeper backgrounds. |
| 7 | The palette, menus and dialogs use elevated surfaces. Tests check at least 4.5:1 contrast for confirmation labels and active breadcrumbs across themes. |
| 8 | **Choose Workspace Color** adds or removes a session marker on the active tab. |

## Movement and selection

| ID | Observed behavior |
| --- | --- |
| 9 | Reordering moves neighboring tabs aside over 115 ms around the insertion point. |
| 10 | Selection is immediate with a short highlight fade. |
| 11 | Contiguous selected rows share outer edges and corners in local and SFTP lists. |
| 12 | Hovering a dragged tab at a narrow docking edge previews the proposed half-pane with translucent fill. |
| 13 | Dock and preview splitters snap within 1.2 percentage points of 30%, 50% and 70%. Hover grips show the resize axis. |
| 14 | Local and SFTP navigation slides listings a few pixels in the travel direction over 130 ms. Dragging suppresses the slide. Reduce motion also disables tab and selection animations and the connection pulse. |
| 15 | After refresh, the destination reveals the first confirmed arrival and highlights visible arrivals for three seconds. This includes local changes, SFTP transfers and remote folder creation. |
| 16 | Tab labels, editable paths, splitters and drop zones change the pointer or target feedback with context. |
| 17 | Cut items show scissors and reduced opacity. After transient UI closes, Escape clears an unsubmitted cut. |

## Browsing

| ID | Observed behavior |
| --- | --- |
| 18 | Measured middle truncation preserves extensions, versions and search matches when space permits. Hover reveals the full name. Paths stay intact. |
| 19 | Typing in a focused list highlights a matching name and shows position, such as 2/3. Up and Down cycle and renew the 1.5-second timeout. Escape clears the query. |
| 20 | Space opens Quick Look for local photos and videos. Arrows browse adjacent media without changing list selection or scroll. Scroll to zoom and drag to pan. Space or Escape closes. The local preview shares the decoder. |
| 21 | Icons view loads local photos and macOS video frames with duration using two workers and a 192-entry cache. Opt-in folder covers sample up to 24 direct entries, skipping hidden items and links. |
| 22 | Compact, Comfortable and Spacious row heights are independent of text size. |
| 23 | Status shows known selected size, available local or remote free space and average SFTP throughput on longer transfers. |
| 24 | Right-click a breadcrumb to copy its displayed path. Option-right-click browses local or SFTP siblings. **…** expands hidden ancestors. Dragging over a visible ancestor opens it after a pause. |
| 25 | Returning to a local parent restores scroll offset and loaded depth and selects the folder just exited. |

## Workspace tools

| ID | Observed behavior |
| --- | --- |
| 26 | Local, SFTP and media transfers share an accent between both panes. Status includes concurrent jobs. The destination shows up to three incoming names separately from the listing. |
| 27 | ⇧⌘O opens the overview even with every workspace minimized. Miniatures reflect positions and split ratios. Select to activate or restore, or drag one row onto another to rearrange tabs. |
| 28 | **Add Selection to Shelf** collects local paths across folders. **View Shelf** removes individual references and **Clear Shelf** forgets all. **Copy Shelf Here** confirms the destination and queues conflict-safe copies of the contents at execution time. |
| 29 | **Compare Workspaces** checks visible names, types, sizes and modification times. **Compare File Contents by SHA-256** reads equal-length regular files, including remote bytes. Results are read-only and nonrecursive. Incomplete-list warnings remain above filtered results even with no rows. Escape cancels further work. |
| 30 | ⇧⌘P searches fuzzy commands by context and recency. [Prefixes](../features/shortcuts/workspaces.md#palette-searches) narrow by command, file, workspace, folder or connection. Connections open for review. |
| 31 | Hover a drag over a valid folder or breadcrumb for 750 ms to enter. Leaving, cancelling or dropping outside a valid target restores the original folder. An accepted transfer keeps the destination open. |
| 32 | **Operation History** combines the committed local journal with in-memory SFTP activity from the window, newest first, up to 200 entries. Undo covers verified Media Mode copies only. |

## Media review

| ID | Observed behavior |
| --- | --- |
| 33 | F or Space opens Source in Cinema Mode. Arrows browse media even after Destination had focus. |
| 34 | **Toggle Filmstrip** shows nearby local media in the preview. Click a frame to select it. |
| 35 | Horizontal pointer movement over a macOS video thumbnail requests one of ten frame positions. Exact seek tolerances keep sampled moments distinct even in short clips. |
| 36 | Select two local photos and press Space for synchronized zoom and pan. |
| 37 | F8 reveals the confirmed output after refresh, including numbered copies, offscreen files and equivalent destination paths. The next ready preview fades in. Identical existing files get no arrival highlight. |
| 38 | Status and Quick Look show available dimensions, size, duration and frame rate. macOS Image I/O adds camera model and capture date when present. |
| 39 | Start–end uses the scrubber's frame samples, with an outlined interval above draggable handles. Edits remain [sidecar instructions](../features/media/compy.md). |
| 40 | Source counts distinct paths reviewed and copied this session and unreviewed media in the current folder. Jumping to the last row leaves the remaining count visible. Copied counts include later undos. |

## Feedback and appearance

| ID | Observed behavior |
| --- | --- |
| 41 | Five goose illustrations identify empty folders, empty searches, disconnected servers, waiting media destinations and completed reviews. The two-second completion notice needs a complete listing with no items left to review. |
| 42 | Click the About goose to blink. Escape closes About. |
| 43 | Paper and Midnight preserve the light and dark configuration values. Graphite, Arctic, Golden Hour and System are also available. |
| 44 | Local and remote results include counts, conflicts and recovery steps. Logs retain per-path errors, recovery details and staging locations. Media copy failures appear in both workspace logs. |

## Scope and session limits

Type-to-find, palette file search and comparison use loaded visible entries.
Scroll to load more in paged folders. Palette file search, sibling browsing
and comparison show up to 250 matches. Narrow the filter for larger sets.

The review excluded remote thumbnails and automatic synchronization. Folder
covers default off to avoid unsolicited reads inside subfolders. Recent paths,
colors, review counters and shelf references stay in memory. Replacing a
workspace session resets shelf references and workspace markers.
