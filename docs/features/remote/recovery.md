# SFTP transfer progress and recovery

[Upload and download](transfers.md) have different publication boundaries.
A partially uploaded tree can already contain completed files. A failed
folder download may leave local staging. Keep the actual paths accessible
in both cases.

## Interpret a result

Track queued, inspecting, copying, publishing and completed phases for jobs
and items. Show bytes and available totals, folder counts and separate counts
for copied, skipped, failed, cancelled and unconfirmed items. Distinguish
permission, missing folder, missing capability, conflict, timeout and connection
errors. Keep cleanup warnings with the affected item.

| Event | Response |
| --- | --- |
| Pause | Keep the position. An in-flight request may finish. Later rows wait behind the paused item. |
| Cancel before publication | Stop at chunk or item boundaries. Clean up only confirmed job-owned staging while the connection allows. |
| Publication sent | Wait for the reply within the request deadline. |
| Acknowledgement lost | Report **Outcome unconfirmed**. Preserve the final path and evidence for inspection. A file at the expected name cannot establish which job created it. |
| Retry | Reconnect and revalidate the original endpoints. Restart unfinished items with normal no-replace rules. Resuming from a byte offset after failure is future work. |

## Recovery record design

Before the first remote write, persist an owner-only record under
`~/.eg/transfer-recovery/`. Include job ID, endpoint, profile revision,
verified host fingerprint, stage and intended targets. Record each pending
namespace change before sending it and update the phase on acknowledgement.
Omit individual data chunks. If recording fails, stop remote writes and report
the storage error. Browsing and downloads can continue.

After a crash or dropped connection, show possible leftovers and the actual
destination beside the request. Leave uncertain paths for user review.
Clear records after known outcomes and cleanup or explicit acknowledgement.
See the [transfer state machine](../../../src/remote/transfer.rs) and
[worker journal](../../../src/remote/sftp_transfer.rs).

## Results and privacy

Refresh only matching destinations with the current generation and session
ID. Deliver results through the service even after a tab switch, closure or
entry into Media Mode. Keep credentials and remote paths out of routine
stderr output. Show paths locally in details.

Keep the local journal `history.jsonl` separate until a remote schema and undo
policy exist. Operation History includes window-local SFTP activity. The
[transfer log](../../../src/remote/transfer_log.rs) separately appends results
to owner-only `~/.eg/transfers.log`. It can contain usernames, hosts, paths
and recovery details. Clearing Operations leaves that log intact.

## Verification

- Unit-test component validation, stale responses and state transitions.
  Use an instrumented backend for deterministic races and lost replies.
- Run [the SFTP integration test](../../../tests/remote_sftp_e2e.rs) with
  disposable OpenSSH, temporary trees and dedicated keys. Check zero-byte
  and large files in both directions, permissions, quotas, competing
  destination creation, cancellation and connection loss.
- Include nested and empty folders, links, special files, byte names, local
  case collisions, missing upload extensions, queue pressure, disconnect
  mid-tree and forced quit. Verify both the actual files and reported counts.
- In a packaged macOS build, exercise GPUI Paste and Drop in both directions,
  [authentication prompts](authentication.md#verification), local cut, copy,
  paste and Trash, and Media Mode copy and undo. Run the [project checks](../architecture.md#release-checks).

The original design left remote rename, explicit remote deletion, remote
previews with bounded staging and remote-to-remote transfers for separate
work. Check current commands before relying on this historical scope. A
cross-host move needs a verified-copy and source-deletion policy of its own.
