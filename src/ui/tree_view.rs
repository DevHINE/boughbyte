use crate::ui::text::shape_for_display;
use crate::ui::theme::{
    Palette, compact_tabular_font, draw_chevron, draw_file_icon, draw_files_group_icon,
    draw_folder_icon, draw_progress_bar, draw_sort_caret,
};
use boughbyte::model::{
    DisplayMode, NodeId, ScanTree, SizeUnit, SortColumn, SortDir, format_bytes, format_count,
    format_percent, format_timestamp,
};
use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

const ROW_HEIGHT: f32 = 25.0;
const HEADER_HEIGHT: f32 = 28.0;
const INDENT_STEP: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VisibleColumns {
    pub size: bool,
    pub allocated: bool,
    pub percent: bool,
    pub files: bool,
    pub folders: bool,
    pub modified: bool,
}

impl Default for VisibleColumns {
    fn default() -> Self {
        Self {
            size: true,
            allocated: true,
            percent: true,
            files: true,
            folders: true,
            modified: true,
        }
    }
}

/// Captures expanded/selected nodes by relative path segments so live streaming
/// snapshots seamlessly preserve user state even if arena NodeIds shift.
#[derive(Debug, Default)]
pub struct TreePathState {
    pub expanded: Vec<Vec<String>>,
    pub expanded_file_groups: Vec<Vec<String>>,
    pub selected: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub enum TreeAction {
    None,
    Select(NodeId),
    OpenInExplorer(NodeId),
    DrillDownTreemap(NodeId),
    ShowNativeContextMenu(NodeId),
    RescanAllDisks,
    ExpandAll,
    SortChanged(SortColumn, SortDir),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlatRowKind {
    Node(NodeId),
    VirtualFilesGroup {
        parent_id: NodeId,
        file_count: u64,
        size: u64,
        allocated: u64,
        modified: i64,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct FlatRow {
    pub kind: FlatRowKind,
    pub depth: usize,
    pub has_children: bool,
    pub is_expanded: bool,
    pub pct_of_parent: f32, // 0.0..=1.0
}

#[derive(Debug, Clone, Copy)]
struct AnimatedRowValues {
    size: f64,
    allocated: f64,
    file_count: f64,
    folder_count: f64,
    pct: f32,
    last_frame: u64,
}

#[derive(Debug, Clone, Copy)]
struct DisplayedRowMetrics {
    size: u64,
    allocated: u64,
    file_count: u64,
    folder_count: u64,
    pct: f32,
}

pub struct TreeViewState {
    pub expanded: HashSet<NodeId>,
    pub expanded_file_groups: HashSet<NodeId>,
    pub selected: Option<NodeId>,
    pub sort_col: SortColumn,
    pub sort_dir: SortDir,
    pub group_files: bool,
    pub rows: Vec<FlatRow>,
    pub dirty: bool,
    pub scroll_to_row: Option<usize>,
    last_filter: String,
    last_display_mode: DisplayMode,
    row_anims: HashMap<String, AnimatedRowValues>,
    anim_frame: u64,
    anim_active: bool,
    settle_elapsed: f32,
}

impl Default for TreeViewState {
    fn default() -> Self {
        Self {
            expanded: HashSet::new(),
            expanded_file_groups: HashSet::new(),
            selected: None,
            sort_col: SortColumn::Allocated,
            sort_dir: SortDir::Desc,
            group_files: true,
            rows: Vec::new(),
            dirty: true,
            scroll_to_row: None,
            last_filter: String::new(),
            last_display_mode: DisplayMode::Allocated,
            row_anims: HashMap::new(),
            anim_frame: 0,
            anim_active: false,
            settle_elapsed: 1.0,
        }
    }
}

impl TreeViewState {
    pub fn reset_for_tree(&mut self, tree: &ScanTree) {
        self.expanded.clear();
        self.expanded_file_groups.clear();
        self.expanded.insert(tree.root);
        self.selected = Some(tree.root);
        self.dirty = true;
        self.scroll_to_row = Some(0);
        self.row_anims.clear();
        self.anim_active = false;
        self.settle_elapsed = 0.0;
    }

    pub fn is_animating(&self) -> bool {
        self.anim_active
    }

    pub fn wake_animations(&mut self) {
        self.settle_elapsed = 0.0;
    }

    pub fn capture_path_state(&self, tree: &ScanTree) -> TreePathState {
        TreePathState {
            expanded: self
                .expanded
                .iter()
                .filter_map(|&id| rel_path_segments(tree, id))
                .collect(),
            expanded_file_groups: self
                .expanded_file_groups
                .iter()
                .filter_map(|&id| rel_path_segments(tree, id))
                .collect(),
            selected: self.selected.and_then(|id| rel_path_segments(tree, id)),
        }
    }

    pub fn restore_path_state(&mut self, tree: &ScanTree, state: &TreePathState) {
        self.expanded.clear();
        self.expanded_file_groups.clear();

        for segs in &state.expanded {
            if let Some(id) = find_node_by_rel_path(tree, segs) {
                self.expanded.insert(id);
            }
        }
        if self.expanded.is_empty() {
            self.expanded.insert(tree.root);
        }

        for segs in &state.expanded_file_groups {
            if let Some(id) = find_node_by_rel_path(tree, segs) {
                self.expanded_file_groups.insert(id);
            }
        }

        self.selected = state
            .selected
            .as_deref()
            .and_then(|segs| find_node_by_rel_path(tree, segs))
            .or(Some(tree.root));
        self.dirty = true;
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn expand_to_level(&mut self, tree: &ScanTree, max_depth: usize) {
        self.expanded.clear();
        self.expanded_file_groups.clear();
        let mut stack: Vec<(NodeId, usize)> = vec![(tree.root, 0)];
        while let Some((id, depth)) = stack.pop() {
            if depth < max_depth
                && let Some(node) = tree.get(id)
                && node.is_dir
                && !node.children.is_empty()
            {
                self.expanded.insert(id);
                for &cid in &node.children {
                    if let Some(child) = tree.get(cid)
                        && child.is_dir
                    {
                        stack.push((cid, depth + 1));
                    }
                }
            }
        }
        self.dirty = true;
    }

    #[allow(dead_code)]
    pub fn expand_subtree(&mut self, tree: &ScanTree, start: NodeId) {
        let mut stack = vec![start];
        while let Some(id) = stack.pop() {
            if let Some(node) = tree.get(id)
                && node.is_dir
                && !node.children.is_empty()
            {
                self.expanded.insert(id);
                for &cid in &node.children {
                    if tree.get(cid).is_some_and(|c| c.is_dir) {
                        stack.push(cid);
                    }
                }
            }
        }
        self.dirty = true;
    }

    #[allow(dead_code)]
    pub fn collapse_subtree(&mut self, tree: &ScanTree, start: NodeId) {
        let mut stack = vec![start];
        while let Some(id) = stack.pop() {
            self.expanded.remove(&id);
            self.expanded_file_groups.remove(&id);
            if let Some(node) = tree.get(id) {
                for &cid in &node.children {
                    if tree.get(cid).is_some_and(|c| c.is_dir) {
                        stack.push(cid);
                    }
                }
            }
        }
        self.dirty = true;
    }

    /// Expands all ancestors of `target`, rebuilds flat rows, selects it, and queues scroll.
    pub fn reveal_and_select(
        &mut self,
        tree: &ScanTree,
        target: NodeId,
        filter_text: &str,
        display_mode: DisplayMode,
    ) {
        let ancestors = tree.ancestors(target);
        for &aid in ancestors.iter().take(ancestors.len().saturating_sub(1)) {
            self.expanded.insert(aid);
            // If target is a direct file inside `aid` and file grouping is active, expand the group too.
            if self.group_files
                && let Some(t) = tree.get(target)
                && !t.is_dir
                && t.parent == Some(aid)
            {
                self.expanded_file_groups.insert(aid);
            }
        }
        self.selected = Some(target);
        self.dirty = true;
        self.ensure_flattened(tree, filter_text, display_mode);
        if let Some(idx) = self
            .rows
            .iter()
            .position(|r| r.kind == FlatRowKind::Node(target))
        {
            self.scroll_to_row = Some(idx);
        }
    }

    pub fn ensure_flattened(
        &mut self,
        tree: &ScanTree,
        filter_text: &str,
        display_mode: DisplayMode,
    ) {
        if !self.dirty && self.last_filter == filter_text && self.last_display_mode == display_mode
        {
            return;
        }
        self.dirty = false;
        self.last_filter = filter_text.to_string();
        self.last_display_mode = display_mode;
        self.rows.clear();

        if tree.nodes.is_empty() {
            return;
        }

        let trimmed_filter = filter_text.trim();
        let has_filter = !trimmed_filter.is_empty();

        // Compute bottom-up visibility bitset when filtering so only matches + their ancestor chain appear.
        // Fast ASCII path when query is ASCII; full Unicode case-folding when query contains Arabic/Unicode!
        let visible_mask: Option<Vec<bool>> = if has_filter {
            let is_ascii_query = trimmed_filter.is_ascii();
            let needle = if is_ascii_query {
                trimmed_filter.to_ascii_lowercase()
            } else {
                trimmed_filter.to_lowercase()
            };
            let mut mask = vec![false; tree.nodes.len()];
            for (idx, node) in tree.nodes.iter().enumerate() {
                let matched = if is_ascii_query {
                    node.name.to_ascii_lowercase().contains(&needle)
                } else {
                    node.name.to_lowercase().contains(&needle)
                };
                if matched {
                    mask[idx] = true;
                    let mut cur = node.parent;
                    let mut guard = 0usize;
                    while let Some(p) = cur {
                        if guard > 1024 || mask[p] {
                            break;
                        }
                        guard += 1;
                        mask[p] = true;
                        cur = tree.nodes.get(p).and_then(|n| n.parent);
                    }
                }
            }
            mask[tree.root] = true;
            Some(mask)
        } else {
            None
        };

        let use_allocated = !matches!(display_mode, DisplayMode::Size);

        // Iterative DFS stack so arbitrary tree depths never overflow the stack.
        enum StackEntry {
            Node {
                id: NodeId,
                depth: usize,
            },
            FileGroup {
                parent_id: NodeId,
                depth: usize,
                files: Vec<NodeId>,
            },
        }

        let mut stack: Vec<StackEntry> = vec![StackEntry::Node {
            id: tree.root,
            depth: 0,
        }];

        while let Some(entry) = stack.pop() {
            match entry {
                StackEntry::Node { id, depth } => {
                    let Some(node) = tree.get(id) else {
                        continue;
                    };
                    if let Some(ref mask) = visible_mask
                        && !mask.get(id).copied().unwrap_or(false)
                    {
                        continue;
                    }

                    let has_children = node.is_dir && !node.children.is_empty();
                    let is_expanded = if has_filter {
                        has_children
                    } else {
                        has_children && self.expanded.contains(&id)
                    };

                    let pct = compute_row_fraction(tree, id, display_mode);

                    self.rows.push(FlatRow {
                        kind: FlatRowKind::Node(id),
                        depth,
                        has_children,
                        is_expanded,
                        pct_of_parent: pct,
                    });

                    if !is_expanded {
                        continue;
                    }

                    // Partition children into dirs and direct files when grouping is active (and not filtering).
                    if self.group_files && !has_filter {
                        let mut dirs: Vec<NodeId> = Vec::new();
                        let mut files: Vec<NodeId> = Vec::new();
                        for &cid in &node.children {
                            if let Some(c) = tree.get(cid) {
                                if c.is_dir {
                                    dirs.push(cid);
                                } else {
                                    files.push(cid);
                                }
                            }
                        }

                        // Group direct files if there are multiple files or mixed dirs + files.
                        let should_group =
                            files.len() >= 2 || (!dirs.is_empty() && !files.is_empty());
                        if should_group {
                            // Push in reverse order because `stack` is LIFO.
                            // Decide whether virtual [N Files] sits sorted among dirs by allocated/size or at top/bottom:
                            // Placing it cleanly sorted by metric value matches TreeSize Free!
                            let group_metric: u64 = files
                                .iter()
                                .filter_map(|&fid| tree.get(fid))
                                .map(|f| if use_allocated { f.allocated } else { f.size })
                                .sum();

                            let insert_pos = match self.sort_col {
                                SortColumn::Allocated | SortColumn::Percent | SortColumn::Size => {
                                    dirs.iter()
                                        .position(|&did| {
                                            let d = &tree.nodes[did];
                                            let dv =
                                                if use_allocated { d.allocated } else { d.size };
                                            match self.sort_dir {
                                                SortDir::Desc => group_metric > dv,
                                                SortDir::Asc => group_metric < dv,
                                            }
                                        })
                                        .unwrap_or(dirs.len())
                                }
                                _ => dirs.len(),
                            };

                            for &did in dirs[insert_pos..].iter().rev() {
                                stack.push(StackEntry::Node {
                                    id: did,
                                    depth: depth + 1,
                                });
                            }
                            stack.push(StackEntry::FileGroup {
                                parent_id: id,
                                depth: depth + 1,
                                files,
                            });
                            for &did in dirs[..insert_pos].iter().rev() {
                                stack.push(StackEntry::Node {
                                    id: did,
                                    depth: depth + 1,
                                });
                            }
                        } else {
                            for &cid in node.children.iter().rev() {
                                stack.push(StackEntry::Node {
                                    id: cid,
                                    depth: depth + 1,
                                });
                            }
                        }
                    } else {
                        for &cid in node.children.iter().rev() {
                            if let Some(ref mask) = visible_mask
                                && !mask.get(cid).copied().unwrap_or(false)
                            {
                                continue;
                            }
                            stack.push(StackEntry::Node {
                                id: cid,
                                depth: depth + 1,
                            });
                        }
                    }
                }
                StackEntry::FileGroup {
                    parent_id,
                    depth,
                    files,
                } => {
                    let mut sum_size = 0u64;
                    let mut sum_alloc = 0u64;
                    let mut max_mod = 0i64;
                    for &fid in &files {
                        if let Some(f) = tree.get(fid) {
                            sum_size = sum_size.saturating_add(f.size);
                            sum_alloc = sum_alloc.saturating_add(f.allocated);
                            if f.modified > max_mod {
                                max_mod = f.modified;
                            }
                        }
                    }
                    let parent = &tree.nodes[parent_id];
                    let (num, den) = match display_mode {
                        DisplayMode::Size => (sum_size, parent.size),
                        DisplayMode::FileCount => (files.len() as u64, parent.file_count),
                        DisplayMode::Allocated | DisplayMode::Percent => {
                            (sum_alloc, parent.allocated)
                        }
                    };
                    let pct = if den == 0 {
                        0.0
                    } else {
                        (num as f64 / den as f64).clamp(0.0, 1.0) as f32
                    };

                    let is_expanded = self.expanded_file_groups.contains(&parent_id);
                    self.rows.push(FlatRow {
                        kind: FlatRowKind::VirtualFilesGroup {
                            parent_id,
                            file_count: files.len() as u64,
                            size: sum_size,
                            allocated: sum_alloc,
                            modified: max_mod,
                        },
                        depth,
                        has_children: !files.is_empty(),
                        is_expanded,
                        pct_of_parent: pct,
                    });

                    if is_expanded {
                        for &fid in files.iter().rev() {
                            stack.push(StackEntry::Node {
                                id: fid,
                                depth: depth + 1,
                            });
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        tree: &ScanTree,
        palette: &Palette,
        display_mode: DisplayMode,
        size_unit: SizeUnit,
        visible_cols: VisibleColumns,
        filter_text: &str,
        dt: f32,
        is_scanning: bool,
    ) -> TreeAction {
        self.ensure_flattened(tree, filter_text, display_mode);

        self.anim_frame = self.anim_frame.wrapping_add(1);
        self.anim_active = false;
        if is_scanning {
            self.settle_elapsed = 0.0;
        } else {
            self.settle_elapsed = (self.settle_elapsed + dt).min(1.0);
        }
        let force_snap = !is_scanning && self.settle_elapsed >= 0.28;
        let rate = if is_scanning { 18.0_f64 } else { 22.0_f64 };
        let alpha = 1.0 - (-rate * dt as f64).exp();

        let mut action = TreeAction::None;

        // Keyboard navigation when no text widget owns keyboard focus.
        if !ui.ctx().wants_keyboard_input() && !self.rows.is_empty() {
            let nav_action = self.handle_keyboard(ui, tree);
            if !matches!(nav_action, TreeAction::None) {
                action = nav_action;
            }
        }

        let total_w = ui.available_width();
        let cols = ColumnLayout::compute(total_w, visible_cols);

        // Sticky Column Header
        if let Some((col, dir)) = self.render_header(ui, &cols, palette, display_mode) {
            self.sort_col = col;
            self.sort_dir = dir;
            self.dirty = true;
            action = TreeAction::SortChanged(col, dir);
        }

        // Virtualized Rows (`show_rows`)
        let total_rows = self.rows.len();
        let mut scroll_area = egui::ScrollArea::vertical()
            .id_salt("directory_tree_scroll")
            .auto_shrink([false, false]);

        if let Some(target_idx) = self.scroll_to_row.take() {
            let target_y = (target_idx as f32 * ROW_HEIGHT - 80.0).max(0.0);
            scroll_area = scroll_area.vertical_scroll_offset(target_y);
        }

        let mut toggle_expand_dir: Option<NodeId> = None;
        let mut toggle_expand_group: Option<NodeId> = None;

        scroll_area.show_rows(ui, ROW_HEIGHT, total_rows, |ui, row_range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for row_idx in row_range {
                let row = self.rows[row_idx];
                let metrics = self.step_row_animation(tree, row, alpha, is_scanning, force_snap);
                let row_action = self.render_row(
                    ui,
                    row_idx,
                    row,
                    metrics,
                    &cols,
                    tree,
                    palette,
                    display_mode,
                    size_unit,
                    &mut toggle_expand_dir,
                    &mut toggle_expand_group,
                );
                if !matches!(row_action, TreeAction::None) {
                    action = row_action;
                }
            }
        });

        // Keep row animation cache bounded when user scrolls across huge trees
        if self.row_anims.len() > 2048 {
            let cur_frame = self.anim_frame;
            self.row_anims
                .retain(|_, v| cur_frame.saturating_sub(v.last_frame) <= 180);
        }

        if let Some(id) = toggle_expand_dir {
            if !self.expanded.remove(&id) {
                self.expanded.insert(id);
            }
            self.dirty = true;
        }
        if let Some(pid) = toggle_expand_group {
            if !self.expanded_file_groups.remove(&pid) {
                self.expanded_file_groups.insert(pid);
            }
            self.dirty = true;
        }

        action
    }

    fn step_row_animation(
        &mut self,
        tree: &ScanTree,
        row: FlatRow,
        alpha: f64,
        is_scanning: bool,
        force_snap: bool,
    ) -> DisplayedRowMetrics {
        let (target_size, target_alloc, target_files, target_folders) = match row.kind {
            FlatRowKind::Node(id) => {
                let n = &tree.nodes[id];
                (n.size, n.allocated, n.file_count, n.folder_count)
            }
            FlatRowKind::VirtualFilesGroup {
                size,
                allocated,
                file_count,
                ..
            } => (size, allocated, file_count, 0),
        };
        let target_pct = row.pct_of_parent.clamp(0.0, 1.0);

        let key = row_anim_key(tree, row.kind);
        let frame = self.anim_frame;

        if let Some(anim) = self.row_anims.get_mut(&key) {
            anim.last_frame = frame;
            if force_snap {
                anim.size = target_size as f64;
                anim.allocated = target_alloc as f64;
                anim.file_count = target_files as f64;
                anim.folder_count = target_folders as f64;
                anim.pct = target_pct;
            } else {
                let mut moving = false;
                moving |= smooth_metric(&mut anim.size, target_size, alpha, true, is_scanning);
                moving |=
                    smooth_metric(&mut anim.allocated, target_alloc, alpha, true, is_scanning);
                moving |= smooth_metric(
                    &mut anim.file_count,
                    target_files,
                    alpha,
                    false,
                    is_scanning,
                );
                moving |= smooth_metric(
                    &mut anim.folder_count,
                    target_folders,
                    alpha,
                    false,
                    is_scanning,
                );
                moving |= smooth_pct(&mut anim.pct, target_pct, alpha as f32);
                if moving {
                    self.anim_active = true;
                }
            }
            DisplayedRowMetrics {
                size: anim.size.round().max(0.0) as u64,
                allocated: anim.allocated.round().max(0.0) as u64,
                file_count: anim.file_count.round().max(0.0) as u64,
                folder_count: anim.folder_count.round().max(0.0) as u64,
                pct: anim.pct.clamp(0.0, 1.0),
            }
        } else if is_scanning {
            // Brand-new visible row appearing during a live scan: glide smoothly upward from 0!
            let mut anim = AnimatedRowValues {
                size: 0.0,
                allocated: 0.0,
                file_count: 0.0,
                folder_count: 0.0,
                pct: 0.0,
                last_frame: frame,
            };
            let mut moving = false;
            moving |= smooth_metric(&mut anim.size, target_size, alpha, true, true);
            moving |= smooth_metric(&mut anim.allocated, target_alloc, alpha, true, true);
            moving |= smooth_metric(&mut anim.file_count, target_files, alpha, false, true);
            moving |= smooth_metric(&mut anim.folder_count, target_folders, alpha, false, true);
            moving |= smooth_pct(&mut anim.pct, target_pct, alpha as f32);
            if moving {
                self.anim_active = true;
            }
            let out = DisplayedRowMetrics {
                size: anim.size.round().max(0.0) as u64,
                allocated: anim.allocated.round().max(0.0) as u64,
                file_count: anim.file_count.round().max(0.0) as u64,
                folder_count: anim.folder_count.round().max(0.0) as u64,
                pct: anim.pct.clamp(0.0, 1.0),
            };
            self.row_anims.insert(key, anim);
            out
        } else {
            // Idle/completed tree: newly scrolled or expanded rows appear immediately at exact values.
            self.row_anims.insert(
                key,
                AnimatedRowValues {
                    size: target_size as f64,
                    allocated: target_alloc as f64,
                    file_count: target_files as f64,
                    folder_count: target_folders as f64,
                    pct: target_pct,
                    last_frame: frame,
                },
            );
            DisplayedRowMetrics {
                size: target_size,
                allocated: target_alloc,
                file_count: target_files,
                folder_count: target_folders,
                pct: target_pct,
            }
        }
    }

    fn handle_keyboard(&mut self, ui: &Ui, tree: &ScanTree) -> TreeAction {
        let (up, down, left, right, enter) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
                i.key_pressed(egui::Key::Enter),
            )
        });

        if !(up || down || left || right || enter) {
            return TreeAction::None;
        }

        let current_idx = self.selected.and_then(|sel| {
            self.rows
                .iter()
                .position(|r| r.kind == FlatRowKind::Node(sel))
        });

        if up {
            let next_idx = match current_idx {
                Some(i) if i > 0 => i - 1,
                _ => 0,
            };
            if let Some(nid) = self.find_nearest_node_up(next_idx) {
                self.selected = Some(nid);
                self.scroll_to_row = Some(next_idx);
                return TreeAction::Select(nid);
            }
        } else if down {
            let next_idx = match current_idx {
                Some(i) if i + 1 < self.rows.len() => i + 1,
                None => 0,
                Some(i) => i,
            };
            if let Some(nid) = self.find_nearest_node_down(next_idx) {
                self.selected = Some(nid);
                self.scroll_to_row = Some(next_idx);
                return TreeAction::Select(nid);
            }
        } else if let Some(sel) = self.selected {
            if right {
                if tree
                    .get(sel)
                    .is_some_and(|n| n.is_dir && !n.children.is_empty())
                {
                    if !self.expanded.contains(&sel) {
                        self.expanded.insert(sel);
                        self.dirty = true;
                    } else if let Some(idx) = current_idx
                        && let Some(nid) = self.find_nearest_node_down(idx + 1)
                    {
                        self.selected = Some(nid);
                        return TreeAction::Select(nid);
                    }
                }
            } else if left {
                if self.expanded.remove(&sel) {
                    self.dirty = true;
                } else if let Some(parent) = tree.get(sel).and_then(|n| n.parent) {
                    self.selected = Some(parent);
                    if let Some(pidx) = self
                        .rows
                        .iter()
                        .position(|r| r.kind == FlatRowKind::Node(parent))
                    {
                        self.scroll_to_row = Some(pidx);
                    }
                    return TreeAction::Select(parent);
                }
            } else if enter && tree.get(sel).is_some_and(|n| n.is_dir) {
                if !self.expanded.remove(&sel) {
                    self.expanded.insert(sel);
                }
                self.dirty = true;
                return TreeAction::DrillDownTreemap(sel);
            }
        }

        TreeAction::None
    }

    fn find_nearest_node_up(&self, start: usize) -> Option<NodeId> {
        for idx in (0..=start.min(self.rows.len().saturating_sub(1))).rev() {
            if let FlatRowKind::Node(id) = self.rows[idx].kind {
                return Some(id);
            }
        }
        None
    }

    fn find_nearest_node_down(&self, start: usize) -> Option<NodeId> {
        for row in self.rows.iter().skip(start) {
            if let FlatRowKind::Node(id) = row.kind {
                return Some(id);
            }
        }
        None
    }

    fn render_header(
        &self,
        ui: &mut Ui,
        cols: &ColumnLayout,
        palette: &Palette,
        display_mode: DisplayMode,
    ) -> Option<(SortColumn, SortDir)> {
        let mut clicked_sort: Option<(SortColumn, SortDir)> = None;

        Frame::NONE
            .fill(palette.bg_header)
            .inner_margin(Margin::ZERO)
            .show(ui, |ui| {
                let (rect, _) = ui.allocate_exact_size(
                    Vec2::new(cols.total_width, HEADER_HEIGHT),
                    Sense::hover(),
                );
                let painter = ui.painter();
                painter.line_segment(
                    [
                        Pos2::new(rect.left(), rect.bottom()),
                        Pos2::new(rect.right(), rect.bottom()),
                    ],
                    Stroke::new(1.0_f32, palette.border_subtle),
                );

                let defs: &[(SortColumn, &str, f32, f32, bool)] = &[
                    (SortColumn::Name, "Name", cols.x_name, cols.w_name, false),
                    (SortColumn::Size, "Size", cols.x_size, cols.w_size, true),
                    (
                        SortColumn::Allocated,
                        "Allocated",
                        cols.x_alloc,
                        cols.w_alloc,
                        true,
                    ),
                    (
                        SortColumn::Percent,
                        "% Parent",
                        cols.x_pct,
                        cols.w_pct,
                        true,
                    ),
                    (SortColumn::Files, "Files", cols.x_files, cols.w_files, true),
                    (
                        SortColumn::Folders,
                        "Folders",
                        cols.x_folders,
                        cols.w_folders,
                        true,
                    ),
                    (
                        SortColumn::Modified,
                        "Last Modified",
                        cols.x_mod,
                        cols.w_mod,
                        true,
                    ),
                ];

                for &(col, label, x, w, right_align) in defs {
                    if w <= 0.0 {
                        continue;
                    }
                    let cell = Rect::from_min_size(
                        Pos2::new(rect.left() + x, rect.top()),
                        Vec2::new(w, HEADER_HEIGHT),
                    );
                    let resp = ui.interact(cell, ui.id().with(("hdr", col as u8)), Sense::click());
                    if resp.hovered() {
                        painter.rect_filled(cell, CornerRadius::ZERO, palette.bg_row_hover);
                    }

                    let is_sorted = self.sort_col == col;
                    let is_metric_col = matches!(
                        (display_mode, col),
                        (DisplayMode::Size, SortColumn::Size)
                            | (DisplayMode::Allocated, SortColumn::Allocated)
                            | (DisplayMode::Percent, SortColumn::Percent)
                            | (DisplayMode::FileCount, SortColumn::Files)
                    );
                    let text_col = if is_sorted || is_metric_col {
                        palette.accent
                    } else {
                        palette.text_secondary
                    };

                    if right_align {
                        let text_x = if is_sorted {
                            cell.right() - 16.0
                        } else {
                            cell.right() - 8.0
                        };
                        painter.text(
                            Pos2::new(text_x, cell.center().y),
                            Align2::RIGHT_CENTER,
                            label,
                            FontId::proportional(11.5),
                            text_col,
                        );
                        if is_sorted {
                            draw_sort_caret(
                                painter,
                                Pos2::new(cell.right() - 8.0, cell.center().y),
                                self.sort_dir == SortDir::Asc,
                                palette.accent,
                            );
                        }
                    } else {
                        painter.text(
                            Pos2::new(cell.left() + 10.0, cell.center().y),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(11.5),
                            text_col,
                        );
                        if is_sorted {
                            draw_sort_caret(
                                painter,
                                Pos2::new(cell.left() + 52.0, cell.center().y),
                                self.sort_dir == SortDir::Asc,
                                palette.accent,
                            );
                        }
                    }

                    // Subtle column divider
                    if x > 0.0 {
                        painter.line_segment(
                            [
                                Pos2::new(cell.left(), cell.top() + 5.0),
                                Pos2::new(cell.left(), cell.bottom() - 5.0),
                            ],
                            Stroke::new(1.0_f32, palette.border_subtle),
                        );
                    }

                    if resp.clicked() {
                        let next_dir = if self.sort_col == col {
                            self.sort_dir.toggle()
                        } else if col == SortColumn::Name {
                            SortDir::Asc
                        } else {
                            SortDir::Desc
                        };
                        clicked_sort = Some((col, next_dir));
                    }
                }
            });

        clicked_sort
    }

    #[allow(clippy::too_many_arguments)]
    fn render_row(
        &mut self,
        ui: &mut Ui,
        row_idx: usize,
        row: FlatRow,
        metrics: DisplayedRowMetrics,
        cols: &ColumnLayout,
        tree: &ScanTree,
        palette: &Palette,
        display_mode: DisplayMode,
        size_unit: SizeUnit,
        toggle_expand_dir: &mut Option<NodeId>,
        toggle_expand_group: &mut Option<NodeId>,
    ) -> TreeAction {
        let mut action = TreeAction::None;
        let (row_rect, resp) =
            ui.allocate_exact_size(Vec2::new(cols.total_width, ROW_HEIGHT), Sense::click());

        let is_selected = match row.kind {
            FlatRowKind::Node(id) => self.selected == Some(id),
            FlatRowKind::VirtualFilesGroup { .. } => false,
        };

        let painter = ui.painter();

        // Row background (alternating subtle zebra, hover, selection)
        if is_selected {
            painter.rect_filled(row_rect, CornerRadius::ZERO, palette.bg_row_selected);
            painter.rect_filled(
                Rect::from_min_size(row_rect.min, Vec2::new(2.5, ROW_HEIGHT)),
                CornerRadius::ZERO,
                palette.accent,
            );
        } else if resp.hovered() {
            painter.rect_filled(row_rect, CornerRadius::ZERO, palette.bg_row_hover);
        } else if row_idx % 2 == 1 {
            painter.rect_filled(row_rect, CornerRadius::ZERO, palette.bg_row_alt);
        }

        // Name column (with TreeSize signature inline proportional size bar!)
        let name_cell = Rect::from_min_size(
            Pos2::new(row_rect.left() + cols.x_name, row_rect.top()),
            Vec2::new(cols.w_name, ROW_HEIGHT),
        );

        let anim_pct = metrics.pct;
        let is_large = anim_pct >= 0.15 && row.depth > 0;
        if anim_pct > 0.005 {
            let bar_margin_x = 3.0;
            let bar_max_w = (name_cell.width() - bar_margin_x * 2.0).max(0.0);
            let bar_w = (bar_max_w * anim_pct.clamp(0.0, 1.0)).max(2.0);
            let bar_rect = Rect::from_min_size(
                Pos2::new(name_cell.left() + bar_margin_x, name_cell.top() + 2.0),
                Vec2::new(bar_w, ROW_HEIGHT - 4.0),
            );
            let fill = if is_selected {
                palette.bar_fill_selected
            } else if is_large {
                palette.bar_fill_large
            } else {
                palette.bar_fill
            };
            painter.rect_filled(bar_rect, CornerRadius::same(3), fill);
        }

        let indent = 8.0 + (row.depth as f32 * INDENT_STEP).min(180.0);

        // Subtle tree indent guide lines
        for d in 1..=row.depth.min(11) {
            let gx = name_cell.left() + 8.0 + (d as f32 - 0.5) * INDENT_STEP;
            if gx < name_cell.right() - 20.0 {
                painter.line_segment(
                    [
                        Pos2::new(gx, row_rect.top()),
                        Pos2::new(gx, row_rect.bottom()),
                    ],
                    Stroke::new(1.0_f32, palette.border_subtle.gamma_multiply(0.45)),
                );
            }
        }

        // Chevron hit box
        let chevron_rect = Rect::from_min_size(
            Pos2::new(name_cell.left() + indent, name_cell.top()),
            Vec2::new(16.0, ROW_HEIGHT),
        );
        let mut chevron_clicked = false;
        if row.has_children {
            let ch_resp = ui.interact(
                chevron_rect,
                ui.id().with(("chev", row_idx)),
                Sense::click(),
            );
            let ch_col = if ch_resp.hovered() {
                palette.accent
            } else {
                palette.text_secondary
            };
            draw_chevron(painter, chevron_rect.center(), row.is_expanded, ch_col);
            if ch_resp.clicked() {
                chevron_clicked = true;
            }
        }

        // Icon + Text details
        let icon_rect = Rect::from_min_size(
            Pos2::new(chevron_rect.right() + 2.0, name_cell.top()),
            Vec2::new(16.0, ROW_HEIGHT),
        );
        let text_left = icon_rect.right() + 5.0;
        let text_clip = Rect::from_min_max(
            Pos2::new(text_left, name_cell.top()),
            Pos2::new(name_cell.right() - 6.0, name_cell.bottom()),
        );
        let clip_painter = painter.with_clip_rect(text_clip);

        let mod_val = match row.kind {
            FlatRowKind::Node(id) => {
                let node = &tree.nodes[id];
                if node.is_dir {
                    draw_folder_icon(painter, icon_rect, palette.folder_icon);
                } else {
                    let cat = crate::ui::theme::file_category_for_name(&node.name, false);
                    let fcol = palette.category_color(cat);
                    draw_file_icon(painter, icon_rect, fcol, palette.bg_panel);
                }

                let text_col = if is_selected && palette.mode == crate::ui::theme::ThemeMode::Dark {
                    Color32::WHITE
                } else if node.is_cloud_offline {
                    palette.text_cloud
                } else if node.is_compressed {
                    palette.text_compressed
                } else {
                    palette.text_primary
                };

                let shaped_name = shape_for_display(&node.name);
                let display_name = if node.is_reparse {
                    format!("{shaped_name}  [link]")
                } else if node.is_cloud_offline {
                    format!("{shaped_name}  [cloud]")
                } else {
                    shaped_name.into_owned()
                };

                // Render with bold weight when >= 15% of parent, italic when cloud-offline
                let rich = {
                    let mut rt = RichText::new(&display_name).size(12.5).color(text_col);
                    if is_large {
                        rt = rt.strong();
                    }
                    if node.is_cloud_offline {
                        rt = rt.italics();
                    }
                    rt
                };
                let galley = egui::WidgetText::from(rich).into_galley(
                    ui,
                    Some(egui::TextWrapMode::Extend),
                    text_clip.width().max(10.0),
                    egui::TextStyle::Body,
                );
                let ty = row_rect.center().y - galley.size().y * 0.5;
                clip_painter.galley(Pos2::new(text_left, ty), galley, text_col);

                node.modified
            }
            FlatRowKind::VirtualFilesGroup { modified, .. } => {
                draw_files_group_icon(painter, icon_rect, palette.text_secondary, palette.bg_panel);
                let label = format!("[{} Files]", format_count(metrics.file_count));
                clip_painter.text(
                    Pos2::new(text_left, row_rect.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(12.2),
                    palette.text_secondary,
                );
                modified
            }
        };

        let size_val = metrics.size;
        let alloc_val = metrics.allocated;
        let files_val = metrics.file_count;
        let folders_val = metrics.folder_count;

        // Right numeric columns (tabular monospace for razor-sharp alignment)
        let tab_font = compact_tabular_font();
        let active_col = |is_active: bool| {
            if is_active {
                palette.text_primary
            } else {
                palette.text_secondary
            }
        };

        // Size
        if cols.w_size > 0.0 {
            let x = row_rect.left() + cols.x_size + cols.w_size - 8.0;
            painter.text(
                Pos2::new(x, row_rect.center().y),
                Align2::RIGHT_CENTER,
                format_bytes(size_val, size_unit),
                tab_font.clone(),
                active_col(display_mode == DisplayMode::Size),
            );
        }

        // Allocated
        if cols.w_alloc > 0.0 {
            let x = row_rect.left() + cols.x_alloc + cols.w_alloc - 8.0;
            painter.text(
                Pos2::new(x, row_rect.center().y),
                Align2::RIGHT_CENTER,
                format_bytes(alloc_val, size_unit),
                tab_font.clone(),
                active_col(display_mode == DisplayMode::Allocated),
            );
        }

        // % of Parent (compact inline progress bar + right-aligned percentage)
        if cols.w_pct > 0.0 {
            let cell = Rect::from_min_size(
                Pos2::new(row_rect.left() + cols.x_pct, row_rect.top()),
                Vec2::new(cols.w_pct, ROW_HEIGHT),
            );
            let bar_w = (cols.w_pct - 46.0).clamp(16.0, 44.0);
            let bar_rect = Rect::from_min_size(
                Pos2::new(cell.left() + 6.0, cell.center().y - 3.0),
                Vec2::new(bar_w, 6.0),
            );
            draw_progress_bar(
                painter,
                bar_rect,
                anim_pct,
                palette.bar_inline,
                palette.bar_track,
                3.0,
            );
            painter.text(
                Pos2::new(cell.right() - 6.0, cell.center().y),
                Align2::RIGHT_CENTER,
                format_percent(anim_pct * 100.0),
                tab_font.clone(),
                active_col(display_mode == DisplayMode::Percent),
            );
        }

        // Files
        if cols.w_files > 0.0 {
            let x = row_rect.left() + cols.x_files + cols.w_files - 8.0;
            painter.text(
                Pos2::new(x, row_rect.center().y),
                Align2::RIGHT_CENTER,
                format_count(files_val),
                tab_font.clone(),
                active_col(display_mode == DisplayMode::FileCount),
            );
        }

        // Folders
        if cols.w_folders > 0.0 {
            let x = row_rect.left() + cols.x_folders + cols.w_folders - 8.0;
            let text = match row.kind {
                FlatRowKind::Node(id) if tree.nodes[id].is_dir => format_count(folders_val),
                _ => "-".to_string(),
            };
            painter.text(
                Pos2::new(x, row_rect.center().y),
                Align2::RIGHT_CENTER,
                text,
                tab_font.clone(),
                palette.text_muted,
            );
        }

        // Last Modified
        if cols.w_mod > 0.0 {
            let x = row_rect.left() + cols.x_mod + cols.w_mod - 8.0;
            painter.text(
                Pos2::new(x, row_rect.center().y),
                Align2::RIGHT_CENTER,
                format_timestamp(mod_val),
                tab_font,
                palette.text_muted,
            );
        }

        // Interactions
        if chevron_clicked {
            match row.kind {
                FlatRowKind::Node(id) => *toggle_expand_dir = Some(id),
                FlatRowKind::VirtualFilesGroup { parent_id, .. } => {
                    *toggle_expand_group = Some(parent_id);
                }
            }
        } else if resp.double_clicked() {
            match row.kind {
                FlatRowKind::Node(id) => {
                    self.selected = Some(id);
                    if tree.nodes[id].is_dir {
                        *toggle_expand_dir = Some(id);
                        action = TreeAction::DrillDownTreemap(id);
                    } else {
                        action = TreeAction::OpenInExplorer(id);
                    }
                }
                FlatRowKind::VirtualFilesGroup { parent_id, .. } => {
                    *toggle_expand_group = Some(parent_id);
                }
            }
        } else if resp.clicked() {
            match row.kind {
                FlatRowKind::Node(id) => {
                    self.selected = Some(id);
                    action = TreeAction::Select(id);
                }
                FlatRowKind::VirtualFilesGroup { parent_id, .. } => {
                    *toggle_expand_group = Some(parent_id);
                }
            }
        }

        // Right-Click Context Menu:
        // - Virtual "This PC" root gets a clean minimal egui menu (never sent to Win32 Shell).
        // - Real filesystem files/folders (including drives inside All Disks) open the real native Windows Explorer menu!
        // - Virtual `[N Files]` group rows open a lightweight egui menu.
        match row.kind {
            FlatRowKind::Node(id) if tree.is_virtual_node(id) => {
                resp.context_menu(|ui| {
                    ui.set_min_width(165.0);
                    if ui.button("Rescan All Disks").clicked() {
                        action = TreeAction::RescanAllDisks;
                        ui.close_menu();
                    }
                    if ui.button("Expand All").clicked() {
                        action = TreeAction::ExpandAll;
                        ui.close_menu();
                    }
                });
            }
            FlatRowKind::Node(id) => {
                if resp.secondary_clicked() {
                    self.selected = Some(id);
                    action = TreeAction::ShowNativeContextMenu(id);
                }
            }
            FlatRowKind::VirtualFilesGroup { parent_id, .. } => {
                let is_exp = row.is_expanded;
                resp.context_menu(|ui| {
                    ui.set_min_width(175.0);
                    let toggle_lbl = if is_exp {
                        "Collapse Files"
                    } else {
                        "Expand Files"
                    };
                    if ui.button(toggle_lbl).clicked() {
                        *toggle_expand_group = Some(parent_id);
                        ui.close_menu();
                    }
                    if ui.button("Open Parent in Explorer").clicked() {
                        action = TreeAction::OpenInExplorer(parent_id);
                        ui.close_menu();
                    }
                });
            }
        }

        // Subtle hover tooltip with full path & attributes if hovered on narrow name
        if resp.hovered()
            && let FlatRowKind::Node(id) = row.kind
        {
            let node = &tree.nodes[id];
            if node.is_cloud_offline || node.is_compressed || node.is_reparse {
                let attrs = node.attributes_string();
                let full = tree.full_path(id);
                let full_str = full.to_string_lossy();
                resp.on_hover_text(format!(
                    "{}\nSize: {}  |  Allocated: {}  |  Attrs: {}",
                    shape_for_display(&full_str),
                    format_bytes(node.size, size_unit),
                    format_bytes(node.allocated, size_unit),
                    attrs
                ));
            }
        }

        // Suppress unused warning on StrokeKind if needed
        let _ = StrokeKind::Inside;
        let _ = Color32::TRANSPARENT;

        action
    }
}

fn smooth_metric(
    cur: &mut f64,
    target: u64,
    alpha: f64,
    is_bytes: bool,
    is_scanning: bool,
) -> bool {
    let t = target as f64;
    let snap_tol = if is_bytes && !is_scanning {
        (t * 0.0005).max(1.0)
    } else {
        1.0
    };
    if (t - *cur).abs() <= snap_tol {
        *cur = t;
        return false;
    }
    *cur += (t - *cur) * alpha;
    if (t - *cur).abs() <= snap_tol {
        *cur = t;
        false
    } else {
        true
    }
}

fn smooth_pct(cur: &mut f32, target: f32, alpha: f32) -> bool {
    const SNAP_TOL: f32 = 0.0005;
    if (target - *cur).abs() <= SNAP_TOL {
        *cur = target;
        return false;
    }
    *cur += (target - *cur) * alpha;
    if (target - *cur).abs() <= SNAP_TOL {
        *cur = target;
        false
    } else {
        true
    }
}

fn row_anim_key(tree: &ScanTree, kind: FlatRowKind) -> String {
    let (id, suffix) = match kind {
        FlatRowKind::Node(id) => (id, None),
        FlatRowKind::VirtualFilesGroup { parent_id, .. } => (parent_id, Some("[files]")),
    };
    let mut key = if id == tree.root {
        String::new()
    } else if let Some(segs) = rel_path_segments(tree, id) {
        segs.join("\0")
    } else {
        id.to_string()
    };
    if let Some(suf) = suffix {
        key.push('\0');
        key.push_str(suf);
    }
    key
}

fn compute_row_fraction(tree: &ScanTree, id: NodeId, mode: DisplayMode) -> f32 {
    let Some(node) = tree.get(id) else {
        return 0.0;
    };
    let Some(pid) = node.parent else {
        return 1.0;
    };
    let Some(parent) = tree.get(pid) else {
        return 0.0;
    };
    let (num, den) = match mode {
        DisplayMode::Size => (node.size, parent.size),
        DisplayMode::FileCount => (node.file_count, parent.file_count),
        DisplayMode::Allocated | DisplayMode::Percent => (node.allocated, parent.allocated),
    };
    if den == 0 {
        0.0
    } else {
        (num as f64 / den as f64).clamp(0.0, 1.0) as f32
    }
}

struct ColumnLayout {
    total_width: f32,
    x_name: f32,
    w_name: f32,
    x_size: f32,
    w_size: f32,
    x_alloc: f32,
    w_alloc: f32,
    x_pct: f32,
    w_pct: f32,
    x_files: f32,
    w_files: f32,
    x_folders: f32,
    w_folders: f32,
    x_mod: f32,
    w_mod: f32,
}

impl ColumnLayout {
    fn compute(total_width: f32, visible: VisibleColumns) -> Self {
        let total_width = total_width.max(320.0);
        let min_name_w = 140.0;
        let mut budget = (total_width - min_name_w).max(0.0);

        let mut take = |enabled: bool, desired: f32| -> f32 {
            if enabled && budget >= desired {
                budget -= desired;
                desired
            } else {
                0.0
            }
        };

        // Allocate enabled columns in priority order so user toggles react immediately
        // while still protecting Name readability on very narrow splits.
        let w_alloc = take(visible.allocated, 84.0);
        let w_size = take(visible.size, 80.0);
        let w_pct = take(visible.percent, 88.0);
        let w_files = take(visible.files, 64.0);
        let w_folders = take(visible.folders, 62.0);
        let w_mod = take(visible.modified, 136.0);

        let right_sum = w_size + w_alloc + w_pct + w_files + w_folders + w_mod;
        let w_name = (total_width - right_sum).max(min_name_w);

        let x_name = 0.0;
        let x_size = x_name + w_name;
        let x_alloc = x_size + w_size;
        let x_pct = x_alloc + w_alloc;
        let x_files = x_pct + w_pct;
        let x_folders = x_files + w_files;
        let x_mod = x_folders + w_folders;

        Self {
            total_width,
            x_name,
            w_name,
            x_size,
            w_size,
            x_alloc,
            w_alloc,
            x_pct,
            w_pct,
            x_files,
            w_files,
            x_folders,
            w_folders,
            x_mod,
            w_mod,
        }
    }
}

/// Returns path segments relative to `tree.root` (empty vec for `tree.root`).
pub fn rel_path_segments(tree: &ScanTree, id: NodeId) -> Option<Vec<String>> {
    if id >= tree.nodes.len() {
        return None;
    }
    if id == tree.root {
        return Some(Vec::new());
    }
    let mut parts = Vec::new();
    let mut cur = id;
    let mut guard = 0usize;
    while cur != tree.root && guard < 1024 {
        guard += 1;
        let node = tree.nodes.get(cur)?;
        parts.push(node.name.clone());
        cur = node.parent?;
    }
    if cur != tree.root {
        return None;
    }
    parts.reverse();
    Some(parts)
}

/// Resolves relative path segments back to a `NodeId` inside `tree` (case-insensitive for Windows).
pub fn find_node_by_rel_path(tree: &ScanTree, segments: &[String]) -> Option<NodeId> {
    let mut cur = tree.root;
    for seg in segments {
        let node = tree.nodes.get(cur)?;
        let next = node.children.iter().copied().find(|&cid| {
            tree.nodes
                .get(cid)
                .is_some_and(|c| c.name.eq_ignore_ascii_case(seg))
        })?;
        cur = next;
    }
    Some(cur)
}

/// Resolves an absolute filesystem path to a `NodeId` inside `tree` (used for CLI single-file target).
pub fn find_node_by_full_path(tree: &ScanTree, target: &Path) -> Option<NodeId> {
    if let Ok(rel) = target.strip_prefix(&tree.root_path) {
        let segs: Vec<String> = rel
            .components()
            .filter_map(|c| match c {
                std::path::Component::Normal(os) => Some(os.to_string_lossy().to_string()),
                _ => None,
            })
            .collect();
        return find_node_by_rel_path(tree, &segs);
    }

    // Fallback: case-insensitive string strip for Windows drive letter casing differences.
    let root_str = tree.root_path.to_string_lossy();
    let target_str = target.to_string_lossy();
    let root_norm = root_str.trim_end_matches(['\\', '/']);
    if target_str.len() >= root_norm.len()
        && target_str[..root_norm.len()].eq_ignore_ascii_case(root_norm)
    {
        let rest = target_str[root_norm.len()..].trim_start_matches(['\\', '/']);
        if rest.is_empty() {
            return Some(tree.root);
        }
        let segs: Vec<String> = rest
            .split(['\\', '/'])
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect();
        return find_node_by_rel_path(tree, &segs);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use boughbyte::model::{FsNode, ScanStats};
    use std::path::PathBuf;

    fn make_dir(name: &str) -> FsNode {
        FsNode {
            id: 0,
            parent: None,
            name: name.to_string(),
            is_dir: true,
            size: 0,
            allocated: 0,
            file_count: 0,
            folder_count: 0,
            modified: 0,
            attributes: 0,
            is_reparse: false,
            is_cloud_offline: false,
            is_compressed: false,
            children: Vec::new(),
        }
    }

    fn make_file(name: &str, size: u64) -> FsNode {
        FsNode {
            id: 0,
            parent: None,
            name: name.to_string(),
            is_dir: false,
            size,
            allocated: size,
            file_count: 1,
            folder_count: 0,
            modified: 0,
            attributes: 0,
            is_reparse: false,
            is_cloud_offline: false,
            is_compressed: false,
            children: Vec::new(),
        }
    }

    #[test]
    fn path_state_preserves_expansion_and_selection_across_reindexed_trees() {
        let mut t1 = ScanTree::new(PathBuf::from(r"C:\Root"), ScanStats::default());
        let a1 = t1.add_node(0, make_dir("Alpha"));
        let b1 = t1.add_node(a1, make_dir("Beta"));
        let f1 = t1.add_node(b1, make_file("target.bin", 1024));

        let mut view = TreeViewState::default();
        view.expanded.insert(0);
        view.expanded.insert(a1);
        view.expanded.insert(b1);
        view.selected = Some(f1);

        let captured = view.capture_path_state(&t1);

        // Build a second snapshot where extra sibling nodes shift all NodeIds!
        let mut t2 = ScanTree::new(PathBuf::from(r"C:\Root"), ScanStats::default());
        let _extra = t2.add_node(0, make_dir("Zeta"));
        let a2 = t2.add_node(0, make_dir("Alpha"));
        let _extra2 = t2.add_node(a2, make_file("other.txt", 10));
        let b2 = t2.add_node(a2, make_dir("Beta"));
        let f2 = t2.add_node(b2, make_file("target.bin", 2048));
        assert_ne!(f1, f2);

        view.restore_path_state(&t2, &captured);
        assert!(view.expanded.contains(&0));
        assert!(view.expanded.contains(&a2));
        assert!(view.expanded.contains(&b2));
        assert_eq!(view.selected, Some(f2));
    }

    #[test]
    fn column_layout_respects_visible_column_toggles() {
        let all = ColumnLayout::compute(900.0, VisibleColumns::default());
        assert!(all.w_size > 0.0);
        assert!(all.w_alloc > 0.0);
        assert!(all.w_pct > 0.0);
        assert!(all.w_files > 0.0);
        assert!(all.w_folders > 0.0);
        assert!(all.w_mod > 0.0);

        let minimal = ColumnLayout::compute(
            900.0,
            VisibleColumns {
                size: false,
                allocated: true,
                percent: false,
                files: false,
                folders: false,
                modified: false,
            },
        );
        assert_eq!(minimal.w_size, 0.0);
        assert!(minimal.w_alloc > 0.0);
        assert_eq!(minimal.w_pct, 0.0);
        assert_eq!(minimal.w_files, 0.0);
        assert_eq!(minimal.w_folders, 0.0);
        assert_eq!(minimal.w_mod, 0.0);
        assert!(minimal.w_name > all.w_name);
    }

    #[test]
    fn unicode_filter_matches_arabic_and_international_names() {
        let mut tree = ScanTree::new(PathBuf::from(r"C:\Root"), ScanStats::default());
        let ar_dir = tree.add_node(0, make_dir("مستندات العمل"));
        let ar_file = tree.add_node(ar_dir, make_file("تقرير 2026.pdf", 4096));
        let _en_dir = tree.add_node(0, make_dir("Documents"));

        let mut view = TreeViewState::default();
        view.ensure_flattened(&tree, "تقرير", DisplayMode::Allocated);

        // Root + Arabic parent folder + matching Arabic file should be visible; unrelated English dir hidden.
        let ids: Vec<NodeId> = view
            .rows
            .iter()
            .filter_map(|r| match r.kind {
                FlatRowKind::Node(id) => Some(id),
                FlatRowKind::VirtualFilesGroup { .. } => None,
            })
            .collect();
        assert_eq!(ids, vec![0, ar_dir, ar_file]);
    }

    #[test]
    fn row_animations_glide_smoothly_during_scan_and_settle_after() {
        let mut tree = ScanTree::new(PathBuf::from(r"C:\Root"), ScanStats::default());
        let dir = tree.add_node(0, make_dir("Projects"));
        let _file = tree.add_node(dir, make_file("archive.zip", 100_000));
        tree.recompute_aggregates();

        let mut view = TreeViewState::default();
        view.reset_for_tree(&tree);
        view.ensure_flattened(&tree, "", DisplayMode::Allocated);

        let row = view.rows[1]; // "Projects"
        let dt = 1.0 / 60.0_f32;
        let alpha_scan = 1.0 - (-18.0_f64 * dt as f64).exp();

        // First live frame smoothly starts climbing from 0 instead of jumping straight to 100_000
        let m1 = view.step_row_animation(&tree, row, alpha_scan, true, false);
        assert!(m1.size > 0 && m1.size < 100_000, "m1.size={}", m1.size);
        assert!(m1.pct > 0.0 && m1.pct < 1.0, "m1.pct={}", m1.pct);
        assert!(view.is_animating());

        // Second frame climbs higher
        let m2 = view.step_row_animation(&tree, row, alpha_scan, true, false);
        assert!(m2.size > m1.size && m2.size < 100_000);
        assert!(m2.pct > m1.pct);

        // Once scan finishes and settles (force_snap after ~0.28s), snaps cleanly to exact final values
        view.anim_active = false;
        let m_final = view.step_row_animation(&tree, row, alpha_scan, false, true);
        assert_eq!(m_final.size, 100_000);
        assert_eq!(m_final.file_count, 1);
        assert!((m_final.pct - 1.0).abs() < 1e-4);
        assert!(!view.is_animating());
    }
}
