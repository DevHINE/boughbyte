use crate::ui::i18n::{AppLanguage, TextKey, tr};
use crate::ui::text::{shape_for_display, shape_multiline_for_display};
use crate::ui::theme::{
    Palette, ThemeMode, draw_animated_scan_bar, draw_progress_bar, draw_shield_icon_sized,
    truncate_middle,
};
use boughbyte::model::{SizeUnit, format_bytes, format_count};
use boughbyte::scanner::{
    DeleteDecision, DeleteDecisionAction, DeleteErrorKind, DeleteJobHandle, DeletePrompt,
};
use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Pos2, RichText, Sense, Stroke, StrokeKind,
    Ui, Vec2,
};
use std::path::PathBuf;

/// Holds live UI state for an in-progress gentle background deletion job.
pub struct ActiveDeleteState {
    pub handle: DeleteJobHandle,
    pub completed_units: usize,
    pub total_units: usize,
    pub bytes_freed: u64,
    pub total_bytes: u64,
    pub current_name: String,
    pub current_path: PathBuf,
    pub deleted_files: usize,
    pub skipped_count: usize,
    pub waiting_elevation: Option<usize>,

    /// Smoothly interpolated progress (0.0..=1.0) for fluid 60fps animation.
    pub visual_progress: f32,

    /// Current Windows-style conflict/permission prompt awaiting user decision.
    pub active_prompt: Option<DeletePrompt>,
    pub prompt_apply_all: bool,
}

impl ActiveDeleteState {
    pub fn new(handle: DeleteJobHandle, total_items: usize, total_bytes: u64) -> Self {
        Self {
            handle,
            completed_units: 0,
            total_units: total_items.max(1),
            bytes_freed: 0,
            total_bytes,
            current_name: String::new(),
            current_path: PathBuf::new(),
            deleted_files: 0,
            skipped_count: 0,
            waiting_elevation: None,
            visual_progress: 0.0,
            active_prompt: None,
            prompt_apply_all: false,
        }
    }

    pub fn target_fraction(&self) -> f32 {
        if self.total_units == 0 {
            0.0
        } else {
            (self.completed_units as f32 / self.total_units as f32).clamp(0.0, 1.0)
        }
    }

    pub fn step_animation(&mut self, dt: f32) {
        let target = self.target_fraction();
        let alpha = 1.0 - (-10.0 * dt.clamp(0.001, 0.033)).exp();
        self.visual_progress += (target - self.visual_progress) * alpha;
        if (target - self.visual_progress).abs() < 0.001 {
            self.visual_progress = target;
        }
    }
}

/// Renders the calm, sleek, non-blocking in-app deletion progress card docked smoothly above the
/// status bar so the user watches items being gently removed piece-by-piece without any Windows
/// freezing dialog.
pub fn show_delete_progress_card(
    state: &mut ActiveDeleteState,
    ctx: &egui::Context,
    palette: &Palette,
    lang: AppLanguage,
    unit: SizeUnit,
    anim_time: f64,
) {
    let is_paused = state.handle.is_paused();
    let is_waiting_uac = state.waiting_elevation.is_some();
    let has_prompt = state.active_prompt.is_some();

    let screen = ctx.screen_rect();
    let card_w = (screen.width() - 48.0).clamp(320.0, 460.0);

    egui::Area::new(egui::Id::new("boughbyte_gentle_delete_card"))
        .anchor(egui::Align2::CENTER_BOTTOM, Vec2::new(0.0, -40.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(palette.bg_elevated)
                .stroke(Stroke::new(
                    1.0_f32,
                    if has_prompt {
                        palette.warning
                    } else if is_paused {
                        palette.border_strong
                    } else {
                        palette.accent.gamma_multiply(0.75)
                    },
                ))
                .corner_radius(CornerRadius::same(11))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 8],
                    blur: 24,
                    spread: 0,
                    color: Color32::from_black_alpha(if palette.mode == ThemeMode::Dark {
                        160
                    } else {
                        60
                    }),
                })
                .inner_margin(Margin::symmetric(15, 11))
                .show(ui, |ui| {
                    ui.set_width(card_w);

                    // ── Top Row: Pulsing Indicator + Title + Pause/Resume + Cancel ──
                    ui.horizontal(|ui| {
                        let pulse = if is_paused || has_prompt {
                            0.7
                        } else {
                            0.55 + 0.45 * ((anim_time * 3.8).sin() as f32)
                        };
                        let dot_col = if has_prompt {
                            palette.warning
                        } else if is_paused {
                            palette.text_muted
                        } else {
                            palette.accent.gamma_multiply(pulse)
                        };
                        let (dot_rect, _) =
                            ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                        ui.painter().circle_filled(dot_rect.center(), 4.2, dot_col);

                        let title_text = if is_waiting_uac {
                            tr(lang, TextKey::DeleteWaitingAdmin)
                        } else if is_paused {
                            tr(lang, TextKey::DeletePausedTitle)
                        } else {
                            tr(lang, TextKey::DeleteProgressTitle)
                        };
                        ui.label(
                            RichText::new(title_text.as_ref())
                                .strong()
                                .size(12.8)
                                .color(palette.text_primary),
                        );

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;

                            let cancel_btn = egui::Button::new(
                                RichText::new(tr(lang, TextKey::Cancel).as_ref())
                                    .size(11.3)
                                    .color(palette.danger),
                            )
                            .fill(palette.danger.gamma_multiply(0.12))
                            .stroke(Stroke::new(1.0_f32, palette.danger.gamma_multiply(0.35)))
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(0.0, 22.0));
                            if ui.add(cancel_btn).clicked() {
                                state.handle.cancel();
                            }

                            if !is_waiting_uac && !has_prompt {
                                let toggle_key = if is_paused {
                                    TextKey::DeleteResume
                                } else {
                                    TextKey::DeletePause
                                };
                                let pause_btn = egui::Button::new(
                                    RichText::new(tr(lang, toggle_key).as_ref())
                                        .size(11.3)
                                        .color(palette.text_primary),
                                )
                                .fill(palette.bg_panel)
                                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                .corner_radius(CornerRadius::same(6))
                                .min_size(Vec2::new(0.0, 22.0));
                                if ui.add(pause_btn).clicked() {
                                    state.handle.set_paused(!is_paused);
                                }
                            }
                        });
                    });

                    ui.add_space(7.0);

                    // ── Smooth Animated Progress Bar ──
                    let (bar_rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 7.0), Sense::hover());
                    if is_waiting_uac {
                        draw_animated_scan_bar(
                            ui.painter(),
                            bar_rect,
                            anim_time,
                            palette.warning,
                            palette.bar_track,
                        );
                    } else {
                        draw_progress_bar(
                            ui.painter(),
                            bar_rect,
                            state.visual_progress,
                            if is_paused {
                                palette.text_muted
                            } else {
                                palette.accent
                            },
                            palette.bar_track,
                            3.5,
                        );
                    }

                    ui.add_space(6.0);

                    // ── Live Stats Row: Percent + Piece Counter + Freed Bytes ──
                    ui.horizontal(|ui| {
                        let pct = (state.visual_progress * 100.0).round() as u32;
                        ui.label(
                            RichText::new(format!(
                                "{pct}%  •  {} / {}",
                                format_count(state.completed_units as u64),
                                format_count(state.total_units as u64),
                            ))
                            .monospace()
                            .size(11.4)
                            .color(palette.text_primary),
                        );

                        if state.bytes_freed > 0 {
                            ui.label(
                                RichText::new(format!(
                                    "•  {} {}",
                                    tr(lang, TextKey::Freed),
                                    format_bytes(state.bytes_freed, unit),
                                ))
                                .monospace()
                                .size(11.4)
                                .color(palette.success),
                            );
                        }

                        if state.skipped_count > 0 {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{} {}",
                                        state.skipped_count,
                                        tr(lang, TextKey::SkippedErrors),
                                    ))
                                    .size(11.0)
                                    .color(palette.warning),
                                );
                            });
                        }
                    });

                    // ── Current Item Line (updates calmly piece-by-piece) ──
                    if !state.current_name.is_empty() {
                        ui.add_space(3.0);
                        let parent_hint = state
                            .current_path
                            .parent()
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_default();
                        let line = if parent_hint.is_empty() {
                            truncate_middle(&state.current_name, 54)
                        } else {
                            format!(
                                "{}  —  {}",
                                truncate_middle(&state.current_name, 26),
                                truncate_middle(&parent_hint, 32)
                            )
                        };
                        let shaped = shape_for_display(&line);
                        ui.add(
                            egui::Label::new(
                                RichText::new(shaped.as_ref())
                                    .size(11.0)
                                    .color(palette.text_muted),
                            )
                            .truncate(),
                        );
                    }
                });
        });
}

/// Renders the Windows-style interactive modal whenever a file/folder requires permission,
/// is currently in use, or cannot be deleted — with Shield icon, Allow / Retry / Skip / Cancel,
/// and the "Do this for all current items (Allow all)" checkbox.
pub fn show_delete_prompt_modal(
    state: &mut ActiveDeleteState,
    ctx: &egui::Context,
    palette: &Palette,
    lang: AppLanguage,
    unit: SizeUnit,
) {
    let Some(prompt) = state.active_prompt.clone() else {
        return;
    };

    let screen = ctx.screen_rect();
    egui::Area::new(egui::Id::new("delete_prompt_scrim"))
        .fixed_pos(screen.min)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            let alpha = if palette.mode == ThemeMode::Dark {
                160
            } else {
                88
            };
            ui.painter()
                .rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(alpha));
        });

    let mut chosen: Option<DeleteDecisionAction> = None;
    let modal_w = (screen.width() - 48.0).clamp(360.0, 460.0);

    let is_perm = matches!(prompt.kind, DeleteErrorKind::AccessDenied);
    let is_in_use = matches!(prompt.kind, DeleteErrorKind::InUse);

    let (title_key, body_key, badge_color) = if is_perm {
        (
            TextKey::DeletePromptPermTitle,
            TextKey::DeletePromptPermBody,
            palette.accent,
        )
    } else if is_in_use {
        (
            TextKey::DeletePromptInUseTitle,
            TextKey::DeletePromptInUseBody,
            palette.warning,
        )
    } else {
        (
            TextKey::DeletePromptErrorTitle,
            TextKey::DeletePromptPermBody,
            palette.danger,
        )
    };

    egui::Area::new(egui::Id::new("delete_conflict_prompt_modal"))
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Tooltip)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(palette.bg_elevated)
                .stroke(Stroke::new(1.0_f32, palette.border_strong))
                .corner_radius(CornerRadius::same(13))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 12],
                    blur: 32,
                    spread: 0,
                    color: Color32::from_black_alpha(if palette.mode == ThemeMode::Dark {
                        185
                    } else {
                        70
                    }),
                })
                .inner_margin(Margin::same(22))
                .show(ui, |ui| {
                    ui.set_width(modal_w);

                    // ── Header with Windows-style Shield / Warning Icon Badge ──
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let (icon_rect, _) =
                            ui.allocate_exact_size(Vec2::new(40.0, 40.0), Sense::hover());
                        ui.painter().rect_filled(
                            icon_rect,
                            CornerRadius::same(10),
                            badge_color.gamma_multiply(0.15),
                        );
                        ui.painter().rect_stroke(
                            icon_rect,
                            CornerRadius::same(10),
                            Stroke::new(1.0_f32, badge_color.gamma_multiply(0.45)),
                            StrokeKind::Inside,
                        );
                        if is_in_use {
                            draw_lock_icon(ui.painter(), icon_rect.center(), badge_color);
                        } else {
                            draw_shield_icon_sized(
                                ui.painter(),
                                icon_rect.center(),
                                1.55,
                                badge_color,
                            );
                        }

                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.label(
                                RichText::new(tr(lang, title_key).as_ref())
                                    .strong()
                                    .size(15.8)
                                    .color(palette.text_primary),
                            );
                            let max_cols = ((modal_w - 60.0) / 7.1) as usize;
                            let body_raw = match &prompt.kind {
                                DeleteErrorKind::Other(msg) if !msg.is_empty() => msg.as_str(),
                                _ => crate::ui::i18n::raw_str(lang, body_key),
                            };
                            let shaped_body = shape_multiline_for_display(body_raw, max_cols);
                            ui.label(
                                RichText::new(shaped_body.as_ref())
                                    .size(12.0)
                                    .color(palette.text_secondary),
                            );
                        });
                    });

                    ui.add_space(14.0);

                    // ── Target Item Card (Name, Size, Path) ──
                    Frame::NONE
                        .fill(palette.bg_panel)
                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(12, 9))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let name_shaped = shape_for_display(&prompt.name);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(name_shaped.as_ref())
                                            .strong()
                                            .size(12.6)
                                            .color(palette.text_primary),
                                    )
                                    .truncate(),
                                );
                                if prompt.size_bytes > 0 {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format_bytes(prompt.size_bytes, unit))
                                                .monospace()
                                                .size(11.4)
                                                .color(palette.text_muted),
                                        );
                                    });
                                }
                            });
                            ui.add_space(3.0);
                            let path_str = prompt.path.to_string_lossy().to_string();
                            let truncated = truncate_middle(&path_str, 64);
                            let path_shaped = shape_for_display(&truncated);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(path_shaped.as_ref())
                                        .size(11.0)
                                        .color(palette.text_muted),
                                )
                                .truncate(),
                            );
                        });

                    ui.add_space(12.0);

                    // ── Windows-style "Do this for all current items (Allow all)" Checkbox ──
                    Frame::NONE
                        .fill(palette.bg_panel)
                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.checkbox(
                                &mut state.prompt_apply_all,
                                RichText::new(tr(lang, TextKey::DeleteDoForAll).as_ref())
                                    .size(12.2)
                                    .color(palette.text_primary),
                            );
                        });

                    ui.add_space(16.0);

                    // ── Action Buttons Row (Allow / Retry / Skip / Cancel) ──
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;

                        if !is_in_use {
                            // Primary Windows-style Shield "Allow" button!
                            let allow_btn = egui::Button::new(
                                RichText::new(tr(lang, TextKey::DeleteAllow).as_ref())
                                    .strong()
                                    .size(12.5)
                                    .color(palette.accent_btn_fg),
                            )
                            .fill(palette.accent_btn_bg)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(7))
                            .min_size(Vec2::new(104.0, 32.0));
                            if ui.add(allow_btn).clicked()
                                || ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                chosen = Some(DeleteDecisionAction::Allow);
                            }
                        }

                        if is_in_use || matches!(prompt.kind, DeleteErrorKind::Other(_)) {
                            let retry_btn = egui::Button::new(
                                RichText::new(tr(lang, TextKey::Retry).as_ref())
                                    .strong()
                                    .size(12.4)
                                    .color(if is_in_use {
                                        palette.accent_btn_fg
                                    } else {
                                        palette.text_primary
                                    }),
                            )
                            .fill(if is_in_use {
                                palette.accent_btn_bg
                            } else {
                                palette.bg_panel
                            })
                            .stroke(if is_in_use {
                                Stroke::NONE
                            } else {
                                Stroke::new(1.0_f32, palette.border_subtle)
                            })
                            .corner_radius(CornerRadius::same(7))
                            .min_size(Vec2::new(96.0, 32.0));
                            if ui.add(retry_btn).clicked()
                                || (is_in_use && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                            {
                                chosen = Some(DeleteDecisionAction::Retry);
                            }
                        }

                        let skip_btn = egui::Button::new(
                            RichText::new(tr(lang, TextKey::DeleteSkip).as_ref())
                                .size(12.4)
                                .color(palette.text_primary),
                        )
                        .fill(palette.bg_panel)
                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                        .corner_radius(CornerRadius::same(7))
                        .min_size(Vec2::new(82.0, 32.0));
                        if ui.add(skip_btn).clicked() {
                            chosen = Some(DeleteDecisionAction::Skip);
                        }

                        let cancel_btn = egui::Button::new(
                            RichText::new(tr(lang, TextKey::Cancel).as_ref())
                                .size(12.4)
                                .color(palette.text_secondary),
                        )
                        .fill(palette.bg_panel)
                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                        .corner_radius(CornerRadius::same(7))
                        .min_size(Vec2::new(82.0, 32.0));
                        if ui.add(cancel_btn).clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::Escape))
                        {
                            chosen = Some(DeleteDecisionAction::Cancel);
                        }
                    });
                });
        });

    if let Some(action) = chosen {
        let apply_to_all = state.prompt_apply_all;
        state.active_prompt = None;
        state.prompt_apply_all = false;
        state.handle.send_decision(DeleteDecision {
            action,
            apply_to_all,
        });
    }
}

fn draw_lock_icon(painter: &egui::Painter, center: Pos2, color: Color32) {
    // Shackle
    let shackle_rect =
        egui::Rect::from_center_size(Pos2::new(center.x, center.y - 4.0), Vec2::new(9.0, 9.0));
    painter.rect_stroke(
        shackle_rect,
        CornerRadius::same(4),
        Stroke::new(1.8_f32, color),
        StrokeKind::Inside,
    );
    // Lock body
    let body_rect =
        egui::Rect::from_center_size(Pos2::new(center.x, center.y + 3.5), Vec2::new(14.0, 10.5));
    painter.rect_filled(body_rect, CornerRadius::same(2), color.gamma_multiply(0.25));
    painter.rect_stroke(
        body_rect,
        CornerRadius::same(2),
        Stroke::new(1.6_f32, color),
        StrokeKind::Inside,
    );
    // Keyhole dot
    painter.circle_filled(Pos2::new(center.x, center.y + 3.5), 1.6, color);
}

#[allow(dead_code)]
fn _assert_ui_ref(_ui: &Ui) {}
