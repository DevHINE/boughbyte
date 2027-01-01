use crate::ui::i18n::{AppLanguage, TextKey, tr};
use crate::ui::text::{shape_for_display, shape_multiline_for_display};
use crate::ui::theme::{Palette, draw_animated_scan_bar, truncate_middle};
use boughbyte::ai::analyzer::{ItemInspectContext, format_age_human};
use boughbyte::ai::{
    AiProvider, AiSettings, AuditFinding, ChatMessage, ChatRole, FindingCategory, FindingSource,
    QUICK_MODEL_CATALOG, SafetyLevel, SmartAuditReport,
};
use boughbyte::model::{NodeId, SizeUnit, format_bytes, format_count};
use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Sense, Stroke, StrokeKind, Ui,
    Vec2,
};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiSubTab {
    #[default]
    Audit,
    Inspect,
    Chat,
    Models,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AuditFilter {
    #[default]
    All,
    Safe,
    Unused,
    Games,
    Drivers,
    Caches,
    Orphans,
}

impl AuditFilter {
    pub const ALL: [AuditFilter; 7] = [
        AuditFilter::All,
        AuditFilter::Safe,
        AuditFilter::Unused,
        AuditFilter::Games,
        AuditFilter::Drivers,
        AuditFilter::Caches,
        AuditFilter::Orphans,
    ];

    pub fn text_key(self) -> TextKey {
        match self {
            AuditFilter::All => TextKey::AiFilterAll,
            AuditFilter::Safe => TextKey::AiFilterSafe,
            AuditFilter::Unused => TextKey::AiFilterUnused,
            AuditFilter::Games => TextKey::AiFilterGames,
            AuditFilter::Drivers => TextKey::AiFilterDrivers,
            AuditFilter::Caches => TextKey::AiFilterCaches,
            AuditFilter::Orphans => TextKey::AiFilterOrphans,
        }
    }

    pub fn matches(self, f: &AuditFinding) -> bool {
        match self {
            AuditFilter::All => true,
            AuditFilter::Safe => f.safety == SafetyLevel::Safe,
            AuditFilter::Unused => matches!(
                f.category,
                FindingCategory::UnusedOld | FindingCategory::InstallerArchive
            ),
            AuditFilter::Games => f.category == FindingCategory::GameMedia,
            AuditFilter::Drivers => f.category == FindingCategory::DriverLeftover,
            AuditFilter::Caches => matches!(
                f.category,
                FindingCategory::TempCache | FindingCategory::BuildArtifact
            ),
            AuditFilter::Orphans => matches!(
                f.category,
                FindingCategory::OrphanLeftover
                    | FindingCategory::AppDataLeftover
                    | FindingCategory::AiWeightsVm
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub enum AiAdvisorAction {
    None,
    RunLocalAudit,
    RunDeepAiAudit,
    InspectSelectedWithAi(NodeId),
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

    pub inspect_node_id: Option<NodeId>,
    pub inspect_answer: Option<(String, String)>,

    pub chat_messages: Vec<ChatMessage>,
    pub chat_input: String,

    // Simplified Models tab transient state
    pub show_advanced_providers: bool,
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
            inspect_node_id: None,
            inspect_answer: None,
            chat_messages: Vec::new(),
            chat_input: String::new(),
            show_advanced_providers: false,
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
        self.inspect_node_id = None;
        self.inspect_answer = None;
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
        settings: &mut AiSettings,
        size_unit: SizeUnit,
        selected_item: Option<&ItemInspectContext>,
        has_tree: bool,
        is_scanning: bool,
        anim_time: f64,
    ) -> AiAdvisorAction {
        let avail_w = ui.available_width().max(200.0);

        // ── Top AI Sub-Tabs + Active Model Indicator ──
        Frame::NONE
            .fill(palette.bg_subbar)
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (tab, key) in [
                        (AiSubTab::Audit, TextKey::AiSubAudit),
                        (AiSubTab::Inspect, TextKey::AiSubInspect),
                        (AiSubTab::Chat, TextKey::AiSubChat),
                        (AiSubTab::Models, TextKey::AiSubModels),
                    ] {
                        let active = self.sub_tab == tab;
                        let lbl = tr(lang, key);
                        if pill_button(ui, lbl.as_ref(), active, palette) {
                            self.sub_tab = tab;
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ready = settings.is_ready_without_key_prompt();
                        let dot_col = if ready {
                            palette.success
                        } else {
                            palette.warning
                        };
                        let resp = ui
                            .horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                if avail_w >= 390.0 {
                                    ui.label(
                                        RichText::new(settings.provider.short_label())
                                            .size(10.8)
                                            .color(palette.text_muted),
                                    );
                                }
                                let (r, _) =
                                    ui.allocate_exact_size(Vec2::new(8.0, 8.0), Sense::click());
                                ui.painter().circle_filled(r.center(), 3.6, dot_col);
                            })
                            .response;
                        let tip = format!(
                            "{}\nClick to switch from 20+ built-in free models",
                            settings.active_model_friendly_name()
                        );
                        if resp.on_hover_text(tip).clicked() {
                            self.sub_tab = AiSubTab::Models;
                        }
                    });
                });
            });

        // Animated progress strip when AI is busy
        if self.busy_label.is_some() || self.fetching_models {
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

        // Inline error banner
        if let Some(err) = self.last_error.clone() {
            let mut dismiss = false;
            let mut open_models = false;
            Frame::NONE
                .fill(palette.danger.gamma_multiply(0.14))
                .stroke(Stroke::new(1.0_f32, palette.danger.gamma_multiply(0.45)))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let max_cols = ((ui.available_width() / 7.2) as usize).clamp(24, 90);
                    let shaped = shape_multiline_for_display(&err, max_cols);
                    ui.label(
                        RichText::new(shaped.as_ref())
                            .size(11.4)
                            .color(palette.danger),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui
                            .small_button(tr(lang, TextKey::AiSubModels).as_ref())
                            .clicked()
                        {
                            open_models = true;
                        }
                        if ui
                            .small_button(tr(lang, TextKey::Dismiss).as_ref())
                            .clicked()
                        {
                            dismiss = true;
                        }
                    });
                });
            if open_models {
                self.sub_tab = AiSubTab::Models;
                self.last_error = None;
            } else if dismiss {
                self.last_error = None;
            }
        }

        // Busy status strip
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
                                .size(11.6)
                                .color(palette.accent),
                        );
                    });
                });
        }

        match self.sub_tab {
            AiSubTab::Audit => {
                self.show_audit_tab(ui, palette, lang, size_unit, has_tree, is_scanning)
            }
            AiSubTab::Inspect => {
                self.show_inspect_tab(ui, palette, lang, settings, size_unit, selected_item)
            }
            AiSubTab::Chat => self.show_chat_tab(ui, palette, lang, has_tree),
            AiSubTab::Models => self.show_models_tab(ui, palette, lang, settings),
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
                        .size(12.5)
                        .color(palette.text_muted),
                );
            });
            return action;
        }

        let (safe_bytes, caution_bytes, total_count, ai_model_used, ai_summary) =
            if let Some(ref rep) = self.report {
                (
                    rep.total_safe_bytes(),
                    rep.total_caution_bytes(),
                    rep.findings.len(),
                    rep.ai_model_used.clone(),
                    rep.ai_summary.clone(),
                )
            } else {
                (0, 0, 0, None, None)
            };

        Frame::NONE
            .fill(palette.bg_header)
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                // Summary metrics row
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(7.0, 4.0);
                    metric_chip(
                        ui,
                        tr(lang, TextKey::AiSafeToFree).as_ref(),
                        &format_bytes(safe_bytes, size_unit),
                        palette.success,
                        palette,
                    );
                    metric_chip(
                        ui,
                        tr(lang, TextKey::AiUnusedReview).as_ref(),
                        &format_bytes(caution_bytes, size_unit),
                        palette.warning,
                        palette,
                    );
                    if let Some(ref model) = ai_model_used {
                        metric_chip(
                            ui,
                            "AI",
                            &truncate_middle(model, 22),
                            palette.accent,
                            palette,
                        );
                    }
                });

                ui.add_space(7.0);

                // Zero-friction Primary Buttons: Deep AI Scan (works immediately!) + Quick Scan
                let is_busy = self.busy_label.is_some();
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);

                    let deep_btn = egui::Button::new(
                        RichText::new(tr(lang, TextKey::AiDeepAnalysis).as_ref())
                            .strong()
                            .size(12.0)
                            .color(palette.accent_btn_fg),
                    )
                    .fill(palette.accent_btn_bg)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(6))
                    .min_size(Vec2::new(0.0, 27.0));
                    if ui.add_enabled(!is_busy && !is_scanning, deep_btn).clicked() {
                        action = AiAdvisorAction::RunDeepAiAudit;
                    }

                    let local_btn = egui::Button::new(
                        RichText::new(tr(lang, TextKey::AiRefreshLocal).as_ref())
                            .size(11.6)
                            .color(palette.text_primary),
                    )
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(6))
                    .min_size(Vec2::new(0.0, 27.0));
                    if ui
                        .add_enabled(!is_busy && !is_scanning, local_btn)
                        .clicked()
                    {
                        action = AiAdvisorAction::RunLocalAudit;
                    }
                });

                // Category Filter Chips
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                    for f in AuditFilter::ALL {
                        let active = self.filter == f;
                        let lbl = tr(lang, f.text_key());
                        if small_filter_chip(ui, lbl.as_ref(), active, palette) {
                            self.filter = f;
                        }
                    }
                });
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

                        if let Some(ref summary) = ai_summary
                            && !summary.is_empty()
                        {
                            Frame::NONE
                                .fill(palette.accent_soft)
                                .stroke(Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.42)))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new(tr(lang, TextKey::AiOverviewTitle).as_ref())
                                            .strong()
                                            .size(12.0)
                                            .color(palette.accent),
                                    );
                                    ui.add_space(3.0);
                                    let shaped = shape_multiline_for_display(summary, max_cols);
                                    ui.label(
                                        RichText::new(shaped.as_ref())
                                            .size(12.0)
                                            .color(palette.text_primary),
                                    );
                                });
                            ui.add_space(8.0);
                        }

                        if total_count == 0 {
                            ui.add_space(20.0);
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
                            .size(11.8)
                            .color(palette.text_secondary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let clean_btn = egui::Button::new(
                                RichText::new(tr(lang, TextKey::AiCleanSafeBtn).as_ref())
                                    .strong()
                                    .size(11.8)
                                    .color(Color32::WHITE),
                            )
                            .fill(palette.accent_btn_bg)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(0.0, 26.0));
                            if ui.add(clean_btn).clicked() {
                                action = AiAdvisorAction::DeleteNodes(checked_ids);
                            }
                        });
                    });
                });
        }

        action
    }

    fn show_inspect_tab(
        &mut self,
        ui: &mut Ui,
        palette: &Palette,
        lang: AppLanguage,
        settings: &AiSettings,
        size_unit: SizeUnit,
        selected_item: Option<&ItemInspectContext>,
    ) -> AiAdvisorAction {
        let mut action = AiAdvisorAction::None;

        let Some(item) = selected_item else {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(tr(lang, TextKey::AiSelectItemHint).as_ref())
                        .size(12.4)
                        .color(palette.text_muted),
                );
            });
            return action;
        };

        if self.inspect_node_id != Some(item.node_id) {
            self.inspect_node_id = Some(item.node_id);
            self.inspect_answer = None;
        }

        egui::ScrollArea::vertical()
            .id_salt("ai_inspect_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::NONE
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        let max_cols = ((ui.available_width() / 7.1) as usize).clamp(24, 92);

                        Frame::NONE
                            .fill(palette.bg_elevated)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(11))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let shaped_name = shape_for_display(&item.name);
                                ui.label(
                                    RichText::new(shaped_name.as_ref())
                                        .strong()
                                        .size(14.0)
                                        .color(palette.text_primary),
                                );
                                let path_str = item.path.to_string_lossy();
                                let trunc_path = truncate_middle(&path_str, 70);
                                let shaped_path = shape_for_display(&trunc_path);
                                ui.label(
                                    RichText::new(shaped_path.as_ref())
                                        .monospace()
                                        .size(10.8)
                                        .color(palette.text_muted),
                                )
                                .on_hover_text(path_str.as_ref());

                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(7.0, 4.0);
                                    metric_chip(
                                        ui,
                                        tr(lang, TextKey::ColAllocated).as_ref(),
                                        &format_bytes(item.allocated, size_unit),
                                        palette.accent,
                                        palette,
                                    );
                                    metric_chip(
                                        ui,
                                        tr(lang, TextKey::ColFiles).as_ref(),
                                        &format_count(item.file_count),
                                        palette.text_secondary,
                                        palette,
                                    );
                                    if let Some(d) = item.days_old {
                                        let age = format_age_human(d, lang.is_rtl());
                                        let shaped_age = shape_for_display(&age);
                                        metric_chip(
                                            ui,
                                            tr(lang, TextKey::TabAgesShort).as_ref(),
                                            shaped_age.as_ref(),
                                            if d >= settings.unused_days_threshold {
                                                palette.warning
                                            } else {
                                                palette.text_secondary
                                            },
                                            palette,
                                        );
                                    }
                                });

                                // Linked / related dependencies detected on this PC!
                                if !item.related_paths.is_empty() {
                                    ui.add_space(7.0);
                                    Frame::NONE
                                        .fill(palette.bg_panel)
                                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(8, 6))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.label(
                                                RichText::new(
                                                    tr(lang, TextKey::AiLinkedWith).as_ref(),
                                                )
                                                .strong()
                                                .size(11.0)
                                                .color(palette.accent),
                                            );
                                            for rp in &item.related_paths {
                                                let trunc = truncate_middle(rp, 68);
                                                ui.label(
                                                    RichText::new(format!("• {trunc}"))
                                                        .monospace()
                                                        .size(10.5)
                                                        .color(palette.text_secondary),
                                                );
                                            }
                                        });
                                }

                                if let Some(ref warn) = item.protected_warning {
                                    ui.add_space(8.0);
                                    Frame::NONE
                                        .fill(palette.danger.gamma_multiply(0.14))
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            palette.danger.gamma_multiply(0.5),
                                        ))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(8, 6))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.label(
                                                RichText::new(format!(
                                                    "{}: {warn}",
                                                    tr(lang, TextKey::SafetyProtected)
                                                ))
                                                .strong()
                                                .size(11.4)
                                                .color(palette.danger),
                                            );
                                        });
                                } else if let Some(ref hint) = item.local_hint {
                                    ui.add_space(8.0);
                                    let shaped = shape_multiline_for_display(hint, max_cols);
                                    ui.label(
                                        RichText::new(shaped.as_ref())
                                            .size(11.6)
                                            .color(palette.success),
                                    );
                                }

                                ui.add_space(10.0);
                                let is_busy = self.busy_label.is_some();
                                ui.horizontal(|ui| {
                                    let ask_btn = egui::Button::new(
                                        RichText::new(tr(lang, TextKey::AiIdentifyBtn).as_ref())
                                            .strong()
                                            .size(12.0)
                                            .color(palette.accent_btn_fg),
                                    )
                                    .fill(palette.accent_btn_bg)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(6))
                                    .min_size(Vec2::new(0.0, 28.0));
                                    if ui.add_enabled(!is_busy, ask_btn).clicked() {
                                        action =
                                            AiAdvisorAction::InspectSelectedWithAi(item.node_id);
                                    }

                                    if item.protected_warning.is_none() {
                                        let del_btn = egui::Button::new(
                                            RichText::new(tr(lang, TextKey::AiRecycle).as_ref())
                                                .size(11.8)
                                                .color(palette.danger),
                                        )
                                        .fill(palette.bg_panel)
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            palette.danger.gamma_multiply(0.45),
                                        ))
                                        .corner_radius(CornerRadius::same(6))
                                        .min_size(Vec2::new(0.0, 28.0));
                                        if ui.add(del_btn).clicked() {
                                            action =
                                                AiAdvisorAction::DeleteNodes(vec![item.node_id]);
                                        }
                                    }
                                });
                            });

                        if let Some((ref answer, ref model_used)) = self.inspect_answer {
                            ui.add_space(10.0);
                            Frame::NONE
                                .fill(palette.bg_panel)
                                .stroke(Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.5)))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::same(11))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(
                                                tr(lang, TextKey::AiVerdictTitle).as_ref(),
                                            )
                                            .strong()
                                            .size(12.0)
                                            .color(palette.accent),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .small_button(
                                                        tr(lang, TextKey::AiCopy).as_ref(),
                                                    )
                                                    .clicked()
                                                {
                                                    action =
                                                        AiAdvisorAction::CopyText(answer.clone());
                                                }
                                                ui.label(
                                                    RichText::new(truncate_middle(model_used, 22))
                                                        .size(10.4)
                                                        .color(palette.text_muted),
                                                );
                                            },
                                        );
                                    });
                                    ui.add_space(6.0);
                                    let shaped = shape_multiline_for_display(answer, max_cols);
                                    ui.label(
                                        RichText::new(shaped.as_ref())
                                            .size(12.0)
                                            .color(palette.text_primary),
                                    );
                                });
                        }
                    });
            });

        action
    }

    fn show_chat_tab(
        &mut self,
        ui: &mut Ui,
        palette: &Palette,
        lang: AppLanguage,
        has_tree: bool,
    ) -> AiAdvisorAction {
        let mut action = AiAdvisorAction::None;

        if !has_tree {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(tr(lang, TextKey::AiSyncFirst).as_ref())
                        .size(12.5)
                        .color(palette.text_muted),
                );
            });
            return action;
        }

        let input_area_h = 74.0;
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
                            ui.add_space(8.0);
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
                                        "وش أقدر أحذف الآن بأمان بدون تأثير على الجهاز؟",
                                        "وش أقدر أحذف الآن بأمان بدون أي تأثير على جهازي؟ أعطني قائمة مرتبة بأكبر المساحات.",
                                    ),
                                    (
                                        "وش الألعاب أو البرامج غير المستخدمة والملفات المرتبطة بها؟",
                                        "ابحث عن الألعاب والبرامج غير المستخدمة من فترة طويلة وبقايا البرامج المحذوفة ووضح لي الملفات المرتبطة بكل واحدة.",
                                    ),
                                    (
                                        "افحص الدرايفرات وبقايا AppData وملفات النظام",
                                        "افحص مجلدات الدرايفرات و Windows و AppData وقولي وش الآمن للحذف ووش المحمي أو المرتبط ببرامج ثانية.",
                                    ),
                                    (
                                        "ليش القرص ممتلئ؟ أعطني خطة تنظيف ذكية",
                                        "ليش القرص عندي ممتلئ؟ أعطني خطة تنظيف آمنة وذكية لأكبر المستهلكين.",
                                    ),
                                ]
                            } else {
                                &[
                                    (
                                        "What can I safely delete right now?",
                                        "What are the safest and largest files or folders I can delete right now with zero impact on my PC?",
                                    ),
                                    (
                                        "Find unused games, uninstalled leftovers & linked saves",
                                        "Find unused games, uninstalled app leftovers in AppData/ProgramData, and show any linked saves or dependencies.",
                                    ),
                                    (
                                        "Check drivers, anti-cheat & Windows caches",
                                        "Inspect my driver folders, Windows caches, and heavy AppData directories — what is safe vs linked/protected?",
                                    ),
                                    (
                                        "Why is my drive full? Build a cleanup plan",
                                        "Explain where most of my disk space went and give me a safe step-by-step cleanup plan.",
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
                                                .size(11.2)
                                                .color(if is_user {
                                                    palette.accent
                                                } else {
                                                    palette.text_secondary
                                                }),
                                            );
                                            if let Some(ref m) = msg.model_label {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "• {}",
                                                        truncate_middle(m, 22)
                                                    ))
                                                    .size(10.2)
                                                    .color(palette.text_muted),
                                                );
                                            }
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
                                        let shaped =
                                            shape_multiline_for_display(&msg.content, max_cols);
                                        ui.label(
                                            RichText::new(shaped.as_ref())
                                                .size(12.0)
                                                .color(palette.text_primary),
                                        );
                                    });
                                ui.add_space(6.0);
                            }
                        }
                    });
            });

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

    fn show_models_tab(
        &mut self,
        ui: &mut Ui,
        palette: &Palette,
        lang: AppLanguage,
        settings: &mut AiSettings,
    ) -> AiAdvisorAction {
        let mut action = AiAdvisorAction::None;
        let mut changed = false;

        egui::ScrollArea::vertical()
            .id_salt("ai_models_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::NONE
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        let max_cols = ((ui.available_width() / 7.2) as usize).clamp(24, 90);

                        ui.label(
                            RichText::new(tr(lang, TextKey::AiModelsTitle).as_ref())
                                .strong()
                                .size(13.5)
                                .color(palette.text_primary),
                        );
                        let sub = shape_multiline_for_display(
                            crate::ui::i18n::raw_str(lang, TextKey::AiModelsSubtitle),
                            max_cols,
                        );
                        ui.label(
                            RichText::new(sub.as_ref())
                                .size(11.4)
                                .color(palette.text_secondary),
                        );
                        ui.add_space(8.0);

                        // 1-Click Built-In Catalog (22 Models — zero clutter!)
                        let active_provider = settings.provider;
                        let active_model = settings.active_model();

                        for choice in QUICK_MODEL_CATALOG {
                            let selected =
                                active_provider == choice.provider && active_model == choice.model_id;
                            let has_key = !choice.provider.requires_api_key()
                                || settings
                                    .api_keys
                                    .get(choice.provider.id())
                                    .is_some_and(|k| !k.trim().is_empty());

                            let (badge_txt, badge_col) = if choice.provider == AiProvider::InstantFree
                            {
                                ("NO KEY", palette.success)
                            } else if choice.provider == AiProvider::OllamaLocal {
                                ("OFFLINE", palette.accent)
                            } else if has_key {
                                ("READY", palette.success)
                            } else {
                                (choice.badge, palette.warning)
                            };

                            let fill = if selected {
                                palette.accent_soft
                            } else {
                                palette.bg_elevated
                            };
                            let border = if selected {
                                palette.accent.gamma_multiply(0.75)
                            } else {
                                palette.border_subtle
                            };

                            let resp = Frame::NONE
                                .fill(fill)
                                .stroke(Stroke::new(1.0_f32, border))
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
                                settings.select_quick_choice(choice.provider, choice.model_id);
                                self.test_status = None;
                                // Auto-reveal simple key box ONLY if the chosen model needs a key and none is entered yet
                                if choice.provider.requires_api_key() && !has_key {
                                    self.show_advanced_providers = true;
                                }
                                changed = true;
                            }
                            ui.add_space(3.0);
                        }

                        ui.add_space(8.0);

                        // Simple Inline Key Box when user selected a key-based free provider (OpenRouter / Gemini / Groq)
                        let provider = settings.provider;
                        if provider.requires_api_key() {
                            Frame::NONE
                                .fill(palette.bg_panel)
                                .stroke(Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.45)))
                                .corner_radius(CornerRadius::same(7))
                                .inner_margin(Margin::same(9))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} Free Key",
                                                provider.short_label()
                                            ))
                                            .strong()
                                            .size(11.8)
                                            .color(palette.text_primary),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if let Some(url) = provider.free_key_url() {
                                                    let key_btn = egui::Button::new(
                                                        RichText::new(format!(
                                                            "{} ->",
                                                            tr(lang, TextKey::AiGetFreeKey)
                                                        ))
                                                        .strong()
                                                        .size(11.0)
                                                        .color(palette.accent),
                                                    )
                                                    .fill(palette.accent_soft)
                                                    .stroke(Stroke::new(
                                                        1.0_f32,
                                                        palette.accent.gamma_multiply(0.5),
                                                    ))
                                                    .corner_radius(CornerRadius::same(5));
                                                    if ui.add(key_btn).clicked() {
                                                        action = AiAdvisorAction::OpenUrl(
                                                            url.to_string(),
                                                        );
                                                    }
                                                }
                                            },
                                        );
                                    });
                                    ui.add_space(4.0);
                                    let mut key_buf = settings.active_api_key().to_string();
                                    ui.horizontal(|ui| {
                                        Frame::NONE
                                            .fill(palette.bg_input)
                                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::symmetric(8, 5))
                                            .show(ui, |ui| {
                                                let w = (ui.available_width() - 56.0).max(110.0);
                                                if ui
                                                    .add(
                                                        egui::TextEdit::singleline(&mut key_buf)
                                                            .password(!self.show_api_key)
                                                            .frame(false)
                                                            .desired_width(w)
                                                            .hint_text("Paste free key (optional — Instant Free AI is auto fallback)..."),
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
                                });
                            ui.add_space(8.0);
                        }

                        // Quick Test + Live Refresh Row
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
                            let test_btn = egui::Button::new(
                                RichText::new(tr(lang, TextKey::AiTestConnection).as_ref())
                                    .strong()
                                    .size(11.8)
                                    .color(palette.accent_btn_fg),
                            )
                            .fill(palette.accent_btn_bg)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(0.0, 26.0));
                            if ui
                                .add_enabled(self.busy_label.is_none(), test_btn)
                                .clicked()
                            {
                                action = AiAdvisorAction::TestConnection;
                            }

                            if provider != AiProvider::InstantFree {
                                let fetch_btn = egui::Button::new(
                                    RichText::new(tr(lang, TextKey::AiFetchLiveModels).as_ref())
                                        .size(11.4)
                                        .color(palette.text_primary),
                                )
                                .fill(palette.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                .corner_radius(CornerRadius::same(6))
                                .min_size(Vec2::new(0.0, 26.0));
                                if ui
                                    .add_enabled(!self.fetching_models, fetch_btn)
                                    .clicked()
                                {
                                    action = AiAdvisorAction::FetchModels;
                                }
                            }

                            let adv_lbl = if self.show_advanced_providers {
                                tr(lang, TextKey::AiHideAdvanced)
                            } else {
                                tr(lang, TextKey::AiMoreProviders)
                            };
                            if ui.small_button(adv_lbl.as_ref()).clicked() {
                                self.show_advanced_providers = !self.show_advanced_providers;
                            }
                        });

                        if let Some((ok, ref msg)) = self.test_status {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(msg).size(11.2).color(if ok {
                                    palette.success
                                } else {
                                    palette.danger
                                }),
                            );
                        }

                        // Collapsible Advanced Section (Custom URL / Live Models / Custom Model ID)
                        if self.show_advanced_providers {
                            ui.add_space(8.0);
                            Frame::NONE
                                .fill(palette.bg_panel)
                                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                .corner_radius(CornerRadius::same(7))
                                .inner_margin(Margin::same(9))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    if !self.live_models.is_empty() {
                                        ui.label(
                                            RichText::new("Live Fetched Models")
                                                .strong()
                                                .size(11.2)
                                                .color(palette.accent),
                                        );
                                        egui::ComboBox::from_id_salt("ai_live_models_combo")
                                            .width(ui.available_width())
                                            .selected_text(truncate_middle(&settings.model, 34))
                                            .show_ui(ui, |ui| {
                                                for (id, lbl) in &self.live_models {
                                                    if ui
                                                        .selectable_label(settings.model == *id, lbl)
                                                        .clicked()
                                                    {
                                                        settings.model = id.clone();
                                                        changed = true;
                                                    }
                                                }
                                            });
                                        ui.add_space(6.0);
                                    }

                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("Provider:")
                                                .size(11.2)
                                                .color(palette.text_secondary),
                                        );
                                        for p in [AiProvider::OllamaLocal, AiProvider::Custom] {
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
                                        ui.add_space(4.0);
                                        let url_ref = if settings.provider == AiProvider::OllamaLocal
                                        {
                                            &mut settings.local_base_url
                                        } else {
                                            &mut settings.custom_base_url
                                        };
                                        Frame::NONE
                                            .fill(palette.bg_input)
                                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                            .corner_radius(CornerRadius::same(5))
                                            .inner_margin(Margin::symmetric(7, 4))
                                            .show(ui, |ui| {
                                                if ui
                                                    .add(
                                                        egui::TextEdit::singleline(url_ref)
                                                            .frame(false)
                                                            .desired_width(ui.available_width())
                                                            .hint_text("OpenAI-compatible Base URL"),
                                                    )
                                                    .changed()
                                                {
                                                    changed = true;
                                                }
                                            });
                                    }

                                    ui.add_space(4.0);
                                    Frame::NONE
                                        .fill(palette.bg_input)
                                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                        .corner_radius(CornerRadius::same(5))
                                        .inner_margin(Margin::symmetric(7, 4))
                                        .show(ui, |ui| {
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(&mut settings.model)
                                                        .frame(false)
                                                        .desired_width(ui.available_width())
                                                        .hint_text("Custom Model ID..."),
                                                )
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                        });
                                });
                        }

                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(8.0);

                        // Simple Privacy & Unused Threshold toggles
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

                        ui.add_space(5.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr(lang, TextKey::AiUnusedOlderThan).as_ref())
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            );
                            for &(days, lbl) in &[(90u32, "3m"), (180, "6m"), (365, "1y")] {
                                if small_filter_chip(
                                    ui,
                                    lbl,
                                    settings.unused_days_threshold == days,
                                    palette,
                                ) {
                                    settings.unused_days_threshold = days;
                                    changed = true;
                                }
                            }
                        });
                    });
            });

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

    let (safety_col, safety_bg, safety_key) = match finding.safety {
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
        .inner_margin(Margin::same(9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            // Row 1: Checkbox + Safety Pill + Status/Category Pill + AI tag + Allocated Size
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                if finding.safety == SafetyLevel::Safe && finding.node_id.is_some() {
                    ui.checkbox(&mut finding.selected_for_clean, "");
                }

                badge_pill(ui, tr(lang, safety_key).as_ref(), safety_col, safety_bg);

                let status_lbl = finding
                    .app_status
                    .as_deref()
                    .unwrap_or_else(|| finding.category.label());
                let shaped_status = shape_for_display(status_lbl);
                badge_pill(
                    ui,
                    shaped_status.as_ref(),
                    palette.text_secondary,
                    palette.bg_badge,
                );

                if finding.source == FindingSource::AiModel {
                    badge_pill(ui, "AI", palette.accent, palette.accent_soft);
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

            ui.add_space(4.0);

            // Row 2: Title
            let shaped_title = shape_multiline_for_display(&finding.title, max_cols);
            ui.label(
                RichText::new(shaped_title.as_ref())
                    .strong()
                    .size(12.2)
                    .color(palette.text_primary),
            );

            // Row 3: Path + Age
            let path_str = finding.path.to_string_lossy();
            let trunc_path = truncate_middle(&path_str, 58);
            let shaped_path = shape_for_display(&trunc_path);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(
                    RichText::new(shaped_path.as_ref())
                        .monospace()
                        .size(10.5)
                        .color(palette.text_muted),
                )
                .on_hover_text(path_str.as_ref());
                if let Some(d) = finding.days_unused
                    && d >= 30
                {
                    let age = format_age_human(d, lang.is_rtl());
                    let shaped_age = shape_for_display(&age);
                    ui.label(
                        RichText::new(format!("• {}", shaped_age.as_ref()))
                            .size(10.5)
                            .color(palette.warning),
                    );
                }
            });

            ui.add_space(4.0);

            // Row 4: Explanation
            let shaped_reason = shape_multiline_for_display(&finding.reason, max_cols);
            ui.label(
                RichText::new(shaped_reason.as_ref())
                    .size(11.4)
                    .color(palette.text_secondary),
            );

            // Row 5: Deletion Impact line (when present)
            if !finding.impact.is_empty() {
                ui.add_space(3.0);
                let impact_line = format!(
                    "{} {}",
                    crate::ui::i18n::raw_str(lang, TextKey::AiImpact),
                    finding.impact
                );
                let shaped_impact = shape_multiline_for_display(&impact_line, max_cols);
                ui.label(
                    RichText::new(shaped_impact.as_ref())
                        .size(11.0)
                        .color(match finding.safety {
                            SafetyLevel::Safe => palette.success,
                            SafetyLevel::Caution => palette.warning,
                            SafetyLevel::DoNotDelete => palette.danger,
                        }),
                );
            }

            // Row 6: Linked / Related Folders strip!
            if !finding.related_paths.is_empty() {
                ui.add_space(4.0);
                Frame::NONE
                    .fill(palette.bg_panel)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(Margin::symmetric(7, 4))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(tr(lang, TextKey::AiLinkedWith).as_ref())
                                .strong()
                                .size(10.4)
                                .color(palette.accent),
                        );
                        for rp in &finding.related_paths {
                            let trunc = truncate_middle(rp, 56);
                            ui.label(
                                RichText::new(format!("• {trunc}"))
                                    .monospace()
                                    .size(10.2)
                                    .color(palette.text_muted),
                            );
                        }
                    });
            }

            // Row 7: Action buttons
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if let Some(nid) = finding.node_id {
                    if small_action_btn(
                        ui,
                        tr(lang, TextKey::AiLocate).as_ref(),
                        palette.text_primary,
                        palette.bg_panel,
                        palette,
                    ) {
                        act = CardAction::Locate(nid);
                    }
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
                }
                if small_action_btn(
                    ui,
                    tr(lang, TextKey::AiAsk).as_ref(),
                    palette.text_secondary,
                    palette.bg_panel,
                    palette,
                ) {
                    let q = if lang == AppLanguage::Ar {
                        format!(
                            "اشرح لي بالتفصيل ما هو {} وهل هو مرتبط ببرامج أو ألعاب أخرى، وما تأثير حذفه؟",
                            finding.path.display()
                        )
                    } else {
                        format!(
                            "Explain in detail what {} is, whether it is linked to any other apps/games/drivers, and the exact impact of deleting it.",
                            finding.path.display()
                        )
                    };
                    act = CardAction::AskAi(q);
                }
            });
        });

    act
}

fn pill_button(ui: &mut Ui, label: &str, active: bool, palette: &Palette) -> bool {
    let btn = egui::Button::new(RichText::new(label).size(11.4).color(if active {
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
    .corner_radius(CornerRadius::same(5))
    .min_size(Vec2::new(0.0, 22.0));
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

fn badge_pill(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) {
    let font = egui::FontId::proportional(9.8);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let size = Vec2::new(galley.size().x + 10.0, 17.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(4), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0_f32, fg.gamma_multiply(0.35)),
        StrokeKind::Inside,
    );
    ui.painter().galley(
        egui::Pos2::new(rect.left() + 5.0, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
}

fn metric_chip(ui: &mut Ui, label: &str, value: &str, value_col: Color32, palette: &Palette) {
    Frame::NONE
        .fill(palette.bg_panel)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(RichText::new(label).size(10.6).color(palette.text_muted));
                ui.label(
                    RichText::new(value)
                        .strong()
                        .monospace()
                        .size(11.2)
                        .color(value_col),
                );
            });
        });
}
