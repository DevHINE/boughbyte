//! Instant compact binary scan cache and NTFS USN Change Journal incremental delta engine.
//!
//! - Stores `ScanTree` snapshots in `%LOCALAPPDATA%\BoughByte\cache\<key>.bbcache` using a compact
//!   custom binary format (`BBCH` v1, LEB128/zigzag varints, ~30 bytes/node, <50ms load for 500k nodes)
//!   with atomic temp-file writes and automatic cache-size budgeting.
//! - Uses Windows NTFS USN Change Journal (`FSCTL_QUERY_USN_JOURNAL` / `FSCTL_READ_USN_JOURNAL`) +
//!   `OpenFileById` / `GetFinalPathNameByHandleW` to detect exact changed directories since the last
//!   scan in milliseconds and incrementally patch `ScanTree` in place.

use crate::model::{
    DriveInfo, FILE_ATTR_COMPRESSED, FILE_ATTR_DIRECTORY, FILE_ATTR_OFFLINE,
    FILE_ATTR_RECALL_ON_DATA_ACCESS, FILE_ATTR_RECALL_ON_OPEN, FILE_ATTR_REPARSE_POINT,
    FILE_ATTR_SPARSE, FsNode, NodeId, ScanAnalytics, ScanEngineKind, ScanProgress, ScanStats,
    ScanTree, SortColumn, SortDir, round_up_to_cluster,
};
use crate::scanner;
use crate::scanner::shell::query_volume_info;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

/// Fixed cache key used for the unified `This PC (All Disks)` virtual root scan.
pub const ALL_DISKS_CACHE_KEY: &str = "all_disks";

/// Default maximum total on-disk cache size (512 MiB) enforced after every cache write.
pub const DEFAULT_MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;

const CACHE_MAGIC: [u8; 4] = *b"BBCH";
const CACHE_VERSION: u32 = 1;
const CACHE_EXT: &str = "bbcache";
const IO_BUF_CAPACITY: usize = 256 * 1024;

const MAX_CHECKPOINTS: usize = 256;
const MAX_VIRTUAL_MOUNTS: usize = 1024;
const MAX_CACHE_NODES: usize = 50_000_000;
const MAX_STRING_BYTES: usize = 65_536;
const MAX_NODE_PREALLOC: usize = 1_000_000;

const FLAG_IS_DIR: u8 = 0x01;
const FLAG_IS_REPARSE: u8 = 0x02;
const FLAG_IS_CLOUD_OFFLINE: u8 = 0x04;
const FLAG_IS_COMPRESSED: u8 = 0x08;

/// Saved NTFS USN Change Journal cursor for a single local NTFS volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsnCheckpoint {
    /// Uppercase ASCII drive letter (e.g. `b'C'`).
    pub volume_letter: u8,
    /// NTFS `UsnJournalID` (changes if journal is deleted and recreated).
    pub journal_id: u64,
    /// NTFS `NextUsn` cursor captured when the scan completed.
    pub next_usn: i64,
}

/// A deserialized cached scan tree along with its save timestamp and USN checkpoints.
#[derive(Debug, Clone)]
pub struct CachedScan {
    pub tree: ScanTree,
    pub saved_at_unix: i64,
    pub checkpoints: Vec<UsnCheckpoint>,
}

/// Result of reading NTFS USN Change Journal records since a saved [`UsnCheckpoint`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsnDeltaOutcome {
    /// Zero filesystem modifications occurred on the volume since the checkpoint.
    UpToDate { checkpoint: UsnCheckpoint },
    /// A bounded set of parent directories changed and can be patched incrementally.
    ChangedDirs {
        dirs: Vec<PathBuf>,
        checkpoint: UsnCheckpoint,
    },
    /// Journal was reset/truncated, unreadable, or too many records changed; run a full scan.
    NeedsFullRescan,
}

/// Result of syncing a cached `ScanTree` against live NTFS USN journals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncOutcome {
    /// Volume USN cursor did not advance at all (0 changes across the entire drive).
    InstantUpToDate { elapsed_ms: u64 },
    /// Changed directories were incrementally patched into the cached tree in place.
    DeltaPatched {
        changed_dirs: usize,
        elapsed_ms: u64,
    },
    /// Cache could not be incrementally synced; caller should perform a full live scan.
    FullRescan,
}

/// Returns the BoughByte cache directory (`%LOCALAPPDATA%\BoughByte\cache` on Windows).
pub fn cache_dir() -> Option<PathBuf> {
    dirs::cache_dir()
        .or_else(dirs::data_local_dir)
        .map(|base| base.join("BoughByte").join("cache"))
}

/// Computes a deterministic 16-hex-char cache key for a normalized filesystem path.
pub fn cache_key_for_path(path: &Path) -> String {
    let normalized = normalize_path_key(path);
    let digest = Sha256::digest(normalized.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Returns the full `.bbcache` file path for `target_key` inside [`cache_dir`].
pub fn cache_file_path(target_key: &str) -> Option<PathBuf> {
    let clean = sanitize_cache_key(target_key)?;
    Some(cache_dir()?.join(format!("{clean}.{CACHE_EXT}")))
}

/// Loads a cached scan by key from `%LOCALAPPDATA%\BoughByte\cache\<target_key>.bbcache`.
/// Returns `None` cleanly if missing, incompatible, truncated, or corrupted.
pub fn load_cached_scan(target_key: &str) -> Option<CachedScan> {
    let path = cache_file_path(target_key)?;
    load_cached_scan_from_path(&path)
}

/// Ultra-fast UI cache loader: skips unused `compute_analytics` and redundant full sort
/// (since `.bbcache` preserves the already-sorted children order), cutting load time by 2x-3x!
pub fn load_cached_scan_fast(target_key: &str) -> Option<CachedScan> {
    let path = cache_file_path(target_key)?;
    let file = File::open(path).ok()?;
    let mut reader = BufReader::with_capacity(IO_BUF_CAPACITY, file);
    read_cached_scan_ex(&mut reader, false).ok()
}

/// Atomically saves a scan tree and its USN checkpoints to `%LOCALAPPDATA%\BoughByte\cache\<target_key>.bbcache`,
/// enforcing the default cache disk-space budget afterwards.
pub fn save_cached_scan(
    target_key: &str,
    tree: &ScanTree,
    checkpoints: &[UsnCheckpoint],
) -> Result<(), String> {
    let path = cache_file_path(target_key)
        .ok_or_else(|| "Unable to resolve BoughByte cache directory or key".to_string())?;
    save_cached_scan_to_path(&path, tree, checkpoints)?;
    if let Some(dir) = path.parent() {
        let _ = enforce_cache_budget_in_dir(dir, DEFAULT_MAX_CACHE_BYTES, Some(&path));
    }
    Ok(())
}

/// Removes all `.bbcache` and `.bbcache.tmp` files in the cache directory.
/// Returns the number of deleted files.
pub fn clear_all_cache() -> Result<usize, String> {
    let Some(dir) = cache_dir() else {
        return Ok(0);
    };
    clear_cache_in_dir(&dir)
}

/// Returns the total size in bytes of all `.bbcache` files currently in the cache directory.
pub fn cache_total_bytes() -> u64 {
    let Some(dir) = cache_dir() else {
        return 0;
    };
    cache_total_bytes_in_dir(&dir)
}

/// Evicts oldest `.bbcache` files until total cache size is at or below `max_bytes`.
/// Returns the number of evicted files.
pub fn enforce_cache_budget(max_bytes: u64) -> Result<usize, String> {
    let Some(dir) = cache_dir() else {
        return Ok(0);
    };
    enforce_cache_budget_in_dir(&dir, max_bytes, None)
}

/// Loads a compact binary cache from an explicit file path.
/// Returns `None` cleanly on any I/O error, magic/version mismatch, or corruption (never panics).
pub fn load_cached_scan_from_path(path: &Path) -> Option<CachedScan> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::with_capacity(IO_BUF_CAPACITY, file);
    read_cached_scan(&mut reader).ok()
}

/// Atomically writes a compact binary cache to `path` via `<path>.tmp`, flush, and rename.
pub fn save_cached_scan_to_path(
    path: &Path,
    tree: &ScanTree,
    checkpoints: &[UsnCheckpoint],
) -> Result<(), String> {
    if tree.nodes.is_empty() || tree.root >= tree.nodes.len() {
        return Err("Cannot cache an empty or invalid ScanTree".to_string());
    }
    if tree.nodes.len() >= u32::MAX as usize {
        return Err("ScanTree exceeds maximum binary cache node limit".to_string());
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create cache directory {}: {e}", parent.display()))?;
    }

    let tmp_path = temp_path_for(path);
    let write_res = (|| -> io::Result<()> {
        let file = File::create(&tmp_path)?;
        let mut writer = BufWriter::with_capacity(IO_BUF_CAPACITY, file);
        let saved_at_unix = Utc::now().timestamp();
        write_cached_scan(&mut writer, tree, checkpoints, saved_at_unix)?;
        writer.flush()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed writing cache temp file {}: {err}",
            tmp_path.display()
        ));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed atomically replacing cache file {}: {err}",
            path.display()
        ));
    }

    Ok(())
}

// ============================================================================
// Compact Binary Format (BBCH v1)
// ============================================================================

fn write_cached_scan<W: Write>(
    w: &mut W,
    tree: &ScanTree,
    checkpoints: &[UsnCheckpoint],
    saved_at_unix: i64,
) -> io::Result<()> {
    // Build compact reachable index map so detached tombstones are never written to disk.
    let mut reachable: Vec<NodeId> = Vec::with_capacity(tree.nodes.len());
    let mut old_to_new: Vec<u32> = vec![u32::MAX; tree.nodes.len()];
    let mut stack: Vec<NodeId> = Vec::with_capacity(1024);
    stack.push(tree.root);
    old_to_new[tree.root] = 0;
    reachable.push(tree.root);

    while let Some(old_id) = stack.pop() {
        if let Some(node) = tree.nodes.get(old_id) {
            for &child in &node.children {
                if child < tree.nodes.len() && old_to_new[child] == u32::MAX {
                    let new_id = reachable.len() as u32;
                    old_to_new[child] = new_id;
                    reachable.push(child);
                    stack.push(child);
                }
            }
        }
    }

    // Header
    w.write_all(&CACHE_MAGIC)?;
    w.write_all(&CACHE_VERSION.to_le_bytes())?;
    w.write_all(&saved_at_unix.to_le_bytes())?;

    // Checkpoints
    write_varint_u64(w, checkpoints.len() as u64)?;
    for cp in checkpoints {
        w.write_all(&[cp.volume_letter])?;
        w.write_all(&cp.journal_id.to_le_bytes())?;
        w.write_all(&cp.next_usn.to_le_bytes())?;
    }

    // Tree metadata
    write_str(w, &tree.root_path.to_string_lossy())?;
    write_varint_u64(w, old_to_new[tree.root] as u64)?;
    w.write_all(&[u8::from(tree.is_virtual_root)])?;

    let valid_mounts: Vec<(u32, &PathBuf)> = tree
        .virtual_mount_paths
        .iter()
        .filter_map(|(mid, p)| {
            let new_mid = *old_to_new.get(*mid)?;
            (new_mid != u32::MAX).then_some((new_mid, p))
        })
        .collect();
    write_varint_u64(w, valid_mounts.len() as u64)?;
    for (new_mid, mount_path) in valid_mounts {
        write_varint_u64(w, new_mid as u64)?;
        write_str(w, &mount_path.to_string_lossy())?;
    }

    // ScanStats (all fields)
    let st = &tree.stats;
    write_varint_u64(w, st.elapsed_ms)?;
    let engine_tag: u8 = match st.engine {
        ScanEngineKind::NtfsMft => 0,
        ScanEngineKind::ParallelWin32 => 1,
    };
    w.write_all(&[engine_tag])?;
    write_varint_u64(w, st.cluster_size)?;
    write_str(w, &st.fs_name)?;
    write_varint_u64(w, st.drive_total_bytes)?;
    write_varint_u64(w, st.drive_free_bytes)?;
    write_varint_u64(w, st.error_count)?;
    write_str(w, &st.root_path.to_string_lossy())?;
    w.write_all(&[u8::from(st.is_partial)])?;

    // Nodes array
    write_varint_u64(w, reachable.len() as u64)?;
    for &old_id in &reachable {
        let node = &tree.nodes[old_id];
        let mut flags = 0u8;
        if node.is_dir {
            flags |= FLAG_IS_DIR;
        }
        if node.is_reparse {
            flags |= FLAG_IS_REPARSE;
        }
        if node.is_cloud_offline {
            flags |= FLAG_IS_CLOUD_OFFLINE;
        }
        if node.is_compressed {
            flags |= FLAG_IS_COMPRESSED;
        }
        w.write_all(&[flags])?;

        let parent_u32 = if old_id == tree.root {
            u32::MAX
        } else {
            node.parent
                .and_then(|p| old_to_new.get(p).copied())
                .unwrap_or(u32::MAX)
        };
        w.write_all(&parent_u32.to_le_bytes())?;
        w.write_all(&node.attributes.to_le_bytes())?;

        write_varint_u64(w, node.size)?;
        write_varint_u64(w, node.allocated)?;
        write_varint_u64(w, node.file_count)?;
        write_varint_u64(w, node.folder_count)?;
        write_zigzag_i64(w, node.modified)?;
        write_str(w, &node.name)?;
    }

    Ok(())
}

fn read_cached_scan<R: Read>(r: &mut R) -> io::Result<CachedScan> {
    read_cached_scan_ex(r, true)
}

fn read_cached_scan_ex<R: Read>(r: &mut R, with_analytics: bool) -> io::Result<CachedScan> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)?;
    if magic != CACHE_MAGIC {
        return Err(invalid_data("Invalid cache magic"));
    }

    let version = read_u32_le(r)?;
    if version != CACHE_VERSION {
        return Err(invalid_data("Unsupported cache version"));
    }

    let saved_at_unix = read_i64_le(r)?;

    // Checkpoints
    let cp_len = read_varint_usize(r)?;
    if cp_len > MAX_CHECKPOINTS {
        return Err(invalid_data("Too many checkpoints"));
    }
    let mut checkpoints = Vec::with_capacity(cp_len);
    for _ in 0..cp_len {
        let volume_letter = read_u8(r)?;
        let journal_id = read_u64_le(r)?;
        let next_usn = read_i64_le(r)?;
        checkpoints.push(UsnCheckpoint {
            volume_letter,
            journal_id,
            next_usn,
        });
    }

    // Tree metadata
    let root_path = PathBuf::from(read_str(r)?);
    let root = read_varint_usize(r)?;
    let is_virtual_root = read_bool(r)?;

    let mount_len = read_varint_usize(r)?;
    if mount_len > MAX_VIRTUAL_MOUNTS {
        return Err(invalid_data("Too many virtual mount paths"));
    }
    let mut virtual_mount_paths = Vec::with_capacity(mount_len);
    for _ in 0..mount_len {
        let mid = read_varint_usize(r)?;
        let mpath = PathBuf::from(read_str(r)?);
        virtual_mount_paths.push((mid, mpath));
    }

    // ScanStats
    let elapsed_ms = read_varint_u64(r)?;
    let engine = match read_u8(r)? {
        0 => ScanEngineKind::NtfsMft,
        1 => ScanEngineKind::ParallelWin32,
        _ => return Err(invalid_data("Unknown ScanEngineKind")),
    };
    let cluster_size = read_varint_u64(r)?;
    let fs_name = read_str(r)?;
    let drive_total_bytes = read_varint_u64(r)?;
    let drive_free_bytes = read_varint_u64(r)?;
    let error_count = read_varint_u64(r)?;
    let stats_root_path = PathBuf::from(read_str(r)?);
    let is_partial = read_bool(r)?;

    let stats = ScanStats {
        elapsed_ms,
        engine,
        cluster_size,
        fs_name,
        drive_total_bytes,
        drive_free_bytes,
        error_count,
        root_path: stats_root_path,
        is_partial,
    };

    // Nodes array
    let node_count = read_varint_usize(r)?;
    if node_count == 0 || node_count > MAX_CACHE_NODES || root >= node_count {
        return Err(invalid_data("Invalid node count or root index"));
    }

    for &(mid, _) in &virtual_mount_paths {
        if mid >= node_count {
            return Err(invalid_data("Virtual mount NodeId out of bounds"));
        }
    }

    let mut nodes: Vec<FsNode> = Vec::with_capacity(node_count.min(MAX_NODE_PREALLOC));
    for id in 0..node_count {
        let flags = read_u8(r)?;
        let parent_raw = read_u32_le(r)?;
        let parent = if parent_raw == u32::MAX {
            None
        } else {
            let p = parent_raw as usize;
            if p >= node_count || p == id {
                return Err(invalid_data("Invalid parent NodeId"));
            }
            Some(p)
        };
        let attributes = read_u32_le(r)?;
        let size = read_varint_u64(r)?;
        let allocated = read_varint_u64(r)?;
        let file_count = read_varint_u64(r)?;
        let folder_count = read_varint_u64(r)?;
        let modified = read_zigzag_i64(r)?;
        let name = read_str(r)?;

        nodes.push(FsNode {
            id,
            parent,
            name,
            is_dir: (flags & FLAG_IS_DIR) != 0,
            size,
            allocated,
            file_count,
            folder_count,
            modified,
            attributes,
            is_reparse: (flags & FLAG_IS_REPARSE) != 0,
            is_cloud_offline: (flags & FLAG_IS_CLOUD_OFFLINE) != 0,
            is_compressed: (flags & FLAG_IS_COMPRESSED) != 0,
            children: Vec::new(),
        });
    }

    // Reject trailing garbage bytes.
    let mut trailing = [0u8; 1];
    if r.read(&mut trailing)? != 0 {
        return Err(invalid_data("Unexpected trailing bytes in cache file"));
    }

    if nodes[root].parent.is_some() {
        return Err(invalid_data("Root node must not have a parent"));
    }

    // Reconstruct children lists in one O(N) pass from parent links.
    for id in 0..node_count {
        if let Some(p) = nodes[id].parent {
            nodes[p].children.push(id);
        }
    }

    // Verify graph is acyclic and every node is reachable from root.
    let mut visited = vec![false; node_count];
    let mut stack = Vec::with_capacity(1024);
    visited[root] = true;
    stack.push(root);
    let mut visited_count = 0usize;
    while let Some(cur) = stack.pop() {
        visited_count += 1;
        for &cid in &nodes[cur].children {
            if visited[cid] {
                return Err(invalid_data("Cycle detected in cached tree"));
            }
            visited[cid] = true;
            stack.push(cid);
        }
    }
    if visited_count != node_count {
        return Err(invalid_data("Disconnected nodes detected in cached tree"));
    }

    let mut tree = ScanTree {
        nodes,
        root,
        root_path,
        stats,
        analytics: ScanAnalytics::default(),
        is_virtual_root,
        virtual_mount_paths,
    };

    if with_analytics {
        tree.sort_children(SortColumn::Allocated, SortDir::Desc);
        tree.analytics = scanner::compute_analytics(&tree);
    }

    Ok(CachedScan {
        tree,
        saved_at_unix,
        checkpoints,
    })
}

#[inline]
fn invalid_data(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

#[inline]
fn write_varint_u64<W: Write>(w: &mut W, mut v: u64) -> io::Result<()> {
    let mut buf = [0u8; 10];
    let mut idx = 0usize;
    while v >= 0x80 {
        buf[idx] = (v as u8) | 0x80;
        v >>= 7;
        idx += 1;
    }
    buf[idx] = v as u8;
    w.write_all(&buf[..=idx])
}

#[inline]
fn read_varint_u64<R: Read>(r: &mut R) -> io::Result<u64> {
    let mut result = 0u64;
    let mut shift = 0u32;
    let mut byte = [0u8; 1];
    loop {
        r.read_exact(&mut byte)?;
        let b = byte[0];
        if shift == 63 && b > 1 {
            return Err(invalid_data("Varint overflow"));
        }
        result |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift > 63 {
            return Err(invalid_data("Varint too long"));
        }
    }
}

#[inline]
fn read_varint_usize<R: Read>(r: &mut R) -> io::Result<usize> {
    let v = read_varint_u64(r)?;
    usize::try_from(v).map_err(|_| invalid_data("Varint exceeds usize"))
}

#[inline]
fn write_zigzag_i64<W: Write>(w: &mut W, v: i64) -> io::Result<()> {
    let encoded = ((v << 1) ^ (v >> 63)) as u64;
    write_varint_u64(w, encoded)
}

#[inline]
fn read_zigzag_i64<R: Read>(r: &mut R) -> io::Result<i64> {
    let encoded = read_varint_u64(r)?;
    Ok(((encoded >> 1) as i64) ^ (-((encoded & 1) as i64)))
}

#[inline]
fn write_str<W: Write>(w: &mut W, s: &str) -> io::Result<()> {
    let bytes = s.as_bytes();
    write_varint_u64(w, bytes.len() as u64)?;
    w.write_all(bytes)
}

#[inline]
fn read_str<R: Read>(r: &mut R) -> io::Result<String> {
    let len = read_varint_usize(r)?;
    if len > MAX_STRING_BYTES {
        return Err(invalid_data("String exceeds maximum allowed length"));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    String::from_utf8(buf).map_err(|_| invalid_data("Invalid UTF-8 string in cache"))
}

#[inline]
fn read_u8<R: Read>(r: &mut R) -> io::Result<u8> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    Ok(b[0])
}

#[inline]
fn read_bool<R: Read>(r: &mut R) -> io::Result<bool> {
    match read_u8(r)? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(invalid_data("Invalid boolean tag")),
    }
}

#[inline]
fn read_u32_le<R: Read>(r: &mut R) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

#[inline]
fn read_u64_le<R: Read>(r: &mut R) -> io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

#[inline]
fn read_i64_le<R: Read>(r: &mut R) -> io::Result<i64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(i64::from_le_bytes(b))
}

// ============================================================================
// Cache Directory Management & Budget Helpers
// ============================================================================

fn sanitize_cache_key(key: &str) -> Option<String> {
    let trimmed = key.trim();
    if trimmed.is_empty()
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn temp_path_for(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".tmp");
    PathBuf::from(os)
}

fn is_cache_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(CACHE_EXT))
}

fn is_cache_temp_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().ends_with(".bbcache.tmp"))
}

fn clear_cache_in_dir(dir: &Path) -> Result<usize, String> {
    if !dir.exists() {
        return Ok(0);
    }
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("Failed reading cache directory {}: {e}", dir.display()))?;
    let mut deleted = 0usize;
    for entry in entries.flatten() {
        let p = entry.path();
        if (is_cache_file(&p) || is_cache_temp_file(&p)) && fs::remove_file(&p).is_ok() {
            deleted += 1;
        }
    }
    Ok(deleted)
}

fn cache_total_bytes_in_dir(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if is_cache_file(&p)
            && let Ok(meta) = entry.metadata()
            && meta.is_file()
        {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

fn enforce_cache_budget_in_dir(
    dir: &Path,
    max_bytes: u64,
    protect_file: Option<&Path>,
) -> Result<usize, String> {
    if !dir.exists() {
        return Ok(0);
    }
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("Failed reading cache directory {}: {e}", dir.display()))?;

    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total_bytes = 0u64;

    for entry in entries.flatten() {
        let p = entry.path();
        if !is_cache_file(&p) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let size = meta.len();
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        total_bytes = total_bytes.saturating_add(size);
        files.push((p, size, mtime));
    }

    if total_bytes <= max_bytes {
        return Ok(0);
    }

    // Evict oldest modified files first.
    files.sort_unstable_by_key(|(_, _, mtime)| *mtime);

    let protect_norm = protect_file.map(normalize_path_key);
    let mut evicted = 0usize;

    for (path, size, _) in files {
        if total_bytes <= max_bytes {
            break;
        }
        if protect_norm
            .as_deref()
            .is_some_and(|prot| prot == normalize_path_key(&path))
        {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            total_bytes = total_bytes.saturating_sub(size);
            evicted += 1;
        }
    }

    Ok(evicted)
}

// ============================================================================
// NTFS USN Change Journal Delta Engine
// ============================================================================

/// Extracts the uppercase ASCII drive letter ONLY when `path` is a local drive root
/// (e.g. `C:\`, `C:`, `\\?\C:\`). Returns `None` for subfolders or UNC paths.
fn extract_drive_root_letter(path: &Path) -> Option<u8> {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim().trim_matches('"').trim();
    let without_verbatim = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    let bytes = without_verbatim.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Some(bytes[0].to_ascii_uppercase());
    }
    if bytes.len() == 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return Some(bytes[0].to_ascii_uppercase());
    }
    None
}

/// Queries the current NTFS USN Change Journal checkpoint for a local NTFS drive root (e.g. `C:\`).
/// Returns `None` cleanly if `path` is not a local drive root, not NTFS, non-admin, or journal is inactive.
pub fn query_drive_checkpoint(path: &Path) -> Option<UsnCheckpoint> {
    let letter = extract_drive_root_letter(path)?;
    #[cfg(windows)]
    {
        win_usn::query_volume_usn_checkpoint(letter)
    }
    #[cfg(not(windows))]
    {
        let _ = letter;
        None
    }
}

/// Queries USN checkpoints for every drive in `drives`, returning all drives that have an active
/// accessible NTFS USN journal.
pub fn query_all_drives_checkpoints(drives: &[DriveInfo]) -> Vec<UsnCheckpoint> {
    drives
        .iter()
        .filter_map(|d| query_drive_checkpoint(&d.path))
        .collect()
}

/// Reads the NTFS USN Change Journal delta since `checkpoint` and resolves unique changed parent
/// directories into Win32 paths.
pub fn read_usn_delta(checkpoint: &UsnCheckpoint) -> UsnDeltaOutcome {
    #[cfg(windows)]
    {
        win_usn::read_volume_usn_delta(checkpoint)
    }
    #[cfg(not(windows))]
    {
        let _ = checkpoint;
        UsnDeltaOutcome::NeedsFullRescan
    }
}

#[cfg(windows)]
mod win_usn {
    use super::{UsnCheckpoint, UsnDeltaOutcome, normalize_path_key};
    use std::collections::HashSet;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER,
        ERROR_PATH_NOT_FOUND, GENERIC_READ, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdType,
        GetFinalPathNameByHandleW, OPEN_EXISTING, OpenFileById, VOLUME_NAME_DOS,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::core::PCWSTR;

    const FSCTL_QUERY_USN_JOURNAL: u32 = 0x0009_00F4;
    const FSCTL_READ_USN_JOURNAL: u32 = 0x0009_00BB;

    const USN_READ_BUFFER_BYTES: usize = 512 * 1024;
    const MAX_CHANGED_DIRS: usize = 6_000;
    const MAX_USN_RECORDS: usize = 250_000;
    const MFT_ROOT_RECORD_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;
    const MFT_ROOT_RECORD_ID: u64 = 5;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct UsnJournalDataV0 {
        usn_journal_id: u64,
        first_usn: i64,
        next_usn: i64,
        lowest_valid_usn: i64,
        max_usn: i64,
        maximum_size: u64,
        allocation_delta: u64,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct ReadUsnJournalDataV0 {
        start_usn: i64,
        reason_mask: u32,
        return_only_on_close: u32,
        timeout: u64,
        bytes_to_wait_for: u64,
        usn_journal_id: u64,
    }

    struct HandleGuard(HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    fn open_volume_handle(volume_letter: u8) -> Option<HandleGuard> {
        let letter = volume_letter.to_ascii_uppercase() as char;
        if !letter.is_ascii_alphabetic() {
            return None;
        }
        let vol_path = format!(r"\\.\{letter}:");
        let vol_wide: Vec<u16> = OsStr::new(&vol_path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let handle = unsafe {
            CreateFileW(
                PCWSTR(vol_wide.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                Default::default(),
                HANDLE::default(),
            )
        }
        .ok()?;

        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        Some(HandleGuard(handle))
    }

    fn query_journal_data(handle: HANDLE) -> Option<UsnJournalDataV0> {
        let mut data = UsnJournalDataV0::default();
        let mut bytes_returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                handle,
                FSCTL_QUERY_USN_JOURNAL,
                None,
                0,
                Some((&mut data as *mut UsnJournalDataV0).cast()),
                std::mem::size_of::<UsnJournalDataV0>() as u32,
                Some(&mut bytes_returned),
                None,
            )
        };
        if ok.is_err() || (bytes_returned as usize) < std::mem::size_of::<UsnJournalDataV0>() {
            return None;
        }
        Some(data)
    }

    pub(super) fn query_volume_usn_checkpoint(volume_letter: u8) -> Option<UsnCheckpoint> {
        let letter = volume_letter.to_ascii_uppercase();
        let vol_guard = open_volume_handle(letter)?;
        let journal = query_journal_data(vol_guard.0)?;
        Some(UsnCheckpoint {
            volume_letter: letter,
            journal_id: journal.usn_journal_id,
            next_usn: journal.next_usn,
        })
    }

    pub(super) fn read_volume_usn_delta(checkpoint: &UsnCheckpoint) -> UsnDeltaOutcome {
        let letter = checkpoint.volume_letter.to_ascii_uppercase();
        let Some(vol_guard) = open_volume_handle(letter) else {
            return UsnDeltaOutcome::NeedsFullRescan;
        };
        let Some(current) = query_journal_data(vol_guard.0) else {
            return UsnDeltaOutcome::NeedsFullRescan;
        };

        if current.usn_journal_id != checkpoint.journal_id
            || checkpoint.next_usn < current.lowest_valid_usn
        {
            return UsnDeltaOutcome::NeedsFullRescan;
        }

        let current_cp = UsnCheckpoint {
            volume_letter: letter,
            journal_id: current.usn_journal_id,
            next_usn: current.next_usn,
        };

        if current.next_usn <= checkpoint.next_usn {
            return UsnDeltaOutcome::UpToDate {
                checkpoint: current_cp,
            };
        }

        let mut buf = vec![0u8; USN_READ_BUFFER_BYTES];
        let mut changed_parent_refs: HashSet<u64> = HashSet::with_capacity(256);
        let mut start_usn = checkpoint.next_usn;
        let mut total_records = 0usize;

        while start_usn < current.next_usn {
            let input = ReadUsnJournalDataV0 {
                start_usn,
                reason_mask: 0xFFFF_FFFF,
                return_only_on_close: 0,
                timeout: 0,
                bytes_to_wait_for: 0,
                usn_journal_id: checkpoint.journal_id,
            };

            let mut bytes_returned = 0u32;
            let res = unsafe {
                DeviceIoControl(
                    vol_guard.0,
                    FSCTL_READ_USN_JOURNAL,
                    Some((&input as *const ReadUsnJournalDataV0).cast()),
                    std::mem::size_of::<ReadUsnJournalDataV0>() as u32,
                    Some(buf.as_mut_ptr().cast()),
                    buf.len() as u32,
                    Some(&mut bytes_returned),
                    None,
                )
            };

            if res.is_err() {
                return UsnDeltaOutcome::NeedsFullRescan;
            }

            let returned = bytes_returned as usize;
            if returned < 8 {
                break;
            }

            let next_usn = i64::from_le_bytes(buf[0..8].try_into().unwrap_or([0; 8]));
            if returned == 8 {
                if next_usn > start_usn {
                    start_usn = next_usn;
                }
                break;
            }

            let mut offset = 8usize;
            while offset + 60 <= returned {
                let record_len =
                    u32::from_le_bytes(buf[offset..offset + 4].try_into().unwrap_or([0; 4]))
                        as usize;
                if record_len < 60 || offset + record_len > returned {
                    break;
                }

                let major_version =
                    u16::from_le_bytes(buf[offset + 4..offset + 6].try_into().unwrap_or([0; 2]));

                if major_version == 2 {
                    let parent_ref = u64::from_le_bytes(
                        buf[offset + 16..offset + 24].try_into().unwrap_or([0; 8]),
                    );
                    total_records += 1;
                    if total_records > MAX_USN_RECORDS {
                        return UsnDeltaOutcome::NeedsFullRescan;
                    }
                    changed_parent_refs.insert(parent_ref);
                    if changed_parent_refs.len() > MAX_CHANGED_DIRS {
                        return UsnDeltaOutcome::NeedsFullRescan;
                    }
                } else if major_version == 3 {
                    // 128-bit file reference numbers (ReFS / V3) — fall back cleanly.
                    return UsnDeltaOutcome::NeedsFullRescan;
                }

                offset += record_len;
            }

            if next_usn <= start_usn {
                break;
            }
            start_usn = next_usn;
        }

        let final_checkpoint = UsnCheckpoint {
            volume_letter: letter,
            journal_id: current.usn_journal_id,
            next_usn: start_usn.max(current.next_usn),
        };

        if changed_parent_refs.is_empty() {
            return UsnDeltaOutcome::UpToDate {
                checkpoint: final_checkpoint,
            };
        }

        let drive_prefix = format!("{}:", letter as char);
        let drive_root = PathBuf::from(format!("{drive_prefix}\\"));
        let mut seen_paths: HashSet<String> = HashSet::with_capacity(changed_parent_refs.len());
        let mut dirs: Vec<PathBuf> = Vec::with_capacity(changed_parent_refs.len());
        let mut path_buf: Vec<u16> = vec![0u16; 512];

        for parent_ref in changed_parent_refs {
            let resolved = if (parent_ref & MFT_ROOT_RECORD_MASK) == MFT_ROOT_RECORD_ID {
                Some(drive_root.clone())
            } else {
                match resolve_file_id_to_path(vol_guard.0, parent_ref, &mut path_buf) {
                    ResolveIdResult::Found(p) => Some(p),
                    ResolveIdResult::DeletedOrInaccessible => {
                        // A deleted directory's own deletion USN record placed its surviving
                        // parent directory into `changed_parent_refs`, which will prune it.
                        None
                    }
                    ResolveIdResult::FatalError => return UsnDeltaOutcome::NeedsFullRescan,
                }
            };

            if let Some(path) = resolved {
                let norm = normalize_path_key(&path);
                if norm.starts_with(&drive_prefix.to_ascii_lowercase()) && seen_paths.insert(norm) {
                    dirs.push(path);
                }
            }
        }

        if dirs.is_empty() {
            UsnDeltaOutcome::UpToDate {
                checkpoint: final_checkpoint,
            }
        } else {
            UsnDeltaOutcome::ChangedDirs {
                dirs,
                checkpoint: final_checkpoint,
            }
        }
    }

    enum ResolveIdResult {
        Found(PathBuf),
        DeletedOrInaccessible,
        FatalError,
    }

    fn resolve_file_id_to_path(
        volume_handle: HANDLE,
        file_ref: u64,
        wide_buf: &mut Vec<u16>,
    ) -> ResolveIdResult {
        let desc = FILE_ID_DESCRIPTOR {
            dwSize: std::mem::size_of::<FILE_ID_DESCRIPTOR>() as u32,
            Type: FileIdType,
            Anonymous: FILE_ID_DESCRIPTOR_0 {
                FileId: file_ref as i64,
            },
        };

        let handle = match unsafe {
            OpenFileById(
                volume_handle,
                &desc,
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                FILE_FLAG_BACKUP_SEMANTICS,
            )
        } {
            Ok(h) if h != INVALID_HANDLE_VALUE => HandleGuard(h),
            Ok(_) | Err(_) => {
                let err = unsafe { GetLastError() };
                if err == ERROR_FILE_NOT_FOUND
                    || err == ERROR_PATH_NOT_FOUND
                    || err == ERROR_INVALID_PARAMETER
                    || err == ERROR_ACCESS_DENIED
                {
                    return ResolveIdResult::DeletedOrInaccessible;
                }
                return ResolveIdResult::FatalError;
            }
        };

        let mut len = unsafe { GetFinalPathNameByHandleW(handle.0, wide_buf, VOLUME_NAME_DOS) };
        if len == 0 {
            return ResolveIdResult::DeletedOrInaccessible;
        }
        if (len as usize) >= wide_buf.len() {
            wide_buf.resize(len as usize + 1, 0);
            len = unsafe { GetFinalPathNameByHandleW(handle.0, wide_buf, VOLUME_NAME_DOS) };
            if len == 0 || (len as usize) >= wide_buf.len() {
                return ResolveIdResult::DeletedOrInaccessible;
            }
        }

        let raw = String::from_utf16_lossy(&wide_buf[..len as usize]);
        let cleaned = strip_dos_verbatim_prefix(&raw);
        ResolveIdResult::Found(PathBuf::from(cleaned))
    }

    fn strip_dos_verbatim_prefix(raw: &str) -> String {
        if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
            rest.to_string()
        } else {
            raw.to_string()
        }
    }
}

// ============================================================================
// In-Place Incremental Tree Patching
// ============================================================================

/// Attempts to bring a cached `ScanTree` completely up to date using NTFS USN Change Journals.
///
/// Works for both single-drive NTFS scans (`C:\`) and virtual `This PC (All Disks)` scans:
/// - If EVERY covered drive is `UpToDate` or `ChangedDirs`, patches every changed directory in place,
///   recomputes aggregates/sorting/analytics, refreshes drive capacity stats, and returns
///   `Some((new_checkpoints, SyncOutcome::InstantUpToDate | SyncOutcome::DeltaPatched))`.
/// - If ANY drive lacks a checkpoint, changed drive topology, or returns `NeedsFullRescan`,
///   returns `None` so the caller falls back to a full live scan.
pub fn try_apply_drive_usn_delta(
    tree: &mut ScanTree,
    cached_checkpoints: &[UsnCheckpoint],
    is_all_disks: bool,
) -> Option<(Vec<UsnCheckpoint>, SyncOutcome)> {
    let started = Instant::now();
    if cached_checkpoints.is_empty() {
        return None;
    }

    let mut target_checkpoints: Vec<UsnCheckpoint> = Vec::new();
    let mut fresh_all_drives: Option<Vec<DriveInfo>> = None;

    if is_all_disks || tree.is_virtual_root {
        if tree.virtual_mount_paths.is_empty() {
            return None;
        }
        let mut mount_letters: Vec<u8> = Vec::with_capacity(tree.virtual_mount_paths.len());
        for (_, mount_path) in &tree.virtual_mount_paths {
            let letter = extract_drive_root_letter(mount_path)?;
            mount_letters.push(letter);
        }

        // Verify the set of mounted drives has not changed (e.g. USB drive plugged in/removed).
        #[cfg(windows)]
        {
            let live_drives = scanner::list_drives();
            if live_drives.len() != mount_letters.len() {
                return None;
            }
            let live_set: HashSet<u8> = live_drives
                .iter()
                .map(|d| (d.letter as u8).to_ascii_uppercase())
                .collect();
            if !mount_letters.iter().all(|l| live_set.contains(l)) {
                return None;
            }
            fresh_all_drives = Some(live_drives);
        }

        for letter in mount_letters {
            let cp = cached_checkpoints
                .iter()
                .copied()
                .find(|c| c.volume_letter.to_ascii_uppercase() == letter)?;
            target_checkpoints.push(cp);
        }
    } else {
        let letter = extract_drive_root_letter(&tree.root_path)?;
        let cp = cached_checkpoints
            .iter()
            .copied()
            .find(|c| c.volume_letter.to_ascii_uppercase() == letter)?;
        target_checkpoints.push(cp);
    }

    let mut new_checkpoints: Vec<UsnCheckpoint> = Vec::with_capacity(target_checkpoints.len());
    let mut all_changed_dirs: Vec<PathBuf> = Vec::new();

    // Query USN journals across multiple drives in parallel for instant All-Disks sync!
    let outcomes: Vec<UsnDeltaOutcome> = if target_checkpoints.len() > 1 {
        std::thread::scope(|scope| {
            let handles: Vec<_> = target_checkpoints
                .iter()
                .map(|cp| scope.spawn(move || read_usn_delta(cp)))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or(UsnDeltaOutcome::NeedsFullRescan))
                .collect()
        })
    } else {
        target_checkpoints.iter().map(read_usn_delta).collect()
    };

    for outcome in outcomes {
        match outcome {
            UsnDeltaOutcome::UpToDate { checkpoint } => {
                new_checkpoints.push(checkpoint);
            }
            UsnDeltaOutcome::ChangedDirs { dirs, checkpoint } => {
                new_checkpoints.push(checkpoint);
                all_changed_dirs.extend(dirs);
            }
            UsnDeltaOutcome::NeedsFullRescan => {
                return None;
            }
        }
    }

    // Refresh live drive total/free capacity bytes so the capacity bar stays accurate.
    if let Some(drives) = fresh_all_drives {
        tree.stats.drive_total_bytes = drives
            .iter()
            .fold(0u64, |acc, d| acc.saturating_add(d.total_bytes));
        tree.stats.drive_free_bytes = drives
            .iter()
            .fold(0u64, |acc, d| acc.saturating_add(d.free_bytes));
    } else if !(is_all_disks || tree.is_virtual_root) {
        let (_, _, total, free) = query_volume_info(&tree.root_path);
        if total > 0 {
            tree.stats.drive_total_bytes = total;
            tree.stats.drive_free_bytes = free;
        }
    }

    if all_changed_dirs.is_empty() {
        let elapsed_ms = started.elapsed().as_millis() as u64;
        tree.stats.elapsed_ms = elapsed_ms;
        tree.stats.is_partial = false;
        return Some((new_checkpoints, SyncOutcome::InstantUpToDate { elapsed_ms }));
    }

    let changed_dirs = apply_changed_dirs_to_tree(tree, &all_changed_dirs);
    let elapsed_ms = started.elapsed().as_millis() as u64;
    tree.stats.elapsed_ms = elapsed_ms;
    tree.stats.is_partial = false;

    Some((
        new_checkpoints,
        SyncOutcome::DeltaPatched {
            changed_dirs,
            elapsed_ms,
        },
    ))
}

/// Zero-clone fast USN sync for UI `Arc<ScanTree>`s:
/// - Queries all volume USN journals in parallel BEFORE cloning the tree.
/// - When 0 directories changed (`InstantUpToDate`), skips tree cloning, sorting, and analytics
///   completely (< 5 ms!).
/// - When directories changed, clones once, patches in place without unused analytics, and returns
///   the patched `ScanTree` ready for immediate display.
pub fn try_sync_arc_tree_usn(
    tree: &std::sync::Arc<ScanTree>,
    cached_checkpoints: &[UsnCheckpoint],
    is_all_disks: bool,
) -> Option<(Option<ScanTree>, Vec<UsnCheckpoint>, SyncOutcome)> {
    let started = Instant::now();
    if cached_checkpoints.is_empty() {
        return None;
    }

    let mut target_checkpoints: Vec<UsnCheckpoint> = Vec::new();
    let mut fresh_all_drives: Option<Vec<DriveInfo>> = None;

    if is_all_disks || tree.is_virtual_root {
        if tree.virtual_mount_paths.is_empty() {
            return None;
        }
        let mut mount_letters: Vec<u8> = Vec::with_capacity(tree.virtual_mount_paths.len());
        for (_, mount_path) in &tree.virtual_mount_paths {
            let letter = extract_drive_root_letter(mount_path)?;
            mount_letters.push(letter);
        }

        #[cfg(windows)]
        {
            let live_drives = scanner::list_drives();
            if live_drives.len() != mount_letters.len() {
                return None;
            }
            let live_set: HashSet<u8> = live_drives
                .iter()
                .map(|d| (d.letter as u8).to_ascii_uppercase())
                .collect();
            if !mount_letters.iter().all(|l| live_set.contains(l)) {
                return None;
            }
            fresh_all_drives = Some(live_drives);
        }

        for letter in mount_letters {
            let cp = cached_checkpoints
                .iter()
                .copied()
                .find(|c| c.volume_letter.to_ascii_uppercase() == letter)?;
            target_checkpoints.push(cp);
        }
    } else {
        let letter = extract_drive_root_letter(&tree.root_path)?;
        let cp = cached_checkpoints
            .iter()
            .copied()
            .find(|c| c.volume_letter.to_ascii_uppercase() == letter)?;
        target_checkpoints.push(cp);
    }

    let outcomes: Vec<UsnDeltaOutcome> = if target_checkpoints.len() > 1 {
        std::thread::scope(|scope| {
            let handles: Vec<_> = target_checkpoints
                .iter()
                .map(|cp| scope.spawn(move || read_usn_delta(cp)))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or(UsnDeltaOutcome::NeedsFullRescan))
                .collect()
        })
    } else {
        target_checkpoints.iter().map(read_usn_delta).collect()
    };

    let mut new_checkpoints: Vec<UsnCheckpoint> = Vec::with_capacity(target_checkpoints.len());
    let mut all_changed_dirs: Vec<PathBuf> = Vec::new();
    for outcome in outcomes {
        match outcome {
            UsnDeltaOutcome::UpToDate { checkpoint } => {
                new_checkpoints.push(checkpoint);
            }
            UsnDeltaOutcome::ChangedDirs { dirs, checkpoint } => {
                new_checkpoints.push(checkpoint);
                all_changed_dirs.extend(dirs);
            }
            UsnDeltaOutcome::NeedsFullRescan => return None,
        }
    }

    if all_changed_dirs.is_empty() {
        let elapsed_ms = started.elapsed().as_millis() as u64;
        return Some((
            None,
            new_checkpoints,
            SyncOutcome::InstantUpToDate { elapsed_ms },
        ));
    }

    let mut patched = (**tree).clone();
    if let Some(drives) = fresh_all_drives {
        patched.stats.drive_total_bytes = drives
            .iter()
            .fold(0u64, |acc, d| acc.saturating_add(d.total_bytes));
        patched.stats.drive_free_bytes = drives
            .iter()
            .fold(0u64, |acc, d| acc.saturating_add(d.free_bytes));
    } else if !(is_all_disks || patched.is_virtual_root) {
        let (_, _, total, free) = query_volume_info(&patched.root_path);
        if total > 0 {
            patched.stats.drive_total_bytes = total;
            patched.stats.drive_free_bytes = free;
        }
    }

    let changed_dirs = apply_changed_dirs_to_tree_ex(&mut patched, &all_changed_dirs, false);
    let elapsed_ms = started.elapsed().as_millis() as u64;
    patched.stats.elapsed_ms = elapsed_ms;
    patched.stats.is_partial = false;

    Some((
        Some(patched),
        new_checkpoints,
        SyncOutcome::DeltaPatched {
            changed_dirs,
            elapsed_ms,
        },
    ))
}

/// Alias for [`apply_changed_dirs_to_tree`] for ergonomic delta patching.
pub fn apply_delta_dirs(tree: &mut ScanTree, changed_dirs: &[PathBuf]) -> usize {
    apply_changed_dirs_to_tree(tree, changed_dirs)
}

/// Incrementally patches `tree` in place for each directory in `changed_dirs`, then compacts
/// detached tombstones (if any), recomputes aggregates, sorts children by `Allocated` descending,
/// and recomputes [`ScanAnalytics`].
///
/// Returns the number of directories patched in `tree`.
pub fn apply_changed_dirs_to_tree(tree: &mut ScanTree, changed_dirs: &[PathBuf]) -> usize {
    apply_changed_dirs_to_tree_ex(tree, changed_dirs, true)
}

fn apply_changed_dirs_to_tree_ex(
    tree: &mut ScanTree,
    changed_dirs: &[PathBuf],
    with_analytics: bool,
) -> usize {
    if tree.nodes.is_empty() || changed_dirs.is_empty() {
        return 0;
    }

    // Deduplicate case-insensitively and sort shallowest paths first so newly created parent
    // directories are scanned once and their newly created descendants are skipped cleanly.
    let mut unique_dirs: Vec<(String, PathBuf)> = Vec::with_capacity(changed_dirs.len());
    let mut seen: HashSet<String> = HashSet::with_capacity(changed_dirs.len());
    for dir in changed_dirs {
        let norm = normalize_path_key(dir);
        if !norm.is_empty() && seen.insert(norm.clone()) {
            unique_dirs.push((norm, dir.clone()));
        }
    }

    unique_dirs.sort_unstable_by(|(a, _), (b, _)| {
        let depth_a = a.bytes().filter(|&c| c == b'\\').count();
        let depth_b = b.bytes().filter(|&c| c == b'\\').count();
        depth_a
            .cmp(&depth_b)
            .then_with(|| a.len().cmp(&b.len()))
            .then_with(|| a.cmp(b))
    });

    let mut freshly_scanned: Vec<String> = Vec::new();
    let mut cluster_cache: HashMap<u8, u64> = HashMap::new();
    let mut touched_ancestors: HashSet<NodeId> = HashSet::new();
    let mut any_removed = false;
    let mut patched_count = 0usize;

    for (dir_norm, dir_path) in unique_dirs {
        if is_covered_by_scanned(&dir_norm, &freshly_scanned) {
            continue;
        }

        if let Some(dir_id) = tree.find_by_path(&dir_path) {
            let is_protected = dir_id == tree.root || tree.virtual_mount_path(dir_id).is_some();

            let Ok(meta) = fs::symlink_metadata(&dir_path) else {
                if !is_protected {
                    for anc in tree.ancestors(dir_id) {
                        touched_ancestors.insert(anc);
                    }
                    detach_subtree(tree, dir_id);
                    any_removed = true;
                    patched_count += 1;
                }
                continue;
            };

            if !meta.is_dir() {
                if !is_protected {
                    for anc in tree.ancestors(dir_id) {
                        touched_ancestors.insert(anc);
                    }
                    detach_subtree(tree, dir_id);
                    any_removed = true;
                    patched_count += 1;
                }
                continue;
            }

            if !is_protected {
                if let Some(disk_mod) = metadata_modified_unix(&meta) {
                    tree.nodes[dir_id].modified = disk_mod;
                }
                if is_metadata_reparse(&meta) {
                    tree.nodes[dir_id].is_reparse = true;
                    let old_children = tree.nodes[dir_id].children.clone();
                    for cid in old_children {
                        detach_subtree(tree, cid);
                        any_removed = true;
                    }
                    for anc in tree.ancestors(dir_id) {
                        touched_ancestors.insert(anc);
                    }
                    patched_count += 1;
                    continue;
                }
            }

            let cluster_size = resolve_cluster_size_for_path(
                &dir_path,
                tree.stats.cluster_size,
                &mut cluster_cache,
            );

            let Ok(disk_entries) = enumerate_dir_immediate(&dir_path, cluster_size) else {
                if !dir_path.exists() && !is_protected {
                    for anc in tree.ancestors(dir_id) {
                        touched_ancestors.insert(anc);
                    }
                    detach_subtree(tree, dir_id);
                    any_removed = true;
                    patched_count += 1;
                }
                continue;
            };

            // Map existing children by lowercase filename.
            let mut existing_children: HashMap<String, NodeId> =
                HashMap::with_capacity(tree.nodes[dir_id].children.len());
            for &cid in &tree.nodes[dir_id].children {
                if let Some(child) = tree.nodes.get(cid) {
                    existing_children.insert(child.name.to_ascii_lowercase(), cid);
                }
            }

            for entry in disk_entries {
                let key = entry.name.to_ascii_lowercase();
                match existing_children.remove(&key) {
                    Some(existing_id) if tree.nodes[existing_id].is_dir == entry.is_dir => {
                        if entry.is_dir {
                            let was_reparse = tree.nodes[existing_id].is_reparse;
                            {
                                let node = &mut tree.nodes[existing_id];
                                node.name = entry.name.clone();
                                node.modified = entry.modified;
                                node.attributes = entry.attributes;
                                node.is_reparse = entry.is_reparse;
                                node.is_cloud_offline = entry.is_cloud_offline;
                                node.is_compressed = entry.is_compressed;
                            }
                            if !was_reparse && entry.is_reparse {
                                let old_kids = tree.nodes[existing_id].children.clone();
                                for cid in old_kids {
                                    detach_subtree(tree, cid);
                                    any_removed = true;
                                }
                            } else if was_reparse && !entry.is_reparse {
                                let sub_path = dir_path.join(&entry.name);
                                if let Ok(sub_tree) =
                                    scanner::scan_path_win32(&sub_path, ScanProgress::new())
                                {
                                    attach_subtree_children(tree, existing_id, &sub_tree);
                                    freshly_scanned.push(normalize_path_key(&sub_path));
                                }
                            }
                        } else {
                            let node = &mut tree.nodes[existing_id];
                            node.name = entry.name;
                            node.size = entry.size;
                            node.allocated = entry.allocated;
                            node.file_count = 1;
                            node.folder_count = 0;
                            node.modified = entry.modified;
                            node.attributes = entry.attributes;
                            node.is_reparse = entry.is_reparse;
                            node.is_cloud_offline = entry.is_cloud_offline;
                            node.is_compressed = entry.is_compressed;
                        }
                    }
                    Some(existing_id) => {
                        // Type changed (file <-> directory with same name): replace completely.
                        detach_subtree(tree, existing_id);
                        any_removed = true;
                        insert_new_disk_entry(tree, dir_id, &dir_path, entry, &mut freshly_scanned);
                    }
                    None => {
                        insert_new_disk_entry(tree, dir_id, &dir_path, entry, &mut freshly_scanned);
                    }
                }
            }

            // Remaining entries in `existing_children` were deleted from disk.
            for stale_id in existing_children.into_values() {
                detach_subtree(tree, stale_id);
                any_removed = true;
            }

            for anc in tree.ancestors(dir_id) {
                touched_ancestors.insert(anc);
            }
            patched_count += 1;
        } else if dir_path.is_dir() {
            // Directory exists on disk but is not yet in `tree`: attach missing subtree to nearest
            // existing ancestor inside `tree` (if this path belongs to `tree`).
            if let Some((anc_id, missing_child_path)) = find_nearest_tree_ancestor(tree, &dir_path)
                && !tree.nodes[anc_id].is_reparse
                && let Ok(meta) = fs::symlink_metadata(&missing_child_path)
                && meta.is_dir()
            {
                let child_name = missing_child_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default()
                    .to_string();
                if !child_name.is_empty() {
                    let is_reparse = is_metadata_reparse(&meta);
                    let entry = DiskEntry {
                        name: child_name,
                        is_dir: true,
                        size: 0,
                        allocated: 0,
                        modified: metadata_modified_unix(&meta).unwrap_or(0),
                        attributes: metadata_attributes(&meta, true),
                        is_reparse,
                        is_cloud_offline: false,
                        is_compressed: false,
                    };
                    let anc_path = tree.full_path(anc_id);
                    insert_new_disk_entry(tree, anc_id, &anc_path, entry, &mut freshly_scanned);
                    for anc in tree.ancestors(anc_id) {
                        touched_ancestors.insert(anc);
                    }
                    patched_count += 1;
                }
            }
        }
    }

    // Refresh own directory `modified` timestamp on touched ancestors so deleting the newest
    // file in a subtree never leaves a stale recursive max timestamp behind.
    for anc_id in touched_ancestors {
        if anc_id == tree.root || tree.virtual_mount_path(anc_id).is_some() {
            tree.nodes[anc_id].modified = 0;
        } else if let Some(node) = tree.nodes.get(anc_id)
            && node.parent.is_some()
        {
            let anc_path = tree.full_path(anc_id);
            if let Ok(meta) = fs::symlink_metadata(&anc_path)
                && let Some(disk_mod) = metadata_modified_unix(&meta)
            {
                tree.nodes[anc_id].modified = disk_mod;
            }
        }
    }

    if any_removed {
        compact_detached_nodes(tree);
    }

    tree.recompute_aggregates();
    tree.sort_children(SortColumn::Allocated, SortDir::Desc);
    if with_analytics {
        tree.analytics = scanner::compute_analytics(tree);
    }
    tree.stats.is_partial = false;

    patched_count
}

fn insert_new_disk_entry(
    tree: &mut ScanTree,
    parent_id: NodeId,
    parent_path: &Path,
    entry: DiskEntry,
    freshly_scanned: &mut Vec<String>,
) {
    if entry.is_dir {
        if entry.is_reparse {
            tree.add_node(parent_id, entry.into_fs_node(parent_id));
            return;
        }
        let sub_path = parent_path.join(&entry.name);
        match scanner::scan_path_win32(&sub_path, ScanProgress::new()) {
            Ok(sub_tree) if !sub_tree.nodes.is_empty() => {
                attach_subtree(tree, parent_id, &sub_tree, &entry);
                freshly_scanned.push(normalize_path_key(&sub_path));
            }
            _ => {
                tree.add_node(parent_id, entry.into_fs_node(parent_id));
            }
        }
    } else {
        tree.add_node(parent_id, entry.into_fs_node(parent_id));
    }
}

/// Attaches a freshly scanned `sub_tree` as a new child directory under `parent_id`, preserving
/// the directory's own Win32 attributes/timestamps from `root_entry`.
fn attach_subtree(
    target: &mut ScanTree,
    parent_id: NodeId,
    sub_tree: &ScanTree,
    root_entry: &DiskEntry,
) {
    let base_offset = target.nodes.len();
    let new_sub_root = base_offset + sub_tree.root;
    target.nodes.reserve(sub_tree.nodes.len());

    for (old_idx, src) in sub_tree.nodes.iter().enumerate() {
        let new_id = base_offset + old_idx;
        let children = src.children.iter().map(|&c| base_offset + c).collect();
        if old_idx == sub_tree.root {
            target.nodes.push(FsNode {
                id: new_id,
                parent: Some(parent_id),
                name: root_entry.name.clone(),
                is_dir: true,
                size: src.size,
                allocated: src.allocated,
                file_count: src.file_count,
                folder_count: src.folder_count,
                modified: root_entry.modified.max(src.modified),
                attributes: root_entry.attributes,
                is_reparse: root_entry.is_reparse,
                is_cloud_offline: root_entry.is_cloud_offline,
                is_compressed: root_entry.is_compressed,
                children,
            });
        } else {
            target.nodes.push(FsNode {
                id: new_id,
                parent: src.parent.map(|p| base_offset + p),
                name: src.name.clone(),
                is_dir: src.is_dir,
                size: src.size,
                allocated: src.allocated,
                file_count: src.file_count,
                folder_count: src.folder_count,
                modified: src.modified,
                attributes: src.attributes,
                is_reparse: src.is_reparse,
                is_cloud_offline: src.is_cloud_offline,
                is_compressed: src.is_compressed,
                children,
            });
        }
    }

    if let Some(parent) = target.nodes.get_mut(parent_id) {
        parent.children.push(new_sub_root);
    }
}

/// Attaches the children of `sub_tree.root` directly under an existing directory node `dir_id`.
fn attach_subtree_children(target: &mut ScanTree, dir_id: NodeId, sub_tree: &ScanTree) {
    let Some(sub_root) = sub_tree.nodes.get(sub_tree.root) else {
        return;
    };
    if sub_root.children.is_empty() {
        return;
    }

    let mut old_to_new: Vec<Option<NodeId>> = vec![None; sub_tree.nodes.len()];
    old_to_new[sub_tree.root] = Some(dir_id);

    let mut stack: Vec<NodeId> = sub_root.children.clone();
    while let Some(old_id) = stack.pop() {
        let Some(src) = sub_tree.nodes.get(old_id) else {
            continue;
        };
        let parent_new = src
            .parent
            .and_then(|p| old_to_new.get(p).copied().flatten())
            .unwrap_or(dir_id);
        let new_id = target.add_node(
            parent_new,
            FsNode {
                id: 0,
                parent: Some(parent_new),
                name: src.name.clone(),
                is_dir: src.is_dir,
                size: src.size,
                allocated: src.allocated,
                file_count: src.file_count,
                folder_count: src.folder_count,
                modified: src.modified,
                attributes: src.attributes,
                is_reparse: src.is_reparse,
                is_cloud_offline: src.is_cloud_offline,
                is_compressed: src.is_compressed,
                children: Vec::new(),
            },
        );
        old_to_new[old_id] = Some(new_id);
        for &cid in &src.children {
            stack.push(cid);
        }
    }
}

/// Detaches `id` and every descendant in its subtree so neither tree traversal nor
/// `scanner::compute_analytics` sees stale orphaned nodes.
fn detach_subtree(tree: &mut ScanTree, id: NodeId) {
    if !tree.remove_node_from_tree(id) {
        return;
    }
    let mut stack = std::mem::take(&mut tree.nodes[id].children);
    while let Some(cur) = stack.pop() {
        if let Some(node) = tree.nodes.get_mut(cur) {
            node.parent = None;
            let kids = std::mem::take(&mut node.children);
            stack.extend(kids);
        }
    }
}

/// Compacts `tree.nodes` in O(N) so detached tombstones are removed and `NodeId`s remain dense.
fn compact_detached_nodes(tree: &mut ScanTree) {
    let old_len = tree.nodes.len();
    if old_len == 0 || tree.root >= old_len {
        return;
    }

    let mut reachable: Vec<NodeId> = Vec::with_capacity(old_len);
    let mut old_to_new: Vec<Option<NodeId>> = vec![None; old_len];
    let mut stack: Vec<NodeId> = Vec::with_capacity(1024);
    old_to_new[tree.root] = Some(0);
    reachable.push(tree.root);
    stack.push(tree.root);

    while let Some(old_id) = stack.pop() {
        for &cid in &tree.nodes[old_id].children {
            if cid < old_len && old_to_new[cid].is_none() {
                let new_id = reachable.len();
                old_to_new[cid] = Some(new_id);
                reachable.push(cid);
                stack.push(cid);
            }
        }
    }

    if reachable.len() == old_len {
        return;
    }

    let mut old_nodes: Vec<Option<FsNode>> = tree.nodes.drain(..).map(Some).collect();
    let mut new_nodes: Vec<FsNode> = Vec::with_capacity(reachable.len());

    for (new_id, &old_id) in reachable.iter().enumerate() {
        if let Some(mut node) = old_nodes[old_id].take() {
            node.id = new_id;
            node.parent = if old_id == tree.root {
                None
            } else {
                node.parent.and_then(|p| old_to_new[p])
            };
            node.children = node
                .children
                .into_iter()
                .filter_map(|c| old_to_new.get(c).copied().flatten())
                .collect();
            new_nodes.push(node);
        }
    }

    tree.nodes = new_nodes;
    tree.root = old_to_new[tree.root].unwrap_or(0);
    tree.virtual_mount_paths = tree
        .virtual_mount_paths
        .iter()
        .filter_map(|(mid, p)| {
            old_to_new
                .get(*mid)
                .copied()
                .flatten()
                .map(|n| (n, p.clone()))
        })
        .collect();
}

fn find_nearest_tree_ancestor(tree: &ScanTree, path: &Path) -> Option<(NodeId, PathBuf)> {
    let mut child = path.to_path_buf();
    while let Some(parent) = child.parent() {
        if parent.as_os_str().is_empty() || parent == child {
            break;
        }
        if let Some(anc_id) = tree.find_by_path(parent) {
            return Some((anc_id, child));
        }
        child = parent.to_path_buf();
    }
    None
}

fn is_covered_by_scanned(dir_norm: &str, freshly_scanned: &[String]) -> bool {
    for base in freshly_scanned {
        if dir_norm == base {
            return true;
        }
        if dir_norm.len() > base.len() && dir_norm.starts_with(base.as_str()) {
            let rest = &dir_norm[base.len()..];
            if base.ends_with('\\') || rest.starts_with('\\') {
                return true;
            }
        }
    }
    false
}

fn resolve_cluster_size_for_path(
    path: &Path,
    default_cluster: u64,
    cache: &mut HashMap<u8, u64>,
) -> u64 {
    let fallback = if default_cluster > 0 {
        default_cluster
    } else {
        4096
    };
    let raw = path.to_string_lossy();
    let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let letter = bytes[0].to_ascii_uppercase();
        return *cache.entry(letter).or_insert_with(|| {
            let root = PathBuf::from(format!("{}:\\", letter as char));
            let (_, cluster, _, _) = query_volume_info(&root);
            if cluster > 0 { cluster } else { fallback }
        });
    }
    fallback
}

/// Normalizes a filesystem path into a canonical lowercase key for hashing and deduplication.
fn normalize_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim().trim_matches('"').trim();
    let stripped = if let Some(unc) = trimmed.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        trimmed.to_string()
    };
    let normalized = stripped.replace('/', "\\");
    let bytes = normalized.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return format!("{}\\", normalized.to_ascii_lowercase());
    }
    let without_trailing = normalized.trim_end_matches('\\');
    let wb = without_trailing.as_bytes();
    if wb.len() == 2 && wb[0].is_ascii_alphabetic() && wb[1] == b':' {
        format!("{}\\", without_trailing.to_ascii_lowercase())
    } else {
        without_trailing.to_ascii_lowercase()
    }
}

struct DiskEntry {
    name: String,
    is_dir: bool,
    size: u64,
    allocated: u64,
    modified: i64,
    attributes: u32,
    is_reparse: bool,
    is_cloud_offline: bool,
    is_compressed: bool,
}

impl DiskEntry {
    fn into_fs_node(self, parent_id: NodeId) -> FsNode {
        FsNode {
            id: 0,
            parent: Some(parent_id),
            name: self.name,
            is_dir: self.is_dir,
            size: if self.is_dir { 0 } else { self.size },
            allocated: if self.is_dir { 0 } else { self.allocated },
            file_count: if self.is_dir { 0 } else { 1 },
            folder_count: 0,
            modified: self.modified,
            attributes: self.attributes,
            is_reparse: self.is_reparse,
            is_cloud_offline: self.is_cloud_offline,
            is_compressed: self.is_compressed,
            children: Vec::new(),
        }
    }
}

fn metadata_modified_unix(meta: &fs::Metadata) -> Option<i64> {
    #[cfg(windows)]
    {
        use crate::model::filetime_to_unix_secs;
        use std::os::windows::fs::MetadataExt;
        Some(filetime_to_unix_secs(meta.last_write_time()))
    }
    #[cfg(not(windows))]
    {
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
    }
}

fn is_metadata_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        (meta.file_attributes() & FILE_ATTR_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn metadata_attributes(meta: &fs::Metadata, is_dir: bool) -> u32 {
    #[cfg(windows)]
    {
        let _ = is_dir;
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes()
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        if is_dir { FILE_ATTR_DIRECTORY } else { 0 }
    }
}

/// Enumerates immediate entries of a single directory using Win32 `FindFirstFileExW`
/// (`FindExInfoBasic` + `FIND_FIRST_EX_LARGE_FETCH`) with exact cluster/compressed/offline sizing.
#[cfg(windows)]
fn enumerate_dir_immediate(dir_path: &Path, cluster_size: u64) -> io::Result<Vec<DiskEntry>> {
    use crate::model::filetime_to_unix_secs;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{
        FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic, FindExSearchNameMatch,
        FindFirstFileExW, FindNextFileW, GetCompressedFileSizeW, INVALID_FILE_SIZE,
        WIN32_FIND_DATAW,
    };
    use windows::core::PCWSTR;

    let raw = dir_path.to_string_lossy();
    let normalized = raw.replace('/', "\\");
    let trimmed = normalized.trim_end_matches('\\');
    let prefixed = if trimmed.starts_with(r"\\?\") {
        trimmed.to_string()
    } else if let Some(unc) = trimmed.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{unc}")
    } else {
        format!(r"\\?\{trimmed}")
    };

    let dir_wide: Vec<u16> = OsStr::new(&prefixed).encode_wide().collect();
    let base_slash_len = dir_wide.len() + 1;
    let mut scratch: Vec<u16> = Vec::with_capacity(base_slash_len + 64);
    scratch.extend_from_slice(&dir_wide);
    scratch.push(b'\\' as u16);
    scratch.push(b'*' as u16);
    scratch.push(0);

    let mut find_data = WIN32_FIND_DATAW::default();
    let handle = unsafe {
        FindFirstFileExW(
            PCWSTR(scratch.as_ptr()),
            FindExInfoBasic,
            (&mut find_data as *mut WIN32_FIND_DATAW).cast(),
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        )
    }
    .map_err(|e| io::Error::other(format!("FindFirstFileExW failed: {e}")))?;

    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }

    struct FindGuard(windows::Win32::Foundation::HANDLE);
    impl Drop for FindGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = FindClose(self.0);
            }
        }
    }
    let _guard = FindGuard(handle);

    let mut entries = Vec::with_capacity(32);
    loop {
        let name_len = find_data
            .cFileName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(find_data.cFileName.len());

        let is_dot = (name_len == 1 && find_data.cFileName[0] == b'.' as u16)
            || (name_len == 2
                && find_data.cFileName[0] == b'.' as u16
                && find_data.cFileName[1] == b'.' as u16);

        if !is_dot && name_len > 0 {
            let name_wide = &find_data.cFileName[..name_len];
            let name = String::from_utf16_lossy(name_wide);
            let attrs = find_data.dwFileAttributes;
            let is_dir = (attrs & FILE_ATTR_DIRECTORY) != 0;
            let is_reparse = (attrs & FILE_ATTR_REPARSE_POINT) != 0;
            let is_compressed = (attrs & FILE_ATTR_COMPRESSED) != 0;
            let is_sparse = (attrs & FILE_ATTR_SPARSE) != 0;
            let is_cloud_offline = (attrs
                & (FILE_ATTR_OFFLINE | FILE_ATTR_RECALL_ON_DATA_ACCESS | FILE_ATTR_RECALL_ON_OPEN))
                != 0;
            let ft = ((find_data.ftLastWriteTime.dwHighDateTime as u64) << 32)
                | (find_data.ftLastWriteTime.dwLowDateTime as u64);
            let modified = filetime_to_unix_secs(ft);

            let (size, allocated) = if is_dir {
                (0, 0)
            } else {
                let sz = ((find_data.nFileSizeHigh as u64) << 32) | (find_data.nFileSizeLow as u64);
                let alloc = if is_cloud_offline || sz == 0 {
                    0
                } else if is_compressed || is_sparse {
                    scratch.truncate(base_slash_len);
                    scratch.extend_from_slice(name_wide);
                    scratch.push(0);
                    let mut high = 0u32;
                    let low = unsafe {
                        GetCompressedFileSizeW(PCWSTR(scratch.as_ptr()), Some(&mut high))
                    };
                    if low != INVALID_FILE_SIZE || unsafe { GetLastError() }.0 == 0 {
                        ((high as u64) << 32) | (low as u64)
                    } else {
                        round_up_to_cluster(sz, cluster_size)
                    }
                } else {
                    round_up_to_cluster(sz, cluster_size)
                };
                (sz, alloc)
            };

            entries.push(DiskEntry {
                name,
                is_dir,
                size,
                allocated,
                modified,
                attributes: attrs,
                is_reparse,
                is_cloud_offline,
                is_compressed,
            });
        }

        if unsafe { FindNextFileW(handle, &mut find_data) }.is_err() {
            let err = unsafe { GetLastError() };
            if err != ERROR_NO_MORE_FILES {
                return Err(io::Error::from_raw_os_error(err.0 as i32));
            }
            break;
        }
    }

    Ok(entries)
}

#[cfg(not(windows))]
fn enumerate_dir_immediate(dir_path: &Path, cluster_size: u64) -> io::Result<Vec<DiskEntry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir_path)? {
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(meta) = entry.symlink_metadata() else {
            continue;
        };
        let is_dir = meta.is_dir();
        let is_reparse = meta.file_type().is_symlink();
        let size = if is_dir { 0 } else { meta.len() };
        let allocated = if is_dir {
            0
        } else {
            round_up_to_cluster(size, cluster_size)
        };
        let modified = metadata_modified_unix(&meta).unwrap_or(0);
        entries.push(DiskEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            is_dir,
            size,
            allocated,
            modified,
            attributes: if is_dir { FILE_ATTR_DIRECTORY } else { 0 },
            is_reparse,
            is_cloud_offline: false,
            is_compressed: false,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FILE_ATTR_ARCHIVE, FILE_ATTR_HIDDEN, FILE_ATTR_READONLY};
    use std::collections::BTreeMap;
    use tempfile::tempdir;

    fn make_test_file(
        name: &str,
        size: u64,
        allocated: u64,
        modified: i64,
        attributes: u32,
        is_compressed: bool,
        is_cloud_offline: bool,
    ) -> FsNode {
        FsNode {
            id: 0,
            parent: None,
            name: name.to_string(),
            is_dir: false,
            size,
            allocated,
            file_count: 1,
            folder_count: 0,
            modified,
            attributes,
            is_reparse: false,
            is_cloud_offline,
            is_compressed,
            children: Vec::new(),
        }
    }

    fn make_test_dir(name: &str, modified: i64, is_reparse: bool) -> FsNode {
        FsNode {
            id: 0,
            parent: None,
            name: name.to_string(),
            is_dir: true,
            size: 0,
            allocated: 0,
            file_count: 0,
            folder_count: 0,
            modified,
            attributes: FILE_ATTR_DIRECTORY
                | if is_reparse {
                    FILE_ATTR_REPARSE_POINT
                } else {
                    0
                },
            is_reparse,
            is_cloud_offline: false,
            is_compressed: false,
            children: Vec::new(),
        }
    }

    /// Collects a canonical path-keyed map of every node in `tree` for exact structural comparison.
    #[derive(Debug, PartialEq, Eq)]
    struct NodeSnapshot {
        name: String,
        is_dir: bool,
        size: u64,
        allocated: u64,
        file_count: u64,
        folder_count: u64,
        modified: i64,
        attributes: u32,
        is_reparse: bool,
        is_cloud_offline: bool,
        is_compressed: bool,
    }

    fn snapshot_tree(tree: &ScanTree) -> BTreeMap<String, NodeSnapshot> {
        let mut out = BTreeMap::new();
        let mut stack = vec![tree.root];
        while let Some(id) = stack.pop() {
            let n = &tree.nodes[id];
            let key = normalize_path_key(&tree.full_path(id));
            out.insert(
                key,
                NodeSnapshot {
                    name: n.name.clone(),
                    is_dir: n.is_dir,
                    size: n.size,
                    allocated: n.allocated,
                    file_count: n.file_count,
                    folder_count: n.folder_count,
                    modified: n.modified,
                    attributes: n.attributes,
                    is_reparse: n.is_reparse,
                    is_cloud_offline: n.is_cloud_offline,
                    is_compressed: n.is_compressed,
                },
            );
            for &cid in &n.children {
                stack.push(cid);
            }
        }
        out
    }

    #[test]
    fn cache_key_is_deterministic_and_case_insensitive() {
        let k1 = cache_key_for_path(Path::new(r"C:\Users\Alice\Projects\"));
        let k2 = cache_key_for_path(Path::new(r"c:/users/alice/projects"));
        let k3 = cache_key_for_path(Path::new(r"\\?\C:\USERS\ALICE\PROJECTS"));
        assert_eq!(k1.len(), 16);
        assert!(k1.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(k1, k2);
        assert_eq!(k1, k3);

        let r1 = cache_key_for_path(Path::new("C:"));
        let r2 = cache_key_for_path(Path::new(r"c:\"));
        assert_eq!(r1, r2);
        assert_ne!(k1, r1);
    }

    #[test]
    fn binary_cache_roundtrip_single_folder_with_unicode_and_arabic_names() {
        let dir = tempdir().expect("tempdir");
        let cache_path = dir.path().join("single.bbcache");

        let stats = ScanStats {
            elapsed_ms: 42,
            engine: ScanEngineKind::NtfsMft,
            cluster_size: 4096,
            fs_name: "NTFS".to_string(),
            drive_total_bytes: 1_000_000_000_000,
            drive_free_bytes: 345_678_901_234,
            error_count: 2,
            root_path: PathBuf::from(r"C:\المشاريع"),
            is_partial: false,
        };
        let mut tree = ScanTree::new(PathBuf::from(r"C:\المشاريع"), stats);
        let d_ar = tree.add_node(
            tree.root,
            make_test_dir("تقارير_٢٠٢٦", 1_700_000_100, false),
        );
        let d_link = tree.add_node(
            tree.root,
            make_test_dir("junction_日本語", 1_700_000_050, true),
        );
        tree.add_node(
            d_ar,
            make_test_file(
                "بيانات_كبيرة.bin",
                123_456,
                126_976,
                1_700_000_200,
                FILE_ATTR_ARCHIVE | FILE_ATTR_READONLY,
                false,
                false,
            ),
        );
        tree.add_node(
            d_ar,
            make_test_file(
                "compressed_سحاب.dat",
                65_536,
                16_384,
                1_700_000_300,
                FILE_ATTR_COMPRESSED | FILE_ATTR_HIDDEN,
                true,
                false,
            ),
        );
        tree.add_node(
            tree.root,
            make_test_file(
                "cloud_placeholder.mkv",
                9_876_543_210,
                0,
                1_699_000_000,
                FILE_ATTR_OFFLINE | FILE_ATTR_RECALL_ON_DATA_ACCESS,
                false,
                true,
            ),
        );
        let _ = d_link;

        tree.recompute_aggregates();
        tree.sort_children(SortColumn::Allocated, SortDir::Desc);
        tree.analytics = scanner::compute_analytics(&tree);

        let checkpoints = vec![UsnCheckpoint {
            volume_letter: b'C',
            journal_id: 0x01DA_BEEF_CAFE_1234,
            next_usn: 987_654_320,
        }];

        save_cached_scan_to_path(&cache_path, &tree, &checkpoints).expect("save cache");
        assert!(cache_path.exists());
        assert!(!temp_path_for(&cache_path).exists());

        let loaded = load_cached_scan_from_path(&cache_path).expect("load cache");
        assert_eq!(loaded.checkpoints, checkpoints);
        assert!(loaded.saved_at_unix > 0);
        assert_eq!(loaded.tree.root_path, tree.root_path);
        assert!(!loaded.tree.is_virtual_root);
        assert_eq!(loaded.tree.virtual_mount_paths, tree.virtual_mount_paths);
        assert_eq!(loaded.tree.stats.engine, tree.stats.engine);
        assert_eq!(loaded.tree.stats.cluster_size, tree.stats.cluster_size);
        assert_eq!(loaded.tree.stats.fs_name, tree.stats.fs_name);
        assert_eq!(
            loaded.tree.stats.drive_total_bytes,
            tree.stats.drive_total_bytes
        );
        assert_eq!(
            loaded.tree.stats.drive_free_bytes,
            tree.stats.drive_free_bytes
        );
        assert_eq!(loaded.tree.stats.error_count, tree.stats.error_count);
        assert_eq!(loaded.tree.nodes.len(), tree.nodes.len());
        assert_eq!(snapshot_tree(&loaded.tree), snapshot_tree(&tree));
        assert_eq!(
            loaded.tree.analytics.top_files.len(),
            tree.analytics.top_files.len()
        );
        assert_eq!(
            loaded.tree.analytics.extensions.len(),
            tree.analytics.extensions.len()
        );
    }

    #[test]
    fn binary_cache_roundtrip_virtual_all_disks_tree() {
        let dir = tempdir().expect("tempdir");
        let cache_path = dir.path().join(format!("{ALL_DISKS_CACHE_KEY}.bbcache"));

        let drives = vec![
            DriveInfo {
                letter: 'C',
                path: PathBuf::from(r"C:\"),
                label: "نظام التشغيل".to_string(),
                fs_name: "NTFS".to_string(),
                total_bytes: 512_000_000_000,
                free_bytes: 120_000_000_000,
                cluster_size: 4096,
            },
            DriveInfo {
                letter: 'D',
                path: PathBuf::from(r"D:\"),
                label: "Games & Media".to_string(),
                fs_name: "NTFS".to_string(),
                total_bytes: 2_000_000_000_000,
                free_bytes: 800_000_000_000,
                cluster_size: 4096,
            },
        ];

        let mut tree = ScanTree::new_virtual_root(&drives);
        tree.stats.is_partial = false;
        let c_id = tree.find_by_path(Path::new(r"C:\")).unwrap();
        let d_id = tree.find_by_path(Path::new(r"D:\")).unwrap();

        let users = tree.add_node(c_id, make_test_dir("Users", 1_710_000_000, false));
        tree.add_node(
            users,
            make_test_file(
                "وثيقة.pdf",
                40_960,
                40_960,
                1_710_000_500,
                FILE_ATTR_ARCHIVE,
                false,
                false,
            ),
        );
        let games = tree.add_node(d_id, make_test_dir("الألعاب", 1_710_001_000, false));
        tree.add_node(
            games,
            make_test_file(
                "archive_🎮.pak",
                4_096_000,
                4_096_000,
                1_710_002_000,
                FILE_ATTR_ARCHIVE,
                false,
                false,
            ),
        );

        tree.recompute_aggregates();
        tree.sort_children(SortColumn::Allocated, SortDir::Desc);
        tree.analytics = scanner::compute_analytics(&tree);

        let checkpoints = vec![
            UsnCheckpoint {
                volume_letter: b'C',
                journal_id: 111,
                next_usn: 222_222,
            },
            UsnCheckpoint {
                volume_letter: b'D',
                journal_id: 333,
                next_usn: 444_444,
            },
        ];

        save_cached_scan_to_path(&cache_path, &tree, &checkpoints).expect("save virtual cache");
        let loaded = load_cached_scan_from_path(&cache_path).expect("load virtual cache");

        assert!(loaded.tree.is_virtual_root);
        assert_eq!(loaded.checkpoints, checkpoints);
        assert_eq!(loaded.tree.virtual_mount_paths.len(), 2);
        assert_eq!(snapshot_tree(&loaded.tree), snapshot_tree(&tree));

        // Verify virtual path resolution still works after reload.
        let pdf_id = loaded
            .tree
            .find_by_path(Path::new(r"C:\Users\وثيقة.pdf"))
            .expect("pdf found");
        assert_eq!(
            loaded.tree.full_path(pdf_id),
            PathBuf::from(r"C:\Users\وثيقة.pdf")
        );
        let pak_id = loaded
            .tree
            .find_by_path(Path::new(r"d:\الألعاب\archive_🎮.pak"))
            .expect("pak found");
        assert_eq!(loaded.tree.nodes[pak_id].size, 4_096_000);
    }

    #[test]
    fn corrupted_or_truncated_cache_returns_none_without_panicking() {
        let dir = tempdir().expect("tempdir");
        let valid_path = dir.path().join("valid.bbcache");

        let mut tree = ScanTree::new(PathBuf::from(r"C:\Test"), ScanStats::default());
        tree.add_node(
            tree.root,
            make_test_file("hello.txt", 1024, 4096, 1_700_000_000, 0, false, false),
        );
        tree.recompute_aggregates();
        save_cached_scan_to_path(&valid_path, &tree, &[]).expect("save");
        let good_bytes = fs::read(&valid_path).expect("read good cache");
        assert!(good_bytes.len() > 20);

        // 1. Missing file
        assert!(load_cached_scan_from_path(&dir.path().join("missing.bbcache")).is_none());

        // 2. Empty file
        let empty = dir.path().join("empty.bbcache");
        fs::write(&empty, b"").unwrap();
        assert!(load_cached_scan_from_path(&empty).is_none());

        // 3. Bad magic
        let bad_magic = dir.path().join("bad_magic.bbcache");
        let mut flipped = good_bytes.clone();
        flipped[0] = b'X';
        fs::write(&bad_magic, &flipped).unwrap();
        assert!(load_cached_scan_from_path(&bad_magic).is_none());

        // 4. Unsupported version
        let bad_ver = dir.path().join("bad_ver.bbcache");
        let mut v99 = good_bytes.clone();
        v99[4..8].copy_from_slice(&99u32.to_le_bytes());
        fs::write(&bad_ver, &v99).unwrap();
        assert!(load_cached_scan_from_path(&bad_ver).is_none());

        // 5. Truncated at multiple offsets
        for cut in [1, 4, 8, 16, good_bytes.len() / 2, good_bytes.len() - 1] {
            let trunc = dir.path().join(format!("trunc_{cut}.bbcache"));
            fs::write(&trunc, &good_bytes[..cut]).unwrap();
            assert!(
                load_cached_scan_from_path(&trunc).is_none(),
                "expected None for truncation at {cut}"
            );
        }

        // 6. Trailing garbage bytes
        let trailing = dir.path().join("trailing.bbcache");
        let mut with_extra = good_bytes.clone();
        with_extra.push(0xFF);
        fs::write(&trailing, &with_extra).unwrap();
        assert!(load_cached_scan_from_path(&trailing).is_none());

        // 7. Cache budget eviction test
        let budget_dir = dir.path().join("budget");
        fs::create_dir_all(&budget_dir).unwrap();
        let f1 = budget_dir.join("old.bbcache");
        let f2 = budget_dir.join("new.bbcache");
        save_cached_scan_to_path(&f1, &tree, &[]).expect("save f1");
        std::thread::sleep(std::time::Duration::from_millis(25));
        save_cached_scan_to_path(&f2, &tree, &[]).expect("save f2");
        let single_len = fs::metadata(&f2).unwrap().len();
        assert_eq!(cache_total_bytes_in_dir(&budget_dir), single_len * 2);
        let evicted = enforce_cache_budget_in_dir(&budget_dir, single_len, Some(&f2)).unwrap();
        assert_eq!(evicted, 1);
        assert!(!f1.exists());
        assert!(f2.exists());
        let cleared = clear_cache_in_dir(&budget_dir).unwrap();
        assert_eq!(cleared, 1);
        assert_eq!(cache_total_bytes_in_dir(&budget_dir), 0);
    }

    #[test]
    fn apply_changed_dirs_matches_fresh_full_scan_exactly() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();

        // Initial filesystem layout
        fs::create_dir_all(root.join("alpha/sub")).unwrap();
        fs::create_dir_all(root.join("beta")).unwrap();
        fs::create_dir_all(root.join("to_delete/inner")).unwrap();
        fs::write(root.join("keep_root.txt"), b"unchanged root file").unwrap();
        fs::write(root.join("alpha/modify_me.bin"), vec![1u8; 4_096]).unwrap();
        fs::write(root.join("alpha/delete_me.txt"), b"goodbye").unwrap();
        fs::write(root.join("alpha/sub/stay.dat"), vec![2u8; 8_192]).unwrap();
        fs::write(root.join("beta/stable.log"), b"beta stays untouched").unwrap();
        fs::write(root.join("to_delete/inner/gone.bin"), vec![3u8; 12_288]).unwrap();

        // 1. Initial scan
        let mut tree =
            scanner::scan_path_win32(root, ScanProgress::new()).expect("initial full scan");

        // 2. Mutate filesystem:
        //    - modify 1 file (size + mtime change)
        //    - add 1 brand-new file
        //    - add 1 brand-new nested subfolder with files
        //    - delete 1 file
        //    - delete 1 entire subfolder
        fs::write(root.join("alpha/modify_me.bin"), vec![9u8; 20_480]).unwrap();
        fs::write(root.join("alpha/brand_new.txt"), b"freshly added file").unwrap();
        fs::create_dir_all(root.join("alpha/new_nested/deep")).unwrap();
        fs::write(root.join("alpha/new_nested/top.bin"), vec![7u8; 5_000]).unwrap();
        fs::write(root.join("alpha/new_nested/deep/leaf.txt"), b"deep leaf").unwrap();
        fs::remove_file(root.join("alpha/delete_me.txt")).unwrap();
        fs::remove_dir_all(root.join("to_delete")).unwrap();

        // 3. Apply incremental delta on the changed parent directories
        let changed_dirs = vec![
            root.to_path_buf(),
            root.join("alpha"),
            // Also include newly created descendant & deleted dir to verify deduplication & pruning
            root.join("alpha/new_nested/deep"),
            root.join("to_delete"),
        ];
        let patched = apply_changed_dirs_to_tree(&mut tree, &changed_dirs);
        assert!(patched >= 2);

        // 4. Fresh full scan for ground truth comparison
        let fresh = scanner::scan_path_win32(root, ScanProgress::new()).expect("fresh full scan");

        assert_eq!(tree.nodes.len(), fresh.nodes.len());
        assert_eq!(tree.root_node().size, fresh.root_node().size);
        assert_eq!(tree.root_node().allocated, fresh.root_node().allocated);
        assert_eq!(tree.root_node().file_count, fresh.root_node().file_count);
        assert_eq!(
            tree.root_node().folder_count,
            fresh.root_node().folder_count
        );
        assert_eq!(snapshot_tree(&tree), snapshot_tree(&fresh));

        // Analytics must also match (no leaked deleted files or missing new files)
        assert_eq!(
            tree.analytics.top_files.len(),
            fresh.analytics.top_files.len()
        );
        let patched_top: Vec<(&str, u64, u64)> = tree
            .analytics
            .top_files
            .iter()
            .map(|f| (f.name.as_str(), f.size, f.allocated))
            .collect();
        let fresh_top: Vec<(&str, u64, u64)> = fresh
            .analytics
            .top_files
            .iter()
            .map(|f| (f.name.as_str(), f.size, f.allocated))
            .collect();
        assert_eq!(patched_top, fresh_top);

        let patched_exts: Vec<(&str, u64, u64, u64)> = tree
            .analytics
            .extensions
            .iter()
            .map(|e| (e.extension.as_str(), e.size, e.allocated, e.file_count))
            .collect();
        let fresh_exts: Vec<(&str, u64, u64, u64)> = fresh
            .analytics
            .extensions
            .iter()
            .map(|e| (e.extension.as_str(), e.size, e.allocated, e.file_count))
            .collect();
        assert_eq!(patched_exts, fresh_exts);
    }

    #[test]
    fn varint_zigzag_and_drive_root_extraction_edge_cases() {
        for val in [
            0i64,
            1,
            -1,
            63,
            -64,
            64,
            -65,
            1_700_000_000,
            i64::MIN,
            i64::MAX,
        ] {
            let mut buf = Vec::new();
            write_zigzag_i64(&mut buf, val).unwrap();
            let mut slice = buf.as_slice();
            let decoded = read_zigzag_i64(&mut slice).unwrap();
            assert_eq!(decoded, val);
            assert!(slice.is_empty());
        }

        for val in [0u64, 1, 127, 128, 16_384, u32::MAX as u64, u64::MAX] {
            let mut buf = Vec::new();
            write_varint_u64(&mut buf, val).unwrap();
            let mut slice = buf.as_slice();
            let decoded = read_varint_u64(&mut slice).unwrap();
            assert_eq!(decoded, val);
            assert!(slice.is_empty());
        }

        assert_eq!(extract_drive_root_letter(Path::new(r"C:\")), Some(b'C'));
        assert_eq!(extract_drive_root_letter(Path::new("d:")), Some(b'D'));
        assert_eq!(extract_drive_root_letter(Path::new(r"\\?\e:\")), Some(b'E'));
        assert_eq!(extract_drive_root_letter(Path::new(r"C:\Users")), None);
        assert_eq!(
            extract_drive_root_letter(Path::new(r"\\server\share")),
            None
        );

        // Non-drive-root paths must never return a USN checkpoint.
        assert!(query_drive_checkpoint(Path::new(r"C:\Windows")).is_none());

        // Empty or mismatched checkpoints fall back cleanly to None (FullRescan).
        let mut tree = ScanTree::new(PathBuf::from(r"C:\"), ScanStats::default());
        assert!(try_apply_drive_usn_delta(&mut tree, &[], false).is_none());
        let wrong_drive = [UsnCheckpoint {
            volume_letter: b'Z',
            journal_id: 1,
            next_usn: 1,
        }];
        assert!(try_apply_drive_usn_delta(&mut tree, &wrong_drive, false).is_none());
    }

    #[test]
    fn apply_changed_dirs_handles_file_dir_type_swap() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();

        fs::write(root.join("swap_a"), b"originally a file").unwrap();
        fs::create_dir_all(root.join("swap_b")).unwrap();
        fs::write(root.join("swap_b/inner.txt"), b"inside dir").unwrap();

        let mut tree = scanner::scan_path_win32(root, ScanProgress::new()).expect("initial scan");

        // Swap: swap_a becomes a directory with a file, swap_b becomes a regular file.
        fs::remove_file(root.join("swap_a")).unwrap();
        fs::create_dir_all(root.join("swap_a")).unwrap();
        fs::write(root.join("swap_a/child.bin"), vec![5u8; 8_192]).unwrap();

        fs::remove_dir_all(root.join("swap_b")).unwrap();
        fs::write(root.join("swap_b"), b"now a regular file").unwrap();

        let patched = apply_delta_dirs(&mut tree, &[root.to_path_buf()]);
        assert_eq!(patched, 1);

        let fresh = scanner::scan_path_win32(root, ScanProgress::new()).expect("fresh scan");
        assert_eq!(tree.nodes.len(), fresh.nodes.len());
        assert_eq!(snapshot_tree(&tree), snapshot_tree(&fresh));
    }
}
