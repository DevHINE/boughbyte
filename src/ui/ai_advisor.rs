use crate::ui::i18n::{AppLanguage, TextKey, tr};
use crate::ui::text::{shape_for_display, shape_multiline_for_display};
use crate::ui::theme::{
    Palette, ThemeMode, draw_animated_scan_bar, draw_close_icon, truncate_middle,
};
use boughbyte::ai::analyzer::{ItemInspectContext, format_age_human};
use boughbyte::ai::{
    AiProvider, AiSettings, AuditFinding, ChatMessage, ChatRole, FindingCategory, FindingSource,
    QUICK_MODEL_CATALOG, SafetyLevel, SmartAuditReport,
};
use boughbyte::model::{NodeId, SizeUnit, format_bytes};
use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Sense, Stroke, Ui, Vec2,
};
use std::path::PathBuf;

/// Ultra-clean 2-tab AI Assistant: Smart Cleanup + Direct AI Chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiSubTab {
    #[default]
    Audit,
    Chat,
}

/// Ultra-simple 3-filter bar (All | Safe | Unused) — zero visual clutter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AuditFilter {
    #[default]
    All,
    Safe,
    Unused,
}

impl AuditFilter {
    pub const ALL: [AuditFilter; 3] = [AuditFilter::All, AuditFilter::Safe, AuditFilter::Unused];

    pub fn text_key(self) -> TextKey {
        match self {
            AuditFilter::All => TextKey::AiFilterAll,
            AuditFilter::Safe => TextKey::AiFilterSafe,
            AuditFilter::Unused => TextKey::AiFilterUnused,
        }
    }

    pub fn matches(self, f: &AuditFinding) -> bool {
        match self {
            AuditFilter::All => true,
            AuditFilter::Safe => f.safety == SafetyLevel::Safe,
            AuditFilter::Unused => matches!(
                f.category,
                FindingCategory::UnusedOld
                    | FindingCategory::InstallerArchive
                    | FindingCategory::OrphanLeftover
                    | FindingCategory::AppDataLeftover
                    | FindingCategory::GameMedia
                    | FindingCategory::AiWeightsVm
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub enum AiAdvisorAction {
    None,
    RunDeepAiAudit,
    AskAboutItem(NodeId),
    SendChat(String),
    ClearChat,
    LocateNode(NodeId),
    DeleteNodes(Vec<NodeId>),
    OpenUrl(String),
    FetchModels,
    TestConnection,
    SettingsChanged,
    CopyText(String),
}

pub struct AiAdvisorState {
    pub sub_tab: AiSubTab,
    pub filter: AuditFilter,
    pub report: Option<SmartAuditReport>,
    pub report_tree_gen: u64,

    pub busy_label: Option<String>,
    pub last_error: Option<String>,

    pub chat_messages: Vec<ChatMessage>,
    pub chat_input: String,

    // Optional AI Models Modal (opened ONLY from View -> AI Models...)
    pub models_modal_open: bool,
    pub show_custom_section: bool,
    pub show_api_key: bool,
    pub live_models: Vec<(String, String)>,
    pub fetching_models: bool,
    pub test_status: Option<(bool, String)>,
}

impl Default for AiAdvisorState {
    fn default() -> Self {
        Self {
            sub_tab: AiSubTab::Audit,
            filter: AuditFilter::All,
            report: None,
            report_tree_gen: u64::MAX,
            busy_label: None,
            last_error: None,
            chat_messages: Vec::new(),
            chat_input: String::new(),
            models_modal_open: false,
            show_custom_section: false,
            show_api_key: false,
            live_models: Vec::new(),
            fetching_models: false,
            test_status: None,
        }
    }
}

impl AiAdvisorState {
    pub fn reset_for_new_target(&mut self) {
        self.report = None;
        self.report_tree_gen = u64::MAX;
        self.last_error = None;
    }

    pub fn remove_deleted_paths(&mut self, deleted_paths: &[PathBuf]) {
        let Some(ref mut report) = self.report else {
            return;
        };
        report.findings.retain(|f| {
            !deleted_paths.iter().any(|dp| {
                f.path
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&dp.to_string_lossy())
            })
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        palette: &Palette,
        lang: AppLanguage,
        size_unit: SizeUnit,
        selected_item: Option<&ItemInspectContext>,
        has_tree: bool,
        is_scanning: bool,
        anim_time: f64,
        hide_panel_clicked: &mut bool,
    ) -> AiAdvisorAction {
        // ── Clean Minimal AI Header: [Cleanup] [Chat]  ...  [×] ──
        Frame::NONE
            .fill(palette.bg_header)
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (tab, key) in [
                        (AiSubTab::Audit, TextKey::AiSubAudit),
                        (AiSubTab::Chat, TextKey::AiSubChat),
                    ] {
                        let active = self.sub_tab == tab;
                        let lbl = tr(lang, key);
                        if pill_button(ui, lbl.as_ref(), active, palette) {
                            self.sub_tab = tab;
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (close_rect, close_resp) =
                            ui.allocate_exact_size(Vec2::new(22.0, 22.0), Sense::click());
                        if close_resp.hovered() {
                            ui.painter().rect_filled(
                                close_rect,
                                CornerRadius::same(5),
                                palette.bg_row_hover,
                            );
                        }
                        draw_close_icon(
                            ui.painter(),
                            close_rect.center(),
                            4.0,
                            if close_resp.hovered() {
                                palette.text_primary
                            } else {
                                palette.text_muted
                            },
                        );
                        if close_resp.clicked() {
                            *hide_panel_clicked = true;
                        }
                    });
                });
            });

        // Thin animated strip while AI works
        if self.busy_label.is_some() {
            let (bar_rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 2.5), Sense::hover());
            draw_animated_scan_bar(
                ui.painter(),
                bar_rect,
                anim_time,
                palette.accent,
                palette.bar_track,
            );
        } else {
            let (line, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
            ui.painter()
                .rect_filled(line, CornerRadius::ZERO, palette.border_subtle);
        }

        // Compact error banner
        if let Some(err) = self.last_error.clone() {
            let mut dismiss = false;
            Frame::NONE
                .fill(palette.danger.gamma_multiply(0.14))
                .stroke(Stroke::new(1.0_f32, palette.danger.gamma_multiply(0.45)))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let max_cols = ((ui.available_width() / 7.2) as usize).clamp(24, 90);
                    let shaped = shape_multiline_for_display(&err, max_cols);
                    ui.label(
                        RichText::new(shaped.as_ref())
                            .size(11.3)
                            .color(palette.danger),
                    );
                    ui.add_space(3.0);
                    if ui
                        .small_button(tr(lang, TextKey::Dismiss).as_ref())
                        .clicked()
                    {
                        dismiss = true;
                    }
                });
            if dismiss {
                self.last_error = None;
            }
        }

        // Compact busy status
        if let Some(ref busy) = self.busy_label {
            Frame::NONE
                .fill(palette.accent_soft)
                .inner_margin(Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spinner();
                        let shaped = shape_for_display(busy);
                        ui.label(
                            RichText::new(shaped.as_ref())
                                .size(11.5)
                                .color(palette.accent),
                        );
                    });
                });
        }

        match self.sub_tab {
            AiSubTab::Audit => {
                self.show_audit_tab(ui, palette, lang, size_unit, has_tree, is_scanning)
            }
            AiSubTab::Chat => {
                self.show_chat_tab(ui, palette, lang, size_unit, selected_item, has_tree)
            }
        }
    }

    fn show_audit_tab(
        &mut self,
        ui: &mut Ui,
        palette: &Palette,
        lang: AppLanguage,
        size_unit: SizeUnit,
        has_tree: bool,
        is_scanning: bool,
    ) -> AiAdvisorAction {
        let mut action = AiAdvisorAction::None;

        if !has_tree {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(tr(lang, TextKey::AiSyncFirst).as_ref())
                        .size(12.4)
                        .color(palette.text_muted),
                );
            });
            return action;
        }

        let (safe_bytes, total_count) = if let Some(ref rep) = self.report {
            (rep.total_safe_bytes(), rep.findings.len())
        } else {
            (0, 0)
        };

        // Single clean minimal top strip: [All | Safe | Unused]  ...  [Deep AI Scan]
        Frame::NONE
            .fill(palette.bg_subbar)
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let is_busy = self.busy_label.is_some();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for f in AuditFilter::ALL {
                        let active = self.filter == f;
                        let lbl = tr(lang, f.text_key());
                        if small_filter_chip(ui, lbl.as_ref(), active, palette) {
                            self.filter = f;
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let deep_btn = egui::Button::new(
                            RichText::new(tr(lang, TextKey::AiDeepAnalysis).as_ref())
                                .strong()
                                .size(11.3)
                                .color(palette.accent_btn_fg),
                        )
                        .fill(palette.accent_btn_bg)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(0.0, 23.0));
                        if ui.add_enabled(!is_busy && !is_scanning, deep_btn).clicked() {
                            action = AiAdvisorAction::RunDeepAiAudit;
                        }
                    });
                });

                if safe_bytes > 0 {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            tr(lang, TextKey::AiSafeToFree),
                            format_bytes(safe_bytes, size_unit)
                        ))
                        .size(11.0)
                        .color(palette.success),
                    );
                }
            });

        let (div, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
        ui.painter()
            .rect_filled(div, CornerRadius::ZERO, palette.border_subtle);

        let (checked_count, checked_bytes, checked_ids): (usize, u64, Vec<NodeId>) =
            if let Some(ref rep) = self.report {
                let items = rep.selected_safe_items();
                let bytes = items
                    .iter()
                    .fold(0u64, |acc, (_, _, _, b)| acc.saturating_add(*b));
                let ids = items.iter().map(|(id, _, _, _)| *id).collect();
                (items.len(), bytes, ids)
            } else {
                (0, 0, Vec::new())
            };

        let bottom_bar_h = if checked_count > 0 { 42.0 } else { 0.0 };
        let scroll_h = (ui.available_height() - bottom_bar_h).max(80.0);
        let mut ask_ai_question: Option<String> = None;

        egui::ScrollArea::vertical()
            .id_salt("ai_audit_scroll")
            .max_height(scroll_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::NONE
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        let max_cols = ((ui.available_width() / 7.1) as usize).clamp(24, 92);

                        if total_count == 0 {
                            ui.add_space(22.0);
                            ui.vertical_centered(|ui| {
                                let msg = tr(lang, TextKey::AiNoClutter);
                                ui.label(
                                    RichText::new(msg.as_ref())
                                        .size(12.2)
                                        .color(palette.text_muted),
                                );
                            });
                            return;
                        }

                        let mut shown = 0usize;
                        if let Some(ref mut rep) = self.report {
                            for finding in &mut rep.findings {
                                if !self.filter.matches(finding) {
                                    continue;
                                }
                                shown += 1;
                                let card_act = draw_finding_card(
                                    ui, finding, palette, lang, size_unit, max_cols,
                                );
                                match card_act {
                                    CardAction::None => {}
                                    CardAction::Locate(nid) => {
                                        action = AiAdvisorAction::LocateNode(nid);
                                    }
                                    CardAction::Recycle(nid) => {
                                        action = AiAdvisorAction::DeleteNodes(vec![nid]);
                                    }
                                    CardAction::AskAi(q) => {
                                        ask_ai_question = Some(q);
                                    }
                                }
                                ui.add_space(6.0);
                            }
                        }

                        if shown == 0 {
                            ui.add_space(18.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(tr(lang, TextKey::AiNoFilterMatch).as_ref())
                                        .size(12.2)
                                        .color(palette.text_muted),
                                );
                            });
                        }
                    });
            });

        if let Some(q) = ask_ai_question {
            self.sub_tab = AiSubTab::Chat;
            action = AiAdvisorAction::SendChat(q);
        }

        if checked_count > 0 {
            let (line, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
            ui.painter()
                .rect_filled(line, CornerRadius::ZERO, palette.border_subtle);

            Frame::NONE
                .fill(palette.bg_toolbar)
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{checked_count} • {}",
                                format_bytes(checked_bytes, size_unit)
                            ))
                            .monospace()
                            .size(11.6)
                            .color(palette.text_secondary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let clean_btn = egui::Button::new(
                                RichText::new(tr(lang, TextKey::AiCleanSafeBtn).as_ref())
                                    .strong()
                                    .size(11.6)
                                    .color(palette.accent_btn_fg),
                            )
                            .fill(palette.accent_btn_bg)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(0.0, 25.0));
                            if ui.add(clean_btn).clicked() {
                                action = AiAdvisorAction::DeleteNodes(checked_ids);
                            }
                        });
                    });
                });
        }

        action
    }

    fn show_chat_tab(
        &mut self,
        ui: &mut Ui,
        palette: &Palette,
        lang: AppLanguage,
        size_unit: SizeUnit,
        selected_item: Option<&ItemInspectContext>,
        has_tree: bool,
    ) -> AiAdvisorAction {
        let mut action = AiAdvisorAction::None;

        if !has_tree {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(tr(lang, TextKey::AiSyncFirst).as_ref())
                        .size(12.4)
                        .color(palette.text_muted),
                );
            });
            return action;
        }

        let sel_bar_h = if selected_item.is_some() { 32.0 } else { 0.0 };
        let input_area_h = 72.0 + sel_bar_h;
        let scroll_h = (ui.available_height() - input_area_h).max(100.0);

        egui::ScrollArea::vertical()
            .id_salt("ai_chat_scroll")
            .max_height(scroll_h)
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::NONE
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        let max_cols = ((ui.available_width() / 7.2) as usize).clamp(24, 90);

                        if self.chat_messages.is_empty() {
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new(tr(lang, TextKey::AiChatHeading).as_ref())
                                    .strong()
                                    .size(12.8)
                                    .color(palette.text_primary),
                            );
                            ui.add_space(8.0);

                            let starters: &[(&str, &str)] = if lang == AppLanguage::Ar {
                                &[
                                    (
                                        "وش أقدر أحذف الآن بأمان؟",
                                        "وش أقدر أحذف الآن بأمان بدون تأثير على جهازي؟ أعطني قائمة مختصرة بأكبر المساحات.",
                                    ),
                                    (
                                        "الألعاب والبرامج القديمة",
                                        "وش أكبر الألعاب والبرامج غير المستخدمة وبقايا البرامج المحذوفة؟",
                                    ),
                                ]
                            } else {
                                &[
                                    (
                                        "What can I safely delete right now?",
                                        "What are the biggest files or folders I can safely delete right now with zero impact?",
                                    ),
                                    (
                                        "Find unused games & leftovers",
                                        "List my biggest unused games, uninstalled app leftovers, and any linked saves.",
                                    ),
                                ]
                            };

                            for &(label, prompt) in starters {
                                let shaped_lbl = shape_for_display(label);
                                let btn = egui::Button::new(
                                    RichText::new(shaped_lbl.as_ref())
                                        .size(11.8)
                                        .color(palette.text_primary),
                                )
                                .fill(palette.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                .corner_radius(CornerRadius::same(7))
                                .min_size(Vec2::new(ui.available_width(), 30.0));
                                if ui.add(btn).clicked() {
                                    action = AiAdvisorAction::SendChat(prompt.to_string());
                                }
                                ui.add_space(5.0);
                            }
                        } else {
                            for msg in &self.chat_messages {
                                let is_user = msg.role == ChatRole::User;
                                let bg = if is_user {
                                    palette.accent_soft
                                } else {
                                    palette.bg_elevated
                                };
                                let border = if is_user {
                                    palette.accent.gamma_multiply(0.45)
                                } else {
                                    palette.border_subtle
                                };
                                Frame::NONE
                                    .fill(bg)
                                    .stroke(Stroke::new(1.0_f32, border))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::same(9))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(if is_user {
                                                    "You"
                                                } else {
                                                    "BoughByte AI"
                                                })
                                                .strong()
                                                .size(11.0)
                                                .color(if is_user {
                                                    palette.accent
                                                } else {
                                                    palette.text_secondary
                                                }),
                                            );
                                            if !is_user {
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .small_button(
                                                                tr(lang, TextKey::AiCopy).as_ref(),
                                                            )
                                                            .clicked()
                                                        {
                                                            action = AiAdvisorAction::CopyText(
                                                                msg.content.clone(),
                                                            );
                                                        }
                                                    },
                                                );
                                            }
                                        });
                                        ui.add_space(4.0);
                                        if is_user {
                                            let shaped =
                                                shape_multiline_for_display(&msg.content, max_cols);
                                            let user_align = if contains_arabic(&msg.content) {
                                                Align::Max
                                            } else {
                                                Align::Min
                                            };
                                            ui.with_layout(Layout::top_down(user_align), |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.label(
                                                    RichText::new(shaped.as_ref())
                                                        .size(12.0)
                                                        .color(palette.text_primary),
                                                );
                                            });
                                        } else {
                                            render_clean_ai_message(
                                                ui,
                                                &msg.content,
                                                palette,
                                                lang,
                                                max_cols,
                                            );
                                        }
                                    });
                                ui.add_space(6.0);
                            }
                        }
                    });
            });

        // Sleek 1-click "Ask AI about selected file/folder" bar (replaces cluttered Inspect tab!)
        if let Some(item) = selected_item {
            let (line, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
            ui.painter()
                .rect_filled(line, CornerRadius::ZERO, palette.border_subtle);

            Frame::NONE
                .fill(palette.bg_subbar)
                .inner_margin(Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let is_busy = self.busy_label.is_some();
                    ui.horizontal(|ui| {
                        let short_name = truncate_middle(&item.name, 24);
                        let shaped = shape_for_display(&short_name);
                        ui.label(
                            RichText::new(format!(
                                "{} {} ({})",
                                tr(lang, TextKey::AiSelectedBar),
                                shaped.as_ref(),
                                format_bytes(item.allocated, size_unit)
                            ))
                            .size(11.0)
                            .color(palette.text_secondary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let ask_btn = egui::Button::new(
                                RichText::new(tr(lang, TextKey::AiAsk).as_ref())
                                    .strong()
                                    .size(10.8)
                                    .color(palette.accent),
                            )
                            .fill(palette.accent_soft)
                            .stroke(Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.5)))
                            .corner_radius(CornerRadius::same(5))
                            .min_size(Vec2::new(0.0, 20.0));
                            if ui.add_enabled(!is_busy, ask_btn).clicked() {
                                action = AiAdvisorAction::AskAboutItem(item.node_id);
                            }
                        });
                    });
                });
        }

        let (line, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
        ui.painter()
            .rect_filled(line, CornerRadius::ZERO, palette.border_subtle);

        Frame::NONE
            .fill(palette.bg_toolbar)
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let is_busy = self.busy_label.is_some();
                let mut send_now = false;

                Frame::NONE
                    .fill(palette.bg_input)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.chat_input)
                                .frame(false)
                                .desired_width(ui.available_width())
                                .hint_text(
                                    RichText::new(tr(lang, TextKey::AiChatPlaceholder).as_ref())
                                        .size(11.8)
                                        .color(palette.text_muted),
                                ),
                        );
                        if resp.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            && !self.chat_input.trim().is_empty()
                        {
                            send_now = true;
                        }
                    });

                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    if !self.chat_messages.is_empty()
                        && ui
                            .small_button(tr(lang, TextKey::AiChatClear).as_ref())
                            .clicked()
                    {
                        action = AiAdvisorAction::ClearChat;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_send = !is_busy && !self.chat_input.trim().is_empty();
                        let send_btn = egui::Button::new(
                            RichText::new(tr(lang, TextKey::AiChatSend).as_ref())
                                .strong()
                                .size(11.8)
                                .color(if can_send {
                                    palette.accent_btn_fg
                                } else {
                                    palette.text_muted
                                }),
                        )
                        .fill(if can_send {
                            palette.accent_btn_bg
                        } else {
                            palette.bg_elevated
                        })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(66.0, 24.0));
                        if ui.add_enabled(can_send, send_btn).clicked() {
                            send_now = true;
                        }
                    });
                });

                if send_now && !is_busy {
                    let q = self.chat_input.trim().to_string();
                    if !q.is_empty() {
                        self.chat_input.clear();
                        action = AiAdvisorAction::SendChat(q);
                    }
                }
            });

        action
    }

    /// Optional AI Models Modal — hidden from the main UI and opened ONLY from `View -> AI Models...`
    /// so everyday users get zero-config Instant Free AI while power users can pick any of the 20+
    /// built-in models or add their own custom model/key/URL.
    pub fn show_models_modal(
        &mut self,
        ctx: &egui::Context,
        palette: &Palette,
        lang: AppLanguage,
        settings: &mut AiSettings,
    ) -> AiAdvisorAction {
        if !self.models_modal_open {
            return AiAdvisorAction::None;
        }

        let mut action = AiAdvisorAction::None;
        let mut changed = false;
        let mut close_clicked = false;

        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("ai_models_modal_scrim"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                let alpha = if palette.mode == ThemeMode::Dark {
                    155
                } else {
                    85
                };
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::ZERO,
                    Color32::from_black_alpha(alpha),
                );
                if resp.clicked() {
                    close_clicked = true;
                }
            });

        let modal_w = (screen.width() - 48.0).clamp(340.0, 500.0);
        let modal_max_h = (screen.height() - 64.0).clamp(320.0, 560.0);

        egui::Area::new(egui::Id::new("ai_models_modal"))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, palette.border_strong))
                    .corner_radius(CornerRadius::same(12))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 10],
                        blur: 28,
                        spread: 0,
                        color: Color32::from_black_alpha(if palette.mode == ThemeMode::Dark {
                            170
                        } else {
                            65
                        }),
                    })
                    .inner_margin(Margin::same(18))
                    .show(ui, |ui| {
                        ui.set_width(modal_w);

                        // Header
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(tr(lang, TextKey::AiModelsTitle).as_ref())
                                        .strong()
                                        .size(15.5)
                                        .color(palette.text_primary),
                                );
                                ui.label(
                                    RichText::new(settings.active_model_friendly_name())
                                        .size(11.4)
                                        .color(palette.accent),
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                                let (cr, resp) = ui
                                    .allocate_exact_size(Vec2::new(24.0, 24.0), Sense::click());
                                if resp.hovered() {
                                    ui.painter().rect_filled(
                                        cr,
                                        CornerRadius::same(6),
                                        palette.bg_row_hover,
                                    );
                                }
                                draw_close_icon(
                                    ui.painter(),
                                    cr.center(),
                                    4.2,
                                    if resp.hovered() {
                                        palette.text_primary
                                    } else {
                                        palette.text_muted
                                    },
                                );
                                if resp.clicked() {
                                    close_clicked = true;
                                }
                            });
                        });

                        ui.add_space(10.0);

                        egui::ScrollArea::vertical()
                            .id_salt("ai_models_modal_scroll")
                            .max_height(modal_max_h - 110.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                let active_provider = settings.provider;
                                let active_model = settings.active_model();

                                for choice in QUICK_MODEL_CATALOG {
                                    let selected = active_provider == choice.provider
                                        && active_model == choice.model_id;
                                    let has_key = !choice.provider.requires_api_key()
                                        || settings
                                            .api_keys
                                            .get(choice.provider.id())
                                            .is_some_and(|k| !k.trim().is_empty());

                                    let (badge_txt, badge_col) =
                                        if choice.provider == AiProvider::InstantFree {
                                            ("NO KEY", palette.success)
                                        } else if choice.provider == AiProvider::OllamaLocal {
                                            ("OFFLINE", palette.accent)
                                        } else if has_key {
                                            ("READY", palette.success)
                                        } else {
                                            (choice.badge, palette.warning)
                                        };

                                    let resp = Frame::NONE
                                        .fill(if selected {
                                            palette.accent_soft
                                        } else {
                                            palette.bg_panel
                                        })
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            if selected {
                                                palette.accent.gamma_multiply(0.75)
                                            } else {
                                                palette.border_subtle
                                            },
                                        ))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(9, 6))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(choice.display_name)
                                                        .strong()
                                                        .size(11.8)
                                                        .color(if selected {
                                                            palette.accent
                                                        } else {
                                                            palette.text_primary
                                                        }),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new(badge_txt)
                                                                .strong()
                                                                .size(9.6)
                                                                .color(badge_col),
                                                        );
                                                    },
                                                );
                                            });
                                        })
                                        .response
                                        .interact(Sense::click());

                                    if resp.clicked() {
                                        settings.select_quick_choice(
                                            choice.provider,
                                            choice.model_id,
                                        );
                                        self.test_status = None;
                                        changed = true;
                                    }
                                    ui.add_space(3.0);
                                }

                                ui.add_space(8.0);

                                // Optional API Key box if selected provider uses one
                                let provider = settings.provider;
                                if provider.requires_api_key() || provider == AiProvider::Custom {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("{} API Key", provider.short_label()))
                                                .strong()
                                                .size(11.8)
                                                .color(palette.text_primary),
                                        );
                                        if let Some(url) = provider.free_key_url() {
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if ui
                                                        .small_button(format!(
                                                            "{} ->",
                                                            tr(lang, TextKey::AiGetFreeKey)
                                                        ))
                                                        .clicked()
                                                    {
                                                        action =
                                                            AiAdvisorAction::OpenUrl(url.to_string());
                                                    }
                                                },
                                            );
                                        }
                                    });
                                    ui.add_space(3.0);
                                    let mut key_buf = settings.active_api_key().to_string();
                                    ui.horizontal(|ui| {
                                        Frame::NONE
                                            .fill(palette.bg_input)
                                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::symmetric(8, 5))
                                            .show(ui, |ui| {
                                                let w = (ui.available_width() - 56.0).max(120.0);
                                                if ui
                                                    .add(
                                                        egui::TextEdit::singleline(&mut key_buf)
                                                            .password(!self.show_api_key)
                                                            .frame(false)
                                                            .desired_width(w)
                                                            .hint_text("Paste API key..."),
                                                    )
                                                    .changed()
                                                {
                                                    settings.set_active_api_key(key_buf.clone());
                                                    changed = true;
                                                }
                                            });
                                        if ui
                                            .small_button(if self.show_api_key {
                                                "Hide"
                                            } else {
                                                "Show"
                                            })
                                            .clicked()
                                        {
                                            self.show_api_key = !self.show_api_key;
                                        }
                                    });
                                    ui.add_space(8.0);
                                }

                                // Add Custom Model / Endpoint section
                                let custom_toggle_lbl = if self.show_custom_section {
                                    tr(lang, TextKey::AiHideAdvanced).into_owned()
                                } else {
                                    "+ Add Custom Model / Endpoint".to_string()
                                };
                                if ui.small_button(&custom_toggle_lbl).clicked() {
                                    self.show_custom_section = !self.show_custom_section;
                                }

                                if self.show_custom_section {
                                    ui.add_space(6.0);
                                    Frame::NONE
                                        .fill(palette.bg_panel)
                                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                        .corner_radius(CornerRadius::same(7))
                                        .inner_margin(Margin::same(9))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                for p in [
                                                    AiProvider::OpenRouter,
                                                    AiProvider::Gemini,
                                                    AiProvider::Groq,
                                                    AiProvider::OllamaLocal,
                                                    AiProvider::Custom,
                                                ] {
                                                    if pill_button(
                                                        ui,
                                                        p.short_label(),
                                                        settings.provider == p,
                                                        palette,
                                                    ) {
                                                        settings.switch_provider(p);
                                                        changed = true;
                                                    }
                                                }
                                            });
                                            if matches!(
                                                settings.provider,
                                                AiProvider::OllamaLocal | AiProvider::Custom
                                            ) {
                                                ui.add_space(5.0);
                                                let url_ref =
                                                    if settings.provider == AiProvider::OllamaLocal {
                                                        &mut settings.local_base_url
                                                    } else {
                                                        &mut settings.custom_base_url
                                                    };
                                                Frame::NONE
                                                    .fill(palette.bg_input)
                                                    .stroke(Stroke::new(
                                                        1.0_f32,
                                                        palette.border_subtle,
                                                    ))
                                                    .corner_radius(CornerRadius::same(5))
                                                    .inner_margin(Margin::symmetric(7, 4))
                                                    .show(ui, |ui| {
                                                        if ui
                                                            .add(
                                                                egui::TextEdit::singleline(url_ref)
                                                                    .frame(false)
                                                                    .desired_width(
                                                                        ui.available_width(),
                                                                    )
                                                                    .hint_text("Base URL (OpenAI-compatible)"),
                                                            )
                                                            .changed()
                                                        {
                                                            changed = true;
                                                        }
                                                    });
                                            }
                                            ui.add_space(5.0);
                                            Frame::NONE
                                                .fill(palette.bg_input)
                                                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                                .corner_radius(CornerRadius::same(5))
                                                .inner_margin(Margin::symmetric(7, 4))
                                                .show(ui, |ui| {
                                                    if ui
                                                        .add(
                                                            egui::TextEdit::singleline(
                                                                &mut settings.model,
                                                            )
                                                            .frame(false)
                                                            .desired_width(ui.available_width())
                                                            .hint_text("Custom Model ID..."),
                                                        )
                                                        .changed()
                                                    {
                                                        changed = true;
                                                    }
                                                });

                                            if !self.live_models.is_empty() {
                                                ui.add_space(5.0);
                                                egui::ComboBox::from_id_salt("modal_live_models")
                                                    .width(ui.available_width())
                                                    .selected_text(truncate_middle(
                                                        &settings.model,
                                                        36,
                                                    ))
                                                    .show_ui(ui, |ui| {
                                                        for (id, lbl) in &self.live_models {
                                                            if ui
                                                                .selectable_label(
                                                                    settings.model == *id,
                                                                    lbl,
                                                                )
                                                                .clicked()
                                                            {
                                                                settings.model = id.clone();
                                                                changed = true;
                                                            }
                                                        }
                                                    });
                                            }
                                        });
                                }

                                ui.add_space(8.0);
                                if ui
                                    .checkbox(
                                        &mut settings.anonymize_username,
                                        RichText::new(tr(lang, TextKey::AiPrivacyHideUser).as_ref())
                                            .size(11.6)
                                            .color(palette.text_primary),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            });

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            let test_btn = egui::Button::new(
                                RichText::new(tr(lang, TextKey::AiTestConnection).as_ref())
                                    .strong()
                                    .size(11.8)
                                    .color(palette.accent_btn_fg),
                            )
                            .fill(palette.accent_btn_bg)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(0.0, 27.0));
                            if ui
                                .add_enabled(self.busy_label.is_none(), test_btn)
                                .clicked()
                            {
                                action = AiAdvisorAction::TestConnection;
                            }

                            if settings.provider != AiProvider::InstantFree
                                && ui
                                    .add_enabled(
                                        !self.fetching_models,
                                        egui::Button::new(
                                            RichText::new(
                                                tr(lang, TextKey::AiFetchLiveModels).as_ref(),
                                            )
                                            .size(11.4)
                                            .color(palette.text_primary),
                                        )
                                        .fill(palette.bg_panel)
                                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                        .corner_radius(CornerRadius::same(6))
                                        .min_size(Vec2::new(0.0, 27.0)),
                                    )
                                    .clicked()
                            {
                                action = AiAdvisorAction::FetchModels;
                            }

                            if let Some((ok, ref msg)) = self.test_status {
                                ui.label(
                                    RichText::new(msg).size(11.2).color(if ok {
                                        palette.success
                                    } else {
                                        palette.danger
                                    }),
                                );
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(tr(lang, TextKey::Dismiss).as_ref())
                                                .size(11.8)
                                                .color(palette.text_secondary),
                                        )
                                        .fill(palette.bg_panel)
                                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                        .corner_radius(CornerRadius::same(6))
                                        .min_size(Vec2::new(68.0, 27.0)),
                                    )
                                    .clicked()
                                {
                                    close_clicked = true;
                                }
                            });
                        });
                    });
            });

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close_clicked = true;
        }
        if close_clicked {
            self.models_modal_open = false;
        }
        if changed && matches!(action, AiAdvisorAction::None) {
            action = AiAdvisorAction::SettingsChanged;
        }
        action
    }
}

enum CardAction {
    None,
    Locate(NodeId),
    Recycle(NodeId),
    AskAi(String),
}

fn draw_finding_card(
    ui: &mut Ui,
    finding: &mut AuditFinding,
    palette: &Palette,
    lang: AppLanguage,
    size_unit: SizeUnit,
    max_cols: usize,
) -> CardAction {
    let mut act = CardAction::None;

    let (safety_col, safety_key) = match finding.safety {
        SafetyLevel::Safe => (palette.success, TextKey::SafetySafe),
        SafetyLevel::Caution => (palette.warning, TextKey::SafetyReview),
        SafetyLevel::DoNotDelete => (palette.danger, TextKey::SafetyProtected),
    };

    // Rich hover details kept cleanly out of the way so cards stay minimal and scannable.
    let mut hover_details = format!("{}\n{}", finding.path.display(), finding.reason);
    if !finding.impact.is_empty() {
        hover_details.push_str(&format!("\nImpact: {}", finding.impact));
    }
    if let Some(d) = finding.days_unused
        && d >= 30
    {
        hover_details.push_str(&format!("\nUnused: {}", format_age_human(d, false)));
    }
    if !finding.related_paths.is_empty() {
        hover_details.push_str("\nLinked:");
        for rp in &finding.related_paths {
            hover_details.push_str(&format!("\n • {rp}"));
        }
    }

    Frame::NONE
        .fill(palette.bg_elevated)
        .stroke(Stroke::new(
            1.0_f32,
            if finding.selected_for_clean {
                palette.accent.gamma_multiply(0.55)
            } else {
                palette.border_subtle
            },
        ))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(9, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            // ── Row 1: Checkbox (if safe) + Colored Status Dot + Clean Name + Size ──
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if finding.safety == SafetyLevel::Safe && finding.node_id.is_some() {
                    ui.checkbox(&mut finding.selected_for_clean, "");
                }

                let (dot_rect, dot_resp) =
                    ui.allocate_exact_size(Vec2::new(8.0, 8.0), Sense::hover());
                ui.painter()
                    .circle_filled(dot_rect.center(), 3.6, safety_col);
                dot_resp.on_hover_text(tr(lang, safety_key).as_ref());

                let short_title = truncate_middle(&finding.title, 34);
                let shaped_title = shape_for_display(&short_title);
                let title_resp = ui
                    .add(
                        egui::Label::new(
                            RichText::new(shaped_title.as_ref())
                                .strong()
                                .size(12.2)
                                .color(palette.text_primary),
                        )
                        .truncate()
                        .sense(Sense::click()),
                    )
                    .on_hover_text(&hover_details);
                if title_resp.clicked()
                    && let Some(nid) = finding.node_id
                {
                    act = CardAction::Locate(nid);
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if finding.allocated > 0 {
                        ui.label(
                            RichText::new(format_bytes(finding.allocated, size_unit))
                                .strong()
                                .monospace()
                                .size(11.6)
                                .color(palette.text_primary),
                        );
                    }
                });
            });

            ui.add_space(3.0);

            // ── Row 2: Compact 1-Line Reason (Hover for Full Details) + Clean Actions ──
            let concise_reason = truncate_middle(&finding.reason, max_cols.min(72));
            let shaped_reason = shape_for_display(&concise_reason);
            ui.add(
                egui::Label::new(
                    RichText::new(shaped_reason.as_ref())
                        .size(11.1)
                        .color(palette.text_secondary),
                )
                .truncate(),
            )
            .on_hover_text(&hover_details);

            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                if let Some(nid) = finding.node_id {
                    if finding.safety != SafetyLevel::DoNotDelete
                        && small_action_btn(
                            ui,
                            tr(lang, TextKey::AiRecycle).as_ref(),
                            if finding.safety == SafetyLevel::Safe {
                                palette.accent
                            } else {
                                palette.danger
                            },
                            palette.bg_panel,
                            palette,
                        )
                    {
                        act = CardAction::Recycle(nid);
                    }
                    if small_action_btn(
                        ui,
                        tr(lang, TextKey::AiLocate).as_ref(),
                        palette.text_secondary,
                        palette.bg_panel,
                        palette,
                    ) {
                        act = CardAction::Locate(nid);
                    }
                }
                if finding.safety == SafetyLevel::DoNotDelete
                    && small_action_btn(
                        ui,
                        tr(lang, TextKey::AiAsk).as_ref(),
                        palette.text_secondary,
                        palette.bg_panel,
                        palette,
                    )
                {
                    let q = if lang == AppLanguage::Ar {
                        format!("ما هو {} وما تأثير حذفه؟", finding.path.display())
                    } else {
                        format!(
                            "What is {} and why is it protected?",
                            finding.path.display()
                        )
                    };
                    act = CardAction::AskAi(q);
                }

                if finding.source == FindingSource::AiModel {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new("AI").strong().size(9.8).color(palette.accent));
                    });
                }
            });
        });

    act
}

fn pill_button(ui: &mut Ui, label: &str, active: bool, palette: &Palette) -> bool {
    let btn = egui::Button::new(RichText::new(label).strong().size(11.6).color(if active {
        palette.accent
    } else {
        palette.text_secondary
    }))
    .fill(if active {
        palette.accent_soft
    } else {
        palette.bg_panel
    })
    .stroke(Stroke::new(
        1.0_f32,
        if active {
            palette.accent.gamma_multiply(0.6)
        } else {
            palette.border_subtle
        },
    ))
    .corner_radius(CornerRadius::same(6))
    .min_size(Vec2::new(0.0, 23.0));
    ui.add(btn).clicked()
}

fn small_filter_chip(ui: &mut Ui, label: &str, active: bool, palette: &Palette) -> bool {
    let btn = egui::Button::new(RichText::new(label).size(10.8).color(if active {
        palette.accent
    } else {
        palette.text_secondary
    }))
    .fill(if active {
        palette.accent_soft
    } else {
        palette.bg_panel
    })
    .stroke(Stroke::new(
        1.0_f32,
        if active {
            palette.accent.gamma_multiply(0.55)
        } else {
            palette.border_subtle
        },
    ))
    .corner_radius(CornerRadius::same(10))
    .min_size(Vec2::new(0.0, 20.0));
    ui.add(btn).clicked()
}

fn small_action_btn(ui: &mut Ui, label: &str, fg: Color32, bg: Color32, palette: &Palette) -> bool {
    let btn = egui::Button::new(RichText::new(label).size(11.0).color(fg))
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(CornerRadius::same(5))
        .min_size(Vec2::new(0.0, 22.0));
    ui.add(btn).clicked()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParsedLineKind {
    Verdict(SafetyLevel),
    Heading,
    Bullet,
    Paragraph,
}

/// Strips raw Markdown noise (`###`, `**`, `__`, `` ` ``, leading `* ` / `- `) into clean text
/// so AI replies never show ugly raw Markdown or broken Arabic BiDi around asterisks.
fn clean_markdown_line(raw: &str) -> (ParsedLineKind, String) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (ParsedLineKind::Paragraph, String::new());
    }

    let mut kind = ParsedLineKind::Paragraph;
    let mut s = trimmed;

    // Detect & strip Markdown headings (`# `, `## `, `### `)
    if let Some(rest) = s
        .strip_prefix("#### ")
        .or_else(|| s.strip_prefix("### "))
        .or_else(|| s.strip_prefix("## "))
        .or_else(|| s.strip_prefix("# "))
    {
        kind = ParsedLineKind::Heading;
        s = rest.trim();
    } else if let Some(rest) = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("• "))
    {
        kind = ParsedLineKind::Bullet;
        s = rest.trim();
    }

    // Strip inline Markdown formatting tokens (`**`, `__`, `` ` ``) cleanly without touching paths
    let cleaned = s.replace("**", "").replace("__", "").replace('`', "");
    let cleaned = cleaned.trim().to_string();

    // Detect standalone verdict lines (e.g., `SAFE`, `SAFE TO DELETE`, `REVIEW`, `DO NOT DELETE`)
    let upper = cleaned.to_ascii_uppercase();
    if cleaned.len() <= 32 {
        if upper == "SAFE"
            || upper == "SAFE TO DELETE"
            || cleaned == "آمن"
            || cleaned == "آمن للحذف"
        {
            return (ParsedLineKind::Verdict(SafetyLevel::Safe), cleaned);
        }
        if upper == "REVIEW"
            || upper == "REVIEW FIRST"
            || upper == "CAUTION"
            || cleaned == "مراجعة"
            || cleaned == "حذر"
        {
            return (ParsedLineKind::Verdict(SafetyLevel::Caution), cleaned);
        }
        if upper == "DO NOT DELETE"
            || upper == "PROTECTED"
            || cleaned == "لا تحذف"
            || cleaned == "محمي"
        {
            return (ParsedLineKind::Verdict(SafetyLevel::DoNotDelete), cleaned);
        }
    }

    (kind, cleaned)
}

fn contains_arabic(s: &str) -> bool {
    s.chars()
        .any(|c| matches!(c as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF))
}

/// Renders AI chat replies as crisp, structured native UI blocks (verdict pill, bold headings,
/// tidy bullet points, zero raw Markdown symbols, and clean right-alignment for Arabic!).
fn render_clean_ai_message(
    ui: &mut Ui,
    content: &str,
    palette: &Palette,
    lang: AppLanguage,
    max_cols: usize,
) {
    let is_rtl_msg = contains_arabic(content);
    let align = if is_rtl_msg { Align::Max } else { Align::Min };
    let effective_cols = max_cols.saturating_sub(3).max(20);

    ui.with_layout(Layout::top_down(align), |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;

        for raw_line in content.lines() {
            let (kind, clean) = clean_markdown_line(raw_line);
            if clean.is_empty() {
                continue;
            }

            match kind {
                ParsedLineKind::Verdict(level) => {
                    let (fg, bg, key) = match level {
                        SafetyLevel::Safe => (
                            palette.success,
                            palette.success.gamma_multiply(0.16),
                            TextKey::SafetySafe,
                        ),
                        SafetyLevel::Caution => (
                            palette.warning,
                            palette.warning.gamma_multiply(0.16),
                            TextKey::SafetyReview,
                        ),
                        SafetyLevel::DoNotDelete => (
                            palette.danger,
                            palette.danger.gamma_multiply(0.16),
                            TextKey::SafetyProtected,
                        ),
                    };
                    Frame::NONE
                        .fill(bg)
                        .stroke(Stroke::new(1.0_f32, fg.gamma_multiply(0.45)))
                        .corner_radius(CornerRadius::same(5))
                        .inner_margin(Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(tr(lang, key).as_ref())
                                    .strong()
                                    .size(11.0)
                                    .color(fg),
                            );
                        });
                    ui.add_space(2.0);
                }
                ParsedLineKind::Heading => {
                    ui.add_space(3.0);
                    let shaped = shape_multiline_for_display(&clean, effective_cols);
                    ui.label(
                        RichText::new(shaped.as_ref())
                            .strong()
                            .size(12.2)
                            .color(palette.accent),
                    );
                }
                ParsedLineKind::Bullet => {
                    let bullet_text = format!("• {clean}");
                    let shaped = shape_multiline_for_display(&bullet_text, effective_cols);
                    ui.label(
                        RichText::new(shaped.as_ref())
                            .size(11.9)
                            .color(palette.text_primary),
                    );
                }
                ParsedLineKind::Paragraph => {
                    let shaped = shape_multiline_for_display(&clean, effective_cols);
                    ui.label(
                        RichText::new(shaped.as_ref())
                            .size(11.9)
                            .color(palette.text_primary),
                    );
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_markdown_line_strips_noise_and_detects_verdicts_and_headings() {
        assert_eq!(
            clean_markdown_line("### 1. الهوية"),
            (ParsedLineKind::Heading, "1. الهوية".to_string())
        );
        assert_eq!(
            clean_markdown_line("* **المالك:** `Steam`"),
            (ParsedLineKind::Bullet, "المالك: Steam".to_string())
        );
        assert_eq!(
            clean_markdown_line("**SAFE TO DELETE**"),
            (
                ParsedLineKind::Verdict(SafetyLevel::Safe),
                "SAFE TO DELETE".to_string()
            )
        );
        assert_eq!(
            clean_markdown_line("DO NOT DELETE"),
            (
                ParsedLineKind::Verdict(SafetyLevel::DoNotDelete),
                "DO NOT DELETE".to_string()
            )
        );
    }
}
