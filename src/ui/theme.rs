use egui::{
    Color32, CornerRadius, FontId, Painter, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCategory {
    Folder,
    Media,
    Archive,
    Code,
    Executable,
    Document,
    System,
    Other,
}

impl FileCategory {
    pub fn label(self) -> &'static str {
        match self {
            FileCategory::Folder => "Folder",
            FileCategory::Media => "Media",
            FileCategory::Archive => "Archive",
            FileCategory::Code => "Code",
            FileCategory::Executable => "Executable",
            FileCategory::Document => "Document",
            FileCategory::System => "System",
            FileCategory::Other => "Other",
        }
    }
}

pub fn file_category_for_ext(ext: &str) -> FileCategory {
    match ext.to_ascii_lowercase().as_str() {
        // Media (video, audio, images, 3D)
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "flv" | "m4v" | "mpg" | "mpeg" | "mp3"
        | "wav" | "flac" | "aac" | "ogg" | "m4a" | "wma" | "opus" | "png" | "jpg" | "jpeg"
        | "gif" | "bmp" | "webp" | "svg" | "ico" | "tif" | "tiff" | "psd" | "ai" | "raw"
        | "cr2" | "nef" | "heic" | "avif" | "blend" | "fbx" => FileCategory::Media,
        // Archives & disk images
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" | "lz4" | "cab" | "iso"
        | "img" | "vhd" | "vhdx" | "vmdk" | "wim" | "esd" | "nupkg" | "whl" | "jar" => {
            FileCategory::Archive
        }
        // Code & config
        "rs" | "c" | "cc" | "cpp" | "cxx" | "h" | "hpp" | "cs" | "go" | "py" | "js" | "mjs"
        | "cjs" | "ts" | "tsx" | "jsx" | "java" | "kt" | "swift" | "rb" | "php" | "lua" | "sh"
        | "ps1" | "bat" | "cmd" | "html" | "htm" | "css" | "scss" | "sass" | "vue" | "svelte"
        | "json" | "toml" | "yaml" | "yml" | "xml" | "sql" | "graphql" | "proto" | "rlib"
        | "rmeta" | "pdb" | "obj" | "lib" | "a" | "o" => FileCategory::Code,
        // Executables & libraries
        "exe" | "dll" | "msi" | "msix" | "appx" | "so" | "dylib" | "com" | "scr" | "ocx"
        | "cpl" | "pyd" | "node" | "wasm" => FileCategory::Executable,
        // Documents & databases
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp"
        | "rtf" | "txt" | "md" | "markdown" | "csv" | "tsv" | "epub" | "mobi" | "one" | "db"
        | "sqlite" | "sqlite3" | "mdb" | "accdb" | "parquet" | "pst" | "ost" => {
            FileCategory::Document
        }
        // System & logs
        "sys" | "drv" | "cat" | "inf" | "ini" | "cfg" | "reg" | "dmp" | "etl" | "evtx" | "log"
        | "tmp" | "bak" | "dat" | "bin" | "mui" | "man" | "mum" | "manifest" | "pak" | "cache"
        | "idx" | "pack" => FileCategory::System,
        _ => FileCategory::Other,
    }
}

pub fn file_category_for_name(name: &str, is_dir: bool) -> FileCategory {
    if is_dir {
        return FileCategory::Folder;
    }
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    file_category_for_ext(ext)
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub mode: ThemeMode,
    pub bg_canvas: Color32,
    pub bg_panel: Color32,
    pub bg_toolbar: Color32,
    pub bg_subbar: Color32,
    pub bg_elevated: Color32,
    pub bg_header: Color32,
    pub bg_row_alt: Color32,
    pub bg_row_hover: Color32,
    pub bg_row_selected: Color32,
    pub bg_input: Color32,
    pub bg_badge: Color32,

    pub border_subtle: Color32,
    pub border_strong: Color32,

    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub text_compressed: Color32,
    pub text_cloud: Color32,

    pub accent: Color32,
    pub accent_soft: Color32,
    pub accent_btn_bg: Color32,
    pub accent_btn_fg: Color32,

    pub bar_inline: Color32,
    pub bar_track: Color32,

    pub badge_mft_bg: Color32,
    pub badge_mft_fg: Color32,
    pub badge_mft_border: Color32,
    pub badge_win32_bg: Color32,
    pub badge_win32_fg: Color32,
    pub badge_win32_border: Color32,
    pub badge_amber_bg: Color32,
    pub badge_amber_fg: Color32,
    pub badge_amber_border: Color32,

    pub treemap_header_bg: Color32,
    pub treemap_header_hover: Color32,
    pub treemap_frame: Color32,

    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
    pub folder_icon: Color32,
}

impl Palette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                mode,
                bg_canvas: Color32::from_rgb(15, 17, 21),
                bg_panel: Color32::from_rgb(20, 23, 29),
                bg_toolbar: Color32::from_rgb(24, 27, 34),
                bg_subbar: Color32::from_rgb(18, 21, 27),
                bg_elevated: Color32::from_rgb(30, 34, 43),
                bg_header: Color32::from_rgb(25, 29, 36),
                bg_row_alt: Color32::from_rgb(23, 26, 33),
                bg_row_hover: Color32::from_rgb(30, 35, 45),
                bg_row_selected: Color32::from_rgb(33, 43, 56),
                bg_input: Color32::from_rgb(15, 18, 23),
                bg_badge: Color32::from_rgb(36, 41, 52),

                border_subtle: Color32::from_rgb(39, 44, 56),
                border_strong: Color32::from_rgb(56, 63, 79),

                text_primary: Color32::from_rgb(236, 240, 246),
                text_secondary: Color32::from_rgb(168, 178, 195),
                text_muted: Color32::from_rgb(112, 122, 140),
                text_compressed: Color32::from_rgb(114, 174, 224),
                text_cloud: Color32::from_rgb(138, 150, 170),

                accent: Color32::from_rgb(52, 196, 164), // Calm BoughByte emerald-teal
                accent_soft: Color32::from_rgba_unmultiplied(52, 196, 164, 26),
                accent_btn_bg: Color32::from_rgb(28, 130, 108),
                accent_btn_fg: Color32::from_rgb(242, 252, 249),

                bar_inline: Color32::from_rgb(46, 178, 148),
                bar_track: Color32::from_rgb(34, 39, 49),

                badge_mft_bg: Color32::from_rgb(15, 52, 42),
                badge_mft_fg: Color32::from_rgb(110, 231, 183),
                badge_mft_border: Color32::from_rgb(34, 118, 92),
                badge_win32_bg: Color32::from_rgb(16, 45, 68),
                badge_win32_fg: Color32::from_rgb(125, 211, 252),
                badge_win32_border: Color32::from_rgb(38, 102, 145),
                badge_amber_bg: Color32::from_rgb(56, 40, 14),
                badge_amber_fg: Color32::from_rgb(252, 211, 77),
                badge_amber_border: Color32::from_rgb(146, 102, 24),

                treemap_header_bg: Color32::from_rgb(28, 34, 44),
                treemap_header_hover: Color32::from_rgb(38, 48, 64),
                treemap_frame: Color32::from_rgb(52, 62, 78),

                success: Color32::from_rgb(52, 211, 153),
                warning: Color32::from_rgb(251, 191, 36),
                danger: Color32::from_rgb(248, 113, 113),
                folder_icon: Color32::from_rgb(234, 179, 76),
            },
            ThemeMode::Light => Self {
                mode,
                // Warm, low-glare soft stone & muted parchment palette — zero harsh #FFFFFF glare
                // and reduced blue-light luminance so extended browsing is genuinely easy on the eyes.
                bg_canvas: Color32::from_rgb(218, 216, 210),
                bg_panel: Color32::from_rgb(230, 228, 222),
                bg_toolbar: Color32::from_rgb(224, 222, 216),
                bg_subbar: Color32::from_rgb(215, 213, 206),
                bg_elevated: Color32::from_rgb(235, 233, 227),
                bg_header: Color32::from_rgb(221, 219, 213),
                bg_row_alt: Color32::from_rgb(225, 223, 217),
                bg_row_hover: Color32::from_rgb(214, 218, 212),
                bg_row_selected: Color32::from_rgb(198, 215, 210),
                bg_input: Color32::from_rgb(237, 235, 229),
                bg_badge: Color32::from_rgb(212, 210, 203),

                border_subtle: Color32::from_rgb(196, 194, 187),
                border_strong: Color32::from_rgb(166, 164, 156),

                text_primary: Color32::from_rgb(34, 38, 44),
                text_secondary: Color32::from_rgb(76, 82, 92),
                text_muted: Color32::from_rgb(112, 118, 126),
                text_compressed: Color32::from_rgb(30, 96, 154),
                text_cloud: Color32::from_rgb(102, 110, 122),

                accent: Color32::from_rgb(16, 128, 106), // Calm pine-teal with crisp contrast on warm paper
                accent_soft: Color32::from_rgba_unmultiplied(16, 128, 106, 28),
                accent_btn_bg: Color32::from_rgb(20, 124, 104),
                accent_btn_fg: Color32::from_rgb(240, 244, 242),

                bar_inline: Color32::from_rgb(28, 138, 116),
                bar_track: Color32::from_rgb(206, 204, 197),

                badge_mft_bg: Color32::from_rgb(196, 222, 210),
                badge_mft_fg: Color32::from_rgb(14, 86, 66),
                badge_mft_border: Color32::from_rgb(126, 182, 160),
                badge_win32_bg: Color32::from_rgb(198, 216, 230),
                badge_win32_fg: Color32::from_rgb(18, 84, 130),
                badge_win32_border: Color32::from_rgb(132, 174, 204),
                badge_amber_bg: Color32::from_rgb(232, 218, 184),
                badge_amber_fg: Color32::from_rgb(124, 66, 14),
                badge_amber_border: Color32::from_rgb(194, 164, 104),

                treemap_header_bg: Color32::from_rgb(212, 215, 209),
                treemap_header_hover: Color32::from_rgb(196, 206, 202),
                treemap_frame: Color32::from_rgb(166, 168, 162),

                success: Color32::from_rgb(20, 130, 90),
                warning: Color32::from_rgb(170, 112, 12),
                danger: Color32::from_rgb(186, 48, 48),
                folder_icon: Color32::from_rgb(184, 130, 34),
            },
        }
    }

    pub fn category_color(&self, cat: FileCategory) -> Color32 {
        match self.mode {
            ThemeMode::Dark => match cat {
                FileCategory::Folder => Color32::from_rgb(41, 108, 148),
                FileCategory::Media => Color32::from_rgb(156, 78, 136),
                FileCategory::Archive => Color32::from_rgb(168, 118, 46),
                FileCategory::Code => Color32::from_rgb(44, 138, 122),
                FileCategory::Executable => Color32::from_rgb(70, 96, 168),
                FileCategory::Document => Color32::from_rgb(56, 132, 86),
                FileCategory::System => Color32::from_rgb(92, 102, 120),
                FileCategory::Other => Color32::from_rgb(76, 86, 104),
            },
            ThemeMode::Light => match cat {
                FileCategory::Folder => Color32::from_rgb(48, 122, 166),
                FileCategory::Media => Color32::from_rgb(166, 88, 142),
                FileCategory::Archive => Color32::from_rgb(184, 130, 52),
                FileCategory::Code => Color32::from_rgb(44, 142, 124),
                FileCategory::Executable => Color32::from_rgb(80, 108, 176),
                FileCategory::Document => Color32::from_rgb(62, 144, 94),
                FileCategory::System => Color32::from_rgb(108, 118, 134),
                FileCategory::Other => Color32::from_rgb(122, 130, 144),
            },
        }
    }

    /// Subtle deterministic shade shift so neighboring treemap tiles remain distinct.
    pub fn shade_color(&self, base: Color32, seed: u64) -> Color32 {
        let step = ((seed.wrapping_mul(2654435761) >> 24) % 5) as i16 - 2; // -2..=+2
        let delta = step * 7;
        let shift = |c: u8| (c as i16 + delta).clamp(18, 240) as u8;
        Color32::from_rgb(shift(base.r()), shift(base.g()), shift(base.b()))
    }
}

pub fn apply_theme(ctx: &egui::Context, mode: ThemeMode) -> Palette {
    let p = Palette::for_mode(mode);
    let mut visuals = match mode {
        ThemeMode::Dark => egui::Visuals::dark(),
        ThemeMode::Light => egui::Visuals::light(),
    };

    visuals.panel_fill = p.bg_canvas;
    visuals.window_fill = p.bg_elevated;
    visuals.extreme_bg_color = p.bg_input;
    visuals.faint_bg_color = p.bg_row_alt;
    visuals.code_bg_color = p.bg_badge;
    visuals.override_text_color = Some(p.text_primary);

    visuals.selection.bg_fill = p.accent_soft;
    visuals.selection.stroke = Stroke::new(1.0_f32, p.accent);

    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.window_stroke = Stroke::new(1.0_f32, p.border_strong);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(if mode == ThemeMode::Dark { 135 } else { 42 }),
    };

    visuals.widgets.noninteractive.bg_fill = p.bg_panel;
    visuals.widgets.noninteractive.weak_bg_fill = p.bg_panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = p.bg_elevated;
    visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border_subtle);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = p.bg_row_hover;
    visuals.widgets.hovered.weak_bg_fill = p.bg_row_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border_strong);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

    visuals.widgets.active.bg_fill = p.accent_soft;
    visuals.widgets.active.weak_bg_fill = p.accent_soft;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);

    visuals.widgets.open.bg_fill = p.bg_row_hover;
    visuals.widgets.open.weak_bg_fill = p.bg_row_hover;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, p.accent);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.open.corner_radius = CornerRadius::same(6);

    let mut style = (*ctx.style()).clone();
    style.visuals = visuals;
    style.spacing.item_spacing = Vec2::new(6.0, 4.0);
    style.spacing.button_padding = Vec2::new(9.0, 4.5);
    style.spacing.menu_margin = egui::Margin::same(8);
    style.spacing.interact_size = Vec2::new(28.0, 24.0);
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.bar_inner_margin = 3.0;
    style.spacing.scroll.bar_outer_margin = 2.0;

    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(13.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(12.5));
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::proportional(11.5));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, FontId::proportional(16.0));
    style
        .text_styles
        .insert(egui::TextStyle::Monospace, FontId::monospace(12.0));

    ctx.set_style(style);
    p
}

/// Draws a crisp horizontal progress bar inside `rect`.
pub fn draw_progress_bar(
    painter: &Painter,
    rect: Rect,
    fraction: f32,
    fill: Color32,
    track: Color32,
    radius: f32,
) {
    let r = CornerRadius::same(radius.round() as u8);
    painter.rect_filled(rect, r, track);
    let clamped = fraction.clamp(0.0, 1.0);
    if clamped > 0.0 {
        let w = (rect.width() * clamped).max(2.0).min(rect.width());
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(w, rect.height()));
        painter.rect_filled(fill_rect, r, fill);
    }
}

/// Draws a crisp subtle vertical separator line inside a horizontal toolbar/status bar.
pub fn toolbar_divider(ui: &mut Ui, palette: &Palette, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(7.0, height), Sense::hover());
    let x = rect.center().x.round();
    ui.painter().line_segment(
        [
            Pos2::new(x, rect.top() + 2.0),
            Pos2::new(x, rect.bottom() - 2.0),
        ],
        Stroke::new(1.0_f32, palette.border_subtle),
    );
}

/// Draws a compact pill badge (e.g., `NTFS MFT`, `Parallel Win32`, `LNK`).
pub fn draw_badge(ui: &mut Ui, text: &str, bg: Color32, fg: Color32, border: Option<Color32>) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(11.0), fg);
    let pad = Vec2::new(6.0, 2.0);
    let size = galley.size() + pad * 2.0;
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(4), bg);
    if let Some(b) = border {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, b),
            StrokeKind::Inside,
        );
    }
    ui.painter().galley(rect.min + pad, galley, fg);
}

/// Crisp vector chevron pointing right (collapsed) or down (expanded).
pub fn draw_chevron(painter: &Painter, center: Pos2, expanded: bool, color: Color32) {
    let stroke = Stroke::new(1.5_f32, color);
    if expanded {
        let pts = [
            Pos2::new(center.x - 3.5, center.y - 1.5),
            Pos2::new(center.x, center.y + 2.2),
            Pos2::new(center.x + 3.5, center.y - 1.5),
        ];
        painter.line_segment([pts[0], pts[1]], stroke);
        painter.line_segment([pts[1], pts[2]], stroke);
    } else {
        let pts = [
            Pos2::new(center.x - 1.5, center.y - 3.5),
            Pos2::new(center.x + 2.2, center.y),
            Pos2::new(center.x - 1.5, center.y + 3.5),
        ];
        painter.line_segment([pts[0], pts[1]], stroke);
        painter.line_segment([pts[1], pts[2]], stroke);
    }
}

/// Crisp vector folder icon (14x12 centered inside `rect`).
pub fn draw_folder_icon(painter: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let w = 13.0;
    let h = 10.0;
    let left = c.x - w * 0.5;
    let top = c.y - h * 0.5;

    // Folder tab
    let tab = Rect::from_min_size(Pos2::new(left, top), Vec2::new(5.5, 2.5));
    painter.rect_filled(tab, CornerRadius::same(1), color);

    // Folder body
    let body = Rect::from_min_size(Pos2::new(left, top + 2.0), Vec2::new(w, h - 2.0));
    painter.rect_filled(body, CornerRadius::same(2), color);
}

/// Crisp vector single-file icon with folded corner.
pub fn draw_file_icon(painter: &Painter, rect: Rect, color: Color32, fold_bg: Color32) {
    let c = rect.center();
    let w = 10.0;
    let h = 12.0;
    let r = Rect::from_center_size(c, Vec2::new(w, h));
    painter.rect_filled(r, CornerRadius::same(2), color);
    // Small folded corner accent
    let fold = Rect::from_min_size(Pos2::new(r.right() - 3.5, r.top()), Vec2::new(3.5, 3.5));
    painter.rect_filled(fold, CornerRadius::same(1), fold_bg);
}

/// Crisp stacked-files icon for virtual `[N Files]` grouping rows.
pub fn draw_files_group_icon(painter: &Painter, rect: Rect, color: Color32, border: Color32) {
    let c = rect.center();
    let back = Rect::from_center_size(Pos2::new(c.x + 1.5, c.y - 1.5), Vec2::new(9.0, 10.0));
    let front = Rect::from_center_size(Pos2::new(c.x - 1.5, c.y + 1.5), Vec2::new(9.0, 10.0));
    painter.rect_filled(back, CornerRadius::same(1), color.gamma_multiply(0.55));
    painter.rect_filled(front, CornerRadius::same(1), color);
    painter.rect_stroke(
        front,
        CornerRadius::same(1),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
}

/// Crisp shield icon for UAC elevation button and startup prompt.
pub fn draw_shield_icon(painter: &Painter, center: Pos2, color: Color32) {
    draw_shield_icon_sized(painter, center, 1.0, color);
}

/// Scalable crisp shield icon (`scale = 1.0` gives ~10x12 px).
pub fn draw_shield_icon_sized(painter: &Painter, center: Pos2, scale: f32, color: Color32) {
    let pts = vec![
        Pos2::new(center.x, center.y - 6.0 * scale),
        Pos2::new(center.x + 5.0 * scale, center.y - 3.8 * scale),
        Pos2::new(center.x + 4.5 * scale, center.y + 1.5 * scale),
        Pos2::new(center.x, center.y + 6.0 * scale),
        Pos2::new(center.x - 4.5 * scale, center.y + 1.5 * scale),
        Pos2::new(center.x - 5.0 * scale, center.y - 3.8 * scale),
    ];
    painter.add(egui::Shape::convex_polygon(
        pts,
        color.gamma_multiply(0.22),
        Stroke::new(1.3_f32 * scale.clamp(1.0, 1.6), color),
    ));
}

/// Crisp vector close (`x`) icon centered inside `center`.
pub fn draw_close_icon(painter: &Painter, center: Pos2, half_extent: f32, color: Color32) {
    let stroke = Stroke::new(1.5_f32, color);
    painter.line_segment(
        [
            Pos2::new(center.x - half_extent, center.y - half_extent),
            Pos2::new(center.x + half_extent, center.y + half_extent),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(center.x + half_extent, center.y - half_extent),
            Pos2::new(center.x - half_extent, center.y + half_extent),
        ],
        stroke,
    );
}

/// Crisp 2px animated indeterminate progress bar for live streaming scans.
pub fn draw_animated_scan_bar(
    painter: &Painter,
    rect: Rect,
    time_secs: f64,
    accent: Color32,
    track: Color32,
) {
    painter.rect_filled(rect, CornerRadius::ZERO, track);
    let w = rect.width();
    if w <= 2.0 {
        return;
    }
    // Smooth eased sweep cycle (1.45s period)
    let period = 1.45;
    let phase = ((time_secs % period) / period) as f32;
    let eased = phase * phase * (3.0 - 2.0 * phase);
    let seg_w = (w * 0.28).clamp(48.0, 220.0);
    let start_x = rect.left() - seg_w + (w + seg_w) * eased;
    let x0 = start_x.max(rect.left());
    let x1 = (start_x + seg_w).min(rect.right());
    if x1 > x0 {
        let glow_rect = Rect::from_min_max(Pos2::new(x0, rect.top()), Pos2::new(x1, rect.bottom()));
        painter.rect_filled(glow_rect, CornerRadius::same(1), accent);
    }
}

/// Crisp tiny magnifying glass icon for search/filter inputs.
pub fn draw_search_icon(painter: &Painter, center: Pos2, color: Color32) {
    let lens_center = Pos2::new(center.x - 1.5, center.y - 1.5);
    painter.circle_stroke(lens_center, 3.6, Stroke::new(1.3_f32, color));
    painter.line_segment(
        [
            Pos2::new(lens_center.x + 2.6, lens_center.y + 2.6),
            Pos2::new(center.x + 4.5, center.y + 4.5),
        ],
        Stroke::new(1.4_f32, color),
    );
}

/// Compact sort caret (up / down triangle).
pub fn draw_sort_caret(painter: &Painter, center: Pos2, asc: bool, color: Color32) {
    let pts = if asc {
        vec![
            Pos2::new(center.x, center.y - 2.5),
            Pos2::new(center.x + 3.5, center.y + 2.2),
            Pos2::new(center.x - 3.5, center.y + 2.2),
        ]
    } else {
        vec![
            Pos2::new(center.x - 3.5, center.y - 2.2),
            Pos2::new(center.x + 3.5, center.y - 2.2),
            Pos2::new(center.x, center.y + 2.5),
        ]
    };
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// Ellipsizes a string cleanly to fit a given character budget.
pub fn truncate_middle(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars || max_chars < 6 {
        return s.to_string();
    }
    let keep = (max_chars - 3) / 2;
    let start: String = s.chars().take(keep).collect();
    let end: String = s.chars().skip(count.saturating_sub(keep)).collect();
    format!("{start}...{end}")
}

/// Formats bytes for compact tabular alignment.
pub fn compact_tabular_font() -> FontId {
    FontId::monospace(12.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_theme_avoids_blinding_pure_white_glare() {
        let p = Palette::for_mode(ThemeMode::Light);
        for surface in [
            p.bg_canvas,
            p.bg_panel,
            p.bg_toolbar,
            p.bg_subbar,
            p.bg_elevated,
            p.bg_header,
            p.bg_row_alt,
            p.bg_input,
        ] {
            assert!(
                surface.r() <= 240 && surface.g() <= 240 && surface.b() <= 240,
                "light surface {surface:?} is too bright and may cause eye strain"
            );
            // Warm undertone cuts harsh blue-light glare
            assert!(
                surface.r() >= surface.b(),
                "light surface {surface:?} should have a soft warm tone rather than cold blue glare"
            );
        }
    }
}
