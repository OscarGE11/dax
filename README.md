# daX — Fast Native Rust Terminal for Windows

**daX** (*dash + X*) is a lightweight, blazing-fast, 100% safe native Rust terminal emulator for Windows with:
- Built-in Powerline pill prompt (**CWD** + optional **Git branch** / exit status chevron) rendered natively on the GPU — **no OhMyPosh or Nerd Fonts required**.
- Dark borderless rounded window with integrated tab bar (`+`, shell profile selector `v`, window controls).
- Out-of-the-box support for **Git Bash** (default), **PowerShell**, and **CMD** via Windows ConPTY.
- Fast copy/paste (`Ctrl+Shift+C` / `Ctrl+Shift+V` / right-click), smooth scrollback, and font zoom (`Ctrl +` / `Ctrl -` / `Ctrl 0`).

## Security Design
- **100% safe Rust** (`unsafe`-free application code), zero network access, zero telemetry, no admin privileges required.
- **No OSC 52 clipboard access** — terminal output cannot read or overwrite your system clipboard.
- **Paste protection** — supports DEC Bracketed Paste Mode (`?2004h`/`?2004l`) and strips unexpected C0/C1 control sequences (including `ESC`) from pasted text to defend against pastejacking.
- **Local-only Git inspection** — blocks UNC/SMB (`\\server\share`), verbatim (`\\?\`), and device (`\\.\`) paths and bounds `.git` reads to 4 KB to prevent outbound NTLM probes or freezes.
- **Hardened shell discovery** — prefers standard system/Program Files locations and ignores relative `PATH` entries.
- **Reproducible & audited builds** — `Cargo.lock` is tracked, CI runs `cargo test`, `cargo clippy`, and `rustsec/audit-check` (`cargo-audit`), and releases are compiled on GitHub Actions with SHA-256 checksums.

## Download & Verify (Windows)
1. Download `dax.exe` and `SHA256SUMS.txt` from the latest **GitHub Release**.
2. Verify the SHA-256 checksum in PowerShell before running:
   ```powershell
   Get-FileHash .\dax.exe -Algorithm SHA256
   Get-Content .\SHA256SUMS.txt
   ```

## Build from Source
```powershell
cargo build --release --locked
```
The compiled binary will be at `target\release\dax.exe`.
