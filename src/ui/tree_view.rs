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
use std::collections::HashSet;

const ROW_HEIGHT: f32 = 24.0;
const HEADER_HEIGHT: f32 = 26.0;
const INDENT_STEP: f32 = 16.0;

#[derive(Debug, Clone)]
pub enum TreeAction {
    None,
    Select(NodeId),
    OpenInExplorer(NodeId),
    CopyFullPath(NodeId),
    ShowProperties(NodeId),
    RescanFolder(NodeId),
    RequestRecycleBin(NodeId),
    DrillDownTreemap(NodeId),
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

        let needle = filter_text.trim().to_ascii_lowercase();
        let has_filter = !needle.is_empty();

        // Compute bottom-up visibility bitset when filtering so only matches + their ancestor chain appear.
        let visible_mask: Option<Vec<bool>> = if has_filter {
            let mut mask = vec![false; tree.nodes.len()];
            for (idx, node) in tree.nodes.iter().enumerate() {
                if node.name.to_ascii_lowercase().contains(&needle) {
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

    pub fn show(
        &mut self,
        ui: &mut Ui,
        tree: &ScanTree,
        palette: &Palette,
        display_mode: DisplayMode,
        size_unit: SizeUnit,
        filter_text: &str,
    ) -> TreeAction {
        self.ensure_flattened(tree, filter_text, display_mode);

        let mut action = TreeAction::None;

        // Keyboard navigation when no text widget owns keyboard focus.
        if !ui.ctx().wants_keyboard_input() && !self.rows.is_empty() {
            let nav_action = self.handle_keyboard(ui, tree);
            if !matches!(nav_action, TreeAction::None) {
                action = nav_action;
            }
        }

        let total_w = ui.available_width();
        let cols = ColumnLayout::compute(total_w);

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
        let mut expand_subtree_id: Option<NodeId> = None;
        let mut collapse_subtree_id: Option<NodeId> = None;

        scroll_area.show_rows(ui, ROW_HEIGHT, total_rows, |ui, row_range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for row_idx in row_range {
                let row = self.rows[row_idx];
                let row_action = self.render_row(
                    ui,
                    row_idx,
                    row,
                    &cols,
                    tree,
                    palette,
                    display_mode,
                    size_unit,
                    &mut toggle_expand_dir,
                    &mut toggle_expand_group,
                    &mut expand_subtree_id,
                    &mut collapse_subtree_id,
                );
                if !matches!(row_action, TreeAction::None) {
                    action = row_action;
                }
            }
        });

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
        if let Some(id) = expand_subtree_id {
            self.expand_subtree(tree, id);
        }
        if let Some(id) = collapse_subtree_id {
            self.collapse_subtree(tree, id);
        }

        action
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
        cols: &ColumnLayout,
        tree: &ScanTree,
        palette: &Palette,
        display_mode: DisplayMode,
        size_unit: SizeUnit,
        toggle_expand_dir: &mut Option<NodeId>,
        toggle_expand_group: &mut Option<NodeId>,
        expand_subtree_id: &mut Option<NodeId>,
        collapse_subtree_id: &mut Option<NodeId>,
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

        let is_large = row.pct_of_parent >= 0.15 && row.depth > 0;
        if row.pct_of_parent > 0.005 {
            let bar_margin_x = 3.0;
            let bar_max_w = (name_cell.width() - bar_margin_x * 2.0).max(0.0);
            let bar_w = (bar_max_w * row.pct_of_parent.clamp(0.0, 1.0)).max(2.0);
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

        let (size_val, alloc_val, files_val, folders_val, mod_val) = match row.kind {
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

                let mut display_name = node.name.clone();
                if node.is_reparse {
                    display_name.push_str("  [link]");
                } else if node.is_cloud_offline {
                    display_name.push_str("  [cloud]");
                }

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

                (
                    node.size,
                    node.allocated,
                    node.file_count,
                    node.folder_count,
                    node.modified,
                )
            }
            FlatRowKind::VirtualFilesGroup {
                file_count,
                size,
                allocated,
                modified,
                ..
            } => {
                draw_files_group_icon(painter, icon_rect, palette.text_secondary, palette.bg_panel);
                let label = format!("[{} Files]", format_count(file_count));
                clip_painter.text(
                    Pos2::new(text_left, row_rect.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(12.2),
                    palette.text_secondary,
                );
                (size, allocated, file_count, 0, modified)
            }
        };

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
                row.pct_of_parent,
                palette.bar_inline,
                palette.bar_track,
                3.0,
            );
            painter.text(
                Pos2::new(cell.right() - 6.0, cell.center().y),
                Align2::RIGHT_CENTER,
                format_percent(row.pct_of_parent * 100.0),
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

        // Right-Click Context Menu
        if let FlatRowKind::Node(id) = row.kind {
            let node = &tree.nodes[id];
            let is_dir = node.is_dir;
            let is_root = id == tree.root;
            resp.context_menu(|ui| {
                ui.set_min_width(175.0);
                if ui.button("Open in Explorer").clicked() {
                    action = TreeAction::OpenInExplorer(id);
                    ui.close_menu();
                }
                if ui.button("Copy Full Path").clicked() {
                    action = TreeAction::CopyFullPath(id);
                    ui.close_menu();
                }
                if ui.button("Properties").clicked() {
                    action = TreeAction::ShowProperties(id);
                    ui.close_menu();
                }
                ui.separator();
                if is_dir && ui.button("Rescan Folder").clicked() {
                    action = TreeAction::RescanFolder(id);
                    ui.close_menu();
                }
                if is_dir && ui.button("Focus in Treemap").clicked() {
                    action = TreeAction::DrillDownTreemap(id);
                    ui.close_menu();
                }
                if is_dir {
                    if ui.button("Expand Subtree").clicked() {
                        *expand_subtree_id = Some(id);
                        ui.close_menu();
                    }
                    if ui.button("Collapse Subtree").clicked() {
                        *collapse_subtree_id = Some(id);
                        ui.close_menu();
                    }
                }
                if !is_root {
                    ui.separator();
                    if ui
                        .button(RichText::new("Move to Recycle Bin...").color(palette.danger))
                        .clicked()
                    {
                        action = TreeAction::RequestRecycleBin(id);
                        ui.close_menu();
                    }
                }
            });
        }

        // Subtle hover tooltip with full path & attributes if hovered on narrow name
        if resp.hovered()
            && let FlatRowKind::Node(id) = row.kind
        {
            let node = &tree.nodes[id];
            if node.is_cloud_offline || node.is_compressed || node.is_reparse {
                let attrs = node.attributes_string();
                let full = tree.full_path(id);
                resp.on_hover_text(format!(
                    "{}\nSize: {}  |  Allocated: {}  |  Attrs: {}",
                    full.display(),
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
    fn compute(total_width: f32) -> Self {
        let total_width = total_width.max(360.0);
        let w_size = 78.0;
        let w_alloc = 82.0;
        let w_pct = 86.0;
        let w_files = if total_width >= 540.0 { 64.0 } else { 0.0 };
        let w_folders = if total_width >= 630.0 { 56.0 } else { 0.0 };
        let w_mod = if total_width >= 740.0 { 112.0 } else { 0.0 };

        let right_sum = w_size + w_alloc + w_pct + w_files + w_folders + w_mod;
        let w_name = (total_width - right_sum).max(120.0);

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
