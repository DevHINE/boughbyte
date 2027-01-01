use crate::ui::i18n::{AppLanguage, TextKey, tr};
use crate::ui::theme::{Palette, ThemeMode, draw_close_icon};
use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Sense, Stroke, Ui, Vec2,
};

pub const GITHUB_ISSUES_NEW_URL: &str = "https://github.com/DevHINE/boughbyte/issues/new";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FeedbackCategory {
    #[default]
    Bug,
    Feature,
    Other,
}

impl FeedbackCategory {
    pub const ALL: [FeedbackCategory; 3] = [
        FeedbackCategory::Bug,
        FeedbackCategory::Feature,
        FeedbackCategory::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FeedbackCategory::Bug => "Bug Report",
            FeedbackCategory::Feature => "Feature Idea",
            FeedbackCategory::Other => "Other",
        }
    }

    pub fn title_prefix(self) -> &'static str {
        match self {
            FeedbackCategory::Bug => "[Bug]",
            FeedbackCategory::Feature => "[Feature]",
            FeedbackCategory::Other => "[Feedback]",
        }
    }

    pub fn github_label(self) -> &'static str {
        match self {
            FeedbackCategory::Bug => "bug",
            FeedbackCategory::Feature => "enhancement",
            FeedbackCategory::Other => "feedback",
        }
    }

    pub fn default_title(self) -> &'static str {
        match self {
            FeedbackCategory::Bug => "Bug report",
            FeedbackCategory::Feature => "Feature idea",
            FeedbackCategory::Other => "Feedback",
        }
    }

    pub fn details_placeholder(self) -> &'static str {
        match self {
            FeedbackCategory::Bug => "What went wrong? What did you expect? Steps to reproduce...",
            FeedbackCategory::Feature => {
                "What would you like BoughByte to do, and when/where would you use it?"
            }
            FeedbackCategory::Other => "Share your question, suggestion, or feedback...",
        }
    }

    pub fn details_hint(self) -> &'static str {
        match self {
            FeedbackCategory::Bug => {
                "Include what happened, what you expected, and steps to reproduce."
            }
            FeedbackCategory::Feature => {
                "Describe the workflow or problem this would solve for you."
            }
            FeedbackCategory::Other => {
                "Questions, polish ideas, or general impressions are all welcome."
            }
        }
    }
}

/// 100% anonymous diagnostic context attached to feedback reports when opted in.
/// Contains ZERO usernames, ZERO drive letters, and ZERO real file or folder paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedbackContext {
    pub version: &'static str,
    pub platform: &'static str,
    pub elevated: bool,
    pub scan_engine: &'static str,
    pub target_kind: &'static str,
    pub theme: &'static str,
    pub active_tab: &'static str,
    pub right_panel_open: bool,
    pub ui_zoom_pct: u32,
    pub window_size: [u32; 2],
    pub cache_enabled: bool,
    pub skipped_errors: u64,
}

impl FeedbackContext {
    pub fn summary_line(self) -> String {
        let elev = if self.elevated { "Yes" } else { "No" };
        let cache = if self.cache_enabled { "On" } else { "Off" };
        format!(
            "v{}  •  {}  •  Elevated: {}  •  {}  •  {}  •  {}% ({}x{})  •  Cache: {}",
            self.version,
            self.platform,
            elev,
            self.scan_engine,
            self.theme,
            self.ui_zoom_pct,
            self.window_size[0],
            self.window_size[1],
            cache,
        )
    }

    pub fn markdown_block(self) -> String {
        let yn = |b: bool| if b { "Yes" } else { "No" };
        format!(
            "### Diagnostics (anonymous)\n\
             - App: BoughByte v{}\n\
             - Platform: {}\n\
             - Elevated: {}\n\
             - Scan Engine: {}\n\
             - Target Kind: {}\n\
             - Theme: {}\n\
             - Active Tab: {}\n\
             - Right Panel Open: {}\n\
             - UI Zoom: {}%\n\
             - Window Size: {}x{}\n\
             - Cache Enabled: {}\n\
             - Skipped Errors: {}",
            self.version,
            self.platform,
            yn(self.elevated),
            self.scan_engine,
            self.target_kind,
            self.theme,
            self.active_tab,
            yn(self.right_panel_open),
            self.ui_zoom_pct,
            self.window_size[0],
            self.window_size[1],
            yn(self.cache_enabled),
            self.skipped_errors,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedbackAction {
    None,
    SubmittedGithub(String),
    CopiedText(String),
}

#[derive(Debug, Clone)]
pub struct FeedbackModalState {
    pub open: bool,
    pub category: FeedbackCategory,
    pub title: String,
    pub details: String,
    pub include_app_info: bool,
}

impl Default for FeedbackModalState {
    fn default() -> Self {
        Self {
            open: false,
            category: FeedbackCategory::Bug,
            title: String::new(),
            details: String::new(),
            include_app_info: true,
        }
    }
}

impl FeedbackModalState {
    pub fn open_fresh(&mut self) {
        self.open = true;
    }

    pub fn reset_and_close(&mut self) {
        self.open = false;
        self.title.clear();
        self.details.clear();
        self.category = FeedbackCategory::Bug;
        self.include_app_info = true;
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        palette: &Palette,
        lang: AppLanguage,
        diag: FeedbackContext,
    ) -> FeedbackAction {
        if !self.open {
            return FeedbackAction::None;
        }

        let mut action = FeedbackAction::None;
        let mut close_clicked = false;
        let mut submit_clicked = false;
        let mut copy_clicked = false;

        // Subtle dimmed backdrop scrim
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("feedback_modal_scrim"))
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

        let modal_w = (screen.width() - 40.0).clamp(320.0, 480.0);

        egui::Area::new(egui::Id::new("feedback_modal"))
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
                    .inner_margin(Margin::same(20))
                    .show(ui, |ui| {
                        ui.set_width(modal_w);

                        // Header: Title + Close `×` button
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(tr(lang, TextKey::SendFeedback).as_ref())
                                        .strong()
                                        .size(16.0)
                                        .color(palette.text_primary),
                                );
                                ui.label(
                                    RichText::new(tr(lang, TextKey::FeedbackSubtitle).as_ref())
                                        .size(11.8)
                                        .color(palette.text_secondary),
                                );
                            });

                            ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                                let (close_rect, close_resp) = ui
                                    .allocate_exact_size(Vec2::new(24.0, 24.0), Sense::click());
                                if close_resp.hovered() {
                                    ui.painter().rect_filled(
                                        close_rect,
                                        CornerRadius::same(6),
                                        palette.bg_row_hover,
                                    );
                                }
                                draw_close_icon(
                                    ui.painter(),
                                    close_rect.center(),
                                    4.2,
                                    if close_resp.hovered() {
                                        palette.text_primary
                                    } else {
                                        palette.text_muted
                                    },
                                );
                                if close_resp.on_hover_text("Close (Esc)").clicked() {
                                    close_clicked = true;
                                }
                            });
                        });

                        ui.add_space(12.0);

                        // Category Pills
                        ui.label(
                            RichText::new(tr(lang, TextKey::Category).as_ref())
                                .strong()
                                .size(11.5)
                                .color(palette.text_secondary),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for cat in FeedbackCategory::ALL {
                                let active = self.category == cat;
                                let cat_key = match cat {
                                    FeedbackCategory::Bug => TextKey::BugReport,
                                    FeedbackCategory::Feature => TextKey::FeatureIdea,
                                    FeedbackCategory::Other => TextKey::Other,
                                };
                                if category_pill(ui, tr(lang, cat_key).as_ref(), active, palette) {
                                    self.category = cat;
                                }
                            }
                        });

                        ui.add_space(12.0);

                        // Title input with live category prefix hint
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr(lang, TextKey::Title).as_ref())
                                    .strong()
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "auto-tagged as {}",
                                    self.category.title_prefix()
                                ))
                                .size(10.8)
                                .color(palette.text_muted),
                            );
                        });
                        ui.add_space(4.0);
                        Frame::NONE
                            .fill(palette.bg_input)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(9, 6))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.title)
                                        .frame(false)
                                        .desired_width(ui.available_width())
                                        .hint_text(
                                            RichText::new("Brief summary...")
                                                .size(12.5)
                                                .color(palette.text_muted),
                                        ),
                                );
                            });

                        ui.add_space(10.0);

                        // Details multiline input with contextual prompt hint
                        ui.label(
                            RichText::new(tr(lang, TextKey::Details).as_ref())
                                .strong()
                                .size(11.5)
                                .color(palette.text_secondary),
                        );
                        ui.label(
                            RichText::new(self.category.details_hint())
                                .size(10.8)
                                .color(palette.text_muted),
                        );
                        ui.add_space(4.0);
                        Frame::NONE
                            .fill(palette.bg_input)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(9, 6))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(118.0)
                                    .show(ui, |ui| {
                                        ui.add(
                                            egui::TextEdit::multiline(&mut self.details)
                                                .frame(false)
                                                .desired_rows(5)
                                                .desired_width(ui.available_width())
                                                .hint_text(
                                                    RichText::new(
                                                        self.category.details_placeholder(),
                                                    )
                                                    .size(12.2)
                                                    .color(palette.text_muted),
                                                ),
                                        );
                                    });
                            });

                        ui.add_space(12.0);

                        // Anonymous app diagnostics checkbox + preview
                        Frame::NONE
                            .fill(palette.bg_panel)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(10, 7))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.checkbox(
                                    &mut self.include_app_info,
                                    RichText::new(tr(lang, TextKey::IncludeDiagnostics).as_ref())
                                        .size(12.0)
                                        .color(palette.text_primary),
                                );
                                ui.label(
                                    RichText::new(diag.summary_line())
                                        .size(10.6)
                                        .color(palette.text_muted),
                                );
                            });

                        ui.add_space(16.0);

                        // Footer Actions
                        let has_content =
                            !self.title.trim().is_empty() || !self.details.trim().is_empty();
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;

                            let submit_btn = egui::Button::new(
                                RichText::new(tr(lang, TextKey::SendViaGithub).as_ref())
                                    .strong()
                                    .size(12.5)
                                    .color(if has_content {
                                        palette.accent_btn_fg
                                    } else {
                                        palette.text_muted
                                    }),
                            )
                            .fill(if has_content {
                                palette.accent_btn_bg
                            } else {
                                palette.bg_panel
                            })
                            .stroke(if has_content {
                                Stroke::NONE
                            } else {
                                Stroke::new(1.0_f32, palette.border_subtle)
                            })
                            .corner_radius(CornerRadius::same(7))
                            .min_size(Vec2::new(164.0, 32.0));
                            if ui
                                .add_enabled(has_content, submit_btn)
                                .on_hover_text(
                                    "Opens a pre-filled GitHub Issue in your browser (no private files sent)",
                                )
                                .clicked()
                            {
                                submit_clicked = true;
                            }

                            let copy_btn = egui::Button::new(
                                RichText::new(tr(lang, TextKey::CopyText).as_ref())
                                    .size(12.5)
                                    .color(if has_content {
                                        palette.text_secondary
                                    } else {
                                        palette.text_muted
                                    }),
                            )
                            .fill(palette.bg_panel)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(7))
                            .min_size(Vec2::new(92.0, 32.0));
                            if ui
                                .add_enabled(has_content, copy_btn)
                                .on_hover_text("Copy formatted feedback report to clipboard")
                                .clicked()
                            {
                                copy_clicked = true;
                            }
                        });
                    });
            });

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close_clicked = true;
        }

        let opt_diag = self.include_app_info.then_some(diag);
        if submit_clicked {
            let url = build_github_issue_url(self.category, &self.title, &self.details, opt_diag);
            self.reset_and_close();
            action = FeedbackAction::SubmittedGithub(url);
        } else if copy_clicked {
            let text = format_clipboard_report(self.category, &self.title, &self.details, opt_diag);
            action = FeedbackAction::CopiedText(text);
        } else if close_clicked {
            self.open = false;
        }

        action
    }
}

fn category_pill(ui: &mut Ui, label: &str, active: bool, palette: &Palette) -> bool {
    let btn = egui::Button::new(RichText::new(label).size(12.0).color(if active {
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
            palette.accent.gamma_multiply(0.65)
        } else {
            palette.border_subtle
        },
    ))
    .corner_radius(CornerRadius::same(6))
    .min_size(Vec2::new(0.0, 26.0));
    ui.add(btn).clicked()
}

/// Auto-prefixes the issue title with `[Bug] `, `[Feature] `, or `[Feedback] ` while
/// avoiding double-prefixing if the user already typed the category prefix.
pub fn format_issue_title(category: FeedbackCategory, title: &str) -> String {
    let prefix = category.title_prefix();
    let clean = title.trim();
    if clean.is_empty() {
        return format!("{prefix} {}", category.default_title());
    }
    if clean.len() >= prefix.len()
        && clean
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    {
        let rest = clean[prefix.len()..].trim();
        if rest.is_empty() {
            return format!("{prefix} {}", category.default_title());
        }
        return format!("{prefix} {rest}");
    }
    format!("{prefix} {clean}")
}

/// Pure-Rust RFC 3986 percent-encoder for query parameters (UTF-8 safe, zero extra crates).
pub fn percent_encode(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len() + input.len() / 4);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

pub fn format_feedback_body(
    category: FeedbackCategory,
    details: &str,
    diag: Option<FeedbackContext>,
) -> String {
    let trimmed = details.trim();
    let details_section = if trimmed.is_empty() {
        "_No additional details provided._"
    } else {
        trimmed
    };
    let mut body = format!(
        "### Category\n{}\n\n### Details\n{}",
        category.label(),
        details_section
    );
    if let Some(info) = diag {
        body.push_str("\n\n");
        body.push_str(&info.markdown_block());
    }
    body
}

pub fn format_clipboard_report(
    category: FeedbackCategory,
    title: &str,
    details: &str,
    diag: Option<FeedbackContext>,
) -> String {
    let prefixed_title = format_issue_title(category, title);
    let body = format_feedback_body(category, details, diag);
    format!("{prefixed_title}\n\n{body}")
}

pub fn build_github_issue_url(
    category: FeedbackCategory,
    title: &str,
    details: &str,
    diag: Option<FeedbackContext>,
) -> String {
    let prefixed_title = format_issue_title(category, title);
    let body = format_feedback_body(category, details, diag);
    format!(
        "{}?title={}&body={}&labels={}",
        GITHUB_ISSUES_NEW_URL,
        percent_encode(&prefixed_title),
        percent_encode(&body),
        percent_encode(category.github_label()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_context() -> FeedbackContext {
        FeedbackContext {
            version: "0.3.3",
            platform: "Windows x86_64",
            elevated: true,
            scan_engine: "NTFS MFT",
            target_kind: "Drive",
            theme: "Dark",
            active_tab: "Treemap",
            right_panel_open: true,
            ui_zoom_pct: 125,
            window_size: [1040, 680],
            cache_enabled: true,
            skipped_errors: 4,
        }
    }

    #[test]
    fn percent_encode_handles_ascii_reserved_and_unicode_arabic() {
        assert_eq!(percent_encode("Hello_World-1.0~"), "Hello_World-1.0~");
        assert_eq!(
            percent_encode("a & b = c? #1 + 2\nline2"),
            "a%20%26%20b%20%3D%20c%3F%20%231%20%2B%202%0Aline2"
        );
        // UTF-8 encoding of Arabic word "تكبير" (5 Arabic letters = 10 UTF-8 bytes)
        let encoded = percent_encode("تكبير");
        assert!(encoded.starts_with('%'));
        assert!(encoded.is_ascii());
        assert_eq!(encoded, "%D8%AA%D9%83%D8%A8%D9%8A%D8%B1");
    }

    #[test]
    fn title_prefix_handles_all_categories_and_avoids_double_prefix() {
        assert_eq!(
            format_issue_title(FeedbackCategory::Bug, "Drive switch freezes"),
            "[Bug] Drive switch freezes"
        );
        assert_eq!(
            format_issue_title(FeedbackCategory::Bug, "[Bug] Already prefixed"),
            "[Bug] Already prefixed"
        );
        assert_eq!(
            format_issue_title(FeedbackCategory::Bug, "  [bug]   lowercase prefix "),
            "[Bug] lowercase prefix"
        );
        assert_eq!(
            format_issue_title(FeedbackCategory::Feature, "Add diff column"),
            "[Feature] Add diff column"
        );
        assert_eq!(
            format_issue_title(FeedbackCategory::Feature, "[FEATURE] Add diff column"),
            "[Feature] Add diff column"
        );
        assert_eq!(
            format_issue_title(FeedbackCategory::Other, "Love the speed"),
            "[Feedback] Love the speed"
        );
        assert_eq!(
            format_issue_title(FeedbackCategory::Other, "[feedback] Love the speed"),
            "[Feedback] Love the speed"
        );
        assert_eq!(
            format_issue_title(FeedbackCategory::Other, "   "),
            "[Feedback] Feedback"
        );
    }

    #[test]
    fn github_issue_url_and_anonymous_diagnostics_contain_zero_paths() {
        let diag = sample_context();

        let bug_url = build_github_issue_url(
            FeedbackCategory::Bug,
            "Zoom too fast",
            "Wheel jumps quickly & overlaps toolbar",
            Some(diag),
        );
        assert!(bug_url.starts_with("https://github.com/DevHINE/boughbyte/issues/new?"));
        assert!(bug_url.contains("title=%5BBug%5D%20Zoom%20too%20fast"));
        assert!(bug_url.contains("labels=bug"));
        assert!(bug_url.contains("BoughByte%20v0.3.3"));
        assert!(bug_url.contains("Windows%20x86_64"));
        assert!(bug_url.contains("Elevated%3A%20Yes"));
        assert!(bug_url.contains("Scan%20Engine%3A%20NTFS%20MFT"));
        assert!(bug_url.contains("Target%20Kind%3A%20Drive"));
        assert!(bug_url.contains("Theme%3A%20Dark"));
        assert!(bug_url.contains("Active%20Tab%3A%20Treemap"));
        assert!(bug_url.contains("Right%20Panel%20Open%3A%20Yes"));
        assert!(bug_url.contains("UI%20Zoom%3A%20125%25"));
        assert!(bug_url.contains("Window%20Size%3A%201040x680"));
        assert!(bug_url.contains("Cache%20Enabled%3A%20Yes"));
        assert!(bug_url.contains("Skipped%20Errors%3A%204"));

        let body = format_feedback_body(FeedbackCategory::Bug, "Steps here", Some(diag));
        assert!(body.contains("### Category\nBug Report"));
        assert!(body.contains("### Details\nSteps here"));
        assert!(body.contains("### Diagnostics (anonymous)"));
        // Verify zero filesystem path or user profile leakage in diagnostics
        let diag_block = diag.markdown_block();
        assert!(!diag_block.contains("C:\\"));
        assert!(!diag_block.contains("Users"));
        assert!(!diag_block.contains("/home/"));

        let feat_url = build_github_issue_url(
            FeedbackCategory::Feature,
            "Add dark AMOLED theme",
            "Pure black background option",
            None,
        );
        assert!(feat_url.contains("title=%5BFeature%5D%20Add%20dark%20AMOLED%20theme"));
        assert!(feat_url.contains("labels=enhancement"));
        assert!(!feat_url.contains("Diagnostics"));

        // Empty title falls back cleanly while preserving Arabic details
        let other_url = build_github_issue_url(
            FeedbackCategory::Other,
            "   ",
            "اقتراح تحسين الواجهة",
            Some(diag),
        );
        assert!(other_url.contains("title=%5BFeedback%5D%20Feedback"));
        assert!(other_url.contains("labels=feedback"));
        assert!(other_url.contains("%D8%A7%D9%82%D8%AA%D8%B1%D8%A7%D8%AD"));
    }

    #[test]
    fn contextual_placeholders_match_category() {
        assert!(
            FeedbackCategory::Bug
                .details_placeholder()
                .contains("Steps to reproduce")
        );
        assert!(
            FeedbackCategory::Feature
                .details_placeholder()
                .contains("when/where would you use it")
        );
        assert!(
            FeedbackCategory::Other
                .details_placeholder()
                .contains("question, suggestion, or feedback")
        );
    }
}
