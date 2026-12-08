# daX — Fast Native Rust Terminal for Windows & macOS

**daX** (*dash + X*) is a lightweight, blazing-fast, 100% safe native Rust terminal emulator for **Windows** and **macOS (Apple Silicon)** with:
- Built-in Powerline pill prompt (**CWD** + optional **Git branch** / exit status chevron) rendered natively on the GPU — **no OhMyPosh, OhMyZsh, or Nerd Fonts required**.
- Dark borderless rounded window with integrated tab bar (`+`, shell profile selector `v`, window controls).
- Out-of-the-box shells:
  - **macOS:** **Zsh** (default), **Bash**, and **Fish** via native POSIX PTY.
  - **Windows:** **Git Bash** (default), **PowerShell**, and **CMD** via Windows ConPTY.
- Native shortcuts:
  - **macOS:** `Cmd+C` / `Cmd+V`, `Cmd+T` / `Cmd+W`, `Cmd+Shift+[` / `Cmd+Shift+]`, `Cmd+` / `Cmd-` / `Cmd+0` (`Ctrl+C` always sends `SIGINT`).
  - **Windows:** `Ctrl+Shift+C` / `Ctrl+Shift+V`, `Ctrl+Shift+T` / `Ctrl+Shift+W`, `Ctrl+Tab`, `Ctrl+` / `Ctrl-` / `Ctrl+0`.

## Security Design
- **100% safe Rust** (`unsafe`-free application code), zero network access, zero telemetry, no admin privileges required.
- **No OSC 52 clipboard access** — terminal output cannot read or overwrite your system clipboard.
- **Paste protection** — supports DEC Bracketed Paste Mode (`?2004h`/`?2004l`) and strips unexpected C0/C1 control sequences (including `ESC`) from pasted text to defend against pastejacking.
- **Local-only Git inspection** — blocks UNC/SMB (`\\server\share`), verbatim (`\\?\`), and device (`\\.\`) paths and bounds `.git` reads to 4 KB.
- **Hardened shell discovery & private hook scripts** — prefers standard system/Homebrew/Program Files locations, ignores relative `PATH` entries, and writes shell hooks with `0700`/`0600` permissions on macOS/Unix.
- **Reproducible & audited builds** — `Cargo.lock` is tracked, CI runs `cargo test`, `cargo clippy`, and `cargo audit` (RustSec) on both Windows and macOS, and releases include `SHA256SUMS.txt`.

## Download & Verify

### macOS (Apple Silicon — M1/M2/M3/M4)
1. Download `dax-macos-arm64.zip` and `SHA256SUMS.txt` from the latest **GitHub Release**.
2. Verify the SHA-256 checksum:
   ```zsh
   shasum -a 256 dax-macos-arm64.zip
   cat SHA256SUMS.txt
   ```
3. Unzip `dax-macos-arm64.zip` and move `daX.app` to `/Applications` (or run it directly).
   > **Note on macOS Gatekeeper:** Because `daX.app` is ad-hoc signed without a paid Apple Developer certificate, macOS may block it on first launch. You can approve it under *System Settings → Privacy & Security*, or compile it locally from source (`cargo build --release --locked`) to avoid Gatekeeper warnings entirely.

### Windows (x86_64)
1. Download `dax-windows-x86_64.exe` and `SHA256SUMS.txt` from the latest **GitHub Release**.
2. Verify the SHA-256 checksum in PowerShell:
   ```powershell
   (Get-FileHash .\dax-windows-x86_64.exe -Algorithm SHA256).Hash.ToLower()
   Get-Content .\SHA256SUMS.txt
   ```

## Build from Source (Windows or macOS)
```bash
cargo build --release --locked
```
The compiled binary will be at `target/release/dax` (or `target\release\dax.exe` on Windows).
