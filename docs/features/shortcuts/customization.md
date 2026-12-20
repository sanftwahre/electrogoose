# Customize or troubleshoot shortcuts

Open **Settings → Keyboard shortcuts** or search the palette for `keyboard`.
The catalogue has 73 configurable commands, 57 with defaults and 16 available
by name until assigned.

## Edit a binding

1. Type to filter by command name or shortcut. ↑ / ↓ and Tab / Shift+Tab move through matches.
2. Click a row or press Enter, then press the new combination. A conflict names its owner. Clear the old assignment or choose another key. Esc stops recording.
3. Use **Clear** or ⌘/Ctrl+Backspace to remove an assignment. Use **Reset** or ⌘/Ctrl+R to restore that command’s default. To swap keys, clear one first.
4. Click **Save** or press ⌘/Ctrl+S outside recording. Esc cancels the draft. Shortcut changes save separately from appearance preferences and take effect immediately.

## Commands without default keys

| Scope | Commands |
| --- | --- |
| Workspace layout | Next Workspace Across All Groups, Previous Workspace Across All Groups, Minimize Workspace, Choose Workspace Color, Save Workspaces, Open Workspaces, Reset Workspaces to One Home Folder |
| Files and review | View Shelf, Clear Shelf, Compare Workspaces, Compare File Contents by SHA-256, Operation History, AI Chat |
| Connections | Browse Saved Connections |
| Media Mode | Choose Destination Folder, Toggle Filmstrip |

## When a key does something unexpected

1. Check focus. Editors keep their text keys and the terminal keeps shell
   input, including Ctrl+C. Use the terminal toggle to return to browsing.
   Dialogs and the palette handle navigation and confirmation. Esc backs out
   of the active layer.
2. Check the mode. A chord can be shared only between disjoint modes, as
   with [the two F8 actions](files.md). elgo accepts function and modified
   keys and reserves basic navigation, typing, confirmation and window keys.
3. Check the keyboard layout, desktop environment and system shortcuts.
   They may intercept a chord before it reaches elgo.
4. Inspect `~/.eg/shortcuts.json`. It stores only overrides. A blank string
   clears a binding. An invalid file triggers a warning and defaults without
   overwriting the file. Restart before saving after an external edit. To
   recover all defaults, close elgo, move the file aside as a backup and reopen.

## Choosing defaults

The learning cues below estimate familiarity from desktop conventions. They have not been measured in a user study. A familiar shortcut uses an existing desktop convention. A related shortcut reuses a pattern with a different scope. An elgo shortcut needs a cue in the palette or a short first-use explanation.

| Pattern | Recognition and learning cue |
| --- | --- |
| Folder history, parent and view | Familiar. [Finder](https://support.apple.com/en-us/102650) uses Command with brackets, Up and view numbers. [Windows File Explorer](https://support.microsoft.com/en-us/accessibility/windows/keyboard-shortcuts-in-windows) and [KDE Dolphin](https://docs.kde.org/stable_kf6/en/dolphin/dolphin/command-reference.html) use Alt+Left, Right and Up for folders. elgo preserves those meanings. |
| Search and location | Familiar. F for [Find in GNOME Files](https://help.gnome.org/gnome-help/files-search.html), L for location as in Dolphin. Type directly for a quick jump through loaded names. |
| Picking individual items | elgo separates focus and selection using the [W3C multi-selection pattern](https://www.w3.org/WAI/ARIA/apg/patterns/listbox/#keyboardinteraction). Mac uses modified arrows and Shift+Space so Space keeps Quick Look. |
| Selection, tabs and previews | Familiar across different desktops. elgo uses Explorer’s F2, F5 on non-Mac desktops and Ctrl+Tab, plus Finder’s Space for Quick Look. Enter opens a folder, so rename stays on F2 even on Mac. |
| Workspace focus, tab order and size | elgo. Follow the arrow to focus a pane. Use the tab commands for linear movement. **Existing Mac users** can add Shift to the old Option+Left/Right resize gesture. This frees all four Option+Arrows for focus. |
| Direct copy and shelf | elgo. F8 keeps the Media Mode meaning of copying into another workspace. Shift asks where. Adding Shift to Copy and Paste addresses the shelf. elgo uses F8 for copy even if another file manager uses it for something else. |
| Customization | Related. As in [KDE shortcut settings](https://docs.kde.org/trunk_kf6/en/khelpcenter/fundamentals/shortcuts.html), search by action, record a replacement and reset one action at a time. |

The [catalogue](../../../src/commands.rs) defines modes, names and platform
defaults. The [resolver](../../../src/shortcuts.rs) validates edits and supplies
labels. Check [dispatch](../../../src/shortcuts/dispatch.rs) for focus and key
repeat. Test both modes for collisions, verify palette availability and
update the [key tables](README.md#look-up-a-key).
