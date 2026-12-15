# Remote workspaces over SSH

elgo uses SFTP for browsing and file I/O on a direct SSH connection. The
initial design targets macOS and OpenSSH servers with SFTP, including
SFTP-only accounts. Legacy SCP is outside this scope. [OpenSSH 9.0](https://www.openssh.com/txt/release-9.0)
also made SFTP the default for its `scp` command. elgo's optional **Copy command**
exports a shell command with different overwrite and link behavior. See
[remote workspace controls](../../guides/usage.md#remote-workspaces) for the
current UI. The sections below describe the design and acceptance criteria.

## Connect and browse

1. Choose **+ → SSH** in a dock group or **Connect to Server** in the palette.
   Enter host, port (default 22), username and authentication method. Optionally
   name the bookmark and choose a starting folder. **Browse Saved Connections**
   opens saved choices for review. Use the shared [dialog patterns](../../guides/dialogs.md).
2. Open a pending tab in the target group. [Verify the host, then authenticate](authentication.md).
   Report a missing SFTP subsystem separately from a rejected login. Resolve
   the starting folder with SFTP `REALPATH`. Use `.` for the server default
   and offer it if the configured folder fails, retaining the connection.
3. Identify the bookmark on the tab and `user@host:port` in context. Route
   breadcrumbs, refresh, new folders, back/forward, selection, layout and hidden
   files to this workspace. Report permission and connection errors in place.
4. Keep bookmarks independent of tabs. Restored SSH tabs start disconnected.
   Mark retained listings stale and disable server actions until reconnection
   and refresh. **Reconnect** verifies the key again and reloads the last folder.

For example, dock **Build server** beside `~/projects/release`. Paste
`release.zip` into `/srv/releases/incoming`. Show
`deploy@buildbox.example.com:22 /srv/releases/incoming/release.zip` before
starting and in the result. Navigating either pane leaves the [queued copy](transfers.md)
pointed at that destination.

## Location and session design

A location identifies where to operate. A lease identifies the live session
allowed to do the work. This sketch illustrates the ownership boundary.

```rust
enum Location {
    Local(PathBuf),
    Remote {
        profile: ProfileId,
        revision: EndpointRevision,
        path: RemotePath,
    },
}
```

- [Remote paths](../../../src/remote_workspace.rs) preserve absolute server
  bytes. Share sorting, listing, history and selection behavior with the
  [explorer](../../../src/explorer.rs). Represent file, directory, symlink
  and unknown types. Local inode identity can be strong. Remote type, size
  and modification time are observations and may be absent.
- Route loads by location in the [shell](../../../src/main.rs). Match tab ID,
  directory generation, endpoint revision and session ID before accepting a
  reply. Keep the [remote services](../../../src/remote/mod.rs) separate from
  [GPUI](../../../src/remote_ui.rs), trust, profiles and credential access.
- Capture typed clipboard and drag sources in [file actions](../../../src/file_actions.rs).
  Check endpoint capabilities. Keep local operations in the existing queue.
  Media Mode uses local paths for preview, copy and undo. From a remote tab,
  prefer the last local workspace or default. Show details for remote files
  and allow a local copy for preview.

## Service design targets

Reuse an async session per active profile revision. Prefer separate navigation
and transfer channels. The initial budget is one active transfer per host and
two globally. Bound both queues and favor listings over starting new transfers
when channels are scarce. Use Tokio networking and timers with explicit
connection, request, idle and prompt timeouts. Run blocking disk work, key
decoding and Keychain calls off GPUI.

Closing a tab cancels its listing and releases its lease. Submitted jobs need
independent leases to finish after tab closure. Disconnect stops jobs, closes
channels and marks affected tabs disconnected. Release the last unused session
after a short idle timeout. Route interrupted writes through [recovery](recovery.md).

## Transport decisions and checks

The [transport](../../../src/remote/transport.rs) uses
[russh](https://docs.rs/russh/latest/russh/client/struct.Handle.html) and
[russh-sftp](https://docs.rs/russh-sftp/latest/russh_sftp/client/struct.SftpSession.html)
with raw strings. Preserve bytes through the 4.x `SftpString` API. Use
`OPENDIR` and `READDIR` to bound accumulation and cancel between batches.
The [high-level listing implementation](https://github.com/AspectUnk/russh-sftp/blob/master/src/client/session.rs)
collects entries before returning. Await streaming writes and close results.

Recheck toolchain, crypto backend, agent and encrypted-key interoperability,
byte names and exclusive publication before changing versions. The original
fallback candidate [ssh2/libssh2](https://docs.rs/ssh2/latest/ssh2/struct.Session.html)
would need blocking workers and equivalent path and publication guarantees.
Keep OpenSSH tools as test references. The app owns credentials and protocol results.

With a disposable OpenSSH account, cancel a large listing, deliver a late
reply, test new-folder conflicts and navigate two tabs independently. Restart,
reconnect using Keychain or the agent and exercise [credential checks](authentication.md#verification).
