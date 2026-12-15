# Workspaces and navigation

A tab owns a workspace. A dock group shows one of its visible tabs. Several
groups can be visible, but one receives keyboard input. See [focus and tab
order](shortcuts/workspaces.md) for the rules when a tab moves or disappears.

## Directory listings

1. Capture the workspace, requested folder and generation. Read entries and
   metadata in bounded background work. Keep native names intact and display
   name, type, size and modification time when available.
2. Apply a result only to the matching request. A newer navigation or refresh
   supersedes the old load. [SFTP listings](remote/workspaces.md) also need
   a matching endpoint revision and session.
3. Keep loading, empty and inaccessible folders distinguishable. Explain
   permission failures and disappeared entries. Handle roots and links
   explicitly. Keep the underlying path independent of display truncation.
4. Support open, parent, back, forward, refresh, sorting, hidden files and
   selection by keyboard and mouse. Preserve the exited child's selection
   and scroll depth when returning to a local parent.

Type-to-find and palette file search use loaded entries. [Find](../guides/usage.md#find-files-and-folders)
also supports subfolders. Keep the scope visible, especially in paged folders.
For drag navigation, comparison and result limits, see the [interaction record](../guides/interactions.md).

## Tab lifecycle

| Event | State to preserve |
| --- | --- |
| Create | Give each workspace a stable ID, accessible label and predictable starting location. The normal local default is home. |
| Switch or reorder | Move the view with its tab, including location, history, selection, sort, filter, scroll position and pending requests or errors. |
| Minimize | Retain the workspace for restoration. The overview remains available even with every tab minimized. |
| Close | Cancel or ignore outstanding view requests. Closing the last workspace creates a fresh one. Submitted transfers retain their captured endpoints. |
| Save or restore | Define defaults, storage, schema version and recovery for missing or inaccessible folders. [Session settings](../guides/usage.md#configuration) describe automatic and named sessions. SSH tabs restore disconnected. |

## Acceptance checks

Navigate a temporary tree with mixed names, hidden entries, symlinks, missing
paths and an unreadable folder where possible. Check ordering, history, parent
restoration and selection. Delay the first listing until after the second
finishes. Repeat with two independent tabs, switching, reordering and closing
one mid-load. Test state transitions in isolation and focus in GPUI. Restore
a session after removing one of its fixture directories.
