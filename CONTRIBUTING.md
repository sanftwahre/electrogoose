# Contributing to elgo

Bug reports, documentation fixes and code changes are welcome. The
[wiki](https://github.com/sanftwahre/electrogoose/wiki) walks through common
tasks. The [user guide](docs/guides/usage.md) describes current behavior.

## Report a problem or suggest a change

[Search existing issues](https://github.com/sanftwahre/electrogoose/issues)
or [start a new one](https://github.com/sanftwahre/electrogoose/issues/new/choose).
For a bug, include your OS, app version or commit, and the smallest sequence
of steps that reproduces it. For a feature, describe the task and where you
get stuck today.

Issues are public. Use sample filenames and remove credentials, hostnames,
usernames and private paths from logs and screenshots. Workspace exports and
transfer logs can contain connection details.

## Run the app and tests

On macOS, install stable Rust, Xcode and the Metal toolchain. Run
`cargo run --locked` from the repository root to launch the app.

These checks run without Docker. The archive tests need Python 3.

```sh
cargo fmt --all -- --check
cargo check --locked
cargo test --locked --lib --bins
```

For SFTP changes, run `cargo test --locked --test remote_sftp_e2e` with Docker
running. It starts a disposable server. See the [development guide](docs/guides/development.md)
for Docker requirements, terminal tests and packaging.

## Open a pull request

- Keep the change focused. Check the [feature notes](docs/features/README.md) for relevant edge cases and the [UI guides](docs/guides/README.md) for interface changes.
- Test file operations in temporary folders with sample data. For a copy or move, check what happens when the destination already exists.
- Describe the behavior before and after the change, the checks you ran and any platform limits. For a visual change, a screenshot using sample data helps.
