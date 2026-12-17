# Browsing, transfers and media keys

See the [keyboard walkthrough](README.md) for key symbols, platform limits
and a nonadjacent selection example.

## Browsing and selection

| Action | macOS | Linux / Windows |
| --- | --- | --- |
| Edit the address, with the current path selected | ⌘L | Ctrl+L |
| Go back / forward | ⌘[ / ⌘] | Alt+← / Alt+→ |
| Parent folder | ⌘↑ | Alt+↑ |
| Open one selected folder | Enter or ⌘↓ | Enter or Alt+↓ |
| Open one selected local or [SFTP file](../../guides/usage.md#edit-a-remote-file) in its default application | Enter | Enter |
| Refresh folder | ⌘R | F5 |
| Select preceding / following item | ↑ / ↓ | ↑ / ↓ |
| Move the cursor without changing selection | ⇧⌘↑ / ⇧⌘↓ | Ctrl+↑ / Ctrl+↓ |
| Add or remove the item at the cursor | ⇧Space | Ctrl+Space |
| Clear selection and cursor when browsing is idle | Esc | Esc |
| Extend or shrink selection | ⇧↑ / ⇧↓ | Shift+↑ / Shift+↓ |
| First / last loaded item | Home / End | Home / End |
| Extend selection to first / last loaded item | ⇧Home / ⇧End | Shift+Home / Shift+End |
| Select all visible items | ⌘A | Ctrl+A |
| Find files and folders | ⌘F | Ctrl+F |
| Next / previous Find match | ⌘G / ⇧⌘G | Ctrl+G / Ctrl+Shift+G |
| Reveal highlighted nested result in Find | ⌘Enter | Ctrl+Enter |
| Icons / list | ⌘1 / ⌘2 | Ctrl+1 / Ctrl+2 |
| Show or hide hidden files | ⇧⌘. | Ctrl+H |
| Toggle local preview pane | ⇧⌘Y | Alt+P |
| Quick Look or compare two selected photos | Space | Space |
| Show context menu | ⇧F10 | Shift+F10 |

## Keys that depend on focus

| Focus | Behavior |
| --- | --- |
| List | ↑ or ↓ selects one row starting from the cursor. Shift extends from the anchor. Typing jumps to a loaded name. Backspace edits the query and ↑ or ↓ cycles matches. |
| [Find](../../guides/usage.md#find-files-and-folders) | Search persistently, including subfolders. Enter or ↓ advances, Shift+Enter or ↑ goes back. Enter on a nested result opens its containing folder. Esc closes Find. |
| Address | Enter commits the edit and Esc discards it. |
| Quick Look | ← and → step through media. Esc exits. |

Esc dismisses the current dialog, search or preview first. Pending cuts and
active remote transfers take priority over clearing the selection.

## Files and transfers

| Action | macOS | Linux / Windows |
| --- | --- | --- |
| Cut / copy / paste | ⌘X / ⌘C / ⌘V | Ctrl+X / Ctrl+C / Ctrl+V |
| Copy to workspace | F8 | F8 |
| Choose copy destination explicitly | ⇧F8 | Shift+F8 |
| Add selection to shelf / copy shelf here | ⇧⌘C / ⇧⌘V | Ctrl+Shift+C / Ctrl+Shift+V |
| Rename one item | F2 | F2 |
| New folder | ⇧⌘N | Ctrl+Shift+N |
| Get Info / Properties | ⌘I | Ctrl+I |
| Review deletion | ⌘⌫ | Delete |

Check the confirmation before deleting. Local macOS deletion uses Trash.
Linux and remote deletion are permanent. Cut and rename are local actions.
Clipboard copy lets you paste later. The shelf collects local paths across
folders and asks before copying them.

## What F8 does while browsing

| Workspace count | Result with a selection |
| --- | --- |
| One | elgo asks you to open another workspace. An empty selection also gives guidance. |
| Two | Copy to the other tab's current folder, even if it is in the background or minimized. Focus and both clipboards stay intact. |
| Three or more | Choose by title and path unless a remembered destination still applies. Unavailable rows explain why. |

Choose with ↑ / ↓ or a click. Tab and Shift+Tab move between controls.
Space toggles **Remember for this workspace layout**. Enter copies and
Esc cancels. If all rows are unavailable, close the chooser and change folders.

**Shift+F8** opens the chooser whenever another workspace exists. Change
the row or clear Remember and copy to apply the change. Cancel preserves
the old choice. Remembering is opt-in per source for this session. A change
to tab membership or order, folders or identities, docking, minimization or
connections requires a fresh choice. Focus and selection changes keep the route.

elgo rechecks the selection and layout on confirmation. It blocks same-folder
copies, copying into a selected folder and server-to-server transfers.
[Local ↔ SFTP copies](../remote/transfers.md) use the transfer queue.
Ordinary copies leave existing files intact. Check Operations or Logs for
conflicts and partial results. F7 cannot undo an ordinary copy.

## Media Mode

| Action | macOS | Linux / Windows |
| --- | --- | --- |
| Enter or leave Media Mode | ⇧⌘M | Ctrl+Shift+M |
| Move between Source and Destination | ⌥← / ⌥→ | Alt+Shift+← / Alt+Shift+→ |
| Change selection / open selected file or folder | ↑ ↓ / Enter | ↑ ↓ / Enter |
| Move between controls | Tab / ⇧Tab | Tab / Shift+Tab |
| Adjust focused slider / jump to bounds | ← → / Home End | ← → / Home End |
| Toggle Cinema Mode | F | F |
| Copy selected Source media to Destination | F8 | F8 |
| Undo most recent eligible media copy | F7 | F7 |
| Open preview context menu when supported | ⇧F10 | Shift+F10 |

Run **Choose Destination Folder** to set the album. This F8 binding always
reads Source, even when Destination has focus. Holding F8 cannot queue repeat
copies. See [review and advance](../media/review.md) and [copy and undo](../media/copy.md).
