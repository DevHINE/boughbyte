use crate::model::{
    FILE_ATTR_COMPRESSED, FILE_ATTR_DIRECTORY, FILE_ATTR_OFFLINE, FILE_ATTR_RECALL_ON_DATA_ACCESS,
    FILE_ATTR_RECALL_ON_OPEN, FILE_ATTR_REPARSE_POINT, FILE_ATTR_SPARSE, FsNode, NodeId,
    ScanEngineKind, ScanProgress, ScanStats, ScanTree, filetime_to_unix_secs, round_up_to_cluster,
};
use crate::scanner::shell::query_volume_info;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

struct DirTreeNode {
    name: String,
    is_dir: bool,
    size: u64,
    allocated: u64,
    modified: i64,
    attributes: u32,
    is_reparse: bool,
    is_cloud_offline: bool,
    is_compressed: bool,
    children: Vec<DirTreeNode>,
}

/// Scans `root` using parallel multi-threaded directory enumeration.
/// On Windows, uses `FindFirstFileExW` (`FindExInfoBasic` + `FIND_FIRST_EX_LARGE_FETCH`),
/// `\\?\` long path prefix, cluster rounding, `GetCompressedFileSizeW`, zero-hydration cloud
/// placeholder handling, and reparse-point cycle protection.
pub fn scan_parallel_win32(root: &Path, progress: Arc<ScanProgress>) -> Result<ScanTree, String> {
    let started = Instant::now();

    if !root.exists() {
        return Err(format!("Path does not exist: {}", root.display()));
    }
    if !root.is_dir() {
        return Err(format!("Path is not a directory: {}", root.display()));
    }

    let (fs_name, cluster_size, drive_total_bytes, drive_free_bytes) = query_volume_info(root);

    let root_children = scan_dir_entries(root, cluster_size, &progress, true)?;

    let elapsed_ms = started.elapsed().as_millis() as u64;
    let error_count = progress.errors_count.load(Ordering::Relaxed);

    let stats = ScanStats {
        elapsed_ms,
        engine: ScanEngineKind::ParallelWin32,
        cluster_size,
        fs_name,
        drive_total_bytes,
        drive_free_bytes,
        error_count,
        root_path: root.to_path_buf(),
    };

    let mut tree = ScanTree::new(root.to_path_buf(), stats);
    let estimated = (progress.files_scanned.load(Ordering::Relaxed)
        + progress.dirs_scanned.load(Ordering::Relaxed)) as usize;
    if estimated > 16 {
        tree.nodes.reserve(estimated);
    }

    // Flatten lock-free recursive tree into arena iteratively.
    let mut stack: Vec<(NodeId, Vec<DirTreeNode>)> = vec![(tree.root, root_children)];
    while let Some((parent_id, children)) = stack.pop() {
        for child in children {
            let is_dir = child.is_dir;
            let file_count = if is_dir { 0 } else { 1 };
            let node = FsNode {
                id: 0,
                parent: Some(parent_id),
                name: child.name,
                is_dir,
                size: child.size,
                allocated: child.allocated,
                file_count,
                folder_count: 0,
                modified: child.modified,
                attributes: child.attributes,
                is_reparse: child.is_reparse,
                is_cloud_offline: child.is_cloud_offline,
                is_compressed: child.is_compressed,
                children: Vec::new(),
            };
            let new_id = tree.add_node(parent_id, node);
            if !child.children.is_empty() {
                stack.push((new_id, child.children));
            }
        }
    }

    Ok(tree)
}

#[cfg(windows)]
fn scan_dir_entries(
    dir_path: &Path,
    cluster_size: u64,
    progress: &Arc<ScanProgress>,
    is_root: bool,
) -> Result<Vec<DirTreeNode>, String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Foundation::{ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{
        FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic, FindExSearchNameMatch,
        FindFirstFileExW, FindNextFileW, GetCompressedFileSizeW, INVALID_FILE_SIZE,
        WIN32_FIND_DATAW,
    };
    use windows::core::PCWSTR;

    if progress.is_cancelled() {
        return Ok(Vec::new());
    }

    progress.set_current_path(dir_path.to_string_lossy().into_owned());

    let pattern_wide = make_long_search_pattern(dir_path);
    let mut find_data = WIN32_FIND_DATAW::default();

    let handle = unsafe {
        FindFirstFileExW(
            PCWSTR(pattern_wide.as_ptr()),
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
            progress.errors_count.fetch_add(1, Ordering::Relaxed);
            if is_root {
                return Err(format!("Cannot access directory: {}", dir_path.display()));
            }
            return Ok(Vec::new());
        }
    };

    let mut files: Vec<DirTreeNode> = Vec::new();
    let mut subdirs: Vec<(DirTreeNode, PathBuf)> = Vec::new();
    let mut local_files = 0u64;
    let mut local_dirs = 0u64;
    let mut local_bytes = 0u64;

    loop {
        if progress.is_cancelled() {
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
            let os_name = OsString::from_wide(&find_data.cFileName[..name_len]);
            let name = os_name.to_string_lossy().into_owned();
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
                let dir_node = DirTreeNode {
                    name,
                    is_dir: true,
                    size: 0,
                    allocated: 0,
                    modified,
                    attributes: attrs,
                    is_reparse,
                    is_cloud_offline,
                    is_compressed,
                    children: Vec::new(),
                };
                if is_reparse {
                    // Never traverse into directory junctions/symlinks/mount points (loop & double-count guard).
                    files.push(dir_node);
                } else {
                    let mut child_path = dir_path.to_path_buf();
                    child_path.push(&os_name);
                    subdirs.push((dir_node, child_path));
                }
            } else {
                let size =
                    ((find_data.nFileSizeHigh as u64) << 32) | (find_data.nFileSizeLow as u64);

                let allocated = if is_cloud_offline || size == 0 {
                    // Never hydrate cloud/OneDrive placeholder files.
                    0
                } else if is_compressed || is_sparse {
                    let mut child_path = dir_path.to_path_buf();
                    child_path.push(&os_name);
                    let wide_file = to_long_wide_path(&child_path);
                    let mut high = 0u32;
                    let low = unsafe {
                        GetCompressedFileSizeW(PCWSTR(wide_file.as_ptr()), Some(&mut high))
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

                files.push(DirTreeNode {
                    name,
                    is_dir: false,
                    size,
                    allocated,
                    modified,
                    attributes: attrs,
                    is_reparse,
                    is_cloud_offline,
                    is_compressed,
                    children: Vec::new(),
                });
            }
        }

        let next_ok = unsafe { FindNextFileW(handle, &mut find_data) };
        if next_ok.is_err() {
            let err = unsafe { GetLastError() };
            if err != ERROR_NO_MORE_FILES {
                progress.errors_count.fetch_add(1, Ordering::Relaxed);
            }
            break;
        }
    }

    let _ = unsafe { FindClose(handle) };

    if local_files > 0 {
        progress
            .files_scanned
            .fetch_add(local_files, Ordering::Relaxed);
    }
    if local_dirs > 0 {
        progress
            .dirs_scanned
            .fetch_add(local_dirs, Ordering::Relaxed);
    }
    if local_bytes > 0 {
        progress
            .bytes_scanned
            .fetch_add(local_bytes, Ordering::Relaxed);
    }

    // Fan out subdirectories across rayon's work-stealing pool.
    let scanned_subdirs: Vec<DirTreeNode> = if subdirs.len() > 1 {
        subdirs
            .into_par_iter()
            .map(|(mut node, child_path)| {
                if let Ok(children) = scan_dir_entries(&child_path, cluster_size, progress, false) {
                    node.children = children;
                }
                node
            })
            .collect()
    } else {
        subdirs
            .into_iter()
            .map(|(mut node, child_path)| {
                if let Ok(children) = scan_dir_entries(&child_path, cluster_size, progress, false) {
                    node.children = children;
                }
                node
            })
            .collect()
    };

    let mut combined = Vec::with_capacity(files.len() + scanned_subdirs.len());
    combined.extend(scanned_subdirs);
    combined.extend(files);
    Ok(combined)
}

#[cfg(windows)]
fn to_long_path_string(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if raw.starts_with(r"\\?\") {
        raw.into_owned()
    } else if let Some(unc) = raw.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{unc}")
    } else {
        format!(r"\\?\{raw}")
    }
}

#[cfg(windows)]
fn to_long_wide_path(path: &Path) -> Vec<u16> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    let s = to_long_path_string(path);
    OsStr::new(&s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(windows)]
fn make_long_search_pattern(dir: &Path) -> Vec<u16> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    let mut s = to_long_path_string(dir);
    if !s.ends_with('\\') {
        s.push('\\');
    }
    s.push('*');
    OsStr::new(&s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(not(windows))]
fn scan_dir_entries(
    dir_path: &Path,
    cluster_size: u64,
    progress: &Arc<ScanProgress>,
    is_root: bool,
) -> Result<Vec<DirTreeNode>, String> {
    use std::time::UNIX_EPOCH;

    if progress.is_cancelled() {
        return Ok(Vec::new());
    }
    let read_dir = match std::fs::read_dir(dir_path) {
        Ok(rd) => rd,
        Err(e) => {
            progress.errors_count.fetch_add(1, Ordering::Relaxed);
            if is_root {
                return Err(format!(
                    "Cannot access directory {}: {e}",
                    dir_path.display()
                ));
            }
            return Ok(Vec::new());
        }
    };

    let mut files = Vec::new();
    let mut subdirs = Vec::new();
    for entry in read_dir.flatten() {
        let Ok(meta) = entry.metadata() else {
            progress.errors_count.fetch_add(1, Ordering::Relaxed);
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
            progress.dirs_scanned.fetch_add(1, Ordering::Relaxed);
            let node = DirTreeNode {
                name,
                is_dir: true,
                size: 0,
                allocated: 0,
                modified,
                attributes: FILE_ATTR_DIRECTORY,
                is_reparse: is_symlink,
                is_cloud_offline: false,
                is_compressed: false,
                children: Vec::new(),
            };
            if is_symlink {
                files.push(node);
            } else {
                subdirs.push((node, entry.path()));
            }
        } else {
            let size = meta.len();
            progress.files_scanned.fetch_add(1, Ordering::Relaxed);
            progress.bytes_scanned.fetch_add(size, Ordering::Relaxed);
            files.push(DirTreeNode {
                name,
                is_dir: false,
                size,
                allocated: round_up_to_cluster(size, cluster_size),
                modified,
                attributes: 0,
                is_reparse: is_symlink,
                is_cloud_offline: false,
                is_compressed: false,
                children: Vec::new(),
            });
        }
    }

    let scanned_subdirs: Vec<DirTreeNode> = subdirs
        .into_par_iter()
        .map(|(mut node, p)| {
            if let Ok(children) = scan_dir_entries(&p, cluster_size, progress, false) {
                node.children = children;
            }
            node
        })
        .collect();

    let mut combined = Vec::with_capacity(files.len() + scanned_subdirs.len());
    combined.extend(scanned_subdirs);
    combined.extend(files);
    Ok(combined)
}
