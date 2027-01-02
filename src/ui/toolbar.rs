use crate::ui::AppSettings;
use crate::ui::i18n::{AppLanguage, TextKey, tr};
use crate::ui::text::shape_for_display;
use crate::ui::theme::{
    Palette, ThemeMode, draw_chevron, draw_close_icon, draw_progress_bar, draw_search_icon,
    draw_shield_icon, toolbar_divider, truncate_middle,
};
use crate::ui::tree_view::VisibleColumns;
use boughbyte::model::{DriveInfo, ProgressSnapshot, SizeUnit, format_bytes, format_count};
use boughbyte::updater::UpdateStatus;
use egui::{
    Align, Color32, CornerRadius, Frame, Id, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub enum ToolbarAction {
    None,
    StartScan(PathBuf),
    ScanAllDisks,
    BrowseFolder,
    RefreshScan,
    StopScan,
    RunAsAdmin,
    SetSizeUnit(SizeUnit),
    ExpandToLevel(usize), // 0 = Collapse All, usize::MAX = Expand All
    ToggleGroupFiles,
    SetShowRightPanel(bool),
    OpenAiModelsModal,
    SetVisibleColumns(VisibleColumns),
    ResetColumnWidths,
    SetUiZoom(f32),
    SetEnableScanCache(bool),
    ClearScanCache,
    SetTheme(ThemeMode),
    SetLanguage(AppLanguage),
    SetExplorerContextMenu(bool),
    SetAlwaysRunAsAdmin(bool),
    ExportCsv,
    ExportJson,
    OpenAiAdvisor,
    OpenFeedback,
    CheckUpdates,
    ClearFilter,
}

pub struct ToolbarState<'a> {
    pub logo_tex: Option<&'a egui::TextureHandle>,
    pub drives: &'a [DriveInfo],
    pub current_target: Option<&'a Path>,
    pub is_all_disks: bool,
    pub is_scanning: bool,
    pub progress: Option<&'a ProgressSnapshot>,
    pub is_elevated: bool,
    pub size_unit: SizeUnit,
    pub group_files: bool,
    pub show_right_panel: bool,
    pub visible_columns: VisibleColumns,
    pub ui_zoom: f32,
    pub enable_scan_cache: bool,
    pub cache_bytes: u64,
    pub explorer_context_menu: bool,
    pub always_run_as_admin: bool,
    pub has_tree: bool,
    pub focus_filter: bool,
    pub theme_mode: ThemeMode,
    pub lang: AppLanguage,
    pub update_status: &'a UpdateStatus,
}

/// Computes how many drive chips fit inline in Row 1's left cluster and whether an overflow
/// `"Drives"` / `"+N"` dropdown button should be rendered.
pub(crate) fn compute_drive_chip_layout(
    left_w: f32,
    fixed_w: f32,
    drive_count: usize,
    chip_step_w: f32,
    overflow_btn_w: f32,
) -> (usize, bool) {
    if drive_count == 0 {
        return (0, false);
    }
    let max_inline = drive_count.min(4);
    if drive_count <= 4 && fixed_w + (drive_count as f32) * chip_step_w <= left_w {
        return (drive_count, false);
    }
    let avail_for_chips = (left_w - fixed_w - overflow_btn_w).max(0.0);
    let fit = (avail_for_chips / chip_step_w).floor().max(0.0) as usize;
    let inline = fit.min(max_inline).min(drive_count.saturating_sub(1));
    (inline, true)
}

/// Computes Row 2's fluid Search/Filter box width (`210.0` at `>= 960px`, smoothly shrinking
/// down to `120.0` as logical width tightens under zoom).
pub(crate) fn compute_search_box_width(avail_w: f32) -> f32 {
    if avail_w >= 960.0 {
        210.0
    } else {
        let t = ((avail_w - 600.0) / (960.0 - 600.0)).clamp(0.0, 1.0);
        120.0 + t * (210.0 - 120.0)
    }
}

/// Computes strictly disjoint left & right rects for a toolbar row with a guaranteed gap.
pub(crate) fn split_disjoint_row(row_rect: Rect, right_w: f32, gap: f32) -> (Rect, Rect) {
    let total_w = row_rect.width().max(1.0);
    let clamped_right = right_w.min((total_w - gap - 80.0).max(80.0)).min(total_w);
    let left_w = (total_w - clamped_right - gap).max(0.0);
    let left_rect = Rect::from_min_size(row_rect.min, Vec2::new(left_w, row_rect.height()));
    let right_rect = Rect::from_min_size(
        Pos2::new(row_rect.right() - clamped_right, row_rect.top()),
        Vec2::new(clamped_right, row_rect.height()),
    );
    (left_rect, right_rect)
}

pub fn show_toolbar(
    ui: &mut Ui,
    palette: &Palette,
    state: &ToolbarState<'_>,
    filter_text: &mut String,
) -> ToolbarAction {
    let mut action = ToolbarAction::None;

    // Row 1: Top Header / Action Bar (strictly disjoint clipped left & right clusters)
    Frame::NONE
        .fill(palette.bg_toolbar)
        .inner_margin(Margin::symmetric(12, 7))
        .show(ui, |ui| {
            let avail_w = ui.available_width().max(1.0);
            let (row_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, 28.0), Sense::hover());

            let compact_admin = avail_w < 1050.0;
            let admin_w = if state.is_elevated || compact_admin {
                72.0
            } else {
                112.0
            };
            let upd_w = if matches!(state.update_status, UpdateStatus::Checking) {
                90.0
            } else {
                74.0
            };
            let compact_ai = avail_w < 960.0;
            let ai_w = if compact_ai { 46.0 } else { 88.0 };
            let feedback_w = 80.0;
            let view_w = 68.0;
            let right_w =
                ai_w + 6.0 + view_w + 6.0 + feedback_w + 6.0 + admin_w + 6.0 + upd_w;
            let (left_rect, right_rect) = split_disjoint_row(row_rect, right_w, 10.0);

            // ── Left Cluster (disjoint + clipped) ──
            let left_w = left_rect.width();
            let sp = if left_w < 680.0 { 5.0 } else { 6.0 };
            let compact_brand = left_w < 540.0;
            let brand_w = if compact_brand { 24.0 } else { 102.0 };
            let all_disks_w = if !state.drives.is_empty() {
                72.0 + sp
            } else {
                0.0
            };
            let scan_btn_w = if state.is_scanning { 56.0 } else { 66.0 };
            let fixed_left_w =
                brand_w + sp + 7.0 + sp + all_disks_w + 74.0 + sp + 7.0 + sp + scan_btn_w;
            let (inline_count, show_drive_overflow) = compute_drive_chip_layout(
                left_w,
                fixed_left_w,
                state.drives.len(),
                62.0 + sp,
                58.0 + sp,
            );

            let mut left_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(left_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            left_ui.set_clip_rect(left_rect.intersect(ui.clip_rect()));
            left_ui.spacing_mut().item_spacing.x = sp;

            // Brand emblem + wordmark (or compact icon-only when ultra-tight)
            draw_brand_mark(&mut left_ui, state.logo_tex, palette, compact_brand);
            toolbar_divider(&mut left_ui, palette, 22.0);

            // All Disks (This PC) chip right before individual drive chips
            if !state.drives.is_empty()
                && all_disks_chip_button(
                    &mut left_ui,
                    state.is_all_disks,
                    state.drives.len(),
                    state.lang,
                    palette,
                )
            {
                action = ToolbarAction::ScanAllDisks;
            }

            // Responsive inline drive chips
            for drive in &state.drives[..inline_count] {
                let is_active = !state.is_all_disks
                    && state
                        .current_target
                        .map(|p| {
                            p.to_string_lossy()
                                .eq_ignore_ascii_case(&drive.path.to_string_lossy())
                        })
                        .unwrap_or(false);
                if drive_chip_button(&mut left_ui, drive, is_active, palette) {
                    action = ToolbarAction::StartScan(drive.path.clone());
                }
            }

            // Overflow dropdown ("Drives" if 0 inline, else "+N")
            if show_drive_overflow && inline_count < state.drives.len() {
                let overflow_label = if inline_count == 0 {
                    tr(state.lang, TextKey::Drives).into_owned()
                } else {
                    format!("+{}", state.drives.len() - inline_count)
                };
                left_ui.menu_button(
                    RichText::new(overflow_label)
                        .size(12.0)
                        .color(palette.text_secondary),
                    |ui| {
                        ui.set_min_width(220.0);
                        for drive in &state.drives[inline_count..] {
                            let label = if drive.label.is_empty() {
                                format!(
                                    "{} ({} free / {})",
                                    drive.path.display(),
                                    format_bytes(drive.free_bytes, SizeUnit::Auto),
                                    format_bytes(drive.total_bytes, SizeUnit::Auto)
                                )
                            } else {
                                format!(
                                    "{} {} ({} free)",
                                    drive.path.display(),
                                    shape_for_display(&drive.label),
                                    format_bytes(drive.free_bytes, SizeUnit::Auto)
                                )
                            };
                            if ui.button(label).clicked() {
                                action = ToolbarAction::StartScan(drive.path.clone());
                                ui.close_menu();
                            }
                        }
                    },
                );
            }

            // Browse...
            let browse_btn = egui::Button::new(
                RichText::new(tr(state.lang, TextKey::Browse).as_ref())
                    .size(12.2)
                    .color(palette.text_primary),
            )
            .fill(palette.bg_elevated)
            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
            .corner_radius(CornerRadius::same(6))
            .min_size(Vec2::new(0.0, 26.0));
            if left_ui
                .add(browse_btn)
                .on_hover_text("Choose any folder or network path to sync")
                .clicked()
            {
                action = ToolbarAction::BrowseFolder;
            }

            toolbar_divider(&mut left_ui, palette, 22.0);

            // Sync / Resync / Stop + optional live streaming telemetry when room permits
            if state.is_scanning {
                let stop_btn = egui::Button::new(
                    RichText::new(tr(state.lang, TextKey::Stop).as_ref())
                        .strong()
                        .size(12.0)
                        .color(Color32::WHITE),
                )
                .fill(palette.danger)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(6))
                .min_size(Vec2::new(56.0, 26.0));
                if left_ui
                    .add(stop_btn)
                    .on_hover_text("Stop the active sync")
                    .clicked()
                {
                    action = ToolbarAction::StopScan;
                }

                if let Some(snap) = state.progress
                    && left_ui.available_width() >= 140.0
                {
                    left_ui.add_space(4.0);
                    left_ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "{} files  •  {} folders  •  {}",
                                format_count(snap.files_scanned),
                                format_count(snap.dirs_scanned),
                                format_bytes(snap.bytes_scanned, SizeUnit::Auto),
                            ))
                            .monospace()
                            .size(11.5)
                            .color(palette.accent),
                        )
                        .truncate(),
                    );
                }
            } else {
                let label = if state.has_tree {
                    tr(state.lang, TextKey::Resync)
                } else {
                    tr(state.lang, TextKey::Sync)
                };
                let enabled = state.current_target.is_some() || state.is_all_disks;
                let scan_btn = egui::Button::new(
                    RichText::new(label.as_ref())
                        .strong()
                        .size(12.0)
                        .color(if enabled {
                            palette.accent_btn_fg
                        } else {
                            palette.text_muted
                        }),
                )
                .fill(if enabled {
                    palette.accent_btn_bg
                } else {
                    palette.bg_elevated
                })
                .stroke(if enabled {
                    Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.35))
                } else {
                    Stroke::new(1.0_f32, palette.border_subtle)
                })
                .corner_radius(CornerRadius::same(6))
                .min_size(Vec2::new(66.0, 26.0));
                if left_ui
                    .add_enabled(enabled, scan_btn)
                    .on_hover_text("Resync from disk (F5)")
                    .clicked()
                {
                    action = ToolbarAction::RefreshScan;
                }
            }

            // ── Right Cluster (strictly disjoint + clipped; L->R: [View] [Admin] [Updates]) ──
            let mut right_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(right_rect)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            right_ui.set_clip_rect(right_rect.intersect(ui.clip_rect()));
            right_ui.spacing_mut().item_spacing.x = 6.0;

            // Updates indicator
            let has_update = matches!(state.update_status, UpdateStatus::Available(_));
            let checking = matches!(state.update_status, UpdateStatus::Checking);
            let upd_text = if checking {
                tr(state.lang, TextKey::Checking)
            } else {
                tr(state.lang, TextKey::Updates)
            };
            let upd_btn = egui::Button::new(
                RichText::new(upd_text.as_ref())
                    .size(12.0)
                    .color(if has_update {
                        palette.accent
                    } else {
                        palette.text_secondary
                    }),
            )
            .fill(palette.bg_elevated)
            .stroke(Stroke::new(
                1.0_f32,
                if has_update {
                    palette.accent.gamma_multiply(0.75)
                } else {
                    palette.border_subtle
                },
            ))
            .corner_radius(CornerRadius::same(6))
            .min_size(Vec2::new(0.0, 26.0));
            let upd_resp = right_ui
                .add_enabled(!checking, upd_btn)
                .on_hover_text("Check GitHub Releases for BoughByte updates");
            if has_update {
                let dot_pos = Pos2::new(upd_resp.rect.right() - 4.5, upd_resp.rect.top() + 4.5);
                right_ui
                    .painter()
                    .circle_filled(dot_pos, 3.0, palette.accent);
            }
            if upd_resp.clicked() {
                action = ToolbarAction::CheckUpdates;
            }

            // Run as Admin button (compact "Admin" when narrow/zoomed) OR elevated Admin pill
            if !state.is_elevated {
                let (a_rect, a_resp) =
                    right_ui.allocate_exact_size(Vec2::new(admin_w, 26.0), Sense::click());
                let bg = if a_resp.hovered() {
                    palette.bg_row_hover
                } else {
                    palette.bg_elevated
                };
                right_ui
                    .painter()
                    .rect_filled(a_rect, CornerRadius::same(6), bg);
                right_ui.painter().rect_stroke(
                    a_rect,
                    CornerRadius::same(6),
                    Stroke::new(
                        1.0_f32,
                        if a_resp.hovered() {
                            palette.warning.gamma_multiply(0.8)
                        } else {
                            palette.border_subtle
                        },
                    ),
                    StrokeKind::Inside,
                );
                draw_shield_icon(
                    right_ui.painter(),
                    Pos2::new(a_rect.left() + 13.0, a_rect.center().y),
                    palette.warning,
                );
                let admin_lbl = if compact_admin {
                    tr(state.lang, TextKey::Admin)
                } else {
                    tr(state.lang, TextKey::RunAsAdmin)
                };
                right_ui.painter().text(
                    Pos2::new(a_rect.left() + 25.0, a_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    admin_lbl.as_ref(),
                    egui::FontId::proportional(11.6),
                    palette.text_secondary,
                );
                if a_resp
                    .on_hover_text(
                        "Restart elevated to unlock direct NTFS MFT scanning & read protected folders",
                    )
                    .clicked()
                {
                    action = ToolbarAction::RunAsAdmin;
                }
            } else {
                let (rect, resp) =
                    right_ui.allocate_exact_size(Vec2::new(admin_w, 26.0), Sense::hover());
                right_ui.painter().rect_filled(
                    rect,
                    CornerRadius::same(6),
                    palette.success.gamma_multiply(0.14),
                );
                right_ui.painter().rect_stroke(
                    rect,
                    CornerRadius::same(6),
                    Stroke::new(1.0_f32, palette.success.gamma_multiply(0.42)),
                    StrokeKind::Inside,
                );
                draw_shield_icon(
                    right_ui.painter(),
                    Pos2::new(rect.left() + 13.0, rect.center().y),
                    palette.success,
                );
                right_ui.painter().text(
                    Pos2::new(rect.left() + 24.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    tr(state.lang, TextKey::Admin).as_ref(),
                    egui::FontId::proportional(11.6),
                    palette.success,
                );
                resp.on_hover_text(
                    "Running with Administrator privileges (Direct NTFS MFT enabled)",
                );
            }

            // Feedback modal button (right-to-left placement -> visually between View and Admin)
            let feedback_btn = egui::Button::new(
                RichText::new(tr(state.lang, TextKey::Feedback).as_ref())
                    .size(12.0)
                    .color(palette.text_secondary),
            )
            .fill(palette.bg_elevated)
            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
            .corner_radius(CornerRadius::same(6))
            .min_size(Vec2::new(0.0, 26.0));
            if right_ui
                .add(feedback_btn)
                .on_hover_text("Report a bug or suggest a feature for BoughByte")
                .clicked()
            {
                action = ToolbarAction::OpenFeedback;
            }

            // View Dropdown Menu (Panels, Columns, Display, Language, Windows Integration)
            if let Some(view_act) = show_view_menu(&mut right_ui, palette, state) {
                action = view_act;
            }

            // AI Assistant toggle button (visually leftmost in right cluster)
            let ai_active = state.show_right_panel;
            let ai_label = if compact_ai {
                tr(state.lang, TextKey::AiShort)
            } else {
                tr(state.lang, TextKey::AiAdvisor)
            };
            let ai_btn = egui::Button::new(
                RichText::new(ai_label.as_ref())
                    .strong()
                    .size(11.8)
                    .color(if ai_active {
                        palette.accent_btn_fg
                    } else {
                        palette.accent
                    }),
            )
            .fill(if ai_active {
                palette.accent_btn_bg
            } else {
                palette.accent_soft
            })
            .stroke(Stroke::new(
                1.0_f32,
                palette.accent.gamma_multiply(if ai_active { 0.85 } else { 0.55 }),
            ))
            .corner_radius(CornerRadius::same(6))
            .min_size(Vec2::new(ai_w, 26.0));
            if right_ui
                .add(ai_btn)
                .on_hover_text(
                    "Open AI Disk Advisor (Safe Cleanup, Unused Files, Driver Recognition & Free AI Models)",
                )
                .clicked()
            {
                action = ToolbarAction::OpenAiAdvisor;
            }
        });

    draw_hairline(ui, palette.border_subtle);

    // Row 2: Minimal Path + Search/Filter Strip (strictly disjoint clipped left path + right search)
    Frame::NONE
        .fill(palette.bg_subbar)
        .inner_margin(Margin::symmetric(12, 4))
        .show(ui, |ui| {
            let avail_w = ui.available_width().max(1.0);
            let (row_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, 24.0), Sense::hover());

            let search_w = compute_search_box_width(avail_w);
            let (left_rect, right_rect) = split_disjoint_row(row_rect, search_w, 12.0);

            // ── Left Cluster: Crisp truncated Current Path ──
            let mut left_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(left_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            left_ui.set_clip_rect(left_rect.intersect(ui.clip_rect()));

            let target_display: Option<String> = if state.is_all_disks {
                Some(format!("This PC ({} Drives)", state.drives.len()))
            } else {
                state
                    .current_target
                    .map(|t| t.to_string_lossy().to_string())
            };
            if let Some(target_str) = target_display {
                let remaining_w = left_ui.available_width();
                if remaining_w >= 60.0 {
                    let max_chars = ((remaining_w - 8.0) / 6.4).clamp(12.0, 120.0) as usize;
                    let truncated = truncate_middle(&target_str, max_chars);
                    let shaped_short = shape_for_display(&truncated);
                    let shaped_full = shape_for_display(&target_str);
                    left_ui
                        .add(
                            egui::Label::new(
                                RichText::new(shaped_short.as_ref())
                                    .size(12.0)
                                    .color(palette.text_secondary),
                            )
                            .truncate(),
                        )
                        .on_hover_text(shaped_full.as_ref());
                }
            }

            // ── Right Cluster: Fluid Search / Filter box (disjoint + clipped) ──
            let mut right_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(right_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            right_ui.set_clip_rect(right_rect.intersect(ui.clip_rect()));
            let has_filter = !filter_text.is_empty();

            Frame::NONE
                .fill(palette.bg_input)
                .stroke(Stroke::new(
                    1.0_f32,
                    if has_filter {
                        palette.accent.gamma_multiply(0.75)
                    } else {
                        palette.border_subtle
                    },
                ))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(7, 2))
                .show(&mut right_ui, |ui| {
                    let inner_w = (right_rect.width() - 14.0).max(60.0);
                    ui.set_width(inner_w);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let (icon_r, _) =
                            ui.allocate_exact_size(Vec2::new(13.0, 18.0), Sense::hover());
                        draw_search_icon(
                            ui.painter(),
                            icon_r.center(),
                            if has_filter {
                                palette.accent
                            } else {
                                palette.text_muted
                            },
                        );

                        let clear_w = if has_filter { 21.0 } else { 0.0 };
                        let input_w = (inner_w - 13.0 - 5.0 - clear_w).max(40.0);
                        let hint = if right_rect.width() < 175.0 {
                            tr(state.lang, TextKey::FilterShortHint)
                        } else {
                            tr(state.lang, TextKey::SearchHint)
                        };

                        let filter_id = Id::new("toolbar_filter_input");
                        let edit = egui::TextEdit::singleline(filter_text)
                            .id(filter_id)
                            .frame(false)
                            .hint_text(
                                RichText::new(hint.as_ref())
                                    .size(12.0)
                                    .color(palette.text_muted),
                            )
                            .desired_width(input_w);
                        let resp = ui.add(edit);
                        if state.focus_filter {
                            resp.request_focus();
                        }
                        if resp.has_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Escape))
                            && has_filter
                        {
                            action = ToolbarAction::ClearFilter;
                        }

                        if has_filter {
                            let (clr_r, clr_resp) =
                                ui.allocate_exact_size(Vec2::new(16.0, 16.0), Sense::click());
                            if clr_resp.hovered() {
                                ui.painter().rect_filled(
                                    clr_r,
                                    CornerRadius::same(4),
                                    palette.bg_row_hover,
                                );
                            }
                            draw_close_icon(
                                ui.painter(),
                                clr_r.center(),
                                3.2,
                                if clr_resp.hovered() {
                                    palette.text_primary
                                } else {
                                    palette.text_muted
                                },
                            );
                            if clr_resp.on_hover_text("Clear filter (Esc)").clicked() {
                                action = ToolbarAction::ClearFilter;
                            }
                        }
                    });
                });
        });

    draw_hairline(ui, palette.border_subtle);
    action
}

fn show_view_menu(
    ui: &mut Ui,
    palette: &Palette,
    state: &ToolbarState<'_>,
) -> Option<ToolbarAction> {
    let mut action: Option<ToolbarAction> = None;
    let lang = state.lang;

    let popup_id = ui.make_persistent_id("boughbyte_view_menu_popover");
    let is_open = ui.memory(|m| m.is_popup_open(popup_id));

    // Sleek matching 26px toolbar trigger button with crisp down chevron
    let label_str = tr(lang, TextKey::View);
    let galley = ui.painter().layout_no_wrap(
        label_str.into_owned(),
        egui::FontId::proportional(12.0),
        if is_open {
            palette.accent
        } else {
            palette.text_primary
        },
    );
    let btn_w = (galley.size().x + 28.0).max(62.0);
    let (btn_rect, btn_resp) = ui.allocate_exact_size(Vec2::new(btn_w, 26.0), Sense::click());
    if btn_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let btn_bg = if is_open {
        palette.accent_soft
    } else if btn_resp.hovered() {
        palette.bg_row_hover
    } else {
        palette.bg_elevated
    };
    let btn_border = if is_open {
        palette.accent.gamma_multiply(0.75)
    } else if btn_resp.hovered() {
        palette.border_strong
    } else {
        palette.border_subtle
    };
    ui.painter()
        .rect_filled(btn_rect, CornerRadius::same(6), btn_bg);
    ui.painter().rect_stroke(
        btn_rect,
        CornerRadius::same(6),
        Stroke::new(1.0_f32, btn_border),
        StrokeKind::Inside,
    );
    let text_pos = Pos2::new(
        btn_rect.left() + 9.0,
        btn_rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(
        text_pos,
        galley,
        if is_open {
            palette.accent
        } else {
            palette.text_primary
        },
    );
    draw_chevron(
        ui.painter(),
        Pos2::new(btn_rect.right() - 10.5, btn_rect.center().y + 0.5),
        true,
        if is_open {
            palette.accent
        } else {
            palette.text_muted
        },
    );

    if btn_resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }

    let cols_open_id = ui.make_persistent_id("boughbyte_view_cols_expanded");
    let mut close_now = false;

    egui::popup::popup_below_widget(
        ui,
        popup_id,
        &btn_resp,
        egui::popup::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            let panel_w = 296.0;
            ui.set_min_width(panel_w);
            ui.set_max_width(panel_w);
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);

            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                close_now = true;
            }

            // ── Card 1: Appearance & Language ──
            view_group_card(ui, palette, |ui| {
                // Theme segmented control
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tr(lang, TextKey::Theme).as_ref().trim_end_matches(':'))
                            .size(12.0)
                            .color(palette.text_secondary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        Frame::NONE
                            .fill(palette.bg_canvas)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::same(2))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    if mode_pill_btn(
                                        ui,
                                        tr(lang, TextKey::Dark).as_ref(),
                                        state.theme_mode == ThemeMode::Dark,
                                        palette,
                                    ) {
                                        action = Some(ToolbarAction::SetTheme(ThemeMode::Dark));
                                    }
                                    if mode_pill_btn(
                                        ui,
                                        tr(lang, TextKey::Light).as_ref(),
                                        state.theme_mode == ThemeMode::Light,
                                        palette,
                                    ) {
                                        action = Some(ToolbarAction::SetTheme(ThemeMode::Light));
                                    }
                                });
                            });
                    });
                });

                // Zoom segmented control
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tr(lang, TextKey::Zoom).as_ref().trim_end_matches(':'))
                            .size(12.0)
                            .color(palette.text_secondary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        Frame::NONE
                            .fill(palette.bg_canvas)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::same(2))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    let minus = egui::Button::new(
                                        RichText::new("−")
                                            .strong()
                                            .size(12.0)
                                            .color(palette.text_primary),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(4))
                                    .min_size(Vec2::new(24.0, 20.0));
                                    if ui
                                        .add_enabled(
                                            state.ui_zoom > AppSettings::MIN_UI_ZOOM + 0.005,
                                            minus,
                                        )
                                        .on_hover_text("Ctrl+-")
                                        .clicked()
                                    {
                                        action = Some(ToolbarAction::SetUiZoom(
                                            state.ui_zoom - AppSettings::UI_ZOOM_KEY_STEP,
                                        ));
                                    }

                                    let pct = egui::Button::new(
                                        RichText::new(format!("{:.0}%", state.ui_zoom * 100.0))
                                            .monospace()
                                            .size(11.4)
                                            .color(if (state.ui_zoom - 1.0).abs() < 0.005 {
                                                palette.text_primary
                                            } else {
                                                palette.accent
                                            }),
                                    )
                                    .fill(palette.bg_elevated)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(4))
                                    .min_size(Vec2::new(48.0, 20.0));
                                    if ui.add(pct).on_hover_text("Reset 100% (Ctrl+0)").clicked() {
                                        action = Some(ToolbarAction::SetUiZoom(1.0));
                                    }

                                    let plus = egui::Button::new(
                                        RichText::new("+")
                                            .strong()
                                            .size(12.0)
                                            .color(palette.text_primary),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(4))
                                    .min_size(Vec2::new(24.0, 20.0));
                                    if ui
                                        .add_enabled(
                                            state.ui_zoom < AppSettings::MAX_UI_ZOOM - 0.005,
                                            plus,
                                        )
                                        .on_hover_text("Ctrl++")
                                        .clicked()
                                    {
                                        action = Some(ToolbarAction::SetUiZoom(
                                            state.ui_zoom + AppSettings::UI_ZOOM_KEY_STEP,
                                        ));
                                    }
                                });
                            });
                    });
                });

                // Language picker row
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tr(lang, TextKey::Language).as_ref())
                            .size(12.0)
                            .color(palette.text_secondary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let current_lang = shape_for_display(lang.native_name());
                        egui::ComboBox::from_id_salt("view_menu_lang_combo")
                            .width(136.0)
                            .selected_text(current_lang.as_ref())
                            .show_ui(ui, |ui| {
                                for l in AppLanguage::ALL {
                                    let display = shape_for_display(l.native_name());
                                    if ui
                                        .selectable_label(
                                            l == lang,
                                            format!("{}  ({})", display, l.code().to_uppercase()),
                                        )
                                        .clicked()
                                    {
                                        action = Some(ToolbarAction::SetLanguage(l));
                                    }
                                }
                            });
                    });
                });
            });

            // ── Card 2: Layout, Units, Expand & Columns ──
            view_group_card(ui, palette, |ui| {
                // AI Panel toggle + optional AI Models button on the same tidy row
                ui.horizontal(|ui| {
                    let mut show_panel = state.show_right_panel;
                    if ui
                        .checkbox(
                            &mut show_panel,
                            RichText::new(tr(lang, TextKey::AiAdvisor).as_ref()).size(12.0),
                        )
                        .changed()
                    {
                        action = Some(ToolbarAction::SetShowRightPanel(show_panel));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let models_btn = egui::Button::new(
                            RichText::new(tr(lang, TextKey::AiModelsMenu).as_ref())
                                .size(11.2)
                                .color(palette.accent),
                        )
                        .fill(palette.accent_soft)
                        .stroke(Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.45)))
                        .corner_radius(CornerRadius::same(5))
                        .min_size(Vec2::new(0.0, 21.0));
                        if ui.add(models_btn).clicked() {
                            action = Some(ToolbarAction::OpenAiModelsModal);
                            close_now = true;
                        }
                    });
                });

                let mut group = state.group_files;
                if ui
                    .checkbox(
                        &mut group,
                        RichText::new(tr(lang, TextKey::GroupFiles).as_ref()).size(12.0),
                    )
                    .changed()
                {
                    action = Some(ToolbarAction::ToggleGroupFiles);
                }

                // Inline 1-click Units segmented strip
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tr(lang, TextKey::Units).as_ref())
                            .size(11.8)
                            .color(palette.text_secondary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for u in SizeUnit::ALL.iter().copied().rev() {
                            if compact_seg_btn(ui, u.label(), u == state.size_unit, palette) {
                                action = Some(ToolbarAction::SetSizeUnit(u));
                            }
                        }
                    });
                });

                // Inline 1-click Tree Expand Level strip
                ui.add_enabled_ui(state.has_tree, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr(lang, TextKey::ExpandLevel).as_ref())
                                .size(11.8)
                                .color(palette.text_secondary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for (lbl, lvl) in [
                                ("−", 0usize),
                                ("+", usize::MAX),
                                ("3", 3),
                                ("2", 2),
                                ("1", 1),
                            ] {
                                let tip = match lvl {
                                    0 => tr(lang, TextKey::CollapseAll),
                                    usize::MAX => tr(lang, TextKey::ExpandAll),
                                    1 => tr(lang, TextKey::Level1),
                                    2 => tr(lang, TextKey::Level2),
                                    _ => tr(lang, TextKey::Level3),
                                };
                                let btn = egui::Button::new(
                                    RichText::new(lbl).size(11.2).color(palette.text_primary),
                                )
                                .fill(palette.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                .corner_radius(CornerRadius::same(4))
                                .min_size(Vec2::new(23.0, 20.0));
                                if ui.add(btn).on_hover_text(tip.as_ref()).clicked() {
                                    action = Some(ToolbarAction::ExpandToLevel(lvl));
                                    close_now = true;
                                }
                            }
                        });
                    });
                });

                // Inline collapsible Columns grid (no flaky hover submenu!)
                let mut cols_open = ui
                    .data(|d| d.get_temp::<bool>(cols_open_id))
                    .unwrap_or(false);
                let (hdr_rect, hdr_resp) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
                if hdr_resp.hovered() {
                    ui.painter()
                        .rect_filled(hdr_rect, CornerRadius::same(5), palette.bg_row_hover);
                }
                ui.painter().text(
                    Pos2::new(hdr_rect.left() + 4.0, hdr_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    tr(lang, TextKey::Columns).as_ref(),
                    egui::FontId::proportional(11.8),
                    palette.text_primary,
                );
                draw_chevron(
                    ui.painter(),
                    Pos2::new(hdr_rect.right() - 9.0, hdr_rect.center().y),
                    cols_open,
                    palette.text_muted,
                );
                if hdr_resp.clicked() {
                    cols_open = !cols_open;
                    ui.data_mut(|d| d.insert_temp(cols_open_id, cols_open));
                }

                if cols_open {
                    let mut cols = state.visible_columns;
                    let mut cols_changed = false;
                    egui::Grid::new("view_columns_grid")
                        .num_columns(2)
                        .spacing(Vec2::new(10.0, 4.0))
                        .show(ui, |ui| {
                            cols_changed |= ui
                                .checkbox(
                                    &mut cols.size,
                                    RichText::new(tr(lang, TextKey::ColSize).as_ref()).size(11.4),
                                )
                                .changed();
                            cols_changed |= ui
                                .checkbox(
                                    &mut cols.allocated,
                                    RichText::new(tr(lang, TextKey::ColAllocated).as_ref())
                                        .size(11.4),
                                )
                                .changed();
                            ui.end_row();

                            cols_changed |= ui
                                .checkbox(
                                    &mut cols.percent,
                                    RichText::new(tr(lang, TextKey::ColPercent).as_ref())
                                        .size(11.4),
                                )
                                .changed();
                            cols_changed |= ui
                                .checkbox(
                                    &mut cols.change,
                                    RichText::new(tr(lang, TextKey::ColChange).as_ref()).size(11.4),
                                )
                                .changed();
                            ui.end_row();

                            cols_changed |= ui
                                .checkbox(
                                    &mut cols.files,
                                    RichText::new(tr(lang, TextKey::ColFiles).as_ref()).size(11.4),
                                )
                                .changed();
                            cols_changed |= ui
                                .checkbox(
                                    &mut cols.folders,
                                    RichText::new(tr(lang, TextKey::ColFolders).as_ref())
                                        .size(11.4),
                                )
                                .changed();
                            ui.end_row();

                            cols_changed |= ui
                                .checkbox(
                                    &mut cols.modified,
                                    RichText::new(tr(lang, TextKey::ColModified).as_ref())
                                        .size(11.4),
                                )
                                .changed();
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(
                                            tr(lang, TextKey::ResetColumnWidths).as_ref(),
                                        )
                                        .size(10.8)
                                        .color(palette.text_secondary),
                                    )
                                    .fill(palette.bg_elevated)
                                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                    .corner_radius(CornerRadius::same(4)),
                                )
                                .clicked()
                            {
                                action = Some(ToolbarAction::ResetColumnWidths);
                                close_now = true;
                            }
                            ui.end_row();
                        });
                    if cols_changed {
                        action = Some(ToolbarAction::SetVisibleColumns(cols));
                    }
                }
            });

            // ── Card 3: Cache & Windows Integration ──
            view_group_card(ui, palette, |ui| {
                ui.horizontal(|ui| {
                    let mut cache_enabled = state.enable_scan_cache;
                    if ui
                        .checkbox(
                            &mut cache_enabled,
                            RichText::new(tr(lang, TextKey::ScanCache).as_ref()).size(12.0),
                        )
                        .on_hover_text(tr(lang, TextKey::EnableScanCache).as_ref())
                        .changed()
                    {
                        action = Some(ToolbarAction::SetEnableScanCache(cache_enabled));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let clear_lbl = if state.cache_bytes > 0 {
                            format!(
                                "{} ({})",
                                tr(lang, TextKey::AiChatClear),
                                format_bytes(state.cache_bytes, SizeUnit::Auto)
                            )
                        } else {
                            "0 B".to_string()
                        };
                        let clear_btn =
                            egui::Button::new(RichText::new(clear_lbl).size(11.0).color(
                                if state.cache_bytes > 0 {
                                    palette.text_secondary
                                } else {
                                    palette.text_muted
                                },
                            ))
                            .fill(palette.bg_elevated)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(5))
                            .min_size(Vec2::new(0.0, 21.0));
                        if ui
                            .add_enabled(state.cache_bytes > 0, clear_btn)
                            .on_hover_text(tr(lang, TextKey::ClearScanCache).as_ref())
                            .clicked()
                        {
                            action = Some(ToolbarAction::ClearScanCache);
                        }
                    });
                });

                let mut ctx_menu = state.explorer_context_menu;
                if ui
                    .checkbox(
                        &mut ctx_menu,
                        RichText::new(tr(lang, TextKey::ExplorerContextMenu).as_ref()).size(11.8),
                    )
                    .changed()
                {
                    action = Some(ToolbarAction::SetExplorerContextMenu(ctx_menu));
                }

                let mut always_admin = state.always_run_as_admin;
                if ui
                    .checkbox(
                        &mut always_admin,
                        RichText::new(tr(lang, TextKey::AlwaysRunAsAdmin).as_ref()).size(11.8),
                    )
                    .changed()
                {
                    action = Some(ToolbarAction::SetAlwaysRunAsAdmin(always_admin));
                }
            });

            // ── Footer: Balanced 50/50 Export Row ──
            ui.add_enabled_ui(state.has_tree, |ui| {
                let half_w = ((panel_w - 6.0) * 0.5).max(80.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let csv_btn = egui::Button::new(
                        RichText::new(tr(lang, TextKey::ExportCsv).as_ref())
                            .size(11.6)
                            .color(if state.has_tree {
                                palette.text_primary
                            } else {
                                palette.text_muted
                            }),
                    )
                    .fill(palette.bg_panel)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(6))
                    .min_size(Vec2::new(half_w, 26.0));
                    if ui.add(csv_btn).clicked() {
                        action = Some(ToolbarAction::ExportCsv);
                        close_now = true;
                    }

                    let json_btn = egui::Button::new(
                        RichText::new(tr(lang, TextKey::ExportJson).as_ref())
                            .size(11.6)
                            .color(if state.has_tree {
                                palette.text_primary
                            } else {
                                palette.text_muted
                            }),
                    )
                    .fill(palette.bg_panel)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(6))
                    .min_size(Vec2::new(half_w, 26.0));
                    if ui.add(json_btn).clicked() {
                        action = Some(ToolbarAction::ExportJson);
                        close_now = true;
                    }
                });
            });
        },
    );

    if close_now {
        ui.memory_mut(|m| m.close_popup());
    }

    action
}

fn view_group_card(ui: &mut Ui, palette: &Palette, add_contents: impl FnOnce(&mut Ui)) {
    Frame::NONE
        .fill(palette.bg_panel)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            add_contents(ui);
        });
}

fn compact_seg_btn(ui: &mut Ui, label: &str, active: bool, palette: &Palette) -> bool {
    let btn = egui::Button::new(RichText::new(label).size(10.8).color(if active {
        palette.accent
    } else {
        palette.text_secondary
    }))
    .fill(if active {
        palette.accent_soft
    } else {
        palette.bg_elevated
    })
    .stroke(Stroke::new(
        1.0_f32,
        if active {
            palette.accent.gamma_multiply(0.55)
        } else {
            palette.border_subtle
        },
    ))
    .corner_radius(CornerRadius::same(4))
    .min_size(Vec2::new(0.0, 20.0));
    ui.add(btn).clicked()
}

fn draw_brand_mark(
    ui: &mut Ui,
    logo_tex: Option<&egui::TextureHandle>,
    palette: &Palette,
    compact_icon_only: bool,
) {
    let width = if compact_icon_only { 24.0 } else { 102.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::hover());
    let icon_rect = Rect::from_min_size(
        Pos2::new(rect.left(), rect.center().y - 11.0),
        Vec2::new(22.0, 22.0),
    );
    if let Some(tex) = logo_tex {
        ui.painter().image(
            tex.id(),
            icon_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        ui.painter()
            .rect_filled(icon_rect, CornerRadius::same(5), palette.accent);
    }
    if compact_icon_only {
        resp.on_hover_text("BoughByte Disk Space Analyzer");
    } else {
        ui.painter().text(
            Pos2::new(icon_rect.right() + 7.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            "BoughByte",
            egui::FontId::proportional(14.0),
            palette.text_primary,
        );
    }
}

fn all_disks_chip_button(
    ui: &mut Ui,
    active: bool,
    drive_count: usize,
    lang: AppLanguage,
    palette: &Palette,
) -> bool {
    let label = tr(lang, TextKey::AllDisks);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(76.0, 26.0), Sense::click());
    let bg = if active {
        palette.accent_soft
    } else if resp.hovered() {
        palette.bg_row_hover
    } else {
        palette.bg_elevated
    };
    let border = if active {
        palette.accent
    } else if resp.hovered() {
        palette.border_strong
    } else {
        palette.border_subtle
    };

    ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );

    // Crisp multi-bar mini icon + localized "All Disks" label
    let dot_col = if active {
        palette.accent
    } else {
        palette.text_secondary
    };
    let lx = rect.left() + 8.0;
    let cy = rect.center().y;
    for dy in [-3.5_f32, 0.0, 3.5] {
        let bar = Rect::from_min_size(Pos2::new(lx, cy + dy - 1.0), Vec2::new(7.0, 2.0));
        ui.painter()
            .rect_filled(bar, CornerRadius::same(1), dot_col);
    }

    let clip = Rect::from_min_max(
        Pos2::new(lx + 10.0, rect.top()),
        Pos2::new(rect.right() - 4.0, rect.bottom()),
    );
    ui.painter().with_clip_rect(clip).text(
        Pos2::new(lx + 11.0, cy),
        egui::Align2::LEFT_CENTER,
        label.as_ref(),
        egui::FontId::proportional(11.4),
        if active {
            palette.accent
        } else {
            palette.text_primary
        },
    );

    let tip = format!(
        "Sync all {drive_count} local drives simultaneously (This PC)\nShows unified directory tree, treemap, and analytics across all disks"
    );
    resp.on_hover_text(tip).clicked()
}

fn drive_chip_button(ui: &mut Ui, drive: &DriveInfo, active: bool, palette: &Palette) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(62.0, 26.0), Sense::click());
    let bg = if active {
        palette.accent_soft
    } else if resp.hovered() {
        palette.bg_row_hover
    } else {
        palette.bg_elevated
    };
    let border = if active {
        palette.accent
    } else if resp.hovered() {
        palette.border_strong
    } else {
        palette.border_subtle
    };

    ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );

    let label = format!("{}:\\", drive.letter);
    ui.painter().text(
        Pos2::new(rect.left() + 8.0, rect.top() + 8.5),
        egui::Align2::LEFT_CENTER,
        &label,
        egui::FontId::proportional(12.0),
        if active {
            palette.accent
        } else {
            palette.text_primary
        },
    );

    let frac = drive.used_fraction();
    ui.painter().text(
        Pos2::new(rect.right() - 7.0, rect.top() + 8.5),
        egui::Align2::RIGHT_CENTER,
        format!("{:.0}%", frac * 100.0),
        egui::FontId::proportional(10.0),
        palette.text_muted,
    );

    let bar_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 6.0, rect.bottom() - 6.0),
        Pos2::new(rect.right() - 6.0, rect.bottom() - 3.0),
    );
    let bar_color = if frac > 0.9 {
        palette.danger
    } else if frac > 0.78 {
        palette.warning
    } else {
        palette.accent
    };
    draw_progress_bar(
        ui.painter(),
        bar_rect,
        frac,
        bar_color,
        palette.bar_track,
        1.5,
    );

    let tip = if drive.label.is_empty() {
        format!(
            "{} ({})\nUsed: {} / {} ({:.1}%)\nFree: {}",
            drive.path.display(),
            drive.fs_name,
            format_bytes(drive.used_bytes(), SizeUnit::Auto),
            format_bytes(drive.total_bytes, SizeUnit::Auto),
            frac * 100.0,
            format_bytes(drive.free_bytes, SizeUnit::Auto),
        )
    } else {
        format!(
            "{} — {} ({})\nUsed: {} / {} ({:.1}%)\nFree: {}",
            drive.path.display(),
            shape_for_display(&drive.label),
            drive.fs_name,
            format_bytes(drive.used_bytes(), SizeUnit::Auto),
            format_bytes(drive.total_bytes, SizeUnit::Auto),
            frac * 100.0,
            format_bytes(drive.free_bytes, SizeUnit::Auto),
        )
    };

    resp.on_hover_text(tip).clicked()
}

fn mode_pill_btn(ui: &mut Ui, label: &str, active: bool, palette: &Palette) -> bool {
    let btn = egui::Button::new(RichText::new(label).size(11.8).color(if active {
        palette.accent
    } else {
        palette.text_secondary
    }))
    .fill(if active {
        palette.accent_soft
    } else {
        Color32::TRANSPARENT
    })
    .stroke(if active {
        Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.48))
    } else {
        Stroke::NONE
    })
    .corner_radius(CornerRadius::same(5))
    .min_size(Vec2::new(0.0, 21.0));
    ui.add(btn).clicked()
}

fn draw_hairline(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_rows_remain_disjoint_across_all_widths_and_zooms() {
        for win_w in [760.0_f32, 920.0, 1040.0, 1280.0, 1440.0, 1920.0] {
            for zoom in [0.80_f32, 1.0, 1.25, 1.45, 1.50] {
                let avail_w = (win_w / zoom - 24.0).max(240.0);
                let row_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(avail_w, 28.0));

                // Row 1 disjoint check (AI + View + Feedback + Admin + Updates)
                let compact_admin = avail_w < 1050.0;
                let admin_w = if compact_admin { 68.0 } else { 108.0 };
                let ai_w = if avail_w < 960.0 { 44.0 } else { 80.0 };
                let right_w = ai_w + 6.0 + 54.0 + 6.0 + 72.0 + 6.0 + admin_w + 6.0 + 66.0;
                let (l1, r1) = split_disjoint_row(row_rect, right_w, 10.0);
                assert!(
                    l1.right() + 9.9 <= r1.left(),
                    "Row 1 overlap at win_w={win_w} zoom={zoom}: left={l1:?} right={r1:?}"
                );

                // Row 2 disjoint check
                let search_w = compute_search_box_width(avail_w);
                assert!((120.0..=210.0).contains(&search_w));
                let (l2, r2) = split_disjoint_row(row_rect, search_w, 12.0);
                assert!(
                    l2.right() + 11.9 <= r2.left(),
                    "Row 2 overlap at win_w={win_w} zoom={zoom}: left={l2:?} right={r2:?}"
                );
            }
        }
    }

    #[test]
    fn drive_chip_layout_overflows_cleanly_as_width_shrinks() {
        // Plenty of room for 3 drives: all 3 inline, no overflow button.
        assert_eq!(
            compute_drive_chip_layout(720.0, 400.0, 3, 68.0, 64.0),
            (3, false)
        );
        // Tighter width at ~145% zoom with 4 drives: shows 2 inline + "+2" overflow.
        assert_eq!(
            compute_drive_chip_layout(620.0, 410.0, 4, 68.0, 64.0),
            (2, true)
        );
        // Very tight width: collapses all drives into a single "Drives" dropdown.
        assert_eq!(
            compute_drive_chip_layout(450.0, 400.0, 3, 68.0, 64.0),
            (0, true)
        );
        // More than 4 drives always caps inline at <= 4 with overflow dropdown.
        assert_eq!(
            compute_drive_chip_layout(1200.0, 400.0, 6, 68.0, 64.0),
            (4, true)
        );
        // Zero drives renders nothing.
        assert_eq!(
            compute_drive_chip_layout(800.0, 400.0, 0, 68.0, 64.0),
            (0, false)
        );
    }
}
