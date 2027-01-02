pub mod analytics;
pub mod context_menu;
pub mod deleter;
pub mod export;
pub mod mft;
pub mod shell;
pub mod win32;

use crate::model::{
    DriveInfo, FILE_ATTR_DIRECTORY, FsNode, NodeId, ScanAnalytics, ScanEngineKind, ScanProgress,
    ScanStats, ScanTree, SortColumn, SortDir,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use analytics::compute_analytics;
pub use context_menu::{
    BoughByteMenuAction, MultiMenuResult, NativeMenuResult, is_explorer_context_menu_registered,
    register_explorer_context_menu, set_native_menu_dark_mode, show_native_context_menu,
    show_native_context_menu_multi, sync_explorer_context_menu, unregister_explorer_context_menu,
};
pub use deleter::{
    DeleteDecision, DeleteDecisionAction, DeleteErrorKind, DeleteEvent, DeleteJobHandle,
    DeletePrompt, DeleteRequestItem, run_elevated_delete_list_file, start_gentle_delete,
};
pub use export::{export_csv, export_json};
pub use shell::{
    is_elevated, list_drives, move_to_recycle_bin, open_in_explorer, relaunch_as_admin,
    show_properties,
};

/// Resolves the effective scan root directory for `root`.
/// - If `root` is a drive or directory, returns the normalized directory path.
/// - If `root` is a single file (e.g. launched from Explorer `"Scan with BoughByte"` on a file),
///   returns its parent directory so the UI can display the parent tree and highlight the file
///   via `ScanTree::find_by_path(original_path)`.
pub fn resolve_scan_root(root: &Path) -> Result<PathBuf, String> {
    let normalized = normalize_scan_root(root);
    if !normalized.exists() {
        return Err(format!("Path does not exist: {}", normalized.display()));
    }
    if normalized.is_file() {
        return normalized
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(normalize_scan_root)
            .ok_or_else(|| {
                format!(
                    "Cannot determine parent directory for file: {}",
                    normalized.display()
                )
            });
    }
    Ok(normalized)
}

/// Fast UI scan path: skips unused analytics computation and, when `emit_snapshots` is `false`
/// (e.g. background Resync while cached data is already on screen), bypasses all intermediate
/// snapshot cloning & `live_children` map overhead for maximum raw hardware speed!
pub fn scan_path_for_ui<F>(
    root: &Path,
    progress: Arc<ScanProgress>,
    emit_snapshots: bool,
    on_snapshot: F,
) -> Result<ScanTree, String>
where
    F: Fn(ScanTree) + Send + Sync,
{
    let target = resolve_scan_root(root)?;

    let tree_res = if emit_snapshots {
        #[cfg(windows)]
        {
            if shell::is_elevated() {
                match mft::try_scan_mft_streaming(&target, Arc::clone(&progress), &on_snapshot) {
                    Ok(tree) => Ok(tree),
                    Err(_) if !progress.is_cancelled() => {
                        progress.files_scanned.store(0, Ordering::Relaxed);
                        progress.dirs_scanned.store(0, Ordering::Relaxed);
                        progress.bytes_scanned.store(0, Ordering::Relaxed);
                        progress.errors_count.store(0, Ordering::Relaxed);
                        win32::scan_parallel_win32_streaming(
                            &target,
                            Arc::clone(&progress),
                            &on_snapshot,
                        )
                    }
                    Err(e) => Err(e),
                }
            } else {
                win32::scan_parallel_win32_streaming(&target, Arc::clone(&progress), &on_snapshot)
            }
        }
        #[cfg(not(windows))]
        {
            win32::scan_parallel_win32_streaming(&target, Arc::clone(&progress), &on_snapshot)
        }
    } else {
        #[cfg(windows)]
        {
            if shell::is_elevated() {
                match mft::scan_ntfs_mft(&target, Arc::clone(&progress)) {
                    Ok(tree) => Ok(tree),
                    Err(_) if !progress.is_cancelled() => {
                        progress.files_scanned.store(0, Ordering::Relaxed);
                        progress.dirs_scanned.store(0, Ordering::Relaxed);
                        progress.bytes_scanned.store(0, Ordering::Relaxed);
                        progress.errors_count.store(0, Ordering::Relaxed);
                        win32::scan_parallel_win32(&target, Arc::clone(&progress))
                    }
                    Err(e) => Err(e),
                }
            } else {
                win32::scan_parallel_win32(&target, Arc::clone(&progress))
            }
        }
        #[cfg(not(windows))]
        {
            win32::scan_parallel_win32(&target, Arc::clone(&progress))
        }
    };

    finalize_tree_fast(tree_res?, &progress)
}

/// Scans `root` with live progressive snapshots, automatically using direct NTFS MFT reading
/// when elevated on a local NTFS volume, and seamlessly falling back to parallel Win32 enumeration.
///
/// - Intermediate snapshots delivered to `on_snapshot` have `stats.is_partial == true`, computed
///   aggregates, sorted children, and empty analytics (analytics are computed once at completion).
/// - The final returned `ScanTree` has `stats.is_partial == false` and full analytics.
/// - If `root` points to a single file, its parent directory is scanned gracefully.
pub fn scan_path_streaming<F>(
    root: &Path,
    progress: Arc<ScanProgress>,
    on_snapshot: F,
) -> Result<ScanTree, String>
where
    F: Fn(ScanTree) + Send + Sync,
{
    let target = resolve_scan_root(root)?;

    #[cfg(windows)]
    let tree_res = {
        if shell::is_elevated() {
            match mft::try_scan_mft_streaming(&target, Arc::clone(&progress), &on_snapshot) {
                Ok(tree) => Ok(tree),
                Err(_) if !progress.is_cancelled() => {
                    // Reset counters cleanly before fallback.
                    use std::sync::atomic::Ordering;
                    progress.files_scanned.store(0, Ordering::Relaxed);
                    progress.dirs_scanned.store(0, Ordering::Relaxed);
                    progress.bytes_scanned.store(0, Ordering::Relaxed);
                    progress.errors_count.store(0, Ordering::Relaxed);
                    win32::scan_parallel_win32_streaming(
                        &target,
                        Arc::clone(&progress),
                        &on_snapshot,
                    )
                }
                Err(e) => Err(e),
            }
        } else {
            win32::scan_parallel_win32_streaming(&target, Arc::clone(&progress), &on_snapshot)
        }
    };

    #[cfg(not(windows))]
    let tree_res =
        win32::scan_parallel_win32_streaming(&target, Arc::clone(&progress), &on_snapshot);

    finalize_tree(tree_res?, &progress)
}

/// Scans `root`, automatically using direct NTFS MFT reading when elevated on a local NTFS volume,
/// and seamlessly falling back to parallel Win32 enumeration otherwise.
pub fn scan_path(root: &Path, progress: Arc<ScanProgress>) -> Result<ScanTree, String> {
    let target = resolve_scan_root(root)?;

    #[cfg(windows)]
    let tree_res = {
        if shell::is_elevated() {
            match mft::scan_ntfs_mft(&target, Arc::clone(&progress)) {
                Ok(tree) => Ok(tree),
                Err(_) if !progress.is_cancelled() => {
                    use std::sync::atomic::Ordering;
                    progress.files_scanned.store(0, Ordering::Relaxed);
                    progress.dirs_scanned.store(0, Ordering::Relaxed);
                    progress.bytes_scanned.store(0, Ordering::Relaxed);
                    progress.errors_count.store(0, Ordering::Relaxed);
                    win32::scan_parallel_win32(&target, Arc::clone(&progress))
                }
                Err(e) => Err(e),
            }
        } else {
            win32::scan_parallel_win32(&target, Arc::clone(&progress))
        }
    };

    #[cfg(not(windows))]
    let tree_res = win32::scan_parallel_win32(&target, Arc::clone(&progress));

    finalize_tree(tree_res?, &progress)
}

const ALL_DISKS_FIRST_MERGE_MS: u64 = 60;
const ALL_DISKS_MIN_MERGE_INTERVAL_MS: u64 = 60;
const ALL_DISKS_MEDIUM_MERGE_INTERVAL_MS: u64 = 120;
const ALL_DISKS_LARGE_MERGE_INTERVAL_MS: u64 = 180;
const ALL_DISKS_MAX_MERGE_INTERVAL_MS: u64 = 220;
const ALL_DISKS_MONITOR_TICK_MS: u64 = 16;

/// Merges per-drive `ScanTree`s into a single unified `This PC (All Disks)` virtual-root tree.
///
/// - Node `0` is the virtual root `"This PC (All Disks)"` (`root_path = "This PC"`, `is_virtual_root = true`).
/// - Each drive `i` becomes a direct child mounted in `virtual_mount_paths` at `(drive_node_id, drive.path)`,
///   with all its descendants re-indexed into the unified arena in O(N).
/// - Drives whose slot is `None` appear as empty placeholder drive nodes so every disk is visible immediately.
/// - Recomputes combined aggregates and sorts children by `Allocated` descending; computes unified
///   analytics once on the final merge (`is_partial == false`) and skips them on intermediate partial snapshots.
pub fn merge_drive_trees(
    drives: &[DriveInfo],
    drive_trees: &[Option<ScanTree>],
    elapsed_ms: u64,
    is_partial: bool,
) -> ScanTree {
    let refs: Vec<Option<&ScanTree>> = drive_trees.iter().map(|t| t.as_ref()).collect();
    merge_drive_tree_refs(drives, &refs, elapsed_ms, is_partial)
}

/// Fast UI merge of already-scanned per-drive trees into a unified `This PC (All Disks)` root
/// without computing unused analytics.
pub fn merge_drive_tree_refs_fast(
    drives: &[DriveInfo],
    drive_trees: &[Option<&ScanTree>],
    elapsed_ms: u64,
) -> ScanTree {
    merge_drive_tree_refs_ex(drives, drive_trees, elapsed_ms, false, false)
}

fn merge_drive_tree_refs(
    drives: &[DriveInfo],
    drive_trees: &[Option<&ScanTree>],
    elapsed_ms: u64,
    is_partial: bool,
) -> ScanTree {
    merge_drive_tree_refs_ex(drives, drive_trees, elapsed_ms, is_partial, true)
}

fn merge_drive_tree_refs_ex(
    drives: &[DriveInfo],
    drive_trees: &[Option<&ScanTree>],
    elapsed_ms: u64,
    is_partial: bool,
    with_analytics: bool,
) -> ScanTree {
    let mut total_nodes = 1usize;
    let mut drive_total_bytes = 0u64;
    let mut drive_free_bytes = 0u64;
    let mut error_count = 0u64;
    let mut any_mft = false;

    for (i, drive) in drives.iter().enumerate() {
        drive_total_bytes = drive_total_bytes.saturating_add(drive.total_bytes);
        drive_free_bytes = drive_free_bytes.saturating_add(drive.free_bytes);
        match drive_trees.get(i).and_then(|opt| *opt) {
            Some(tree) if !tree.nodes.is_empty() => {
                total_nodes = total_nodes.saturating_add(tree.nodes.len());
                error_count = error_count.saturating_add(tree.stats.error_count);
                if tree.stats.engine == ScanEngineKind::NtfsMft {
                    any_mft = true;
                }
            }
            _ => {
                total_nodes = total_nodes.saturating_add(1);
            }
        }
    }

    let cluster_size = drives
        .first()
        .map(|d| d.cluster_size)
        .filter(|&c| c > 0)
        .unwrap_or(4096);

    let root_path = PathBuf::from("This PC");
    let stats = ScanStats {
        elapsed_ms,
        engine: if any_mft {
            ScanEngineKind::NtfsMft
        } else {
            ScanEngineKind::ParallelWin32
        },
        cluster_size,
        fs_name: format!("{} Drives", drives.len()),
        drive_total_bytes,
        drive_free_bytes,
        error_count,
        root_path: root_path.clone(),
        is_partial,
    };

    let mut nodes: Vec<FsNode> = Vec::with_capacity(total_nodes);
    let mut virtual_mount_paths: Vec<(NodeId, PathBuf)> = Vec::with_capacity(drives.len());
    let mut root_children: Vec<NodeId> = Vec::with_capacity(drives.len());

    // Node 0: virtual root "This PC (All Disks)"
    nodes.push(FsNode {
        id: 0,
        parent: None,
        name: "This PC (All Disks)".to_string(),
        is_dir: true,
        size: 0,
        allocated: 0,
        file_count: 0,
        folder_count: 0,
        modified: 0,
        attributes: FILE_ATTR_DIRECTORY,
        is_reparse: false,
        is_cloud_offline: false,
        is_compressed: false,
        children: Vec::new(),
    });

    for (i, drive) in drives.iter().enumerate() {
        let display_name = drive.display_name();
        let mount_path = PathBuf::from(&drive.path);

        match drive_trees.get(i).and_then(|opt| *opt) {
            Some(src_tree) if !src_tree.nodes.is_empty() => {
                let base_offset = nodes.len();
                let drive_node_id = base_offset + src_tree.root;

                for (old_idx, src_node) in src_tree.nodes.iter().enumerate() {
                    let new_id = base_offset + old_idx;
                    let children = src_node
                        .children
                        .iter()
                        .map(|&cid| base_offset + cid)
                        .collect();

                    if old_idx == src_tree.root {
                        nodes.push(FsNode {
                            id: new_id,
                            parent: Some(0),
                            name: display_name.clone(),
                            is_dir: true,
                            size: src_node.size,
                            allocated: src_node.allocated,
                            file_count: src_node.file_count,
                            folder_count: src_node.folder_count,
                            modified: src_node.modified,
                            attributes: src_node.attributes | FILE_ATTR_DIRECTORY,
                            is_reparse: src_node.is_reparse,
                            is_cloud_offline: src_node.is_cloud_offline,
                            is_compressed: src_node.is_compressed,
                            children,
                        });
                    } else {
                        nodes.push(FsNode {
                            id: new_id,
                            parent: src_node.parent.map(|p| base_offset + p),
                            name: src_node.name.clone(),
                            is_dir: src_node.is_dir,
                            size: src_node.size,
                            allocated: src_node.allocated,
                            file_count: src_node.file_count,
                            folder_count: src_node.folder_count,
                            modified: src_node.modified,
                            attributes: src_node.attributes,
                            is_reparse: src_node.is_reparse,
                            is_cloud_offline: src_node.is_cloud_offline,
                            is_compressed: src_node.is_compressed,
                            children,
                        });
                    }
                }

                root_children.push(drive_node_id);
                virtual_mount_paths.push((drive_node_id, mount_path));
            }
            _ => {
                let drive_node_id = nodes.len();
                nodes.push(FsNode {
                    id: drive_node_id,
                    parent: Some(0),
                    name: display_name,
                    is_dir: true,
                    size: 0,
                    allocated: 0,
                    file_count: 0,
                    folder_count: 0,
                    modified: 0,
                    attributes: FILE_ATTR_DIRECTORY,
                    is_reparse: false,
                    is_cloud_offline: false,
                    is_compressed: false,
                    children: Vec::new(),
                });
                root_children.push(drive_node_id);
                virtual_mount_paths.push((drive_node_id, mount_path));
            }
        }
    }

    nodes[0].children = root_children;

    let mut merged = ScanTree {
        nodes,
        root: 0,
        root_path,
        stats,
        analytics: ScanAnalytics::default(),
        is_virtual_root: true,
        virtual_mount_paths,
    };

    merged.recompute_aggregates();
    merged.sort_children(SortColumn::Allocated, SortDir::Desc);
    if !is_partial && with_analytics {
        merged.analytics = analytics::compute_analytics(&merged);
    }
    merged
}

/// Fast UI multi-disk scan: skips unused analytics and bypasses all intermediate snapshot cloning
/// & merging when `emit_snapshots == false` (background Resync while cached data is visible).
pub fn scan_all_disks_for_ui<F>(
    drives: &[DriveInfo],
    progress: Arc<ScanProgress>,
    emit_snapshots: bool,
    on_snapshot: F,
) -> Result<ScanTree, String>
where
    F: Fn(ScanTree) + Send + Sync,
{
    if !emit_snapshots {
        return scan_all_disks_no_snapshots(drives, progress);
    }
    scan_all_disks_streaming_with(
        drives,
        progress,
        on_snapshot,
        |path, dp, cb| scan_path_for_ui(path, dp, true, cb),
        90,
        140,
        420,
        false,
    )
}

fn scan_all_disks_no_snapshots(
    drives: &[DriveInfo],
    progress: Arc<ScanProgress>,
) -> Result<ScanTree, String> {
    if drives.is_empty() {
        let mut empty = ScanTree::new_virtual_root(drives);
        empty.stats.is_partial = false;
        progress.mark_done();
        return Ok(empty);
    }

    let started = Instant::now();
    let drive_count = drives.len();
    let drive_progresses: Vec<Arc<ScanProgress>> =
        (0..drive_count).map(|_| ScanProgress::new()).collect();
    let final_trees: Mutex<Vec<Option<ScanTree>>> =
        Mutex::new((0..drive_count).map(|_| None).collect());
    let drive_errors: Mutex<Vec<Option<String>>> = Mutex::new(vec![None; drive_count]);
    let active_workers = AtomicUsize::new(drive_count);

    std::thread::scope(|scope| {
        for (idx, drive) in drives.iter().enumerate() {
            let dp = Arc::clone(&drive_progresses[idx]);
            let master = Arc::clone(&progress);
            let final_ref = &final_trees;
            let err_ref = &drive_errors;
            let active_ref = &active_workers;
            let drive_path = drive.path.clone();

            scope.spawn(move || {
                struct Guard<'a>(&'a AtomicUsize);
                impl Drop for Guard<'_> {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                let _g = Guard(active_ref);
                if master.is_cancelled() {
                    dp.cancel();
                    return;
                }
                match scan_path_for_ui(&drive_path, Arc::clone(&dp), false, |_| {}) {
                    Ok(t) => {
                        if let Ok(mut slots) = final_ref.lock() {
                            slots[idx] = Some(t);
                        }
                    }
                    Err(e) => {
                        dp.errors_count.fetch_add(1, Ordering::Relaxed);
                        dp.mark_done();
                        if let Ok(mut errs) = err_ref.lock() {
                            errs[idx] = Some(e);
                        }
                    }
                }
            });
        }

        while active_workers.load(Ordering::Acquire) > 0 {
            if progress.is_cancelled() {
                for dp in &drive_progresses {
                    dp.cancel();
                }
            }
            let mut tf = 0u64;
            let mut td = 0u64;
            let mut tb = 0u64;
            let mut te = 0u64;
            let mut cur = String::new();
            for dp in &drive_progresses {
                tf = tf.saturating_add(dp.files_scanned.load(Ordering::Relaxed));
                td = td.saturating_add(dp.dirs_scanned.load(Ordering::Relaxed));
                tb = tb.saturating_add(dp.bytes_scanned.load(Ordering::Relaxed));
                te = te.saturating_add(dp.errors_count.load(Ordering::Relaxed));
                if cur.is_empty() && !dp.done.load(Ordering::Acquire) {
                    let p = dp.current_path_string();
                    if !p.is_empty() {
                        cur = p;
                    }
                }
            }
            progress.files_scanned.fetch_max(tf, Ordering::Relaxed);
            progress.dirs_scanned.fetch_max(td, Ordering::Relaxed);
            progress.bytes_scanned.fetch_max(tb, Ordering::Relaxed);
            progress.errors_count.fetch_max(te, Ordering::Relaxed);
            if !cur.is_empty() {
                progress.set_current_path(cur);
            }
            std::thread::sleep(Duration::from_millis(24));
        }
    });

    let trees = final_trees
        .into_inner()
        .map_err(|_| "All-disks mutex poisoned".to_string())?;
    let errs = drive_errors
        .into_inner()
        .map_err(|_| "All-disks err mutex poisoned".to_string())?;
    let failed: Vec<String> = errs.into_iter().flatten().collect();
    if !trees.iter().any(|t| t.is_some()) {
        progress.mark_done();
        if progress.is_cancelled() {
            return Err("Scan cancelled".to_string());
        }
        return Err(if failed.is_empty() {
            "All drive scans failed".to_string()
        } else {
            failed.join("; ")
        });
    }
    let refs: Vec<Option<&ScanTree>> = trees.iter().map(|t| t.as_ref()).collect();
    let mut merged = merge_drive_tree_refs_ex(
        drives,
        &refs,
        started.elapsed().as_millis() as u64,
        false,
        false,
    );
    if !failed.is_empty() {
        merged.stats.error_count = merged.stats.error_count.saturating_add(failed.len() as u64);
    }
    progress.mark_done();
    Ok(merged)
}

/// Scans ALL provided drives simultaneously in parallel using `std::thread::scope` and
/// `scan_path_streaming` (direct NTFS MFT when elevated, or parallel Win32 otherwise).
///
/// - Progress counters (`files_scanned`, `dirs_scanned`, `bytes_scanned`, `errors_count`, `current_path`)
///   are continuously aggregated across all drives into the master `progress`.
/// - Cancellation on the master `progress` propagates immediately to every drive worker.
/// - Unified `This PC (All Disks)` snapshots (`is_partial == true`) are merged and delivered to
///   `on_snapshot` on an adaptive 60ms–220ms cadence, followed by a final exact merge (`is_partial == false`).
pub fn scan_all_disks_streaming<F>(
    drives: &[DriveInfo],
    progress: Arc<ScanProgress>,
    on_snapshot: F,
) -> Result<ScanTree, String>
where
    F: Fn(ScanTree) + Send + Sync,
{
    scan_all_disks_streaming_with(
        drives,
        progress,
        on_snapshot,
        |path, dp, cb| scan_path_streaming(path, dp, cb),
        ALL_DISKS_FIRST_MERGE_MS,
        ALL_DISKS_MIN_MERGE_INTERVAL_MS,
        ALL_DISKS_MAX_MERGE_INTERVAL_MS,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn scan_all_disks_streaming_with<F, S>(
    drives: &[DriveInfo],
    progress: Arc<ScanProgress>,
    on_snapshot: F,
    scan_one: S,
    first_merge_ms: u64,
    min_interval_ms: u64,
    max_interval_ms: u64,
    with_analytics: bool,
) -> Result<ScanTree, String>
where
    F: Fn(ScanTree) + Send + Sync,
    S: Fn(&Path, Arc<ScanProgress>, &(dyn Fn(ScanTree) + Send + Sync)) -> Result<ScanTree, String>
        + Send
        + Sync,
{
    if drives.is_empty() {
        let mut empty = ScanTree::new_virtual_root(drives);
        empty.stats.is_partial = false;
        progress.mark_done();
        return Ok(empty);
    }

    let started = Instant::now();
    let drive_count = drives.len();
    let drive_progresses: Vec<Arc<ScanProgress>> =
        (0..drive_count).map(|_| ScanProgress::new()).collect();
    let latest_trees: Mutex<Vec<Option<Arc<ScanTree>>>> = Mutex::new(vec![None; drive_count]);
    let drive_errors: Mutex<Vec<Option<String>>> = Mutex::new(vec![None; drive_count]);
    let dirty_version = AtomicU64::new(0);
    let active_workers = AtomicUsize::new(drive_count);

    let sync_master_progress = |drive_progresses: &[Arc<ScanProgress>], master: &ScanProgress| {
        if master.is_cancelled() {
            for dp in drive_progresses {
                dp.cancel();
            }
        }
        let mut total_files = 0u64;
        let mut total_dirs = 0u64;
        let mut total_bytes = 0u64;
        let mut total_errors = 0u64;
        let mut active_path = String::new();

        for dp in drive_progresses {
            total_files = total_files.saturating_add(dp.files_scanned.load(Ordering::Relaxed));
            total_dirs = total_dirs.saturating_add(dp.dirs_scanned.load(Ordering::Relaxed));
            total_bytes = total_bytes.saturating_add(dp.bytes_scanned.load(Ordering::Relaxed));
            total_errors = total_errors.saturating_add(dp.errors_count.load(Ordering::Relaxed));
            if active_path.is_empty() && !dp.done.load(Ordering::Acquire) {
                let p = dp.current_path_string();
                if !p.is_empty() {
                    active_path = p;
                }
            }
        }

        master
            .files_scanned
            .fetch_max(total_files, Ordering::Relaxed);
        master.dirs_scanned.fetch_max(total_dirs, Ordering::Relaxed);
        master
            .bytes_scanned
            .fetch_max(total_bytes, Ordering::Relaxed);
        master
            .errors_count
            .fetch_max(total_errors, Ordering::Relaxed);
        if !active_path.is_empty() {
            master.set_current_path(active_path);
        }
    };

    std::thread::scope(|scope| {
        for (idx, drive) in drives.iter().enumerate() {
            let dp = Arc::clone(&drive_progresses[idx]);
            let master_progress = Arc::clone(&progress);
            let latest_trees_ref = &latest_trees;
            let drive_errors_ref = &drive_errors;
            let dirty_ref = &dirty_version;
            let active_ref = &active_workers;
            let scan_one_ref = &scan_one;
            let drive_path = drive.path.clone();

            scope.spawn(move || {
                struct ActiveWorkerGuard<'a>(&'a AtomicUsize);
                impl Drop for ActiveWorkerGuard<'_> {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                let _guard = ActiveWorkerGuard(active_ref);

                if master_progress.is_cancelled() {
                    dp.cancel();
                    return;
                }

                let dp_cb = Arc::clone(&dp);
                let master_cb = Arc::clone(&master_progress);
                let on_drive_snapshot = move |snap: ScanTree| {
                    if master_cb.is_cancelled() {
                        dp_cb.cancel();
                        return;
                    }
                    if let Ok(mut slots) = latest_trees_ref.lock() {
                        slots[idx] = Some(Arc::new(snap));
                    }
                    dirty_ref.fetch_add(1, Ordering::Release);
                };

                match scan_one_ref(&drive_path, Arc::clone(&dp), &on_drive_snapshot) {
                    Ok(final_drive_tree) => {
                        if let Ok(mut slots) = latest_trees_ref.lock() {
                            slots[idx] = Some(Arc::new(final_drive_tree));
                        }
                        dirty_ref.fetch_add(1, Ordering::Release);
                    }
                    Err(err) => {
                        dp.errors_count.fetch_add(1, Ordering::Relaxed);
                        dp.mark_done();
                        if let Ok(mut errs) = drive_errors_ref.lock() {
                            errs[idx] = Some(err);
                        }
                    }
                }
            });
        }

        // Coordinator/merger loop on the scoped caller thread:
        // - propagates cancellation immediately
        // - aggregates per-drive progress counters continuously at 16ms (~60fps) into master `progress`
        // - merges & emits unified live snapshots on an adaptive cadence (60ms-220ms)
        let mut last_merged_version = 0u64;
        let mut next_merge_at = started + Duration::from_millis(first_merge_ms);

        while active_workers.load(Ordering::Acquire) > 0 {
            sync_master_progress(&drive_progresses, &progress);

            if !progress.is_cancelled() && Instant::now() >= next_merge_at {
                let cur_ver = dirty_version.load(Ordering::Acquire);
                if cur_ver != last_merged_version {
                    let merge_started = Instant::now();
                    let snap_arcs: Vec<Option<Arc<ScanTree>>> = latest_trees
                        .lock()
                        .map(|slots| slots.clone())
                        .unwrap_or_default();
                    let refs: Vec<Option<&ScanTree>> =
                        snap_arcs.iter().map(|t| t.as_deref()).collect();
                    let merged = merge_drive_tree_refs(
                        drives,
                        &refs,
                        started.elapsed().as_millis() as u64,
                        true,
                    );
                    let node_count = merged.nodes.len();
                    on_snapshot(merged);
                    last_merged_version = cur_ver;

                    let build_ms = merge_started.elapsed().as_millis() as u64;
                    let next_delay = if min_interval_ms == 0 && max_interval_ms == 0 {
                        0
                    } else {
                        let adaptive_min = if node_count >= 250_000 {
                            ALL_DISKS_LARGE_MERGE_INTERVAL_MS.max(min_interval_ms)
                        } else if node_count >= 50_000 {
                            ALL_DISKS_MEDIUM_MERGE_INTERVAL_MS.max(min_interval_ms)
                        } else {
                            min_interval_ms
                        };
                        build_ms
                            .saturating_mul(2)
                            .clamp(adaptive_min, max_interval_ms.max(adaptive_min))
                    };
                    next_merge_at = Instant::now() + Duration::from_millis(next_delay);
                }
            }

            std::thread::sleep(Duration::from_millis(ALL_DISKS_MONITOR_TICK_MS));
        }
    });

    // Final exact progress counter sync now that every worker has exited.
    sync_master_progress(&drive_progresses, &progress);

    let final_arcs = latest_trees
        .into_inner()
        .map_err(|_| "All-disks tree mutex poisoned".to_string())?;
    let errors = drive_errors
        .into_inner()
        .map_err(|_| "All-disks error mutex poisoned".to_string())?;

    let any_tree = final_arcs.iter().any(|t| t.is_some());
    let failed_messages: Vec<String> = errors.into_iter().flatten().collect();

    if !any_tree {
        progress.mark_done();
        if progress.is_cancelled() {
            return Err("Scan cancelled".to_string());
        }
        return Err(if failed_messages.is_empty() {
            "All drive scans failed".to_string()
        } else {
            failed_messages.join("; ")
        });
    }

    let refs: Vec<Option<&ScanTree>> = final_arcs.iter().map(|t| t.as_deref()).collect();
    let mut merged = merge_drive_tree_refs_ex(
        drives,
        &refs,
        started.elapsed().as_millis() as u64,
        false,
        with_analytics,
    );
    if !failed_messages.is_empty() {
        merged.stats.error_count = merged
            .stats
            .error_count
            .saturating_add(failed_messages.len() as u64);
    }

    progress.mark_done();
    Ok(merged)
}

/// Scans `root` directly with the parallel Win32 streaming scanner (useful for tests or non-MFT targets).
pub fn scan_path_win32_streaming<F>(
    root: &Path,
    progress: Arc<ScanProgress>,
    on_snapshot: F,
) -> Result<ScanTree, String>
where
    F: Fn(ScanTree) + Send + Sync,
{
    let target = resolve_scan_root(root)?;
    let tree = win32::scan_parallel_win32_streaming(&target, Arc::clone(&progress), on_snapshot)?;
    finalize_tree(tree, &progress)
}

/// Scans `root` directly with the parallel Win32 scanner (without intermediate snapshots).
pub fn scan_path_win32(root: &Path, progress: Arc<ScanProgress>) -> Result<ScanTree, String> {
    let target = resolve_scan_root(root)?;
    let tree = win32::scan_parallel_win32(&target, Arc::clone(&progress))?;
    finalize_tree(tree, &progress)
}

fn finalize_tree(mut tree: ScanTree, progress: &ScanProgress) -> Result<ScanTree, String> {
    tree.stats.is_partial = false;
    tree.recompute_aggregates();
    tree.sort_children(SortColumn::Allocated, SortDir::Desc);
    tree.analytics = analytics::compute_analytics(&tree);
    progress.mark_done();
    Ok(tree)
}

fn finalize_tree_fast(mut tree: ScanTree, progress: &ScanProgress) -> Result<ScanTree, String> {
    tree.stats.is_partial = false;
    tree.recompute_aggregates();
    tree.sort_children(SortColumn::Allocated, SortDir::Desc);
    progress.mark_done();
    Ok(tree)
}

pub(crate) fn normalize_scan_root(root: &Path) -> PathBuf {
    let raw = root.to_string_lossy();
    let trimmed = raw.trim().trim_matches('"').trim();
    // Handle bare drive letters like "C:" -> "C:\"
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return PathBuf::from(format!("{trimmed}\\"));
    }
    // Strip trailing backslashes except for drive roots like "C:\"
    if trimmed.len() > 3 && (trimmed.ends_with('\\') || trimmed.ends_with('/')) {
        let s = trimmed.trim_end_matches(['\\', '/']);
        if s.len() == 2 && s.as_bytes()[1] == b':' {
            return PathBuf::from(format!("{s}\\"));
        }
        return PathBuf::from(s);
    }
    PathBuf::from(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Mutex;
    use tempfile::tempdir;

    #[test]
    fn win32_scanner_analytics_and_exports_on_temp_tree() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();

        fs::create_dir_all(root.join("alpha/nested")).unwrap();
        fs::create_dir_all(root.join("empty_dir")).unwrap();
        fs::write(root.join("alpha/big.bin"), vec![1u8; 20_000]).unwrap();
        fs::write(root.join("alpha/nested/notes.txt"), b"hello world").unwrap();
        fs::write(root.join("readme"), b"no extension file").unwrap();

        let progress = ScanProgress::new();
        let tree = scan_path_win32(root, Arc::clone(&progress)).expect("scan succeeded");

        assert!(progress.snapshot().done);
        assert!(!tree.stats.is_partial);
        assert_eq!(tree.root_node().file_count, 3);
        assert_eq!(tree.root_node().folder_count, 3); // alpha, nested, empty_dir
        assert_eq!(tree.root_node().size, 20_000 + 11 + 17);
        assert!(tree.root_node().allocated >= tree.root_node().size);

        // Analytics checks
        assert_eq!(tree.analytics.top_files.len(), 3);
        assert_eq!(tree.analytics.top_files[0].name, "big.bin");
        assert!(
            tree.analytics
                .extensions
                .iter()
                .any(|e| e.extension == ".bin" && e.file_count == 1)
        );
        assert!(
            tree.analytics
                .extensions
                .iter()
                .any(|e| e.extension == "(no ext)" && e.file_count == 1)
        );
        // All newly created files fall into "< 1 day" bucket (index 0)
        assert_eq!(tree.analytics.age_buckets[0].file_count, 3);

        // Export CSV & JSON checks
        let csv_path = root.join("out.csv");
        export_csv(&tree, tree.root, &csv_path).expect("csv export");
        let csv_text = fs::read_to_string(&csv_path).unwrap();
        assert!(csv_text.starts_with("Path,Name,Type,Size,Allocated"));
        assert!(csv_text.contains("big.bin"));
        assert!(csv_text.contains("empty_dir"));

        let json_path = root.join("out.json");
        export_json(&tree, tree.root, &json_path).expect("json export");
        let json_text = fs::read_to_string(&json_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_text).expect("valid json");
        assert_eq!(parsed["is_dir"], true);
        assert_eq!(parsed["file_count"], 3);
    }

    #[test]
    fn streaming_scanner_emits_growing_partial_snapshots_and_final_complete_tree() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();

        for i in 0..8 {
            let sub = root.join(format!("folder_{i}/deep"));
            fs::create_dir_all(&sub).unwrap();
            fs::write(sub.join("payload.dat"), vec![i as u8; 4096]).unwrap();
        }
        fs::write(root.join("top.txt"), b"root file").unwrap();

        type SnapshotSample = (u64, u64, bool, bool);
        let progress = ScanProgress::new();
        let snapshots: Arc<Mutex<Vec<SnapshotSample>>> = Arc::new(Mutex::new(Vec::new()));
        let snapshots_cb = Arc::clone(&snapshots);

        let raw_tree = win32::scan_parallel_win32_streaming_with_intervals(
            root,
            Arc::clone(&progress),
            0,
            0,
            move |snap| {
                snapshots_cb.lock().unwrap().push((
                    snap.root_node().file_count,
                    snap.root_node().size,
                    snap.stats.is_partial,
                    snap.analytics.extensions.is_empty() && snap.analytics.top_files.is_empty(),
                ));
            },
        )
        .expect("streaming scan succeeded");
        let final_tree = finalize_tree(raw_tree, &progress).expect("finalize");

        let recorded = snapshots.lock().unwrap();
        assert!(
            !recorded.is_empty(),
            "expected at least one intermediate snapshot"
        );
        assert!(
            recorded
                .iter()
                .all(|&(_, _, is_partial, skipped_analytics)| is_partial && skipped_analytics),
            "all intermediate snapshots must have is_partial == true and skip analytics"
        );
        // Counts should be non-decreasing across snapshots
        for pair in recorded.windows(2) {
            assert!(
                pair[1].0 >= pair[0].0 && pair[1].1 >= pair[0].1,
                "snapshot counts must grow monotonically: {:?} -> {:?}",
                pair[0],
                pair[1]
            );
        }

        // Final tree is complete with exact counts and full analytics
        assert!(!final_tree.stats.is_partial);
        assert!(progress.snapshot().done);
        assert_eq!(final_tree.root_node().file_count, 9);
        assert_eq!(final_tree.root_node().folder_count, 16);
        assert_eq!(final_tree.root_node().size, 8 * 4096 + 9);
        assert!(!final_tree.analytics.extensions.is_empty());
        assert_eq!(final_tree.analytics.top_files.len(), 9);
    }

    #[test]
    fn single_file_target_scans_parent_and_finds_file() {
        let dir = tempdir().expect("tempdir");
        let target_file = dir.path().join("selected_file.bin");
        fs::write(&target_file, vec![42u8; 8192]).unwrap();
        fs::write(dir.path().join("sibling.txt"), b"hi").unwrap();

        let progress = ScanProgress::new();
        let tree = scan_path_win32_streaming(&target_file, Arc::clone(&progress), |_| {})
            .expect("single-file target scan");

        assert!(!tree.stats.is_partial);
        assert_eq!(tree.root_path, dir.path());
        assert_eq!(tree.root_node().file_count, 2);

        let found = tree
            .find_by_path(&target_file)
            .expect("find_by_path locates target file");
        assert_eq!(tree.get(found).unwrap().name, "selected_file.bin");
        assert_eq!(tree.get(found).unwrap().size, 8192);

        // Defensively handles stray quotes from Windows Explorer "%1"/"%V" on drive roots
        assert_eq!(
            normalize_scan_root(Path::new(r#"C:\""#)),
            PathBuf::from(r"C:\")
        );
        assert_eq!(normalize_scan_root(Path::new("C:")), PathBuf::from(r"C:\"));
    }

    #[test]
    fn list_drives_finds_at_least_one_on_windows() {
        #[cfg(windows)]
        {
            let drives = list_drives();
            assert!(!drives.is_empty(), "expected at least C:\\ drive");
            assert!(drives.iter().any(|d| d.total_bytes > 0));
        }
    }

    #[test]
    fn merge_drive_trees_combines_virtual_drives_paths_and_analytics() {
        let dir_c = tempdir().expect("tempdir C");
        let dir_d = tempdir().expect("tempdir D");

        fs::create_dir_all(dir_c.path().join("Users/Alice")).unwrap();
        fs::write(
            dir_c.path().join("Users/Alice/movie.bin"),
            vec![1u8; 32_768],
        )
        .unwrap();
        fs::write(dir_c.path().join("Users/Alice/notes.txt"), b"hello c").unwrap();

        fs::create_dir_all(dir_d.path().join("Games/RPG")).unwrap();
        fs::write(dir_d.path().join("Games/RPG/pack.bin"), vec![2u8; 65_536]).unwrap();
        fs::write(dir_d.path().join("Games/readme.md"), b"readme d").unwrap();

        let drives = vec![
            DriveInfo {
                letter: 'C',
                path: dir_c.path().to_path_buf(),
                label: "OS".to_string(),
                fs_name: "NTFS".to_string(),
                total_bytes: 500_000_000,
                free_bytes: 200_000_000,
                cluster_size: 4096,
            },
            DriveInfo {
                letter: 'D',
                path: dir_d.path().to_path_buf(),
                label: String::new(),
                fs_name: "NTFS".to_string(),
                total_bytes: 1_000_000_000,
                free_bytes: 750_000_000,
                cluster_size: 4096,
            },
        ];

        let tree_c = scan_path_win32(dir_c.path(), ScanProgress::new()).expect("scan C");
        let tree_d = scan_path_win32(dir_d.path(), ScanProgress::new()).expect("scan D");

        let expected_size = tree_c.root_node().size + tree_d.root_node().size;
        let expected_alloc = tree_c.root_node().allocated + tree_d.root_node().allocated;
        let expected_files = tree_c.root_node().file_count + tree_d.root_node().file_count;
        let expected_folders =
            2 + tree_c.root_node().folder_count + tree_d.root_node().folder_count;

        let partial_merged = merge_drive_trees(
            &drives,
            &[Some(tree_c.clone()), Some(tree_d.clone())],
            50,
            true,
        );
        assert!(partial_merged.stats.is_partial);
        assert!(partial_merged.analytics.extensions.is_empty());
        assert!(partial_merged.analytics.top_files.is_empty());

        let merged = merge_drive_trees(&drives, &[Some(tree_c), Some(tree_d)], 123, false);

        assert!(merged.is_virtual_root);
        assert!(merged.is_virtual_node(merged.root));
        assert_eq!(merged.root_node().name, "This PC (All Disks)");
        assert_eq!(merged.full_path(merged.root), PathBuf::from("This PC"));
        assert!(!merged.stats.is_partial);
        assert_eq!(merged.stats.elapsed_ms, 123);
        assert_eq!(merged.stats.fs_name, "2 Drives");
        assert_eq!(merged.stats.drive_total_bytes, 1_500_000_000);
        assert_eq!(merged.stats.drive_free_bytes, 950_000_000);
        assert_eq!(merged.stats.engine, ScanEngineKind::ParallelWin32);

        // Exact summed totals across both virtual drives
        assert_eq!(merged.root_node().size, expected_size);
        assert_eq!(merged.root_node().allocated, expected_alloc);
        assert_eq!(merged.root_node().file_count, expected_files);
        assert_eq!(merged.root_node().folder_count, expected_folders);

        // Drive children are sorted by Allocated Desc (D:\ has larger pack.bin so D:\ comes first)
        let first_drive_id = merged.root_node().children[0];
        let second_drive_id = merged.root_node().children[1];
        assert!(!merged.is_virtual_node(first_drive_id));
        assert!(!merged.is_virtual_node(second_drive_id));
        assert_eq!(merged.nodes[first_drive_id].name, r"D:\");
        assert_eq!(merged.nodes[second_drive_id].name, r"C:\ (OS)");
        assert_eq!(merged.full_path(first_drive_id), dir_d.path());
        assert_eq!(merged.full_path(second_drive_id), dir_c.path());

        // Path reconstruction & find_by_path across both mounted virtual drives
        let c_movie_path = dir_c.path().join("Users").join("Alice").join("movie.bin");
        let d_pack_path = dir_d.path().join("Games").join("RPG").join("pack.bin");

        let c_movie_id = merged
            .find_by_path(&c_movie_path)
            .expect("find movie.bin on C");
        let d_pack_id = merged
            .find_by_path(&d_pack_path)
            .expect("find pack.bin on D");
        assert!(!merged.is_virtual_node(c_movie_id));
        assert_eq!(merged.full_path(c_movie_id), c_movie_path);
        assert_eq!(merged.full_path(d_pack_id), d_pack_path);
        assert_eq!(merged.find_by_path(dir_c.path()), Some(second_drive_id));
        assert_eq!(merged.find_by_path(dir_d.path()), Some(first_drive_id));
        assert_eq!(merged.find_by_path(Path::new("This PC")), Some(merged.root));
        assert_eq!(
            merged.find_by_path(&dir_c.path().join("does_not_exist.txt")),
            None
        );

        // Combined analytics across both drives
        assert_eq!(merged.analytics.top_files.len(), 4);
        assert_eq!(merged.analytics.top_files[0].name, "pack.bin");
        assert_eq!(merged.analytics.top_files[0].full_path, d_pack_path);
        assert_eq!(merged.analytics.top_files[1].name, "movie.bin");
        assert_eq!(merged.analytics.top_files[1].full_path, c_movie_path);

        let bin_ext = merged
            .analytics
            .extensions
            .iter()
            .find(|e| e.extension == ".bin")
            .expect(".bin extension aggregated across both drives");
        assert_eq!(bin_ext.file_count, 2);
        assert_eq!(bin_ext.size, 32_768 + 65_536);
    }

    #[test]
    fn scan_all_disks_streaming_scans_multiple_drives_in_parallel() {
        let dir_a = tempdir().expect("tempdir A");
        let dir_b = tempdir().expect("tempdir B");

        for i in 0..4 {
            let sub_a = dir_a.path().join(format!("a_{i}"));
            let sub_b = dir_b.path().join(format!("b_{i}"));
            fs::create_dir_all(&sub_a).unwrap();
            fs::create_dir_all(&sub_b).unwrap();
            fs::write(sub_a.join("file_a.dat"), vec![1u8; 4096]).unwrap();
            fs::write(sub_b.join("file_b.log"), vec![2u8; 8192]).unwrap();
        }

        let drives = vec![
            DriveInfo {
                letter: 'C',
                path: dir_a.path().to_path_buf(),
                label: "Sys".to_string(),
                fs_name: "NTFS".to_string(),
                total_bytes: 100_000,
                free_bytes: 40_000,
                cluster_size: 4096,
            },
            DriveInfo {
                letter: 'D',
                path: dir_b.path().to_path_buf(),
                label: "Work".to_string(),
                fs_name: "NTFS".to_string(),
                total_bytes: 200_000,
                free_bytes: 120_000,
                cluster_size: 4096,
            },
        ];

        let progress = ScanProgress::new();
        let snapshots: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
        let snaps_cb = Arc::clone(&snapshots);

        let final_tree = scan_all_disks_streaming_with(
            &drives,
            Arc::clone(&progress),
            move |snap| {
                snaps_cb.lock().unwrap().push(snap.stats.is_partial);
            },
            |path, dp, cb| {
                let raw = win32::scan_parallel_win32_streaming_with_intervals(
                    path,
                    Arc::clone(&dp),
                    0,
                    0,
                    cb,
                )?;
                finalize_tree(raw, &dp)
            },
            0,
            0,
            0,
            true,
        )
        .expect("parallel multi-drive scan succeeded");

        assert!(progress.snapshot().done);
        assert_eq!(progress.snapshot().files_scanned, 8);
        assert_eq!(progress.snapshot().bytes_scanned, 4 * 4096 + 4 * 8192);
        assert!(!final_tree.stats.is_partial);
        assert!(final_tree.is_virtual_root);
        assert_eq!(final_tree.root_node().file_count, 8);
        assert_eq!(final_tree.root_node().size, 4 * 4096 + 4 * 8192);
        assert!(
            snapshots.lock().unwrap().iter().all(|&is_p| is_p),
            "all intermediate snapshots must have is_partial == true"
        );
    }
}
