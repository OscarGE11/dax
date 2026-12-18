# <img src="assets/app_icon.png" width="36" height="36" align="absmiddle" alt=""> daX

A native Rust terminal with a Git prompt and Markdown tabs for Windows, macOS and Linux.

[![Download daX](https://img.shields.io/badge/Download_daX-b3400d?style=flat-square&logo=github&logoColor=white)](https://github.com/OscarGE11/dax/releases/latest) &nbsp; [Installation guide](docs/installation.md)

![daX running cargo test in PowerShell with the current folder and Git branch in the prompt](docs/images/terminal.png)

## Install daX

| Platform | Package | Shells |
| :--- | :--- | :--- |
| [Windows](docs/installation.md#windows) · x86_64 | `.exe` installer | PowerShell, Git Bash, CMD |
| [macOS](docs/installation.md#macos) · Apple Silicon | `.dmg` | Zsh, Bash, Fish |
| [Linux](docs/installation.md#linux) · x86_64 | `.deb` or `.tar.gz` | Bash, Zsh, Fish |

> [!IMPORTANT]
> SmartScreen or Gatekeeper may warn on first launch. [Verify the checksum and build provenance](docs/installation.md) before opening the installer.

Choose a shell from the tab bar or set a default in **Settings**. The prompt shows your folder, Git branch and exit status without extra themes or fonts.

## Open a project and its README

With `dax` on your PATH, run this from your project folder to open both tabs.

```sh
dax . README.md
```

![daX previewing the Orbit README with an outline, syntax highlighting and a Copy button](docs/images/markdown.png)

The read-only preview updates when you save the file. Use **Outline** to jump between headings, **Copy** to copy a code block or **Raw** to read the source.

Select **>_ Term** to open a terminal in the file’s folder.

<details>
<summary><strong>Keyboard shortcuts</strong></summary>

| Action | Windows & Linux | macOS |
| :--- | :--- | :--- |
| New / close tab | <kbd>Ctrl+Shift+T</kbd> / <kbd>Ctrl+Shift+W</kbd> | <kbd>Cmd+T</kbd> / <kbd>Cmd+W</kbd> |
| Next tab | <kbd>Ctrl+Tab</kbd> | <kbd>Cmd+Shift+]</kbd> |
| Copy / paste | <kbd>Ctrl+Shift+C</kbd> / <kbd>Ctrl+Shift+V</kbd> | <kbd>Cmd+C</kbd> / <kbd>Cmd+V</kbd> |
| Open Markdown | <kbd>Ctrl+O</kbd> | <kbd>Cmd+O</kbd> |
| Find in Markdown | <kbd>Ctrl+F</kbd> | <kbd>Cmd+F</kbd> |
| Settings | <kbd>Ctrl+,</kbd> | <kbd>Cmd+,</kbd> |
| Zoom in / out / reset | <kbd>Ctrl++</kbd> / <kbd>Ctrl+-</kbd> / <kbd>Ctrl+0</kbd> | <kbd>Cmd++</kbd> / <kbd>Cmd+-</kbd> / <kbd>Cmd+0</kbd> |

</details>

<details>
<summary><strong>Open a folder from your desktop</strong></summary>

- **Windows** — Right-click a folder or its background in Explorer and choose **Open in daX**.
- **macOS** — In Finder, choose **Services → New daX Tab at Folder** or drag the folder onto daX.
- **Linux** — In your file manager, select a folder and choose **Open With → daX**.

Run `dax --new-window .` to open a separate window.

</details>

<details>
<summary><strong>Privacy and security</strong></summary>

- daX runs locally without telemetry.
- The terminal blocks OSC 52 clipboard access and filters control characters from pasted text.
- The Git prompt reads local metadata only. It rejects network paths and limits reads to 4 KB.

[Report a vulnerability privately](SECURITY.md)

</details>

---

[Website](https://dax-terminal.pages.dev/) · [Changelog](CHANGELOG.md) · [Build from source](docs/installation.md#build-from-source) · [Security](SECURITY.md) · [MIT license](LICENSE)
