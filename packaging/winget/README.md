# WinGet Packaging for daX

This directory holds the multi-file [Windows Package Manager (WinGet)](https://learn.microsoft.com/en-us/windows/package-manager/package/manifest) manifests for **daX** (`daX.daX`, moniker `dax`), ready to submit to [`microsoft/winget-pkgs`](https://github.com/microsoft/winget-pkgs).

> **Note:** WinGet improves discovery, installation, and upgrades (`winget install dax` / `winget install daX.daX`), but it **does not** replace Authenticode code signing or guarantee the absence of Windows SmartScreen prompts on unsigned installers.

## Validate Locally

```powershell
winget validate --manifest .\packaging\winget\manifests\d\daX\daX\0.5.3
```

## Test Local Installation (recommended in Windows Sandbox)

Enable local manifest installs once if needed (`winget settings --enable LocalManifestFiles`), then test:

```powershell
winget install --manifest .\packaging\winget\manifests\d\daX\daX\0.5.3
winget uninstall --id daX.daX
```

## Submit to `microsoft/winget-pkgs`

1. Fork [`microsoft/winget-pkgs`](https://github.com/microsoft/winget-pkgs) on GitHub.
2. Copy `packaging/winget/manifests/d/daX/daX/<version>/` into `manifests/d/daX/daX/<version>/` in your fork on a new branch (e.g., `daX.daX-0.5.3`).
3. Open a Pull Request to `microsoft/winget-pkgs` and wait for Microsoft's automated validation pipeline.
4. For future releases, update the version, `ReleaseDate`, `DisplayName`, `InstallerUrl`, `InstallerSha256`, and `ReleaseNotesUrl` (or use `wingetcreate update daX.daX --version <ver> --urls <url>` once the initial package is merged).
