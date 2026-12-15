# Feature documentation

For instructions on using elgo, start with the [user guide](../guides/usage.md).
These pages explain how the features work, where their state lives and what
to check when changing them. Design targets include cases still to verify.

| Area | Start here | Related decisions |
| --- | --- | --- |
| Explorer | [Workspaces and navigation](workspaces.md) | [Local file operations](file-operations.md) |
| Keyboard | [Split-pane walkthrough](shortcuts/README.md) | [Focus and palette](shortcuts/workspaces.md) · [File and media keys](shortcuts/files.md) · [Customization](shortcuts/customization.md) |
| Media Mode | [Review and playback](media/review.md) | [Compy settings](media/compy.md) · [Copy, recovery and undo](media/copy.md) |
| Remote workspaces | [Connections and sessions](remote/workspaces.md) | [Trust and credentials](remote/authentication.md) · [SFTP transfers](remote/transfers.md) · [Recovery](remote/recovery.md) |

For cross-cutting changes, see [architecture and release checks](architecture.md)
and the [UI and UX guides](../guides/README.md).

## Original implementation milestones

The initial plan marked only the desktop foundation complete. The other six
milestones were open at the time. Their acceptance criteria now live with
the features below. For current behavior, see the [application README](../../README.md).

| Phase | What to demonstrate |
| --- | --- |
| 1. [Desktop foundation](architecture.md#desktop-foundation) | Launch the pinned GPUI build and verify a viable image and video backend. |
| 2. [Local browsing](workspaces.md#directory-listings) | Navigate temporary trees responsively, including errors and late results. |
| 3. [Independent tabs](workspaces.md#tab-lifecycle) | Restore each view on switch and close safely during a load. |
| 4. [Images](media/review.md#photos) | Fit and zoom without unbounded decoding, with clear failure states. |
| 5. [Video](media/review.md#video) | Play, seek and stop cleanly, including after a failed preview. |
| 6. [File management](file-operations.md) | Preserve data through conflicts, partial failures and cancellation. |
| 7. [Polish and release](architecture.md#release-checks) | Complete the core workflow on a clean install of each claimed target. |
