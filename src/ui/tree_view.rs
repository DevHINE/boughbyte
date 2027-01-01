use crate::ui::i18n::{AppLanguage, TextKey, tr};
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
pub const MIN_NAME_WIDTH: f32 = 160.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeColumn {
    Name,
    Size,
    Allocated,
    Percent,
    Change,
    Files,
    Folders,
    Modified,
}

impl TreeColumn {
    #[cfg(test)]
    pub fn from_sort(col: SortColumn) -> Self {
        match col {
            SortColumn::Name => TreeColumn::Name,
            SortColumn::Size => TreeColumn::Size,
            SortColumn::Allocated => TreeColumn::Allocated,
            SortColumn::Percent => TreeColumn::Percent,
            SortColumn::Files => TreeColumn::Files,
            SortColumn::Folders => TreeColumn::Folders,
            SortColumn::Modified => TreeColumn::Modified,
        }
    }

    pub fn as_sort(self) -> Option<SortColumn> {
        match self {
            TreeColumn::Name => Some(SortColumn::Name),
            TreeColumn::Size => Some(SortColumn::Size),
            TreeColumn::Allocated => Some(SortColumn::Allocated),
            TreeColumn::Percent => Some(SortColumn::Percent),
            TreeColumn::Change => None,
            TreeColumn::Files => Some(SortColumn::Files),
            TreeColumn::Folders => Some(SortColumn::Folders),
            TreeColumn::Modified => Some(SortColumn::Modified),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColumnWidths {
    pub size: f32,
    pub allocated: f32,
    pub percent: f32,
    pub change: f32,
    pub files: f32,
    pub folders: f32,
    pub modified: f32,
}

impl Default for ColumnWidths {
    fn default() -> Self {
        Self {
            size: 80.0,
            allocated: 86.0,
            percent: 92.0,
            change: 88.0,
            files: 66.0,
            folders: 66.0,
            modified: 136.0,
        }
    }
}

impl ColumnWidths {
    pub const CHANGE_BOUNDS: (f32, f32) = (68.0, 150.0);

    #[cfg(test)]
    pub fn bounds(col: SortColumn) -> (f32, f32) {
        Self::bounds_tree(TreeColumn::from_sort(col))
    }

    pub fn bounds_tree(col: TreeColumn) -> (f32, f32) {
        match col {
            TreeColumn::Name => (MIN_NAME_WIDTH, 2000.0),
            TreeColumn::Size => (56.0, 200.0),
            TreeColumn::Allocated => (64.0, 200.0),
            TreeColumn::Percent => (68.0, 220.0),
            TreeColumn::Change => Self::CHANGE_BOUNDS,
            TreeColumn::Files => (50.0, 180.0),
            TreeColumn::Folders => (52.0, 180.0),
            TreeColumn::Modified => (90.0, 240.0),
        }
    }

    pub fn get_tree(&self, col: TreeColumn) -> f32 {
        match col {
            TreeColumn::Name => MIN_NAME_WIDTH,
            TreeColumn::Size => self.size,
            TreeColumn::Allocated => self.allocated,
            TreeColumn::Percent => self.percent,
            TreeColumn::Change => self.change,
            TreeColumn::Files => self.files,
            TreeColumn::Folders => self.folders,
            TreeColumn::Modified => self.modified,
        }
    }

    pub fn set_tree(&mut self, col: TreeColumn, width: f32) {
        let (min_w, max_w) = Self::bounds_tree(col);
        let fallback = Self::default().get_tree(col);
        let clamped = if width.is_finite() {
            width.clamp(min_w, max_w)
        } else {
            fallback
        };
        match col {
            TreeColumn::Name => {}
            TreeColumn::Size => self.size = clamped,
            TreeColumn::Allocated => self.allocated = clamped,
            TreeColumn::Percent => self.percent = clamped,
            TreeColumn::Change => self.change = clamped,
            TreeColumn::Files => self.files = clamped,
            TreeColumn::Folders => self.folders = clamped,
            TreeColumn::Modified => self.modified = clamped,
        }
    }

    pub fn sanitized(mut self) -> Self {
        for col in [
            TreeColumn::Size,
            TreeColumn::Allocated,
            TreeColumn::Percent,
            TreeColumn::Change,
            TreeColumn::Files,
            TreeColumn::Folders,
            TreeColumn::Modified,
        ] {
            let v = self.get_tree(col);
            self.set_tree(col, v);
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VisibleColumns {
    pub size: bool,
    pub allocated: bool,
    pub percent: bool,
    pub change: bool,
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
            change: false,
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
    pub selected_nodes: Vec<Vec<String>>,
}

/// Summary of the current multi-selection (deduplicated so parent + child never double-count).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SelectionSummary {
    pub count: usize,
    pub allocated: u64,
    pub size: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum TreeAction {
    None,
    Select(NodeId),
    OpenInExplorer(NodeId),
    DrillDownTreemap(NodeId),
    ShowNativeContextMenu(NodeId),
    NativeContextMenuMulti(Vec<NodeId>),
    CopyPaths(Vec<NodeId>),
    DeleteNodes(Vec<NodeId>),
    RescanAllDisks,
    ExpandAll,
    SortChanged(SortColumn, SortDir),
    ColumnWidthsChanged,
    ColumnWidthsDragStopped,
    ColumnWidthsReset,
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
    pub selected_nodes: HashSet<NodeId>,
    selection_anchor: Option<usize>,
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
            selected_nodes: HashSet::new(),
            selection_anchor: None,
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
        self.selected_nodes.clear();
        self.selected_nodes.insert(tree.root);
        self.selection_anchor = Some(0);
        self.dirty = true;
        self.scroll_to_row = Some(0);
        if self.rows.len() > 2_000 {
            let old_rows = std::mem::take(&mut self.rows);
            std::thread::spawn(move || drop(old_rows));
        } else {
            self.rows.clear();
        }
        if self.row_anims.len() > 2_000 {
            let old_anims = std::mem::take(&mut self.row_anims);
            std::thread::spawn(move || drop(old_anims));
        } else {
            self.row_anims.clear();
        }
        self.anim_active = false;
        self.settle_elapsed = 0.0;
    }

    pub fn set_single_selection(&mut self, id: NodeId, row_idx: Option<usize>) {
        self.selected_nodes.clear();
        self.selected_nodes.insert(id);
        self.selected = Some(id);
        self.selection_anchor = row_idx.or_else(|| self.row_index_of(id));
    }

    pub fn row_index_of(&self, id: NodeId) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| r.kind == FlatRowKind::Node(id))
    }

    /// Returns all currently selected real (non-virtual) nodes in visual flat-row order,
    /// followed by any selected nodes that are currently inside collapsed subtrees.
    pub fn ordered_selected_nodes(&self, tree: &ScanTree) -> Vec<NodeId> {
        if self.selected_nodes.is_empty() {
            if let Some(sel) = self.selected
                && tree.get(sel).is_some()
                && !tree.is_virtual_node(sel)
            {
                return vec![sel];
            }
            return Vec::new();
        }

        let mut seen: HashSet<NodeId> = HashSet::with_capacity(self.selected_nodes.len());
        let mut out: Vec<NodeId> = Vec::with_capacity(self.selected_nodes.len());

        for row in &self.rows {
            if let FlatRowKind::Node(id) = row.kind
                && self.selected_nodes.contains(&id)
                && tree.get(id).is_some()
                && !tree.is_virtual_node(id)
                && seen.insert(id)
            {
                out.push(id);
            }
        }

        let mut hidden: Vec<NodeId> = self
            .selected_nodes
            .iter()
            .copied()
            .filter(|&id| {
                !seen.contains(&id) && tree.get(id).is_some() && !tree.is_virtual_node(id)
            })
            .collect();
        hidden.sort_unstable();
        out.extend(hidden);
        out
    }

    /// Windows Explorer-style mouse row selection (Plain Click, Ctrl+Click, Shift+Click, Ctrl+Shift+Click).
    pub fn handle_row_click(
        &mut self,
        tree: &ScanTree,
        row_idx: usize,
        id: NodeId,
        ctrl: bool,
        shift: bool,
    ) -> TreeAction {
        if shift {
            let anchor = self
                .selection_anchor
                .filter(|&a| a < self.rows.len())
                .or_else(|| self.selected.and_then(|s| self.row_index_of(s)))
                .unwrap_or(row_idx);
            // Keep anchor fixed across consecutive Shift+Clicks (exact Explorer behavior).
            self.selection_anchor = Some(anchor);

            if !ctrl {
                self.selected_nodes.clear();
            } else {
                self.selected_nodes
                    .retain(|&nid| !tree.is_virtual_node(nid));
            }

            if !self.rows.is_empty() {
                let start = anchor.min(row_idx);
                let end = anchor.max(row_idx).min(self.rows.len() - 1);
                for row in &self.rows[start..=end] {
                    if let FlatRowKind::Node(nid) = row.kind
                        && !tree.is_virtual_node(nid)
                    {
                        self.selected_nodes.insert(nid);
                    }
                }
            }

            if !tree.is_virtual_node(id) || self.selected.is_none() {
                self.selected = Some(id);
            }
            return self.selected.map_or(TreeAction::None, TreeAction::Select);
        }

        if ctrl {
            if tree.is_virtual_node(id) {
                self.set_single_selection(id, Some(row_idx));
                return TreeAction::Select(id);
            }
            if self.selected_nodes.contains(&id) {
                self.selected_nodes.remove(&id);
                if self.selected == Some(id) {
                    // Pick nearest remaining selected row in flat_rows, or any remaining node, or None.
                    let next_sel = self
                        .rows
                        .iter()
                        .enumerate()
                        .filter_map(|(i, r)| match r.kind {
                            FlatRowKind::Node(nid) if self.selected_nodes.contains(&nid) => {
                                Some((i.abs_diff(row_idx), nid))
                            }
                            _ => None,
                        })
                        .min_by_key(|&(dist, _)| dist)
                        .map(|(_, nid)| nid)
                        .or_else(|| self.selected_nodes.iter().copied().next());
                    self.selected = next_sel;
                }
            } else {
                self.selected_nodes
                    .retain(|&nid| !tree.is_virtual_node(nid));
                self.selected_nodes.insert(id);
                self.selected = Some(id);
                self.selection_anchor = Some(row_idx);
            }
            return self.selected.map_or(TreeAction::None, TreeAction::Select);
        }

        // Plain click
        self.set_single_selection(id, Some(row_idx));
        TreeAction::Select(id)
    }

    /// Selects all visible real (non-virtual, non-`[N Files]`) rows in `self.rows`.
    pub fn select_all_visible(&mut self, tree: &ScanTree) {
        self.selected_nodes.clear();
        let mut first_real: Option<(usize, NodeId)> = None;
        for (idx, row) in self.rows.iter().enumerate() {
            if let FlatRowKind::Node(id) = row.kind
                && !tree.is_virtual_node(id)
            {
                self.selected_nodes.insert(id);
                if first_real.is_none() {
                    first_real = Some((idx, id));
                }
            }
        }
        if let Some((first_idx, first_id)) = first_real {
            if !self
                .selected
                .is_some_and(|s| self.selected_nodes.contains(&s))
            {
                self.selected = Some(first_id);
            }
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(first_idx);
            }
        }
    }

    /// Collapses multi-selection back to the focused row (or clears if none).
    pub fn collapse_multi_selection(&mut self) {
        if self.selected_nodes.len() > 1 {
            if let Some(sel) = self.selected
                && self.selected_nodes.contains(&sel)
            {
                let anchor = self.row_index_of(sel);
                self.selected_nodes.clear();
                self.selected_nodes.insert(sel);
                self.selection_anchor = anchor;
            } else {
                self.selected_nodes.clear();
                self.selected = None;
                self.selection_anchor = None;
            }
        }
    }

    /// Moves focus up/down by one selectable row; when `shift` is held, extends/shrinks
    /// the contiguous selection range from `selection_anchor` while keeping the anchor fixed.
    pub fn step_vertical_selection(
        &mut self,
        tree: &ScanTree,
        down: bool,
        shift: bool,
    ) -> TreeAction {
        if self.rows.is_empty() {
            return TreeAction::None;
        }
        let current_idx = self.selected.and_then(|sel| self.row_index_of(sel));

        let target = if down {
            let start = match current_idx {
                Some(i) if i + 1 < self.rows.len() => i + 1,
                None => 0,
                Some(i) => i,
            };
            self.find_nearest_selectable_down(tree, start, shift)
        } else {
            let start = match current_idx {
                Some(i) if i > 0 => i - 1,
                _ => 0,
            };
            self.find_nearest_selectable_up(tree, start, shift)
        };

        let Some((target_idx, nid)) = target else {
            return TreeAction::None;
        };

        if shift {
            let anchor = self
                .selection_anchor
                .filter(|&a| a < self.rows.len())
                .or(current_idx)
                .unwrap_or(target_idx);
            self.selection_anchor = Some(anchor);
            self.selected_nodes.clear();
            let start = anchor.min(target_idx);
            let end = anchor.max(target_idx).min(self.rows.len() - 1);
            for row in &self.rows[start..=end] {
                if let FlatRowKind::Node(row_id) = row.kind
                    && !tree.is_virtual_node(row_id)
                {
                    self.selected_nodes.insert(row_id);
                }
            }
            self.selected = Some(nid);
            self.scroll_to_row = Some(target_idx);
        } else {
            self.set_single_selection(nid, Some(target_idx));
            self.scroll_to_row = Some(target_idx);
        }

        TreeAction::Select(nid)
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
            selected_nodes: self
                .selected_nodes
                .iter()
                .filter_map(|&id| rel_path_segments(tree, id))
                .collect(),
        }
    }

    pub fn restore_path_state(&mut self, tree: &ScanTree, state: &TreePathState) {
        self.expanded.clear();
        self.expanded_file_groups.clear();
        self.selected_nodes.clear();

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

        for segs in &state.selected_nodes {
            if let Some(id) = find_node_by_rel_path(tree, segs) {
                self.selected_nodes.insert(id);
            }
        }

        self.selected = state
            .selected
            .as_deref()
            .and_then(|segs| find_node_by_rel_path(tree, segs))
            .or_else(|| self.selected_nodes.iter().copied().next())
            .or(Some(tree.root));

        if let Some(sel) = self.selected {
            self.selected_nodes.insert(sel);
        }
        self.selection_anchor = None;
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
        self.selected_nodes.clear();
        self.selected_nodes.insert(target);
        self.selected = Some(target);
        self.dirty = true;
        self.ensure_flattened(tree, filter_text, display_mode);
        if let Some(idx) = self
            .rows
            .iter()
            .position(|r| r.kind == FlatRowKind::Node(target))
        {
            self.selection_anchor = Some(idx);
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
        // Remember the NodeId of the current selection anchor so we can update its flat index cleanly.
        let prev_anchor_node = self
            .selection_anchor
            .and_then(|idx| self.rows.get(idx))
            .and_then(|r| match r.kind {
                FlatRowKind::Node(id) => Some(id),
                FlatRowKind::VirtualFilesGroup { .. } => None,
            });
        self.dirty = false;
        self.last_filter = filter_text.to_string();
        self.last_display_mode = display_mode;
        self.rows.clear();

        if tree.nodes.is_empty() {
            self.selection_anchor = None;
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

        // Update `selection_anchor` cleanly to the rebuilt row index.
        self.selection_anchor = prev_anchor_node
            .and_then(|id| self.row_index_of(id))
            .or_else(|| self.selected.and_then(|id| self.row_index_of(id)));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        tree: &ScanTree,
        baseline_nodes: Option<&HashMap<String, u64>>,
        palette: &Palette,
        lang: AppLanguage,
        display_mode: DisplayMode,
        size_unit: SizeUnit,
        visible_cols: VisibleColumns,
        column_widths: &mut ColumnWidths,
        filter_text: &str,
        dt: f32,
        is_scanning: bool,
        allow_keyboard: bool,
    ) -> TreeAction {
        self.ensure_flattened(tree, filter_text, display_mode);

        let dt = dt.clamp(0.001, 0.033);
        self.anim_frame = self.anim_frame.wrapping_add(1);
        self.anim_active = false;
        if is_scanning {
            self.settle_elapsed = 0.0;
        } else {
            self.settle_elapsed = (self.settle_elapsed + dt).min(1.0);
        }
        let force_snap = !is_scanning && self.settle_elapsed >= 0.25;
        let rate = if is_scanning { 7.5_f64 } else { 22.0_f64 };
        let alpha = 1.0 - (-rate * dt as f64).exp();

        let mut action = TreeAction::None;

        // Keyboard navigation & multi-select shortcuts when no modal/text widget owns keyboard focus.
        if allow_keyboard && !ui.ctx().wants_keyboard_input() && !self.rows.is_empty() {
            let nav_action = self.handle_keyboard(ui, tree);
            if !matches!(nav_action, TreeAction::None) {
                action = nav_action;
            }
        }

        let total_w = ui.available_width();
        let mut cols = ColumnLayout::compute(total_w, visible_cols, *column_widths);

        // Sticky Column Header with interactive draggable column resizers
        let hdr_outcome = self.render_header(ui, &cols, column_widths, palette, lang, display_mode);
        if hdr_outcome.reset {
            cols = ColumnLayout::compute(total_w, visible_cols, *column_widths);
            action = TreeAction::ColumnWidthsReset;
        } else if hdr_outcome.drag_stopped {
            cols = ColumnLayout::compute(total_w, visible_cols, *column_widths);
            action = TreeAction::ColumnWidthsDragStopped;
        } else if hdr_outcome.widths_changed {
            cols = ColumnLayout::compute(total_w, visible_cols, *column_widths);
            action = TreeAction::ColumnWidthsChanged;
        } else if let Some((col, dir)) = hdr_outcome.sort_clicked {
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
                    baseline_nodes,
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

        // Keep row animation cache bounded when user scrolls across huge trees, but never
        // aggressively evict keys mid-scan so rows never reset back to 0 during streaming.
        if !is_scanning && self.row_anims.len() > 2048 {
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
        let (up, down, left, right, enter, esc, delete, select_all, copy, shift) = ui.input(|i| {
            let ctrl = i.modifiers.ctrl || i.modifiers.command;
            let shift = i.modifiers.shift;
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::Delete),
                ctrl && !shift && i.key_pressed(egui::Key::A),
                ctrl && !shift && i.key_pressed(egui::Key::C),
                shift,
            )
        });

        if select_all {
            self.select_all_visible(tree);
            return TreeAction::None;
        }

        if copy {
            let ids = self.ordered_selected_nodes(tree);
            if !ids.is_empty() {
                return TreeAction::CopyPaths(ids);
            }
            return TreeAction::None;
        }

        if delete {
            let ids = self.ordered_selected_nodes(tree);
            if !ids.is_empty() {
                return TreeAction::DeleteNodes(ids);
            }
            return TreeAction::None;
        }

        if esc {
            self.collapse_multi_selection();
            return TreeAction::None;
        }

        if !(up || down || left || right || enter) {
            return TreeAction::None;
        }

        if up {
            return self.step_vertical_selection(tree, false, shift);
        } else if down {
            return self.step_vertical_selection(tree, true, shift);
        } else if let Some(sel) = self.selected {
            let current_idx = self.row_index_of(sel);
            if right {
                if tree
                    .get(sel)
                    .is_some_and(|n| n.is_dir && !n.children.is_empty())
                {
                    if !self.expanded.contains(&sel) {
                        self.expanded.insert(sel);
                        self.dirty = true;
                    } else if let Some(idx) = current_idx
                        && let Some((next_idx, nid)) =
                            self.find_nearest_selectable_down(tree, idx + 1, false)
                    {
                        self.set_single_selection(nid, Some(next_idx));
                        self.scroll_to_row = Some(next_idx);
                        return TreeAction::Select(nid);
                    }
                }
            } else if left {
                if self.expanded.remove(&sel) {
                    self.dirty = true;
                } else if let Some(parent) = tree.get(sel).and_then(|n| n.parent) {
                    let pidx = self.row_index_of(parent);
                    self.set_single_selection(parent, pidx);
                    if let Some(pidx) = pidx {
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

    fn find_nearest_selectable_up(
        &self,
        tree: &ScanTree,
        start: usize,
        skip_virtual: bool,
    ) -> Option<(usize, NodeId)> {
        for idx in (0..=start.min(self.rows.len().saturating_sub(1))).rev() {
            if let FlatRowKind::Node(id) = self.rows[idx].kind
                && (!skip_virtual || !tree.is_virtual_node(id))
            {
                return Some((idx, id));
            }
        }
        None
    }

    fn find_nearest_selectable_down(
        &self,
        tree: &ScanTree,
        start: usize,
        skip_virtual: bool,
    ) -> Option<(usize, NodeId)> {
        for (idx, row) in self.rows.iter().enumerate().skip(start) {
            if let FlatRowKind::Node(id) = row.kind
                && (!skip_virtual || !tree.is_virtual_node(id))
            {
                return Some((idx, id));
            }
        }
        None
    }

    fn render_header(
        &self,
        ui: &mut Ui,
        cols: &ColumnLayout,
        column_widths: &mut ColumnWidths,
        palette: &Palette,
        lang: AppLanguage,
        display_mode: DisplayMode,
    ) -> HeaderOutcome {
        let mut outcome = HeaderOutcome::default();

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

                let lbl_name = tr(lang, TextKey::ColName);
                let lbl_size = tr(lang, TextKey::ColSize);
                let lbl_alloc = tr(lang, TextKey::ColAllocated);
                let lbl_pct = tr(lang, TextKey::ColPercent);
                let lbl_chg = tr(lang, TextKey::ColChange);
                let lbl_files = tr(lang, TextKey::ColFiles);
                let lbl_folders = tr(lang, TextKey::ColFolders);
                let lbl_mod = tr(lang, TextKey::ColModified);

                let all_defs: [(TreeColumn, &str, f32, f32, bool); 8] = [
                    (
                        TreeColumn::Name,
                        lbl_name.as_ref(),
                        cols.x_name,
                        cols.w_name,
                        false,
                    ),
                    (
                        TreeColumn::Size,
                        lbl_size.as_ref(),
                        cols.x_size,
                        cols.w_size,
                        true,
                    ),
                    (
                        TreeColumn::Allocated,
                        lbl_alloc.as_ref(),
                        cols.x_alloc,
                        cols.w_alloc,
                        true,
                    ),
                    (
                        TreeColumn::Percent,
                        lbl_pct.as_ref(),
                        cols.x_pct,
                        cols.w_pct,
                        true,
                    ),
                    (
                        TreeColumn::Change,
                        lbl_chg.as_ref(),
                        cols.x_change,
                        cols.w_change,
                        true,
                    ),
                    (
                        TreeColumn::Files,
                        lbl_files.as_ref(),
                        cols.x_files,
                        cols.w_files,
                        true,
                    ),
                    (
                        TreeColumn::Folders,
                        lbl_folders.as_ref(),
                        cols.x_folders,
                        cols.w_folders,
                        true,
                    ),
                    (
                        TreeColumn::Modified,
                        lbl_mod.as_ref(),
                        cols.x_mod,
                        cols.w_mod,
                        true,
                    ),
                ];

                let visible_defs: Vec<(TreeColumn, &str, f32, f32, bool)> = all_defs
                    .into_iter()
                    .filter(|&(_, _, _, w, _)| w > 0.0)
                    .collect();
                let vis_count = visible_defs.len();

                // First: interact with column sort headers (shrunk by 4px on divider sides so
                // dragging a divider NEVER accidentally triggers a column sort click).
                let mut any_divider_active = false;
                let mut divider_states: Vec<(Pos2, bool)> = Vec::with_capacity(vis_count);

                // Register divider interactions first so resize cursor & drag take priority cleanly.
                for idx in 1..vis_count {
                    let left_col = visible_defs[idx - 1].0;
                    let right_col = visible_defs[idx].0;
                    let div_x = rect.left() + visible_defs[idx].2;
                    let div_rect = Rect::from_center_size(
                        Pos2::new(div_x, rect.center().y),
                        Vec2::new(8.0, HEADER_HEIGHT),
                    );
                    let div_resp = ui.interact(
                        div_rect,
                        ui.id().with(("col_div", left_col as u8, right_col as u8)),
                        Sense::click_and_drag(),
                    );
                    let active = div_resp.hovered() || div_resp.dragged();
                    if active {
                        any_divider_active = true;
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    }
                    if div_resp.double_clicked() {
                        *column_widths = ColumnWidths::default();
                        outcome.reset = true;
                    } else if div_resp.dragged() {
                        let dx = div_resp.drag_delta().x;
                        if apply_tree_column_divider_drag(
                            column_widths,
                            cols,
                            left_col,
                            right_col,
                            dx,
                        ) {
                            outcome.widths_changed = true;
                        }
                    }
                    if div_resp.drag_stopped() {
                        outcome.drag_stopped = true;
                    }
                    if div_resp.hovered() && !div_resp.dragged() {
                        div_resp.on_hover_text(
                            "Drag to resize column  •  Double-click to reset widths",
                        );
                    }
                    divider_states.push((Pos2::new(div_x, rect.top()), active));
                }

                for (idx, &(col, label, x, w, right_align)) in visible_defs.iter().enumerate() {
                    let cell = Rect::from_min_size(
                        Pos2::new(rect.left() + x, rect.top()),
                        Vec2::new(w, HEADER_HEIGHT),
                    );
                    let left_pad = if idx > 0 { 4.0 } else { 0.0 };
                    let right_pad = if idx + 1 < vis_count { 4.0 } else { 0.0 };
                    let click_left = cell.left() + left_pad;
                    let click_right = (cell.right() - right_pad).max(click_left + 1.0);
                    let click_cell = Rect::from_min_max(
                        Pos2::new(click_left, cell.top()),
                        Pos2::new(click_right, cell.bottom()),
                    );
                    let sort_col_opt = col.as_sort();
                    let resp = ui.interact(
                        click_cell,
                        ui.id().with(("hdr", col as u8)),
                        if sort_col_opt.is_some() {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    );
                    if resp.hovered() && !any_divider_active && sort_col_opt.is_some() {
                        painter.rect_filled(cell, CornerRadius::ZERO, palette.bg_row_hover);
                    }

                    let is_sorted = sort_col_opt == Some(self.sort_col);
                    let is_metric_col = matches!(
                        (display_mode, col),
                        (DisplayMode::Size, TreeColumn::Size)
                            | (DisplayMode::Allocated, TreeColumn::Allocated)
                            | (DisplayMode::Percent, TreeColumn::Percent)
                            | (DisplayMode::FileCount, TreeColumn::Files)
                    );
                    let text_col = if is_sorted || is_metric_col {
                        palette.accent
                    } else {
                        palette.text_secondary
                    };

                    let text_clip = Rect::from_min_max(
                        Pos2::new(cell.left() + 3.0, cell.top()),
                        Pos2::new((cell.right() - 3.0).max(cell.left() + 4.0), cell.bottom()),
                    );
                    let hp = painter.with_clip_rect(text_clip);

                    if right_align {
                        let text_x = if is_sorted {
                            cell.right() - 16.0
                        } else {
                            cell.right() - 8.0
                        };
                        hp.text(
                            Pos2::new(text_x, cell.center().y),
                            Align2::RIGHT_CENTER,
                            label,
                            FontId::proportional(11.5),
                            text_col,
                        );
                        if is_sorted {
                            draw_sort_caret(
                                &hp,
                                Pos2::new(cell.right() - 8.0, cell.center().y),
                                self.sort_dir == SortDir::Asc,
                                palette.accent,
                            );
                        }
                    } else {
                        hp.text(
                            Pos2::new(cell.left() + 10.0, cell.center().y),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(11.5),
                            text_col,
                        );
                        if is_sorted {
                            draw_sort_caret(
                                &hp,
                                Pos2::new(cell.left() + 52.0, cell.center().y),
                                self.sort_dir == SortDir::Asc,
                                palette.accent,
                            );
                        }
                    }

                    if col == TreeColumn::Change && resp.hovered() && !any_divider_active {
                        resp.on_hover_text(
                            "Allocated space change (Δ) compared to this target's session baseline",
                        );
                    } else if let Some(sort_col) = sort_col_opt
                        && resp.clicked()
                        && !any_divider_active
                    {
                        let next_dir = if self.sort_col == sort_col {
                            self.sort_dir.toggle()
                        } else if sort_col == SortColumn::Name {
                            SortDir::Asc
                        } else {
                            SortDir::Desc
                        };
                        outcome.sort_clicked = Some((sort_col, next_dir));
                    }
                }

                // Draw crisp column dividers on top of header hover fills so active 2px accent glows cleanly.
                for (top_pt, active) in divider_states {
                    let x = top_pt.x.round();
                    if active {
                        painter.line_segment(
                            [
                                Pos2::new(x, rect.top() + 3.0),
                                Pos2::new(x, rect.bottom() - 3.0),
                            ],
                            Stroke::new(2.0_f32, palette.accent),
                        );
                    } else {
                        painter.line_segment(
                            [
                                Pos2::new(x, rect.top() + 5.0),
                                Pos2::new(x, rect.bottom() - 5.0),
                            ],
                            Stroke::new(1.0_f32, palette.border_subtle),
                        );
                    }
                }
            });

        outcome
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
        baseline_nodes: Option<&HashMap<String, u64>>,
        palette: &Palette,
        display_mode: DisplayMode,
        size_unit: SizeUnit,
        toggle_expand_dir: &mut Option<NodeId>,
        toggle_expand_group: &mut Option<NodeId>,
    ) -> TreeAction {
        let mut action = TreeAction::None;
        let (row_rect, resp) =
            ui.allocate_exact_size(Vec2::new(cols.total_width, ROW_HEIGHT), Sense::click());

        let is_in_selection = match row.kind {
            FlatRowKind::Node(id) => self.selected_nodes.contains(&id) || self.selected == Some(id),
            FlatRowKind::VirtualFilesGroup { .. } => false,
        };
        let is_focused = match row.kind {
            FlatRowKind::Node(id) => self.selected == Some(id),
            FlatRowKind::VirtualFilesGroup { .. } => false,
        };

        let painter = ui.painter();

        // Row background (alternating subtle zebra, hover, multi-selection + focus outline)
        if is_in_selection {
            painter.rect_filled(row_rect, CornerRadius::ZERO, palette.bg_row_selected);
            let bar_col = if is_focused {
                palette.accent
            } else {
                palette.accent.gamma_multiply(0.82)
            };
            painter.rect_filled(
                Rect::from_min_size(row_rect.min, Vec2::new(2.5, ROW_HEIGHT)),
                CornerRadius::ZERO,
                bar_col,
            );
            if is_focused && self.selected_nodes.len() > 1 {
                painter.rect_stroke(
                    row_rect,
                    CornerRadius::ZERO,
                    Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.65)),
                    StrokeKind::Inside,
                );
            }
        } else if resp.hovered() {
            painter.rect_filled(row_rect, CornerRadius::ZERO, palette.bg_row_hover);
        } else if row_idx % 2 == 1 {
            painter.rect_filled(row_rect, CornerRadius::ZERO, palette.bg_row_alt);
        }

        // Name column — 100% clean & calm background (zero background fill bar behind folder/file names)
        let name_cell = Rect::from_min_size(
            Pos2::new(row_rect.left() + cols.x_name, row_rect.top()),
            Vec2::new(cols.w_name, ROW_HEIGHT),
        );

        let anim_pct = metrics.pct;
        let is_large = anim_pct >= 0.15 && row.depth > 0;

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

                let text_col =
                    if is_in_selection && palette.mode == crate::ui::theme::ThemeMode::Dark {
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
            let cell = Rect::from_min_size(
                Pos2::new(row_rect.left() + cols.x_size, row_rect.top()),
                Vec2::new(cols.w_size, ROW_HEIGHT),
            );
            let cp = painter.with_clip_rect(cell);
            cp.text(
                Pos2::new(cell.right() - 8.0, cell.center().y),
                Align2::RIGHT_CENTER,
                format_bytes(size_val, size_unit),
                tab_font.clone(),
                active_col(display_mode == DisplayMode::Size),
            );
        }

        // Allocated
        if cols.w_alloc > 0.0 {
            let cell = Rect::from_min_size(
                Pos2::new(row_rect.left() + cols.x_alloc, row_rect.top()),
                Vec2::new(cols.w_alloc, ROW_HEIGHT),
            );
            let cp = painter.with_clip_rect(cell);
            cp.text(
                Pos2::new(cell.right() - 8.0, cell.center().y),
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
            let cp = painter.with_clip_rect(cell);
            let bar_w = (cols.w_pct - 50.0).clamp(12.0, 120.0);
            if cols.w_pct >= 62.0 {
                let bar_rect = Rect::from_min_size(
                    Pos2::new(cell.left() + 6.0, cell.center().y - 3.0),
                    Vec2::new(bar_w, 6.0),
                );
                draw_progress_bar(
                    &cp,
                    bar_rect,
                    anim_pct,
                    palette.bar_inline,
                    palette.bar_track,
                    3.0,
                );
            }
            cp.text(
                Pos2::new(cell.right() - 6.0, cell.center().y),
                Align2::RIGHT_CENTER,
                format_percent(anim_pct * 100.0),
                tab_font.clone(),
                active_col(display_mode == DisplayMode::Percent),
            );
        }

        // Change (Δ) vs session baseline
        if cols.w_change > 0.0 {
            let cell = Rect::from_min_size(
                Pos2::new(row_rect.left() + cols.x_change, row_rect.top()),
                Vec2::new(cols.w_change, ROW_HEIGHT),
            );
            let cp = painter.with_clip_rect(cell);
            let delta = if tree.stats.is_partial {
                0
            } else if let Some(base_map) = baseline_nodes {
                compute_row_baseline_delta(tree, row.kind, base_map)
            } else {
                0
            };
            let (delta_text, delta_col) = if delta < 0 {
                (format_delta_bytes(delta, size_unit), palette.success)
            } else if delta > 0 {
                (format_delta_bytes(delta, size_unit), palette.badge_amber_fg)
            } else {
                ("—".to_string(), palette.text_muted)
            };
            cp.text(
                Pos2::new(cell.right() - 8.0, cell.center().y),
                Align2::RIGHT_CENTER,
                delta_text,
                tab_font.clone(),
                delta_col,
            );
        }

        // Files
        if cols.w_files > 0.0 {
            let cell = Rect::from_min_size(
                Pos2::new(row_rect.left() + cols.x_files, row_rect.top()),
                Vec2::new(cols.w_files, ROW_HEIGHT),
            );
            let cp = painter.with_clip_rect(cell);
            cp.text(
                Pos2::new(cell.right() - 8.0, cell.center().y),
                Align2::RIGHT_CENTER,
                format_count(files_val),
                tab_font.clone(),
                active_col(display_mode == DisplayMode::FileCount),
            );
        }

        // Folders
        if cols.w_folders > 0.0 {
            let cell = Rect::from_min_size(
                Pos2::new(row_rect.left() + cols.x_folders, row_rect.top()),
                Vec2::new(cols.w_folders, ROW_HEIGHT),
            );
            let cp = painter.with_clip_rect(cell);
            let text = match row.kind {
                FlatRowKind::Node(id) if tree.nodes[id].is_dir => format_count(folders_val),
                _ => "-".to_string(),
            };
            cp.text(
                Pos2::new(cell.right() - 8.0, cell.center().y),
                Align2::RIGHT_CENTER,
                text,
                tab_font.clone(),
                palette.text_muted,
            );
        }

        // Last Modified
        if cols.w_mod > 0.0 {
            let cell = Rect::from_min_size(
                Pos2::new(row_rect.left() + cols.x_mod, row_rect.top()),
                Vec2::new(cols.w_mod, ROW_HEIGHT),
            );
            let cp = painter.with_clip_rect(cell);
            cp.text(
                Pos2::new(cell.right() - 8.0, cell.center().y),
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
                    self.set_single_selection(id, Some(row_idx));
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
            let (ctrl, shift) =
                ui.input(|i| (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift));
            match row.kind {
                FlatRowKind::Node(id) => {
                    action = self.handle_row_click(tree, row_idx, id, ctrl, shift);
                }
                FlatRowKind::VirtualFilesGroup { parent_id, .. } => {
                    *toggle_expand_group = Some(parent_id);
                }
            }
        }

        // Right-Click Context Menu:
        // - Virtual "This PC" root gets a clean minimal egui menu (never sent to Win32 Shell).
        // - Real filesystem files/folders (including drives inside All Disks) open the real native Windows Explorer menu!
        //   When right-clicking a row that is already part of a multi-selection, preserve the selection and open multi-item menu.
        // - Virtual `[N Files]` group rows open a lightweight egui menu.
        match row.kind {
            FlatRowKind::Node(id) if tree.is_virtual_node(id) => {
                resp.context_menu(|ui| {
                    ui.set_min_width(165.0);
                    if ui.button("Resync All Disks").clicked() {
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
                    if self.selected_nodes.contains(&id) && self.selected_nodes.len() > 1 {
                        self.selected = Some(id);
                        let ids = self.ordered_selected_nodes(tree);
                        if ids.len() > 1 {
                            action = TreeAction::NativeContextMenuMulti(ids);
                        } else {
                            self.set_single_selection(id, Some(row_idx));
                            action = TreeAction::ShowNativeContextMenu(id);
                        }
                    } else {
                        self.set_single_selection(id, Some(row_idx));
                        action = TreeAction::ShowNativeContextMenu(id);
                    }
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
    let raw_t = target as f64;
    let t = if is_scanning { raw_t.max(*cur) } else { raw_t };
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

#[derive(Debug, Default)]
struct HeaderOutcome {
    sort_clicked: Option<(SortColumn, SortDir)>,
    widths_changed: bool,
    drag_stopped: bool,
    reset: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ColumnLayout {
    pub total_width: f32,
    pub x_name: f32,
    pub w_name: f32,
    pub x_size: f32,
    pub w_size: f32,
    pub x_alloc: f32,
    pub w_alloc: f32,
    pub x_pct: f32,
    pub w_pct: f32,
    pub x_change: f32,
    pub w_change: f32,
    pub x_files: f32,
    pub w_files: f32,
    pub x_folders: f32,
    pub w_folders: f32,
    pub x_mod: f32,
    pub w_mod: f32,
}

impl ColumnLayout {
    pub fn width_of_tree(&self, col: TreeColumn) -> f32 {
        match col {
            TreeColumn::Name => self.w_name,
            TreeColumn::Size => self.w_size,
            TreeColumn::Allocated => self.w_alloc,
            TreeColumn::Percent => self.w_pct,
            TreeColumn::Change => self.w_change,
            TreeColumn::Files => self.w_files,
            TreeColumn::Folders => self.w_folders,
            TreeColumn::Modified => self.w_mod,
        }
    }

    pub fn compute(total_width: f32, visible: VisibleColumns, widths: ColumnWidths) -> Self {
        let total_width = total_width.max(320.0);
        let min_name_w = MIN_NAME_WIDTH.min(total_width * 0.45);
        let avail_right = (total_width - min_name_w).max(0.0);
        let w = widths.sanitized();

        let d_size = if visible.size { w.size } else { 0.0 };
        let d_alloc = if visible.allocated { w.allocated } else { 0.0 };
        let d_pct = if visible.percent { w.percent } else { 0.0 };
        let d_change = if visible.change { w.change } else { 0.0 };
        let d_files = if visible.files { w.files } else { 0.0 };
        let d_folders = if visible.folders { w.folders } else { 0.0 };
        let d_mod = if visible.modified { w.modified } else { 0.0 };

        let desired_sum = d_size + d_alloc + d_pct + d_change + d_files + d_folders + d_mod;

        let (w_size, w_alloc, w_pct, w_change, w_files, w_folders, w_mod) =
            if desired_sum <= avail_right {
                (d_size, d_alloc, d_pct, d_change, d_files, d_folders, d_mod)
            } else {
                let m_size = if visible.size {
                    ColumnWidths::bounds_tree(TreeColumn::Size).0
                } else {
                    0.0
                };
                let m_alloc = if visible.allocated {
                    ColumnWidths::bounds_tree(TreeColumn::Allocated).0
                } else {
                    0.0
                };
                let m_pct = if visible.percent {
                    ColumnWidths::bounds_tree(TreeColumn::Percent).0
                } else {
                    0.0
                };
                let m_change = if visible.change {
                    ColumnWidths::bounds_tree(TreeColumn::Change).0
                } else {
                    0.0
                };
                let m_files = if visible.files {
                    ColumnWidths::bounds_tree(TreeColumn::Files).0
                } else {
                    0.0
                };
                let m_folders = if visible.folders {
                    ColumnWidths::bounds_tree(TreeColumn::Folders).0
                } else {
                    0.0
                };
                let m_mod = if visible.modified {
                    ColumnWidths::bounds_tree(TreeColumn::Modified).0
                } else {
                    0.0
                };
                let min_sum = m_size + m_alloc + m_pct + m_change + m_files + m_folders + m_mod;

                if min_sum <= avail_right {
                    // Smoothly scale down between user widths and column minimums so all enabled columns stay visible.
                    let span = (desired_sum - min_sum).max(1e-3);
                    let t = ((avail_right - min_sum) / span).clamp(0.0, 1.0);
                    let lerp = |m: f32, d: f32| if d > 0.0 { m + (d - m) * t } else { 0.0 };
                    (
                        lerp(m_size, d_size),
                        lerp(m_alloc, d_alloc),
                        lerp(m_pct, d_pct),
                        lerp(m_change, d_change),
                        lerp(m_files, d_files),
                        lerp(m_folders, d_folders),
                        lerp(m_mod, d_mod),
                    )
                } else {
                    // Ultra-narrow pane fallback: allocate minimums in priority order while protecting Name readability.
                    let mut budget = avail_right;
                    let mut take = |enabled: bool, min_w: f32| -> f32 {
                        if enabled && budget >= min_w {
                            budget -= min_w;
                            min_w
                        } else {
                            0.0
                        }
                    };
                    let w_alloc = take(visible.allocated, m_alloc);
                    let w_change = take(visible.change, m_change);
                    let w_size = take(visible.size, m_size);
                    let w_pct = take(visible.percent, m_pct);
                    let w_files = take(visible.files, m_files);
                    let w_folders = take(visible.folders, m_folders);
                    let w_mod = take(visible.modified, m_mod);
                    (w_size, w_alloc, w_pct, w_change, w_files, w_folders, w_mod)
                }
            };

        let right_sum = w_size + w_alloc + w_pct + w_change + w_files + w_folders + w_mod;
        let w_name = (total_width - right_sum).max(min_name_w);

        let x_name = 0.0;
        let x_size = x_name + w_name;
        let x_alloc = x_size + w_size;
        let x_pct = x_alloc + w_alloc;
        let x_change = x_pct + w_pct;
        let x_files = x_change + w_change;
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
            x_change,
            w_change,
            x_files,
            w_files,
            x_folders,
            w_folders,
            x_mod,
            w_mod,
        }
    }
}

/// Applies a horizontal drag delta `dx` to the divider between adjacent visible columns
/// `left_col | right_col`. Tracks the cursor 1:1 while respecting every column's `[min, max]`
/// bounds and preserving at least `MIN_NAME_WIDTH` for the Name column.
#[cfg(test)]
pub fn apply_column_divider_drag(
    widths: &mut ColumnWidths,
    layout: &ColumnLayout,
    left_col: SortColumn,
    right_col: SortColumn,
    dx: f32,
) -> bool {
    apply_tree_column_divider_drag(
        widths,
        layout,
        TreeColumn::from_sort(left_col),
        TreeColumn::from_sort(right_col),
        dx,
    )
}

/// Tree-column variant supporting all columns including the non-sortable `Change` (`Δ`) column.
pub fn apply_tree_column_divider_drag(
    widths: &mut ColumnWidths,
    layout: &ColumnLayout,
    left_col: TreeColumn,
    right_col: TreeColumn,
    dx: f32,
) -> bool {
    if !dx.is_finite() || dx.abs() < 0.01 || right_col == TreeColumn::Name {
        return false;
    }

    let min_name_w = MIN_NAME_WIDTH.min(layout.total_width * 0.45);
    let name_slack = (layout.w_name - min_name_w).max(0.0);

    if left_col == TreeColumn::Name {
        let cur_r = layout.width_of_tree(right_col);
        let (min_r, max_r) = ColumnWidths::bounds_tree(right_col);
        let max_grow_r = (max_r - cur_r).max(0.0).min(name_slack);
        let max_shrink_r = (cur_r - min_r).max(0.0);
        let applied_dx = dx.clamp(-max_grow_r, max_shrink_r);
        if applied_dx.abs() < 0.01 {
            return false;
        }
        widths.set_tree(right_col, cur_r - applied_dx);
        return true;
    }

    let cur_l = layout.width_of_tree(left_col);
    let cur_r = layout.width_of_tree(right_col);
    let (min_l, max_l) = ColumnWidths::bounds_tree(left_col);
    let (min_r, max_r) = ColumnWidths::bounds_tree(right_col);

    if dx > 0.0 {
        // Dragging right: widen `left_col` and shrink `right_col` 1:1.
        let max_transfer = (max_l - cur_l).max(0.0).min((cur_r - min_r).max(0.0));
        let step = dx.min(max_transfer);
        if step < 0.01 {
            return false;
        }
        widths.set_tree(left_col, cur_l + step);
        widths.set_tree(right_col, cur_r - step);
        true
    } else {
        // Dragging left: shrink `left_col` and widen `right_col` 1:1; if `left_col` reaches its
        // minimum, smoothly borrow remaining space from `Name` so the divider keeps tracking 1:1.
        let want = (-dx).min((max_r - cur_r).max(0.0));
        let from_left = want.min((cur_l - min_l).max(0.0));
        let rem = (want - from_left).max(0.0);
        let from_name = rem.min(name_slack);
        let total_grow_r = from_left + from_name;
        if total_grow_r < 0.01 {
            return false;
        }
        widths.set_tree(left_col, cur_l - from_left);
        widths.set_tree(right_col, cur_r + total_grow_r);
        true
    }
}

/// Formats a signed byte delta cleanly for the `Change` (`Δ`) column (`"-23.2 MB"`, `"+4.1 MB"`, or `"—"`).
pub fn format_delta_bytes(delta: i64, unit: SizeUnit) -> String {
    if delta < 0 {
        format!("-{}", format_bytes(delta.unsigned_abs(), unit))
    } else if delta > 0 {
        format!("+{}", format_bytes(delta as u64, unit))
    } else {
        "—".to_string()
    }
}

/// Canonical case-insensitive relative path key for a node inside `tree` (`""` for root).
pub fn node_baseline_key(tree: &ScanTree, id: NodeId) -> Option<String> {
    if id == tree.root {
        return Some(String::new());
    }
    let segs = rel_path_segments(tree, id)?;
    let mut key = String::with_capacity(segs.iter().map(|s| s.len() + 1).sum());
    for (i, seg) in segs.iter().enumerate() {
        if i > 0 {
            key.push('\\');
        }
        key.push_str(&seg.to_ascii_lowercase());
    }
    Some(key)
}

/// Canonical baseline key for the virtual `[N Files]` group row inside `parent_id`.
pub fn files_group_baseline_key(parent_key: &str) -> String {
    let mut k = String::with_capacity(parent_key.len() + 8);
    k.push_str(parent_key);
    k.push_str("\0[files]");
    k
}

fn compute_row_baseline_delta(
    tree: &ScanTree,
    kind: FlatRowKind,
    baseline_nodes: &HashMap<String, u64>,
) -> i64 {
    match kind {
        FlatRowKind::Node(id) => {
            let Some(node) = tree.get(id) else {
                return 0;
            };
            let Some(key) = node_baseline_key(tree, id) else {
                return 0;
            };
            let base = baseline_nodes.get(&key).copied().unwrap_or(0);
            (node.allocated as i128 - base as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64
        }
        FlatRowKind::VirtualFilesGroup {
            parent_id,
            allocated,
            ..
        } => {
            let Some(parent_key) = node_baseline_key(tree, parent_id) else {
                return 0;
            };
            let group_key = files_group_baseline_key(&parent_key);
            let base = baseline_nodes.get(&group_key).copied().unwrap_or(0);
            (allocated as i128 - base as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64
        }
    }
}

/// Returns the non-overlapping subset of `selected` (skipping virtual nodes and any node whose
/// strict ancestor is also in `selected`) so sizes and deletions never double-count parent + child.
pub fn non_overlapping_selected_nodes(tree: &ScanTree, selected: &HashSet<NodeId>) -> Vec<NodeId> {
    let mut out = Vec::with_capacity(selected.len());
    for &id in selected {
        let Some(node) = tree.get(id) else {
            continue;
        };
        if tree.is_virtual_node(id) {
            continue;
        }
        let mut cur = node.parent;
        let mut has_selected_ancestor = false;
        let mut guard = 0usize;
        while let Some(pid) = cur {
            if guard > 1024 {
                break;
            }
            guard += 1;
            if selected.contains(&pid) && !tree.is_virtual_node(pid) {
                has_selected_ancestor = true;
                break;
            }
            cur = tree.get(pid).and_then(|n| n.parent);
        }
        if !has_selected_ancestor {
            out.push(id);
        }
    }
    out.sort_unstable();
    out
}

/// Computes non-overlapping selection count, total allocated bytes, and total logical size.
pub fn compute_selection_summary(tree: &ScanTree, selected: &HashSet<NodeId>) -> SelectionSummary {
    let top = non_overlapping_selected_nodes(tree, selected);
    let mut allocated = 0u64;
    let mut size = 0u64;
    for id in &top {
        if let Some(n) = tree.get(*id) {
            allocated = allocated.saturating_add(n.allocated);
            size = size.saturating_add(n.size);
        }
    }
    SelectionSummary {
        count: top.len(),
        allocated,
        size,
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
        let all = ColumnLayout::compute(900.0, VisibleColumns::default(), ColumnWidths::default());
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
                change: false,
                files: false,
                folders: false,
                modified: false,
            },
            ColumnWidths::default(),
        );
        assert_eq!(minimal.w_size, 0.0);
        assert!(minimal.w_alloc > 0.0);
        assert_eq!(minimal.w_pct, 0.0);
        assert_eq!(minimal.w_change, 0.0);
        assert_eq!(minimal.w_files, 0.0);
        assert_eq!(minimal.w_folders, 0.0);
        assert_eq!(minimal.w_mod, 0.0);
        assert!(minimal.w_name > all.w_name);
    }

    #[test]
    fn visible_columns_and_column_widths_backward_compat_with_change_column() {
        // Legacy v0.3.2 JSON lacking `change` deserializes cleanly with `change: false` and `88.0` width
        let legacy_vis: VisibleColumns = serde_json::from_str(
            r#"{"size":true,"allocated":true,"percent":true,"files":true,"folders":true,"modified":true}"#,
        )
        .expect("legacy VisibleColumns parses");
        assert!(!legacy_vis.change);
        assert!(legacy_vis.allocated);

        let legacy_w: ColumnWidths =
            serde_json::from_str::<ColumnWidths>(r#"{"size":95.0,"allocated":100.0}"#)
                .expect("legacy ColumnWidths parses")
                .sanitized();
        assert_eq!(legacy_w.change, 88.0);
        assert_eq!(legacy_w.size, 95.0);

        // Bounds clamping for `change` column (68.0..=150.0)
        let too_small = ColumnWidths {
            change: 10.0,
            ..ColumnWidths::default()
        }
        .sanitized();
        assert_eq!(too_small.change, 68.0);
        let too_large = ColumnWidths {
            change: 400.0,
            ..ColumnWidths::default()
        }
        .sanitized();
        assert_eq!(too_large.change, 150.0);

        // Enabling `change` lays out cleanly without overlap even at 1040x680 @ 145% zoom
        let vis = VisibleColumns {
            change: true,
            ..Default::default()
        };
        let zoomed_pane_w = (1040.0 / 1.45_f32) - 245.0; // left pane with right panel open
        let layout = ColumnLayout::compute(zoomed_pane_w, vis, ColumnWidths::default());
        assert!(layout.w_name >= MIN_NAME_WIDTH.min(layout.total_width * 0.45) - 0.1);
        assert!(layout.w_change >= 68.0 || layout.w_change == 0.0);
        assert!(layout.x_change + layout.w_change <= layout.x_files + 0.1);

        // Dragging divider next to Change column resizes cleanly within bounds
        let mut widths = ColumnWidths::default();
        let wide_layout = ColumnLayout::compute(1000.0, vis, widths);
        let prev_change = wide_layout.w_change;
        assert!(apply_tree_column_divider_drag(
            &mut widths,
            &wide_layout,
            TreeColumn::Percent,
            TreeColumn::Change,
            -16.0
        ));
        assert!((widths.change - (prev_change + 16.0)).abs() < 1e-3);

        // Delta formatting for freed, grown, and unchanged rows
        assert_eq!(
            format_delta_bytes(-(23 * 1024 * 1024), SizeUnit::Auto),
            "-23.0 MB"
        );
        assert_eq!(
            format_delta_bytes(4 * 1024 * 1024, SizeUnit::Auto),
            "+4.0 MB"
        );
        assert_eq!(format_delta_bytes(0, SizeUnit::Auto), "—");
    }

    #[test]
    fn column_widths_defaults_clamp_and_partial_serde() {
        let def = ColumnWidths::default();
        assert_eq!(def.sanitized(), def);

        // Extreme / NaN values are cleanly sanitized into valid per-column bounds
        let bad = ColumnWidths {
            size: 10.0,
            allocated: 9999.0,
            percent: f32::NAN,
            change: -20.0,
            files: -50.0,
            folders: f32::INFINITY,
            modified: 500.0,
        };
        let clean = bad.sanitized();
        assert_eq!(clean.size, ColumnWidths::bounds(SortColumn::Size).0);
        assert_eq!(
            clean.allocated,
            ColumnWidths::bounds(SortColumn::Allocated).1
        );
        assert_eq!(clean.percent, def.percent);
        assert_eq!(clean.change, ColumnWidths::CHANGE_BOUNDS.0);
        assert_eq!(clean.files, ColumnWidths::bounds(SortColumn::Files).0);
        assert_eq!(clean.folders, def.folders);
        assert_eq!(clean.modified, ColumnWidths::bounds(SortColumn::Modified).1);

        // Partial JSON fills missing columns with defaults
        let partial: ColumnWidths =
            serde_json::from_str(r#"{"size":110.0,"modified":175.0}"#).expect("partial json");
        assert_eq!(partial.size, 110.0);
        assert_eq!(partial.modified, 175.0);
        assert_eq!(partial.allocated, def.allocated);
        assert_eq!(partial.percent, def.percent);
    }

    #[test]
    fn column_divider_drag_tracks_cursor_and_respects_bounds() {
        let vis = VisibleColumns::default();
        let mut widths = ColumnWidths::default();
        let layout = ColumnLayout::compute(960.0, vis, widths);

        // 1) Drag Name | Size divider LEFT by 20px -> Size widens by 20px, Name shrinks by 20px
        let prev_size = widths.size;
        assert!(apply_column_divider_drag(
            &mut widths,
            &layout,
            SortColumn::Name,
            SortColumn::Size,
            -20.0
        ));
        assert!((widths.size - (prev_size + 20.0)).abs() < 1e-3);
        let after_1 = ColumnLayout::compute(960.0, vis, widths);
        assert!((after_1.w_name - (layout.w_name - 20.0)).abs() < 1e-3);

        // 2) Drag Size | Allocated divider RIGHT by 15px -> Size +15, Allocated -15, Name unchanged!
        let prev_size_2 = after_1.w_size;
        let prev_alloc_2 = after_1.w_alloc;
        assert!(apply_column_divider_drag(
            &mut widths,
            &after_1,
            SortColumn::Size,
            SortColumn::Allocated,
            15.0
        ));
        assert!((widths.size - (prev_size_2 + 15.0)).abs() < 1e-3);
        assert!((widths.allocated - (prev_alloc_2 - 15.0)).abs() < 1e-3);
        let after_2 = ColumnLayout::compute(960.0, vis, widths);
        assert!((after_2.w_name - after_1.w_name).abs() < 1e-3);

        // 3) Drag Folders | Last Modified LEFT far enough to hit Folders min and borrow from Name
        let prev_mod = after_2.w_mod;
        assert!(apply_column_divider_drag(
            &mut widths,
            &after_2,
            SortColumn::Folders,
            SortColumn::Modified,
            -40.0
        ));
        assert_eq!(widths.folders, ColumnWidths::bounds(SortColumn::Folders).0);
        assert!((widths.modified - (prev_mod + 40.0)).abs() < 1e-3);

        // 4) Never shrinks Name below MIN_NAME_WIDTH
        let narrow_layout = ColumnLayout::compute(700.0, vis, widths);
        let _ = apply_column_divider_drag(
            &mut widths,
            &narrow_layout,
            SortColumn::Name,
            SortColumn::Size,
            -500.0,
        );
        let final_layout = ColumnLayout::compute(700.0, vis, widths);
        assert!(final_layout.w_name >= MIN_NAME_WIDTH - 1e-3);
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
        let sub = tree.add_node(dir, make_dir("Sub"));
        let _file = tree.add_node(sub, make_file("archive.zip", 100_000));
        tree.recompute_aggregates();

        let mut view = TreeViewState::default();
        view.reset_for_tree(&tree);
        view.ensure_flattened(&tree, "", DisplayMode::Allocated);

        let row = view.rows[1]; // "Projects"
        let dt = 1.0 / 60.0_f32;
        let alpha_scan = 1.0 - (-7.5_f64 * dt as f64).exp();

        // First live frame smoothly starts climbing from 0 instead of jumping straight to 100_000
        let m1 = view.step_row_animation(&tree, row, alpha_scan, true, false);
        assert!(m1.size > 0 && m1.size < 100_000, "m1.size={}", m1.size);
        assert!(m1.pct > 0.0 && m1.pct < 1.0, "m1.pct={}", m1.pct);
        assert!(view.is_animating());

        // Climb several frames so size/allocated/file_count/folder_count are all > 0
        let mut prev = m1;
        for _ in 0..10 {
            let cur = view.step_row_animation(&tree, row, alpha_scan, true, false);
            assert!(cur.size >= prev.size);
            assert!(cur.allocated >= prev.allocated);
            assert!(cur.file_count >= prev.file_count);
            assert!(cur.folder_count >= prev.folder_count);
            prev = cur;
        }
        assert!(prev.size > m1.size && prev.size < 100_000);
        assert!(prev.allocated > m1.allocated && prev.allocated < 100_000);

        // Now simulate a partial snapshot where Projects temporarily reports smaller metrics (0)
        // while still scanning -> AnimatedRowValues MUST NEVER decrease any metric mid-scan!
        let mut dipped_tree = ScanTree::new(PathBuf::from(r"C:\Root"), ScanStats::default());
        let _dipped_dir = dipped_tree.add_node(0, make_dir("Projects"));
        dipped_tree.recompute_aggregates();
        view.dirty = true;
        view.ensure_flattened(&dipped_tree, "", DisplayMode::Allocated);
        let dipped_row = view.rows[1];

        let m_dip = view.step_row_animation(&dipped_tree, dipped_row, alpha_scan, true, false);
        assert!(
            m_dip.size >= prev.size,
            "size dipped mid-scan: {} -> {}",
            prev.size,
            m_dip.size
        );
        assert!(
            m_dip.allocated >= prev.allocated,
            "allocated dipped mid-scan: {} -> {}",
            prev.allocated,
            m_dip.allocated
        );
        assert!(
            m_dip.file_count >= prev.file_count,
            "file_count dipped mid-scan: {} -> {}",
            prev.file_count,
            m_dip.file_count
        );
        assert!(
            m_dip.folder_count >= prev.folder_count,
            "folder_count dipped mid-scan: {} -> {}",
            prev.folder_count,
            m_dip.folder_count
        );

        // Once scan finishes (!is_scanning) and settles, snaps cleanly to exact final truth
        // (even if the exact final value is lower than the mid-scan animated value)
        let mut final_tree = ScanTree::new(PathBuf::from(r"C:\Root"), ScanStats::default());
        let fdir = final_tree.add_node(0, make_dir("Projects"));
        let _ffile = final_tree.add_node(fdir, make_file("final.bin", 42_000));
        final_tree.recompute_aggregates();
        view.dirty = true;
        view.ensure_flattened(&final_tree, "", DisplayMode::Allocated);
        let final_row = view.rows[1];

        view.anim_active = false;
        let alpha_settle = 1.0 - (-22.0_f64 * dt as f64).exp();
        let m_final = view.step_row_animation(&final_tree, final_row, alpha_settle, false, true);
        assert_eq!(m_final.size, 42_000);
        assert_eq!(m_final.allocated, 42_000);
        assert_eq!(m_final.file_count, 1);
        assert_eq!(m_final.folder_count, 0);
        assert!((m_final.pct - 1.0).abs() < 1e-4);
        assert!(!view.is_animating());
    }

    #[test]
    fn multi_select_shift_ctrl_keyboard_and_non_double_counting_summary() {
        let mut tree = ScanTree::new(PathBuf::from(r"C:\Root"), ScanStats::default());
        let dir_a = tree.add_node(0, make_dir("Alpha"));
        let a_f1 = tree.add_node(dir_a, make_file("a1.bin", 1_000));
        let a_f2 = tree.add_node(dir_a, make_file("a2.bin", 2_000));
        let dir_b = tree.add_node(0, make_dir("Beta"));
        let _b_f1 = tree.add_node(dir_b, make_file("b1.bin", 4_000));
        let dir_c = tree.add_node(0, make_dir("Gamma"));
        let _c_f1 = tree.add_node(dir_c, make_file("c1.bin", 8_000));
        let dir_d = tree.add_node(0, make_dir("Delta"));
        let _d_f1 = tree.add_node(dir_d, make_file("d1.bin", 16_000));
        tree.recompute_aggregates();
        tree.sort_children(SortColumn::Name, SortDir::Asc);

        let mut view = TreeViewState {
            sort_col: SortColumn::Name,
            sort_dir: SortDir::Asc,
            group_files: true,
            ..Default::default()
        };
        view.reset_for_tree(&tree);
        view.expanded.insert(dir_a);
        view.expanded_file_groups.insert(dir_a);
        view.dirty = true;
        view.ensure_flattened(&tree, "", DisplayMode::Allocated);

        // Visual flat rows:
        // 0: Root, 1: Alpha, 2: [2 Files] (virtual), 3: a1.bin, 4: a2.bin, 5: Beta, 6: Delta, 7: Gamma
        let idx_a = view.row_index_of(dir_a).unwrap();
        let idx_a1 = view.row_index_of(a_f1).unwrap();
        let idx_a2 = view.row_index_of(a_f2).unwrap();
        let idx_b = view.row_index_of(dir_b).unwrap();
        let idx_d = view.row_index_of(dir_d).unwrap();
        let idx_c = view.row_index_of(dir_c).unwrap();
        assert!(
            idx_a < idx_a1 && idx_a1 < idx_a2 && idx_a2 < idx_b && idx_b < idx_d && idx_d < idx_c
        );

        // 1) Plain click on Alpha sets single selection and anchor
        view.handle_row_click(&tree, idx_a, dir_a, false, false);
        assert_eq!(view.selected, Some(dir_a));
        assert_eq!(view.selected_nodes.len(), 1);
        assert!(view.selected_nodes.contains(&dir_a));
        assert_eq!(view.selection_anchor, Some(idx_a));

        // 2) Shift+Click on Beta selects contiguous real rows (skipping virtual [2 Files]) while keeping anchor fixed!
        view.handle_row_click(&tree, idx_b, dir_b, false, true);
        assert_eq!(view.selected, Some(dir_b));
        assert_eq!(view.selection_anchor, Some(idx_a));
        assert_eq!(
            view.selected_nodes,
            HashSet::from([dir_a, a_f1, a_f2, dir_b])
        );

        // Non-double-counting summary: Alpha (3,000) + a1 (1,000) + a2 (2,000) + Beta (4,000)
        // Must count only Alpha + Beta = 2 non-overlapping items, 7,000 bytes!
        let summary = compute_selection_summary(&tree, &view.selected_nodes);
        assert_eq!(summary.count, 2);
        assert_eq!(summary.allocated, 7_000);
        assert_eq!(summary.size, 7_000);

        // 3) Ctrl+Click toggles Gamma on, then toggles Beta off
        view.handle_row_click(&tree, idx_c, dir_c, true, false);
        assert!(view.selected_nodes.contains(&dir_c));
        assert_eq!(view.selected, Some(dir_c));
        assert_eq!(view.selection_anchor, Some(idx_c));

        view.handle_row_click(&tree, idx_b, dir_b, true, false);
        assert!(!view.selected_nodes.contains(&dir_b));
        assert!(view.selected_nodes.contains(&dir_c));

        // 4) Ctrl+Shift+Click unions range from anchor (Gamma) to Delta into existing selection!
        view.handle_row_click(&tree, idx_d, dir_d, true, true);
        assert!(view.selected_nodes.contains(&dir_a));
        assert!(view.selected_nodes.contains(&dir_c));
        assert!(view.selected_nodes.contains(&dir_d));
        assert!(!view.selected_nodes.contains(&dir_b));

        // 5) Shift+ArrowDown / Shift+ArrowUp extends & shrinks from fixed anchor
        view.handle_row_click(&tree, idx_b, dir_b, false, false);
        assert_eq!(view.selection_anchor, Some(idx_b));
        view.step_vertical_selection(&tree, true, true); // -> Delta
        assert_eq!(view.selected, Some(dir_d));
        assert_eq!(view.selected_nodes, HashSet::from([dir_b, dir_d]));
        assert_eq!(view.selection_anchor, Some(idx_b));
        view.step_vertical_selection(&tree, true, true); // -> Gamma
        assert_eq!(view.selected, Some(dir_c));
        assert_eq!(view.selected_nodes, HashSet::from([dir_b, dir_d, dir_c]));
        view.step_vertical_selection(&tree, false, true); // shrink back to Delta
        assert_eq!(view.selected, Some(dir_d));
        assert_eq!(view.selected_nodes, HashSet::from([dir_b, dir_d]));

        // 6) Ctrl+A selects all visible real (non-[N Files]) rows
        view.select_all_visible(&tree);
        assert_eq!(
            view.selected_nodes,
            HashSet::from([0, dir_a, a_f1, a_f2, dir_b, dir_d, dir_c])
        );

        // 7) Escape collapses multi-selection back to focused row
        view.collapse_multi_selection();
        assert_eq!(view.selected, Some(dir_d));
        assert_eq!(view.selected_nodes, HashSet::from([dir_d]));

        // 8) Multi-selection path preservation across snapshot re-indexing
        view.handle_row_click(&tree, idx_b, dir_b, true, false);
        let captured = view.capture_path_state(&tree);
        let mut view2 = TreeViewState::default();
        view2.restore_path_state(&tree, &captured);
        assert_eq!(view2.selected_nodes, HashSet::from([dir_d, dir_b]));
        assert_eq!(view2.selected, Some(dir_b));
    }
}
