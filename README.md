# daX — Fast Native Rust Terminal for Windows & macOS

[Official daX website](https://dax-landing.geoscar1100.workers.dev/)

**daX** (*dash + X*) is a lightweight, blazing-fast, 100% safe native Rust terminal emulator for **Windows** and **macOS (Apple Silicon)** with:
- Built-in Powerline pill prompt (**CWD** + optional **Git branch** / exit status chevron) rendered natively on the GPU — **no OhMyPosh, OhMyZsh, or Nerd Fonts required**.
- Dark borderless rounded window with integrated tab bar (`+`, shell profile selector `v`, Settings gear, window controls).
- Built-in **read-only Markdown Viewer** (Warp-inspired dark editorial preview):
  - Renders GitHub-Flavored Markdown (headings, tables, task lists, blockquotes, fenced code blocks with pure-Rust One Dark syntax highlighting & Copy button, local images, internal `#anchor` & relative `.md` links).
  - Collapsible **Outline (TOC)** sidebar, inline **Find** (`Ctrl+F` / `Cmd+F`), live **auto-reload** on file changes, read-only **Raw** toggle, and one-click **Open terminal here** (`>_ Term`).
  - Open files via **double-click** (OS `.md`/`.markdown` viewer association), **CLI** (`dax README.md`), **Drag & Drop**, or **native file picker** (`Ctrl+O` / `Cmd+O`), automatically opening as a new tab in your existing daX window.
- Built-in **Settings** window (`Cmd+,` on macOS, `Ctrl+,` on Windows) to choose and persist your default shell in `settings.toml`.
- Out-of-the-box shells:
  - **macOS:** **Zsh**, **Bash**, and **Fish** via native POSIX PTY (configurable default).
  - **Windows:** **Git Bash**, **PowerShell**, and **CMD** via Windows ConPTY (configurable default).
- Native shortcuts:
  - **macOS:** `Cmd+C` / `Cmd+V`, `Cmd+T` / `Cmd+W`, `Cmd+O` (Open Markdown), `Cmd+F` (Find in Markdown), `Cmd+,` (Settings), `Cmd+Shift+[` / `Cmd+Shift+]`, `Cmd+` / `Cmd-` / `Cmd+0` (`Ctrl+C` always sends `SIGINT`).
  - **Windows:** `Ctrl+Shift+C` / `Ctrl+Shift+V`, `Ctrl+Shift+T` / `Ctrl+Shift+W`, `Ctrl+O` (Open Markdown), `Ctrl+F` (Find in Markdown), `Ctrl+,` (Settings), `Ctrl+Tab`, `Ctrl+` / `Ctrl-` / `Ctrl+0`.

## Security Design
- **100% safe Rust** (`unsafe`-free application code), zero network access, zero telemetry, no admin privileges required.
- **No OSC 52 clipboard access** — terminal output cannot read or overwrite your system clipboard.
- **Paste protection** — supports DEC Bracketed Paste Mode (`?2004h`/`?2004l`) and strips unexpected C0/C1 control sequences (including `ESC`) from pasted text to defend against pastejacking.
- **Local-only Git inspection** — blocks UNC/SMB (`\\server\share`), verbatim (`\\?\`), and device (`\\.\`) paths and bounds `.git` reads to 4 KB.
- **Hardened shell discovery & private hook scripts** — prefers standard system/Homebrew/Program Files locations, ignores relative `PATH` entries, and writes shell hooks with `0700`/`0600` permissions on macOS/Unix.
- **Reproducible & audited builds** — `Cargo.lock` is tracked, CI runs `cargo test`, `cargo clippy`, and `cargo audit` (RustSec), and installers are published via GitHub Releases with `SHA256SUMS.txt`.

## Download & Install

### macOS (Apple Silicon — M1/M2/M3/M4)
1. Download `daX-<version>-macos-arm64.dmg` and `SHA256SUMS.txt` from the latest **GitHub Release**.
2. Verify the SHA-256 checksum:
   ```zsh
   shasum -a 256 daX-*-macos-arm64.dmg
   cat SHA256SUMS.txt
   ```
3. Open the `.dmg` and drag **daX.app** into **Applications** (no admin password needed).
   > **Note on macOS Gatekeeper:** Because `daX.app` is ad-hoc signed without a paid Apple Developer certificate, macOS may ask for confirmation on first launch under *System Settings → Privacy & Security*. Alternatively, compile locally from source (`cargo build --release --locked`) to run without Gatekeeper prompts.

### Windows (x86_64)
1. Download `daX-<version>-windows-x86_64-setup.exe` and `SHA256SUMS.txt` from the latest **GitHub Release**.
2. Verify the SHA-256 checksum in PowerShell:
   ```powershell
   (Get-FileHash .\daX-*-windows-x86_64-setup.exe -Algorithm SHA256).Hash.ToLower()
   Get-Content .\SHA256SUMS.txt
   ```
3. Run the setup wizard (installs per-user into `%LOCALAPPDATA%\Programs\daX`, no admin rights required).

## Build from Source (Windows or macOS)
```bash
cargo build --release --locked
```
The compiled binary will be at `target/release/dax` (or `target\release\dax.exe` on Windows).
