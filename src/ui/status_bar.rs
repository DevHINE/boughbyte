use crate::ui::i18n::{AppLanguage, TextKey, tr};
use crate::ui::text::shape_for_display;
use crate::ui::theme::{Palette, draw_badge, draw_progress_bar, toolbar_divider};
use crate::ui::tree_view::SelectionSummary;
use boughbyte::model::{
    ProgressSnapshot, ScanEngineKind, ScanTree, SizeUnit, format_bytes, format_count,
    format_duration_ms,
};
use egui::{
    Align, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusBarAction {
    None,
    RunAsAdmin,
    ToggleChangeColumn,
    ResetBaseline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionDiff {
    pub before_allocated: u64,
    pub after_allocated: u64,
    pub delta_allocated: i64,
    pub before_files: u64,
    pub after_files: u64,
    pub delta_files: i64,
    pub before_free: u64,
    pub after_free: u64,
}

impl SessionDiff {
    pub fn has_change(self) -> bool {
        self.delta_allocated != 0 || self.delta_files != 0
    }

    pub fn is_freed(self) -> bool {
        self.delta_allocated < 0 || (self.delta_allocated == 0 && self.delta_files < 0)
    }

    pub fn pill_label_lang(self, unit: SizeUnit, lang: AppLanguage) -> String {
        if self.delta_allocated < 0 {
            format!(
                "{} {}",
                tr(lang, TextKey::Freed),
                format_bytes(self.delta_allocated.unsigned_abs(), unit)
            )
        } else if self.delta_allocated > 0 {
            format!("+{}", format_bytes(self.delta_allocated as u64, unit))
        } else if self.delta_files < 0 {
            let n = self.delta_files.unsigned_abs();
            format!("{} {}", tr(lang, TextKey::Freed), format_count(n))
        } else if self.delta_files > 0 {
            let n = self.delta_files as u64;
            format!("+{}", format_count(n))
        } else {
            String::new()
        }
    }

    #[allow(dead_code)]
    pub fn pill_label(self, unit: SizeUnit) -> String {
        if self.delta_allocated < 0 {
            format!(
                "Freed {}",
                format_bytes(self.delta_allocated.unsigned_abs(), unit)
            )
        } else if self.delta_allocated > 0 {
            format!("+{}", format_bytes(self.delta_allocated as u64, unit))
        } else if self.delta_files < 0 {
            let n = self.delta_files.unsigned_abs();
            let noun = if n == 1 { "file" } else { "files" };
            format!("Freed {} {noun}", format_count(n))
        } else if self.delta_files > 0 {
            let n = self.delta_files as u64;
            let noun = if n == 1 { "file" } else { "files" };
            format!("+{} {noun}", format_count(n))
        } else {
            String::new()
        }
    }

    pub fn tooltip_text(self, unit: SizeUnit) -> String {
        let delta_bytes_str = if self.delta_allocated < 0 {
            format!(
                "-{}",
                format_bytes(self.delta_allocated.unsigned_abs(), unit)
            )
        } else if self.delta_allocated > 0 {
            format!("+{}", format_bytes(self.delta_allocated as u64, unit))
        } else {
            format_bytes(0, unit)
        };
        let delta_files_str = if self.delta_files < 0 {
            format!("-{}", format_count(self.delta_files.unsigned_abs()))
        } else if self.delta_files > 0 {
            format!("+{}", format_count(self.delta_files as u64))
        } else {
            "0".to_string()
        };
        let mut text = format!(
            "Before: {} ({} files)\nAfter:  {} ({} files)\nDifference: {} ({} files)",
            format_bytes(self.before_allocated, unit),
            format_count(self.before_files),
            format_bytes(self.after_allocated, unit),
            format_count(self.after_files),
            delta_bytes_str,
            delta_files_str,
        );
        if self.before_free > 0 && self.after_free > 0 && self.after_free != self.before_free {
            text.push_str(&format!(
                "\nDrive Free: {} -> {}",
                format_bytes(self.before_free, unit),
                format_bytes(self.after_free, unit),
            ));
        }
        text.push_str("\nClick to toggle Δ Change column or reset baseline");
        text
    }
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
    pub fn badge_label_lang(&self, lang: AppLanguage) -> Option<String> {
        match self {
            CacheStatus::None => None,
            CacheStatus::CheckingChanges => Some(tr(lang, TextKey::CachedChecking).into_owned()),
            CacheStatus::UpToDateUsn { elapsed_ms } => Some(format!(
                "{} ({elapsed_ms} ms)",
                tr(lang, TextKey::UpToDateUsn)
            )),
            CacheStatus::SyncedUsn {
                changed_dirs,
                elapsed_ms,
            } => Some(format!(
                "{} {} • USN ({elapsed_ms} ms)",
                tr(lang, TextKey::Sync),
                format_count(*changed_dirs as u64)
            )),
            CacheStatus::RefreshingInBackground => {
                Some(tr(lang, TextKey::CachedResyncing).into_owned())
            }
        }
    }

    #[allow(dead_code)]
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
            CacheStatus::RefreshingInBackground => Some("Cached • Resyncing...".to_string()),
        }
    }

    pub fn is_verified(&self) -> bool {
        matches!(
            self,
            CacheStatus::UpToDateUsn { .. } | CacheStatus::SyncedUsn { .. }
        )
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_status_bar(
    ui: &mut Ui,
    palette: &Palette,
    lang: AppLanguage,
    tree: Option<&ScanTree>,
    is_scanning: bool,
    progress: Option<&ProgressSnapshot>,
    cache_status: &CacheStatus,
    session_diff: Option<SessionDiff>,
    selection_summary: Option<SelectionSummary>,
    size_unit: SizeUnit,
    change_col_visible: bool,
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

                if let Some(label) = cache_status.badge_label_lang(lang) {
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
                        RichText::new(tr(lang, TextKey::Syncing).as_ref())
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
                        RichText::new("Starting sync...")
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
                        RichText::new(format!(
                            "{} — {}",
                            tr(lang, TextKey::Ready),
                            tr(lang, TextKey::SubtitleUser)
                        ))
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
                        "Synced {}",
                        format_bytes(root.allocated, SizeUnit::Auto)
                    ))
                    .size(11.5)
                    .color(palette.text_secondary),
                );
            }

            toolbar_divider(&mut left_ui, palette, 14.0);

            // ── Segment 2: Files & Folders + Elapsed + Multi-Select Pill + Before/After Diff Pill + Engine Badge ──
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

            if let Some(sel) = selection_summary.filter(|s| s.count > 0)
                && left_ui.available_width() >= 90.0
            {
                let sel_label = format!(
                    "{} {} • {}",
                    format_count(sel.count as u64),
                    tr(lang, TextKey::Selected),
                    format_bytes(sel.allocated, size_unit),
                );
                draw_badge(
                    &mut left_ui,
                    &sel_label,
                    palette.accent_soft,
                    palette.accent,
                    Some(palette.accent.gamma_multiply(0.45)),
                );
            }

            if let Some(diff) = session_diff.filter(|d| d.has_change())
                && left_ui.available_width() >= 68.0
            {
                let (pill_bg, pill_fg, pill_border) = if diff.is_freed() {
                    (
                        palette.badge_mft_bg,
                        palette.badge_mft_fg,
                        palette.badge_mft_border,
                    )
                } else {
                    (
                        palette.badge_amber_bg,
                        palette.badge_amber_fg,
                        palette.badge_amber_border,
                    )
                };
                let pill_text = diff.pill_label_lang(size_unit, lang);
                let galley = left_ui.painter().layout_no_wrap(
                    pill_text,
                    FontId::proportional(11.0),
                    pill_fg,
                );
                let pad = Vec2::new(7.0, 2.0);
                let size = galley.size() + pad * 2.0;
                let (pill_rect, pill_resp) = left_ui.allocate_exact_size(size, Sense::click());
                if pill_resp.hovered() {
                    left_ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                left_ui
                    .painter()
                    .rect_filled(pill_rect, CornerRadius::same(4), pill_bg);
                left_ui.painter().rect_stroke(
                    pill_rect,
                    CornerRadius::same(4),
                    Stroke::new(
                        1.0_f32,
                        if pill_resp.hovered() {
                            pill_fg
                        } else {
                            pill_border
                        },
                    ),
                    StrokeKind::Inside,
                );
                left_ui
                    .painter()
                    .galley(pill_rect.min + pad, galley, pill_fg);

                let popup_id = left_ui.make_persistent_id("session_diff_pill_popup");
                let tip_resp = pill_resp.on_hover_text(diff.tooltip_text(size_unit));
                if tip_resp.clicked() {
                    left_ui.memory_mut(|m| m.toggle_popup(popup_id));
                }

                egui::popup::popup_above_or_below_widget(
                    &left_ui,
                    popup_id,
                    &tip_resp,
                    egui::AboveOrBelow::Above,
                    egui::popup::PopupCloseBehavior::CloseOnClickOutside,
                    |ui| {
                        ui.set_min_width(205.0);
                        let toggle_lbl = if change_col_visible {
                            "Hide Δ Change column"
                        } else {
                            "Show Δ Change column"
                        };
                        if ui.button(toggle_lbl).clicked() {
                            action = StatusBarAction::ToggleChangeColumn;
                            ui.memory_mut(|m| m.close_popup());
                        }
                        if ui.button("Reset Before/After baseline").clicked() {
                            action = StatusBarAction::ResetBaseline;
                            ui.memory_mut(|m| m.close_popup());
                        }
                    },
                );
            }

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

            if let Some(label) = cache_status.badge_label_lang(lang)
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
                    let err_text = if is_elevated || left_ui.available_width() < 185.0 {
                        format!(
                            "{} {}",
                            format_count(stats.error_count),
                            tr(lang, TextKey::SkippedErrors)
                        )
                    } else {
                        format!(
                            "{} {} ({})",
                            format_count(stats.error_count),
                            tr(lang, TextKey::SkippedErrors),
                            tr(lang, TextKey::RunAsAdmin)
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
