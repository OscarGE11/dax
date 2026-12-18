# Changelog

All notable changes to **daX** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] - 2026-12-18

### Added
- Click HTTP and HTTPS links in terminal output to open them in the default browser. Drag across a link to select text.

### Changed
- Load the Markdown viewer's bold and italic fonts when the first document opens.
- Compact sparse scrollback rows while preserving the 5,000-line history, text selection and styled cells.
- Release excess PTY buffer capacity after large bursts drain.

### Fixed
- Launch terminal tabs without inheriting the parent process's `NO_COLOR` setting so tools such as Next.js can emit ANSI colors.

## [0.9.0] - 2026-12-18

### Added
- **Lossless Markdown text selection & background parsing:**
  - Extended the `pulldown-cmark` AST in `src/markdown/mod.rs` with `into_offset_iter()` byte ranges for blocks, lists, tables, code blocks, and inline formatting, plus a pure-Rust selection extractor (`src/markdown/selection.rs`) that recovers clean original Markdown syntax (including inline delimiters, fenced code excerpts, multi-block selections, and line-number-free Raw view copies).
  - Replaced isolated per-label selection in `src/ui/markdown_view.rs` with continuous multi-block `egui::Galley` selection (drag, double-click word, triple-click block, `Shift+click`, `Ctrl+A`/`Cmd+A`, `Ctrl+C`/`Cmd+C`, and a toolbar **Copy MD** action).
  - Moved Markdown file I/O, `mtime` watching, and parsing off the UI thread onto a dedicated background worker (`MarkdownLoader` / `dax-md-loader`).
- **Send selected Markdown directly to CLI agents via PTY (no HTTP APIs):**
  - Added pure-Rust CLI agent domain, routing, and non-blocking delivery state machine in `src/agents.rs` with built-in presets (`Claude`, `Agy`, `Codex`) and optional `[[agents]]` customization in `settings.toml`.
  - Added right-click context menu, toolbar **Send to ▾** picker, and `Ctrl+Shift+E` / `Cmd+Shift+E` keyboard quick-picker (`↑`/`↓`, `1`–`9`, `Enter`, `Escape`) in the Markdown viewer.
  - Added non-blocking background descendant process inspection (`ProcessInspector` / `dax-proc-inspector` via Win32 Toolhelp32, Linux `/proc`, and macOS `ps`) and OSC `9001` prompt-generation safety checks so `daX` reuses active agent sessions (with a live active indicator) or opens a new tab in the file's folder, pauses automatically on interactive **Trust Folder** prompts (with **Send now** / **Cancel** controls), never injects Markdown into an idle shell, and submits cleanly outside TUI paste-burst windows.

## [0.8.2] - 2026-12-16

### Fixed
- Terminated the full PTY foreground and descendant process tree when closing tabs or exiting `daX` across macOS, Linux, and Windows so dev servers (`yarn dev`, `node`, `vite`, etc.) no longer survive as orphaned background processes:
  - **macOS / Linux:** snapshots the PTY foreground process group (`tcgetpgrp`) and descendant shell session processes before signaling, sends `SIGHUP` + `SIGCONT`, and escalates gracefully to `SIGTERM` and `SIGKILL` with parallel reaper join in `eframe::App::on_exit` and `Drop`.
  - **Windows:** assigns each spawned shell to a Win32 Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK`) terminated atomically on tab/window close or crash.

## [0.8.1] - 2026-12-11

### Fixed
- Pinned Linux CI and Release builds to `ubuntu-24.04` (glibc 2.39) instead of `ubuntu-latest` (glibc 2.43) so the official `.deb` and `.tar.gz` packages install cleanly on Ubuntu 24.04 LTS and other glibc >= 2.39 distributions.

## [0.8.0] - 2026-12-11

### Added
- Native **Linux (x86_64, Wayland & X11)** support:
  - Enabled `x11` and `wayland` display backends in `eframe`, native Wayland clipboard support (`arboard` `wayland-data-control`) with a persistent clipboard owner plus `smithay-clipboard` fallback (`ctx.copy_text` / `RequestPaste`) for GNOME Wayland, Wayland/X11 `app_id` (`com.oscarge11.dax`), and optional `DAX_OPAQUE=1` fallback for non-composited X11 window managers.
  - Hardened XDG Base Directory handling (`XDG_CONFIG_HOME` absolute-path validation), safely forwarded `/etc/bash.bashrc` and `~/.bashrc` (requiring absolute `$HOME` and clean `PROMPT_COMMAND` reset) in Linux Bash sessions while installing the OSC 9001 prompt hook, added Linux Zsh color `ls`, ordered Linux shells `[Bash, Zsh, Fish]` (respecting `$SHELL`), and expanded multi-distro Linux font discovery (Debian/Ubuntu, Fedora/RHEL, Arch, openSUSE).
  - Added FreeDesktop integration and per-user Linux install/uninstall scripts in `packaging/linux/` (`com.oscarge11.dax.desktop`, `com.oscarge11.dax.metainfo.xml`, `install.sh`, `uninstall.sh`).
  - Added `test-and-lint-linux` CI job and `build-linux` GitHub Release packaging (`daX-<version>-linux-x86_64.deb` and `daX-<version>-linux-x86_64.tar.gz`) with `SHA256SUMS.txt` and SLSA build provenance attestations, and updated `README.md` and `landing/` for Linux.

## [0.7.1] - 2026-12-11

### Fixed
- Fixed macOS compilation errors in `src/macos_open.rs` (`class_addMethod` returns `bool` directly) and `src/ui/mod.rs` (slice iteration in `configure_fonts`), and gated Windows-only MSYS drive-path helpers and tests with `#[cfg(windows)]`.

## [0.7.0] - 2026-12-11

### Added
- Native macOS traffic-light window controls (red Close, yellow Minimize, green Fullscreen / Option+Zoom) positioned on the top-left of the custom titlebar with group-hover glyphs, shifting the daX brand badge and tabs right and removing Windows-style right-side controls on macOS.

## [0.6.3] - 2026-12-11

### Security & Reliability
- Bounded Markdown local image decoding by pixel dimensions (`<= 4096px`, `<= 16M` pixels) and per-tab GPU texture cache budget (`128 MiB` / `64` entries with FIFO eviction), and restricted relative image paths to stay within the Markdown document's directory tree.
- Moved OSC `9001` `.git/HEAD` resolution off the UI thread onto a bounded background worker (`dax-git-branch`) and checked `metadata.is_file()` before opening Git files to prevent UI stalls and Unix FIFO hangs.
- Hardened `dax_config_dir_checked()` and `ensure_private_dir()` to fail closed when user config environment variables are missing instead of falling back to or `chmod`ing the shared system temp root.
- Removed the destructive `remove_file` + direct-write fallback in `write_managed_file()` and added unique temp filenames, `sync_all()`, and `0o600` creation permissions on Unix.
- Hardened `quote_dropped_path_for_shell()` by stripping control characters, using a safe unquoted character allowlist, and escaping `%` in `cmd.exe`.

### Performance & Fixed
- Switched `MarkdownTabState.doc` to `Arc<MarkdownDocument>` to eliminate per-frame deep AST cloning and replaced continuous `request_repaint()` loops for temporary badges with timed `request_repaint_after()`.
- Replaced `Vec<u8>` with `VecDeque<u8>` in `PtySession` to eliminate O(N²) front-drain shifts under the mutex, and added off-UI-thread child reaping (`dax-pty-reaper`) plus spawn-error reaping to prevent Unix zombies.
- Fixed single-instance IPC multi-window races (`--new-window` listener election) and sender-side 64 KiB payload enforcement to prevent false ACKs.
- Synchronized viewport resizes across inactive terminal tabs, kept scrollback viewports anchored when new output arrives, gated MSYS drive path conversion to Windows only, rendered ANSI italic text, respected `%SystemRoot%` for Windows system fonts, capped `crash.log` at 512 KiB, and guarded macOS `application:openURLs:` with `catch_unwind` and `class_addMethod` return checks.
- Consolidated duplicate `.git/HEAD` resolution into `src/shell/mod.rs` and boxed `Option<Box<PromptInfo>>` in `TerminalRow`.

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

[1.0.0]: https://github.com/OscarGE11/dax/compare/v0.9.0...v1.0.0
[0.5.2]: https://github.com/OscarGE11/dax/compare/v0.5.1...v0.5.2
[0.5.1]: https://github.com/OscarGE11/dax/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/OscarGE11/dax/compare/v0.4.2...v0.5.0
[0.4.2]: https://github.com/OscarGE11/dax/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/OscarGE11/dax/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/OscarGE11/dax/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/OscarGE11/dax/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/OscarGE11/dax/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/OscarGE11/dax/releases/tag/v0.1.0
