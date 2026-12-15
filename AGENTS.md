# Agent guidance

## Acronyms
EG, or eg - electro goose. this application.

## Project

Electro Goose is a Rust 2024 GPUI file explorer with independent workspaces,
local and SFTP browsing, and media previews. See the [feature index](docs/features/README.md)
for design decisions, original milestones and acceptance checks. Check
`Cargo.toml` and `Cargo.lock` for dependency versions. Verify platform and
media support before assuming either. Use the Dioxus project `../filectory`
(Flush) as a reference for file-management workflows and safety. Adapt its
patterns to GPUI instead of copying the implementation wholesale.

For GPUI design, implementation or review, use the
[electro-goose-ui project skill](.agents/skills/electro-goose-ui/SKILL.md)
and the relevant [UI and UX guides](docs/guides/README.md).

## Development

- Keep UI state and rendering separate from filesystem and media operations as
  the application grows. Do not block the UI thread with directory scans,
  file operations, or media decoding.
- Preserve paths as filesystem path types rather than assuming UTF-8. Handle
  inaccessible, missing, changed, or unsupported files with visible errors.
- Treat filesystem mutations carefully: make the destination and consequences
  clear, handle conflicts and partial failures, and never silently overwrite or
  delete user data. Test against temporary fixtures rather than real user files.
- Keep tab navigation and selection independent; avoid stale background results
  changing the wrong tab or preview. Release media resources when no longer used.
- Prefer small, cohesive modules, explicit errors, and focused tests. Respect
  existing user changes and keep unrelated cleanup out of a task.
- Check dependency compatibility and platform requirements before introducing
  a media backend or copying patterns from Flush.

## Commands

Run from the repository root with a suitable Rust toolchain and GPUI's platform
dependencies installed:

```sh
cargo run                         # launch the current desktop window
cargo fmt --all -- --check        # check formatting
cargo check                       # compile-check the application
cargo test                        # run available tests
cargo clippy --all-targets        # lint when appropriate
```

Choose checks appropriate to the change and report failures and environment
limitations. Exercise GUI and media workflows manually on supported platforms
once those features exist; automated tests should cover filesystem behavior and
tab/preview state independently of the GUI where practical.
