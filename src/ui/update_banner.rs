use crate::ui::i18n::{AppLanguage, TextKey, tr};
use crate::ui::theme::{Palette, draw_progress_bar};
use boughbyte::model::{SizeUnit, format_bytes};
use boughbyte::updater::{UpdateInfo, UpdateStatus};
use egui::{Align, CornerRadius, Frame, Layout, Margin, RichText, Stroke, Ui, Vec2};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateBannerAction {
    None,
    InstallUpdate(UpdateInfo),
    RetryCheck,
    Dismiss,
}

#[derive(Debug, Default)]
pub struct UpdateBannerState {
    pub dismissed_tag: Option<String>,
    pub show_notes: bool,
    pub show_up_to_date: bool,
}

impl UpdateBannerState {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        status: &UpdateStatus,
        palette: &Palette,
        lang: AppLanguage,
    ) -> UpdateBannerAction {
        let mut action = UpdateBannerAction::None;

        match status {
            UpdateStatus::Idle | UpdateStatus::Checking => return action,
            UpdateStatus::UpToDate { current_version } => {
                if !self.show_up_to_date {
                    return action;
                }
                render_banner_frame(ui, palette, palette.success, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "BoughByte v{current_version} {}",
                                tr(lang, TextKey::UpToDateMsg)
                            ))
                            .color(palette.text_primary)
                            .size(12.5),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(tr(lang, TextKey::Dismiss).as_ref())
                                            .size(11.5)
                                            .color(palette.text_secondary),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                self.show_up_to_date = false;
                                action = UpdateBannerAction::Dismiss;
                            }
                        });
                    });
                });
                return action;
            }
            UpdateStatus::Error(err) => {
                render_banner_frame(ui, palette, palette.danger, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Update check failed:")
                                .strong()
                                .color(palette.danger)
                                .size(12.5),
                        );
                        ui.label(RichText::new(err).color(palette.text_secondary).size(12.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(tr(lang, TextKey::Dismiss).as_ref())
                                            .size(11.5)
                                            .color(palette.text_secondary),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                action = UpdateBannerAction::Dismiss;
                            }
                            if ui.small_button(tr(lang, TextKey::Retry).as_ref()).clicked() {
                                action = UpdateBannerAction::RetryCheck;
                            }
                        });
                    });
                });
                return action;
            }
            UpdateStatus::Available(info) => {
                if self.dismissed_tag.as_deref() == Some(info.tag_name.as_str()) {
                    return action;
                }
                let info_clone = info.clone();
                render_banner_frame(ui, palette, palette.accent, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "BoughByte v{} {}",
                                info.latest_version,
                                tr(lang, TextKey::UpdateAvailable)
                            ))
                            .strong()
                            .color(palette.text_primary)
                            .size(12.5),
                        );
                        ui.label(
                            RichText::new(format!(
                                "(current: v{}, {})",
                                info.current_version,
                                format_bytes(info.asset_size, SizeUnit::Auto)
                            ))
                            .color(palette.text_secondary)
                            .size(12.0),
                        );

                        if !info.release_notes.is_empty() {
                            let toggle_label = if self.show_notes {
                                tr(lang, TextKey::HideReleaseNotes)
                            } else {
                                tr(lang, TextKey::ReleaseNotes)
                            };
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(toggle_label.as_ref())
                                            .size(11.5)
                                            .color(palette.accent),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                self.show_notes = !self.show_notes;
                            }
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(tr(lang, TextKey::Dismiss).as_ref())
                                            .size(11.5)
                                            .color(palette.text_muted),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                self.dismissed_tag = Some(info.tag_name.clone());
                                action = UpdateBannerAction::Dismiss;
                            }

                            let btn = egui::Button::new(
                                RichText::new(tr(lang, TextKey::UpdateAndRestart).as_ref())
                                    .strong()
                                    .size(12.0)
                                    .color(palette.accent_btn_fg),
                            )
                            .fill(palette.accent_btn_bg)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(5));

                            if ui.add(btn).clicked() {
                                action = UpdateBannerAction::InstallUpdate(info_clone);
                            }
                        });
                    });

                    if self.show_notes && !info.release_notes.is_empty() {
                        ui.add_space(4.0);
                        Frame::NONE
                            .fill(palette.bg_input)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(5))
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(110.0)
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(&info.release_notes)
                                                .size(12.0)
                                                .color(palette.text_secondary),
                                        );
                                    });
                            });
                    }
                });
            }
            UpdateStatus::Downloading {
                progress,
                downloaded_bytes,
                total_bytes,
            } => {
                render_banner_frame(ui, palette, palette.accent, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        let pct = (*progress * 100.0).clamp(0.0, 100.0);
                        ui.label(
                            RichText::new(format!(
                                "Downloading update... {pct:.0}% ({} / {})",
                                format_bytes(*downloaded_bytes, SizeUnit::Auto),
                                format_bytes(*total_bytes, SizeUnit::Auto)
                            ))
                            .color(palette.text_primary)
                            .size(12.5),
                        );

                        ui.add_space(8.0);
                        let bar_width = (ui.available_width() - 12.0).clamp(120.0, 280.0);
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::new(bar_width, 8.0), egui::Sense::hover());
                        draw_progress_bar(
                            ui.painter(),
                            rect,
                            *progress,
                            palette.accent,
                            palette.bar_track,
                            4.0,
                        );
                    });
                });
            }
            UpdateStatus::Installing => {
                render_banner_frame(ui, palette, palette.accent, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("Verifying SHA-256 checksum & restarting BoughByte...")
                                .strong()
                                .color(palette.text_primary)
                                .size(12.5),
                        );
                    });
                });
            }
        }

        action
    }
}

fn render_banner_frame(
    ui: &mut Ui,
    palette: &Palette,
    accent_border: egui::Color32,
    add_contents: impl FnOnce(&mut Ui),
) {
    Frame::NONE
        .fill(palette.bg_elevated)
        .stroke(Stroke::new(1.0_f32, accent_border.gamma_multiply(0.55)))
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}
