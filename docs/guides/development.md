# Development and releases

[Build and test](#development) · [Test results](#local-test-results) · [macOS installer](#macos-installer) · [Linux packages](#linux-packages) · [Releases](#ci-and-releases) · [Icons](#application-icons)

## Development

Use a Rust toolchain with edition 2024 support and GPUI's platform
prerequisites. On macOS, install Xcode and its Metal toolchain. The project
has been checked with Rust 1.100.0 and GPUI 0.2.2. Run these commands from
the repository root.

```sh
cargo run
cargo fmt --all -- --check
cargo check
cargo test
cargo clippy --all-targets -- -D warnings
```

The remote archive command tests use Python 3 locally. On Unix, `cargo test`
includes the SFTP integration test and requires a running
local Docker engine. Testcontainers starts a disposable `atmoz/sftp` server on
a dynamically assigned loopback port and removes the container when the test
finishes. The image uses `linux/amd64`, so Docker must support running that
architecture (including emulation on Apple Silicon).

Run `cargo test --lib --bins` for unit tests without Docker, or
`cargo test --test remote_sftp_e2e` to run the SFTP integration test by itself.
On macOS, run `cargo test --bin elgo ssh_terminal -- --ignored` to
exercise the integrated terminal against a disposable SSH server in Docker.

Run `cargo test --locked --lib --bins muse_glimmer -- --ignored` with LM Studio
serving `meta/muse-glimmer-1.5` on localhost port 1234 to check the file
assistant. The macOS GPUI test approves a rename in a temporary folder.
The regular chat test uses a loopback mock provider and needs socket access.

## Local test results

The [README](../../README.md) test count and line coverage are a local
snapshot from December 17, 2026 at `67775f4` on Apple Silicon macOS.
The macOS CI badge follows GitHub Actions independently.

| Suite | Passed | Failed | Ignored |
| --- | ---: | ---: | ---: |
| Library | 107 | 0 | 1 |
| Application | 173 | 0 | 4 |
| **Total** | **280** | **0** | **5** |

The run used `cargo test --locked --lib --bins` with Rust 1.100.0 and
`-C instrument-coverage` on the workspace crates. The ignored tests require
macOS Trash access or Docker. The separate SFTP integration suite was outside
this run.

Rust's LLVM tools merged the profiles from both test binaries. The
`llvm-cov report` line total was **23,844 of 31,917 lines (74.71%)** under
`src/`, excluding `tests/` directories, `tests.rs` and `*_tests.rs` files.
Inline test modules are included. Update the two snapshot badges together
when repeating the measurement.

## File operations and previews

The file-operation backend exposes `FileOperationQueue::submit_mutation` for
copying files, folders, and symlinks, moving and renaming items, creating folders,
and sending items to macOS Trash. A handle provides live progress and the final
result. The worker logs the request, transfer progress, and outcome to stderr
under the same operation ID. Logs include source and destination paths.

Each transfer names its full destination path. Existing destinations are
reported as conflicts. Copies record a byte total for individual files and
cumulative bytes for folders. Copies preserve file contents, basic permissions,
regular-file modification times, and symlink targets. Platform-specific metadata
such as extended attributes is outside the current copy support. Moves require
the source and destination to be on the same volume. The desktop uses the
queue for directory browsing and file operations. The macOS GPUI interaction
tests exercise shortcuts, menus, and drops against temporary directories.

The macOS player uses system AVFoundation and GPUI's Core Video surface. See
[the media notes](../../spikes/media/README.md) for verified formats and packaging,
and the [feature index](../features/README.md) for implementation milestones,
design decisions and acceptance checks.

## macOS installer

On a Mac with stable Rust, Xcode and the Metal toolchain installed, run

```sh
./scripts/build-macos.sh
```

The script builds a release binary for the host architecture and writes a
verified disk image to `target/dist/elgo-<version>-macos-<arch>.dmg`.
Open the DMG and drag **Elgo** to **Applications**. The script signs
the app ad hoc by default and does not notarize it, so Gatekeeper may block
a downloaded copy.

To keep Keychain permissions across packaged updates, set
`EG_CODESIGN_IDENTITY` to the same code signing identity for each build.
Use the name or hash from `security find-identity -v -p codesigning`.
For example, run `EG_CODESIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" ./scripts/build-macos.sh`.
The first switch from an ad hoc build may still require approval. This
setting applies only to the packaged app.

## Linux packages

From macOS or Linux with Docker BuildKit, run the following from the repository
root. Building a different CPU architecture requires Docker emulation or a
builder for that architecture.

```sh
./scripts/build-linux.sh --docker both     # AMD64 and ARM64
./scripts/build-linux.sh --docker amd64    # Intel and AMD x86-64
./scripts/build-linux.sh --docker arm64    # ARM64
```

Docker uses a Debian 13 Rust builder for each architecture. Append `deb`,
`rpm` or `nix` to build a single format. Both sets of packages can coexist
in `target/dist/`. Debian uses `amd64` and `arm64` in filenames, while RPM,
NixOS and the checksum files use `x86_64` and `aarch64`.

### Native Linux build

For a native x86-64 or ARM64 GNU/Linux build, use stable Rust and the oldest
glibc you intend to support. The DEB and RPM record the library versions
required by the compiled executable. For Debian 13, install the build tools with

```sh
sudo apt install build-essential cmake pkg-config libfontconfig-dev libfreetype-dev \
  libxcb1-dev libxkbcommon-x11-dev libwayland-dev libx11-dev zlib1g-dev \
  desktop-file-utils dpkg-dev rpm
```

The Nix target also needs a working `nix-build` (Debian package `nix-bin`)
and `<nixpkgs>` on the Nix search path. Check with
`nix-instantiate --find-file nixpkgs`. If you need a channel, run
`nix-channel --add https://channels.nixos.org/nixos-unstable nixpkgs` and
`nix-channel --update nixpkgs`.

Run the build from the repository root as a regular user.

```sh
./scripts/build-linux.sh       # all three packages and SHA256SUMS-linux-<arch>
./scripts/build-linux.sh deb   # Debian package only
./scripts/build-linux.sh rpm   # RPM only
./scripts/build-linux.sh nix   # NixOS package only
```

The script builds the locked release binary once, stages the desktop launcher,
icons and licenses, and writes unsigned packages to `target/dist/`. The version
comes from Cargo unless `EG_RELEASE_VERSION=X.Y.Z` is set. Single-format builds
require only the selected packaging tools and skip the combined checksum file.

From the download directory, install the matching DEB or RPM with the local
package manager. For example, use `sudo apt install ./elgo_0.5.3-1_arm64.deb`
on Debian or `sudo dnf install ./elgo-0.5.3-1.aarch64.rpm` on Fedora.

The NixOS archive contains the prebuilt executable and a
[Nix expression](https://nix.dev/manual/nix/latest/command-ref/nix-build)
that adapts the loader and library paths to your Nix store. For example, on ARM64
with version 0.5.3, run these commands from the download directory.

```sh
tar -xzf elgo-0.5.3-nixos-aarch64.tar.gz
nix-build ./elgo-0.5.3-nixos-aarch64
./result/bin/elgo
```

For a system installation, put the extracted directory next to
`configuration.nix` and include `(import ./elgo-0.5.3-nixos-aarch64 { inherit pkgs; })`
in `environment.systemPackages`.

### Linux release checks

GPUI needs an X11 or Wayland session and a working Vulkan driver. Check launch
from the desktop menu, browsing, SFTP, terminal input and photo previews on
each target distribution. Test file operations in a disposable directory.
**Linux deletes files permanently.** Trash, native video playback, video
thumbnails and Keychain password storage are macOS-only.

Before tagging a release, check clean installs and upgrades on each target
distribution. Use a manual Linux CI run to test the packages before publication.

## CI and releases

[macOS CI](../../.github/workflows/macos.yml) runs on branch pushes, pull requests
and manual runs. On Apple Silicon, it runs the release rule tests and Rust
library and binary unit tests, then builds, packages and verifies the installer.
Download the `elgo-macos` workflow artifact for the DMG and
`SHA256SUMS`. The Docker-based SFTP integration test runs separately.

[Linux CI](../../.github/workflows/linux.yml) runs on pull requests, manual
runs and qualifying release tags. Separate AMD64 and ARM64 runners run
`cargo test --locked --lib --bins` in the Debian 13 build environment, then
build and verify the DEB, RPM and NixOS packages. Download the
`elgo-linux-amd64` or `elgo-linux-arm64` workflow artifact to try a build
without publishing a release.

Use [release.sh](../../release.sh) to set the next app version, commit
only `Cargo.toml` and `Cargo.lock`, and create an annotated `vX.Y.Z` tag.
Commit any changes you want included in the release first. Both Cargo files
must be clean. Choose one version option per release.

| Command | Example starting at 1.2.3 |
| --- | --- |
| `./release.sh --patch` | `v1.2.4` |
| `./release.sh --minor` | `v1.3.0` |
| `./release.sh --major` | `v2.0.0` |
| `./release.sh --version 1.5.0` or `./release.sh --version v1.5.0` | `v1.5.0` |

The new version must be higher than the version in `Cargo.toml` and all local
release tags. Both `X.Y.Z` and `vX.Y.Z` tags count. With `--version`, the script
also checks tags on `origin` if configured, even for a local release. If that
check fails, the script stops before editing either file. All releases with
`--push` check `origin`.

By default the commit and tag stay local. To create and publish a release
in one step, start on an up-to-date `main` and add `--push`.

```sh
./release.sh --minor --push
```

The script pushes `main` and the new tag to `origin` atomically. This includes
any earlier unpushed commits on `main`. When a release tag points to the exact
commit pushed to `main`, the branch workflow runs only a tag check on Linux.
The Release workflow builds macOS and both Linux architectures in parallel.

To publish an existing local release
or retry a rejected push, use `git push --atomic --no-follow-tags origin main refs/tags/v1.3.0`
with the actual tag. Running an increment command again bumps the version again.

The [Release workflow](../../.github/workflows/release.yml) runs only on a tag
push. It accepts three numeric components with an optional lowercase `v`,
such as `0.1.0` or `v0.1.0`.
The tagged commit must be reachable from `main` when the workflow starts
and again before publication. Earlier commits on `main` qualify. Tags on
unmerged commits and prerelease tags such as `v0.1.0-rc1` do not publish.
All three builds must pass on the tagged commit. The workflow verifies the
downloaded artifacts against their checksums and publishes them together in
one GitHub Release with generated notes. The numeric tag version appears in
the filenames, app bundle and About dialog.

| Platform | Downloads | Checksum file |
| --- | --- | --- |
| macOS Apple Silicon | DMG | `SHA256SUMS` |
| Linux AMD64 | DEB, RPM, NixOS archive | `SHA256SUMS-linux-x86_64` |
| Linux ARM64 | DEB, RPM, NixOS archive | `SHA256SUMS-linux-aarch64` |

Save your download and its checksum file in the same directory. On macOS,
run `shasum -a 256 -c SHA256SUMS`. On Linux, run
`sha256sum --check --ignore-missing "SHA256SUMS-linux-$(uname -m)"`
and check that your package is listed as `OK`.

### Homebrew tap

After GitHub publishes a release, the `homebrew` job updates
[`Casks/elgo.rb`](https://github.com/sanftwahre/homebrew-tap/blob/main/Casks/elgo.rb)
on the tap's `main` branch. It uses the release tag and the verified Apple
Silicon DMG checksum. Older versions and identical retries leave the tap
unchanged. A different checksum or tag for an existing version fails the job.

The `HOMEBREW_TAP_DEPLOY_KEY` Actions secret in `sanftwahre/electrogoose`
holds the private key for a write-enabled deploy key on
`sanftwahre/homebrew-tap`. If the update fails, check the job log and the
published DMG before retrying. Use **Re-run failed jobs** on the release run
to retry the tap update without republishing the release.

## Application icons

The macOS bundle and development window use the same multi-resolution ICNS.
Windows builds embed the ICO as resource 1 for Explorer and GPUI.

On Linux, put `elgo` on your desktop session’s PATH and run
`scripts/install-linux-launcher.sh`. It installs the desktop entry and hicolor
icons under `$XDG_DATA_HOME` (default `~/.local/share`). Packagers can set
`XDG_DATA_HOME` to a staging directory such as `$pkgdir/usr/share`.

The vector sources live in [assets/app](../../assets/app). The Linux SVG supplies
the full-size mascot for all platforms. Smaller sizes use `small.svg`.
After editing the artwork, run `scripts/generate-icons.sh` on macOS with
`resvg` and ImageMagick 7 on PATH. Commit the resulting icons alongside the
sources. Ordinary builds use the checked-in exports.

### Artwork and licensing

The default theme is light. See [theme roles](../../src/theme.rs) and the
[UI and UX guides](README.md). The app bundles IBM Plex Sans under the
[SIL Open Font License](../../assets/fonts/OFL.txt).

On macOS, choose **Help → About Elgo** to see the app version and icon
credits. The interface pairs original Elgo goose and folder artwork with
[Phosphor Icons](https://phosphoricons.com/) distributed under the
[MIT License](../../assets/icons/phosphor/LICENSE).
