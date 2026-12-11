# daX — Fast Native Rust Terminal for Windows, macOS & Linux

[Official daX website](https://dax-landing.geoscar1100.workers.dev/) · [Changelog](CHANGELOG.md) · [Security Policy](SECURITY.md) · [MIT License](LICENSE)

**daX** (*dash + X*) is a lightweight, fast native Rust terminal emulator for **Windows**, **macOS (Apple Silicon)**, and **Linux (x86_64, Wayland & X11)** with:
- Built-in Powerline pill prompt (**CWD** + optional **Git branch** / exit status chevron) rendered natively on the GPU — **no OhMyPosh, OhMyZsh, or Nerd Fonts required**.
- Dark borderless rounded window with integrated tab bar (`+`, shell profile selector `v`, Settings gear, window controls).
- Built-in **read-only Markdown Viewer** (Warp-inspired dark editorial preview):
  - Renders GitHub-Flavored Markdown (headings, tables, task lists, blockquotes, fenced code blocks with pure-Rust One Dark syntax highlighting & Copy button, local images, internal `#anchor` & relative `.md` links).
  - Collapsible **Outline (TOC)** sidebar, inline **Find** (`Ctrl+F` / `Cmd+F`), live **auto-reload** on file changes, read-only **Raw** toggle, and one-click **Open terminal here** (`>_ Term`).
  - Open files via **double-click** (OS `.md`/`.markdown` viewer association), **CLI** (`dax README.md`), **Drag & Drop**, or **native file picker** (`Ctrl+O` / `Cmd+O`), automatically opening as a new tab in your existing daX window.
- Built-in **Settings** window (`Cmd+,` on macOS, `Ctrl+,` on Windows & Linux) to choose and persist your default shell in `settings.toml`.
- **Open folders directly in daX**:
  - **macOS Finder:** right-click any folder → *Services → New daX Tab at Folder* (enable in *System Settings → Keyboard → Keyboard Shortcuts → Services → Files and Folders* if unchecked), drag a folder onto `daX.app`, or run `open -a daX /path/to/folder`.
  - **Windows Explorer:** right-click any folder or folder background → **Open in daX** (registered per-user by the installer, no admin privileges required).
  - **Linux Desktop:** FreeDesktop `.desktop` integration associates Markdown files (`text/markdown`) and folders (`inode/directory`), with a **New Window** launcher action and `StartupWMClass=com.oscarge11.dax`.
  - **CLI:** run `dax /path/to/folder` (or `dax .` / `dax --cwd /path/to/folder`) to open a new terminal tab in your running daX window (`--new-window` to launch a separate window).
- Out-of-the-box shells:
  - **macOS & Linux:** **Bash**, **Zsh**, and **Fish** via native POSIX PTY (automatically respects `$SHELL`, configurable default in Settings).
  - **Windows:** **Git Bash**, **PowerShell**, and **CMD** via Windows ConPTY (configurable default).
- Native shortcuts:
  - **macOS:** `Cmd+C` / `Cmd+V`, `Cmd+T` / `Cmd+W`, `Cmd+O` (Open Markdown), `Cmd+F` (Find in Markdown), `Cmd+,` (Settings), `Cmd+Shift+[` / `Cmd+Shift+]`, `Cmd+` / `Cmd-` / `Cmd+0` (`Ctrl+C` always sends `SIGINT`).
  - **Windows & Linux:** `Ctrl+Shift+C` / `Ctrl+Shift+V`, `Ctrl+Shift+T` / `Ctrl+Shift+W`, `Ctrl+O` (Open Markdown), `Ctrl+F` (Find in Markdown), `Ctrl+,` (Settings), `Ctrl+Tab`, `Ctrl+` / `Ctrl-` / `Ctrl+0`.

## Security Design
- **Safe Rust core (`#![deny(unsafe_code)]`)** — safe Rust across the core terminal, VT parser, Markdown viewer, and UI, with a single isolated Objective-C FFI bridge on macOS (`src/macos_open.rs`) for Finder `application:openURLs:`. Zero network access, zero telemetry, and no admin privileges required.
- **No OSC 52 clipboard access** — terminal output cannot read or overwrite your system clipboard.
- **Paste protection** — supports DEC Bracketed Paste Mode (`?2004h`/`?2004l`) and strips unexpected C0/C1 control sequences (including `ESC`) from pasted text to defend against pastejacking.
- **Local-only Git inspection** — blocks UNC/SMB (`\\server\share`), verbatim (`\\?\`), and device (`\\.\`) paths and bounds `.git` reads to 4 KB.
- **Hardened shell discovery & private hook scripts** — prefers standard system/Homebrew/Program Files locations, ignores relative `PATH` entries, and writes shell hooks with `0700`/`0600` permissions on macOS/Unix.
- **Locked & audited builds** — `Cargo.lock` is tracked and builds use `--locked`; CI runs `cargo test`, `cargo clippy`, `cargo audit` (RustSec), and `cargo deny`, and GitHub Releases publish CycloneDX SBOMs, `SHA256SUMS.txt`, and GitHub Artifact Attestations.

See [SECURITY.md](SECURITY.md) for supported versions and how to report vulnerabilities privately.

## Download & Install

> **Windows SmartScreen & macOS Gatekeeper notice:** Official GitHub Release binaries are not yet signed with a paid Windows Authenticode certificate or notarized with an Apple Developer ID. Because of this, Windows SmartScreen or macOS Gatekeeper may display a warning on first launch. Do **not** disable SmartScreen, Gatekeeper, antivirus, or quarantine globally. Instead, verify downloads against `SHA256SUMS.txt` and GitHub build provenance attestations (`gh attestation verify <installer> --repo OscarGE11/dax`), or build directly from source below.

### macOS (Apple Silicon — M1/M2/M3/M4)
1. Download `daX-<version>-macos-arm64.dmg` and `SHA256SUMS.txt` from the latest **GitHub Release**.
2. Verify the SHA-256 checksum and build provenance attestation:
   ```zsh
   shasum -a 256 daX-*-macos-arm64.dmg
   cat SHA256SUMS.txt
   gh attestation verify daX-*-macos-arm64.dmg --repo OscarGE11/dax
   ```
3. Open the `.dmg` and drag **daX.app** into **Applications** (no admin password needed). If Gatekeeper prompts on first launch, you can review and allow `daX.app` individually in *System Settings → Privacy & Security*, or compile locally from source.

### Windows (x86_64)
1. Download `daX-<version>-windows-x86_64-setup.exe` and `SHA256SUMS.txt` from the latest **GitHub Release**.
2. Verify the SHA-256 checksum and build provenance attestation in PowerShell:
   ```powershell
   (Get-FileHash .\daX-*-windows-x86_64-setup.exe -Algorithm SHA256).Hash.ToLower()
   Get-Content .\SHA256SUMS.txt
   gh attestation verify .\daX-*-windows-x86_64-setup.exe --repo OscarGE11/dax
   ```
3. Run the setup wizard (installs per-user into `%LOCALAPPDATA%\Programs\daX`, no admin rights required).

### Linux (x86_64 — Wayland & X11)
1. Download either `daX-<version>-linux-x86_64.deb` (Debian/Ubuntu/Mint/Pop!_OS) or `daX-<version>-linux-x86_64.tar.gz` (compatible glibc-based distributions) together with `SHA256SUMS.txt` from a GitHub Release that includes Linux packages.
2. Verify the SHA-256 checksum and build provenance attestation:
   ```bash
   sha256sum -c SHA256SUMS.txt --ignore-missing
   gh attestation verify daX-*-linux-x86_64.deb --repo OscarGE11/dax
   # or: gh attestation verify daX-*-linux-x86_64.tar.gz --repo OscarGE11/dax
   ```
3. Install:
   - **Debian / Ubuntu (`.deb`):**
     ```bash
     sudo apt install ./daX-*-linux-x86_64.deb
     ```
   - **Portable archive (`.tar.gz`, per-user, no `sudo` required):**
     ```bash
     tar -xzf daX-*-linux-x86_64.tar.gz
     cd daX-*-linux-x86_64
     ./install.sh
     ```
   - *(Optional)* On non-composited X11 window managers (such as `i3` or `dwm` without a compositor), launch with `DAX_OPAQUE=1 dax` for an opaque rectangular window.

## Build from Source (Windows, macOS, or Linux)

### Prerequisites
- **Rust stable toolchain** (`rustup` / `cargo`)
- **Windows:** Visual Studio Build Tools (MSVC C++ workload)
- **macOS:** Xcode Command Line Tools (`xcode-select --install`)
- **Linux (Debian/Ubuntu example):**
  ```bash
  sudo apt-get install pkg-config libxkbcommon-dev libwayland-dev libx11-dev libegl-dev libgl-dev
  ```

### Build
```bash
git clone https://github.com/OscarGE11/dax.git
cd dax
cargo build --release --locked
```
The compiled binary will be at `target/release/dax` (or `target\release\dax.exe` on Windows). On Linux you can also run `bash packaging/linux/install.sh` to install the binary, icon, and `.desktop` entry per-user into `~/.local`.

## Project Links & License
- **Changelog:** [CHANGELOG.md](CHANGELOG.md)
- **Security Policy:** [SECURITY.md](SECURITY.md)
- **License:** [MIT License](LICENSE)
