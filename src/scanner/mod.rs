pub mod analytics;
pub mod export;
pub mod mft;
pub mod shell;
pub mod win32;

use crate::model::{ScanProgress, ScanTree, SortColumn, SortDir};
use std::path::Path;
use std::sync::Arc;

pub use analytics::compute_analytics;
pub use export::{export_csv, export_json};
pub use shell::{
    is_elevated, list_drives, move_to_recycle_bin, open_in_explorer, relaunch_as_admin,
    show_properties,
};

/// Scans `root`, automatically using direct NTFS MFT reading when elevated on a local NTFS volume,
/// and seamlessly falling back to parallel Win32 enumeration otherwise.
pub fn scan_path(root: &Path, progress: Arc<ScanProgress>) -> Result<ScanTree, String> {
    let normalized = normalize_scan_root(root);

    #[cfg(windows)]
    let tree_res = {
        if shell::is_elevated() {
            match mft::scan_ntfs_mft(&normalized, Arc::clone(&progress)) {
                Ok(tree) => Ok(tree),
                Err(_) if !progress.is_cancelled() => {
                    // Reset counters cleanly before fallback.
                    use std::sync::atomic::Ordering;
                    progress.files_scanned.store(0, Ordering::Relaxed);
                    progress.dirs_scanned.store(0, Ordering::Relaxed);
                    progress.bytes_scanned.store(0, Ordering::Relaxed);
                    progress.errors_count.store(0, Ordering::Relaxed);
                    win32::scan_parallel_win32(&normalized, Arc::clone(&progress))
                }
                Err(e) => Err(e),
            }
        } else {
            win32::scan_parallel_win32(&normalized, Arc::clone(&progress))
        }
    };

    #[cfg(not(windows))]
    let tree_res = win32::scan_parallel_win32(&normalized, Arc::clone(&progress));

    let mut tree = tree_res?;
    tree.recompute_aggregates();
    tree.sort_children(SortColumn::Allocated, SortDir::Desc);
    tree.analytics = analytics::compute_analytics(&tree);
    progress.mark_done();
    Ok(tree)
}

/// Scans `root` directly with the parallel Win32 scanner (useful for tests or non-MFT targets).
pub fn scan_path_win32(root: &Path, progress: Arc<ScanProgress>) -> Result<ScanTree, String> {
    let normalized = normalize_scan_root(root);
    let mut tree = win32::scan_parallel_win32(&normalized, Arc::clone(&progress))?;
    tree.recompute_aggregates();
    tree.sort_children(SortColumn::Allocated, SortDir::Desc);
    tree.analytics = analytics::compute_analytics(&tree);
    progress.mark_done();
    Ok(tree)
}

pub(crate) fn normalize_scan_root(root: &Path) -> std::path::PathBuf {
    let raw = root.to_string_lossy();
    let trimmed = raw.trim();
    // Handle bare drive letters like "C:" -> "C:\"
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return std::path::PathBuf::from(format!("{trimmed}\\"));
    }
    // Strip trailing backslashes except for drive roots like "C:\"
    if trimmed.len() > 3 && (trimmed.ends_with('\\') || trimmed.ends_with('/')) {
        let s = trimmed.trim_end_matches(['\\', '/']);
        if s.len() == 2 && s.as_bytes()[1] == b':' {
            return std::path::PathBuf::from(format!("{s}\\"));
        }
        return std::path::PathBuf::from(s);
    }
    std::path::PathBuf::from(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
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
    fn list_drives_finds_at_least_one_on_windows() {
        #[cfg(windows)]
        {
            let drives = list_drives();
            assert!(!drives.is_empty(), "expected at least C:\\ drive");
            assert!(drives.iter().any(|d| d.total_bytes > 0));
        }
    }
}
