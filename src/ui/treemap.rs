use crate::ui::theme::{FileCategory, Palette, ThemeMode, file_category_for_name};
use boughbyte::model::{
    DisplayMode, NodeId, ScanTree, SizeUnit, format_bytes, format_count, format_percent,
};
use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

const MAX_CHILDREN_PER_LEVEL: usize = 160;
const MAX_TOTAL_PRIMITIVES: usize = 1400;
const MAX_RECURSION_DEPTH: u8 = 3;
const MIN_WEIGHT_SHARE: f64 = 0.0015;
const MIN_RECURSE_W: f32 = 76.0;
const MIN_RECURSE_H: f32 = 46.0;

#[derive(Debug, Clone)]
pub enum TreemapAction {
    None,
    Select(NodeId),
    DrillDown(NodeId),
    OpenInExplorer(NodeId),
    CopyFullPath(NodeId),
    ShowProperties(NodeId),
    RequestRecycleBin(NodeId),
}

#[derive(Debug, Clone)]
pub struct TreemapItem {
    pub node_id: Option<NodeId>,
    pub label: String,
    pub is_dir: bool,
    pub weight: u64,
    pub size: u64,
    pub allocated: u64,
    pub file_count: u64,
    pub folder_count: u64,
    pub category: FileCategory,
    pub color: Color32,
}

#[derive(Debug, Clone, Copy)]
pub struct TreemapTile {
    pub item_idx: usize,
    pub rect: Rect,
}

#[derive(Debug, Clone)]
enum RenderPrimitive {
    /// Nested directory frame with an interactive top header strip; children fill the remaining body.
    Container {
        item: TreemapItem,
        outer_rect: Rect,
        header_rect: Rect,
        depth: u8,
    },
    /// Leaf file or collapsed directory tile.
    Leaf { item: TreemapItem, rect: Rect },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
    root_id: NodeId,
    display_mode: DisplayMode,
    bounds_w: i32,
    bounds_h: i32,
    tree_gen: u64,
    theme_mode: ThemeMode,
}

#[derive(Default)]
pub struct TreemapView {
    pub root_id: Option<NodeId>,
    cache_key: Option<CacheKey>,
    primitives: Vec<RenderPrimitive>,
    cached_total_weight: u64,
}

impl TreemapView {
    pub fn reset(&mut self, root_id: NodeId) {
        self.root_id = Some(root_id);
        self.cache_key = None;
    }

    pub fn set_root(&mut self, node_id: NodeId) {
        if self.root_id != Some(node_id) {
            self.root_id = Some(node_id);
            self.cache_key = None;
        }
    }

    pub fn invalidate(&mut self) {
        self.cache_key = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        tree: &ScanTree,
        tree_gen: u64,
        selected_node: Option<NodeId>,
        palette: &Palette,
        display_mode: DisplayMode,
        size_unit: SizeUnit,
    ) -> TreemapAction {
        let mut action = TreemapAction::None;
        let current_root = self
            .root_id
            .filter(|&id| tree.get(id).is_some_and(|n| n.is_dir))
            .unwrap_or(tree.root);
        self.root_id = Some(current_root);

        // Breadcrumb Navigation Bar
        Frame::NONE
            .fill(palette.bg_header)
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    let can_up = current_root != tree.root;
                    let up_btn =
                        egui::Button::new(RichText::new("Up").size(11.5).color(if can_up {
                            palette.text_primary
                        } else {
                            palette.text_muted
                        }))
                        .fill(palette.bg_elevated)
                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                        .corner_radius(CornerRadius::same(4))
                        .min_size(Vec2::new(34.0, 20.0));

                    if ui.add_enabled(can_up, up_btn).clicked()
                        && let Some(pid) = tree.get(current_root).and_then(|n| n.parent)
                    {
                        self.set_root(pid);
                        action = TreemapAction::Select(pid);
                    }

                    ui.add_space(4.0);

                    let chain = tree.ancestors(current_root);
                    let chain_len = chain.len();
                    for (idx, &aid) in chain.iter().enumerate() {
                        if idx > 0 {
                            ui.label(RichText::new("/").size(11.5).color(palette.text_muted));
                        }
                        let is_last = idx + 1 == chain_len;
                        let name = tree.get(aid).map(|n| n.name.as_str()).unwrap_or("?");
                        let rt = RichText::new(name).size(11.5).color(if is_last {
                            palette.accent
                        } else {
                            palette.text_secondary
                        });
                        if ui
                            .add(
                                egui::Button::new(if is_last { rt.strong() } else { rt })
                                    .frame(false),
                            )
                            .clicked()
                            && !is_last
                        {
                            self.set_root(aid);
                            action = TreemapAction::Select(aid);
                        }
                    }
                });
            });

        // 1px divider
        let (line, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
        ui.painter()
            .rect_filled(line, CornerRadius::ZERO, palette.border_subtle);

        // Main Treemap Canvas
        let avail = ui.available_size();
        let canvas_size = Vec2::new(avail.x.max(80.0), (avail.y - 26.0).max(80.0));
        let (canvas_rect, _) = ui.allocate_exact_size(canvas_size, Sense::hover());

        let bounds = canvas_rect.shrink(4.0);
        let key = CacheKey {
            root_id: current_root,
            display_mode,
            bounds_w: bounds.width().round() as i32,
            bounds_h: bounds.height().round() as i32,
            tree_gen,
            theme_mode: palette.mode,
        };

        if self.cache_key.as_ref() != Some(&key) {
            self.rebuild_cache(tree, current_root, bounds, palette, display_mode);
            self.cache_key = Some(key);
        }

        let painter = ui.painter_at(canvas_rect);
        painter.rect_filled(canvas_rect, CornerRadius::ZERO, palette.bg_panel);

        if self.primitives.is_empty() {
            painter.text(
                canvas_rect.center(),
                Align2::CENTER_CENTER,
                "No allocated data in this folder",
                FontId::proportional(13.0),
                palette.text_muted,
            );
            return action;
        }

        let origin = bounds.min.to_vec2();
        let border_col = palette.bg_panel;
        let mut next_root: Option<NodeId> = None;

        for (prim_idx, prim) in self.primitives.iter().enumerate() {
            match prim {
                RenderPrimitive::Container {
                    item,
                    outer_rect,
                    header_rect,
                    depth,
                } => {
                    let outer = outer_rect.translate(origin);
                    let header = header_rect.translate(origin);
                    if outer.width() < 2.0 || outer.height() < 2.0 {
                        continue;
                    }

                    let resp = ui.interact(
                        header,
                        ui.id().with(("tm_hdr", current_root, prim_idx)),
                        Sense::click(),
                    );
                    let is_selected = item.node_id.is_some() && item.node_id == selected_node;

                    // Subtle container backdrop & crisp border
                    let frame_fill = if *depth == 0 {
                        palette.bg_canvas
                    } else {
                        palette.bg_panel
                    };
                    painter.rect_filled(outer, CornerRadius::same(3), frame_fill);

                    let hdr_fill = if resp.hovered() {
                        palette.treemap_header_hover
                    } else {
                        palette.treemap_header_bg
                    };
                    painter.rect_filled(
                        header,
                        CornerRadius {
                            nw: 3,
                            ne: 3,
                            sw: 0,
                            se: 0,
                        },
                        hdr_fill,
                    );

                    // Header accent dot + folder name + size
                    let text_clip = header.shrink2(Vec2::new(5.0, 1.0));
                    if text_clip.width() >= 24.0 {
                        let hp = painter.with_clip_rect(text_clip);
                        let metric_val = if display_mode == DisplayMode::Size {
                            item.size
                        } else {
                            item.allocated
                        };
                        let title = if text_clip.width() >= 115.0 {
                            format!("{}  ({})", item.label, format_bytes(metric_val, size_unit))
                        } else {
                            item.label.clone()
                        };
                        hp.text(
                            Pos2::new(text_clip.left(), header.center().y),
                            Align2::LEFT_CENTER,
                            title,
                            FontId::proportional(if *depth == 0 { 11.0 } else { 10.2 }),
                            if is_selected || resp.hovered() {
                                palette.accent
                            } else {
                                palette.text_primary
                            },
                        );
                    }

                    let stroke_col = if is_selected {
                        palette.accent
                    } else if resp.hovered() {
                        palette.accent.gamma_multiply(0.85)
                    } else {
                        palette.treemap_frame
                    };
                    painter.rect_stroke(
                        outer,
                        CornerRadius::same(3),
                        Stroke::new(if is_selected { 1.5_f32 } else { 1.0_f32 }, stroke_col),
                        StrokeKind::Inside,
                    );

                    handle_tile_interaction(
                        &resp,
                        item,
                        self.cached_total_weight,
                        size_unit,
                        palette,
                        &mut next_root,
                        &mut action,
                    );
                }
                RenderPrimitive::Leaf { item, rect } => {
                    let r = rect.translate(origin);
                    if r.width() < 1.0 || r.height() < 1.0 {
                        continue;
                    }
                    let inner = if r.width() > 3.0 && r.height() > 3.0 {
                        r.shrink(0.75)
                    } else {
                        r
                    };

                    let resp = ui.interact(
                        inner,
                        ui.id().with(("tm_leaf", current_root, prim_idx)),
                        Sense::click(),
                    );
                    let is_selected = item.node_id.is_some() && item.node_id == selected_node;
                    let fill = if resp.hovered() {
                        brighten(item.color, 24)
                    } else {
                        item.color
                    };

                    painter.rect_filled(inner, CornerRadius::same(2), fill);

                    if is_selected {
                        painter.rect_stroke(
                            inner,
                            CornerRadius::same(2),
                            Stroke::new(2.0_f32, Color32::WHITE),
                            StrokeKind::Inside,
                        );
                    } else if resp.hovered() {
                        painter.rect_stroke(
                            inner,
                            CornerRadius::same(2),
                            Stroke::new(1.5_f32, palette.accent),
                            StrokeKind::Inside,
                        );
                    } else {
                        painter.rect_stroke(
                            inner,
                            CornerRadius::same(2),
                            Stroke::new(1.0_f32, border_col),
                            StrokeKind::Inside,
                        );
                    }

                    // Adaptive crisp label inside leaf tile
                    if inner.width() >= 44.0 && inner.height() >= 18.0 {
                        let text_rect = inner.shrink(3.5);
                        let tile_painter = painter.with_clip_rect(text_rect);
                        let label_color = Color32::from_rgb(246, 249, 252);
                        let sub_color = Color32::from_rgba_unmultiplied(235, 242, 250, 210);

                        tile_painter.text(
                            Pos2::new(text_rect.left(), text_rect.top()),
                            Align2::LEFT_TOP,
                            &item.label,
                            FontId::proportional(11.0),
                            label_color,
                        );

                        if inner.width() >= 54.0 && inner.height() >= 32.0 {
                            let metric_val = if display_mode == DisplayMode::Size {
                                item.size
                            } else {
                                item.allocated
                            };
                            tile_painter.text(
                                Pos2::new(text_rect.left(), text_rect.top() + 13.5),
                                Align2::LEFT_TOP,
                                format_bytes(metric_val, size_unit),
                                FontId::monospace(10.0),
                                sub_color,
                            );
                        }
                    }

                    handle_tile_interaction(
                        &resp,
                        item,
                        self.cached_total_weight,
                        size_unit,
                        palette,
                        &mut next_root,
                        &mut action,
                    );
                }
            }
        }

        if let Some(nr) = next_root {
            self.set_root(nr);
        }

        // Compact Category Legend Strip
        Frame::NONE
            .fill(palette.bg_header)
            .inner_margin(Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let cats = [
                        FileCategory::Folder,
                        FileCategory::Executable,
                        FileCategory::Code,
                        FileCategory::Archive,
                        FileCategory::Media,
                        FileCategory::Document,
                        FileCategory::System,
                    ];
                    for cat in cats {
                        let (dot_rect, _) =
                            ui.allocate_exact_size(Vec2::new(8.0, 8.0), Sense::hover());
                        ui.painter().rect_filled(
                            dot_rect,
                            CornerRadius::same(2),
                            palette.category_color(cat),
                        );
                        ui.label(
                            RichText::new(cat.label())
                                .size(10.5)
                                .color(palette.text_muted),
                        );
                    }
                });
            });

        action
    }

    fn rebuild_cache(
        &mut self,
        tree: &ScanTree,
        root_id: NodeId,
        bounds: Rect,
        palette: &Palette,
        display_mode: DisplayMode,
    ) {
        self.primitives.clear();
        self.cached_total_weight = 0;

        if bounds.width() < 4.0 || bounds.height() < 4.0 {
            return;
        }
        let Some(root_node) = tree.get(root_id) else {
            return;
        };
        self.cached_total_weight = node_weight(root_node, display_mode);
        let local_bounds = Rect::from_min_size(Pos2::ZERO, bounds.size());

        self.layout_directory_recursive(tree, root_id, local_bounds, 0, palette, display_mode);
    }

    fn layout_directory_recursive(
        &mut self,
        tree: &ScanTree,
        dir_id: NodeId,
        bounds: Rect,
        depth: u8,
        palette: &Palette,
        display_mode: DisplayMode,
    ) {
        if self.primitives.len() >= MAX_TOTAL_PRIMITIVES
            || bounds.width() < 2.0
            || bounds.height() < 2.0
        {
            return;
        }

        let items = collect_dir_items(tree, dir_id, palette, display_mode);
        if items.is_empty() {
            return;
        }

        let tiles = compute_squarified_layout(&items, bounds);
        for tile in tiles {
            if self.primitives.len() >= MAX_TOTAL_PRIMITIVES {
                break;
            }
            let item = &items[tile.item_idx];
            let rect = tile.rect;
            if rect.width() < 1.5 || rect.height() < 1.5 {
                continue;
            }

            let can_recurse = item.is_dir
                && depth < MAX_RECURSION_DEPTH
                && rect.width() >= MIN_RECURSE_W
                && rect.height() >= MIN_RECURSE_H
                && item.node_id.is_some_and(|cid| {
                    tree.get(cid).is_some_and(|n| {
                        n.children.iter().any(|&gc| {
                            tree.get(gc)
                                .is_some_and(|c| node_weight(c, display_mode) > 0)
                        })
                    })
                });

            if can_recurse && let Some(cid) = item.node_id {
                let outer_rect = rect.shrink(1.5);
                let header_h = if depth == 0 { 17.0 } else { 15.0 };
                let header_rect =
                    Rect::from_min_size(outer_rect.min, Vec2::new(outer_rect.width(), header_h));
                let body_rect = Rect::from_min_max(
                    Pos2::new(outer_rect.left() + 2.0, header_rect.bottom() + 1.5),
                    Pos2::new(outer_rect.right() - 2.0, outer_rect.bottom() - 2.0),
                );

                if body_rect.width() >= 24.0 && body_rect.height() >= 18.0 {
                    self.primitives.push(RenderPrimitive::Container {
                        item: item.clone(),
                        outer_rect,
                        header_rect,
                        depth,
                    });
                    self.layout_directory_recursive(
                        tree,
                        cid,
                        body_rect,
                        depth + 1,
                        palette,
                        display_mode,
                    );
                    continue;
                }
            }

            self.primitives.push(RenderPrimitive::Leaf {
                item: item.clone(),
                rect,
            });
        }
    }
}

fn handle_tile_interaction(
    resp: &egui::Response,
    item: &TreemapItem,
    total_weight: u64,
    size_unit: SizeUnit,
    palette: &Palette,
    next_root: &mut Option<NodeId>,
    action: &mut TreemapAction,
) {
    if let Some(nid) = item.node_id {
        if resp.double_clicked() {
            if item.is_dir {
                *next_root = Some(nid);
                *action = TreemapAction::DrillDown(nid);
            } else {
                *action = TreemapAction::OpenInExplorer(nid);
            }
        } else if resp.clicked() {
            *action = TreemapAction::Select(nid);
        }

        resp.context_menu(|ui| {
            ui.set_min_width(170.0);
            if item.is_dir && ui.button("Drill Down").clicked() {
                *next_root = Some(nid);
                *action = TreemapAction::DrillDown(nid);
                ui.close_menu();
            }
            if ui.button("Open in Explorer").clicked() {
                *action = TreemapAction::OpenInExplorer(nid);
                ui.close_menu();
            }
            if ui.button("Copy Full Path").clicked() {
                *action = TreemapAction::CopyFullPath(nid);
                ui.close_menu();
            }
            if ui.button("Properties").clicked() {
                *action = TreemapAction::ShowProperties(nid);
                ui.close_menu();
            }
            ui.separator();
            if ui
                .button(RichText::new("Move to Recycle Bin...").color(palette.danger))
                .clicked()
            {
                *action = TreemapAction::RequestRecycleBin(nid);
                ui.close_menu();
            }
        });
    }

    if resp.hovered() {
        let pct = if total_weight > 0 {
            (item.weight as f64 / total_weight as f64 * 100.0) as f32
        } else {
            0.0
        };
        let kind_str = if item.node_id.is_none() {
            "Grouped small items"
        } else if item.is_dir {
            "Folder"
        } else {
            item.category.label()
        };
        let hint = if item.is_dir && item.node_id.is_some() {
            "\nClick to select  •  Double-click to drill down"
        } else {
            ""
        };
        resp.clone().on_hover_text(format!(
            "{} ({})\nSize: {}  •  Allocated: {}\nShare: {}  •  {} files, {} folders{}",
            item.label,
            kind_str,
            format_bytes(item.size, size_unit),
            format_bytes(item.allocated, size_unit),
            format_percent(pct),
            format_count(item.file_count),
            format_count(item.folder_count),
            hint,
        ));
    }
}

fn node_weight(node: &boughbyte::model::FsNode, display_mode: DisplayMode) -> u64 {
    match display_mode {
        DisplayMode::Size => node.size,
        DisplayMode::FileCount => node.file_count,
        DisplayMode::Allocated | DisplayMode::Percent => {
            if node.allocated > 0 {
                node.allocated
            } else {
                node.size
            }
        }
    }
}

fn collect_dir_items(
    tree: &ScanTree,
    dir_id: NodeId,
    palette: &Palette,
    display_mode: DisplayMode,
) -> Vec<TreemapItem> {
    let Some(dir) = tree.get(dir_id) else {
        return Vec::new();
    };

    let mut raw: Vec<TreemapItem> = Vec::with_capacity(dir.children.len());
    let mut total_weight = 0u64;

    for &cid in &dir.children {
        let Some(child) = tree.get(cid) else {
            continue;
        };
        let weight = node_weight(child, display_mode);
        if weight == 0 {
            continue;
        }
        total_weight = total_weight.saturating_add(weight);
        let category = file_category_for_name(&child.name, child.is_dir);
        let base = palette.category_color(category);
        let color = palette.shade_color(base, cid as u64);
        raw.push(TreemapItem {
            node_id: Some(cid),
            label: child.name.clone(),
            is_dir: child.is_dir,
            weight,
            size: child.size,
            allocated: child.allocated,
            file_count: child.file_count,
            folder_count: child.folder_count,
            category,
            color,
        });
    }

    if raw.is_empty() || total_weight == 0 {
        return Vec::new();
    }

    raw.sort_unstable_by_key(|a| std::cmp::Reverse(a.weight));

    let mut items: Vec<TreemapItem> = Vec::with_capacity(raw.len().min(MAX_CHILDREN_PER_LEVEL + 1));
    let mut other_weight = 0u64;
    let mut other_size = 0u64;
    let mut other_alloc = 0u64;
    let mut other_files = 0u64;
    let mut other_folders = 0u64;
    let mut other_count = 0usize;

    for item in raw {
        let share = item.weight as f64 / total_weight as f64;
        if items.len() < MAX_CHILDREN_PER_LEVEL && share >= MIN_WEIGHT_SHARE {
            items.push(item);
        } else {
            other_weight = other_weight.saturating_add(item.weight);
            other_size = other_size.saturating_add(item.size);
            other_alloc = other_alloc.saturating_add(item.allocated);
            other_files = other_files.saturating_add(item.file_count);
            other_folders = other_folders
                .saturating_add(item.folder_count)
                .saturating_add(u64::from(item.is_dir));
            other_count += 1;
        }
    }

    if other_count > 0 && other_weight > 0 {
        items.push(TreemapItem {
            node_id: None,
            label: format!("Other ({other_count})"),
            is_dir: false,
            weight: other_weight,
            size: other_size,
            allocated: other_alloc,
            file_count: other_files,
            folder_count: other_folders,
            category: FileCategory::Other,
            color: palette.category_color(FileCategory::Other),
        });
    }

    items
}

/// Computes a Bruls-Huizing-van Wijk squarified treemap layout for `items` (sorted descending by `weight`).
pub fn compute_squarified_layout(items: &[TreemapItem], bounds: Rect) -> Vec<TreemapTile> {
    if items.is_empty() || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return Vec::new();
    }

    let total_weight: f64 = items.iter().map(|i| i.weight as f64).sum();
    if total_weight <= 0.0 {
        return Vec::new();
    }

    let total_area = bounds.width() as f64 * bounds.height() as f64;
    let areas: Vec<(usize, f64)> = items
        .iter()
        .enumerate()
        .filter(|(_, it)| it.weight > 0)
        .map(|(idx, it)| (idx, (it.weight as f64 / total_weight) * total_area))
        .collect();

    let mut out = Vec::with_capacity(areas.len());
    let mut rem = bounds;
    let mut cursor = 0usize;

    while cursor < areas.len() && rem.width() > 0.5 && rem.height() > 0.5 {
        let short_side = (rem.width().min(rem.height()) as f64).max(1.0);
        let mut row: Vec<(usize, f64)> = vec![areas[cursor]];
        let mut row_sum = areas[cursor].1;
        cursor += 1;

        while cursor < areas.len() {
            let next = areas[cursor];
            let cur_worst = worst_aspect_ratio(&row, row_sum, short_side);
            let mut candidate = row.clone();
            candidate.push(next);
            let next_worst = worst_aspect_ratio(&candidate, row_sum + next.1, short_side);
            if next_worst <= cur_worst {
                row.push(next);
                row_sum += next.1;
                cursor += 1;
            } else {
                break;
            }
        }

        // Lay out `row` along the shorter side of `rem`
        let horizontal_strip = rem.width() >= rem.height();
        if horizontal_strip {
            let strip_w = ((row_sum / rem.height() as f64) as f32).min(rem.width());
            let mut y = rem.top();
            for (idx, area) in &row {
                let h = if strip_w > 0.0 {
                    ((*area / strip_w as f64) as f32).min(rem.bottom() - y)
                } else {
                    0.0
                };
                out.push(TreemapTile {
                    item_idx: *idx,
                    rect: Rect::from_min_size(
                        Pos2::new(rem.left(), y),
                        Vec2::new(strip_w, h.max(0.0)),
                    ),
                });
                y += h;
            }
            rem.min.x = (rem.min.x + strip_w).min(rem.max.x);
        } else {
            let strip_h = ((row_sum / rem.width() as f64) as f32).min(rem.height());
            let mut x = rem.left();
            for (idx, area) in &row {
                let w = if strip_h > 0.0 {
                    ((*area / strip_h as f64) as f32).min(rem.right() - x)
                } else {
                    0.0
                };
                out.push(TreemapTile {
                    item_idx: *idx,
                    rect: Rect::from_min_size(
                        Pos2::new(x, rem.top()),
                        Vec2::new(w.max(0.0), strip_h),
                    ),
                });
                x += w;
            }
            rem.min.y = (rem.min.y + strip_h).min(rem.max.y);
        }
    }

    out
}

fn worst_aspect_ratio(row: &[(usize, f64)], row_sum: f64, side: f64) -> f64 {
    if row.is_empty() || row_sum <= 0.0 || side <= 0.0 {
        return f64::INFINITY;
    }
    let s2 = row_sum * row_sum;
    let w2 = side * side;
    let mut min_a = f64::INFINITY;
    let mut max_a = 0.0f64;
    for &(_, a) in row {
        if a > 0.0 {
            min_a = min_a.min(a);
            max_a = max_a.max(a);
        }
    }
    if min_a <= 0.0 || !min_a.is_finite() {
        return f64::INFINITY;
    }
    ((w2 * max_a) / s2).max(s2 / (w2 * min_a))
}

fn brighten(c: Color32, delta: i16) -> Color32 {
    let shift = |v: u8| (v as i16 + delta).clamp(0, 255) as u8;
    Color32::from_rgb(shift(c.r()), shift(c.g()), shift(c.b()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use boughbyte::model::{FsNode, ScanStats};
    use std::path::PathBuf;

    fn dummy_item(weight: u64) -> TreemapItem {
        TreemapItem {
            node_id: Some(0),
            label: format!("item-{weight}"),
            is_dir: false,
            weight,
            size: weight,
            allocated: weight,
            file_count: 1,
            folder_count: 0,
            category: FileCategory::Other,
            color: Color32::GRAY,
        }
    }

    #[test]
    fn squarified_layout_covers_bounds_without_nans() {
        let items = vec![
            dummy_item(600),
            dummy_item(600),
            dummy_item(400),
            dummy_item(300),
            dummy_item(200),
            dummy_item(200),
            dummy_item(100),
        ];
        let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 400.0));
        let tiles = compute_squarified_layout(&items, bounds);
        assert_eq!(tiles.len(), items.len());

        let total_tile_area: f32 = tiles
            .iter()
            .map(|t| {
                assert!(t.rect.width().is_finite() && t.rect.height().is_finite());
                assert!(t.rect.width() >= 0.0 && t.rect.height() >= 0.0);
                t.rect.width() * t.rect.height()
            })
            .sum();
        let expected_area = bounds.width() * bounds.height();
        assert!((total_tile_area - expected_area).abs() < 2.0);
    }

    #[test]
    fn squarified_layout_handles_empty_and_zero_bounds() {
        let empty = compute_squarified_layout(
            &[],
            Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0)),
        );
        assert!(empty.is_empty());
        let zero = compute_squarified_layout(
            &[dummy_item(10)],
            Rect::from_min_size(Pos2::ZERO, Vec2::ZERO),
        );
        assert!(zero.is_empty());
    }

    #[test]
    fn nested_treemap_recurses_into_large_folders() {
        let mut tree = ScanTree::new(PathBuf::from("C:\\Test"), ScanStats::default());
        let dir_a = tree.add_node(
            tree.root,
            FsNode {
                id: 0,
                parent: None,
                name: "mingw64".to_string(),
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
            },
        );
        tree.add_node(
            dir_a,
            FsNode {
                id: 0,
                parent: None,
                name: "git.exe".to_string(),
                is_dir: false,
                size: 4_000_000,
                allocated: 4_000_000,
                file_count: 1,
                folder_count: 0,
                modified: 0,
                attributes: 0,
                is_reparse: false,
                is_cloud_offline: false,
                is_compressed: false,
                children: Vec::new(),
            },
        );
        tree.add_node(
            dir_a,
            FsNode {
                id: 0,
                parent: None,
                name: "libssl.dll".to_string(),
                is_dir: false,
                size: 2_000_000,
                allocated: 2_000_000,
                file_count: 1,
                folder_count: 0,
                modified: 0,
                attributes: 0,
                is_reparse: false,
                is_cloud_offline: false,
                is_compressed: false,
                children: Vec::new(),
            },
        );
        tree.recompute_aggregates();

        let mut view = TreemapView::default();
        let palette = Palette::for_mode(ThemeMode::Dark);
        view.rebuild_cache(
            &tree,
            tree.root,
            Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 500.0)),
            &palette,
            DisplayMode::Allocated,
        );

        let containers = view
            .primitives
            .iter()
            .filter(|p| matches!(p, RenderPrimitive::Container { .. }))
            .count();
        let leaves = view
            .primitives
            .iter()
            .filter(|p| matches!(p, RenderPrimitive::Leaf { .. }))
            .count();
        assert_eq!(containers, 1);
        assert_eq!(leaves, 2);
    }
}
