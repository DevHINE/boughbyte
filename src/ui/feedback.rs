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
}

#[derive(Debug, Clone, Copy)]
pub struct AppDiagnostics {
    pub version: &'static str,
    pub is_elevated: bool,
    pub ui_zoom: f32,
}

impl AppDiagnostics {
    pub fn summary_line(self) -> String {
        let elev = if self.is_elevated { "Yes" } else { "No" };
        format!(
            "BoughByte v{}  •  Windows x86_64  •  Elevated: {}  •  Zoom: {:.0}%",
            self.version,
            elev,
            self.ui_zoom * 100.0
        )
    }

    pub fn markdown_block(self) -> String {
        let elev = if self.is_elevated { "Yes" } else { "No" };
        format!(
            "---\n**App Info (anonymous)**\n- App: BoughByte v{}\n- Platform: Windows x86_64\n- Elevated: {}\n- UI Zoom: {:.0}%",
            self.version,
            elev,
            self.ui_zoom * 100.0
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
        diag: AppDiagnostics,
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

        let modal_w = (screen.width() - 40.0).clamp(320.0, 460.0);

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
                                    RichText::new("Send Feedback")
                                        .strong()
                                        .size(16.0)
                                        .color(palette.text_primary),
                                );
                                ui.label(
                                    RichText::new("Report a bug or suggest a feature for BoughByte")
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
                            RichText::new("Category")
                                .strong()
                                .size(11.5)
                                .color(palette.text_secondary),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for cat in FeedbackCategory::ALL {
                                let active = self.category == cat;
                                if category_pill(ui, cat.label(), active, palette) {
                                    self.category = cat;
                                }
                            }
                        });

                        ui.add_space(12.0);

                        // Title input
                        ui.label(
                            RichText::new("Title")
                                .strong()
                                .size(11.5)
                                .color(palette.text_secondary),
                        );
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

                        // Details multiline input
                        ui.label(
                            RichText::new("Details")
                                .strong()
                                .size(11.5)
                                .color(palette.text_secondary),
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
                                                        "Describe what happened or what you'd like to see...",
                                                    )
                                                    .size(12.2)
                                                    .color(palette.text_muted),
                                                ),
                                        );
                                    });
                            });

                        ui.add_space(12.0);

                        // Anonymous app info checkbox
                        Frame::NONE
                            .fill(palette.bg_panel)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(10, 7))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.checkbox(
                                    &mut self.include_app_info,
                                    RichText::new("Include anonymous app info")
                                        .size(12.2)
                                        .color(palette.text_primary),
                                );
                                ui.label(
                                    RichText::new(diag.summary_line())
                                        .size(10.8)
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
                                RichText::new("Send via GitHub Issues")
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
                                RichText::new("Copy Text").size(12.5).color(if has_content {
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
    diag: Option<AppDiagnostics>,
) -> String {
    let trimmed = details.trim();
    let mut body = String::new();
    if trimmed.is_empty() {
        body.push_str(&format!("_{}_\n", category.label()));
    } else {
        body.push_str(trimmed);
    }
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
    diag: Option<AppDiagnostics>,
) -> String {
    let clean_title = title.trim();
    let effective_title = if clean_title.is_empty() {
        category.default_title()
    } else {
        clean_title
    };
    let body = format_feedback_body(category, details, diag);
    format!("[{}] {}\n\n{}", category.label(), effective_title, body)
}

pub fn build_github_issue_url(
    category: FeedbackCategory,
    title: &str,
    details: &str,
    diag: Option<AppDiagnostics>,
) -> String {
    let clean_title = title.trim();
    let effective_title = if clean_title.is_empty() {
        category.default_title()
    } else {
        clean_title
    };
    let body = format_feedback_body(category, details, diag);
    format!(
        "{}?title={}&body={}&labels={}",
        GITHUB_ISSUES_NEW_URL,
        percent_encode(effective_title),
        percent_encode(&body),
        percent_encode(category.github_label()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn github_issue_url_generation_for_all_categories_and_diagnostics() {
        let diag = AppDiagnostics {
            version: "0.3.1",
            is_elevated: true,
            ui_zoom: 1.25,
        };

        let bug_url = build_github_issue_url(
            FeedbackCategory::Bug,
            "Zoom too fast",
            "Wheel jumps quickly & overlaps toolbar",
            Some(diag),
        );
        assert!(bug_url.starts_with("https://github.com/DevHINE/boughbyte/issues/new?"));
        assert!(bug_url.contains("title=Zoom%20too%20fast"));
        assert!(bug_url.contains("labels=bug"));
        assert!(bug_url.contains("BoughByte%20v0.3.1"));
        assert!(bug_url.contains("Windows%20x86_64"));
        assert!(bug_url.contains("Elevated%3A%20Yes"));
        assert!(bug_url.contains("UI%20Zoom%3A%20125%25"));

        let feat_url = build_github_issue_url(
            FeedbackCategory::Feature,
            "Add dark AMOLED theme",
            "Pure black background option",
            None,
        );
        assert!(feat_url.contains("labels=enhancement"));
        assert!(!feat_url.contains("App%20Info"));

        // Empty title falls back cleanly while preserving Arabic details
        let other_url = build_github_issue_url(
            FeedbackCategory::Other,
            "   ",
            "اقتراح تحسين الواجهة",
            Some(diag),
        );
        assert!(other_url.contains("title=Feedback"));
        assert!(other_url.contains("labels=feedback"));
        assert!(other_url.contains("%D8%A7%D9%82%D8%AA%D8%B1%D8%A7%D8%AD"));
    }
}
