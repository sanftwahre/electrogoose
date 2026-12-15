# Desktop architecture and release checks

## Desktop foundation

elgo is a local-first Rust 2024 desktop explorer. The executable
uses GPUI 0.2.2 and the library exposes domain logic for testing without a
window. Check [Cargo.toml](../../Cargo.toml) and [Cargo.lock](../../Cargo.lock)
before changing dependencies. Verify startup and commit compatible pins and
the lockfile together. Check platform requirements, packaging and licensing
before adopting a backend.

macOS was the first validation target. The [media spike](../../spikes/media/README.md)
records the native playback decision, working formats and runtime limitations.
For a new target, compare native and maintained alternatives with a real image
and a local video. Demonstrate seeking and teardown, then document codec
coverage and the fallback. A build alone cannot establish playback support.

## Follow a request through the app

| Owner | Responsibility |
| --- | --- |
| [GPUI shell](../../src/main.rs) | Render tabs, navigation, lists, previews and status. Dispatch typed actions and keep I/O and decoding off the UI thread. |
| [Tab state](../../src/tabs.rs) | Track stable workspace IDs, focus and independent views. Capture the owning workspace and request generation before submitting work. |
| [Explorer domain](../../src/explorer.rs) | Preserve filesystem names as `OsString` and paths as `PathBuf`. Model metadata, sorting, filtering, selection and history independently of rendering. |
| [File queue](../../src/file_operations.rs) | Bound listing, metadata and mutation work. Return typed results. Discard obsolete view updates while still reporting submitted operations. |
| [Remote services](../../src/remote/mod.rs) | Bind remote paths to a profile revision and live session. Check both when applying replies. |
| [Media preview](../../src/media_preview.rs) | Distinguish recognized media from decoder capability. Release old players and reject frames from superseded selections. |

The sibling checkout `../filectory` (Flush) is a useful reference for two-pane
navigation, operations and media. Compare `src/domain`, `tests/domain` and
`src/ui` there. Its Dioxus components and webview media protocol require
adaptation for GPUI. Confirm ownership and licenses before reusing code or assets.

## Release checks

1. Follow [development setup](../guides/development.md#development) for prerequisites,
   including Docker for SFTP. Run the repository checks from the root.

   ```sh
   cargo fmt --all -- --check
   cargo check
   cargo test
   cargo clippy --all-targets -- -D warnings
   ```

2. Test domain behavior with deterministic temporary trees. Include permission
   failures where supported. Drive tab transitions and out-of-order results
   without a window. Use small, licensed fixtures for media success and failure.
3. Review search, filtering and bookmark scope, cancellation and hidden-file
   rules. Check large directories, cache bounds, logging privacy, keyboard
   access, focus and actionable errors. Exercise [UI and device checks](../guides/verification.md).
4. Package and install on each claimed target. Document prerequisites,
   limitations and supported formats. Smoke-test navigation, tabs, shortcuts,
   file operations, media controls and window teardown on that platform.
   See [packaging and CI](../guides/development.md#macos-installer).
