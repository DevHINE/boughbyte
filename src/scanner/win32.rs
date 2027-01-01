use crate::model::{
    FILE_ATTR_COMPRESSED, FILE_ATTR_DIRECTORY, FILE_ATTR_OFFLINE, FILE_ATTR_RECALL_ON_DATA_ACCESS,
    FILE_ATTR_RECALL_ON_OPEN, FILE_ATTR_REPARSE_POINT, FILE_ATTR_SPARSE, FsNode, NodeId,
    ScanAnalytics, ScanEngineKind, ScanProgress, ScanStats, ScanTree, SortColumn, SortDir,
    filetime_to_unix_secs, round_up_to_cluster,
};
use crate::scanner::shell::query_volume_info;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const DEFAULT_FIRST_SNAPSHOT_MS: u64 = 75;
const DEFAULT_MIN_SNAPSHOT_INTERVAL_MS: u64 = 110;
const MEDIUM_TREE_SNAPSHOT_INTERVAL_MS: u64 = 220;
const LARGE_TREE_SNAPSHOT_INTERVAL_MS: u64 = 340;
const MAX_SNAPSHOT_INTERVAL_MS: u64 = 450;
const PATH_UPDATE_INTERVAL_MS: u64 = 55;
const PROGRESS_FLUSH_BATCH_SIZE: u64 = 64;

const HOT_MODIFIED_SECS: i64 = 30 * 86_400; // 30 days
const COLD_MODIFIED_SECS: i64 = 365 * 86_400; // 1 year

/// Priority tier for staged smart syncing:
/// - Tier 0 (`Hot`): Frequently changing user/active folders & recently modified dirs (synced FIRST)
/// - Tier 1 (`Standard`): Installed apps, games, and normal folders (synced SECOND)
/// - Tier 2 (`Cold`): Old untouched folders & massive rarely-changing system/archive trees (synced LAST)
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SyncPriorityTier {
    Hot = 0,
    Standard = 1,
    Cold = 2,
}

impl SyncPriorityTier {
    fn stage_label(self) -> &'static str {
        match self {
            SyncPriorityTier::Hot => "Stage 1/3 • Fast & Active",
            SyncPriorityTier::Standard => "Stage 2/3 • Apps & Data",
            SyncPriorityTier::Cold => "Stage 3/3 • System & Archive",
        }
    }
}

/// Classifies a directory into a smart sync priority tier using its name and last-modified time
/// (zero extra filesystem calls — uses metadata already returned by `FindFirstFileExW`).
pub(crate) fn classify_dir_sync_tier(
    name: &str,
    modified_unix: i64,
    now_unix: i64,
) -> SyncPriorityTier {
    let lower = name.to_ascii_lowercase();

    // Cold/heavy system, cache-monster, and build-artifact directories always sync last so they
    // never block active user folders from showing up right away.
    if matches!(
        lower.as_str(),
        "windows"
            | "winsxs"
            | "system32"
            | "syswow64"
            | "servicing"
            | "assembly"
            | "installer"
            | "softwaredistribution"
            | "$recycle.bin"
            | "system volume information"
            | "recovery"
            | "msocache"
            | "perflogs"
            | "windows.old"
            | "node_modules"
            | ".git"
            | "target"
            | "driverstore"
            | "winsxs_backup"
    ) {
        return SyncPriorityTier::Cold;
    }

    // Hot active user & frequently changing folders always sync first!
    if matches!(
        lower.as_str(),
        "users"
            | "desktop"
            | "downloads"
            | "documents"
            | "pictures"
            | "videos"
            | "music"
            | "onedrive"
            | "saved games"
            | "temp"
            | "tmp"
            | "projects"
            | "work"
    ) {
        return SyncPriorityTier::Hot;
    }

    // Standard installed programs & games
    if matches!(
        lower.as_str(),
        "program files"
            | "program files (x86)"
            | "programdata"
            | "appdata"
            | "games"
            | "steam"
            | "steamlibrary"
            | "epic games"
            | "riot games"
            | "xboxgames"
            | "nvidia"
            | "amd"
    ) {
        return SyncPriorityTier::Standard;
    }

    // Otherwise classify dynamically by recency (frequently updated vs old untouched archive).
    if modified_unix > 0 && now_unix > modified_unix {
        let age_secs = now_unix - modified_unix;
        if age_secs <= HOT_MODIFIED_SECS {
            return SyncPriorityTier::Hot;
        }
        if age_secs >= COLD_MODIFIED_SECS {
            return SyncPriorityTier::Cold;
        }
    }

    SyncPriorityTier::Standard
}

/// Scans `root` using parallel multi-threaded directory enumeration without intermediate snapshots.
pub fn scan_parallel_win32(root: &Path, progress: Arc<ScanProgress>) -> Result<ScanTree, String> {
    scan_parallel_win32_impl(
        root,
        progress,
        false,
        DEFAULT_FIRST_SNAPSHOT_MS,
        DEFAULT_MIN_SNAPSHOT_INTERVAL_MS,
        &|_| {},
    )
}

/// Scans `root` using parallel multi-threaded Win32 enumeration (`FindFirstFileExW` with
/// `FindExInfoBasic` + `FIND_FIRST_EX_LARGE_FETCH`, direct `\\?\` UTF-16 wide paths,
/// per-directory batched arena insertion, and throttled live `ScanTree` snapshots).
///
/// Intermediate snapshots passed to `on_snapshot` have `stats.is_partial == true`, stable `NodeId`s,
/// computed aggregates, sorted children, and empty analytics (analytics are computed once at completion).
pub fn scan_parallel_win32_streaming<F>(
    root: &Path,
    progress: Arc<ScanProgress>,
    on_snapshot: F,
) -> Result<ScanTree, String>
where
    F: Fn(ScanTree) + Send + Sync,
{
    scan_parallel_win32_impl(
        root,
        progress,
        true,
        DEFAULT_FIRST_SNAPSHOT_MS,
        DEFAULT_MIN_SNAPSHOT_INTERVAL_MS,
        &on_snapshot,
    )
}

#[cfg(test)]
pub(crate) fn scan_parallel_win32_streaming_with_intervals<F>(
    root: &Path,
    progress: Arc<ScanProgress>,
    first_snapshot_ms: u64,
    min_interval_ms: u64,
    on_snapshot: F,
) -> Result<ScanTree, String>
where
    F: Fn(ScanTree) + Send + Sync,
{
    scan_parallel_win32_impl(
        root,
        progress,
        true,
        first_snapshot_ms,
        min_interval_ms,
        &on_snapshot,
    )
}

struct StreamContext<'a> {
    arena: Mutex<Vec<FsNode>>,
    root_path: PathBuf,
    fs_name: String,
    cluster_size: u64,
    drive_total_bytes: u64,
    drive_free_bytes: u64,
    started: Instant,
    now_unix: i64,
    progress: Arc<ScanProgress>,
    emit_snapshots: bool,
    min_interval_ms: u64,
    next_snapshot_ms: AtomicU64,
    next_path_update_ms: AtomicU64,
    snapshot_in_progress: AtomicBool,
    on_snapshot: &'a (dyn Fn(ScanTree) + Send + Sync),
}

impl<'a> StreamContext<'a> {
    fn maybe_update_current_path(&self, wide_or_str: impl FnOnce() -> String) {
        let elapsed = self.started.elapsed().as_millis() as u64;
        let due = self.next_path_update_ms.load(Ordering::Relaxed);
        if elapsed >= due
            && self
                .next_path_update_ms
                .compare_exchange(
                    due,
                    elapsed.saturating_add(PATH_UPDATE_INTERVAL_MS),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                )
                .is_ok()
        {
            self.progress.set_current_path(wide_or_str());
        }
    }

    fn maybe_emit_snapshot(&self, force_initial: bool) {
        if !self.emit_snapshots || self.progress.is_cancelled() {
            return;
        }
        let elapsed = self.started.elapsed().as_millis() as u64;
        if !force_initial && elapsed < self.next_snapshot_ms.load(Ordering::Relaxed) {
            return;
        }
        if self
            .snapshot_in_progress
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
        {
            return;
        }

        struct ResetFlag<'b>(&'b AtomicBool);
        impl Drop for ResetFlag<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _reset = ResetFlag(&self.snapshot_in_progress);

        let snap_started = Instant::now();
        let nodes_clone = {
            let Ok(guard) = self.arena.lock() else {
                return;
            };
            guard.clone()
        };

        let stats = ScanStats {
            elapsed_ms: self.started.elapsed().as_millis() as u64,
            engine: ScanEngineKind::ParallelWin32,
            cluster_size: self.cluster_size,
            fs_name: self.fs_name.clone(),
            drive_total_bytes: self.drive_total_bytes,
            drive_free_bytes: self.drive_free_bytes,
            error_count: self.progress.errors_count.load(Ordering::Relaxed),
            root_path: self.root_path.clone(),
            is_partial: true,
        };

        let mut tree = ScanTree {
            nodes: nodes_clone,
            root: 0,
            root_path: self.root_path.clone(),
            stats,
            analytics: ScanAnalytics::default(),
            is_virtual_root: false,
            virtual_mount_paths: Vec::new(),
        };
        let node_count = tree.nodes.len();
        tree.recompute_aggregates();
        tree.sort_children(SortColumn::Allocated, SortDir::Desc);

        (self.on_snapshot)(tree);

        let build_ms = snap_started.elapsed().as_millis() as u64;
        let next_delay = if self.min_interval_ms == 0 {
            0
        } else {
            let adaptive_min = if node_count >= 250_000 {
                LARGE_TREE_SNAPSHOT_INTERVAL_MS.max(self.min_interval_ms)
            } else if node_count >= 50_000 {
                MEDIUM_TREE_SNAPSHOT_INTERVAL_MS.max(self.min_interval_ms)
            } else {
                self.min_interval_ms
            };
            build_ms
                .saturating_mul(2)
                .clamp(adaptive_min, MAX_SNAPSHOT_INTERVAL_MS)
        };
        self.next_snapshot_ms.store(
            self.started
                .elapsed()
                .as_millis()
                .saturating_add(next_delay as u128) as u64,
            Ordering::Relaxed,
        );
    }
}

fn scan_parallel_win32_impl(
    root: &Path,
    progress: Arc<ScanProgress>,
    emit_snapshots: bool,
    first_snapshot_ms: u64,
    min_interval_ms: u64,
    on_snapshot: &(dyn Fn(ScanTree) + Send + Sync),
) -> Result<ScanTree, String> {
    let started = Instant::now();

    if !root.exists() {
        return Err(format!("Path does not exist: {}", root.display()));
    }
    if !root.is_dir() {
        return Err(format!("Path is not a directory: {}", root.display()));
    }

    #[cfg(windows)]
    try_enable_backup_privilege();

    let (fs_name, cluster_size, drive_total_bytes, drive_free_bytes) = query_volume_info(root);

    let init_stats = ScanStats {
        elapsed_ms: 0,
        engine: ScanEngineKind::ParallelWin32,
        cluster_size,
        fs_name: fs_name.clone(),
        drive_total_bytes,
        drive_free_bytes,
        error_count: 0,
        root_path: root.to_path_buf(),
        is_partial: false,
    };
    let initial_tree = ScanTree::new(root.to_path_buf(), init_stats);
    let mut initial_nodes = initial_tree.nodes;
    initial_nodes.reserve(16_384);

    let now_unix = chrono::Utc::now().timestamp();
    let ctx = StreamContext {
        arena: Mutex::new(initial_nodes),
        root_path: root.to_path_buf(),
        fs_name,
        cluster_size,
        drive_total_bytes,
        drive_free_bytes,
        started,
        now_unix,
        progress: Arc::clone(&progress),
        emit_snapshots,
        min_interval_ms,
        next_snapshot_ms: AtomicU64::new(first_snapshot_ms),
        next_path_update_ms: AtomicU64::new(0),
        snapshot_in_progress: AtomicBool::new(false),
        on_snapshot,
    };

    // Build a dedicated high-concurrency pool (3x logical CPUs, clamped 16..=64) to keep the
    // NVMe / Windows filesystem I/O queue saturated during traversal, then drop it immediately
    // on scan completion so worker threads are reclaimed and idle CPU returns to 0%.
    let logical_cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(8);
    let num_threads = logical_cpus.saturating_mul(3).clamp(16, 64);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(num_threads)
        .thread_name(|i| format!("bb-win32-{i}"))
        .build()
        .or_else(|_| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(logical_cpus.max(2))
                .thread_name(|i| format!("bb-win32-{i}"))
                .build()
        });

    let run_scan = || -> Result<(), String> {
        #[cfg(windows)]
        {
            let root_wide = to_long_wide_base(root);
            scan_dir_live_win32(0, &root_wide, &ctx, 0)
        }

        #[cfg(not(windows))]
        {
            scan_dir_live_portable(0, root, &ctx, 0)
        }
    };

    let scan_res = match pool {
        Ok(pool) => {
            let res = pool.install(run_scan);
            drop(pool);
            res
        }
        Err(_) => run_scan(),
    };
    scan_res?;

    let elapsed_ms = started.elapsed().as_millis() as u64;
    let error_count = progress.errors_count.load(Ordering::Relaxed);
    let nodes = ctx
        .arena
        .into_inner()
        .map_err(|_| "Scanner arena mutex poisoned".to_string())?;

    let stats = ScanStats {
        elapsed_ms,
        engine: ScanEngineKind::ParallelWin32,
        cluster_size: ctx.cluster_size,
        fs_name: ctx.fs_name,
        drive_total_bytes: ctx.drive_total_bytes,
        drive_free_bytes: ctx.drive_free_bytes,
        error_count,
        root_path: ctx.root_path.clone(),
        is_partial: false,
    };

    Ok(ScanTree {
        nodes,
        root: 0,
        root_path: ctx.root_path,
        stats,
        analytics: Default::default(),
        is_virtual_root: false,
        virtual_mount_paths: Vec::new(),
    })
}

#[cfg(windows)]
fn scan_dir_live_win32(
    parent_id: NodeId,
    dir_wide: &[u16],
    ctx: &StreamContext<'_>,
    depth: u32,
) -> Result<(), String> {
    let is_root = depth == 0;
    use windows::Win32::Foundation::{ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{
        FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic, FindExSearchNameMatch,
        FindFirstFileExW, FindNextFileW, GetCompressedFileSizeW, INVALID_FILE_SIZE,
        WIN32_FIND_DATAW,
    };
    use windows::core::PCWSTR;

    if ctx.progress.is_cancelled() {
        return Ok(());
    }

    ctx.maybe_update_current_path(|| display_wide_path(dir_wide));

    // Reusable UTF-16 buffer for search pattern (`<dir_wide>\*\0`) and GetCompressedFileSizeW.
    let base_slash_len = dir_wide.len() + 1;
    let mut scratch: Vec<u16> = Vec::with_capacity(base_slash_len + 64);
    scratch.extend_from_slice(dir_wide);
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
    };

    let handle = match handle {
        Ok(h) if h != INVALID_HANDLE_VALUE => h,
        Ok(_) | Err(_) => {
            ctx.progress.errors_count.fetch_add(1, Ordering::Relaxed);
            if is_root {
                return Err(format!(
                    "Cannot access directory: {}",
                    display_wide_path(dir_wide)
                ));
            }
            return Ok(());
        }
    };

    struct FindHandleGuard(windows::Win32::Foundation::HANDLE);
    impl Drop for FindHandleGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = FindClose(self.0);
            }
        }
    }
    let _find_guard = FindHandleGuard(handle);

    let mut batch_nodes: Vec<FsNode> = Vec::with_capacity(32);
    // (index within `batch_nodes`, wide path to recurse into, smart priority tier)
    let mut subdir_paths: Vec<(usize, Vec<u16>, SyncPriorityTier)> = Vec::new();
    let mut local_files = 0u64;
    let mut local_dirs = 0u64;
    let mut local_bytes = 0u64;
    let cluster_size = ctx.cluster_size;

    loop {
        if ctx.progress.is_cancelled() {
            break;
        }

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
            let name = utf16_to_string_fast(name_wide);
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

            if is_dir {
                local_dirs += 1;
                let batch_idx = batch_nodes.len();
                batch_nodes.push(FsNode {
                    id: 0,
                    parent: Some(parent_id),
                    name,
                    is_dir: true,
                    size: 0,
                    allocated: 0,
                    file_count: 0,
                    folder_count: 0,
                    modified,
                    attributes: attrs,
                    is_reparse,
                    is_cloud_offline,
                    is_compressed,
                    children: Vec::new(),
                });
                // Never traverse into directory junctions/symlinks/mount points (loop & double-count guard).
                if !is_reparse {
                    let tier = if depth <= 1 {
                        classify_dir_sync_tier(&batch_nodes[batch_idx].name, modified, ctx.now_unix)
                    } else {
                        SyncPriorityTier::Standard
                    };
                    let mut child_wide = Vec::with_capacity(base_slash_len + name_len);
                    child_wide.extend_from_slice(dir_wide);
                    child_wide.push(b'\\' as u16);
                    child_wide.extend_from_slice(name_wide);
                    subdir_paths.push((batch_idx, child_wide, tier));
                }
            } else {
                let size =
                    ((find_data.nFileSizeHigh as u64) << 32) | (find_data.nFileSizeLow as u64);

                let allocated = if is_cloud_offline || size == 0 {
                    // Never hydrate cloud/OneDrive placeholder files.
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
                        round_up_to_cluster(size, cluster_size)
                    }
                } else {
                    round_up_to_cluster(size, cluster_size)
                };

                local_files += 1;
                local_bytes = local_bytes.saturating_add(size);

                batch_nodes.push(FsNode {
                    id: 0,
                    parent: Some(parent_id),
                    name,
                    is_dir: false,
                    size,
                    allocated,
                    file_count: 1,
                    folder_count: 0,
                    modified,
                    attributes: attrs,
                    is_reparse,
                    is_cloud_offline,
                    is_compressed,
                    children: Vec::new(),
                });
            }

            if local_files + local_dirs >= PROGRESS_FLUSH_BATCH_SIZE {
                if local_files > 0 {
                    ctx.progress
                        .files_scanned
                        .fetch_add(local_files, Ordering::Relaxed);
                    local_files = 0;
                }
                if local_dirs > 0 {
                    ctx.progress
                        .dirs_scanned
                        .fetch_add(local_dirs, Ordering::Relaxed);
                    local_dirs = 0;
                }
                if local_bytes > 0 {
                    ctx.progress
                        .bytes_scanned
                        .fetch_add(local_bytes, Ordering::Relaxed);
                    local_bytes = 0;
                }
            }
        }

        let next_ok = unsafe { FindNextFileW(handle, &mut find_data) };
        if next_ok.is_err() {
            let err = unsafe { GetLastError() };
            if err != ERROR_NO_MORE_FILES {
                ctx.progress.errors_count.fetch_add(1, Ordering::Relaxed);
            }
            break;
        }
    }

    drop(_find_guard);

    if local_files > 0 {
        ctx.progress
            .files_scanned
            .fetch_add(local_files, Ordering::Relaxed);
    }
    if local_dirs > 0 {
        ctx.progress
            .dirs_scanned
            .fetch_add(local_dirs, Ordering::Relaxed);
    }
    if local_bytes > 0 {
        ctx.progress
            .bytes_scanned
            .fetch_add(local_bytes, Ordering::Relaxed);
    }

    // Acquire arena lock ONCE for a fast contiguous append; construct recursion list outside the lock.
    let mut recurse_targets: Vec<(NodeId, Vec<u16>, SyncPriorityTier)> = if !batch_nodes.is_empty()
    {
        let base_id = {
            let mut nodes = ctx
                .arena
                .lock()
                .map_err(|_| "Scanner arena mutex poisoned".to_string())?;
            let base_id = nodes.len();
            let count = batch_nodes.len();
            for (offset, node) in batch_nodes.iter_mut().enumerate() {
                node.id = base_id + offset;
            }
            nodes.append(&mut batch_nodes);
            if let Some(parent) = nodes.get_mut(parent_id) {
                parent.children.extend(base_id..base_id + count);
            }
            base_id
        };

        subdir_paths
            .into_iter()
            .map(|(batch_idx, child_wide, tier)| (base_id + batch_idx, child_wide, tier))
            .collect()
    } else {
        Vec::new()
    };

    // Emit initial snapshot immediately once root's top-level entries are discovered,
    // or whenever the adaptive streaming interval elapses.
    ctx.maybe_emit_snapshot(is_root && !recurse_targets.is_empty());

    let next_depth = depth.saturating_add(1);

    // At root level (`depth == 0`), run smart staged priority syncing:
    // Stage 1: Fast/active & recently modified folders -> Stage 2: Apps/Games -> Stage 3: Cold/System.
    // Every stage finishes completely so the final result is always a 100% comprehensive sync!
    if depth == 0 && recurse_targets.len() > 1 {
        let mut hot = Vec::new();
        let mut standard = Vec::new();
        let mut cold = Vec::new();
        for item in recurse_targets {
            match item.2 {
                SyncPriorityTier::Hot => hot.push((item.0, item.1)),
                SyncPriorityTier::Standard => standard.push((item.0, item.1)),
                SyncPriorityTier::Cold => cold.push((item.0, item.1)),
            }
        }
        let stages = [
            (SyncPriorityTier::Hot, hot),
            (SyncPriorityTier::Standard, standard),
            (SyncPriorityTier::Cold, cold),
        ];
        for (tier, targets) in stages {
            if ctx.progress.is_cancelled() || targets.is_empty() {
                continue;
            }
            ctx.progress.set_current_path(format!(
                "{} — {}",
                tier.stage_label(),
                ctx.root_path.display()
            ));
            if targets.len() > 1 {
                targets.into_par_iter().for_each(|(child_id, child_wide)| {
                    let _ = scan_dir_live_win32(child_id, &child_wide, ctx, next_depth);
                });
            } else {
                for (child_id, child_wide) in targets {
                    let _ = scan_dir_live_win32(child_id, &child_wide, ctx, next_depth);
                }
            }
            // Emit a clean live snapshot right as each priority stage completes!
            ctx.maybe_emit_snapshot(true);
        }
    } else {
        if depth == 1 && recurse_targets.len() > 1 {
            recurse_targets.sort_unstable_by_key(|(_, _, tier)| *tier);
        }
        if recurse_targets.len() > 1 {
            recurse_targets
                .into_par_iter()
                .for_each(|(child_id, child_wide, _)| {
                    let _ = scan_dir_live_win32(child_id, &child_wide, ctx, next_depth);
                });
        } else {
            for (child_id, child_wide, _) in recurse_targets {
                let _ = scan_dir_live_win32(child_id, &child_wide, ctx, next_depth);
            }
        }
    }

    Ok(())
}

/// Best-effort enablement of `SeBackupPrivilege` so elevated Win32 scans avoid unnecessary
/// `Access Denied` errors on protected system folders. Silent no-op when non-elevated.
#[cfg(windows)]
fn try_enable_backup_privilege() {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
    use windows::Win32::Security::{
        AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_BACKUP_NAME,
        SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
        .is_err()
        {
            return;
        }
        struct TokenGuard(HANDLE);
        impl Drop for TokenGuard {
            fn drop(&mut self) {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
        let _guard = TokenGuard(token);

        let mut luid = LUID::default();
        if LookupPrivilegeValueW(None, SE_BACKUP_NAME, &mut luid).is_err() {
            return;
        }
        let tp = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        let _ = AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None);
    }
}

/// Fast UTF-16 to `String` conversion with a zero-overhead ASCII fast path (99%+ of Windows names).
#[cfg(windows)]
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

/// Converts a filesystem path into a normalized Win32 extended-length UTF-16 base path
/// (without trailing backslash or NUL terminator):
/// - `C:\` -> `\\?\C:`
/// - `C:\Users\me\` -> `\\?\C:\Users\me`
/// - `\\server\share\` -> `\\?\UNC\server\share`
#[cfg(windows)]
fn to_long_wide_base(path: &Path) -> Vec<u16> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    let raw = path.to_string_lossy();
    let normalized = raw.replace('/', "\\");
    let trimmed = normalized.trim_end_matches('\\');
    let prefixed = if trimmed.starts_with(r"\\?\") {
        trimmed.to_string()
    } else if let Some(unc) = trimmed.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{unc}")
    } else {
        format!(r"\\?\{trimmed}")
    };

    OsStr::new(&prefixed).encode_wide().collect()
}

#[cfg(windows)]
fn display_wide_path(dir_wide: &[u16]) -> String {
    let s = String::from_utf16_lossy(dir_wide);
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        if rest.len() == 2 && rest.as_bytes()[1] == b':' {
            format!("{rest}\\")
        } else {
            rest.to_string()
        }
    } else {
        s
    }
}

#[cfg(not(windows))]
fn scan_dir_live_portable(
    parent_id: NodeId,
    dir_path: &Path,
    ctx: &StreamContext<'_>,
    depth: u32,
) -> Result<(), String> {
    let is_root = depth == 0;
    use std::time::UNIX_EPOCH;

    if ctx.progress.is_cancelled() {
        return Ok(());
    }

    ctx.maybe_update_current_path(|| dir_path.to_string_lossy().into_owned());

    let read_dir = match std::fs::read_dir(dir_path) {
        Ok(rd) => rd,
        Err(e) => {
            ctx.progress.errors_count.fetch_add(1, Ordering::Relaxed);
            if is_root {
                return Err(format!(
                    "Cannot access directory {}: {e}",
                    dir_path.display()
                ));
            }
            return Ok(());
        }
    };

    let mut batch_nodes: Vec<FsNode> = Vec::with_capacity(32);
    let mut subdir_paths: Vec<(usize, PathBuf)> = Vec::new();
    let mut local_files = 0u64;
    let mut local_dirs = 0u64;
    let mut local_bytes = 0u64;

    for entry in read_dir.flatten() {
        if ctx.progress.is_cancelled() {
            break;
        }
        let Ok(meta) = entry.symlink_metadata() else {
            ctx.progress.errors_count.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        let is_symlink = meta.file_type().is_symlink();
        let is_dir = meta.is_dir();
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_dir {
            local_dirs += 1;
            let batch_idx = batch_nodes.len();
            batch_nodes.push(FsNode {
                id: 0,
                parent: Some(parent_id),
                name,
                is_dir: true,
                size: 0,
                allocated: 0,
                file_count: 0,
                folder_count: 0,
                modified,
                attributes: FILE_ATTR_DIRECTORY,
                is_reparse: is_symlink,
                is_cloud_offline: false,
                is_compressed: false,
                children: Vec::new(),
            });
            if !is_symlink {
                subdir_paths.push((batch_idx, entry.path()));
            }
        } else {
            let size = meta.len();
            local_files += 1;
            local_bytes = local_bytes.saturating_add(size);
            batch_nodes.push(FsNode {
                id: 0,
                parent: Some(parent_id),
                name,
                is_dir: false,
                size,
                allocated: round_up_to_cluster(size, ctx.cluster_size),
                file_count: 1,
                folder_count: 0,
                modified,
                attributes: 0,
                is_reparse: is_symlink,
                is_cloud_offline: false,
                is_compressed: false,
                children: Vec::new(),
            });
        }

        if local_files + local_dirs >= PROGRESS_FLUSH_BATCH_SIZE {
            if local_files > 0 {
                ctx.progress
                    .files_scanned
                    .fetch_add(local_files, Ordering::Relaxed);
                local_files = 0;
            }
            if local_dirs > 0 {
                ctx.progress
                    .dirs_scanned
                    .fetch_add(local_dirs, Ordering::Relaxed);
                local_dirs = 0;
            }
            if local_bytes > 0 {
                ctx.progress
                    .bytes_scanned
                    .fetch_add(local_bytes, Ordering::Relaxed);
                local_bytes = 0;
            }
        }
    }

    if local_files > 0 {
        ctx.progress
            .files_scanned
            .fetch_add(local_files, Ordering::Relaxed);
    }
    if local_dirs > 0 {
        ctx.progress
            .dirs_scanned
            .fetch_add(local_dirs, Ordering::Relaxed);
    }
    if local_bytes > 0 {
        ctx.progress
            .bytes_scanned
            .fetch_add(local_bytes, Ordering::Relaxed);
    }

    let recurse_targets: Vec<(NodeId, PathBuf)> = if !batch_nodes.is_empty() {
        let base_id = {
            let mut nodes = ctx
                .arena
                .lock()
                .map_err(|_| "Scanner arena mutex poisoned".to_string())?;
            let base_id = nodes.len();
            let count = batch_nodes.len();
            for (offset, node) in batch_nodes.iter_mut().enumerate() {
                node.id = base_id + offset;
            }
            nodes.append(&mut batch_nodes);
            if let Some(parent) = nodes.get_mut(parent_id) {
                parent.children.extend(base_id..base_id + count);
            }
            base_id
        };
        subdir_paths
            .into_iter()
            .map(|(batch_idx, child_path)| (base_id + batch_idx, child_path))
            .collect()
    } else {
        Vec::new()
    };

    ctx.maybe_emit_snapshot(is_root && !recurse_targets.is_empty());

    let next_depth = depth.saturating_add(1);
    if recurse_targets.len() > 1 {
        recurse_targets
            .into_par_iter()
            .for_each(|(child_id, child_path)| {
                let _ = scan_dir_live_portable(child_id, &child_path, ctx, next_depth);
            });
    } else {
        for (child_id, child_path) in recurse_targets {
            let _ = scan_dir_live_portable(child_id, &child_path, ctx, next_depth);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_sync_tier_prioritizes_active_user_and_recent_dirs_before_cold_system() {
        let now = 1_800_000_000_i64;
        assert_eq!(
            classify_dir_sync_tier("Users", now - 900_000_000, now),
            SyncPriorityTier::Hot
        );
        assert_eq!(
            classify_dir_sync_tier("Downloads", now - 900_000_000, now),
            SyncPriorityTier::Hot
        );
        assert_eq!(
            classify_dir_sync_tier("MyRecentProject", now - 3 * 86_400, now),
            SyncPriorityTier::Hot
        );
        assert_eq!(
            classify_dir_sync_tier("Program Files", now - 200 * 86_400, now),
            SyncPriorityTier::Standard
        );
        assert_eq!(
            classify_dir_sync_tier("Windows", now - 10, now),
            SyncPriorityTier::Cold
        );
        assert_eq!(
            classify_dir_sync_tier("WinSxS", now - 10, now),
            SyncPriorityTier::Cold
        );
        assert_eq!(
            classify_dir_sync_tier("OldArchive2020", now - 600 * 86_400, now),
            SyncPriorityTier::Cold
        );
    }
}
