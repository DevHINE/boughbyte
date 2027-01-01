use crate::ui::i18n::{AppLanguage, TextKey, age_bucket_label, tr};
use crate::ui::text::shape_for_display;
use crate::ui::theme::{
    Palette, compact_tabular_font, draw_file_icon, draw_progress_bar, file_category_for_ext,
    file_category_for_name, truncate_middle,
};
use boughbyte::model::{
    DisplayMode, NodeId, ScanAnalytics, SizeUnit, format_bytes, format_count, format_percent,
    format_timestamp,
};
use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, Ui,
    Vec2,
};

#[derive(Debug, Clone)]
pub enum ChartsAction {
    None,
    RevealInTree(NodeId),
    OpenInExplorer(NodeId),
    ShowNativeContextMenu(NodeId),
}

pub fn show_extensions_tab(
    ui: &mut Ui,
    analytics: &ScanAnalytics,
    is_partial: bool,
    palette: &Palette,
    lang: AppLanguage,
    display_mode: DisplayMode,
    size_unit: SizeUnit,
) {
    if analytics.extensions.is_empty() {
        let msg = if is_partial {
            tr(lang, TextKey::CalculatingBreakdown)
        } else {
            tr(lang, TextKey::NoExtData)
        };
        empty_chart_placeholder(ui, palette, msg.as_ref());
        return;
    }

    let use_size = display_mode == DisplayMode::Size;
    let max_val = analytics
        .extensions
        .iter()
        .map(|e| if use_size { e.size } else { e.allocated })
        .max()
        .unwrap_or(1)
        .max(1);

    egui::ScrollArea::vertical()
        .id_salt("extensions_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    // Top 10 Horizontal Bar Chart
                    ui.label(
                        RichText::new(tr(lang, TextKey::TopFileTypes).as_ref())
                            .strong()
                            .size(13.0)
                            .color(palette.text_primary),
                    );
                    ui.add_space(6.0);

                    let top_n = analytics.extensions.len().min(10);
                    let chart_w = ui.available_width();
                    for ext in &analytics.extensions[..top_n] {
                        let cat = file_category_for_ext(ext.extension.trim_start_matches('.'));
                        let bar_col = palette.category_color(cat);
                        let val = if use_size { ext.size } else { ext.allocated };
                        let frac = (val as f64 / max_val as f64).clamp(0.0, 1.0) as f32;

                        let (row_rect, resp) =
                            ui.allocate_exact_size(Vec2::new(chart_w, 22.0), Sense::hover());
                        if resp.hovered() {
                            ui.painter().rect_filled(
                                row_rect,
                                CornerRadius::same(4),
                                palette.bg_row_hover,
                            );
                        }

                        // Color swatch
                        let dot = Rect::from_min_size(
                            Pos2::new(row_rect.left() + 4.0, row_rect.center().y - 4.0),
                            Vec2::new(8.0, 8.0),
                        );
                        ui.painter()
                            .rect_filled(dot, CornerRadius::same(2), bar_col);

                        // Extension label
                        let ext_label = if ext.extension.is_empty() {
                            "(no ext)".to_string()
                        } else {
                            ext.extension.clone()
                        };
                        let shaped_ext = shape_for_display(&ext_label);
                        ui.painter().text(
                            Pos2::new(row_rect.left() + 18.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            shaped_ext.as_ref(),
                            FontId::monospace(11.5),
                            palette.text_primary,
                        );

                        // Horizontal bar
                        let bar_left = row_rect.left() + 92.0;
                        let bar_right = (row_rect.right() - 128.0).max(bar_left + 32.0);
                        let bar_rect = Rect::from_min_max(
                            Pos2::new(bar_left, row_rect.center().y - 5.0),
                            Pos2::new(bar_right, row_rect.center().y + 5.0),
                        );
                        draw_progress_bar(
                            ui.painter(),
                            bar_rect,
                            frac,
                            bar_col,
                            palette.bar_track,
                            3.0,
                        );

                        // Value + percentage on right
                        ui.painter().text(
                            Pos2::new(row_rect.right() - 50.0, row_rect.center().y),
                            Align2::RIGHT_CENTER,
                            format_bytes(val, size_unit),
                            compact_tabular_font(),
                            palette.text_primary,
                        );
                        ui.painter().text(
                            Pos2::new(row_rect.right() - 4.0, row_rect.center().y),
                            Align2::RIGHT_CENTER,
                            format_percent(ext.percent),
                            compact_tabular_font(),
                            palette.text_muted,
                        );

                        resp.on_hover_text(format!(
                            "{} ({})\nSize: {}  •  Allocated: {}\nFiles: {}  •  Share: {}",
                            shaped_ext,
                            cat.label(),
                            format_bytes(ext.size, size_unit),
                            format_bytes(ext.allocated, size_unit),
                            format_count(ext.file_count),
                            format_percent(ext.percent),
                        ));
                    }

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(8.0);

                    // Full Ranked Table
                    ui.label(
                        RichText::new(format!(
                            "{} ({})",
                            tr(lang, TextKey::AllExtensions),
                            format_count(analytics.extensions.len() as u64)
                        ))
                        .strong()
                        .size(12.5)
                        .color(palette.text_primary),
                    );
                    ui.add_space(4.0);

                    let w = ui.available_width();
                    let w_pct = 54.0;
                    let w_files = 66.0;
                    let w_alloc = 84.0;
                    let w_size = 84.0;
                    let w_ext = (w - w_pct - w_files - w_alloc - w_size).max(80.0);

                    // Header row
                    let (hdr_rect, _) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::hover());
                    ui.painter()
                        .rect_filled(hdr_rect, CornerRadius::same(4), palette.bg_header);
                    let hdr_font = FontId::proportional(11.5);
                    ui.painter().text(
                        Pos2::new(hdr_rect.left() + 8.0, hdr_rect.center().y),
                        Align2::LEFT_CENTER,
                        tr(lang, TextKey::Extension).as_ref(),
                        hdr_font.clone(),
                        palette.text_secondary,
                    );
                    let x_size = hdr_rect.left() + w_ext + w_size - 6.0;
                    let x_alloc = hdr_rect.left() + w_ext + w_size + w_alloc - 6.0;
                    let x_files = hdr_rect.left() + w_ext + w_size + w_alloc + w_files - 6.0;
                    let x_pct = hdr_rect.right() - 6.0;
                    for (x, key) in [
                        (x_size, TextKey::ColSize),
                        (x_alloc, TextKey::ColAllocated),
                        (x_files, TextKey::ColFiles),
                        (x_pct, TextKey::Share),
                    ] {
                        ui.painter().text(
                            Pos2::new(x, hdr_rect.center().y),
                            Align2::RIGHT_CENTER,
                            tr(lang, key).as_ref(),
                            hdr_font.clone(),
                            palette.text_secondary,
                        );
                    }

                    let tab_font = compact_tabular_font();
                    for (idx, ext) in analytics.extensions.iter().take(200).enumerate() {
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::hover());
                        if resp.hovered() {
                            ui.painter()
                                .rect_filled(r, CornerRadius::ZERO, palette.bg_row_hover);
                        } else if idx % 2 == 1 {
                            ui.painter()
                                .rect_filled(r, CornerRadius::ZERO, palette.bg_row_alt);
                        }

                        let cat = file_category_for_ext(ext.extension.trim_start_matches('.'));
                        let dot = Rect::from_min_size(
                            Pos2::new(r.left() + 8.0, r.center().y - 3.5),
                            Vec2::new(7.0, 7.0),
                        );
                        ui.painter().rect_filled(
                            dot,
                            CornerRadius::same(2),
                            palette.category_color(cat),
                        );

                        let label = if ext.extension.is_empty() {
                            "(no ext)"
                        } else {
                            ext.extension.as_str()
                        };
                        let shaped_label = shape_for_display(label);
                        ui.painter().text(
                            Pos2::new(r.left() + 20.0, r.center().y),
                            Align2::LEFT_CENTER,
                            shaped_label.as_ref(),
                            tab_font.clone(),
                            palette.text_primary,
                        );
                        ui.painter().text(
                            Pos2::new(x_size, r.center().y),
                            Align2::RIGHT_CENTER,
                            format_bytes(ext.size, size_unit),
                            tab_font.clone(),
                            palette.text_secondary,
                        );
                        ui.painter().text(
                            Pos2::new(x_alloc, r.center().y),
                            Align2::RIGHT_CENTER,
                            format_bytes(ext.allocated, size_unit),
                            tab_font.clone(),
                            palette.text_primary,
                        );
                        ui.painter().text(
                            Pos2::new(x_files, r.center().y),
                            Align2::RIGHT_CENTER,
                            format_count(ext.file_count),
                            tab_font.clone(),
                            palette.text_secondary,
                        );
                        ui.painter().text(
                            Pos2::new(x_pct, r.center().y),
                            Align2::RIGHT_CENTER,
                            format_percent(ext.percent),
                            tab_font.clone(),
                            palette.text_muted,
                        );
                    }
                });
        });
}

pub fn show_top_files_tab(
    ui: &mut Ui,
    analytics: &ScanAnalytics,
    is_partial: bool,
    palette: &Palette,
    lang: AppLanguage,
    size_unit: SizeUnit,
) -> ChartsAction {
    let mut action = ChartsAction::None;

    if analytics.top_files.is_empty() {
        let msg = if is_partial {
            tr(lang, TextKey::CalculatingBreakdown)
        } else {
            tr(lang, TextKey::NoFilesFound)
        };
        empty_chart_placeholder(ui, palette, msg.as_ref());
        return action;
    }

    let total_w = ui.available_width();
    let w_rank = 32.0;
    let w_mod = if total_w >= 560.0 { 134.0 } else { 0.0 };
    let w_alloc = 84.0;
    let w_size = 84.0;
    let w_name = (total_w - w_rank - w_size - w_alloc - w_mod).max(120.0);

    // Sticky header
    let (hdr_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, 26.0), Sense::hover());
    ui.painter()
        .rect_filled(hdr_rect, CornerRadius::ZERO, palette.bg_header);
    ui.painter().line_segment(
        [
            Pos2::new(hdr_rect.left(), hdr_rect.bottom()),
            Pos2::new(hdr_rect.right(), hdr_rect.bottom()),
        ],
        Stroke::new(1.0_f32, palette.border_subtle),
    );
    let hdr_font = FontId::proportional(11.5);
    ui.painter().text(
        Pos2::new(hdr_rect.left() + 10.0, hdr_rect.center().y),
        Align2::LEFT_CENTER,
        "#",
        hdr_font.clone(),
        palette.text_muted,
    );
    ui.painter().text(
        Pos2::new(hdr_rect.left() + w_rank + 4.0, hdr_rect.center().y),
        Align2::LEFT_CENTER,
        tr(lang, TextKey::File).as_ref(),
        hdr_font.clone(),
        palette.text_secondary,
    );
    let x_size = hdr_rect.left() + w_rank + w_name + w_size - 8.0;
    let x_alloc = hdr_rect.left() + w_rank + w_name + w_size + w_alloc - 8.0;
    let x_mod = hdr_rect.right() - 8.0;
    ui.painter().text(
        Pos2::new(x_size, hdr_rect.center().y),
        Align2::RIGHT_CENTER,
        tr(lang, TextKey::ColSize).as_ref(),
        hdr_font.clone(),
        palette.text_secondary,
    );
    ui.painter().text(
        Pos2::new(x_alloc, hdr_rect.center().y),
        Align2::RIGHT_CENTER,
        tr(lang, TextKey::ColAllocated).as_ref(),
        hdr_font.clone(),
        palette.accent,
    );
    if w_mod > 0.0 {
        ui.painter().text(
            Pos2::new(x_mod, hdr_rect.center().y),
            Align2::RIGHT_CENTER,
            tr(lang, TextKey::ColModified).as_ref(),
            hdr_font,
            palette.text_secondary,
        );
    }

    let row_h = 34.0;
    let tab_font = compact_tabular_font();

    egui::ScrollArea::vertical()
        .id_salt("top_files_scroll")
        .auto_shrink([false, false])
        .show_rows(ui, row_h, analytics.top_files.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for idx in range {
                let entry = &analytics.top_files[idx];
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(total_w, row_h), Sense::click());

                if resp.hovered() {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::ZERO, palette.bg_row_hover);
                } else if idx % 2 == 1 {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::ZERO, palette.bg_row_alt);
                }

                // Rank
                ui.painter().text(
                    Pos2::new(rect.left() + 10.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    format!("{}", idx + 1),
                    tab_font.clone(),
                    palette.text_muted,
                );

                // File icon
                let icon_rect = Rect::from_min_size(
                    Pos2::new(rect.left() + w_rank + 2.0, rect.top() + 5.0),
                    Vec2::new(14.0, 24.0),
                );
                let cat = file_category_for_name(&entry.name, false);
                draw_file_icon(
                    ui.painter(),
                    icon_rect,
                    palette.category_color(cat),
                    palette.bg_panel,
                );

                // Name + Parent path clipped cleanly
                let text_left = icon_rect.right() + 6.0;
                let text_clip = Rect::from_min_max(
                    Pos2::new(text_left, rect.top()),
                    Pos2::new(rect.left() + w_rank + w_name - 6.0, rect.bottom()),
                );
                let clip_painter = ui.painter().with_clip_rect(text_clip);
                let shaped_name = shape_for_display(&entry.name);
                clip_painter.text(
                    Pos2::new(text_left, rect.top() + 10.5),
                    Align2::LEFT_CENTER,
                    shaped_name.as_ref(),
                    FontId::proportional(12.2),
                    palette.text_primary,
                );
                let parent_display = entry
                    .full_path
                    .parent()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default();
                let max_chars = ((text_clip.width() / 6.2) as usize).max(16);
                let truncated_parent = truncate_middle(&parent_display, max_chars);
                let shaped_parent = shape_for_display(&truncated_parent);
                clip_painter.text(
                    Pos2::new(text_left, rect.top() + 24.0),
                    Align2::LEFT_CENTER,
                    shaped_parent.as_ref(),
                    FontId::proportional(10.5),
                    palette.text_muted,
                );

                // Size / Allocated / Modified
                ui.painter().text(
                    Pos2::new(x_size, rect.center().y),
                    Align2::RIGHT_CENTER,
                    format_bytes(entry.size, size_unit),
                    tab_font.clone(),
                    palette.text_secondary,
                );
                ui.painter().text(
                    Pos2::new(x_alloc, rect.center().y),
                    Align2::RIGHT_CENTER,
                    format_bytes(entry.allocated, size_unit),
                    tab_font.clone(),
                    palette.text_primary,
                );
                if w_mod > 0.0 {
                    ui.painter().text(
                        Pos2::new(x_mod, rect.center().y),
                        Align2::RIGHT_CENTER,
                        format_timestamp(entry.modified),
                        tab_font.clone(),
                        palette.text_muted,
                    );
                }

                let nid = entry.node_id;
                if resp.double_clicked() {
                    action = ChartsAction::OpenInExplorer(nid);
                } else if resp.clicked() {
                    action = ChartsAction::RevealInTree(nid);
                } else if resp.secondary_clicked() {
                    action = ChartsAction::ShowNativeContextMenu(nid);
                }

                let full_path_str = entry.full_path.to_string_lossy();
                resp.on_hover_text(format!(
                    "{}\nSize: {}  •  Allocated: {}\nModified: {}\nClick to locate in tree  •  Right-click for Windows menu",
                    shape_for_display(&full_path_str),
                    format_bytes(entry.size, size_unit),
                    format_bytes(entry.allocated, size_unit),
                    format_timestamp(entry.modified),
                ));
            }
        });

    action
}

pub fn show_file_ages_tab(
    ui: &mut Ui,
    analytics: &ScanAnalytics,
    is_partial: bool,
    palette: &Palette,
    lang: AppLanguage,
    display_mode: DisplayMode,
    size_unit: SizeUnit,
) {
    let use_size = display_mode == DisplayMode::Size;
    let total_files: u64 = analytics.age_buckets.iter().map(|b| b.file_count).sum();
    if total_files == 0 {
        let msg = if is_partial {
            tr(lang, TextKey::CalculatingBreakdown)
        } else {
            tr(lang, TextKey::NoAgeData)
        };
        empty_chart_placeholder(ui, palette, msg.as_ref());
        return;
    }

    let max_val = analytics
        .age_buckets
        .iter()
        .map(|b| if use_size { b.size } else { b.allocated })
        .max()
        .unwrap_or(1)
        .max(1);

    // Subtle cool-to-warm age ramp (fresh teal -> sky -> slate -> amber)
    let bucket_colors: [Color32; 7] = [
        Color32::from_rgb(45, 212, 191),
        Color32::from_rgb(56, 189, 248),
        Color32::from_rgb(59, 130, 246),
        Color32::from_rgb(99, 102, 241),
        Color32::from_rgb(139, 92, 246),
        Color32::from_rgb(217, 119, 6),
        Color32::from_rgb(239, 68, 68),
    ];

    egui::ScrollArea::vertical()
        .id_salt("file_ages_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(tr(lang, TextKey::SpaceByAge).as_ref())
                            .strong()
                            .size(13.0)
                            .color(palette.text_primary),
                    );
                    ui.add_space(8.0);

                    let w = ui.available_width();
                    for (idx, bucket) in analytics.age_buckets.iter().enumerate() {
                        let val = if use_size {
                            bucket.size
                        } else {
                            bucket.allocated
                        };
                        let frac = (val as f64 / max_val as f64).clamp(0.0, 1.0) as f32;
                        let col = bucket_colors[idx];

                        let (row_rect, resp) =
                            ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::hover());
                        if resp.hovered() {
                            ui.painter().rect_filled(
                                row_rect,
                                CornerRadius::same(4),
                                palette.bg_row_hover,
                            );
                        }

                        let bucket_lbl = age_bucket_label(lang, idx);
                        ui.painter().text(
                            Pos2::new(row_rect.left() + 6.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            bucket_lbl.as_ref(),
                            FontId::proportional(12.0),
                            palette.text_primary,
                        );

                        let bar_left = row_rect.left() + 94.0;
                        let bar_right = (row_rect.right() - 132.0).max(bar_left + 32.0);
                        let bar_rect = Rect::from_min_max(
                            Pos2::new(bar_left, row_rect.center().y - 6.0),
                            Pos2::new(bar_right, row_rect.center().y + 6.0),
                        );
                        draw_progress_bar(
                            ui.painter(),
                            bar_rect,
                            frac,
                            col,
                            palette.bar_track,
                            3.0,
                        );

                        ui.painter().text(
                            Pos2::new(row_rect.right() - 52.0, row_rect.center().y),
                            Align2::RIGHT_CENTER,
                            format_bytes(val, size_unit),
                            compact_tabular_font(),
                            palette.text_primary,
                        );
                        ui.painter().text(
                            Pos2::new(row_rect.right() - 6.0, row_rect.center().y),
                            Align2::RIGHT_CENTER,
                            format_percent(bucket.percent),
                            compact_tabular_font(),
                            palette.text_muted,
                        );

                        resp.on_hover_text(format!(
                            "Age: {}\nSize: {}  •  Allocated: {}\nFiles: {}  •  Share: {}",
                            bucket.label,
                            format_bytes(bucket.size, size_unit),
                            format_bytes(bucket.allocated, size_unit),
                            format_count(bucket.file_count),
                            format_percent(bucket.percent),
                        ));
                    }

                    ui.add_space(14.0);
                    ui.separator();
                    ui.add_space(8.0);

                    // Tabular summary
                    ui.label(
                        RichText::new(tr(lang, TextKey::DetailedBreakdown).as_ref())
                            .strong()
                            .size(12.5)
                            .color(palette.text_primary),
                    );
                    ui.add_space(4.0);

                    let w_pct = 56.0;
                    let w_files = 72.0;
                    let w_alloc = 86.0;
                    let w_size = 86.0;
                    let w_lbl = (w - w_pct - w_files - w_alloc - w_size).max(80.0);

                    let (hdr, _) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::hover());
                    ui.painter()
                        .rect_filled(hdr, CornerRadius::same(4), palette.bg_header);
                    let hdr_font = FontId::proportional(11.5);
                    ui.painter().text(
                        Pos2::new(hdr.left() + 8.0, hdr.center().y),
                        Align2::LEFT_CENTER,
                        tr(lang, TextKey::AgeBucket).as_ref(),
                        hdr_font.clone(),
                        palette.text_secondary,
                    );
                    let x_size = hdr.left() + w_lbl + w_size - 6.0;
                    let x_alloc = hdr.left() + w_lbl + w_size + w_alloc - 6.0;
                    let x_files = hdr.left() + w_lbl + w_size + w_alloc + w_files - 6.0;
                    let x_pct = hdr.right() - 6.0;
                    for (x, key) in [
                        (x_size, TextKey::ColSize),
                        (x_alloc, TextKey::ColAllocated),
                        (x_files, TextKey::ColFiles),
                        (x_pct, TextKey::Share),
                    ] {
                        ui.painter().text(
                            Pos2::new(x, hdr.center().y),
                            Align2::RIGHT_CENTER,
                            tr(lang, key).as_ref(),
                            hdr_font.clone(),
                            palette.text_secondary,
                        );
                    }

                    let tab_font = compact_tabular_font();
                    for (idx, bucket) in analytics.age_buckets.iter().enumerate() {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::hover());
                        if idx % 2 == 1 {
                            ui.painter()
                                .rect_filled(r, CornerRadius::ZERO, palette.bg_row_alt);
                        }
                        let dot = Rect::from_min_size(
                            Pos2::new(r.left() + 8.0, r.center().y - 3.5),
                            Vec2::new(7.0, 7.0),
                        );
                        ui.painter()
                            .rect_filled(dot, CornerRadius::same(2), bucket_colors[idx]);
                        ui.painter().text(
                            Pos2::new(r.left() + 20.0, r.center().y),
                            Align2::LEFT_CENTER,
                            age_bucket_label(lang, idx).as_ref(),
                            FontId::proportional(12.0),
                            palette.text_primary,
                        );
                        ui.painter().text(
                            Pos2::new(x_size, r.center().y),
                            Align2::RIGHT_CENTER,
                            format_bytes(bucket.size, size_unit),
                            tab_font.clone(),
                            palette.text_secondary,
                        );
                        ui.painter().text(
                            Pos2::new(x_alloc, r.center().y),
                            Align2::RIGHT_CENTER,
                            format_bytes(bucket.allocated, size_unit),
                            tab_font.clone(),
                            palette.text_primary,
                        );
                        ui.painter().text(
                            Pos2::new(x_files, r.center().y),
                            Align2::RIGHT_CENTER,
                            format_count(bucket.file_count),
                            tab_font.clone(),
                            palette.text_secondary,
                        );
                        ui.painter().text(
                            Pos2::new(x_pct, r.center().y),
                            Align2::RIGHT_CENTER,
                            format_percent(bucket.percent),
                            tab_font.clone(),
                            palette.text_muted,
                        );
                    }
                });
        });
}

fn empty_chart_placeholder(ui: &mut Ui, palette: &Palette, msg: &str) {
    ui.centered_and_justified(|ui| {
        ui.label(RichText::new(msg).size(13.0).color(palette.text_muted));
    });
}
