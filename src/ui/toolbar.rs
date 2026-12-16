use crate::ui::theme::{
    Palette, ThemeMode, draw_progress_bar, draw_shield_icon, draw_theme_icon, toolbar_divider,
    truncate_middle,
};
use boughbyte::model::{
    DisplayMode, DriveInfo, ProgressSnapshot, SizeUnit, format_bytes, format_count,
};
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
    BrowseFolder,
    RefreshScan,
    StopScan,
    RunAsAdmin,
    SetDisplayMode(DisplayMode),
    SetSizeUnit(SizeUnit),
    ExpandToLevel(usize), // usize::MAX for All
    ToggleGroupFiles,
    ExportCsv,
    ExportJson,
    ToggleTheme,
    CheckUpdates,
    ClearFilter,
}

#[allow(clippy::too_many_arguments)]
pub fn show_toolbar(
    ui: &mut Ui,
    palette: &Palette,
    drives: &[DriveInfo],
    current_target: Option<&Path>,
    recent_paths: &[String],
    is_scanning: bool,
    progress: Option<&ProgressSnapshot>,
    is_elevated: bool,
    display_mode: DisplayMode,
    size_unit: SizeUnit,
    group_files: bool,
    has_tree: bool,
    filter_text: &mut String,
    focus_filter: bool,
    theme_mode: ThemeMode,
    update_status: &UpdateStatus,
) -> ToolbarAction {
    let mut action = ToolbarAction::None;

    // Row 1: Primary Target Picker, Scan Controls, System Utilities
    Frame::NONE
        .fill(palette.bg_toolbar)
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;

                // Compact brand mark
                draw_brand_mark(ui, palette);
                toolbar_divider(ui, palette, 22.0);

                // Drive buttons (show up to 4 inline; overflow in Drives dropdown)
                let inline_count = drives.len().min(4);
                for drive in &drives[..inline_count] {
                    let is_active = current_target
                        .map(|p| {
                            p.to_string_lossy()
                                .eq_ignore_ascii_case(&drive.path.to_string_lossy())
                        })
                        .unwrap_or(false);
                    if drive_chip_button(ui, drive, is_active, palette) {
                        action = ToolbarAction::StartScan(drive.path.clone());
                    }
                }

                if drives.len() > inline_count {
                    ui.menu_button(
                        RichText::new(format!("+{} Drives", drives.len() - inline_count))
                            .size(12.0),
                        |ui| {
                            for drive in &drives[inline_count..] {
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
                                        drive.label,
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

                // Browse Folder...
                let browse_btn = egui::Button::new(
                    RichText::new("Browse...")
                        .size(12.5)
                        .color(palette.text_primary),
                )
                .fill(palette.bg_elevated)
                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                .corner_radius(CornerRadius::same(5));
                if ui
                    .add(browse_btn)
                    .on_hover_text("Choose any folder or network path to analyze")
                    .clicked()
                {
                    action = ToolbarAction::BrowseFolder;
                }

                // Recent paths dropdown
                if !recent_paths.is_empty() {
                    ui.menu_button(
                        RichText::new("Recent")
                            .size(12.0)
                            .color(palette.text_secondary),
                        |ui| {
                            ui.set_min_width(240.0);
                            for path_str in recent_paths {
                                let display = truncate_middle(path_str, 46);
                                if ui.button(display).on_hover_text(path_str).clicked() {
                                    action = ToolbarAction::StartScan(PathBuf::from(path_str));
                                    ui.close_menu();
                                }
                            }
                        },
                    );
                }

                toolbar_divider(ui, palette, 22.0);

                // Scan / Refresh / Stop
                if is_scanning {
                    let stop_btn = egui::Button::new(
                        RichText::new("Stop")
                            .strong()
                            .size(12.0)
                            .color(Color32::WHITE),
                    )
                    .fill(palette.danger)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(5));
                    if ui.add(stop_btn).clicked() {
                        action = ToolbarAction::StopScan;
                    }

                    ui.add_space(4.0);
                    ui.spinner();
                    if let Some(snap) = progress {
                        ui.label(
                            RichText::new(format!(
                                "{} files  •  {}",
                                format_count(snap.files_scanned),
                                format_bytes(snap.bytes_scanned, SizeUnit::Auto),
                            ))
                            .monospace()
                            .size(12.0)
                            .color(palette.accent),
                        );
                    }
                } else {
                    let label = if has_tree { "Refresh" } else { "Scan" };
                    let enabled = current_target.is_some();
                    let scan_btn = egui::Button::new(
                        RichText::new(label)
                            .strong()
                            .size(12.0)
                            .color(if enabled {
                                palette.accent_text
                            } else {
                                palette.text_muted
                            }),
                    )
                    .fill(if enabled {
                        palette.accent
                    } else {
                        palette.bg_elevated
                    })
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(5));
                    if ui
                        .add_enabled(enabled, scan_btn)
                        .on_hover_text("Rescan current target (F5)")
                        .clicked()
                    {
                        action = ToolbarAction::RefreshScan;
                    }
                }

                // Right-aligned utilities: Run as Admin, Updates, Theme Toggle
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;

                    // Theme toggle button
                    let (t_rect, t_resp) =
                        ui.allocate_exact_size(Vec2::new(28.0, 26.0), Sense::click());
                    let t_bg = if t_resp.hovered() {
                        palette.bg_row_hover
                    } else {
                        palette.bg_elevated
                    };
                    ui.painter().rect_filled(t_rect, CornerRadius::same(5), t_bg);
                    ui.painter().rect_stroke(
                        t_rect,
                        CornerRadius::same(5),
                        Stroke::new(1.0_f32, palette.border_subtle),
                        StrokeKind::Inside,
                    );
                    draw_theme_icon(ui.painter(), t_rect.center(), theme_mode, palette.text_secondary);
                    let theme_tip = match theme_mode {
                        ThemeMode::Dark => "Switch to Light theme",
                        ThemeMode::Light => "Switch to Dark theme",
                    };
                    if t_resp.on_hover_text(theme_tip).clicked() {
                        action = ToolbarAction::ToggleTheme;
                    }

                    // Updates button (with accent indicator dot if update available)
                    let has_update = matches!(update_status, UpdateStatus::Available(_));
                    let checking = matches!(update_status, UpdateStatus::Checking);
                    let upd_text = if checking { "Checking..." } else { "Updates" };
                    let upd_btn = egui::Button::new(
                        RichText::new(upd_text)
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
                            palette.accent.gamma_multiply(0.7)
                        } else {
                            palette.border_subtle
                        },
                    ))
                    .corner_radius(CornerRadius::same(5));
                    let upd_resp = ui
                        .add_enabled(!checking, upd_btn)
                        .on_hover_text("Check GitHub Releases for BoughByte updates");
                    if has_update {
                        let dot_pos = Pos2::new(upd_resp.rect.right() - 4.0, upd_resp.rect.top() + 4.0);
                        ui.painter().circle_filled(dot_pos, 3.0, palette.accent);
                    }
                    if upd_resp.clicked() {
                        action = ToolbarAction::CheckUpdates;
                    }

                    // Run as Admin button (subtle shield, only when not elevated)
                    if !is_elevated {
                        let (a_rect, a_resp) =
                            ui.allocate_exact_size(Vec2::new(104.0, 26.0), Sense::click());
                        let bg = if a_resp.hovered() {
                            palette.bg_row_hover
                        } else {
                            palette.bg_elevated
                        };
                        ui.painter().rect_filled(a_rect, CornerRadius::same(5), bg);
                        ui.painter().rect_stroke(
                            a_rect,
                            CornerRadius::same(5),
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
                            ui.painter(),
                            Pos2::new(a_rect.left() + 13.0, a_rect.center().y),
                            palette.warning,
                        );
                        ui.painter().text(
                            Pos2::new(a_rect.left() + 24.0, a_rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            "Run as Admin",
                            egui::FontId::proportional(11.5),
                            palette.text_secondary,
                        );
                        if a_resp
                            .on_hover_text(
                                "Restart elevated to unlock direct NTFS MFT scanning & read protected system folders",
                            )
                            .clicked()
                        {
                            action = ToolbarAction::RunAsAdmin;
                        }
                    } else {
                        // Compact subtle Admin badge when elevated
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(66.0, 24.0), Sense::hover());
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(5),
                            palette.success.gamma_multiply(0.14),
                        );
                        ui.painter().rect_stroke(
                            rect,
                            CornerRadius::same(5),
                            Stroke::new(1.0_f32, palette.success.gamma_multiply(0.45)),
                            StrokeKind::Inside,
                        );
                        draw_shield_icon(
                            ui.painter(),
                            Pos2::new(rect.left() + 12.0, rect.center().y),
                            palette.success,
                        );
                        ui.painter().text(
                            Pos2::new(rect.left() + 22.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            "Admin",
                            egui::FontId::proportional(11.5),
                            palette.success,
                        );
                        resp.on_hover_text(
                            "Running with Administrator privileges (Direct NTFS MFT enabled)",
                        );
                    }
                });
            });
        });

    // 1px hairline between Row 1 and Row 2
    draw_hairline(ui, palette.border_subtle);

    // Row 2: Display Mode, Units, Expand Levels, Grouping, Export, Filter
    Frame::NONE
        .fill(palette.bg_subbar)
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;

                // Mode segmented buttons
                ui.label(RichText::new("View:").size(11.5).color(palette.text_muted));
                for mode in DisplayMode::ALL {
                    let active = mode == display_mode;
                    if segmented_btn(ui, mode.label(), active, palette) {
                        action = ToolbarAction::SetDisplayMode(mode);
                    }
                }

                toolbar_divider(ui, palette, 18.0);

                // Units selector
                ui.label(RichText::new("Units:").size(11.5).color(palette.text_muted));
                egui::ComboBox::from_id_salt("size_unit_combo")
                    .width(56.0)
                    .selected_text(RichText::new(size_unit.label()).size(12.0))
                    .show_ui(ui, |ui| {
                        for u in SizeUnit::ALL {
                            if ui.selectable_label(u == size_unit, u.label()).clicked() {
                                action = ToolbarAction::SetSizeUnit(u);
                            }
                        }
                    });

                toolbar_divider(ui, palette, 18.0);

                // Expand Level controls
                ui.label(
                    RichText::new("Expand:")
                        .size(11.5)
                        .color(palette.text_muted),
                );
                for (lbl, lvl) in [("1", 1usize), ("2", 2), ("3", 3), ("All", usize::MAX)] {
                    let btn = egui::Button::new(RichText::new(lbl).size(11.5).color(if has_tree {
                        palette.text_secondary
                    } else {
                        palette.text_muted
                    }))
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(4))
                    .min_size(Vec2::new(24.0, 21.0));
                    if ui
                        .add_enabled(has_tree, btn)
                        .on_hover_text(if lvl == usize::MAX {
                            "Expand all directories".to_string()
                        } else {
                            format!("Expand tree to depth {lvl}")
                        })
                        .clicked()
                    {
                        action = ToolbarAction::ExpandToLevel(lvl);
                    }
                }

                toolbar_divider(ui, palette, 18.0);

                // Group [N Files] toggle
                if segmented_btn(ui, "[Files]", group_files, palette) {
                    action = ToolbarAction::ToggleGroupFiles;
                }

                toolbar_divider(ui, palette, 18.0);

                // Export menu
                ui.add_enabled_ui(has_tree, |ui| {
                    ui.menu_button(
                        RichText::new("Export").size(12.0).color(if has_tree {
                            palette.text_secondary
                        } else {
                            palette.text_muted
                        }),
                        |ui| {
                            if ui.button("Export as CSV...").clicked() {
                                action = ToolbarAction::ExportCsv;
                                ui.close_menu();
                            }
                            if ui.button("Export as JSON...").clicked() {
                                action = ToolbarAction::ExportJson;
                                ui.close_menu();
                            }
                        },
                    );
                });

                // Right-aligned Search/Filter box
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let has_filter = !filter_text.is_empty();
                    if has_filter
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("x").size(12.0).color(palette.text_secondary),
                                )
                                .frame(false)
                                .min_size(Vec2::new(18.0, 20.0)),
                            )
                            .on_hover_text("Clear filter (Esc)")
                            .clicked()
                    {
                        action = ToolbarAction::ClearFilter;
                    }

                    let filter_id = Id::new("toolbar_filter_input");
                    let edit = egui::TextEdit::singleline(filter_text)
                        .id(filter_id)
                        .hint_text(
                            RichText::new("Filter files & folders... (Ctrl+F)")
                                .color(palette.text_muted),
                        )
                        .desired_width(210.0)
                        .margin(Margin::symmetric(8, 3));
                    let resp = ui.add(edit);
                    if focus_filter {
                        resp.request_focus();
                    }
                    if resp.has_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Escape))
                        && has_filter
                    {
                        action = ToolbarAction::ClearFilter;
                    }
                });
            });
        });

    draw_hairline(ui, palette.border_subtle);
    action
}

fn draw_brand_mark(ui: &mut Ui, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(92.0, 24.0), Sense::hover());
    let icon_rect = Rect::from_min_size(
        Pos2::new(rect.left(), rect.center().y - 8.0),
        Vec2::new(16.0, 16.0),
    );
    ui.painter()
        .rect_filled(icon_rect, CornerRadius::same(4), palette.accent);
    // Minimal geometric tree/branch emblem inside mark
    let dark = palette.accent_text;
    let cx = icon_rect.center().x;
    let cy = icon_rect.center().y;
    ui.painter().line_segment(
        [Pos2::new(cx, cy - 4.5), Pos2::new(cx, cy + 4.5)],
        Stroke::new(1.8_f32, dark),
    );
    ui.painter().line_segment(
        [Pos2::new(cx, cy + 0.5), Pos2::new(cx - 4.0, cy - 3.0)],
        Stroke::new(1.6_f32, dark),
    );
    ui.painter().line_segment(
        [Pos2::new(cx, cy - 1.0), Pos2::new(cx + 4.0, cy - 4.0)],
        Stroke::new(1.6_f32, dark),
    );
    ui.painter().text(
        Pos2::new(icon_rect.right() + 6.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "BoughByte",
        egui::FontId::proportional(13.5),
        palette.text_primary,
    );
}

fn drive_chip_button(ui: &mut Ui, drive: &DriveInfo, active: bool, palette: &Palette) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(58.0, 26.0), Sense::click());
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

    ui.painter().rect_filled(rect, CornerRadius::same(5), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );

    // Drive letter label (e.g. "C:\")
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

    // Used percentage text on right
    let frac = drive.used_fraction();
    ui.painter().text(
        Pos2::new(rect.right() - 6.0, rect.top() + 8.5),
        egui::Align2::RIGHT_CENTER,
        format!("{:.0}%", frac * 100.0),
        egui::FontId::proportional(10.0),
        palette.text_muted,
    );

    // Compact bottom usage bar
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
            drive.label,
            drive.fs_name,
            format_bytes(drive.used_bytes(), SizeUnit::Auto),
            format_bytes(drive.total_bytes, SizeUnit::Auto),
            frac * 100.0,
            format_bytes(drive.free_bytes, SizeUnit::Auto),
        )
    };

    resp.on_hover_text(tip).clicked()
}

fn segmented_btn(ui: &mut Ui, label: &str, active: bool, palette: &Palette) -> bool {
    let btn = egui::Button::new(RichText::new(label).size(11.5).color(if active {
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
            palette.accent.gamma_multiply(0.8)
        } else {
            palette.border_subtle
        },
    ))
    .corner_radius(CornerRadius::same(4))
    .min_size(Vec2::new(0.0, 21.0));
    ui.add(btn).clicked()
}

fn draw_hairline(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, color);
}
