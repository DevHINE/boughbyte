use crate::ui::text::{shape_for_display, shape_multiline_for_display};
use crate::ui::theme::{Palette, draw_animated_scan_bar, truncate_middle};
use boughbyte::ai::analyzer::{ItemInspectContext, format_age_human};
use boughbyte::ai::{
    AiLanguage, AiProvider, AiSettings, AuditFinding, ChatMessage, ChatRole, FindingCategory,
    FindingSource, SafetyLevel, SmartAuditReport,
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
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AuditFilter {
    #[default]
    All,
    Safe,
    Unused,
    Drivers,
    Caches,
    AiOnly,
}

impl AuditFilter {
    pub const ALL: [AuditFilter; 6] = [
        AuditFilter::All,
        AuditFilter::Safe,
        AuditFilter::Unused,
        AuditFilter::Drivers,
        AuditFilter::Caches,
        AuditFilter::AiOnly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AuditFilter::All => "All",
            AuditFilter::Safe => "Safe",
            AuditFilter::Unused => "Unused",
            AuditFilter::Drivers => "Drivers",
            AuditFilter::Caches => "Caches",
            AuditFilter::AiOnly => "AI",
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
                    | FindingCategory::GameMedia
            ),
            AuditFilter::Drivers => f.category == FindingCategory::DriverLeftover,
            AuditFilter::Caches => matches!(
                f.category,
                FindingCategory::TempCache
                    | FindingCategory::BuildArtifact
                    | FindingCategory::AppDataLeftover
            ),
            AuditFilter::AiOnly => f.source == FindingSource::AiModel,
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

    // Item inspector state
    pub inspect_node_id: Option<NodeId>,
    pub inspect_answer: Option<(String, String)>, // (answer, model_used)

    // Chat state
    pub chat_messages: Vec<ChatMessage>,
    pub chat_input: String,

    // Settings UI transient state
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
        settings: &mut AiSettings,
        size_unit: SizeUnit,
        selected_item: Option<&ItemInspectContext>,
        has_tree: bool,
        is_scanning: bool,
        anim_time: f64,
    ) -> AiAdvisorAction {
        let avail_w = ui.available_width().max(200.0);

        // ── Top AI Advisor Header Bar (Sub-tabs + Model Pill) ──
        Frame::NONE
            .fill(palette.bg_subbar)
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (tab, label) in [
                        (AiSubTab::Audit, "Smart Audit"),
                        (AiSubTab::Inspect, "Inspect"),
                        (AiSubTab::Chat, "AI Chat"),
                        (AiSubTab::Settings, "Models"),
                    ] {
                        let active = self.sub_tab == tab;
                        let compact_lbl = if avail_w < 340.0 {
                            match tab {
                                AiSubTab::Audit => "Audit",
                                AiSubTab::Inspect => "Inspect",
                                AiSubTab::Chat => "Chat",
                                AiSubTab::Settings => "Models",
                            }
                        } else {
                            label
                        };
                        if pill_button(ui, compact_lbl, active, palette) {
                            self.sub_tab = tab;
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Quick provider readiness dot
                        let ready = settings.is_configured_for_cloud();
                        let dot_col = if ready {
                            palette.success
                        } else {
                            palette.warning
                        };
                        let status_text = if avail_w >= 380.0 {
                            settings.provider.short_label()
                        } else {
                            ""
                        };
                        let resp = ui
                            .horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                if !status_text.is_empty() {
                                    ui.label(
                                        RichText::new(status_text)
                                            .size(11.0)
                                            .color(palette.text_muted),
                                    );
                                }
                                let (r, _) =
                                    ui.allocate_exact_size(Vec2::new(8.0, 8.0), Sense::click());
                                ui.painter().circle_filled(r.center(), 3.6, dot_col);
                            })
                            .response;
                        let tip = if ready {
                            format!(
                                "Active AI: {} ({})\nClick to configure free models",
                                settings.provider.label(),
                                settings.active_model()
                            )
                        } else {
                            format!(
                                "{} needs a free API key (no credit card). Click Models to set up.",
                                settings.provider.label()
                            )
                        };
                        if resp.on_hover_text(tip).clicked() {
                            self.sub_tab = AiSubTab::Settings;
                        }
                    });
                });
            });

        // Thin animated progress bar whenever AI is working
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

        // Inline error banner if last AI call failed
        if let Some(err) = self.last_error.clone() {
            let mut dismiss = false;
            let mut open_settings = false;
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
                            .size(11.5)
                            .color(palette.danger),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.small_button("Open Free Models Setup").clicked() {
                            open_settings = true;
                        }
                        if ui.small_button("Dismiss").clicked() {
                            dismiss = true;
                        }
                    });
                });
            if open_settings {
                self.sub_tab = AiSubTab::Settings;
                self.last_error = None;
            } else if dismiss {
                self.last_error = None;
            }
        }

        // Busy indicator strip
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
                                .size(11.8)
                                .color(palette.accent),
                        );
                    });
                });
        }

        match self.sub_tab {
            AiSubTab::Audit => {
                self.show_audit_tab(ui, palette, settings, size_unit, has_tree, is_scanning)
            }
            AiSubTab::Inspect => {
                self.show_inspect_tab(ui, palette, settings, size_unit, selected_item)
            }
            AiSubTab::Chat => self.show_chat_tab(ui, palette, settings, has_tree),
            AiSubTab::Settings => self.show_settings_tab(ui, palette, settings),
        }
    }

    fn show_audit_tab(
        &mut self,
        ui: &mut Ui,
        palette: &Palette,
        settings: &AiSettings,
        size_unit: SizeUnit,
        has_tree: bool,
        is_scanning: bool,
    ) -> AiAdvisorAction {
        let mut action = AiAdvisorAction::None;

        if !has_tree {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new("Sync a drive or folder first to run Smart AI Cleanup Audit.")
                        .size(12.5)
                        .color(palette.text_muted),
                );
            });
            return action;
        }

        // Top Action & Reclaimable Summary Card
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
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);
                    metric_chip(
                        ui,
                        "Safe to Free",
                        &format_bytes(safe_bytes, size_unit),
                        palette.success,
                        palette,
                    );
                    metric_chip(
                        ui,
                        "Unused / Review",
                        &format_bytes(caution_bytes, size_unit),
                        palette.warning,
                        palette,
                    );
                    if let Some(ref model) = ai_model_used {
                        metric_chip(
                            ui,
                            "AI Model",
                            &truncate_middle(model, 24),
                            palette.accent,
                            palette,
                        );
                    }
                });

                ui.add_space(7.0);

                // Action buttons: Instant Local Scan + Deep AI Analysis
                let is_busy = self.busy_label.is_some();
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);

                    let deep_label = if settings.is_configured_for_cloud() {
                        "Deep AI Analysis"
                    } else {
                        "Setup Free AI Model"
                    };
                    let deep_btn = egui::Button::new(
                        RichText::new(deep_label)
                            .strong()
                            .size(12.0)
                            .color(palette.accent_btn_fg),
                    )
                    .fill(palette.accent_btn_bg)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(6))
                    .min_size(Vec2::new(0.0, 27.0));
                    if ui
                        .add_enabled(!is_busy && !is_scanning, deep_btn)
                        .on_hover_text(
                            "Send an anonymous disk structure summary to your selected free AI model to uncover hidden app leftovers, drivers, and unused bloat",
                        )
                        .clicked()
                    {
                        if settings.is_configured_for_cloud() {
                            action = AiAdvisorAction::RunDeepAiAudit;
                        } else {
                            self.sub_tab = AiSubTab::Settings;
                        }
                    }

                    let local_btn = egui::Button::new(
                        RichText::new("Refresh Local Scan")
                            .size(11.8)
                            .color(palette.text_primary),
                    )
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(6))
                    .min_size(Vec2::new(0.0, 27.0));
                    if ui
                        .add_enabled(!is_busy && !is_scanning, local_btn)
                        .on_hover_text("Instant offline scan for Windows caches, driver leftovers, build artifacts & old unused files")
                        .clicked()
                    {
                        action = AiAdvisorAction::RunLocalAudit;
                    }
                });

                // Filter Chips
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                    for f in AuditFilter::ALL {
                        let active = self.filter == f;
                        if small_filter_chip(ui, f.label(), active, palette) {
                            self.filter = f;
                        }
                    }
                });
            });

        let (div, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
        ui.painter()
            .rect_filled(div, CornerRadius::ZERO, palette.border_subtle);

        // Reserve bottom space if any Safe items are checked for batch cleanup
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

        // Scrollable Findings List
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

                        // AI Executive Summary Card (when Deep AI Analysis ran)
                        if let Some(ref summary) = ai_summary
                            && !summary.is_empty()
                        {
                            Frame::NONE
                                .fill(palette.accent_soft)
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    palette.accent.gamma_multiply(0.42),
                                ))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new("AI Disk Overview")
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
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("No obvious clutter detected locally.")
                                        .strong()
                                        .size(13.0)
                                        .color(palette.text_secondary),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(
                                        "Try Deep AI Analysis to inspect installed apps, drivers, and unusual folders.",
                                    )
                                    .size(11.8)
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
                                    ui,
                                    finding,
                                    palette,
                                    size_unit,
                                    max_cols,
                                    settings.language == AiLanguage::Arabic,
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
                                    RichText::new("No items match this filter.")
                                        .size(12.2)
                                        .color(palette.text_muted),
                                );
                            });
                        }
                    });
            });

        if let Some(q) = ask_ai_question {
            self.sub_tab = AiSubTab::Chat;
            self.chat_input = q.clone();
            if settings.is_configured_for_cloud() {
                action = AiAdvisorAction::SendChat(q);
                self.chat_input.clear();
            }
        }

        // Sticky Batch-Clean Footer Bar for checked Safe items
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
                                "{checked_count} safe selected  •  {}",
                                format_bytes(checked_bytes, size_unit)
                            ))
                            .size(11.8)
                            .color(palette.text_secondary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let clean_btn = egui::Button::new(
                                RichText::new("Move Safe to Recycle Bin")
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
        settings: &AiSettings,
        size_unit: SizeUnit,
        selected_item: Option<&ItemInspectContext>,
    ) -> AiAdvisorAction {
        let mut action = AiAdvisorAction::None;

        let Some(item) = selected_item else {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(
                        "Click any file, folder, or driver in the tree to inspect it with AI.",
                    )
                    .size(12.5)
                    .color(palette.text_muted),
                );
            });
            return action;
        };

        // Clear stale AI answer when user selects a different node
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

                        // Item summary card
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
                                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);
                                    metric_chip(
                                        ui,
                                        "Allocated",
                                        &format_bytes(item.allocated, size_unit),
                                        palette.accent,
                                        palette,
                                    );
                                    metric_chip(
                                        ui,
                                        "Files",
                                        &format_count(item.file_count),
                                        palette.text_secondary,
                                        palette,
                                    );
                                    if let Some(d) = item.days_old {
                                        let age = format_age_human(
                                            d,
                                            settings.language == AiLanguage::Arabic,
                                        );
                                        metric_chip(
                                            ui,
                                            "Untouched",
                                            &age,
                                            if d >= settings.unused_days_threshold {
                                                palette.warning
                                            } else {
                                                palette.text_secondary
                                            },
                                            palette,
                                        );
                                    }
                                });

                                // Hard-coded Safety Shield warning if protected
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
                                                RichText::new(format!("PROTECTED: {warn}"))
                                                    .strong()
                                                    .size(11.5)
                                                    .color(palette.danger),
                                            );
                                        });
                                } else if let Some(ref hint) = item.local_hint {
                                    ui.add_space(8.0);
                                    let shaped = shape_multiline_for_display(hint, max_cols);
                                    ui.label(
                                        RichText::new(shaped.as_ref())
                                            .size(11.8)
                                            .color(palette.success),
                                    );
                                }

                                ui.add_space(10.0);
                                let is_busy = self.busy_label.is_some();
                                ui.horizontal(|ui| {
                                    let ask_lbl = if settings.is_configured_for_cloud() {
                                        "Identify with AI (What is this?)"
                                    } else {
                                        "Setup Free AI to Identify"
                                    };
                                    let ask_btn = egui::Button::new(
                                        RichText::new(ask_lbl)
                                            .strong()
                                            .size(12.0)
                                            .color(palette.accent_btn_fg),
                                    )
                                    .fill(palette.accent_btn_bg)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(6))
                                    .min_size(Vec2::new(0.0, 28.0));
                                    if ui.add_enabled(!is_busy, ask_btn).clicked() {
                                        if settings.is_configured_for_cloud() {
                                            action = AiAdvisorAction::InspectSelectedWithAi(
                                                item.node_id,
                                            );
                                        } else {
                                            self.sub_tab = AiSubTab::Settings;
                                        }
                                    }

                                    if item.protected_warning.is_none() {
                                        let del_btn = egui::Button::new(
                                            RichText::new("Recycle")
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

                        // AI Verdict Response Card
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
                                            RichText::new("AI Identification & Safety Verdict")
                                                .strong()
                                                .size(12.2)
                                                .color(palette.accent),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui.small_button("Copy").clicked() {
                                                    action =
                                                        AiAdvisorAction::CopyText(answer.clone());
                                                }
                                                ui.label(
                                                    RichText::new(truncate_middle(model_used, 24))
                                                        .size(10.5)
                                                        .color(palette.text_muted),
                                                );
                                            },
                                        );
                                    });
                                    ui.add_space(6.0);
                                    let shaped = shape_multiline_for_display(answer, max_cols);
                                    ui.label(
                                        RichText::new(shaped.as_ref())
                                            .size(12.2)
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
        settings: &AiSettings,
        has_tree: bool,
    ) -> AiAdvisorAction {
        let mut action = AiAdvisorAction::None;

        if !has_tree {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new("Sync a drive or folder first so AI can see your files.")
                        .size(12.5)
                        .color(palette.text_muted),
                );
            });
            return action;
        }

        let input_area_h = 74.0;
        let scroll_h = (ui.available_height() - input_area_h).max(100.0);

        // Chat transcript / empty starter prompts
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
                            let heading = if settings.language == AiLanguage::Arabic {
                                shape_for_display("اسأل الذكاء الاصطناعي عن أي ملف أو درايفر في جهازك")
                                    .into_owned()
                            } else {
                                "Ask AI anything about your disk, drivers, or cleanup".to_string()
                            };
                            ui.label(
                                RichText::new(heading)
                                    .strong()
                                    .size(13.0)
                                    .color(palette.text_primary),
                            );
                            ui.add_space(8.0);

                            let starters: &[(&str, &str)] = if settings.language == AiLanguage::Arabic
                            {
                                &[
                                    (
                                        "وش أقدر أحذف الآن بأمان بدون تأثير على الجهاز؟",
                                        "وش أقدر أحذف الآن بأمان بدون أي تأثير على جهازي؟ أعطني قائمة مرتبة بأكبر المساحات.",
                                    ),
                                    (
                                        "ابحث عن ملفات وبرامج غير مستخدمة من فترة طويلة",
                                        "وش أكبر الملفات والمجلدات والألعاب غير المستخدمة من فترة طويلة في جهازي؟",
                                    ),
                                    (
                                        "افحص الدرايفرات وبقايا التحديثات و AppData",
                                        "افحص مجلدات الدرايفرات و Windows و AppData وقولي وش الآمن للحذف ووش المحمي.",
                                    ),
                                    (
                                        "ليش القرص ممتلئ؟ لخّص لي أكبر المستهلكين",
                                        "ليش القرص عندي ممتلئ؟ لخّص لي وين راحت المساحة وكيف أوفر أكبر قدر بأمان.",
                                    ),
                                ]
                            } else {
                                &[
                                    (
                                        "What can I safely delete right now?",
                                        "What are the safest and largest files or folders I can delete right now without affecting my PC?",
                                    ),
                                    (
                                        "Find unused old files, apps & archives",
                                        "Which large folders, games, or archives haven't been used in a long time?",
                                    ),
                                    (
                                        "Check drivers & AppData leftovers",
                                        "Inspect my driver folders, Windows caches, and heavy AppData directories — what is safe vs protected?",
                                    ),
                                    (
                                        "Why is my drive full?",
                                        "Explain where most of my disk space went and give me a safe step-by-step cleanup plan.",
                                    ),
                                ]
                            };

                            for &(label, prompt) in starters {
                                let shaped_lbl = shape_for_display(label);
                                let btn = egui::Button::new(
                                    RichText::new(shaped_lbl.as_ref())
                                        .size(12.0)
                                        .color(palette.text_primary),
                                )
                                .fill(palette.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                .corner_radius(CornerRadius::same(7))
                                .min_size(Vec2::new(ui.available_width(), 30.0));
                                if ui.add(btn).clicked() {
                                    if settings.is_configured_for_cloud() {
                                        action = AiAdvisorAction::SendChat(prompt.to_string());
                                    } else {
                                        self.chat_input = prompt.to_string();
                                        self.sub_tab = AiSubTab::Settings;
                                    }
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
                                                RichText::new(if is_user { "You" } else { "BoughByte AI" })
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
                                                    RichText::new(format!("• {}", truncate_middle(m, 24)))
                                                        .size(10.2)
                                                        .color(palette.text_muted),
                                                );
                                            }
                                            if !is_user {
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if ui.small_button("Copy").clicked() {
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

        // Bottom Chat Input Box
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
                                    RichText::new("Ask about any file, driver, or cleanup...")
                                        .size(12.0)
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
                    if !self.chat_messages.is_empty() && ui.small_button("Clear Chat").clicked() {
                        action = AiAdvisorAction::ClearChat;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_send = !is_busy && !self.chat_input.trim().is_empty();
                        let send_btn =
                            egui::Button::new(RichText::new("Send").strong().size(11.8).color(
                                if can_send {
                                    palette.accent_btn_fg
                                } else {
                                    palette.text_muted
                                },
                            ))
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
                        if settings.is_configured_for_cloud() {
                            self.chat_input.clear();
                            action = AiAdvisorAction::SendChat(q);
                        } else {
                            self.sub_tab = AiSubTab::Settings;
                        }
                    }
                }
            });

        action
    }

    fn show_settings_tab(
        &mut self,
        ui: &mut Ui,
        palette: &Palette,
        settings: &mut AiSettings,
    ) -> AiAdvisorAction {
        let mut action = AiAdvisorAction::None;
        let mut changed = false;

        egui::ScrollArea::vertical()
            .id_salt("ai_settings_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::NONE
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("External Free AI Providers")
                                .strong()
                                .size(13.5)
                                .color(palette.text_primary),
                        );
                        ui.label(
                            RichText::new(
                                "Connect any free cloud model (no credit card) or offline Ollama/LM Studio.",
                            )
                            .size(11.5)
                            .color(palette.text_secondary),
                        );
                        ui.add_space(8.0);

                        // Provider selector cards
                        for provider in AiProvider::ALL {
                            let active = settings.provider == provider;
                            let has_key = !provider.requires_api_key()
                                || settings
                                    .api_keys
                                    .get(provider.id())
                                    .is_some_and(|k| !k.trim().is_empty());

                            let fill = if active {
                                palette.accent_soft
                            } else {
                                palette.bg_elevated
                            };
                            let border = if active {
                                palette.accent.gamma_multiply(0.75)
                            } else {
                                palette.border_subtle
                            };

                            let resp = Frame::NONE
                                .fill(fill)
                                .stroke(Stroke::new(1.0_f32, border))
                                .corner_radius(CornerRadius::same(7))
                                .inner_margin(Margin::symmetric(10, 7))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(provider.label())
                                                .strong()
                                                .size(12.2)
                                                .color(if active {
                                                    palette.accent
                                                } else {
                                                    palette.text_primary
                                                }),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                let badge = if !provider.requires_api_key() {
                                                    ("NO KEY", palette.success)
                                                } else if has_key {
                                                    ("READY", palette.success)
                                                } else {
                                                    ("FREE KEY", palette.warning)
                                                };
                                                ui.label(
                                                    RichText::new(badge.0)
                                                        .strong()
                                                        .size(9.8)
                                                        .color(badge.1),
                                                );
                                            },
                                        );
                                    });
                                    ui.label(
                                        RichText::new(provider.tagline())
                                            .size(11.0)
                                            .color(palette.text_muted),
                                    );
                                })
                                .response
                                .interact(Sense::click());

                            if resp.clicked() && settings.provider != provider {
                                settings.switch_provider(provider);
                                self.live_models.clear();
                                self.test_status = None;
                                changed = true;
                            }
                            ui.add_space(4.0);
                        }

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(8.0);

                        // API Key section (for cloud providers)
                        let provider = settings.provider;
                        if provider != AiProvider::OllamaLocal {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(if provider.requires_api_key() {
                                        "API Key (Saved locally)"
                                    } else {
                                        "API Key (Optional)"
                                    })
                                    .strong()
                                    .size(12.0)
                                    .color(palette.text_primary),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if let Some(url) = provider.free_key_url() {
                                        let key_btn = egui::Button::new(
                                            RichText::new(format!(
                                                "{} ->",
                                                provider.free_key_button_label()
                                            ))
                                            .strong()
                                            .size(11.2)
                                            .color(palette.accent),
                                        )
                                        .fill(palette.accent_soft)
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            palette.accent.gamma_multiply(0.5),
                                        ))
                                        .corner_radius(CornerRadius::same(5));
                                        if ui.add(key_btn).clicked() {
                                            action = AiAdvisorAction::OpenUrl(url.to_string());
                                        }
                                    }
                                });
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
                                        let w = (ui.available_width() - 62.0).max(120.0);
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(&mut key_buf)
                                                    .password(!self.show_api_key)
                                                    .frame(false)
                                                    .desired_width(w)
                                                    .hint_text("Paste your free API key here..."),
                                            )
                                            .changed()
                                        {
                                            settings.set_active_api_key(key_buf.clone());
                                            changed = true;
                                        }
                                    });
                                if ui
                                    .button(if self.show_api_key { "Hide" } else { "Show" })
                                    .clicked()
                                {
                                    self.show_api_key = !self.show_api_key;
                                }
                            });
                            ui.add_space(8.0);
                        } else if let Some(url) = provider.free_key_url() {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Runs 100% locally — zero API key required.")
                                        .size(11.5)
                                        .color(palette.success),
                                );
                                if ui.small_button("Download Ollama ->").clicked() {
                                    action = AiAdvisorAction::OpenUrl(url.to_string());
                                }
                            });
                            ui.add_space(6.0);
                        }

                        // Editable Base URL for Local AI or Custom OpenAI API
                        if matches!(provider, AiProvider::OllamaLocal | AiProvider::Custom) {
                            ui.label(
                                RichText::new("Base URL (OpenAI-compatible)")
                                    .strong()
                                    .size(12.0)
                                    .color(palette.text_primary),
                            );
                            ui.add_space(3.0);
                            let url_ref = if provider == AiProvider::OllamaLocal {
                                &mut settings.local_base_url
                            } else {
                                &mut settings.custom_base_url
                            };
                            Frame::NONE
                                .fill(palette.bg_input)
                                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(url_ref)
                                                .frame(false)
                                                .desired_width(ui.available_width()),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                });
                            ui.add_space(8.0);
                        }

                        // Model Selection + Fetch Live Free Models
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Model")
                                    .strong()
                                    .size(12.0)
                                    .color(palette.text_primary),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let fetch_btn = egui::Button::new(
                                    RichText::new(if self.fetching_models {
                                        "Fetching..."
                                    } else {
                                        "Fetch Live Models"
                                    })
                                    .size(11.2)
                                    .color(palette.text_primary),
                                )
                                .fill(palette.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                .corner_radius(CornerRadius::same(5));
                                if ui
                                    .add_enabled(!self.fetching_models, fetch_btn)
                                    .on_hover_text("Load latest active free models from the provider")
                                    .clicked()
                                {
                                    action = AiAdvisorAction::FetchModels;
                                }
                            });
                        });
                        ui.add_space(4.0);

                        // Preset + Live model selector dropdown
                        let current_model_display = truncate_middle(&settings.model, 36);
                        egui::ComboBox::from_id_salt("ai_model_combo")
                            .width(ui.available_width())
                            .selected_text(current_model_display)
                            .show_ui(ui, |ui| {
                                if !self.live_models.is_empty() {
                                    ui.label(
                                        RichText::new("Live Models")
                                            .strong()
                                            .size(10.8)
                                            .color(palette.accent),
                                    );
                                    for (id, label) in &self.live_models {
                                        let text = if label == id {
                                            id.clone()
                                        } else {
                                            format!("{label} ({id})")
                                        };
                                        if ui
                                            .selectable_label(settings.model == *id, text)
                                            .clicked()
                                        {
                                            settings.model = id.clone();
                                            changed = true;
                                        }
                                    }
                                    ui.separator();
                                }
                                ui.label(
                                    RichText::new("Recommended Presets")
                                        .strong()
                                        .size(10.8)
                                        .color(palette.text_muted),
                                );
                                for &(id, label) in provider.preset_models() {
                                    if ui
                                        .selectable_label(
                                            settings.model == id,
                                            format!("{label} — {id}"),
                                        )
                                        .clicked()
                                    {
                                        settings.model = id.to_string();
                                        changed = true;
                                    }
                                }
                            });

                        ui.add_space(5.0);
                        // Custom Model ID override input
                        Frame::NONE
                            .fill(palette.bg_input)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut settings.model)
                                            .frame(false)
                                            .desired_width(ui.available_width())
                                            .hint_text("Or type any model ID..."),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            });

                        ui.add_space(10.0);

                        // Test Connection Button + Status
                        ui.horizontal(|ui| {
                            let test_btn = egui::Button::new(
                                RichText::new("Test Connection")
                                    .strong()
                                    .size(12.0)
                                    .color(palette.accent_btn_fg),
                            )
                            .fill(palette.accent_btn_bg)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(124.0, 28.0));
                            if ui
                                .add_enabled(self.busy_label.is_none(), test_btn)
                                .clicked()
                            {
                                action = AiAdvisorAction::TestConnection;
                            }

                            if let Some((ok, ref msg)) = self.test_status {
                                ui.label(
                                    RichText::new(msg).size(11.4).color(if ok {
                                        palette.success
                                    } else {
                                        palette.danger
                                    }),
                                );
                            }
                        });

                        ui.add_space(12.0);
                        ui.separator();
                        ui.add_space(8.0);

                        // Language, Privacy & Unused Threshold Preferences
                        ui.label(
                            RichText::new("Preferences & Privacy")
                                .strong()
                                .size(12.5)
                                .color(palette.text_primary),
                        );
                        ui.add_space(6.0);

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("AI Language:")
                                    .size(11.8)
                                    .color(palette.text_secondary),
                            );
                            for lang in AiLanguage::ALL {
                                let lbl = shape_for_display(lang.label());
                                if pill_button(ui, lbl.as_ref(), settings.language == lang, palette)
                                {
                                    settings.language = lang;
                                    changed = true;
                                }
                            }
                        });

                        ui.add_space(6.0);
                        if ui
                            .checkbox(
                                &mut settings.anonymize_username,
                                RichText::new("Hide Windows username in cloud AI requests")
                                    .size(11.8)
                                    .color(palette.text_primary),
                            )
                            .on_hover_text(
                                "Replaces C:\\Users\\<YourName> with C:\\Users\\<USER> before sending to cloud providers and restores it locally.",
                            )
                            .changed()
                        {
                            changed = true;
                        }

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Flag unused items older than:")
                                    .size(11.8)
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
    size_unit: SizeUnit,
    max_cols: usize,
    is_ar: bool,
) -> CardAction {
    let mut act = CardAction::None;

    let (safety_col, safety_bg) = match finding.safety {
        SafetyLevel::Safe => (palette.success, palette.success.gamma_multiply(0.16)),
        SafetyLevel::Caution => (palette.warning, palette.warning.gamma_multiply(0.16)),
        SafetyLevel::DoNotDelete => (palette.danger, palette.danger.gamma_multiply(0.16)),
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

            // Row 1: Checkbox (for safe items) + Safety pill + Category + AI tag + Allocated size
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                if finding.safety == SafetyLevel::Safe && finding.node_id.is_some() {
                    ui.checkbox(&mut finding.selected_for_clean, "");
                }

                badge_pill(ui, finding.safety.label(), safety_col, safety_bg);
                badge_pill(
                    ui,
                    finding.category.label(),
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
                                .size(11.8)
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
                    .size(12.4)
                    .color(palette.text_primary),
            );

            // Row 3: Path + optional unused age
            let path_str = finding.path.to_string_lossy();
            let trunc_path = truncate_middle(&path_str, 58);
            let shaped_path = shape_for_display(&trunc_path);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(
                    RichText::new(shaped_path.as_ref())
                        .monospace()
                        .size(10.6)
                        .color(palette.text_muted),
                )
                .on_hover_text(path_str.as_ref());
                if let Some(d) = finding.days_unused
                    && d >= 30
                {
                    let age = format_age_human(d, is_ar);
                    let shaped_age = shape_for_display(&age);
                    ui.label(
                        RichText::new(format!("• {}", shaped_age.as_ref()))
                            .size(10.6)
                            .color(palette.warning),
                    );
                }
            });

            ui.add_space(4.0);

            // Row 4: Explanation
            let shaped_reason = shape_multiline_for_display(&finding.reason, max_cols);
            ui.label(
                RichText::new(shaped_reason.as_ref())
                    .size(11.6)
                    .color(palette.text_secondary),
            );

            // Row 5: Action buttons
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if let Some(nid) = finding.node_id {
                    if small_action_btn(ui, "Locate", palette.text_primary, palette.bg_panel, palette)
                    {
                        act = CardAction::Locate(nid);
                    }
                    if finding.safety != SafetyLevel::DoNotDelete
                        && small_action_btn(
                            ui,
                            "Recycle",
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
                if small_action_btn(ui, "Ask AI", palette.text_secondary, palette.bg_panel, palette)
                {
                    let q = if is_ar {
                        format!(
                            "اشرح لي بالتفصيل ما هو {} وهل حذفه آمن تماماً؟",
                            finding.path.display()
                        )
                    } else {
                        format!(
                            "Explain in detail what {} is and whether it is completely safe to delete.",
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
    let btn = egui::Button::new(RichText::new(label).size(11.5).color(if active {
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
    let btn = egui::Button::new(RichText::new(label).size(11.0).color(if active {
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
                ui.label(RichText::new(label).size(10.8).color(palette.text_muted));
                ui.label(
                    RichText::new(value)
                        .strong()
                        .monospace()
                        .size(11.4)
                        .color(value_col),
                );
            });
        });
}
