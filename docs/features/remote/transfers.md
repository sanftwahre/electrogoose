# Copy between local and SFTP workspaces

Use Copy and Paste, [workspace F8](../shortcuts/files.md#what-f8-does-while-browsing)
or drop onto a folder, breadcrumb, workspace tab or file area. Either direction
preserves the source. Reject local Cut into SFTP with guidance to use Copy,
leaving both clipboard and source intact. See [Operations](../../guides/usage.md#remote-workspaces)
for the current transfer controls.

## Capture and validate

1. Capture typed source items and observations, destination directory and
   connection revision before queuing. Each target is the captured folder
   joined to one source name. Show count, direction, server and folder.
   Revalidate the same endpoints on retry. Choose a new target by submitting
   a new operation.
2. Ignore protocol `.` and `..` entries. Reject empty names, separators, NUL,
   traversal, malformed and duplicate entries before joining components.
   Preserve local `OsString` and remote byte names. Use escaping or lossy
   conversion only for display. Report unrepresentable names per item.
3. Treat all existing entries as conflicts, including dangling links,
   directories and equivalent spellings. Skip by default. The proposed
   **Keep Both** retry would reserve a new top-level name such as
   `release (copy 1).zip` through exclusive publication, cap attempts and
   report nested collisions by branch. Ordinary retry keeps the original paths.
4. Bound item counts, depth, packet size and buffers. Skip links and special
   files with explicit results. Check [recovery requirements](recovery.md)
   before the first remote write.

## Trust boundary

Use remote trees whose ancestors and staging entries are controlled by the
account or trusted administrators. SFTP v3 resolves paths again on each
operation. A concurrent ancestor swap can redirect a later read or write.
Revalidate paths and attributes and stop on observed changes. Exclusive
publication protects the final name only in the resolved directory.

## Save an explicitly opened remote file

[Open and Sync](../../guides/usage.md#edit-a-remote-file) authorizes replacement
only for the selected regular file on the captured session. The
[edit worker](../../../src/remote/sftp_transfer/edit.rs) downloads the original
to an owner-only directory and hashes it. It snapshots stable local saves,
skips identical contents and serializes uploads. A save during an upload is
picked up on the next pass. Default launchers do not reliably report document
closure. Finish Editing runs a final check before removing the working copy.

Edit uploads use the same staging, recovery record and optional server sync
as ordinary uploads. Before publication, check the original type, ownership,
mode, size, timestamp and SHA-256 digest. Use `posix-rename@openssh.com` for
atomic replacement. SFTP cannot condition the rename on a digest, so a
concurrent write between the last check and rename can still be lost. Keep
the working copy on conflict, failure, disconnect or uncertain publication.
Regular copies continue to require exclusive publication.

## Upload to the server

The [transfer worker](../../../src/remote/sftp_transfer.rs) needs
`hardlink@openssh.com` for uploads. Check support before staging or creating
a final folder. Missing or rejected support leaves browsing and downloads
available.

1. Resolve and inspect the remote directory. Open local sources relative
   to directory descriptors without following links. Check open identity
   against captured identity and recheck the remote path before writing.
2. Create a random exclusive staging directory (mode `0700`) in the captured
   destination. Create files inside it with SFTP `WRITE | CREAT | EXCL`. Stream
   bounded writes and count acknowledged bytes. Check source metadata, byte
   count and staged size. Preserve regular-file modification times where
   supported. Request `0644` for new files and `0755` for uploaded folders
   and New Folder. The server umask can restrict these permissions. Saved
   edits retain the original mode. Ownership, ACLs, extended
   attributes and special bits fall outside the contract.
3. Request `fsync@openssh.com` on the open file when supported. Await sync
   and successful close. Recheck destination and cancellation.
4. Publish by linking the staged file to the final name on the same server
   filesystem. The link must fail on an occupied name, even after a clear
   preflight. POSIX rename can replace an entry. Use `lstat` to diagnose a
   possible collision and rely on the link result to determine publication.
5. After acknowledgement, unlink the staged name. Report cleanup failure as
   a warning. Acknowledgement establishes publication. Crash durability
   depends on the server and filesystem.

For a folder, reserve the final name with exclusive `MKDIR`, including for
empty folders. Create each child directory exclusively and publish regular
files individually. The tree becomes visible during the copy. Leave completed
files on failure or cancellation and mark the folder incomplete. Avoid recursive
rollback and automatic merges. Copy missing items explicitly or start a fresh
tree under a different name.

Protocol references include the [OpenSSH extensions](https://github.com/openssh/openssh-portable/blob/master/PROTOCOL)
and [SFTP v3 open flags](https://www.openssh.org/txt/draft-ietf-secsh-filexfer-02.txt).

## Download to the local volume

1. Walk validated names with `LSTAT`. Check the open file with `FSTAT`
   before and after reading. Abort on observed type or size changes.
   Matching size and timestamp provide only a best-effort check because
   SFTP v3 lacks portable inode identity and snapshots.
2. Stage privately on the destination volume with descriptor-relative,
   exclusive creation. Respect local name equivalence. Fail a staged tree
   if a regular file or directory fails and list intentionally skipped entries.
3. Hold and verify the local destination directory identity. Publish each
   complete top-level file or folder by exclusive rename. Leave the remote
   source intact. Report any leftover staging path and refresh matching
   local views. Check the [failure and recovery cases](recovery.md#verification).
