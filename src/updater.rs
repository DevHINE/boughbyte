//! GitHub Releases auto-updater for BoughByte (Windows).
//!
//! Checks `https://api.github.com/repos/DevHINE/boughbyte/releases/latest`,
//! verifies downloads against `SHA256SUMS.txt`, and performs Windows-safe atomic
//! self-replacement (renaming the running `.exe` to `.old` before swapping in `.new`).

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const GITHUB_OWNER: &str = "DevHINE";
pub const GITHUB_REPO: &str = "boughbyte";
pub const ASSET_NAME: &str = "boughbyte-windows-x86_64.exe";
pub const CHECKSUMS_NAME: &str = "SHA256SUMS.txt";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const API_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const DOWNLOAD_CHUNK_SIZE: usize = 64 * 1024;

/// Metadata for an available GitHub release update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub tag_name: String,
    pub release_url: String,
    pub release_notes: String,
    pub download_url: String,
    pub checksums_url: Option<String>,
    pub asset_size: u64,
}

/// Lifecycle state for the UI update banner and background tasks.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate {
        current_version: String,
    },
    Available(UpdateInfo),
    Downloading {
        progress: f32,
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    Installing,
    Error(String),
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

fn user_agent() -> String {
    format!("{GITHUB_REPO}/{CURRENT_VERSION}")
}

fn latest_release_api_url() -> String {
    format!("https://api.github.com/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases/latest")
}

fn build_http_agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(timeout).build()
}

/// Strips a leading `v` or `V` prefix and parses a strict semantic version.
pub fn parse_version(raw: &str) -> Result<Version, String> {
    let trimmed = raw.trim();
    let normalized = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    Version::parse(normalized).map_err(|err| format!("Invalid semantic version '{raw}': {err}"))
}

/// Returns `Ok(true)` strictly when `candidate` is a higher semantic version than `current`.
pub fn is_newer_version(current: &str, candidate: &str) -> Result<bool, String> {
    let current_ver = parse_version(current)?;
    let candidate_ver = parse_version(candidate)?;
    Ok(candidate_ver > current_ver)
}

/// Parses a GitHub Releases API JSON payload and returns `Ok(Some(UpdateInfo))`
/// strictly when the release is published (not draft/prerelease), newer than
/// `current_version`, and contains the expected Windows `.exe` asset.
pub fn parse_release_json(json: &str, current_version: &str) -> Result<Option<UpdateInfo>, String> {
    let release: GitHubRelease = serde_json::from_str(json)
        .map_err(|err| format!("Failed to parse GitHub release JSON: {err}"))?;

    if release.draft || release.prerelease {
        return Ok(None);
    }

    let current_ver = parse_version(current_version)?;
    let latest_ver = parse_version(&release.tag_name)?;

    if latest_ver <= current_ver {
        return Ok(None);
    }

    let Some(exe_asset) = release
        .assets
        .iter()
        .find(|asset| asset.name.eq_ignore_ascii_case(ASSET_NAME))
    else {
        return Ok(None);
    };

    let checksums_url = release
        .assets
        .iter()
        .find(|asset| asset.name.eq_ignore_ascii_case(CHECKSUMS_NAME))
        .map(|asset| asset.browser_download_url.clone());

    Ok(Some(UpdateInfo {
        current_version: current_ver.to_string(),
        latest_version: latest_ver.to_string(),
        tag_name: release.tag_name,
        release_url: release.html_url,
        release_notes: release.body.unwrap_or_default().trim().to_string(),
        download_url: exe_asset.browser_download_url.clone(),
        checksums_url,
        asset_size: exe_asset.size,
    }))
}

/// Queries GitHub Releases for a newer version of BoughByte.
///
/// Returns `Ok(None)` if already up to date, if no releases have been published yet
/// (HTTP 404), if the latest release is a draft/prerelease, or if the Windows asset
/// is not attached yet.
pub fn check_for_updates() -> Result<Option<UpdateInfo>, String> {
    let agent = build_http_agent(API_TIMEOUT);
    let url = latest_release_api_url();

    let response = match agent
        .get(&url)
        .set("User-Agent", &user_agent())
        .set("Accept", "application/vnd.github+json")
        .set("X-GitHub-Api-Version", "2022-11-28")
        .call()
    {
        Ok(resp) => resp,
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        Err(err) => return Err(format!("Failed to check for updates: {err}")),
    };

    let body = response
        .into_string()
        .map_err(|err| format!("Failed to read GitHub release response: {err}"))?;

    parse_release_json(&body, CURRENT_VERSION)
}

/// Parses standard `sha256sum` formatted text (`<64-hex>  <filename>` or `<64-hex> *<filename>`)
/// and returns the normalized lowercase 64-character hex digest for `filename`.
pub fn parse_sha256sums(content: &str, filename: &str) -> Option<String> {
    let target = normalize_checksum_filename(filename);

    for raw_line in content.lines() {
        let line = raw_line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let Some(split_idx) = line.find(|c: char| c.is_ascii_whitespace()) else {
            continue;
        };

        let hash_part = &line[..split_idx];
        let rest = line[split_idx..].trim_start();
        let entry_name = rest.strip_prefix('*').unwrap_or(rest).trim();

        if !is_valid_sha256_hex(hash_part) {
            continue;
        }

        if normalize_checksum_filename(entry_name).eq_ignore_ascii_case(target) {
            return Some(hash_part.to_ascii_lowercase());
        }
    }

    None
}

fn normalize_checksum_filename(name: &str) -> &str {
    name.trim()
        .trim_start_matches("./")
        .trim_start_matches(".\\")
}

fn is_valid_sha256_hex(candidate: &str) -> bool {
    candidate.len() == 64 && candidate.bytes().all(|b| b.is_ascii_hexdigit())
}

fn hex_encode_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Computes the lowercase hex SHA-256 digest of a file on disk.
pub fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path)
        .map_err(|err| format!("Failed to open '{}' for hashing: {err}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; DOWNLOAD_CHUNK_SIZE];

    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|err| format!("Failed reading '{}' for hashing: {err}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }

    Ok(hex_encode_lower(&hasher.finalize()))
}

/// Verifies that `actual_hex` matches `expected_hex` (case-insensitive, strict 64-hex).
pub fn verify_sha256_hex(actual_hex: &str, expected_hex: &str) -> Result<(), String> {
    if !is_valid_sha256_hex(actual_hex) {
        return Err(format!(
            "Computed SHA-256 digest is malformed: '{actual_hex}'"
        ));
    }
    if !is_valid_sha256_hex(expected_hex) {
        return Err(format!(
            "Expected SHA-256 digest is malformed: '{expected_hex}'"
        ));
    }
    if !actual_hex.eq_ignore_ascii_case(expected_hex) {
        return Err(format!(
            "SHA-256 checksum mismatch: expected {}, got {}",
            expected_hex.to_ascii_lowercase(),
            actual_hex.to_ascii_lowercase()
        ));
    }
    Ok(())
}

fn append_extension_suffix(exe_path: &Path, suffix: &str) -> PathBuf {
    let mut os: OsString = exe_path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn new_binary_path(current_exe: &Path) -> PathBuf {
    append_extension_suffix(current_exe, ".new")
}

fn old_binary_path(current_exe: &Path) -> PathBuf {
    append_extension_suffix(current_exe, ".old")
}

fn stream_to_file_and_hash(
    mut reader: impl Read,
    dest_path: &Path,
    expected_total: u64,
    on_progress: &impl Fn(u64, u64),
) -> Result<(String, u64), String> {
    let mut file = File::create(dest_path).map_err(|err| {
        format!(
            "Failed to create staging update file '{}': {err}",
            dest_path.display()
        )
    })?;

    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; DOWNLOAD_CHUNK_SIZE];
    let mut downloaded: u64 = 0;
    let mut magic = [0u8; 2];
    let mut magic_filled: usize = 0;

    on_progress(0, expected_total);

    loop {
        let n = reader
            .read(&mut buffer)
            .map_err(|err| format!("Download interrupted: {err}"))?;
        if n == 0 {
            break;
        }

        if magic_filled < 2 {
            let take = (2 - magic_filled).min(n);
            magic[magic_filled..magic_filled + take].copy_from_slice(&buffer[..take]);
            magic_filled += take;
        }

        file.write_all(&buffer[..n])
            .map_err(|err| format!("Failed writing update file: {err}"))?;
        hasher.update(&buffer[..n]);
        downloaded += n as u64;
        on_progress(downloaded, expected_total.max(downloaded));
    }

    file.flush()
        .map_err(|err| format!("Failed flushing update file: {err}"))?;
    file.sync_all()
        .map_err(|err| format!("Failed syncing update file: {err}"))?;
    drop(file);

    if downloaded == 0 {
        return Err("Downloaded update binary is empty".to_string());
    }

    if magic_filled < 2 || &magic != b"MZ" {
        return Err(
            "Downloaded file is not a valid Windows executable (missing MZ header)".to_string(),
        );
    }

    Ok((hex_encode_lower(&hasher.finalize()), downloaded))
}

fn download_checksums(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    let response = agent
        .get(url)
        .set("User-Agent", &user_agent())
        .call()
        .map_err(|err| format!("Failed to download {CHECKSUMS_NAME}: {err}"))?;

    response
        .into_string()
        .map_err(|err| format!("Failed to read {CHECKSUMS_NAME}: {err}"))
}

/// Performs Windows-safe atomic self-replacement:
/// 1. Removes any leftover `old_exe`.
/// 2. Renames running `current_exe` -> `old_exe`.
/// 3. Renames `new_exe` -> `current_exe`, rolling back `old_exe` -> `current_exe` on failure.
fn replace_binary(current_exe: &Path, new_exe: &Path, old_exe: &Path) -> Result<(), String> {
    match fs::remove_file(old_exe) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(format!(
                "Failed to remove previous backup '{}': {err}",
                old_exe.display()
            ));
        }
    }

    fs::rename(current_exe, old_exe).map_err(|err| {
        format!(
            "Failed to move running binary '{}' to '{}': {err}",
            current_exe.display(),
            old_exe.display()
        )
    })?;

    if let Err(err) = fs::rename(new_exe, current_exe) {
        let rollback_res = fs::rename(old_exe, current_exe);
        let rollback_note = match rollback_res {
            Ok(()) => "rolled back to previous version cleanly".to_string(),
            Err(rb_err) => format!("rollback also failed: {rb_err}"),
        };
        return Err(format!(
            "Failed to activate new binary '{}' ({rollback_note}): {err}",
            new_exe.display()
        ));
    }

    Ok(())
}

/// Downloads the release binary, verifies its SHA-256 digest when `SHA256SUMS.txt`
/// is published, atomically replaces the running executable, and spawns the new
/// executable so the caller can exit cleanly.
pub fn download_and_apply_update(
    info: &UpdateInfo,
    on_progress: impl Fn(u64, u64),
) -> Result<(), String> {
    let current_exe = std::env::current_exe()
        .map_err(|err| format!("Could not determine current executable path: {err}"))?;
    let new_exe = new_binary_path(&current_exe);
    let old_exe = old_binary_path(&current_exe);

    let _ = fs::remove_file(&new_exe);

    let agent = build_http_agent(DOWNLOAD_TIMEOUT);
    let response = agent
        .get(&info.download_url)
        .set("User-Agent", &user_agent())
        .call()
        .map_err(|err| format!("Failed to start update download: {err}"))?;

    let content_length = response
        .header("Content-Length")
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&len| len > 0)
        .unwrap_or(info.asset_size);

    let download_result = stream_to_file_and_hash(
        response.into_reader(),
        &new_exe,
        content_length,
        &on_progress,
    );

    let (actual_hash, _bytes) = match download_result {
        Ok(res) => res,
        Err(err) => {
            let _ = fs::remove_file(&new_exe);
            return Err(err);
        }
    };

    if let Some(ref checksums_url) = info.checksums_url {
        let checksum_agent = build_http_agent(API_TIMEOUT);
        let checksums_text = match download_checksums(&checksum_agent, checksums_url) {
            Ok(text) => text,
            Err(err) => {
                let _ = fs::remove_file(&new_exe);
                return Err(err);
            }
        };

        let expected_hash = parse_sha256sums(&checksums_text, ASSET_NAME).or_else(|| {
            info.download_url
                .rsplit('/')
                .next()
                .and_then(|name| parse_sha256sums(&checksums_text, name))
        });

        let Some(expected_hash) = expected_hash else {
            let _ = fs::remove_file(&new_exe);
            return Err(format!(
                "Checksum entry for '{ASSET_NAME}' was not found in {CHECKSUMS_NAME}"
            ));
        };

        if let Err(err) = verify_sha256_hex(&actual_hash, &expected_hash) {
            let _ = fs::remove_file(&new_exe);
            return Err(err);
        }
    }

    if let Err(err) = replace_binary(&current_exe, &new_exe, &old_exe) {
        let _ = fs::remove_file(&new_exe);
        return Err(err);
    }

    let mut cmd = Command::new(&current_exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    if let Err(err) = cmd.spawn() {
        return Err(format!(
            "Update installed, but failed to relaunch '{}': {err}",
            current_exe.display()
        ));
    }

    Ok(())
}

/// Removes any leftover `<current_exe>.old` backup left behind by a previous self-update.
///
/// Safe to call unconditionally on application startup; errors (such as missing file
/// or a brief lock while the previous process finishes exiting) are ignored.
pub fn cleanup_old_binary() {
    if let Ok(current_exe) = std::env::current_exe() {
        let old_exe = old_binary_path(&current_exe);
        let _ = fs::remove_file(old_exe);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn semver_comparison_handles_v_prefix_and_ordering() {
        assert!(is_newer_version("0.1.0", "0.1.1").unwrap());
        assert!(is_newer_version("0.1.0", "v0.2.0").unwrap());
        assert!(is_newer_version("v0.9.5", "V1.0.0").unwrap());
        assert!(!is_newer_version("0.2.0", "v0.2.0").unwrap());
        assert!(!is_newer_version("1.2.0", "v1.1.9").unwrap());
        assert!(is_newer_version("0.1.0", "not-a-version").is_err());
    }

    #[test]
    fn parse_release_json_returns_update_info_when_newer() {
        let json = r###"{
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/DevHINE/boughbyte/releases/tag/v0.2.0",
            "body": "## Changes\n- Faster MFT scan\n",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "boughbyte-windows-x86_64.exe",
                    "browser_download_url": "https://github.com/DevHINE/boughbyte/releases/download/v0.2.0/boughbyte-windows-x86_64.exe",
                    "size": 4567890
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/DevHINE/boughbyte/releases/download/v0.2.0/SHA256SUMS.txt",
                    "size": 192
                }
            ]
        }"###;

        let info = parse_release_json(json, "0.1.0")
            .unwrap()
            .expect("expected available update");

        assert_eq!(info.current_version, "0.1.0");
        assert_eq!(info.latest_version, "0.2.0");
        assert_eq!(info.tag_name, "v0.2.0");
        assert_eq!(
            info.release_url,
            "https://github.com/DevHINE/boughbyte/releases/tag/v0.2.0"
        );
        assert_eq!(info.release_notes, "## Changes\n- Faster MFT scan");
        assert_eq!(info.asset_size, 4_567_890);
        assert!(info.checksums_url.is_some());
    }

    #[test]
    fn parse_release_json_ignores_same_older_draft_prerelease_and_missing_asset() {
        let same_ver = r#"{
            "tag_name": "v0.1.0",
            "html_url": "https://example.com",
            "draft": false,
            "prerelease": false,
            "assets": [
                { "name": "boughbyte-windows-x86_64.exe", "browser_download_url": "https://example.com/a.exe", "size": 100 }
            ]
        }"#;
        assert!(parse_release_json(same_ver, "0.1.0").unwrap().is_none());
        assert!(parse_release_json(same_ver, "0.2.0").unwrap().is_none());

        let draft = r#"{
            "tag_name": "v0.3.0",
            "html_url": "https://example.com",
            "draft": true,
            "prerelease": false,
            "assets": [
                { "name": "boughbyte-windows-x86_64.exe", "browser_download_url": "https://example.com/a.exe", "size": 100 }
            ]
        }"#;
        assert!(parse_release_json(draft, "0.1.0").unwrap().is_none());

        let prerelease = r#"{
            "tag_name": "v0.3.0-rc.1",
            "html_url": "https://example.com",
            "draft": false,
            "prerelease": true,
            "assets": [
                { "name": "boughbyte-windows-x86_64.exe", "browser_download_url": "https://example.com/a.exe", "size": 100 }
            ]
        }"#;
        assert!(parse_release_json(prerelease, "0.1.0").unwrap().is_none());

        let missing_exe = r#"{
            "tag_name": "v0.3.0",
            "html_url": "https://example.com",
            "draft": false,
            "prerelease": false,
            "assets": [
                { "name": "SHA256SUMS.txt", "browser_download_url": "https://example.com/s.txt", "size": 100 }
            ]
        }"#;
        assert!(parse_release_json(missing_exe, "0.1.0").unwrap().is_none());

        assert!(parse_release_json("{not json", "0.1.0").is_err());
    }

    #[test]
    fn parse_sha256sums_handles_standard_and_binary_formats() {
        let exe_hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let zip_hash = "ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789";

        let content = format!(
            "\u{feff}# BoughByte checksums\r\n{exe_hash}  boughbyte-windows-x86_64.exe\r\n{zip_hash} *./boughbyte-windows-x86_64.zip\r\nshort  bad.exe\r\n"
        );

        assert_eq!(
            parse_sha256sums(&content, ASSET_NAME).as_deref(),
            Some(exe_hash)
        );
        assert_eq!(
            parse_sha256sums(&content, "boughbyte-windows-x86_64.zip").as_deref(),
            Some(zip_hash.to_ascii_lowercase().as_str())
        );
        assert_eq!(parse_sha256sums(&content, "bad.exe"), None);
        assert_eq!(parse_sha256sums(&content, "missing.exe"), None);
    }

    #[test]
    fn stream_hash_and_verification_detects_match_and_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("boughbyte.exe.new");
        let payload = b"MZ\x90\x00fake-pe-payload-for-sha256-test";

        let progress_calls = std::cell::Cell::new(0usize);
        let (streamed_hash, size) = stream_to_file_and_hash(
            Cursor::new(payload),
            &dest,
            payload.len() as u64,
            &|_done, _total| {
                progress_calls.set(progress_calls.get() + 1);
            },
        )
        .unwrap();

        assert_eq!(size, payload.len() as u64);
        assert!(progress_calls.get() >= 2);

        let disk_hash = compute_file_sha256(&dest).unwrap();
        assert_eq!(streamed_hash, disk_hash);
        assert!(verify_sha256_hex(&streamed_hash, &disk_hash.to_ascii_uppercase()).is_ok());

        let wrong_hash = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
        assert!(verify_sha256_hex(&streamed_hash, wrong_hash).is_err());
    }

    #[test]
    fn stream_rejects_non_pe_payload() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("boughbyte.exe.new");
        let html = b"<html><body>404 Not Found</body></html>";

        let res = stream_to_file_and_hash(Cursor::new(html), &dest, html.len() as u64, &|_, _| {});
        assert!(res.is_err());
    }

    #[test]
    fn replace_binary_swaps_and_rolls_back_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("boughbyte.exe");
        let new_exe = new_binary_path(&current);
        let old_exe = old_binary_path(&current);

        fs::write(&current, b"MZ-v1").unwrap();
        fs::write(&new_exe, b"MZ-v2").unwrap();
        fs::write(&old_exe, b"MZ-v0").unwrap();

        replace_binary(&current, &new_exe, &old_exe).unwrap();

        assert_eq!(fs::read(&current).unwrap(), b"MZ-v2");
        assert_eq!(fs::read(&old_exe).unwrap(), b"MZ-v1");
        assert!(!new_exe.exists());

        // Now simulate a failed swap (missing new_exe): current must be rolled back intact.
        let missing_new = dir.path().join("does-not-exist.new");
        let err = replace_binary(&current, &missing_new, &old_exe);
        assert!(err.is_err());
        assert_eq!(fs::read(&current).unwrap(), b"MZ-v2");
    }
}
