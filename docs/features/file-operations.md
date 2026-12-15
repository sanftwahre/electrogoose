# Local file operations

[File actions](../../src/file_actions.rs) capture the user's intent.
The [mutation queue](../../src/file_operations.rs) owns execution and reports
progress, cancellation and per-item results. See the [user workflow](../guides/usage.md#file-operations)
for gestures, archive actions and platform differences.

## From selection to result

1. Identify the selected sources, exact target paths and consequences before
   creating a folder, renaming, copying, moving or deleting. Keep filenames
   as native path components. Never construct shell commands from them.
2. Recheck identities, permissions, link handling and destination preconditions
   when the worker executes. Avoid following links unexpectedly. The [local
   transfer worker](../../src/file_operations/mutations/transfer.rs) must
   preserve every preexisting destination, including one created during a copy.
3. Report each conflict or partial failure and retain failed cut items for
   retry. Specify skip, keep-both and overwrite behavior before introducing
   any new conflict option. Never silently overwrite.
4. Refresh matching views without redirecting a job or disrupting newer
   navigation. Record committed changes with actual paths. Keep detailed
   recovery information available in logs.

## Boundaries between operations

| Operation | Rule |
| --- | --- |
| Ordinary copy or paste | Use the exact target and report conflicts. [Workspace F8](shortcuts/files.md#what-f8-does-while-browsing) chooses a destination without changing the clipboard. |
| Local move | The queue requires the same volume. Surface a cross-volume failure and preserve the source. |
| Deletion | Show the affected items and require separate explicit confirmation for permanent deletion. macOS local deletion uses Trash. |
| [Media copy](media/copy.md) | Compare bytes, number conflicts and record verifiable outputs. F7 applies only to eligible Media Mode copies. |
| [Local ↔ SFTP](remote/transfers.md) | Copy in either direction and leave the source intact. Handle remote publication and recovery separately. |

## Acceptance checks

Use temporary fixtures for existing files, directories, links, competing
creates, changed destinations, permission failures, cross-volume moves and
cancellation mid-batch. Check both the surviving files and the reported
outcomes. Describe undo only where restoration is supported. For comparison,
see `../filectory/src/domain/operations` and its tests in the sibling checkout.
