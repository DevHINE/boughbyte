# <img src="assets/logo.png" width="32" height="32" align="absmiddle" alt="BoughByte logo" /> BoughByte

Fast native disk space analyzer for Windows, written in Rust.

![BoughByte](assets/screenshot.png)

## Download & Install

Grab the latest release from [**GitHub Releases**](https://github.com/DevHINE/boughbyte/releases/latest):

- **Windows Installer (Recommended)**: Download and run **`BoughByte-Setup-windows-x86_64.exe`** for a fast per-user install (no UAC required, Start Menu & Installed Apps uninstaller, built-in auto-updates) with optional Setup checkboxes for a **Desktop shortcut**, **"Scan with BoughByte"** Explorer right-click menu, and **Always Run as Administrator**.
- **Portable Executable**: Download **`boughbyte-windows-x86_64.exe`** (or `.zip`) and double-click to run — standalone `.exe` with no installer, no VC++ runtime, and no dependencies.
- **CLI**: Optionally pass a drive, folder, or file on launch (`boughbyte.exe C:\Projects`).

## Highlights

- **AI Disk Advisor & External Free Models (`v0.4.0`)**: Built-in **Smart Cleanup Audit** (instant offline detection of safe caches, GPU/hardware driver installer leftovers, build artifacts, and dormant/unused files untouched for months) paired with **Deep AI Analysis**, **Inspect Selected Item ("Ask AI: What is this?")**, and **Disk-Grounded AI Chat**. Connects to external free AI providers with no credit card required (**OpenRouter `:free` / `openrouter/free`**, **Google Gemini Free Tier**, **Groq Free Tier**, **Pollinations.AI**), **100% offline Local AI (Ollama / LM Studio)**, or any custom OpenAI-compatible API — protected by a hard-coded OS/DriverStore **Safety Shield** and automatic username privacy redaction.
- **Turbo Streaming, Instant Scan Cache & NTFS USN Delta Sync**: Direct NTFS Master File Table (MFT) scanning when elevated (with parallel Win32 `FindFirstFileExW` + `rayon` fallback) plus **All Disks** unified `This PC` scanning. Repeat scans load instantly from a compact local binary cache and sync changes via NTFS USN Journal deltas while the tree and treemap stream at 60fps.
- **Calm Resizable Layout & UI Zoom**: Clean, high-contrast tree table with smooth draggable column resizing and instant `Ctrl+` / `Ctrl-` / `Ctrl+0` interface zoom.
- **Full Unicode & Arabic (RTL) Support**: Renders international and right-to-left (Arabic/Hebrew) file and folder names accurately across the tree, treemap, and analysis panels.
- **Native Dark-Mode Windows Context Menus**: Full Windows right-click Shell Context Menu inside the tree, treemap, and Top 100 views (Properties, Open With, Delete, Defender, 7-Zip, etc.) styled natively in Dark/Light mode alongside BoughByte actions.
- **Explorer Integration**: Registers `"Scan with BoughByte"` in Windows Explorer right-click menus for folders, folder backgrounds, drives, and files (per-user `HKCU`, no admin required; configurable in Setup and toggleable in **View**).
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

Bump `version` in `Cargo.toml` and push to `main` (or push a matching `vX.Y.Z` tag). GitHub Actions automatically builds the static-CRT Windows binary, compiles the Inno Setup installer (`BoughByte-Setup-windows-x86_64.exe`), generates `SHA256SUMS.txt`, and publishes a GitHub Release that existing installations will pick up automatically.

## License

MIT — see [LICENSE](LICENSE).
