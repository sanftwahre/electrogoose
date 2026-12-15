# UI verification

## Check a UI change

- Exercise keyboard and pointer paths, focus order and restoration, shortcuts,
  accessible names, roles and states. Check that selection, hover and focus
  remain distinguishable without color alone.
- Target at least 4.5:1 contrast for normal text and 3:1 for large text,
  essential boundaries and focus indicators against adjacent colors. Check
  actual selected, hovered and disabled states across themes.
- Try narrow and short windows, larger text, long and non-Unicode names and
  real errors in temporary fixtures. Check reduced motion, supported platforms
  and physical display scales.
- Keep the UI responsive during scans, mutations and decoding. Check progress
  and reject outdated results after changing tabs or previews. See the
  [feature checks](../features/architecture.md#release-checks).

## December 14, 2026 review

This is the historical verification record for the [44 UX proposals](interactions.md).
The test counts describe that run.

### Completed checks

- [x] `cargo test --locked --workspace` with `EG_VIDEO_FIXTURE` and `EG_MOTION_FIXTURE` set to a generated changing H.264 clip passed 174 tests (83 library, 90 application, 1 SFTP integration). The suite skipped one opt-in test that writes to the macOS Trash.
- [x] `cargo fmt --all -- --check`, `cargo check --locked --workspace --all-targets`, `cargo clippy --locked --workspace --all-targets -- -D warnings` and `git diff --check` passed. Cargo flagged future Rust compatibility warnings in `block` 0.1.6 and `proc-macro-error2` 2.0.1.
- [x] Verify Quick Look preserves the list selection, the overview restores minimized workspaces and the end-of-pass notice clears automatically in GPUI tests.
- [x] Exercise selection, overview, shelf copy, cancelled spring navigation, identity changes, incomplete listings and equal-size content differences with temporary fixtures.
- [x] Check native video metadata and ten distinct frame samples from the two-second clip.
- [x] Compare an uploaded fixture's remote digest with a known SHA-256 value on a disposable SFTP server.
- [x] Launch isolated Paper and Midnight windows on macOS. Window capture was unavailable.

### Remaining device checks from the review

- [ ] Review physical display rendering at 1× and 2×, including animated docking, long names, all themes and reduced motion.
- [ ] Manually assess large photo collections, real camera metadata, video scrubbing responsiveness and memory use during prolonged browsing.
- [ ] Verify non-macOS behavior on supported desktop configurations. Cross-checking Linux from macOS requires the missing `x86_64-linux-gnu-gcc` toolchain. Native video sampling and camera tags are macOS-specific.
