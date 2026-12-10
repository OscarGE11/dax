# Changelog

All notable changes to **daX** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.6.2] - 2026-12-10

### Fixed
- Restored rounded window corners and subtle `#34373D` border on Windows 11 via native DWM (`DwmSetWindowAttribute` in `src/win_dwm.rs`) while keeping the OpenGL surface 100% opaque to avoid AMD/DWM transparent-framebuffer corruption.

## [0.6.1] - 2026-12-10

### Fixed
- Disabled transparent OpenGL layered surfaces on Windows (`egui_glow`) to prevent AMD/DWM framebuffer corruption, freezes, and silent `swap_buffers` crashes during rapid TUI redraws.
- Coalesced PTY repaint notifications (`AtomicBool`), bounded per-frame PTY draining (`256 KiB/frame`), and moved ConPTY stdin writes onto a dedicated non-blocking writer thread to prevent UI freezes and Win32 message-queue floods under streaming TUIs.
- Batched contiguous TrueColor terminal text spans into a single `LayoutJob`/`Galley` per span (reusing the same `Galley` for bold) to drastically reduce per-frame draw calls during animated gradients and spinners.
- Added a panic hook and `eframe` error logger writing diagnostics to `%LOCALAPPDATA%\dax\crash.log` (or the platform config directory) so release-mode errors are never lost silently.

## [0.6.0] - 2026-12-10

### Added
- Native folder opening across CLI (`dax <folder>`, `dax .`, `dax --cwd <folder>`, `-d <folder>`), single-instance IPC, macOS Finder, and Windows Explorer: passing a local directory opens a new terminal tab directly in that working directory instead of the Markdown viewer (reusing an open daX window unless `--new-window` is passed).
- macOS Finder integration via `NSServices` (**New daX Tab at Folder** in right-click *Services* for folders) and `public.folder` document registration (`open -a daX <folder>` and Dock icon drag-and-drop), backed by `DaxServicesProvider` in `src/macos_open.rs`.
- Windows Explorer per-user context menu integration (**Open in daX**) for folders and folder backgrounds in the Inno Setup installer (`HKCU`, no admin privileges required), plus normalization for drive-root Explorer arguments (`C:"` → `C:\`).

## [0.5.4] - 2026-12-09

### Fixed
- Persist Git Bash/Bash (`shopt -s histappend` + `history -a`) and macOS Zsh (`APPEND_HISTORY` + `INC_APPEND_HISTORY`) command history incrementally after each command so history survives closing tabs or windows.
- Fixed an IPC acknowledgment race in `src/ipc.rs` so forwarded paths are queued and notified before `.req` removal.

### Security & Supply Chain
- Enforced `#![deny(unsafe_code)]` at crate roots with `#[allow(unsafe_code)]` scoped solely to the macOS Finder FFI bridge (`src/macos_open.rs`), added `deny.toml` (`cargo deny check`), hardened IPC symlink handling, and blocked absolute local paths in Markdown images.
- Pinned all GitHub Actions by full 40-char commit SHAs, switched macOS ad-hoc signing to inside-out verification, added CycloneDX SBOM generation, SLSA build provenance attestations (`actions/attest`), and draft-to-publish immutable releases.
- Added MIT `LICENSE`, `SECURITY.md`, WinGet manifests (`daX.daX`), and automatic landing version sync from GitHub Releases.

## [0.5.3] - 2026-12-09

### Fixed
- Prevented multiline Markdown table rows from overlapping when the last column is short.

## [0.5.2] - 2026-12-09

### Fixed
- Replaced collapsed `egui::Grid` Markdown tables with explicit column width measurement, water-filling layout, full-width row styling, and regression tests.

### Changed
- Linked the official daX website in `README.md`.

## [0.5.1] - 2026-12-09

### Fixed
- Prevented terminal keyboard input from activating titlebar buttons, with regression coverage for tab creation and window closure during terminal typing.

## [0.5.0] - 2026-12-09

### Added
- Applied the Graphite & Coral theme across daX (`types`, `titlebar`, `pills`, `settings`, `markdown_view`) and refreshed app icons.
- Added styled Windows Inno Setup installer artwork and layout.
- Added the Astro landing website (`landing/`).

## [0.4.2] - 2026-12-09

### Fixed
- Added a macOS `application:openURLs:` delegate bridge (`src/macos_open.rs`) so Finder double-click and *Open With → daX* open Markdown files directly in daX.
- Updated macOS C-string literals in `src/macos_open.rs` to satisfy `clippy`.

## [0.4.1] - 2026-12-09

### Fixed
- Embedded multi-resolution app icon and executable metadata into `dax.exe` on Windows (`build.rs`).
- Fixed Windows *Open With* registry entries in the Inno Setup installer.

## [0.4.0] - 2026-12-09

### Added
- Built-in read-only Markdown viewer with GitHub-Flavored Markdown rendering, pure-Rust syntax highlighting, collapsible Outline (TOC) sidebar, inline Find, live auto-reload, Raw view toggle, and one-click *Open terminal here*.
- Drag-and-drop file opening, single-instance IPC tab forwarding, and OS `.md`/`.markdown` file associations.

## [0.3.0] - 2026-12-09

### Added
- Cross-platform Settings window (`Cmd+,` on macOS, `Ctrl+,` on Windows) with persistent default shell selection in `settings.toml`.

### Fixed
- Fixed macOS Zsh Powerline prompt pills.

## [0.2.0] - 2026-12-08

### Added
- Native macOS (Apple Silicon) support with Zsh, Bash, and Fish hooks, `Cmd` shortcuts, and `daX.app` `.dmg` packaging.
- Windows Inno Setup per-user installer packaging in GitHub Releases.

## [0.1.0] - 2026-12-08

### Added
- Initial native Rust terminal implementation with Windows ConPTY, VTE grid, rounded borderless window, and GPU-rendered 2-pill CWD/Git Powerline prompt.
- Security hardening for paste handling, shell discovery, and local-only Git inspection, plus `Cargo.lock` tracking and CI/release workflows.

[0.5.2]: https://github.com/OscarGE11/dax/compare/v0.5.1...v0.5.2
[0.5.1]: https://github.com/OscarGE11/dax/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/OscarGE11/dax/compare/v0.4.2...v0.5.0
[0.4.2]: https://github.com/OscarGE11/dax/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/OscarGE11/dax/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/OscarGE11/dax/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/OscarGE11/dax/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/OscarGE11/dax/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/OscarGE11/dax/releases/tag/v0.1.0
