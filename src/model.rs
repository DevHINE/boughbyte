use chrono::{DateTime, Local, TimeZone};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};

pub type NodeId = usize;

/// Win32 file attribute bitflags (re-exported as plain constants for cross-platform safety).
pub const FILE_ATTR_READONLY: u32 = 0x0000_0001;
pub const FILE_ATTR_HIDDEN: u32 = 0x0000_0002;
pub const FILE_ATTR_SYSTEM: u32 = 0x0000_0004;
pub const FILE_ATTR_DIRECTORY: u32 = 0x0000_0010;
pub const FILE_ATTR_ARCHIVE: u32 = 0x0000_0020;
pub const FILE_ATTR_SPARSE: u32 = 0x0000_0200;
pub const FILE_ATTR_REPARSE_POINT: u32 = 0x0000_0400;
pub const FILE_ATTR_COMPRESSED: u32 = 0x0000_0800;
pub const FILE_ATTR_OFFLINE: u32 = 0x0000_1000;
pub const FILE_ATTR_ENCRYPTED: u32 = 0x0000_4000;
pub const FILE_ATTR_RECALL_ON_OPEN: u32 = 0x0004_0000;
pub const FILE_ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsNode {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub name: String,
    pub is_dir: bool,
    /// Logical file size in bytes (recursive sum for directories).
    pub size: u64,
    /// Physical allocated bytes on disk (recursive sum for directories; 0 for MFT-resident or offline cloud placeholders).
    pub allocated: u64,
    /// Total files in this node (1 for a file, recursive count for a directory).
    pub file_count: u64,
    /// Total subfolders in this node (0 for a file, recursive count for a directory).
    pub folder_count: u64,
    /// Last modified UNIX timestamp in seconds (recursive max for directories).
    pub modified: i64,
    /// Raw Win32 FILE_ATTRIBUTE_* flags.
    pub attributes: u32,
    pub is_reparse: bool,
    pub is_cloud_offline: bool,
    pub is_compressed: bool,
    pub children: Vec<NodeId>,
}

impl FsNode {
    /// Returns the lowercase file extension without leading dot, or empty string for directories / extensionless files.
    pub fn extension(&self) -> String {
        if self.is_dir {
            return String::new();
        }
        Path::new(&self.name)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default()
    }

    /// Compact TreeSize-style attribute letters: R H S D A C P O L E
    pub fn attributes_string(&self) -> String {
        let mut s = String::with_capacity(10);
        let a = self.attributes;
        if a & FILE_ATTR_READONLY != 0 {
            s.push('R');
        }
        if a & FILE_ATTR_HIDDEN != 0 {
            s.push('H');
        }
        if a & FILE_ATTR_SYSTEM != 0 {
            s.push('S');
        }
        if self.is_dir || a & FILE_ATTR_DIRECTORY != 0 {
            s.push('D');
        }
        if a & FILE_ATTR_ARCHIVE != 0 {
            s.push('A');
        }
        if self.is_compressed || a & FILE_ATTR_COMPRESSED != 0 {
            s.push('C');
        }
        if a & FILE_ATTR_SPARSE != 0 {
            s.push('P');
        }
        if self.is_cloud_offline || a & (FILE_ATTR_OFFLINE | FILE_ATTR_RECALL_ON_DATA_ACCESS) != 0 {
            s.push('O');
        }
        if self.is_reparse || a & FILE_ATTR_REPARSE_POINT != 0 {
            s.push('L');
        }
        if a & FILE_ATTR_ENCRYPTED != 0 {
            s.push('E');
        }
        s
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScanEngineKind {
    NtfsMft,
    ParallelWin32,
}

impl ScanEngineKind {
    pub fn label(self) -> &'static str {
        match self {
            ScanEngineKind::NtfsMft => "NTFS MFT",
            ScanEngineKind::ParallelWin32 => "Parallel Win32",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanStats {
    pub elapsed_ms: u64,
    pub engine: ScanEngineKind,
    pub cluster_size: u64,
    pub fs_name: String,
    pub drive_total_bytes: u64,
    pub drive_free_bytes: u64,
    pub error_count: u64,
    pub root_path: PathBuf,
    /// `true` for live intermediate streaming snapshots; `false` once scanning has finished.
    #[serde(default)]
    pub is_partial: bool,
}

impl Default for ScanStats {
    fn default() -> Self {
        Self {
            elapsed_ms: 0,
            engine: ScanEngineKind::ParallelWin32,
            cluster_size: 4096,
            fs_name: String::new(),
            drive_total_bytes: 0,
            drive_free_bytes: 0,
            error_count: 0,
            root_path: PathBuf::new(),
            is_partial: false,
        }
    }
}

#[derive(Debug)]
pub struct ScanProgress {
    pub files_scanned: AtomicU64,
    pub dirs_scanned: AtomicU64,
    pub bytes_scanned: AtomicU64,
    pub errors_count: AtomicU64,
    pub current_path: Mutex<String>,
    pub done: AtomicBool,
    pub cancelled: AtomicBool,
}

#[derive(Debug, Clone)]
pub struct ProgressSnapshot {
    pub files_scanned: u64,
    pub dirs_scanned: u64,
    pub bytes_scanned: u64,
    pub errors_count: u64,
    pub current_path: String,
    pub done: bool,
    pub cancelled: bool,
}

impl ScanProgress {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            files_scanned: AtomicU64::new(0),
            dirs_scanned: AtomicU64::new(0),
            bytes_scanned: AtomicU64::new(0),
            errors_count: AtomicU64::new(0),
            current_path: Mutex::new(String::new()),
            done: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
        })
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, AtomicOrdering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(AtomicOrdering::Relaxed)
    }

    pub fn mark_done(&self) {
        self.done.store(true, AtomicOrdering::Release);
    }

    pub fn set_current_path(&self, path: impl Into<String>) {
        if let Ok(mut guard) = self.current_path.try_lock() {
            *guard = path.into();
        }
    }

    pub fn current_path_string(&self) -> String {
        self.current_path
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn snapshot(&self) -> ProgressSnapshot {
        ProgressSnapshot {
            files_scanned: self.files_scanned.load(AtomicOrdering::Relaxed),
            dirs_scanned: self.dirs_scanned.load(AtomicOrdering::Relaxed),
            bytes_scanned: self.bytes_scanned.load(AtomicOrdering::Relaxed),
            errors_count: self.errors_count.load(AtomicOrdering::Relaxed),
            current_path: self.current_path_string(),
            done: self.done.load(AtomicOrdering::Acquire),
            cancelled: self.cancelled.load(AtomicOrdering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveInfo {
    pub letter: char,
    pub path: PathBuf,
    pub label: String,
    pub fs_name: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub cluster_size: u64,
}

impl DriveInfo {
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.free_bytes)
    }

    pub fn used_fraction(&self) -> f32 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.used_bytes() as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        }
    }

    /// Human-friendly display name for a drive root node (e.g. `"C:\\ (OS)"` or `"C:\\"`).
    pub fn display_name(&self) -> String {
        let base = if self.letter.is_ascii_alphabetic() {
            format!("{}:\\", self.letter.to_ascii_uppercase())
        } else {
            self.path.to_string_lossy().to_string()
        };
        let label = self.label.trim();
        if label.is_empty() {
            base
        } else {
            format!("{base} ({label})")
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionStat {
    pub extension: String,
    pub size: u64,
    pub allocated: u64,
    pub file_count: u64,
    pub percent: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopFileEntry {
    pub node_id: NodeId,
    pub name: String,
    pub full_path: PathBuf,
    pub size: u64,
    pub allocated: u64,
    pub modified: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgeBucketStat {
    pub label: String,
    pub size: u64,
    pub allocated: u64,
    pub file_count: u64,
    pub percent: f32,
}

pub const AGE_BUCKET_LABELS: [&str; 7] = [
    "< 1 day",
    "1-7 days",
    "7-30 days",
    "30-180 days",
    "6-12 months",
    "1-3 years",
    "> 3 years",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanAnalytics {
    pub extensions: Vec<ExtensionStat>,
    pub top_files: Vec<TopFileEntry>,
    pub age_buckets: [AgeBucketStat; 7],
}

impl Default for ScanAnalytics {
    fn default() -> Self {
        Self {
            extensions: Vec::new(),
            top_files: Vec::new(),
            age_buckets: AGE_BUCKET_LABELS.map(|label| AgeBucketStat {
                label: label.to_string(),
                size: 0,
                allocated: 0,
                file_count: 0,
                percent: 0.0,
            }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanTree {
    pub nodes: Vec<FsNode>,
    pub root: NodeId,
    pub root_path: PathBuf,
    pub stats: ScanStats,
    pub analytics: ScanAnalytics,
    /// `true` when `root` is a synthetic virtual container (e.g. `This PC (All Disks)`).
    #[serde(default)]
    pub is_virtual_root: bool,
    /// Maps mounted child root `NodeId`s (e.g. `C:\`, `D:\`) to their real filesystem base paths.
    #[serde(default)]
    pub virtual_mount_paths: Vec<(NodeId, PathBuf)>,
}

impl ScanTree {
    pub fn new(root_path: PathBuf, stats: ScanStats) -> Self {
        let root_name = root_path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| root_path.to_string_lossy().to_string());

        let root_node = FsNode {
            id: 0,
            parent: None,
            name: root_name,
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
        };

        Self {
            nodes: vec![root_node],
            root: 0,
            root_path,
            stats,
            analytics: ScanAnalytics::default(),
            is_virtual_root: false,
            virtual_mount_paths: Vec::new(),
        }
    }

    /// Creates an immediate live `This PC (All Disks)` virtual root tree seeded with every drive
    /// so the UI can render all drives immediately before the first scanner snapshot arrives.
    pub fn new_virtual_root(drives: &[DriveInfo]) -> Self {
        let drive_total_bytes = drives
            .iter()
            .fold(0u64, |acc, d| acc.saturating_add(d.total_bytes));
        let drive_free_bytes = drives
            .iter()
            .fold(0u64, |acc, d| acc.saturating_add(d.free_bytes));
        let cluster_size = drives
            .first()
            .map(|d| d.cluster_size)
            .filter(|&c| c > 0)
            .unwrap_or(4096);

        let root_path = PathBuf::from("This PC");
        let stats = ScanStats {
            elapsed_ms: 0,
            engine: ScanEngineKind::ParallelWin32,
            cluster_size,
            fs_name: format!("{} Drives", drives.len()),
            drive_total_bytes,
            drive_free_bytes,
            error_count: 0,
            root_path: root_path.clone(),
            is_partial: true,
        };

        let root_node = FsNode {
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
            children: Vec::with_capacity(drives.len()),
        };

        let mut tree = Self {
            nodes: Vec::with_capacity(1 + drives.len()),
            root: 0,
            root_path,
            stats,
            analytics: ScanAnalytics::default(),
            is_virtual_root: true,
            virtual_mount_paths: Vec::with_capacity(drives.len()),
        };
        tree.nodes.push(root_node);

        for drive in drives {
            let drive_id = tree.add_node(
                0,
                FsNode {
                    id: 0,
                    parent: Some(0),
                    name: drive.display_name(),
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
                },
            );
            tree.virtual_mount_paths
                .push((drive_id, drive.path.clone()));
        }

        tree.recompute_aggregates();
        tree
    }

    /// Returns `true` when `id` is the synthetic virtual root node (e.g. `This PC (All Disks)`).
    pub fn is_virtual_node(&self, id: NodeId) -> bool {
        self.is_virtual_root && id == self.root
    }

    /// Returns the mounted filesystem base path if `id` is a virtual mount root (e.g. `C:\`).
    pub fn virtual_mount_path(&self, id: NodeId) -> Option<&Path> {
        self.virtual_mount_paths
            .iter()
            .find(|(mid, _)| *mid == id)
            .map(|(_, p)| p.as_path())
    }

    pub fn add_node(&mut self, parent: NodeId, mut node: FsNode) -> NodeId {
        let id = self.nodes.len();
        node.id = id;
        node.parent = Some(parent);
        self.nodes.push(node);
        if let Some(p) = self.nodes.get_mut(parent) {
            p.children.push(id);
        }
        id
    }

    pub fn get(&self, id: NodeId) -> Option<&FsNode> {
        self.nodes.get(id)
    }

    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut FsNode> {
        self.nodes.get_mut(id)
    }

    pub fn root_node(&self) -> &FsNode {
        &self.nodes[self.root]
    }

    /// Reconstructs the full filesystem path for any node in the arena.
    ///
    /// For virtual root trees (`This PC`), returns `self.root_path` for `self.root`, and resolves
    /// any mounted drive or descendant relative to its entry in `virtual_mount_paths`.
    pub fn full_path(&self, id: NodeId) -> PathBuf {
        if id == self.root {
            return self.root_path.clone();
        }
        let mut parts: Vec<&str> = Vec::new();
        let mut cur = id;
        let mut guard = 0usize;
        let mut base_path: &Path = &self.root_path;

        while cur != self.root && guard < 1024 {
            guard += 1;
            if self.is_virtual_root
                && let Some(mount_path) = self.virtual_mount_path(cur)
            {
                base_path = mount_path;
                break;
            }
            let Some(node) = self.nodes.get(cur) else {
                break;
            };
            parts.push(&node.name);
            match node.parent {
                Some(p) => cur = p,
                None => break,
            }
        }

        let mut out = base_path.to_path_buf();
        for part in parts.into_iter().rev() {
            out.push(part);
        }
        out
    }

    /// Walks relative path components from `start` using case-insensitive child matching.
    fn walk_rel_components(&self, start: NodeId, rel: &str) -> Option<NodeId> {
        let mut cur = start;
        for comp in rel.split(['\\', '/']).filter(|s| !s.is_empty()) {
            let node = self.nodes.get(cur)?;
            let next = node.children.iter().copied().find(|&cid| {
                self.nodes
                    .get(cid)
                    .is_some_and(|child| child.name.eq_ignore_ascii_case(comp))
            })?;
            cur = next;
        }
        Some(cur)
    }

    /// Finds a node in the tree matching `target_path` (case-insensitive on Windows),
    /// supporting both standard single-root trees and multi-drive virtual root trees.
    pub fn find_by_path(&self, target_path: &Path) -> Option<NodeId> {
        let root_str = self.root_path.to_string_lossy();
        let target_str = target_path.to_string_lossy();
        let root_norm = strip_path_for_match(&root_str);
        let target_norm = strip_path_for_match(&target_str);

        if target_norm.eq_ignore_ascii_case(root_norm) {
            return Some(self.root);
        }

        if self.is_virtual_root {
            // 1. Check exact mount root matches first.
            let mut prefix_candidates: Vec<(usize, NodeId, &str)> = Vec::new();
            for (mount_id, mount_path) in &self.virtual_mount_paths {
                let mount_str = mount_path.to_string_lossy();
                let mount_norm = strip_path_for_match(&mount_str);
                if target_norm.eq_ignore_ascii_case(mount_norm) {
                    return Some(*mount_id);
                }
                if target_norm.len() > mount_norm.len()
                    && target_norm
                        .get(..mount_norm.len())
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(mount_norm))
                {
                    let rest = &target_norm[mount_norm.len()..];
                    if mount_norm.is_empty() || rest.starts_with(['\\', '/']) {
                        prefix_candidates.push((
                            mount_norm.len(),
                            *mount_id,
                            rest.trim_start_matches(['\\', '/']),
                        ));
                    }
                }
            }
            // Prefer longest matching mount prefix in case mount paths share a common ancestor.
            prefix_candidates.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
            for (_, mount_id, rel) in prefix_candidates {
                if let Some(found) = self.walk_rel_components(mount_id, rel) {
                    return Some(found);
                }
            }
            return None;
        }

        let rel = if target_norm.len() > root_norm.len()
            && target_norm
                .get(..root_norm.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(root_norm))
        {
            let rest = &target_norm[root_norm.len()..];
            if !root_norm.is_empty() && !rest.starts_with(['\\', '/']) {
                return None;
            }
            rest.trim_start_matches(['\\', '/'])
        } else {
            return None;
        };

        self.walk_rel_components(self.root, rel)
    }

    /// Returns the chain of NodeIds from `self.root` down to `id` inclusive.
    pub fn ancestors(&self, id: NodeId) -> Vec<NodeId> {
        let mut chain = Vec::new();
        let mut cur = Some(id);
        let mut guard = 0usize;
        while let Some(n) = cur {
            if guard > 1024 {
                break;
            }
            guard += 1;
            chain.push(n);
            if n == self.root {
                break;
            }
            cur = self.nodes.get(n).and_then(|node| node.parent);
        }
        chain.reverse();
        chain
    }

    /// Percentage (0.0..=100.0) of parent's allocated or logical size. Root returns 100.0.
    pub fn percent_of_parent(&self, id: NodeId, use_allocated: bool) -> f32 {
        let Some(node) = self.nodes.get(id) else {
            return 0.0;
        };
        let Some(parent_id) = node.parent else {
            return 100.0;
        };
        let Some(parent) = self.nodes.get(parent_id) else {
            return 0.0;
        };
        let (num, den) = if use_allocated {
            (node.allocated, parent.allocated)
        } else {
            (node.size, parent.size)
        };
        if den == 0 {
            if num == 0 { 0.0 } else { 100.0 }
        } else {
            ((num as f64 / den as f64) * 100.0).clamp(0.0, 100.0) as f32
        }
    }

    /// Percentage (0.0..=100.0) of the scan root's allocated or logical size.
    pub fn percent_of_root(&self, id: NodeId, use_allocated: bool) -> f32 {
        let Some(node) = self.nodes.get(id) else {
            return 0.0;
        };
        let root = self.root_node();
        let (num, den) = if use_allocated {
            (node.allocated, root.allocated)
        } else {
            (node.size, root.size)
        };
        if den == 0 {
            0.0
        } else {
            ((num as f64 / den as f64) * 100.0).clamp(0.0, 100.0) as f32
        }
    }

    /// Recomputes directory aggregates (`size`, `allocated`, `file_count`, `folder_count`, `modified`)
    /// bottom-up in iterative post-order so arbitrarily deep trees never overflow the stack.
    pub fn recompute_aggregates(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        // Build iterative post-order traversal from root.
        let mut order: Vec<NodeId> = Vec::with_capacity(self.nodes.len());
        let mut stack: Vec<NodeId> = vec![self.root];
        while let Some(id) = stack.pop() {
            order.push(id);
            if let Some(node) = self.nodes.get(id) {
                for &child in &node.children {
                    stack.push(child);
                }
            }
        }

        for &id in order.iter().rev() {
            if !self.nodes[id].is_dir {
                continue;
            }
            let children = &self.nodes[id].children;
            let mut sum_size = 0u64;
            let mut sum_alloc = 0u64;
            let mut sum_files = 0u64;
            let mut sum_folders = 0u64;
            let mut max_mod = self.nodes[id].modified;

            for &cid in children {
                let c = &self.nodes[cid];
                sum_size = sum_size.saturating_add(c.size);
                sum_alloc = sum_alloc.saturating_add(c.allocated);
                sum_files = sum_files.saturating_add(c.file_count);
                if c.is_dir {
                    sum_folders = sum_folders.saturating_add(1).saturating_add(c.folder_count);
                } else {
                    sum_folders = sum_folders.saturating_add(c.folder_count);
                }
                if c.modified > max_mod {
                    max_mod = c.modified;
                }
            }

            let node = &mut self.nodes[id];
            node.size = sum_size;
            node.allocated = sum_alloc;
            node.file_count = sum_files;
            node.folder_count = sum_folders;
            node.modified = max_mod;
        }
    }

    /// Sorts every directory's `children` vec according to `col` and `dir`.
    pub fn sort_children(&mut self, col: SortColumn, dir: SortDir) {
        let len = self.nodes.len();
        // Extract children lists temporarily so we can inspect node metadata without borrow conflicts.
        let mut all_children: Vec<Vec<NodeId>> = self
            .nodes
            .iter_mut()
            .map(|n| std::mem::take(&mut n.children))
            .collect();

        for children in all_children.iter_mut().take(len) {
            if children.len() <= 1 {
                continue;
            }
            children.sort_unstable_by(|&a, &b| {
                let na = &self.nodes[a];
                let nb = &self.nodes[b];
                let ord = match col {
                    SortColumn::Name => cmp_ascii_case_insensitive(&na.name, &nb.name),
                    SortColumn::Size => na.size.cmp(&nb.size),
                    SortColumn::Allocated | SortColumn::Percent => na
                        .allocated
                        .cmp(&nb.allocated)
                        .then_with(|| na.size.cmp(&nb.size)),
                    SortColumn::Files => na.file_count.cmp(&nb.file_count),
                    SortColumn::Folders => na.folder_count.cmp(&nb.folder_count),
                    SortColumn::Modified => na.modified.cmp(&nb.modified),
                };
                let ord = match dir {
                    SortDir::Asc => ord,
                    SortDir::Desc => ord.reverse(),
                };
                if ord == Ordering::Equal {
                    cmp_ascii_case_insensitive(&na.name, &nb.name)
                } else {
                    ord
                }
            });
        }

        for (node, children) in self.nodes.iter_mut().zip(all_children) {
            node.children = children;
        }
    }

    /// Detaches a deleted/recycled node from its parent and updates all ancestor aggregates immediately.
    pub fn remove_node_from_tree(&mut self, id: NodeId) -> bool {
        if id == self.root {
            return false;
        }
        let Some(node) = self.nodes.get(id) else {
            return false;
        };
        let Some(parent_id) = node.parent else {
            return false;
        };
        let removed_size = node.size;
        let removed_alloc = node.allocated;
        let removed_files = node.file_count;
        let removed_folders = if node.is_dir {
            1 + node.folder_count
        } else {
            0
        };

        if let Some(parent) = self.nodes.get_mut(parent_id) {
            parent.children.retain(|&c| c != id);
        }
        if let Some(n) = self.nodes.get_mut(id) {
            n.parent = None;
        }

        let mut cur = Some(parent_id);
        let mut guard = 0usize;
        while let Some(aid) = cur {
            if guard > 1024 {
                break;
            }
            guard += 1;
            if let Some(anc) = self.nodes.get_mut(aid) {
                anc.size = anc.size.saturating_sub(removed_size);
                anc.allocated = anc.allocated.saturating_sub(removed_alloc);
                anc.file_count = anc.file_count.saturating_sub(removed_files);
                anc.folder_count = anc.folder_count.saturating_sub(removed_folders);
                cur = anc.parent;
            } else {
                break;
            }
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SizeUnit {
    #[default]
    Auto,
    Bytes,
    KB,
    MB,
    GB,
    TB,
}

impl SizeUnit {
    pub const ALL: [SizeUnit; 6] = [
        SizeUnit::Auto,
        SizeUnit::Bytes,
        SizeUnit::KB,
        SizeUnit::MB,
        SizeUnit::GB,
        SizeUnit::TB,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SizeUnit::Auto => "Auto",
            SizeUnit::Bytes => "B",
            SizeUnit::KB => "KB",
            SizeUnit::MB => "MB",
            SizeUnit::GB => "GB",
            SizeUnit::TB => "TB",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DisplayMode {
    Size,
    #[default]
    Allocated,
    Percent,
    FileCount,
}

impl DisplayMode {
    pub const ALL: [DisplayMode; 4] = [
        DisplayMode::Size,
        DisplayMode::Allocated,
        DisplayMode::Percent,
        DisplayMode::FileCount,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DisplayMode::Size => "Size",
            DisplayMode::Allocated => "Allocated",
            DisplayMode::Percent => "%",
            DisplayMode::FileCount => "Files",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortColumn {
    Name,
    Size,
    Allocated,
    Percent,
    Files,
    Folders,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortDir {
    Asc,
    Desc,
}

impl SortDir {
    pub fn toggle(self) -> Self {
        match self {
            SortDir::Asc => SortDir::Desc,
            SortDir::Desc => SortDir::Asc,
        }
    }
}

const KIB: f64 = 1024.0;
const MIB: f64 = 1024.0 * 1024.0;
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const TIB: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0;

/// Formats a byte count using binary IEC multiples (1024) with Windows-standard labels (B/KB/MB/GB/TB).
pub fn format_bytes(bytes: u64, unit: SizeUnit) -> String {
    let b = bytes as f64;
    match unit {
        SizeUnit::Bytes => format!("{} B", format_count(bytes)),
        SizeUnit::KB => format!("{:.1} KB", b / KIB),
        SizeUnit::MB => format!("{:.1} MB", b / MIB),
        SizeUnit::GB => format!("{:.2} GB", b / GIB),
        SizeUnit::TB => format!("{:.2} TB", b / TIB),
        SizeUnit::Auto => {
            if bytes < 1024 {
                format!("{bytes} B")
            } else if b < MIB {
                format!("{:.1} KB", b / KIB)
            } else if b < GIB {
                format!("{:.1} MB", b / MIB)
            } else if b < TIB {
                format!("{:.2} GB", b / GIB)
            } else {
                format!("{:.2} TB", b / TIB)
            }
        }
    }
}

/// Formats an integer with ASCII comma thousands separators (`1,234,567`).
pub fn format_count(n: u64) -> String {
    let s = n.to_string();
    let len = s.len();
    if len <= 3 {
        return s;
    }
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Formats a UNIX timestamp (seconds) in local time as `YYYY-MM-DD HH:MM`, or `"-"` if 0/invalid.
pub fn format_timestamp(unix_secs: i64) -> String {
    if unix_secs <= 0 {
        return "-".to_string();
    }
    match Local.timestamp_opt(unix_secs, 0).single() {
        Some(dt) => dt.format("%Y-%m-%d %H:%M").to_string(),
        None => match DateTime::from_timestamp(unix_secs, 0) {
            Some(utc) => utc.format("%Y-%m-%d %H:%M").to_string(),
            None => "-".to_string(),
        },
    }
}

/// Formats a duration in milliseconds concisely (`142 ms`, `2.34 s`, `1m 12s`).
pub fn format_duration_ms(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.2} s", ms as f64 / 1000.0)
    } else {
        let total_secs = ms / 1000;
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        format!("{mins}m {secs:02}s")
    }
}

/// Formats a percentage value (`0.0%`, `14.2%`, `100%`).
pub fn format_percent(pct: f32) -> String {
    if pct >= 99.95 {
        "100%".to_string()
    } else {
        format!("{pct:.1}%")
    }
}

/// Rounds a logical byte size up to the nearest cluster boundary (returns 0 for 0 bytes).
#[inline]
pub fn round_up_to_cluster(size: u64, cluster_size: u64) -> u64 {
    if size == 0 || cluster_size <= 1 {
        return size;
    }
    let rem = size % cluster_size;
    if rem == 0 {
        size
    } else {
        size.saturating_add(cluster_size - rem)
    }
}

/// Strips whitespace, `\\?\` verbatim prefixes, and trailing slashes for path matching.
#[inline]
fn strip_path_for_match(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix(r"\\?\")
        .unwrap_or(trimmed)
        .trim_end_matches(['\\', '/'])
}

/// Zero-allocation ASCII case-insensitive comparison for fast directory sorting.
#[inline]
fn cmp_ascii_case_insensitive(a: &str, b: &str) -> Ordering {
    a.bytes()
        .map(|c| c.to_ascii_lowercase())
        .cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
}

/// Converts a Windows FILETIME (100-ns intervals since 1601-01-01 UTC) to UNIX seconds.
#[inline]
pub fn filetime_to_unix_secs(ft: u64) -> i64 {
    const WINDOWS_TO_UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;
    if ft <= WINDOWS_TO_UNIX_EPOCH_100NS {
        0
    } else {
        ((ft - WINDOWS_TO_UNIX_EPOCH_100NS) / 10_000_000) as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_file(name: &str, size: u64, allocated: u64, modified: i64) -> FsNode {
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
            attributes: 0,
            is_reparse: false,
            is_cloud_offline: false,
            is_compressed: false,
            children: Vec::new(),
        }
    }

    fn make_dir(name: &str, modified: i64) -> FsNode {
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
            attributes: FILE_ATTR_DIRECTORY,
            is_reparse: false,
            is_cloud_offline: false,
            is_compressed: false,
            children: Vec::new(),
        }
    }

    #[test]
    fn tree_aggregation_paths_sorting_and_removal() {
        let mut tree = ScanTree::new(PathBuf::from(r"C:\Root"), ScanStats::default());
        let dir_a = tree.add_node(tree.root, make_dir("Alpha", 100));
        let dir_b = tree.add_node(tree.root, make_dir("Beta", 50));
        let f1 = tree.add_node(dir_a, make_file("video.mp4", 10_000, 12_288, 2000));
        let f2 = tree.add_node(dir_a, make_file("tiny.txt", 120, 0, 1500));
        let f3 = tree.add_node(dir_b, make_file("archive.zip", 50_000, 53_248, 3000));

        tree.recompute_aggregates();

        assert_eq!(tree.nodes[dir_a].size, 10_120);
        assert_eq!(tree.nodes[dir_a].allocated, 12_288);
        assert_eq!(tree.nodes[dir_a].file_count, 2);
        assert_eq!(tree.nodes[dir_a].modified, 2000);

        assert_eq!(tree.root_node().size, 60_120);
        assert_eq!(tree.root_node().allocated, 65_536);
        assert_eq!(tree.root_node().file_count, 3);
        assert_eq!(tree.root_node().folder_count, 2);
        assert_eq!(tree.root_node().modified, 3000);

        assert_eq!(
            tree.full_path(f1),
            PathBuf::from(r"C:\Root\Alpha\video.mp4")
        );
        assert_eq!(tree.find_by_path(Path::new(r"C:\Root")), Some(tree.root));
        assert_eq!(
            tree.find_by_path(Path::new(r"c:\root\alpha\VIDEO.MP4")),
            Some(f1)
        );
        assert_eq!(tree.find_by_path(Path::new(r"C:\Other\video.mp4")), None);
        assert!(!tree.stats.is_partial);
        assert_eq!(tree.ancestors(f2), vec![tree.root, dir_a, f2]);
        assert!((tree.percent_of_parent(dir_b, true) - 81.25).abs() < 0.1);

        tree.sort_children(SortColumn::Allocated, SortDir::Desc);
        assert_eq!(tree.root_node().children, vec![dir_b, dir_a]);
        assert_eq!(tree.nodes[dir_a].children, vec![f1, f2]);

        assert!(tree.remove_node_from_tree(f3));
        assert_eq!(tree.root_node().file_count, 2);
        assert_eq!(tree.root_node().allocated, 12_288);
        assert_eq!(tree.nodes[dir_b].file_count, 0);
    }

    #[test]
    fn formatting_and_math_helpers() {
        assert_eq!(format_bytes(512, SizeUnit::Auto), "512 B");
        assert_eq!(format_bytes(1536, SizeUnit::Auto), "1.5 KB");
        assert_eq!(format_bytes(2 * 1024 * 1024, SizeUnit::MB), "2.0 MB");
        assert_eq!(format_bytes(1024, SizeUnit::Bytes), "1,024 B");
        assert_eq!(format_count(1_234_567), "1,234,567");
        assert_eq!(format_count(42), "42");
        assert_eq!(format_duration_ms(450), "450 ms");
        assert_eq!(format_duration_ms(2340), "2.34 s");
        assert_eq!(format_duration_ms(72_000), "1m 12s");
        assert_eq!(format_percent(100.0), "100%");
        assert_eq!(format_percent(14.25), "14.2%");
        assert_eq!(format_timestamp(0), "-");
        assert_eq!(round_up_to_cluster(0, 4096), 0);
        assert_eq!(round_up_to_cluster(1, 4096), 4096);
        assert_eq!(round_up_to_cluster(4096, 4096), 4096);
        assert_eq!(round_up_to_cluster(4097, 4096), 8192);
        // 1970-01-01 00:00:01 UTC in Windows FILETIME
        assert_eq!(filetime_to_unix_secs(116_444_736_010_000_000), 1);
    }

    #[test]
    fn virtual_root_paths_and_lookup() {
        let drives = vec![
            DriveInfo {
                letter: 'C',
                path: PathBuf::from(r"C:\"),
                label: "OS".to_string(),
                fs_name: "NTFS".to_string(),
                total_bytes: 500_000,
                free_bytes: 200_000,
                cluster_size: 4096,
            },
            DriveInfo {
                letter: 'D',
                path: PathBuf::from(r"D:\"),
                label: String::new(),
                fs_name: "NTFS".to_string(),
                total_bytes: 1_000_000,
                free_bytes: 600_000,
                cluster_size: 4096,
            },
        ];

        let mut tree = ScanTree::new_virtual_root(&drives);
        assert!(tree.is_virtual_root);
        assert!(tree.is_virtual_node(tree.root));
        assert_eq!(tree.root_node().name, "This PC (All Disks)");
        assert_eq!(tree.full_path(tree.root), PathBuf::from("This PC"));
        assert_eq!(tree.stats.drive_total_bytes, 1_500_000);
        assert_eq!(tree.stats.drive_free_bytes, 800_000);
        assert_eq!(tree.stats.fs_name, "2 Drives");
        assert!(tree.stats.is_partial);

        let c_id = tree.root_node().children[0];
        let d_id = tree.root_node().children[1];
        assert!(!tree.is_virtual_node(c_id));
        assert_eq!(tree.nodes[c_id].name, r"C:\ (OS)");
        assert_eq!(tree.nodes[d_id].name, r"D:\");
        assert_eq!(tree.full_path(c_id), PathBuf::from(r"C:\"));
        assert_eq!(tree.full_path(d_id), PathBuf::from(r"D:\"));

        let users = tree.add_node(c_id, make_dir("Users", 100));
        let doc = tree.add_node(users, make_file("report.pdf", 4096, 4096, 200));
        let games = tree.add_node(d_id, make_dir("Games", 150));
        let iso = tree.add_node(games, make_file("big.iso", 8192, 8192, 300));
        tree.recompute_aggregates();

        assert_eq!(tree.full_path(doc), PathBuf::from(r"C:\Users\report.pdf"));
        assert_eq!(tree.full_path(iso), PathBuf::from(r"D:\Games\big.iso"));
        assert_eq!(tree.find_by_path(Path::new("This PC")), Some(tree.root));
        assert_eq!(tree.find_by_path(Path::new(r"C:\")), Some(c_id));
        assert_eq!(tree.find_by_path(Path::new(r"d:\")), Some(d_id));
        assert_eq!(
            tree.find_by_path(Path::new(r"c:\users\REPORT.PDF")),
            Some(doc)
        );
        assert_eq!(
            tree.find_by_path(Path::new(r"\\?\D:\Games\big.iso")),
            Some(iso)
        );
        assert_eq!(tree.find_by_path(Path::new(r"E:\missing.txt")), None);
    }
}
