<p align="center">
  <img src="assets/electro-goose.png" width="144" height="144" alt="elgo logo">
</p>

<h1 align="center">Elgo</h1>

<p align="center">
  A keyboard-first file explorer for macOS with split panes, SFTP and built-in SSH terminals.
</p>

<p align="center">
  <a href="https://github.com/sanftwahre/electrogoose/actions/workflows/macos.yml"><img src="https://github.com/sanftwahre/electrogoose/actions/workflows/macos.yml/badge.svg?branch=main" alt="macOS CI on main"></a>
  <a href="docs/guides/development.md#local-test-results"><img src="https://img.shields.io/badge/local_tests-280_passed-22863a" alt="280 tests passed locally" title="Local macOS run on December 17, 2026"></a>
  <a href="docs/guides/development.md#local-test-results"><img src="https://img.shields.io/badge/line_coverage-74.71%25-2463eb" alt="Local line coverage 74.71%" title="Local macOS coverage on December 17, 2026"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-2024-b45309?logo=rust" alt="Rust edition 2024"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-405675" alt="MIT license"></a>
</p>

<p align="center">
  <a href="#run-on-macos">Quick start</a> ·
  <a href="#install-with-homebrew">Homebrew</a> ·
  <a href="https://github.com/sanftwahre/electrogoose/wiki">Wiki</a> ·
  <a href="docs/guides/usage.md">User guide</a> ·
  <a href="docs/features/shortcuts/README.md">Keyboard shortcuts</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

![elgo showing local Movies and Music folders on the left and a remote /usr/bin folder above its SSH terminal on the right](assets/electro-goose-window.png)

Keep your local project open on the left. Switch between staging and production
tabs on the right. Each tab is an independent workspace that remembers its
folder, selection, and scroll position. Split any tab into its own pane when
you want to see both servers at once.

## One SSH connection for files and commands

Press **⌘K** to [connect to a server](https://github.com/sanftwahre/electrogoose/wiki/Work-over-SSH).
Browse to your logs over SFTP, then press **Control + backtick** to open a
[terminal](docs/guides/usage.md#logs-and-terminal) in that remote folder.
The shell uses the same SSH connection, so there's no second login or path to paste.
Run `tail -f app.log` and hide the terminal. The command keeps running in
that tab while you browse other folders or switch servers.

Use **⌘J** to [track uploads and downloads](docs/guides/usage.md#manage-transfers).
Pause or retry individual transfers without overwriting existing files.

## Navigate your workspaces from the keyboard

- **Arrange your project.** Open a tab with **⌘T**. Add a pane to the right with **⌥⌘→** or below with **⌥⌘↓**. [Save the layout](docs/guides/usage.md#save-and-restore-a-layout) for next time.
- **Jump to any folder you have open.** Use **⌥ + arrow** to move between panes, **⌃Tab** to cycle through tabs in a pane, or **⌘⇧O** to find a workspace by name or path.
- **Copy without losing your place.** Select a local file, press **⇧F8**, and choose the staging folder by path. Your focus stays on the source and your clipboard stays untouched. [Remember the destination](docs/features/shortcuts/files.md#what-f8-does-while-browsing) to send the next file with **F8**.

## Search, compare, and preview

- **Find and compare.** Search nested folders by name or regex. [Compare two folders](https://github.com/sanftwahre/electrogoose/wiki/Compare-two-folders) by metadata or verify equal-size files with SHA-256.
- **[Build a photo album](https://github.com/sanftwahre/electrogoose/wiki/Build-a-photo-album).** Press **Space** to preview a photo or video. In [Media Mode](docs/guides/usage.md#media-mode), **F8** copies a pick and advances. **F7** undoes the last verified media copy.

## Run on macOS

### Install with Homebrew

On an Apple Silicon Mac, install Elgo from the
[Sanftwahre Homebrew tap](https://github.com/sanftwahre/homebrew-tap).

```sh
brew install --cask sanftwahre/tap/elgo
```

Open Elgo from Applications. macOS Gatekeeper may block the first launch
because Apple hasn't notarized the current build.

To upgrade, run `brew update` followed by `brew upgrade --cask elgo`.

### Build from source

Install stable Rust, Xcode, and the Metal toolchain, then run these commands.

```sh
git clone https://github.com/sanftwahre/electrogoose.git
cd electrogoose
cargo run --locked
```

### First steps

Try **⌥⌘→** to open a second pane, then **⌘K** to connect to a server.
Press **⌘⇧P** to find commands, open workspaces, and saved connections.

## Help and development

The release workflow builds experimental Debian, RPM and NixOS packages for
AMD64 and ARM64. Look for them on [GitHub Releases](https://github.com/sanftwahre/electrogoose/releases).
See [Linux packages](docs/guides/development.md#linux-packages) for installation
instructions and platform limitations.

Found a bug or have a workflow in mind? [Check existing issues](https://github.com/sanftwahre/electrogoose/issues)
or [open a new issue](https://github.com/sanftwahre/electrogoose/issues/new/choose).
Remove private file paths, server names and credentials from screenshots and logs.

[Contributing](CONTRIBUTING.md) · [Build and test](docs/guides/development.md) · [Build a macOS installer](docs/guides/development.md#macos-installer) · [Feature docs](docs/features/README.md) · [UI and UX](docs/guides/README.md) · [MIT license](LICENSE)
