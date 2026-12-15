# Workspace keys and the command palette

| Action | macOS | Linux / Windows |
| --- | --- | --- |
| Command palette | ⇧⌘P | Ctrl+Shift+P |
| Settings | ⌘, | Ctrl+, |
| Keyboard shortcuts | ⌥⌘K | Ctrl+Shift+K |
| Focus workspace left, right, above or below | ⌥← / → / ↑ / ↓ | Alt+Shift+← / → / ↑ / ↓ |
| Narrow / widen file list | ⌥⇧← / ⌥⇧→ | Ctrl+[ / Ctrl+] |
| New local workspace in active group | ⌘T | Ctrl+T |
| New workspace to the right / below | ⌥⌘→ / ⌥⌘↓ | Ctrl+Shift+D / Ctrl+Shift+E |
| Next / previous tab in the focused group | ⌃Tab / ⌃⇧Tab | Ctrl+Tab / Ctrl+Shift+Tab |
| Move active tab left / right | ⇧⌘← / ⇧⌘→ | Ctrl+Shift+← / Ctrl+Shift+→ |
| Workspace overview | ⇧⌘O | Ctrl+Shift+O |
| Restore first minimized workspace | ⇧⌘T | Ctrl+Shift+T |
| Close workspace | ⌘W | Ctrl+W |
| Connect to server | ⌘K | Ctrl+K |
| Show operations and transfers | ⌘J | Ctrl+J |
| Toggle workspace logs | ⇧⌘L | Ctrl+Shift+L |
| Toggle integrated terminal | ⌃ + backtick | Ctrl + backtick |
| Close window / quit app | ⇧⌘W / ⌘Q | Ctrl+Shift+W / Ctrl+Q |

## Where focus goes

| Action | Destination |
| --- | --- |
| Directional focus with multiple groups | The nearest visible group sharing the requested edge. Break distance ties by closest center, then layout order. Stop at outside edges. |
| Directional focus with one visible group | Left or Up goes to the previous tab, Right or Down to the next. Skip minimized tabs. |
| Ctrl+Tab or Ctrl+Shift+Tab | Follow header order within the focused group, wrapping forward or backward. One visible tab stays put. |
| Close or minimize | Prefer the next visible tab in the group, then the previous one, then another visible group. The overview can restore a specific workspace even when all are minimized. |

To cycle across groups, [change the bindings](customization.md).
Clear **Tab: Next in Group** and **Tab: Previous in Group**. Assign Ctrl+Tab
and Ctrl+Shift+Tab to **Next Workspace Across All Groups** and **Previous
Workspace Across All Groups** and save. Both are also palette commands.

## Palette searches

The palette starts in the search field. Click **All**, **Files**, **Recent**
or **Connections**, or use Tab and Shift+Tab. Switching scope keeps the
query and selects the first result. Search by words, abbreviated commands
or displayed shortcuts. Exact matches come first and recent commands help
order similar results.

In **All**, start the query with a prefix to narrow its scope.

| Prefix | Results |
| --- | --- |
| None | Available commands, workspaces, loaded items, recent local folders and saved connections |
| `>` | Commands available in the current mode |
| `/` | Loaded visible files in this workspace |
| `@` | Workspaces including minimized tabs |
| `~` | Recent local folders |
| `#` | Saved connections for review |

Use ↑ and ↓ to select, Enter to act and Esc to close. A file result reveals
the item in this workspace. A connection opens for review. Recent folders
require a local workspace. Media Mode searches commands and files. Pickers
such as the shelf keep their own filter. See [file and media keys](files.md).
