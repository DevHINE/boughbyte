# <img src="assets/logo.png" width="32" height="32" align="absmiddle" alt="BoughByte logo" /> BoughByte

Fast native disk space analyzer for Windows, written in Rust.

![BoughByte](assets/screenshot.png)

## Download

1. Download **`boughbyte-windows-x86_64.exe`** (or `.zip`) from [**GitHub Releases**](https://github.com/DevHINE/boughbyte/releases/latest).
2. Double-click `boughbyte-windows-x86_64.exe` to run — completely standalone portable `.exe` with **no installer, no VC++ runtime, no Rust, and no source code needed**.
3. Optional: pass a drive, folder, or file on launch (`boughbyte.exe C:\Projects`).

## Highlights

- **Live Progressive Streaming & `All Disks` Multi-Drive Scan**: Direct NTFS Master File Table (MFT) scanning when elevated, with automatic fallback to a parallel Win32 scanner (`FindFirstFileExW` + `rayon`). Scan a single folder/drive or click **All Disks** to scan every drive in parallel into a unified `This PC` view — the tree and treemap populate live as folders are discovered.
- **Native Windows Context Menus**: Full Windows right-click Shell Context Menu inside the tree, treemap, and Top 100 views (Properties, Open With, Delete, Defender, 7-Zip, etc.) alongside BoughByte actions.
- **Explorer Integration**: Automatically registers `"Scan with BoughByte"` in Windows Explorer right-click menus for folders, folder backgrounds, drives, and files (per-user `HKCU`, no admin required; toggleable in **View**).
- **Interactive Treemap, Closeable Analysis Panel & `View` Menu**: Squarified treemap, **Extensions**, **Top 100 Files**, and **File Ages** views in a closeable right-side panel (`×`), plus a unified **View** menu for panels, columns, units, expansion depth, and Dark/Light themes.
- **Optional Admin Elevation & AppData Settings**: One-click UAC elevation (or "Always Run as Administrator") for maximum NTFS MFT speed, with preferences saved cleanly in `%APPDATA%\BoughByte\settings.json`.
- **Zero-Hydration Cloud & Reparse Safety**: Detects OneDrive/cloud-offline placeholders without triggering downloads (`allocated = 0`) and guards against NTFS junction/symlink loops.
- **Verified Auto-Updater**: Checks GitHub Releases in the background, verifies downloads against `SHA256SUMS.txt`, and performs atomic self-replacement on restart.

## Build from Source

Requires Windows with the Rust MSVC toolchain (`stable-x86_64-pc-windows-msvc`).

```powershell
git clone https://github.com/DevHINE/boughbyte.git
cd boughbyte
cargo build --release
```

The standalone portable binary is written to `target\release\boughbyte.exe`.

## Releasing Updates

Bump `version` in `Cargo.toml` and push to `main` (or push a matching `vX.Y.Z` tag). GitHub Actions automatically builds the static-CRT Windows binary, generates `SHA256SUMS.txt`, and publishes a GitHub Release that existing installations will pick up automatically.

## License

MIT — see [LICENSE](LICENSE).
