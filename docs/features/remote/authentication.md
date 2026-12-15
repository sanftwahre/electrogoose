# Host trust and saved credentials

Design requirements for the [SSH handshake](../../../src/remote/transport.rs)
and [profile and trust store](../../../src/remote/security.rs). The
[connection instructions](../../guides/usage.md#remote-workspaces) describe
the controls and macOS prompts available in the app.

## Verify the host before account access

Key trust by canonical host and port. Normalize DNS spelling and IP literals
consistently while keeping names, addresses and non-default ports distinct.
Profiles and usernames can share trust for the same endpoint. Store the public
key in elgo's OpenSSH-format `~/.eg/known_hosts` and derive a SHA-256 fingerprint
for display. Test parsing and protect the file's integrity.

| Presented key | Required decision |
| --- | --- |
| Known and matching | Continue. Recheck on reconnect and any key change reported by the library. |
| Unknown | Show endpoint, algorithm and fingerprint. Allow cancellation and ask for independent comparison with the administrator or hosting console. **Trust Once** covers this connection. **Trust and Save** persists the key. Offer one-time trust on write failure. |
| Concurrent prompts | Coordinate decisions per endpoint. Each waiting handshake must present the approved key. |
| Changed or revoked | Block before Keychain access, agent signing or password prompts. Show saved and presented fingerprints. Revoke affected leases. Require an explicit, independently verified rotation in saved connection management, followed by a fresh handshake. |

Leave `~/.ssh/known_hosts` user-owned. Import, [OpenSSH configuration](https://man.openbsd.org/ssh_config),
host certificates and jump hosts are separate extensions to this design.

## Authenticate the account

Use the selected method among those offered by the server.

| Method | User experience and implementation |
| --- | --- |
| SSH agent (preferred) | Use the local agent socket from `SSH_AUTH_SOCK` or an explicitly selected agent socket. Offer a specific agent identity when several are available. Ask the agent to sign after host verification, honor agent approval and identity restrictions, and bound the number of attempted identities. Keep signing local to the agent. |
| Private key file | Store the selected file's local path in the bookmark. Read the file in a background worker and prompt for a passphrase when needed. Keep the passphrase transient in the first release. The private key stays in its existing file and decrypted key material is released after authentication. |
| Password | Read a saved password only for a matching bookmark and a verified host. If missing, denied, or rejected, allow a fresh password entry or a different auth method. A rejected saved password is tried once per connection attempt. Offer **Remember in Keychain** when the bookmark and host trust are saved. |
| Keyboard-interactive and MFA | Show the server's prompts with the verified endpoint and configured username. Mask answers where the server requests hidden input. Support multiple rounds and partial authentication such as key plus MFA. Keep every response transient and require an explicit answer to each prompt. |

Tie each prompt to the live attempt. Cancel on dismissal, tab close or timeout.
Reject delayed answers. Mask secrets visually and in accessibility output,
exclude them from copy and undo, clear on submit or dismissal and zeroize
owned buffers where practical. Keep secrets out of debug output, traces,
history, process arguments and URLs. See [SSH user authentication](https://datatracker.ietf.org/doc/html/rfc4252)
and [keyboard-interactive authentication](https://datatracker.ietf.org/doc/html/rfc4256).

## What persists

| Data | Storage and key |
| --- | --- |
| Bookmark | Versioned `~/.eg/connections.json` under the directory from [src/settings.rs](../../../src/settings.rs). Store a stable profile ID, endpoint revision, label, host, port, username, auth method, starting folder, an optional key path or agent identity reference, and an opaque credential reference. |
| Server trust | `~/.eg/known_hosts`. Keyed by host and port. Public keys are safe to store as metadata, but the file's integrity controls which servers receive credentials. |
| SSH password | macOS Keychain. Use a stable app-specific service identifier and a unique account identifier for each credential write, scoped to the profile and endpoint revision. Bookmarks have independent saved passwords. |
| Passphrase, OTP, and unsaved password | Memory for the active authentication attempt. A live session can serve multiple workspaces without retaining the password for reconnect. |

Use owner-only metadata files, verify ownership of the data directory and
files on open and serialize atomic updates. Export only portable settings.
Allow manual one-time connections if persistence is unavailable.

The [Cyberduck bookmark model](https://docs.cyberduck.io/cyberduck/bookmarks/)
informed the separation of profile and password. Keep lookup, store and delete
behind `CredentialStore`. macOS uses [Keychain Services](https://developer.apple.com/documentation/security/adding-a-password-to-the-keychain)
with a [generic password item](https://developer.apple.com/documentation/security/ksecclassgenericpassword)
in the login keychain and synchronization off. The initial proposal considered
`security-framework`. The current Mac adapter calls Keychain Services directly.
Future adapters could use [Windows Credential Manager](https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credwritew)
or [Secret Service](https://specifications.freedesktop.org/secret-service/latest/).

## Credential lifecycle

- **Save or replace.** Require consent, successful authentication and a saved
  key that still matches. Serialize save and forget per profile across processes.
  Record a fresh pending reference, write its Keychain item, activate it in an
  atomic bookmark update, then retire the previous item. An interrupted save
  leaves an inactive reference for later cleanup. Report a save failure
  separately from login success. Keep manual entry available.
- **Edit.** Label and starting-folder changes keep the credential. Host, port,
  username or method changes create a new endpoint revision. Bind use to both
  revision and verified key. Invalidate affected prompts, sessions and old
  references on either change. Require fresh entry after trust reset or rotation.
- **Forget or delete.** Remove the usable reference before Keychain cleanup.
  Bookmark deletion also cancels profile jobs and disconnects its workspaces.
  Retain a failed deletion as a pending opaque reference, report it and allow
  retry. A retry must never touch a later credential.

## Verification

Unit-test trust and profile revisions with a fake credential store. Include
concurrent attempts, interrupted updates, rejection and cleanup retries. Use
dedicated test keys on a disposable server to exercise agent, encrypted key,
password and multi-round prompts. Check a changed key blocks authentication.
Test prompt focus, Keychain access, denial, replacement and deletion with the
packaged macOS signing identity. Forget a password and verify the next login
prompts again.
