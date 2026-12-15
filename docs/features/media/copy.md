# Media copy, recovery and undo

The [media queue](../../../src/file_operations/mutations/media.rs) handles F8
and F7 as distinct operations. [Ordinary copies](../file-operations.md) keep
their exact-path conflict behavior. The rules here apply to [Media Mode](review.md).

## Capture the request

Capture source path and identity, both workspace IDs and directory identities,
selection generation and [merge draft](compy.md). Verify a readable regular
media file and distinct directories. Show the captured destination and
progress while hashing and copying. Allow cancellation before commit.

## Choose a name

| Observation at the original name | Action |
| --- | --- |
| Regular file with identical bytes | Show **Already exists** and the path. Preserve album settings even if the draft differs. Advance without creating an undo record or highlighting a new arrival. |
| Comparison fails | Report the error and keep the selection for retry. |
| Different bytes, directory, link or other special entry | Preserve the entry and try numbered candidates. |
| Free name | Check video stem reservations before staging. |

Compare regular files at the original name with streaming SHA-256 and bounded
buffers. Revalidate both open files and path identities to reject stale matches.
For numbering, check availability in order, starting at `name_1.ext`. Preserve
the original stem bytes, including non-UTF-8 names, and the final extension
and case. For example, `day.one.JPG` becomes `day.one_1.JPG`.

Check every video candidate against live filesystem case and name equivalence.

- A same-stem JSON file reserves the name even for Default. An orphan sidecar
  could otherwise change playback in Compy.
- Whole video and Start–end also need the stem free of other videos. Both
  `holiday.mov` and `holiday.mp4` would read `holiday.json`. If a sibling might
  be a video, even one the preview cannot decode, try the next number.

## Publish and recover

1. Validate the draft. Use the [worker](../../../src/file_operations/mutations/media/worker.rs)
   to stage media and any JSON in the destination, preserving metadata. Recheck
   source, directories, conflicts and cancellation at publication. Apply the
   same duplicate and numbering rules if a path appears. Report permission,
   identity and name exhaustion failures.
2. Stage both outputs before publishing a pair. Publish JSON exclusively
   first, then media exclusively. This prevents a video appearing without
   its settings. Two renames leave a crash window.
3. Keep a [staging journal](../../../src/file_operations/mutations/media/worker/journal.rs)
   for interrupted publication or undo. On next access, recover only verified
   job-owned outputs. Leave other operations' active stages alone. Report exact
   paths when ownership, rollback or cleanup is uncertain.
4. Report success and push undo only after all required outputs commit.
   Record copy and undo with actual paths in compatible operation history.
   Surface history and cleanup warnings. Refresh views still showing that
   directory and advance only the original, still-current Source selection.

## Undo a committed copy

The window keeps a last-in, first-out stack. Each entry records the original
destination directory, actual media and optional sidecar paths, identities
and content fingerprints at commit. Failed, cancelled and duplicate copies
leave it unchanged. An empty stack reports **No media copy to undo**.

1. Resolve the recorded destination independently of the current view.
   Verify its identity and every output before moving anything. Report any
   inaccessible, edited, moved, missing or replaced item and leave the rest
   intact. Recheck identities at the move boundary.
2. Send the verified output to macOS Trash through the mutation worker.
   For pairs, stage both in one private same-volume folder and Trash it as a
   unit. On partial failure restore verified entries exclusively. If blocked,
   retain recoverable files and report their paths. Keep the failed record
   available for retry until the window closes.
3. Pop only on success. Refresh the destination while preserving the current
   Source selection and preview.

## Acceptance checks

Use temporary trees for equal and differing bytes, occupied suffixes, orphan
JSON, overlapping video extensions, non-UTF-8 names, links, directories and
case-insensitive volumes. Replace a source during hashing, race publication,
cancel, deny permission and interrupt between the two renames. Verify recovery
and survival of all preexisting files. Exercise repeated undo for each output
shape, duplicate skips and changed or missing outputs.

For comparison in the sibling Flush checkout (`../filectory` from the elgo root),
see `src/ui/state/media.rs`, `src/ui/app/views.rs`, `src/domain/media.rs` and
`src/domain/operations/history.rs` for playback, trim, comparison and undo.
