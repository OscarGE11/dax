# Install daX

[← Back to daX](../README.md) · [GitHub Releases](https://github.com/OscarGE11/dax/releases/latest) · [Build from source](#build-from-source)

Download the package for your platform and `SHA256SUMS.txt` from the same release. Compare the package hash with the matching entry and use the GitHub CLI to verify the build attestation.

> [!IMPORTANT]
> Windows builds lack an Authenticode signature and macOS builds are not notarized. Keep SmartScreen, Gatekeeper and antivirus protection enabled.

## macOS

1. Download `daX-<version>-macos-arm64.dmg` from GitHub Releases.
2. Verify the download.
   ```zsh
   shasum -a 256 daX-*-macos-arm64.dmg
   cat SHA256SUMS.txt
   gh attestation verify daX-*-macos-arm64.dmg --repo OscarGE11/dax
   ```
3. Open the `.dmg` and drag **daX.app** into **Applications** (no admin password needed). If Gatekeeper prompts on first launch, you can review and allow `daX.app` individually in *System Settings → Privacy & Security*, or compile locally from source.

## Windows

1. Download `daX-<version>-windows-x86_64-setup.exe` from GitHub Releases.
2. Verify the download in PowerShell.
   ```powershell
   (Get-FileHash .\daX-*-windows-x86_64-setup.exe -Algorithm SHA256).Hash.ToLower()
   Get-Content .\SHA256SUMS.txt
   gh attestation verify .\daX-*-windows-x86_64-setup.exe --repo OscarGE11/dax
   ```
3. Run the setup wizard (installs per-user into `%LOCALAPPDATA%\Programs\daX`, no admin rights required).

## Linux

1. Download either `daX-<version>-linux-x86_64.deb` (Debian/Ubuntu/Mint/Pop!_OS) or `daX-<version>-linux-x86_64.tar.gz` (compatible glibc-based distributions).
2. Verify the download.
   ```bash
   sha256sum -c SHA256SUMS.txt --ignore-missing
   gh attestation verify daX-*-linux-x86_64.deb --repo OscarGE11/dax
   # or: gh attestation verify daX-*-linux-x86_64.tar.gz --repo OscarGE11/dax
   ```
3. Install your package.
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

## Build from source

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
