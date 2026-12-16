use crate::ui::text::shape_for_display;
use crate::ui::theme::{Palette, draw_badge, draw_progress_bar, toolbar_divider};
use boughbyte::model::{
    ProgressSnapshot, ScanEngineKind, ScanTree, SizeUnit, format_bytes, format_count,
    format_duration_ms,
};
use egui::{
    Align, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect, RichText, Sense, Ui, Vec2,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusBarAction {
    None,
    RunAsAdmin,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CacheStatus {
    #[default]
    None,
    CheckingChanges,
    UpToDateUsn {
        elapsed_ms: u64,
    },
    SyncedUsn {
        changed_dirs: usize,
        elapsed_ms: u64,
    },
    RefreshingInBackground,
}

impl CacheStatus {
    pub fn badge_label(&self) -> Option<String> {
        match self {
            CacheStatus::None => None,
            CacheStatus::CheckingChanges => Some("Cached • Checking changes...".to_string()),
            CacheStatus::UpToDateUsn { elapsed_ms } => {
                Some(format!("Up to date • USN ({elapsed_ms} ms)"))
            }
            CacheStatus::SyncedUsn {
                changed_dirs,
                elapsed_ms,
            } => {
                let noun = if *changed_dirs == 1 {
                    "folder"
                } else {
                    "folders"
                };
                Some(format!(
                    "Synced {} {noun} • USN ({elapsed_ms} ms)",
                    format_count(*changed_dirs as u64)
                ))
            }
            CacheStatus::RefreshingInBackground => Some("Cached • Refreshing...".to_string()),
        }
    }

    pub fn is_verified(&self) -> bool {
        matches!(
            self,
            CacheStatus::UpToDateUsn { .. } | CacheStatus::SyncedUsn { .. }
        )
    }
}

pub fn show_status_bar(
    ui: &mut Ui,
    palette: &Palette,
    tree: Option<&ScanTree>,
    is_scanning: bool,
    progress: Option<&ProgressSnapshot>,
    cache_status: &CacheStatus,
    is_elevated: bool,
) -> StatusBarAction {
    let mut action = StatusBarAction::None;

    // Top 1px border
    let (line_rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .rect_filled(line_rect, CornerRadius::ZERO, palette.border_subtle);

    Frame::NONE
        .fill(palette.bg_toolbar)
        .inner_margin(Margin::symmetric(12, 5))
        .show(ui, |ui| {
            let avail_w = ui.available_width().max(1.0);
            let (row_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, 20.0), Sense::hover());

            if is_scanning {
                let mut scan_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(row_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                scan_ui.set_clip_rect(row_rect.intersect(ui.clip_rect()));
                scan_ui.spacing_mut().item_spacing.x = 6.0;

                if let Some(label) = cache_status.badge_label() {
                    draw_badge(
                        &mut scan_ui,
                        &label,
                        palette.bg_badge,
                        palette.text_secondary,
                        Some(palette.border_subtle),
                    );
                }
                if let Some(snap) = progress {
                    scan_ui.label(
                        RichText::new("Scanning")
                            .strong()
                            .size(11.5)
                            .color(palette.accent),
                    );
                    scan_ui.label(
                        RichText::new(format!(
                            "{} files  •  {} folders  •  {}",
                            format_count(snap.files_scanned),
                            format_count(snap.dirs_scanned),
                            format_bytes(snap.bytes_scanned, SizeUnit::Auto),
                        ))
                        .monospace()
                        .size(11.5)
                        .color(palette.text_primary),
                    );
                    if !snap.current_path.is_empty() && scan_ui.available_width() >= 90.0 {
                        toolbar_divider(&mut scan_ui, palette, 14.0);
                        let max_chars =
                            ((scan_ui.available_width() / 6.2) as usize).clamp(16, 120);
                        let truncated =
                            crate::ui::theme::truncate_middle(&snap.current_path, max_chars);
                        let shaped = shape_for_display(&truncated);
                        scan_ui.add(
                            egui::Label::new(
                                RichText::new(shaped.as_ref())
                                    .size(11.5)
                                    .color(palette.text_muted),
                            )
                            .truncate(),
                        );
                    }
                } else {
                    scan_ui.label(
                        RichText::new("Starting scan...")
                            .size(11.5)
                            .color(palette.text_secondary),
                    );
                }
                return;
            }

            let Some(tree) = tree else {
                let mut ready_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(row_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                ready_ui.set_clip_rect(row_rect.intersect(ui.clip_rect()));
                ready_ui.add(
                    egui::Label::new(
                        RichText::new("Ready — Select a drive or folder to start scanning.")
                            .size(11.5)
                            .color(palette.text_muted),
                    )
                    .truncate(),
                );
                return;
            };

            let stats = &tree.stats;
            let root = tree.root_node();

            // Measure Segment 4 (right-aligned File System & Cluster Size) and allocate strictly
            // disjoint clipped left & right regions so overlap is impossible at any zoom.
            let fs_label = if stats.fs_name.is_empty() {
                format!(
                    "{} clusters",
                    format_bytes(stats.cluster_size, SizeUnit::Auto)
                )
            } else {
                format!(
                    "{}  •  {} clusters",
                    stats.fs_name,
                    format_bytes(stats.cluster_size, SizeUnit::Auto)
                )
            };
            let measured_fs_w = ui.fonts(|f| {
                f.layout_no_wrap(
                    fs_label.clone(),
                    FontId::proportional(11.5),
                    palette.text_secondary,
                )
                .size()
                .x
            }) + 6.0;
            let gap = 10.0;
            let right_w = measured_fs_w.clamp(80.0, (avail_w * 0.34).max(80.0));
            let left_w = (avail_w - right_w - gap).max(120.0);
            let left_rect = Rect::from_min_size(row_rect.min, Vec2::new(left_w, row_rect.height()));
            let right_rect = Rect::from_min_size(
                Pos2::new(row_rect.right() - right_w, row_rect.top()),
                Vec2::new(right_w, row_rect.height()),
            );

            // ── Left Region (strictly disjoint + clipped) ──
            let mut left_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(left_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            left_ui.set_clip_rect(left_rect.intersect(ui.clip_rect()));
            left_ui.spacing_mut().item_spacing.x = 6.0;

            // ── Segment 1: Drive Free / Total space ──
            if stats.drive_total_bytes > 0 {
                let used = stats.drive_total_bytes.saturating_sub(stats.drive_free_bytes);
                let frac = (used as f64 / stats.drive_total_bytes as f64).clamp(0.0, 1.0) as f32;
                let (bar_rect, _) =
                    left_ui.allocate_exact_size(Vec2::new(48.0, 7.0), Sense::hover());
                let bar_col = if frac > 0.9 {
                    palette.danger
                } else if frac > 0.78 {
                    palette.warning
                } else {
                    palette.accent
                };
                draw_progress_bar(
                    left_ui.painter(),
                    bar_rect,
                    frac,
                    bar_col,
                    palette.bar_track,
                    3.0,
                );

                left_ui.label(
                    RichText::new(format!(
                        "Free {} / {}",
                        format_bytes(stats.drive_free_bytes, SizeUnit::Auto),
                        format_bytes(stats.drive_total_bytes, SizeUnit::Auto),
                    ))
                    .size(11.5)
                    .color(palette.text_secondary),
                );
            } else {
                left_ui.label(
                    RichText::new(format!(
                        "Scanned {}",
                        format_bytes(root.allocated, SizeUnit::Auto)
                    ))
                    .size(11.5)
                    .color(palette.text_secondary),
                );
            }

            toolbar_divider(&mut left_ui, palette, 14.0);

            // ── Segment 2: Files & Folders + Elapsed + Engine Badge ──
            left_ui.label(
                RichText::new(format!(
                    "{} files  •  {} folders  •  {}",
                    format_count(root.file_count),
                    format_count(root.folder_count),
                    format_duration_ms(stats.elapsed_ms),
                ))
                .size(11.5)
                .color(palette.text_primary),
            );

            if left_ui.available_width() >= 76.0 {
                let (badge_bg, badge_fg, badge_border) = match stats.engine {
                    ScanEngineKind::NtfsMft => (
                        palette.badge_mft_bg,
                        palette.badge_mft_fg,
                        Some(palette.badge_mft_border),
                    ),
                    ScanEngineKind::ParallelWin32 => (
                        palette.badge_win32_bg,
                        palette.badge_win32_fg,
                        Some(palette.badge_win32_border),
                    ),
                };
                draw_badge(&mut left_ui, stats.engine.label(), badge_bg, badge_fg, badge_border);
            }

            if let Some(label) = cache_status.badge_label()
                && left_ui.available_width() >= 110.0
            {
                let (c_bg, c_fg, c_border) = if cache_status.is_verified() {
                    (
                        palette.badge_mft_bg,
                        palette.badge_mft_fg,
                        Some(palette.badge_mft_border),
                    )
                } else {
                    (
                        palette.bg_badge,
                        palette.text_secondary,
                        Some(palette.border_subtle),
                    )
                };
                draw_badge(&mut left_ui, &label, c_bg, c_fg, c_border);
            }

            // ── Segment 3: Access-Denied / Skipped count (clickable for Admin) ──
            if left_ui.available_width() >= 72.0 {
                toolbar_divider(&mut left_ui, palette, 14.0);
                if stats.error_count > 0 {
                    let err_text = if is_elevated {
                        format!("{} skipped", format_count(stats.error_count))
                    } else if left_ui.available_width() < 185.0 {
                        format!("{} denied", format_count(stats.error_count))
                    } else {
                        format!(
                            "{} access denied (Run as Admin)",
                            format_count(stats.error_count)
                        )
                    };
                    let btn = left_ui.add(
                        egui::Button::new(
                            RichText::new(err_text)
                                .size(11.5)
                                .color(palette.warning),
                        )
                        .frame(false),
                    );
                    if !is_elevated
                        && btn
                            .on_hover_text(
                                "Click to restart BoughByte as Administrator for full NTFS MFT access",
                            )
                            .clicked()
                    {
                        action = StatusBarAction::RunAsAdmin;
                    }
                } else {
                    left_ui.label(
                        RichText::new("0 skipped")
                            .size(11.5)
                            .color(palette.text_muted),
                    );
                }
            }

            // ── Segment 4 (strictly disjoint + clipped right region) ──
            let mut right_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(right_rect)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            right_ui.set_clip_rect(right_rect.intersect(ui.clip_rect()));
            right_ui.add(
                egui::Label::new(
                    RichText::new(fs_label)
                        .size(11.5)
                        .color(palette.text_secondary),
                )
                .truncate(),
            );
        });

    action
}
