# daX Linux Packaging & Desktop Integration

This directory contains FreeDesktop integration files and per-user install scripts for **daX** on Linux (`x86_64`, Wayland and X11).

## Files

- `com.oscarge11.dax.desktop` — FreeDesktop application entry with `StartupWMClass=com.oscarge11.dax`, `.md`/`.markdown` viewer and directory associations (`text/markdown;text/x-markdown;inode/directory;`), and a **New Window** desktop action.
- `com.oscarge11.dax.metainfo.xml` — AppStream 1.0 metadata for desktop software centers.
- `install.sh` — Per-user installer (no `sudo` required) targeting `${XDG_BIN_HOME:-~/.local/bin}` and `${XDG_DATA_HOME:-~/.local/share}`.
- `uninstall.sh` — Clean per-user uninstaller (preserves `~/.config/daX` unless `--purge` is passed).

## Installation Options

### 1. Debian / Ubuntu / Mint / Pop!_OS (`.deb`)
```bash
sudo apt install ./daX-*-linux-x86_64.deb
```
Installs `/usr/bin/dax`, `/usr/share/applications/com.oscarge11.dax.desktop`, `/usr/share/metainfo/com.oscarge11.dax.metainfo.xml`, and `/usr/share/icons/hicolor/512x512/apps/com.oscarge11.dax.png`.

### 2. Portable Archive (`.tar.gz`, compatible glibc-based distributions, no `sudo`)
```bash
tar -xzf daX-<version>-linux-x86_64.tar.gz
cd daX-<version>-linux-x86_64
./install.sh
```
To uninstall later:
```bash
./uninstall.sh        # keeps ~/.config/daX/settings.toml
./uninstall.sh --purge
```

### 3. Installing from a Local Source Build
```bash
cargo build --release --locked
bash packaging/linux/install.sh
```

## Runtime Notes (Wayland & X11)

- **Configuration & hooks:** stored privately (`0700`/`0600`) in `${XDG_CONFIG_HOME:-~/.config}/daX/`.
- **Native file picker:** uses `xdg-desktop-portal` (pure Rust via `rfd`/`ashpd`, no GTK3 dependency required).
- **Non-composited X11 window managers (e.g. i3, dwm without picom):** if you prefer an opaque rectangular window instead of a transparent OpenGL surface with rounded corners, launch with `DAX_OPAQUE=1 dax`.
