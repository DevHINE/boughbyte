use crate::model::{
    FILE_ATTR_COMPRESSED, FILE_ATTR_DIRECTORY, FILE_ATTR_OFFLINE, FILE_ATTR_RECALL_ON_DATA_ACCESS,
    FILE_ATTR_RECALL_ON_OPEN, FILE_ATTR_REPARSE_POINT, FsNode, NodeId, ScanEngineKind,
    ScanProgress, ScanStats, ScanTree, SortColumn, SortDir, filetime_to_unix_secs,
};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

const MFT_ROOT_RECORD: u64 = 5;
const FILE_SIGNATURE: &[u8; 4] = b"FILE";
const ATTR_STANDARD_INFORMATION: u32 = 0x10;
const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_DATA: u32 = 0x80;
const ATTR_END: u32 = 0xFFFF_FFFF;

const ATTR_FLAG_COMPRESSED: u16 = 0x0001;
const ATTR_FLAG_SPARSE: u16 = 0x8000;

const MFT_FLAG_IN_USE: u16 = 0x0001;
const MFT_FLAG_DIRECTORY: u16 = 0x0002;

#[cfg(windows)]
const MFT_READ_BUFFER_BYTES: usize = 16 * 1024 * 1024;
#[cfg(windows)]
const MFT_PIPELINE_DEPTH: usize = 4;
#[cfg(windows)]
const MFT_FIRST_SNAPSHOT_MS: u64 = 90;
const MFT_MIN_SNAPSHOT_INTERVAL_MS: u64 = 110;
const MFT_MEDIUM_SNAPSHOT_INTERVAL_MS: u64 = 220;
const MFT_LARGE_SNAPSHOT_INTERVAL_MS: u64 = 340;
const MFT_MAX_SNAPSHOT_INTERVAL_MS: u64 = 450;
#[cfg(windows)]
const MFT_PROGRESS_FLUSH_STRIDE: usize = 256;

#[inline]
fn utf16_to_string_fast(slice: &[u16]) -> String {
    if slice.iter().all(|&c| c < 0x80) {
        let mut s = String::with_capacity(slice.len());
        for &c in slice {
            s.push(c as u8 as char);
        }
        s
    } else {
        String::from_utf16_lossy(slice)
    }
}

#[inline]
fn adaptive_mft_snapshot_delay(node_count: usize, build_ms: u64) -> u64 {
    let adaptive_min = if node_count >= 250_000 {
        MFT_LARGE_SNAPSHOT_INTERVAL_MS
    } else if node_count >= 50_000 {
        MFT_MEDIUM_SNAPSHOT_INTERVAL_MS
    } else {
        MFT_MIN_SNAPSHOT_INTERVAL_MS
    };
    build_ms
        .saturating_mul(2)
        .clamp(adaptive_min, MFT_MAX_SNAPSHOT_INTERVAL_MS)
}

#[derive(Debug, Clone)]
pub(crate) struct MftNameLink {
    pub parent_ref: u64,
    pub name: String,
    pub namespace: u8,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedMftRecord {
    pub record_num: u64,
    pub base_record_ref: u64,
    pub is_dir: bool,
    pub size: u64,
    pub allocated: u64,
    pub has_data: bool,
    pub modified: i64,
    pub attributes: u32,
    pub is_compressed: bool,
    pub is_reparse: bool,
    pub is_cloud_offline: bool,
    pub links: Vec<MftNameLink>,
    /// Data runs parsed from unnamed `$DATA` attribute (only captured when requested, e.g. record #0).
    pub data_runs: Vec<(i64, u64)>,
}

/// Applies the NTFS Update Sequence Array (USA) fixup to an in-memory MFT record buffer.
pub(crate) fn apply_usa_fixup(record: &mut [u8], sector_size: usize) -> bool {
    if record.len() < 48 || sector_size < 2 || &record[0..4] != FILE_SIGNATURE {
        return false;
    }
    let usa_offset = u16::from_le_bytes([record[4], record[5]]) as usize;
    let usa_count = u16::from_le_bytes([record[6], record[7]]) as usize;

    if usa_count < 2 || usa_offset + usa_count * 2 > record.len() {
        return false;
    }
    let usn0 = record[usa_offset];
    let usn1 = record[usa_offset + 1];

    for i in 1..usa_count {
        let sector_end = i * sector_size;
        if sector_end > record.len() {
            break;
        }
        let fix_pos = sector_end - 2;
        if record[fix_pos] != usn0 || record[fix_pos + 1] != usn1 {
            return false;
        }
        record[fix_pos] = record[usa_offset + i * 2];
        record[fix_pos + 1] = record[usa_offset + i * 2 + 1];
    }
    true
}

/// Decodes NTFS non-resident data runs into `(lcn, cluster_count)` pairs.
/// Sparse runs (offset size == 0) have `lcn = -1` and are skipped.
pub(crate) fn decode_data_runs(runs: &[u8]) -> Vec<(i64, u64)> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    let mut cur_lcn: i64 = 0;

    while pos < runs.len() {
        let header = runs[pos];
        if header == 0 {
            break;
        }
        pos += 1;
        let len_bytes = (header & 0x0F) as usize;
        let off_bytes = ((header >> 4) & 0x0F) as usize;
        if len_bytes == 0
            || len_bytes > 8
            || off_bytes > 8
            || pos + len_bytes + off_bytes > runs.len()
        {
            break;
        }

        let mut cluster_count = 0u64;
        for i in 0..len_bytes {
            cluster_count |= (runs[pos + i] as u64) << (i * 8);
        }
        pos += len_bytes;

        if off_bytes == 0 {
            // Sparse extent (no physical LCN on disk).
            continue;
        }

        let mut raw_off = 0i64;
        for i in 0..off_bytes {
            raw_off |= (runs[pos + i] as i64) << (i * 8);
        }
        // Sign-extend if MSB of the last byte is set.
        if off_bytes < 8 && (runs[pos + off_bytes - 1] & 0x80) != 0 {
            raw_off |= !0i64 << (off_bytes * 8);
        }
        pos += off_bytes;

        cur_lcn = cur_lcn.saturating_add(raw_off);
        if cur_lcn >= 0 && cluster_count > 0 {
            out.push((cur_lcn, cluster_count));
        }
    }
    out
}

/// Parses a single raw NTFS `FILE` record in place (applying USA fixup first).
/// Returns `None` if the record is unused, invalid, or corrupt.
pub(crate) fn parse_mft_record(
    record: &mut [u8],
    record_num: u64,
    sector_size: usize,
    capture_data_runs: bool,
) -> Option<ParsedMftRecord> {
    if !apply_usa_fixup(record, sector_size) {
        return None;
    }

    let first_attr_offset = u16::from_le_bytes([record[20], record[21]]) as usize;
    let flags = u16::from_le_bytes([record[22], record[23]]);
    if (flags & MFT_FLAG_IN_USE) == 0 {
        return None;
    }

    let used_size = (u32::from_le_bytes([record[24], record[25], record[26], record[27]]) as usize)
        .min(record.len());
    let base_record_ref =
        u64::from_le_bytes(record[32..40].try_into().ok()?) & 0x0000_FFFF_FFFF_FFFF;

    let is_dir = (flags & MFT_FLAG_DIRECTORY) != 0;
    let mut size = 0u64;
    let mut allocated = 0u64;
    let mut has_data = false;
    let mut modified = 0i64;
    let mut attributes = if is_dir { FILE_ATTR_DIRECTORY } else { 0 };
    let mut is_compressed = false;
    let mut links: Vec<MftNameLink> = Vec::with_capacity(2);
    let mut fn_fallback_size = 0u64;
    let mut fn_fallback_alloc = 0u64;
    let mut data_runs = Vec::new();
    let mut utf16_stack = [0u16; 255];

    let mut pos = first_attr_offset;
    while pos + 16 <= used_size {
        let attr_type = u32::from_le_bytes(record[pos..pos + 4].try_into().ok()?);
        if attr_type == ATTR_END || attr_type == 0 {
            break;
        }
        let attr_len = u32::from_le_bytes(record[pos + 4..pos + 8].try_into().ok()?) as usize;
        if attr_len < 16 || pos + attr_len > record.len() {
            break;
        }

        let non_resident = record[pos + 8] != 0;
        let name_len = record[pos + 9] as usize;
        let attr_flags = u16::from_le_bytes([record[pos + 12], record[pos + 13]]);

        match attr_type {
            ATTR_STANDARD_INFORMATION if !non_resident && pos + 24 <= record.len() => {
                let val_len =
                    u32::from_le_bytes(record[pos + 16..pos + 20].try_into().ok()?) as usize;
                let val_off =
                    pos + u16::from_le_bytes([record[pos + 20], record[pos + 21]]) as usize;
                if val_len >= 36 && val_off + 36 <= pos + attr_len {
                    let mod_ft =
                        u64::from_le_bytes(record[val_off + 8..val_off + 16].try_into().ok()?);
                    modified = filetime_to_unix_secs(mod_ft);
                    let dos_attrs =
                        u32::from_le_bytes(record[val_off + 32..val_off + 36].try_into().ok()?);
                    attributes |= dos_attrs;
                }
            }
            ATTR_FILE_NAME if !non_resident && pos + 24 <= record.len() => {
                let val_len =
                    u32::from_le_bytes(record[pos + 16..pos + 20].try_into().ok()?) as usize;
                let val_off =
                    pos + u16::from_le_bytes([record[pos + 20], record[pos + 21]]) as usize;
                if val_len >= 66 && val_off + 66 <= pos + attr_len {
                    let parent_ref =
                        u64::from_le_bytes(record[val_off..val_off + 8].try_into().ok()?)
                            & 0x0000_FFFF_FFFF_FFFF;
                    if modified == 0 {
                        let fn_mod_ft =
                            u64::from_le_bytes(record[val_off + 16..val_off + 24].try_into().ok()?);
                        modified = filetime_to_unix_secs(fn_mod_ft);
                    }
                    fn_fallback_alloc =
                        u64::from_le_bytes(record[val_off + 40..val_off + 48].try_into().ok()?);
                    fn_fallback_size =
                        u64::from_le_bytes(record[val_off + 48..val_off + 56].try_into().ok()?);
                    let fn_flags =
                        u32::from_le_bytes(record[val_off + 56..val_off + 60].try_into().ok()?);
                    attributes |= fn_flags & 0x00FF_FFFF;

                    let name_chars = record[val_off + 64] as usize;
                    let namespace = record[val_off + 65];
                    let name_start = val_off + 66;
                    let name_byte_len = name_chars * 2;
                    if name_chars > 0
                        && name_chars <= utf16_stack.len()
                        && name_start + name_byte_len <= pos + attr_len
                    {
                        for (dst, chunk) in utf16_stack[..name_chars].iter_mut().zip(
                            record[name_start..name_start + name_byte_len]
                                .as_chunks::<2>()
                                .0,
                        ) {
                            *dst = u16::from_le_bytes([chunk[0], chunk[1]]);
                        }
                        let name = utf16_to_string_fast(&utf16_stack[..name_chars]);
                        upsert_name_link(
                            &mut links,
                            MftNameLink {
                                parent_ref,
                                name,
                                namespace,
                            },
                        );
                    }
                }
            }
            ATTR_DATA if name_len == 0 => {
                if !non_resident {
                    if pos + 20 <= record.len() {
                        let val_len =
                            u32::from_le_bytes(record[pos + 16..pos + 20].try_into().ok()?) as u64;
                        size = val_len;
                        // MFT-resident files consume 0 cluster allocation.
                        allocated = 0;
                        has_data = true;
                    }
                } else if pos + 64 <= record.len() {
                    let lowest_vcn =
                        u64::from_le_bytes(record[pos + 16..pos + 24].try_into().ok()?);
                    if capture_data_runs {
                        let run_off =
                            u16::from_le_bytes([record[pos + 32], record[pos + 33]]) as usize;
                        if run_off >= 64 && pos + run_off < pos + attr_len {
                            data_runs
                                .extend(decode_data_runs(&record[pos + run_off..pos + attr_len]));
                        }
                    }
                    if lowest_vcn == 0 {
                        let alloc_size =
                            u64::from_le_bytes(record[pos + 40..pos + 48].try_into().ok()?);
                        let real_size =
                            u64::from_le_bytes(record[pos + 48..pos + 56].try_into().ok()?);
                        let compressed_or_sparse =
                            (attr_flags & (ATTR_FLAG_COMPRESSED | ATTR_FLAG_SPARSE)) != 0;
                        let phys_alloc = if compressed_or_sparse && attr_len >= 72 {
                            u64::from_le_bytes(record[pos + 64..pos + 72].try_into().ok()?)
                        } else {
                            alloc_size
                        };
                        if (attr_flags & ATTR_FLAG_COMPRESSED) != 0 {
                            is_compressed = true;
                        }
                        size = real_size;
                        allocated = phys_alloc;
                        has_data = true;
                    }
                }
            }
            _ => {}
        }

        pos += attr_len;
    }

    if !is_dir
        && !has_data
        && base_record_ref == 0
        && (fn_fallback_size > 0 || fn_fallback_alloc > 0)
    {
        size = fn_fallback_size;
        allocated = fn_fallback_alloc;
    }

    let is_reparse = (attributes & FILE_ATTR_REPARSE_POINT) != 0;
    let is_cloud_offline = (attributes
        & (FILE_ATTR_OFFLINE | FILE_ATTR_RECALL_ON_DATA_ACCESS | FILE_ATTR_RECALL_ON_OPEN))
        != 0;
    is_compressed = is_compressed || (attributes & FILE_ATTR_COMPRESSED) != 0;

    if is_cloud_offline {
        allocated = 0;
    }

    Some(ParsedMftRecord {
        record_num,
        base_record_ref,
        is_dir,
        size: if is_dir { 0 } else { size },
        allocated: if is_dir { 0 } else { allocated },
        has_data,
        modified,
        attributes,
        is_compressed,
        is_reparse,
        is_cloud_offline,
        links,
        data_runs,
    })
}

/// Inserts or upgrades a `$FILE_NAME` link for the same parent, preferring Win32 (1) / Win32+DOS (3) / POSIX (0)
/// over DOS 8.3 (2) names. Hardlinks in distinct parents are preserved as separate entries.
fn upsert_name_link(links: &mut Vec<MftNameLink>, candidate: MftNameLink) {
    let rank = |ns: u8| match ns {
        3 => 4, // Win32 & DOS
        1 => 3, // Win32
        0 => 2, // POSIX
        _ => 1, // DOS 8.3
    };
    if let Some(existing) = links
        .iter_mut()
        .find(|l| l.parent_ref == candidate.parent_ref)
    {
        if rank(candidate.namespace) > rank(existing.namespace) {
            *existing = candidate;
        }
    } else {
        links.push(candidate);
    }
}

/// Builds a `ScanTree` from a HashMap of parsed MFT records starting at `root_path`.
/// Deduplicates hardlink physical allocation by MFT record number so disk usage is never double-counted.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn build_tree_from_mft(
    mut records: HashMap<u64, ParsedMftRecord>,
    extensions: Vec<ParsedMftRecord>,
    root_path: &Path,
    stats: ScanStats,
) -> Result<ScanTree, String> {
    // Merge extension MFT records into their base records (for files with $ATTRIBUTE_LIST).
    for ext in extensions {
        if let Some(base) = records.get_mut(&ext.base_record_ref) {
            merge_extension_into_base(base, ext);
        }
    }

    // Build parent -> Vec<(child_record_num, display_name)> map.
    let mut children_map: HashMap<u64, Vec<(u64, String)>> =
        HashMap::with_capacity(records.len() / 8 + 16);
    for rec in records.values() {
        // Skip NTFS internal metafiles (records 0..16 except root record #5).
        if rec.record_num < 16 {
            continue;
        }
        for link in &rec.links {
            if link.parent_ref == rec.record_num {
                continue;
            }
            children_map
                .entry(link.parent_ref)
                .or_default()
                .push((rec.record_num, link.name.clone()));
        }
    }

    let target_record = resolve_target_mft_record_with(
        &children_map,
        |rec_id| records.get(&rec_id).is_some_and(|r| r.is_reparse),
        root_path,
    )?;

    let mut tree = ScanTree::new(root_path.to_path_buf(), stats);
    let mut allocated_seen: HashSet<u64> = HashSet::with_capacity(records.len());
    let mut visited_dirs: HashSet<u64> = HashSet::new();
    visited_dirs.insert(target_record);

    let mut stack: Vec<(NodeId, u64)> = vec![(tree.root, target_record)];
    while let Some((parent_node_id, parent_mft)) = stack.pop() {
        let Some(children) = children_map.get(&parent_mft) else {
            continue;
        };
        for (child_mft, name) in children {
            let Some(rec) = records.get(child_mft) else {
                continue;
            };

            if rec.is_dir {
                let node = FsNode {
                    id: 0,
                    parent: Some(parent_node_id),
                    name: name.clone(),
                    is_dir: true,
                    size: 0,
                    allocated: 0,
                    file_count: 0,
                    folder_count: 0,
                    modified: rec.modified,
                    attributes: rec.attributes,
                    is_reparse: rec.is_reparse,
                    is_cloud_offline: rec.is_cloud_offline,
                    is_compressed: rec.is_compressed,
                    children: Vec::new(),
                };
                let new_id = tree.add_node(parent_node_id, node);
                // Do not descend into reparse directories or previously visited dirs (loop guard).
                if !rec.is_reparse && visited_dirs.insert(*child_mft) {
                    stack.push((new_id, *child_mft));
                }
            } else {
                // Hardlink deduplication: count physical allocated bytes only on the first MFT link seen.
                let first_link = allocated_seen.insert(*child_mft);
                let allocated = if first_link { rec.allocated } else { 0 };
                let node = FsNode {
                    id: 0,
                    parent: Some(parent_node_id),
                    name: name.clone(),
                    is_dir: false,
                    size: rec.size,
                    allocated,
                    file_count: 1,
                    folder_count: 0,
                    modified: rec.modified,
                    attributes: rec.attributes,
                    is_reparse: rec.is_reparse,
                    is_cloud_offline: rec.is_cloud_offline,
                    is_compressed: rec.is_compressed,
                    children: Vec::new(),
                };
                tree.add_node(parent_node_id, node);
            }
        }
    }

    Ok(tree)
}

fn merge_extension_into_base(base: &mut ParsedMftRecord, ext: ParsedMftRecord) {
    for link in ext.links {
        upsert_name_link(&mut base.links, link);
    }
    if !base.is_dir && ext.has_data && !base.has_data {
        base.size = ext.size;
        base.allocated = if base.is_cloud_offline {
            0
        } else {
            ext.allocated
        };
        base.has_data = true;
    }
    base.is_compressed |= ext.is_compressed;
    base.is_reparse |= ext.is_reparse;
    base.is_cloud_offline |= ext.is_cloud_offline;
    if base.is_cloud_offline {
        base.allocated = 0;
    }
}

/// Merges extension MFT records into `records` while incrementally patching an already-built
/// `live_children` adjacency map so streaming MFT scans avoid rebuilding the full map from scratch.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn merge_extensions_with_live_children(
    records: &mut [Option<ParsedMftRecord>],
    extensions: Vec<ParsedMftRecord>,
    live_children: &mut HashMap<u64, Vec<(u64, String)>>,
) {
    for ext in extensions {
        let Some(Some(base)) = records.get_mut(ext.base_record_ref as usize) else {
            continue;
        };
        let has_ext_links = !ext.links.is_empty();
        if has_ext_links && base.record_num >= 16 {
            let rec_num = base.record_num;
            for old_link in &base.links {
                if old_link.parent_ref != rec_num
                    && let Some(siblings) = live_children.get_mut(&old_link.parent_ref)
                {
                    siblings.retain(|(cid, _)| *cid != rec_num);
                }
            }
            merge_extension_into_base(base, ext);
            for link in &base.links {
                if link.parent_ref != rec_num {
                    live_children
                        .entry(link.parent_ref)
                        .or_default()
                        .push((rec_num, link.name.clone()));
                }
            }
        } else {
            merge_extension_into_base(base, ext);
        }
    }
}

pub(crate) struct MftStreamState<'a, F> {
    pub started: Instant,
    pub emit_snapshots: bool,
    pub next_snapshot_ms: u64,
    pub on_snapshot: &'a F,
}

/// Dense-vector MFT tree assembly with zero-hash lookups and optional progressive snapshot streaming.
pub(crate) fn build_tree_from_dense_mft<F>(
    records: &mut [Option<ParsedMftRecord>],
    extensions: Vec<ParsedMftRecord>,
    root_path: &Path,
    stats: ScanStats,
    stream: &mut MftStreamState<'_, F>,
) -> Result<ScanTree, String>
where
    F: Fn(ScanTree) + Send + Sync,
{
    for ext in extensions {
        if let Some(Some(base)) = records.get_mut(ext.base_record_ref as usize) {
            merge_extension_into_base(base, ext);
        }
    }

    let mut children_map: HashMap<u64, Vec<(u64, String)>> =
        HashMap::with_capacity((records.len() / 8).max(16));
    let mut active_count = 0usize;
    for rec in records.iter().flatten() {
        if rec.record_num < 16 {
            continue;
        }
        active_count += 1;
        for link in &rec.links {
            if link.parent_ref == rec.record_num {
                continue;
            }
            children_map
                .entry(link.parent_ref)
                .or_default()
                .push((rec.record_num, link.name.clone()));
        }
    }

    assemble_tree_from_dense(
        records,
        &children_map,
        root_path,
        stats,
        active_count,
        stream,
    )
}

fn assemble_tree_from_dense<F>(
    records: &[Option<ParsedMftRecord>],
    children_map: &HashMap<u64, Vec<(u64, String)>>,
    root_path: &Path,
    stats: ScanStats,
    estimated_nodes: usize,
    stream: &mut MftStreamState<'_, F>,
) -> Result<ScanTree, String>
where
    F: Fn(ScanTree) + Send + Sync,
{
    let target_record = resolve_target_mft_record_with(
        children_map,
        |rec_id| {
            records
                .get(rec_id as usize)
                .and_then(|o| o.as_ref())
                .is_some_and(|r| r.is_reparse)
        },
        root_path,
    )?;

    let mut tree = ScanTree::new(root_path.to_path_buf(), stats);
    if estimated_nodes > 16 {
        tree.nodes.reserve(estimated_nodes.min(2_500_000));
    }

    let rec_len = records.len();
    let mut allocated_seen = vec![false; rec_len];
    let mut visited_dirs = vec![false; rec_len];
    if (target_record as usize) < rec_len {
        visited_dirs[target_record as usize] = true;
    }

    let mut stack: Vec<(NodeId, u64)> = Vec::with_capacity(1024);
    stack.push((tree.root, target_record));
    let mut dirs_processed = 0usize;

    while let Some((parent_node_id, parent_mft)) = stack.pop() {
        let Some(children) = children_map.get(&parent_mft) else {
            continue;
        };
        for (child_mft, name) in children {
            let idx = *child_mft as usize;
            let Some(rec) = records.get(idx).and_then(|o| o.as_ref()) else {
                continue;
            };

            if rec.is_dir {
                let node = FsNode {
                    id: 0,
                    parent: Some(parent_node_id),
                    name: name.clone(),
                    is_dir: true,
                    size: 0,
                    allocated: 0,
                    file_count: 0,
                    folder_count: 0,
                    modified: rec.modified,
                    attributes: rec.attributes,
                    is_reparse: rec.is_reparse,
                    is_cloud_offline: rec.is_cloud_offline,
                    is_compressed: rec.is_compressed,
                    children: Vec::new(),
                };
                let new_id = tree.add_node(parent_node_id, node);
                if !rec.is_reparse && idx < rec_len && !visited_dirs[idx] {
                    visited_dirs[idx] = true;
                    stack.push((new_id, *child_mft));
                }
            } else {
                let first_link = if idx < rec_len {
                    let prev = allocated_seen[idx];
                    allocated_seen[idx] = true;
                    !prev
                } else {
                    true
                };
                let allocated = if first_link { rec.allocated } else { 0 };
                let node = FsNode {
                    id: 0,
                    parent: Some(parent_node_id),
                    name: name.clone(),
                    is_dir: false,
                    size: rec.size,
                    allocated,
                    file_count: 1,
                    folder_count: 0,
                    modified: rec.modified,
                    attributes: rec.attributes,
                    is_reparse: rec.is_reparse,
                    is_cloud_offline: rec.is_cloud_offline,
                    is_compressed: rec.is_compressed,
                    children: Vec::new(),
                };
                tree.add_node(parent_node_id, node);
            }
        }

        dirs_processed += 1;
        if stream.emit_snapshots && dirs_processed.is_multiple_of(256) && !stack.is_empty() {
            let elapsed = stream.started.elapsed().as_millis() as u64;
            if elapsed >= stream.next_snapshot_ms {
                let snap_started = Instant::now();
                let mut snap = tree.clone();
                let node_count = snap.nodes.len();
                snap.stats.elapsed_ms = elapsed;
                snap.stats.is_partial = true;
                snap.recompute_aggregates();
                snap.sort_children(SortColumn::Allocated, SortDir::Desc);
                (stream.on_snapshot)(snap);
                let build_ms = snap_started.elapsed().as_millis() as u64;
                let delay = adaptive_mft_snapshot_delay(node_count, build_ms);
                stream.next_snapshot_ms = stream
                    .started
                    .elapsed()
                    .as_millis()
                    .saturating_add(delay as u128) as u64;
            }
        }
    }

    Ok(tree)
}

fn resolve_target_mft_record_with<F>(
    children_map: &HashMap<u64, Vec<(u64, String)>>,
    is_reparse: F,
    root_path: &Path,
) -> Result<u64, String>
where
    F: Fn(u64) -> bool,
{
    let raw = root_path.to_string_lossy();
    let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let rest = if trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':' {
        trimmed[2..].trim_matches(['\\', '/'])
    } else {
        return Err("MFT scanner requires a local drive letter path".to_string());
    };

    if rest.is_empty() {
        return Ok(MFT_ROOT_RECORD);
    }

    let mut cur = MFT_ROOT_RECORD;
    for component in rest.split(['\\', '/']).filter(|s| !s.is_empty()) {
        let Some(children) = children_map.get(&cur) else {
            return Err(format!("Path component not found in MFT: {component}"));
        };
        let found = children.iter().find_map(|(cid, name)| {
            if name.eq_ignore_ascii_case(component) {
                Some(*cid)
            } else {
                None
            }
        });
        let next = found.ok_or_else(|| format!("Path component not found in MFT: {component}"))?;
        if is_reparse(next) {
            return Err("Target subpath traverses a reparse point; use Win32 scanner".to_string());
        }
        cur = next;
    }
    Ok(cur)
}

/// Direct NTFS MFT scan without intermediate snapshots.
pub fn scan_ntfs_mft(root: &Path, progress: Arc<ScanProgress>) -> Result<ScanTree, String> {
    scan_ntfs_mft_impl(root, progress, false, &|_| {})
}

/// Direct NTFS MFT scan with pipelined 16 MB aligned sequential reads, all-core parallel
/// chunk parsing, pre-allocated dense record storage, and progressive live `ScanTree` snapshots.
pub fn try_scan_mft_streaming<F>(
    root: &Path,
    progress: Arc<ScanProgress>,
    on_snapshot: F,
) -> Result<ScanTree, String>
where
    F: Fn(ScanTree) + Send + Sync,
{
    scan_ntfs_mft_impl(root, progress, true, &on_snapshot)
}

#[cfg(windows)]
fn scan_ntfs_mft_impl<F>(
    root: &Path,
    progress: Arc<ScanProgress>,
    emit_snapshots: bool,
    on_snapshot: &F,
) -> Result<ScanTree, String>
where
    F: Fn(ScanTree) + Send + Sync,
{
    use crate::scanner::shell::query_volume_info;
    use rayon::prelude::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::sync_channel;
    use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_BEGIN, FILE_FLAG_SEQUENTIAL_SCAN, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, SetFilePointerEx,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::{FSCTL_GET_NTFS_VOLUME_DATA, NTFS_VOLUME_DATA_BUFFER};
    use windows::core::PCWSTR;

    struct SendHandle(HANDLE);
    // SAFETY: Ownership of the Win32 raw volume HANDLE is transferred exclusively to the
    // dedicated sequential reader thread; no concurrent access to the handle ever occurs.
    unsafe impl Send for SendHandle {}

    struct HandleGuard(SendHandle);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0.0);
            }
        }
    }

    struct RawMftChunk {
        buf: Vec<u8>,
        parse_bytes: usize,
        base_rec_id: u64,
        record_count: usize,
    }

    let started = Instant::now();
    let drive_letter = extract_drive_letter(root)
        .ok_or_else(|| "MFT scan requires a local drive letter path".to_string())?;

    let (fs_name, _cluster_size_hint, drive_total_bytes, drive_free_bytes) =
        query_volume_info(root);
    if !fs_name.eq_ignore_ascii_case("NTFS") {
        return Err(format!("Volume {drive_letter}: is {fs_name}, not NTFS"));
    }

    let vol_path = format!(r"\\.\{drive_letter}:");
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
            FILE_FLAG_SEQUENTIAL_SCAN,
            HANDLE::default(),
        )
    }
    .map_err(|e| format!("Cannot open raw volume {vol_path} (need Administrator): {e}"))?;

    if handle == INVALID_HANDLE_VALUE {
        return Err(format!("Invalid volume handle for {vol_path}"));
    }

    let guard = HandleGuard(SendHandle(handle));

    let mut vol_data = NTFS_VOLUME_DATA_BUFFER::default();
    let mut bytes_returned = 0u32;
    unsafe {
        DeviceIoControl(
            guard.0.0,
            FSCTL_GET_NTFS_VOLUME_DATA,
            None,
            0,
            Some((&mut vol_data as *mut NTFS_VOLUME_DATA_BUFFER).cast()),
            std::mem::size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32,
            Some(&mut bytes_returned),
            None,
        )
    }
    .map_err(|e| format!("FSCTL_GET_NTFS_VOLUME_DATA failed: {e}"))?;

    let sector_size = (vol_data.BytesPerSector as usize).max(512);
    let cluster_size = (vol_data.BytesPerCluster as u64).max(sector_size as u64);
    let record_size = (vol_data.BytesPerFileRecordSegment as usize).max(1024);
    let mft_start_lcn = vol_data.MftStartLcn;
    let mft_valid_len = vol_data.MftValidDataLength.max(0) as u64;

    if mft_start_lcn < 0 || mft_valid_len < record_size as u64 {
        return Err("Invalid NTFS MFT metadata".to_string());
    }

    // Read MFT record #0 directly from MftStartLcn to decode the complete $MFT data runs (handles fragmented MFTs!).
    let mft_zero_offset = (mft_start_lcn as u64)
        .checked_mul(cluster_size)
        .ok_or_else(|| "MFT start offset overflow".to_string())?;
    let read_zero_len = record_size.max(cluster_size as usize).min(64 * 1024);
    let mut rec0_buf = vec![0u8; read_zero_len];
    unsafe {
        SetFilePointerEx(guard.0.0, mft_zero_offset as i64, None, FILE_BEGIN)
            .map_err(|e| format!("Failed seeking to MFT start: {e}"))?;
        let mut nread = 0u32;
        ReadFile(guard.0.0, Some(&mut rec0_buf), Some(&mut nread), None)
            .map_err(|e| format!("Failed reading MFT record #0: {e}"))?;
        if (nread as usize) < record_size {
            return Err("Short read on MFT record #0".to_string());
        }
    }

    let rec0 = parse_mft_record(&mut rec0_buf[..record_size], 0, sector_size, true);
    let extents: Vec<(u64, u64)> = match rec0 {
        Some(r) if !r.data_runs.is_empty() => r
            .data_runs
            .into_iter()
            .filter_map(|(lcn, cnt)| (lcn >= 0 && cnt > 0).then_some((lcn as u64, cnt)))
            .collect(),
        _ => {
            let clusters = mft_valid_len.div_ceil(cluster_size);
            vec![(mft_start_lcn as u64, clusters)]
        }
    };

    // Pre-allocate dense record table from MftValidDataLength / record_size.
    let estimated_records = (mft_valid_len / record_size as u64) as usize;
    let mut records: Vec<Option<ParsedMftRecord>> =
        Vec::with_capacity(estimated_records.min(2_500_000));
    let mut extension_records: Vec<ParsedMftRecord> =
        Vec::with_capacity((estimated_records / 64).min(65_536));
    let mut live_children: HashMap<u64, Vec<(u64, String)>> = if emit_snapshots {
        HashMap::with_capacity((estimated_records / 8).clamp(64, 250_000))
    } else {
        HashMap::new()
    };

    // 16 MB chunk buffers aligned to cluster_size, record_size, and sector_size,
    // capped to the actual MFT size on small volumes and recycled across reads.
    let align = (cluster_size as usize).max(record_size).max(sector_size);
    let target_buf_bytes = usize::try_from(mft_valid_len)
        .unwrap_or(usize::MAX)
        .min(MFT_READ_BUFFER_BYTES)
        .max(align);
    let chunk_cap = target_buf_bytes.div_ceil(align) * align;

    // Scoped all-core rayon pool for parallel MFT record parsing; dropped immediately after parsing
    // so zero background threads or idle CPU remain once the scan finishes.
    let logical_cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(8);
    let parse_threads = logical_cpus.clamp(2, 64);
    let parse_pool = rayon::ThreadPoolBuilder::new()
        .num_threads(parse_threads)
        .thread_name(|i| format!("bb-mft-{i}"))
        .build();

    let mut files_count = 0u64;
    let mut dirs_count = 0u64;
    let mut next_snapshot_ms = MFT_FIRST_SNAPSHOT_MS;

    progress.set_current_path(format!("Reading NTFS MFT on {drive_letter}:\\ ..."));

    // Pipeline raw 16 MB disk I/O (dedicated reader thread) with all-core CPU parsing (rayon pool)
    // via a bounded sync_channel(4) plus a non-blocking buffer-recycling channel.
    let reader_result: Result<(), String> = std::thread::scope(|scope| {
        let (raw_tx, raw_rx) = sync_channel::<RawMftChunk>(MFT_PIPELINE_DEPTH);
        let (buf_tx, buf_rx) = sync_channel::<Vec<u8>>(MFT_PIPELINE_DEPTH + 2);
        let reader_progress = Arc::clone(&progress);

        let reader_handle = scope.spawn(move || -> Result<(), String> {
            let _guard = guard;
            let vol_handle = _guard.0.0;
            let mut current_record_num = 0u64;
            let mut total_bytes_read = 0u64;

            for (lcn, cluster_count) in extents {
                if reader_progress.is_cancelled() || total_bytes_read >= mft_valid_len {
                    break;
                }
                let extent_bytes = cluster_count.saturating_mul(cluster_size);
                let remaining_mft = mft_valid_len.saturating_sub(total_bytes_read);
                let to_read_extent = extent_bytes.min(remaining_mft);
                let byte_offset = lcn.saturating_mul(cluster_size);

                if unsafe { SetFilePointerEx(vol_handle, byte_offset as i64, None, FILE_BEGIN) }
                    .is_err()
                {
                    return Err("Failed seeking MFT extent".to_string());
                }

                let mut extent_done = 0u64;
                while extent_done < to_read_extent && !reader_progress.is_cancelled() {
                    let mut buf = buf_rx.try_recv().unwrap_or_else(|_| vec![0u8; chunk_cap]);
                    let want = ((to_read_extent - extent_done) as usize).min(buf.len());
                    // Round up to sector boundary for raw volume reads.
                    let aligned_want = (want.div_ceil(sector_size) * sector_size).min(buf.len());

                    let mut nread = 0u32;
                    if unsafe {
                        ReadFile(
                            vol_handle,
                            Some(&mut buf[..aligned_want]),
                            Some(&mut nread),
                            None,
                        )
                    }
                    .is_err()
                        || nread == 0
                    {
                        break;
                    }

                    let valid_bytes = (nread as usize).min(want);
                    let record_count = valid_bytes / record_size;
                    if record_count == 0 {
                        break;
                    }
                    let parse_bytes = record_count * record_size;
                    let base_rec_id = current_record_num;

                    current_record_num += record_count as u64;
                    extent_done += parse_bytes as u64;
                    total_bytes_read += parse_bytes as u64;

                    let chunk = RawMftChunk {
                        buf,
                        parse_bytes,
                        base_rec_id,
                        record_count,
                    };
                    if raw_tx.send(chunk).is_err() {
                        // Consumer exited early (cancelled).
                        return Ok(());
                    }
                }
            }

            Ok(())
        });

        let sub_chunk_bytes = record_size.saturating_mul(MFT_PROGRESS_FLUSH_STRIDE);

        while let Ok(mut chunk) = raw_rx.recv() {
            if progress.is_cancelled() {
                break;
            }

            let progress_ref = &progress;
            let parse_buf = &mut chunk.buf[..chunk.parse_bytes];
            let base_rec_id = chunk.base_rec_id;
            let mut parse_fn = || {
                parse_buf
                    .par_chunks_mut(sub_chunk_bytes)
                    .enumerate()
                    .map(|(sub_idx, sub_slice)| {
                        let sub_base_id =
                            base_rec_id + (sub_idx * MFT_PROGRESS_FLUSH_STRIDE) as u64;
                        let sub_count = sub_slice.len() / record_size;
                        let mut out = Vec::with_capacity(sub_count);
                        let mut local_files = 0u64;
                        let mut local_dirs = 0u64;
                        let mut local_bytes = 0u64;

                        for (i, slot) in sub_slice.chunks_exact_mut(record_size).enumerate() {
                            let parsed_opt =
                                parse_mft_record(slot, sub_base_id + i as u64, sector_size, false);
                            if let Some(ref parsed) = parsed_opt
                                && parsed.base_record_ref == 0
                                && parsed.record_num >= 16
                            {
                                if parsed.is_dir {
                                    local_dirs += 1;
                                } else {
                                    local_files += 1;
                                    local_bytes = local_bytes.saturating_add(parsed.allocated);
                                }
                            }
                            out.push(parsed_opt);
                        }

                        // Flush progress atomics live every 256 parsed records across all cores!
                        if local_files > 0 {
                            progress_ref
                                .files_scanned
                                .fetch_add(local_files, Ordering::Relaxed);
                        }
                        if local_dirs > 0 {
                            progress_ref
                                .dirs_scanned
                                .fetch_add(local_dirs, Ordering::Relaxed);
                        }
                        if local_bytes > 0 {
                            progress_ref
                                .bytes_scanned
                                .fetch_add(local_bytes, Ordering::Relaxed);
                        }

                        out
                    })
                    .collect::<Vec<Vec<Option<ParsedMftRecord>>>>()
            };

            let parsed_sub_chunks = match &parse_pool {
                Ok(pool) => pool.install(parse_fn),
                Err(_) => parse_fn(),
            };

            // Return the 16 MB buffer immediately to the reader thread to avoid re-allocation.
            let _ = buf_tx.try_send(chunk.buf);

            records.reserve(chunk.record_count);
            for sub_chunk in parsed_sub_chunks {
                for parsed_opt in sub_chunk {
                    if let Some(parsed) = parsed_opt {
                        if parsed.base_record_ref != 0 {
                            records.push(None);
                            extension_records.push(parsed);
                        } else {
                            if parsed.is_dir {
                                dirs_count += 1;
                            } else {
                                files_count += 1;
                            }
                            if emit_snapshots && parsed.record_num >= 16 {
                                for link in &parsed.links {
                                    if link.parent_ref != parsed.record_num {
                                        live_children
                                            .entry(link.parent_ref)
                                            .or_default()
                                            .push((parsed.record_num, link.name.clone()));
                                    }
                                }
                            }
                            records.push(Some(parsed));
                        }
                    } else {
                        records.push(None);
                    }
                }
            }

            // Emit progressive live snapshot during MFT streaming so folders fill in live!
            if emit_snapshots && !progress.is_cancelled() {
                let elapsed = started.elapsed().as_millis() as u64;
                if elapsed >= next_snapshot_ms {
                    let snap_started = Instant::now();
                    let partial_stats = ScanStats {
                        elapsed_ms: elapsed,
                        engine: ScanEngineKind::NtfsMft,
                        cluster_size,
                        fs_name: fs_name.clone(),
                        drive_total_bytes,
                        drive_free_bytes,
                        error_count: 0,
                        root_path: root.to_path_buf(),
                        is_partial: true,
                    };
                    let noop = |_: ScanTree| {};
                    let mut snap_stream = MftStreamState {
                        started,
                        emit_snapshots: false,
                        next_snapshot_ms: u64::MAX,
                        on_snapshot: &noop,
                    };
                    let mut node_count = (files_count + dirs_count) as usize;
                    if let Ok(mut snap) = assemble_tree_from_dense(
                        &records,
                        &live_children,
                        root,
                        partial_stats,
                        node_count,
                        &mut snap_stream,
                    ) {
                        node_count = snap.nodes.len();
                        snap.recompute_aggregates();
                        snap.sort_children(SortColumn::Allocated, SortDir::Desc);
                        on_snapshot(snap);
                    }
                    let build_ms = snap_started.elapsed().as_millis() as u64;
                    let delay = adaptive_mft_snapshot_delay(node_count, build_ms);
                    next_snapshot_ms =
                        started.elapsed().as_millis().saturating_add(delay as u128) as u64;
                }
            }
        }

        // Drop dedicated parse pool, receivers, and recycle sender BEFORE joining reader so
        // cancellation never blocks and all worker threads exit immediately.
        drop(parse_pool);
        drop(raw_rx);
        drop(buf_tx);

        reader_handle
            .join()
            .unwrap_or_else(|_| Err("MFT reader thread panicked".to_string()))
    });

    if progress.is_cancelled() {
        return Err("Scan cancelled".to_string());
    }
    reader_result?;

    progress.set_current_path(format!(
        "Assembling directory tree for {} ...",
        root.display()
    ));

    let elapsed_ms = started.elapsed().as_millis() as u64;
    let stats = ScanStats {
        elapsed_ms,
        engine: ScanEngineKind::NtfsMft,
        cluster_size,
        fs_name,
        drive_total_bytes,
        drive_free_bytes,
        error_count: 0,
        root_path: root.to_path_buf(),
        is_partial: false,
    };

    let mut stream = MftStreamState {
        started,
        emit_snapshots,
        next_snapshot_ms,
        on_snapshot,
    };

    if emit_snapshots {
        // Reuse the incrementally populated `live_children` map after merging extension records
        // to avoid a redundant O(N) HashMap rebuild across all MFT records.
        merge_extensions_with_live_children(&mut records, extension_records, &mut live_children);
        assemble_tree_from_dense(
            &records,
            &live_children,
            root,
            stats,
            (files_count + dirs_count) as usize,
            &mut stream,
        )
    } else {
        drop(live_children);
        build_tree_from_dense_mft(&mut records, extension_records, root, stats, &mut stream)
    }
}

#[cfg(not(windows))]
fn scan_ntfs_mft_impl<F>(
    _root: &Path,
    _progress: Arc<ScanProgress>,
    _emit_snapshots: bool,
    _on_snapshot: &F,
) -> Result<ScanTree, String>
where
    F: Fn(ScanTree) + Send + Sync,
{
    Err("Direct NTFS MFT scanning is only supported on Windows".to_string())
}

#[cfg(windows)]
fn extract_drive_letter(path: &Path) -> Option<char> {
    let raw = path.to_string_lossy();
    let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        Some((bytes[0] as char).to_ascii_uppercase())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_synthetic_record(flags: u16, attrs_payload: &[u8], usn: u16) -> Vec<u8> {
        let mut rec = vec![0u8; 1024];
        rec[0..4].copy_from_slice(b"FILE");
        let usa_offset: u16 = 48;
        let usa_count: u16 = 3; // USN + 2 sectors (512B each)
        rec[4..6].copy_from_slice(&usa_offset.to_le_bytes());
        rec[6..8].copy_from_slice(&usa_count.to_le_bytes());
        let first_attr: u16 = 56;
        rec[20..22].copy_from_slice(&first_attr.to_le_bytes());
        rec[22..24].copy_from_slice(&flags.to_le_bytes());

        let end_pos = first_attr as usize + attrs_payload.len();
        rec[first_attr as usize..end_pos].copy_from_slice(attrs_payload);
        rec[end_pos..end_pos + 4].copy_from_slice(&ATTR_END.to_le_bytes());
        let used = (end_pos + 4) as u32;
        rec[24..28].copy_from_slice(&used.to_le_bytes());

        // Populate USA fixups for sector 1 (offset 510..512) and sector 2 (offset 1022..1024).
        let orig_s1 = [rec[510], rec[511]];
        let orig_s2 = [rec[1022], rec[1023]];
        rec[48..50].copy_from_slice(&usn.to_le_bytes());
        rec[50..52].copy_from_slice(&orig_s1);
        rec[52..54].copy_from_slice(&orig_s2);
        rec[510..512].copy_from_slice(&usn.to_le_bytes());
        rec[1022..1024].copy_from_slice(&usn.to_le_bytes());
        rec
    }

    fn make_filename_attr(parent_ref: u64, name: &str, namespace: u8) -> Vec<u8> {
        let utf16: Vec<u16> = name.encode_utf16().collect();
        let val_len = 66 + utf16.len() * 2;
        let attr_len = (24 + val_len).div_ceil(8) * 8;
        let mut buf = vec![0u8; attr_len];
        buf[0..4].copy_from_slice(&ATTR_FILE_NAME.to_le_bytes());
        buf[4..8].copy_from_slice(&(attr_len as u32).to_le_bytes());
        buf[8] = 0; // resident
        buf[16..20].copy_from_slice(&(val_len as u32).to_le_bytes());
        buf[20..22].copy_from_slice(&24u16.to_le_bytes());
        buf[24..32].copy_from_slice(&parent_ref.to_le_bytes());
        buf[24 + 64] = utf16.len() as u8;
        buf[24 + 65] = namespace;
        for (i, &u) in utf16.iter().enumerate() {
            buf[24 + 66 + i * 2..24 + 66 + i * 2 + 2].copy_from_slice(&u.to_le_bytes());
        }
        buf
    }

    fn make_std_info_attr(mod_ft: u64, dos_attrs: u32) -> Vec<u8> {
        let mut buf = vec![0u8; 72];
        buf[0..4].copy_from_slice(&ATTR_STANDARD_INFORMATION.to_le_bytes());
        buf[4..8].copy_from_slice(&72u32.to_le_bytes());
        buf[8] = 0;
        buf[16..20].copy_from_slice(&48u32.to_le_bytes());
        buf[20..22].copy_from_slice(&24u16.to_le_bytes());
        buf[24 + 8..24 + 16].copy_from_slice(&mod_ft.to_le_bytes());
        buf[24 + 32..24 + 36].copy_from_slice(&dos_attrs.to_le_bytes());
        buf
    }

    fn make_resident_data_attr(size: u32) -> Vec<u8> {
        let mut buf = vec![0u8; 32];
        buf[0..4].copy_from_slice(&ATTR_DATA.to_le_bytes());
        buf[4..8].copy_from_slice(&32u32.to_le_bytes());
        buf[8] = 0;
        buf[16..20].copy_from_slice(&size.to_le_bytes());
        buf[20..22].copy_from_slice(&24u16.to_le_bytes());
        buf
    }

    fn make_nonresident_data_attr(alloc_size: u64, real_size: u64) -> Vec<u8> {
        let mut buf = vec![0u8; 72];
        buf[0..4].copy_from_slice(&ATTR_DATA.to_le_bytes());
        buf[4..8].copy_from_slice(&72u32.to_le_bytes());
        buf[8] = 1; // non-resident
        buf[40..48].copy_from_slice(&alloc_size.to_le_bytes());
        buf[48..56].copy_from_slice(&real_size.to_le_bytes());
        buf
    }

    #[test]
    fn usa_fixup_valid_and_corrupt() {
        let mut rec = build_synthetic_record(MFT_FLAG_IN_USE, &[], 0x1234);
        assert!(apply_usa_fixup(&mut rec, 512));

        let mut bad = build_synthetic_record(MFT_FLAG_IN_USE, &[], 0x1234);
        bad[510] = 0xFF; // corrupt USN marker
        assert!(!apply_usa_fixup(&mut bad, 512));
    }

    #[test]
    fn decode_data_runs_signed_and_sparse() {
        // Run 1: len=0x10 (1 byte), off=+0x0100 (2 bytes) -> LCN 256, 16 clusters
        // Run 2: len=0x05 (1 byte), sparse (off_bytes=0) -> skipped
        // Run 3: len=0x08 (1 byte), off=-0x10 (1 byte signed 0xF0) -> LCN 240, 8 clusters
        let runs = [0x21, 0x10, 0x00, 0x01, 0x01, 0x05, 0x11, 0x08, 0xF0, 0x00];
        let decoded = decode_data_runs(&runs);
        assert_eq!(decoded, vec![(256, 16), (240, 8)]);
    }

    #[test]
    fn parse_record_prefers_win32_name_and_resident_zero_alloc() {
        let mut attrs = Vec::new();
        attrs.extend(make_std_info_attr(116_444_736_100_000_000, 0x20));
        attrs.extend(make_filename_attr(5, "LONGFI~1.TXT", 2)); // DOS 8.3
        attrs.extend(make_filename_attr(5, "LongFileName.txt", 1)); // Win32
        attrs.extend(make_resident_data_attr(238));

        let mut rec = build_synthetic_record(MFT_FLAG_IN_USE, &attrs, 0x55AA);
        let parsed = parse_mft_record(&mut rec, 42, 512, false).expect("valid record");
        assert!(!parsed.is_dir);
        assert_eq!(parsed.size, 238);
        assert_eq!(parsed.allocated, 0); // MFT-resident!
        assert_eq!(parsed.modified, 10);
        assert_eq!(parsed.links.len(), 1);
        assert_eq!(parsed.links[0].name, "LongFileName.txt");
    }

    #[test]
    fn parse_record_cloud_offline_zero_allocated() {
        let mut attrs = Vec::new();
        attrs.extend(make_std_info_attr(
            116_444_736_100_000_000,
            FILE_ATTR_RECALL_ON_DATA_ACCESS,
        ));
        attrs.extend(make_filename_attr(5, "cloud.mkv", 3));
        attrs.extend(make_nonresident_data_attr(1_048_576, 1_000_000));

        let mut rec = build_synthetic_record(MFT_FLAG_IN_USE, &attrs, 0x0007);
        let parsed = parse_mft_record(&mut rec, 100, 512, false).expect("valid record");
        assert!(parsed.is_cloud_offline);
        assert_eq!(parsed.size, 1_000_000);
        assert_eq!(parsed.allocated, 0);
    }

    #[test]
    fn build_tree_deduplicates_hardlink_allocation() {
        let mut map = HashMap::new();
        // Dir A (rec 20) & Dir B (rec 21) under root #5
        map.insert(
            20,
            ParsedMftRecord {
                record_num: 20,
                base_record_ref: 0,
                is_dir: true,
                size: 0,
                allocated: 0,
                has_data: false,
                modified: 100,
                attributes: FILE_ATTR_DIRECTORY,
                is_compressed: false,
                is_reparse: false,
                is_cloud_offline: false,
                links: vec![MftNameLink {
                    parent_ref: 5,
                    name: "DirA".into(),
                    namespace: 3,
                }],
                data_runs: vec![],
            },
        );
        map.insert(
            21,
            ParsedMftRecord {
                record_num: 21,
                base_record_ref: 0,
                is_dir: true,
                size: 0,
                allocated: 0,
                has_data: false,
                modified: 100,
                attributes: FILE_ATTR_DIRECTORY,
                is_compressed: false,
                is_reparse: false,
                is_cloud_offline: false,
                links: vec![MftNameLink {
                    parent_ref: 5,
                    name: "DirB".into(),
                    namespace: 3,
                }],
                data_runs: vec![],
            },
        );
        // Hardlinked file (rec 30) present in BOTH DirA and DirB
        map.insert(
            30,
            ParsedMftRecord {
                record_num: 30,
                base_record_ref: 0,
                is_dir: false,
                size: 10_000,
                allocated: 12_288,
                has_data: true,
                modified: 500,
                attributes: 0,
                is_compressed: false,
                is_reparse: false,
                is_cloud_offline: false,
                links: vec![
                    MftNameLink {
                        parent_ref: 20,
                        name: "shared.bin".into(),
                        namespace: 3,
                    },
                    MftNameLink {
                        parent_ref: 21,
                        name: "shared_link.bin".into(),
                        namespace: 3,
                    },
                ],
                data_runs: vec![],
            },
        );

        let mut tree = build_tree_from_mft(map, vec![], Path::new(r"C:\"), ScanStats::default())
            .expect("tree built");
        tree.recompute_aggregates();
        // Physical allocated space counted ONCE across both hardlinks!
        assert_eq!(tree.root_node().allocated, 12_288);
        assert_eq!(tree.root_node().file_count, 2);
    }

    #[test]
    fn dense_mft_assembly_deduplicates_hardlinks_and_guards_reparse() {
        let mut dense: Vec<Option<ParsedMftRecord>> = vec![None; 40];
        dense[20] = Some(ParsedMftRecord {
            record_num: 20,
            base_record_ref: 0,
            is_dir: true,
            size: 0,
            allocated: 0,
            has_data: false,
            modified: 100,
            attributes: FILE_ATTR_DIRECTORY,
            is_compressed: false,
            is_reparse: false,
            is_cloud_offline: false,
            links: vec![MftNameLink {
                parent_ref: 5,
                name: "DirA".into(),
                namespace: 3,
            }],
            data_runs: vec![],
        });
        dense[21] = Some(ParsedMftRecord {
            record_num: 21,
            base_record_ref: 0,
            is_dir: true,
            size: 0,
            allocated: 0,
            has_data: false,
            modified: 100,
            attributes: FILE_ATTR_DIRECTORY | FILE_ATTR_REPARSE_POINT,
            is_compressed: false,
            is_reparse: true,
            is_cloud_offline: false,
            links: vec![MftNameLink {
                parent_ref: 5,
                name: "Junction".into(),
                namespace: 3,
            }],
            data_runs: vec![],
        });
        dense[30] = Some(ParsedMftRecord {
            record_num: 30,
            base_record_ref: 0,
            is_dir: false,
            size: 8_000,
            allocated: 8_192,
            has_data: true,
            modified: 500,
            attributes: 0,
            is_compressed: false,
            is_reparse: false,
            is_cloud_offline: false,
            links: vec![
                MftNameLink {
                    parent_ref: 20,
                    name: "a.bin".into(),
                    namespace: 3,
                },
                MftNameLink {
                    parent_ref: 20,
                    name: "b.bin".into(),
                    namespace: 3,
                },
                // Child under reparse dir should NOT be descended into
                MftNameLink {
                    parent_ref: 21,
                    name: "inside_junction.bin".into(),
                    namespace: 3,
                },
            ],
            data_runs: vec![],
        });

        let noop = |_: ScanTree| {};
        let mut stream = MftStreamState {
            started: Instant::now(),
            emit_snapshots: false,
            next_snapshot_ms: u64::MAX,
            on_snapshot: &noop,
        };
        let mut tree = build_tree_from_dense_mft(
            &mut dense,
            vec![],
            Path::new(r"C:\"),
            ScanStats::default(),
            &mut stream,
        )
        .expect("dense tree built");
        tree.recompute_aggregates();

        // Only a.bin + b.bin counted; junction not traversed; hardlink allocated counted ONCE!
        assert_eq!(tree.root_node().file_count, 2);
        assert_eq!(tree.root_node().folder_count, 2);
        assert_eq!(tree.root_node().allocated, 8_192);
    }

    #[test]
    fn merge_extensions_patches_live_children_and_partial_snapshots_skip_analytics() {
        let mut dense: Vec<Option<ParsedMftRecord>> = vec![None; 600];
        let mut live_children: HashMap<u64, Vec<(u64, String)>> = HashMap::new();

        // Create 300 non-empty directories so assemble_tree_from_dense hits the 256-dir snapshot trigger.
        for rec_id in 20u64..320u64 {
            let name = format!("Dir_{rec_id}");
            dense[rec_id as usize] = Some(ParsedMftRecord {
                record_num: rec_id,
                base_record_ref: 0,
                is_dir: true,
                size: 0,
                allocated: 0,
                has_data: false,
                modified: 100,
                attributes: FILE_ATTR_DIRECTORY,
                is_compressed: false,
                is_reparse: false,
                is_cloud_offline: false,
                links: vec![MftNameLink {
                    parent_ref: 5,
                    name: name.clone(),
                    namespace: 3,
                }],
                data_runs: vec![],
            });
            live_children.entry(5).or_default().push((rec_id, name));
            // Ensure each directory has an entry in `live_children` so the assembly loop processes it.
            live_children.entry(rec_id).or_default();
        }

        // Base file record with initial DOS 8.3 name; extension record upgrades to Win32 name + size.
        dense[400] = Some(ParsedMftRecord {
            record_num: 400,
            base_record_ref: 0,
            is_dir: false,
            size: 0,
            allocated: 0,
            has_data: false,
            modified: 200,
            attributes: 0,
            is_compressed: false,
            is_reparse: false,
            is_cloud_offline: false,
            links: vec![MftNameLink {
                parent_ref: 20,
                name: "SHORT~1.BIN".into(),
                namespace: 2,
            }],
            data_runs: vec![],
        });
        live_children
            .entry(20)
            .or_default()
            .push((400, "SHORT~1.BIN".into()));

        let ext = ParsedMftRecord {
            record_num: 401,
            base_record_ref: 400,
            is_dir: false,
            size: 16_000,
            allocated: 16_384,
            has_data: true,
            modified: 200,
            attributes: 0,
            is_compressed: false,
            is_reparse: false,
            is_cloud_offline: false,
            links: vec![MftNameLink {
                parent_ref: 20,
                name: "UpgradedLongName.bin".into(),
                namespace: 1,
            }],
            data_runs: vec![],
        };

        merge_extensions_with_live_children(&mut dense, vec![ext], &mut live_children);

        let snaps = std::sync::Mutex::new(Vec::new());
        let on_snap = |snap: ScanTree| {
            snaps.lock().unwrap().push((
                snap.stats.is_partial,
                snap.analytics.extensions.is_empty(),
                snap.analytics.top_files.is_empty(),
            ));
        };
        let mut stream = MftStreamState {
            started: Instant::now(),
            emit_snapshots: true,
            next_snapshot_ms: 0,
            on_snapshot: &on_snap,
        };
        let mut tree = assemble_tree_from_dense(
            &dense,
            &live_children,
            Path::new(r"C:\"),
            ScanStats::default(),
            301,
            &mut stream,
        )
        .expect("assembled tree");
        tree.recompute_aggregates();

        let recorded = snaps.lock().unwrap();
        assert!(
            !recorded.is_empty(),
            "expected at least one partial snapshot"
        );
        assert!(
            recorded
                .iter()
                .all(|&(is_partial, ext_empty, top_empty)| is_partial && ext_empty && top_empty),
            "partial MFT snapshots must set is_partial=true and skip compute_analytics"
        );
        assert_eq!(tree.root_node().file_count, 1);
        assert_eq!(tree.root_node().allocated, 16_384);
        assert!(
            tree.find_by_path(Path::new(r"C:\Dir_20\UpgradedLongName.bin"))
                .is_some(),
            "extension link upgrade should be reflected in live_children"
        );
    }
}
