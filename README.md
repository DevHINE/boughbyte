# BoughByte

Fast native disk space analyzer for Windows, written in Rust.

![BoughByte](assets/screenshot.png)

## Highlights

- **Dual High-Speed Scan Engines**: Direct NTFS Master File Table (MFT) scanning when elevated, with automatic fallback to a parallel Win32 scanner (`FindFirstFileExW` + `rayon`) for standard users and non-NTFS volumes.
- **Interactive Treemap & Virtualized Directory Tree**: Squarified treemap with breadcrumb drill-down paired with a 60fps virtualized multi-column directory tree showing logical size, allocated disk space, parent share bars, and Explorer context actions.
- **Instant Storage Breakdown**: Built-in **Extensions**, **Top 100 Files**, and **File Ages** views, plus CSV/JSON export.
- **Zero-Hydration Cloud & Reparse Safety**: Detects OneDrive/cloud-offline placeholders without triggering downloads (`allocated = 0`) and guards against NTFS junction/symlink loops.
- **Verified Auto-Updater**: Checks GitHub Releases in the background, verifies downloads against `SHA256SUMS.txt`, and performs atomic self-replacement on restart.

## Download & Install

1. Download the latest `boughbyte-windows-x86_64.exe` (or `.zip`) from [**GitHub Releases**](https://github.com/DevHINE/boughbyte/releases/latest).
2. Run `boughbyte-windows-x86_64.exe` directly — it is a single portable native executable with no installer or runtime dependencies.
3. Optional: pass a folder or drive path on launch (`boughbyte.exe C:\Projects`).
4. Future releases are detected automatically in-app and can be installed with one click.

## Build from Source

Requires Windows with the Rust MSVC toolchain (`stable-x86_64-pc-windows-msvc`).

```powershell
git clone https://github.com/DevHINE/boughbyte.git
cd boughbyte
cargo build --release
```

The compiled binary is written to `target\release\boughbyte.exe`.

## Releasing Updates

Bump `version` in `Cargo.toml` and push to `main` (or push a matching `vX.Y.Z` tag). GitHub Actions automatically builds the release binary, generates `SHA256SUMS.txt`, and publishes a GitHub Release that existing installations will pick up automatically.

## License

MIT — see [LICENSE](LICENSE).
