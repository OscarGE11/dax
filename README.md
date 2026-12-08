# daX — Fast Native Rust Terminal for Windows

**daX** (*dash + X*) is a lightweight, blazing-fast, 100% native Rust terminal emulator for Windows with:
- Built-in Powerline pill prompt (**user**, **cwd**, **execution time in ms**, **Git branch / exit status**) rendered natively on the GPU — **no OhMyPosh or Nerd Fonts required**.
- Dark borderless window with integrated tab bar (`+`, shell profile selector `v`, window controls).
- Out-of-the-box support for **Git Bash** (default), **PowerShell**, and **CMD** via Windows ConPTY.
- Fast copy/paste, smooth scrollback, and font zoom (`Ctrl +` / `Ctrl -` / `Ctrl 0`).

## Build & Run
```powershell
cargo run --release
```
