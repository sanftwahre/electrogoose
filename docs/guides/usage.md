# Using Elgo

[Workspaces](#workspaces) · [Find](#find-files-and-folders) · [Settings](#configuration) · [AI chat](#ai-chat) · [File operations](#file-operations) · [SFTP](#remote-workspaces) · [Diff Mode](#diff-mode) · [Media Mode](#media-mode)

## Workspaces

Each tab keeps its own folder, selection and scroll position. Click **+ → Local**
to open a workspace. Drag a tab onto another to reorder it or move it between
groups. Drag it to a workspace edge to create a side-by-side or stacked split.
Each workspace has its own pane width.

Right-click a tab to minimize or close it. Restore minimized tabs from the
header. Closing the last workspace opens a fresh one. See the [keyboard
guide](../features/shortcuts/README.md) for tab navigation, focus and resizing.

### Navigate and select

Double-click an item or select it and press **Enter**. Folders open in the
current tab. Regular local files open in your system's default application.
For an SFTP file, confirm [Open and Sync](#edit-a-remote-file) first.
Click a breadcrumb to return to an ancestor.
The mouse Back and Forward buttons follow the active tab's history.
Click an item to select it. Command-click toggles individual items, Shift-click
selects a range and Command + A selects all visible items.

Right-click a breadcrumb to copy its path or Option-right-click to browse
sibling folders. Click **…** in a narrow pane to expand the path.

Drag from empty space to select rows or icons the rectangle touches. In List
view you can start anywhere outside the icon and filename. Hold Shift to add
items or Command (Ctrl on Linux and Windows) to toggle them. Drag near the top
or bottom to scroll. Press Escape to cancel, or click empty space to clear
the selection.

Use Up/Down to select a file and hold Shift to extend a range. To pick
nonadjacent items, move the cursor with Command + Shift + Up/Down and press
Shift + Space to toggle an item. On Linux and Windows use Ctrl + Up/Down and
Ctrl + Space. Only selected items are included in file operations.

Type in a focused list to find loaded items. Up and Down cycle matches and
show your position in the results. Hover over a shortened name to read it in
full. Wide lists show the local modification time alongside the file size.

Space opens Quick Look for a local photo or video. Select two photos for
side-by-side viewing. Command-Shift-O opens the workspace overview with a
miniature of each layout. Command-Shift-P provides shelf, comparison and
history actions. See the [interaction record](interactions.md)
for commands and limits and the [verification notes](verification.md)
for device checks.

### Folder views and columns

Click the **Folder settings** cog at the right end of the breadcrumb bar to
customize the current folder. Choose List or Icons, toggle hidden files and
columns, or click ↑ or ↓ beside a column to sort in ascending or descending
order. Folders stay first. An explicit sort loads the full listing in the
background, which can take longer for large or remote folders. The workspace
remembers each customized folder when you return or restore the session.
Choose **Use workspace defaults** to remove the override.

Right-click a workspace tab and choose
Icons or List to change its layout, or toggle **Show hidden files** to reveal
hidden items in that workspace. Hidden files and folders have faded icons and
muted names. Selecting one restores the name to full contrast.
Directory errors appear in the workspace.

In List view, right-click the header to show or hide **Modified**, **Size**,
**Rights**, **Owner**, and **Group**. **Name** stays visible. Rights shows
Unix permissions, and Owner and Group show numeric IDs. A dash means the
value is unavailable. Drag a heading to a column edge to reorder it, or drag
a divider to resize neighboring columns. Each workspace remembers its layout.
Narrow panes temporarily hide Modified.

When idle, the status bar shows free space on the filesystem containing the
current folder. For SSH workspaces, this requires the server's SFTP
`statvfs@openssh.com` extension.

### AI chat

Click the sparkle next to **Operation history** in the workspace status bar,
or choose **AI Chat** in the command palette. Chat opens above the status
bar so you can keep browsing. Drag the top edge to resize it. Type in the
field at the bottom and press Enter to send.

Replies appear on the left and your messages on the right. Click a message
to select it. Shift-click selects a range. Command-click (Ctrl-click on
Windows and Linux) adds or removes individual messages. Press Command+C
or Ctrl+C, or right-click a selected message, to copy. A single message
copies as plain text. Multiple messages include speaker labels in chat order.

From the draft, press Up to select the latest message. Use Up and Down to
move, hold Shift to extend the selection, or press Command+A or Ctrl+A to
select the conversation. Press Enter to return to your draft.

Each workspace has its own conversation. Click the sparkle again or press
Escape in chat to hide it. Reopening restores the conversation, draft and
pending approvals. When chat is idle, **Clear** removes messages and follow-up
context while keeping your draft and Auto-accept setting. The **×** button
ends the conversation and discards unapproved proposals. Approved changes
continue in **Operations**. Check **Logs** for individual failures.

Try these requests in a local folder.

- “How many files are in this folder?”
- “Count all files from last month.”
- “List PDFs including subfolders.”
- “List all file types in this folder.”
- “Including subfolders, which three file types used the most space last month? Only include types with at least two files.”
- “Show the five largest files in my selection.”
- “Find the folder with the most files, then list its three largest files.”
- “Find exact duplicate videos including subfolders and estimate the space I could recover.”
- “Rename selected files to Trip_001, Trip_002 and keep their extensions.”
- “Delete only files created or modified between 2026-10-01 and 2026-10-31.”

For a follow-up, try “List all MKV files” and then “Rename them to
Episode_001.mkv, Episode_002.mkv and so on”. Keep both requests in the same workspace. Changes to
previous results require a complete list of up to 200 files. If the matching
files change, list them again. For larger batches, specify the filter directly.

The assistant can inspect each scan’s numeric results, choose another tool,
or retry after an error. Review each proposed scan. Planning stops after
eight model calls or three errors. Approved renames use one additional
model call per group of up to 12 filenames. If the provider stops responding, the last
successful scan is shown as a partial result. Follow-ups can use the last
result in this workspace. Refinements scan the current files again.

Duplicate scans on macOS and Linux compare SHA-256 hashes for files of the
same size. They skip hard-linked files and estimate logical bytes beyond one
copy per group. Actual disk savings can differ. Different encodings of a
video are separate files. The tool cannot judge video quality or remove copies.

Read-only scans can combine tools in order. Filter individual files by size,
group by extension or containing folder, filter groups by count or total
size, then rank by count or bytes. Groups include all matches, even when
only the first 200 rows are shown. File types use the last filename extension
and ignore ASCII case. Files without an extension have their own group.
Try “Which of those takes the most space?” after listing types. To change
files after an analysis, list the intended files directly first.

Review the proposed filters and steps before **Approve scan**. For renames,
check the list and choose **Share filenames** to send those names to the
configured model. Review each proposed destination, then choose **Rename files**
or **Reject**. **Auto-accept** skips routine reviews for this conversation.
It always pauses for rename scans, filename sharing and rename confirmation.
Direct deletions can run without confirmation when Auto-accept is on. A change
proposed from an intermediate list always requires both reviews. It must
use a complete list of up to 200 files and stops if those files change.
Models can misinterpret requests, so leave it off when a mistake would matter.
Hiding chat keeps auto-accept active. Closing the chat, changing folders,
changing hidden-file visibility or switching providers turns it off.

Each request uses the workspace’s local folder and selection when you send
it. Changing folders invalidates pending approvals. Changing the selection
also invalidates proposals that use selected files. Scans include all pages
and respect **Show hidden files**. Only regular files qualify.
A date range includes both days in local time and defaults to
modification time. Last month means the previous calendar month. Counts and
sizes include all matches. Lists show up to 200 names. Only read operations
can include subfolders. SFTP is unavailable in chat.

Start a change with “Rename” or “Delete”. Describe the result you want,
such as “Rename each file to remove the resolution in parentheses”.
The model supplies complete filenames, so check spelling, numbering and
extensions in the preview. If a file changed after the scan, scan again.
Narrow batches to at most 1,000 matching files. Conflicting names are
never overwritten. Deletion uses macOS Trash and is unavailable elsewhere.

### Logs and terminal

Drag the top edge of **Logs** or **Terminal** up or down to change its height.
Each tab remembers the heights when you hide and reopen the panels.

At the bottom right of each status bar, click **Logs** (Command + Shift + L)
to toggle the latest 200 activity entries for that workspace, newest first.
The log stays with the tab when moved or minimized and clears when closed.

Click **Terminal** (Control + backtick) to toggle the integrated terminal.
Each workspace starts its own shell in the folder shown when you first open
the panel. In a connected SSH workspace, the shell runs on the server over
the existing connection. The server must allow an interactive terminal and
provide `/bin/sh`. Reconnect a disconnected workspace before opening a terminal.
Hiding the panel or browsing elsewhere keeps the shell running. Use **×**
to end it, then reopen to start in the current folder. Closing the terminal
keeps SSH browsing connected. Disconnecting or closing the workspace ends its shell.

## Find files and folders

Press **⌘F** (Ctrl+F on Linux) or choose **Find Files and Folders** from the
File menu or command palette. Find searches names in the current local or
SFTP folder and its subfolders by default. Click **✓ Subfolders** to limit
the search to **This folder**. Find follows **Show hidden files** throughout
the tree and skips traversal through symbolic links.

- Type part of a name. Matching ignores case by default. Turn on **Aa** to
  match case or **Word** to match whole words.
- Choose **All**, **Files**, or **Folders**. Enable `.*` for regular
  expressions. For example, `^IMG_\d+\.(jpg|png)$` matches numbered photos.
  The field colors regex syntax and explains invalid patterns. Amber marks
  each match in the list or icon grid.
- Use **↓** and **↑** to move between matches. In the Find field, **Enter**
  advances from a current-folder match and **Shift+Enter** goes back.
  **⌘G** and **⌘⇧G** (Ctrl+G and Ctrl+Shift+G on Linux) also work from the list.
  Each matching name counts once, even if the pattern appears several times.
- Matches in subfolders appear below the field with their relative folder
  paths. Click a result or highlight it and press **Enter** to open its
  containing folder and select the item. **⌘Enter** (Ctrl+Enter on Linux)
  also works in the Find field.
- The status shows progress and flags incomplete searches. For very broad
  queries, Find stops at 20,000 subfolder matches. Narrow the query or start
  in a more specific folder to see further results.
- Press **⌘F** again to replace the query. **Esc** closes Find and leaves
  the current selection in place. Each tab keeps its own search until you
  close Find or navigate to a different folder.

## Configuration

Press **⌘ ,**, choose **Elgo → Settings…**, or search for **Open Settings**
in the command palette. Use ↑ and ↓ to move between settings, ← and → to
change a value, and Space to toggle a switch. Enter saves and Escape cancels.

Open **AI providers**, choose **Local** or **Remote**, enter the API base URL
and model ID, and save. Both profiles are kept in `~/.eg/ai.json`. Saving
selects the visible profile. Set the optional bearer token in the environment
of the Elgo process before launch. Keep credentials out of the URL.

| Profile | Endpoint | Token variable |
| --- | --- | --- |
| Local | Loopback only. Defaults to LM Studio at `http://localhost:1234/v1` with `meta/muse-glimmer-1.5`. | `ELGO_LOCAL_API_KEY` |
| Remote | HTTPS base URL including the API prefix, typically `/v1`. | `ELGO_REMOTE_API_KEY` |

Local Muse Glimmer uses `/completions` to avoid an incompatible chat
template. Other models need OpenAI-compatible `/chat/completions` and
must return the requested JSON. The provider receives your message, tool
parameters, and the previous read’s parameters, including names you typed.
After approved read scans it also receives file counts, byte totals, duplicate
savings, and counts and sizes for up to 20 unnamed rows per result. It can
request a group by row number. Only **Share filenames** sends scanned
filenames to the model. Folder paths, file contents and hashes stay local.

Open **Keyboard shortcuts** at the top of Settings to search, reassign, clear
or reset a binding. **Option + Command + K** on Mac or **Ctrl + Shift + K**
elsewhere opens the editor directly. Shortcut changes save separately in
`~/.eg/shortcuts.json` and apply immediately.

The panel previews appearance changes as you edit. Saving applies them across
the window. File view, hidden files, and preview pane defaults apply to new
workspaces so existing tabs keep their layout.

Elgo creates `~/.eg/config.yml` on first launch. Saving rewrites the
YAML, including formatting and comments. If you edit the file by hand, restart
Elgo to load your changes. Omitted fields use the defaults below.

```yaml
show_hidden_files: false
file_view: list # list or icons
show_preview: false
theme: light # light, dark, system, graphite, arctic or golden_hour
density: comfortable # compact, comfortable or spacious
reduce_motion: false
folder_covers: false
font_family: plex # plex, system or mono
font_size: medium # small, medium or large
video_json: true
sftp_upload_batch_size: 5 # 1 to 8
```

### Save and restore a layout

When you close the window or quit, Elgo saves the window size,
position and display mode in `~/.eg/window.json` and your workspaces in
`~/.eg/session.json`. The next launch restores folder paths, tab order,
active and minimized tabs, dock and preview sizes, view preferences and
Media Mode. SSH tabs reopen disconnected. Select **Reconnect** to resume
at the saved remote path. The session includes server names, usernames and
key file paths. It excludes passwords, private key contents and shell sessions.

Use **File → Save Workspaces…** to keep a named copy of your layout, such
as `Photos.elgo.json`. Use **File → Open Workspaces…** to load it again.
Both commands are also available in the command palette (**Command + Shift + P**).
Opening a file asks before replacing the current tabs and closing their terminals
and SSH connections. It keeps your window placement and global preferences.
The file contains the same folder paths and SSH details as the automatic session,
so share it carefully. Later changes only update the automatic session on quit.
Use **Save Workspaces…** again to update a named copy.

To start over, press **Command + Shift + P**, search for **Reset Workspaces**
and confirm. This closes all tabs and terminals and opens one workspace in
your home folder using your current defaults. Window placement and settings
stay unchanged.

### Operation history

The app records successful local file changes in `~/.eg/history.jsonl`, including
the original and resulting paths when available. **Operation History** combines
that journal with SFTP results from the current window. The local journal
survives restarts. SFTP history stays in memory. Upload recovery records are
stored separately under `~/.eg/transfer-recovery/`.

## File operations

Click the clock in a workspace’s status bar or press **Command + J** (**Ctrl + J**
on Linux) to see its active operations and recent results. Drag the top edge
of **Operations** to adjust its height. Transfers appear in
both the sending and receiving workspaces. **Clear history** clears only that
workspace’s view. The separate **Operation History** command still shows the
combined journal.

In List view, right-click an icon or filename for actions on that item or its
selection. Right-click the space after a name or any metadata column for
actions on the current folder. Dropping there also targets the current folder.
To drop into a subfolder, aim at its icon or name.

### Copy and move

Press **F8** to copy the selection to the other workspace without changing
the clipboard. With three or more workspaces, choose a destination and
optionally remember it for this source and layout during the session.
**Shift + F8** lets you review or change the destination before copying.
See [workspace copy behavior](../features/shortcuts/files.md#what-f8-does-while-browsing).

On macOS, use Command + X, Command + C,
and Command + V to cut, copy, and paste the selection between workspaces.
Press F2 to rename a single selected item, Command + Shift + N to create a
folder, or Command + Delete to confirm moving the selected items to Trash.

Drag a local selection onto a local folder, breadcrumb, file area, or workspace
tab to move it there. Hold Option when dropping to copy. Pause over a folder
or ancestor while dragging to open it. Escape, leaving the workspace or
releasing over an invalid target restores the original location.

Incoming items appear separately until the transfer finishes. The destination
reveals the first confirmed arrival after refresh. The workspace status bar
shows progress and results, including partial failures. Conflicting destinations
are left intact, and failed cut items stay on the clipboard for retry.

### Folder sizes and file information

Right-click a folder and choose **Calculate Folder Size** to see its recursive
size in the **Size** column or below its icon. If the column is hidden, the
size appears beside the name. To compare a few folders, select them together,
right-click one of them and choose **Calculate Folder Sizes**. Files in the
selection are skipped.

Right-click the background and choose **Calculate All Folder Sizes** for a
separate total for every folder in the listing, including those off screen.
The same menu offers **Stop Calculating Sizes** during a scan. Completed
sizes stay in that tab until you refresh, navigate away or toggle hidden files.

Local and SFTP scans include hidden files inside each requested folder and
skip symbolic link targets. A **≥** marks a partial total. Hover over it or
**Error** for details.

Choose **Get Info** on a file or folder to see its path, size, permissions,
owner and group IDs, and creation and modification times. Right-click empty
space to inspect the current folder. Command + I (Ctrl + I on Linux) opens
info for one selected item or the current folder when nothing is selected.
SSH workspaces show **Unavailable** for timestamps the server doesn't supply.

Folder totals start with the files directly inside. Choose **Scan subfolders**
to include nested files, or **Stop scan** to return to direct counts. Closing
the dialog also stops the scan. Totals include hidden files and count each
regular file entry by its size in bytes. Symbolic links are counted separately
and their targets are skipped. A warning marks incomplete totals.

### Archives

Right-click a file or folder and choose **Compress File** or **Compress Folder**
to create a ZIP alongside it. For example, `note.txt` becomes `note.txt.zip`.
**Compress Selection** puts multiple items in `Archive.zip`. These shortcuts
use Deflate and no password. Use **Compress As** to change the filename, choose
ZIP (Deflate or Store), TAR.GZ, or TAR, and optionally encrypt ZIP file contents
with AES-256. ZIP filenames remain visible.

On a ZIP, TAR, TAR.GZ, or TGZ file, **Uncompress** creates a sibling folder such
as `photos (extracted)` for `photos.tar.gz`. **Uncompress As…** lets you choose
the folder name and enter a ZIP password. Existing destinations are never
replaced. Archives support regular files and folders. Links and special files
are rejected. Compression allows 128 levels of nesting. Extraction accepts up to
100,000 entries and 64 GiB of expanded contents.

Local archive work runs in the Rust file queue. Remote archives run on the
server without transferring file contents. They require SSH command access,
the same paths in the shell and SFTP, Python 3, and support for exclusive
rename on Linux or macOS. Password-protected ZIPs also require `pyzipper`
available to `python3 -I` on the server. The password goes to the server
through SSH standard input. SFTP-only accounts cannot run archive commands.

## Remote workspaces

Click **+** in a tab group and choose **SSH** to open an SFTP workspace there.
You can also run **Connect to Server** from the command palette.
Enter the SSH host, port and username, and choose password, SSH agent, private
key, or keyboard-interactive authentication. Verify a new server's fingerprint
with its administrator before trusting it. Saved connections are stored in
`~/.eg/connections.json`, and passwords are saved in macOS Keychain when you
choose to remember them. Server keys are stored in `~/.eg/known_hosts` when
you choose to save trust.

On macOS 15 or later, allow local network access when connecting to a nearby
server. If you see **No route to host** even though Terminal connects, check
**System Settings → Privacy & Security → Local Network** for Elgo
or the app that launched it, then reconnect. macOS automatically allows
[commands run from Terminal](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy#macOS-considerations).

Elgo connects directly to the host and port you enter. It doesn't read
`~/.ssh/config`. If you use an SSH alias, run `ssh -G alias` in Terminal
to check the effective `hostname` and `port`. Elgo doesn't use OpenSSH jump
hosts or proxy commands.

For one saved password, macOS may ask to “use your confidential information”
and then to “access key” for `io.github.sanftwahre.elgo.sftp`. Passwords saved
by earlier builds may still show `io.github.sanftwahre.eg.sftp` or
`com.electro-goose.sftp`. **Allow** grants one-time access. If you trust this
Elgo build and want it to read that saved password on future connections,
choose **Always Allow** on the
first prompt. This can also prevent the second prompt. With ad hoc signing,
macOS can ask again after a rebuild.

Use the **Disconnect** icon beside the breadcrumbs to close the remote session
and cancel an active transfer. The **Reconnect** icon opens the connection
dialog and returns to the last visited folder after authentication.

Dock a local and remote workspace to copy files or folders between them with
Copy and Paste or drag and drop. Cross-workspace transfers copy the source.
Existing destination names are left intact. The status area reports progress
and results, and Escape requests cancellation.

### Edit a remote file

Double-click a regular file or select it and press **Enter**. Check the
host and path, then choose **Open and Sync** for a file you trust. Elgo
downloads a private copy to your temporary folder and opens it in the
default application. Keep the SFTP workspace connected while editing.

Save to the original temporary filename. Elgo uploads each change after a
short pause, including a save made when closing the document. **Save As**
to another path leaves that file local. Watch for **Saved** in the workspace
status or check the workspace log for the full path and any errors.

Open the same item again in that workspace to **Reopen** the working copy.
After closing the document, choose **Finish Editing** there to check for a
last save, remove the synced copy and stop watching. The default application
may stay running after a document closes, so Elgo needs this explicit step
for cleanup.

If the remote file changes, an upload fails or you disconnect, syncing
stops. The log gives the path of the temporary copy. Save it somewhere
permanent and compare both versions before replacing either one. Closing the
workspace or quitting Elgo also stops monitoring. Temporary copies can be
cleared by the operating system.

Editing requires the server's `posix-rename@openssh.com` extension and
permission to create and replace files in the parent folder. Replacement
creates a new file with matching owner, group and mode. Avoid editing files
that depend on hard links, ACLs or extended attributes, or files another
writer may change at the same time.

### Manage transfers

Elgo uploads up to five files together, including files inside a folder.
Change **Settings → Transfers → SFTP upload batch size** for future uploads.
Choose **1** to upload sequentially. The server may allow fewer simultaneous
uploads. Each file still finishes its own disk sync before publication.

Open **Operations** to see a row for each selected file or folder. The footer
shows bytes transferred, total size, and the number of completed items. If a
size is unknown, such as for a folder still being copied, the footer shows
the known sizes separately. Rows stay available until the next transfer group
starts or you clear history.

Use the **•••** menu at the end of a transfer row to control that file or folder.

- **Pause** and **Resume** keep the current position. A request already in
  flight can finish. Other uploads in the same batch can finish too. The next
  batch waits until you resume or cancel the paused item.
- **Cancel** stops just that item. The batch continues with the next row.
- **Retry** starts a failed, cancelled, or conflicting item again after its
  batch finishes. It uses the original paths and requires the original SSH
  workspace to be connected. Existing destinations are still protected.
- **Copy command** copies an OpenSSH `scp` command for a shell such as zsh
  or bash. It includes the port and any configured key file path, and omits
  passwords. Paths containing control characters or invalid UTF-8 are rejected.
  Review the command before running it. Terminal `scp` can overwrite files
  and follow symlinks in folders.

History shows the first error and the number of files copied before an upload
stopped. Completed files stay in the remote folder. Copy the missing items into
it or retry the whole folder under a fresh name. A failed or cancelled folder
download can leave a local staging directory.

On servers that support disk sync, **Syncing to disk on server** means all
bytes for at least one file have arrived. Elgo waits up to five minutes for the
server to confirm the sync before making that file visible under its final name.

Open workspace **Logs** with **Command + Shift + L** on macOS. Elgo also appends
each SFTP transfer result to the owner-only file `~/.eg/transfers.log`. Each
line is a JSON record with a timestamp, transfer route, counts, and details
including errors and any recovery or staging paths. The file can contain
usernames, hostnames, and file paths. Clearing Operations history leaves the
file intact.

Uploads require the server's `hardlink@openssh.com` extension. Remote paths
and transfer destinations must have trusted ancestor directories. See
the [SFTP transfer design](../features/remote/transfers.md) and
[recovery rules](../features/remote/recovery.md).

## Diff Mode

Press **⌘ Shift D** on macOS or **Ctrl Alt D** on Linux in a local workspace.
The active folder opens on the left and another local workspace, when available,
opens on the right. Choose either folder with **1** or **2**. Use separate
folders, since a folder cannot be compared with itself or one of its subfolders.

Diff Mode checks relative filenames and sizes, including hidden files and
subfolders. Use **H** for SHA-256 to detect changes in same-size files.
**F** shows only differences and blocked paths. **R** rescans both folders.
Links, special files and file/folder conflicts are marked and skipped.
Empty directories are omitted. For SFTP, use **Compare Workspaces** in the
command palette for a read-only comparison of visible items.

| Action | Key |
| --- | --- |
| Select a row | ↑ or ↓ |
| Copy the selected file into the indicated side | ← or → |
| Copy all missing and differing files into that side | Shift ← or Shift → |
| Add missing files in both directions, leaving shared names alone | M |
| Stop copying, or return to the explorer when idle | Esc |

Review the destination before confirming. A differing file keeps its original
name on the source side. The incoming copy gets a `.from-left` or
`.from-right` suffix so both versions survive. If that target already exists,
the copy fails. Completed files stay in place if you stop a batch.
Diff Mode rescans after a copy.

## Media Mode

Press **Command + Shift + M** to switch between the normal dock and Media Mode.
Source opens on the left with a preview. Destination starts in the same folder
as Source. Run **Choose Destination Folder** from the command palette to pick
an album folder. Both workspaces browse independently. Use Up and Down to move
through either file list and Enter to open a selected file or folder. The window
remembers both media workspaces when you leave and return.

Press **F8** to copy the selected Source photo or video to Destination. The
folders must be different. The status bar shows the actual destination. Escape
requests cancellation before publication. Byte-identical files at the original
name advance the selection without changing the album. Naming conflicts use
the first available numbered name. After a copy or an identical match, the
next visible media file is selected. Press **F7** to move the last committed
copy and its generated sidecar to macOS Trash. Undo is available for the
window session and checks that the recorded outputs are intact before moving
them.

Videos start playing when ready. Use the playback slider to seek and the
volume and mute controls to set the sound for the session. If a preview fails,
right-click it and choose **Open in Default Application**. Recognized media
can still be copied when a decoder cannot open it.

Turn off **Settings → Media Mode → Create video JSON files** to hide merge
controls and copy videos without JSON. Existing files stay in place.

### Compy video settings

With the switch on, under **Include in Compy merge**, use **Default** to follow Compy's configured
video limit, **Whole video** to use the full clip, or **Start–end** to set an
excerpt and its source audio. Start–end accepts seconds in its numeric fields
and has one slider with Start and End handles that push each other when they
meet. Both boundaries also have a **Use playhead** action. The last two
choices produce adjacent version 1 JSON named after the actual copied video.
Every choice copies the original bytes. Elgo keeps edits as drafts
until you copy. See [media copy and undo](../features/media/copy.md) and
the [Compy sidecar contract](../features/media/compy.md).
