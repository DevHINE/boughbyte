use egui::{FontData, FontDefinitions, FontFamily};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use unicode_bidi::BidiInfo;

/// Installs only the lightweight primary UI fallback font (~900 KB, < 2ms) before the first
/// frame so startup is instantaneous, while heavy CJK/symbol fonts (~45 MB) load asynchronously
/// on a background thread. If `preferred_cjk_code` is `"zh"`, `"ja"`, or `"ko"`, loads that
/// single active CJK font right away so the active UI language renders crisply on frame 1.
pub fn install_fast_startup_fonts(ctx: &egui::Context, preferred_cjk_code: &str) {
    let fonts = build_fast_startup_font_definitions(preferred_cjk_code);
    ctx.set_fonts(fonts);
}

/// Builds lightweight `FontDefinitions` for instant first-frame startup.
pub fn build_fast_startup_font_definitions(preferred_cjk_code: &str) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();

    #[cfg(windows)]
    {
        let fonts_dir = windows_fonts_dir();
        if fonts_dir.is_dir() {
            // Fast (~900 KB) primary UI fallback: Latin, Arabic, Hebrew, Cyrillic, Greek, Turkish, Vietnamese
            try_add_first_available_font(
                &mut fonts,
                &fonts_dir,
                "win_ui_unicode",
                &[("segoeui.ttf", 0), ("tahoma.ttf", 0), ("arial.ttf", 0)],
            );

            // Only load a heavy CJK font synchronously if the user's active UI language needs it.
            match preferred_cjk_code {
                "zh" => {
                    try_add_first_available_font(
                        &mut fonts,
                        &fonts_dir,
                        "win_cjk_sc",
                        &[("msyh.ttc", 0), ("simsun.ttc", 0)],
                    );
                }
                "ja" => {
                    try_add_first_available_font(
                        &mut fonts,
                        &fonts_dir,
                        "win_cjk_jp",
                        &[("YuGothR.ttc", 0), ("meiryo.ttc", 0), ("msgothic.ttc", 0)],
                    );
                }
                "ko" => {
                    try_add_first_available_font(
                        &mut fonts,
                        &fonts_dir,
                        "win_cjk_kr",
                        &[("malgun.ttf", 0)],
                    );
                }
                _ => {}
            }
        }
    }
    #[cfg(not(windows))]
    let _ = preferred_cjk_code;

    fonts
}

/// Installs Windows system Unicode fallback fonts into `egui` before the first frame so
/// Arabic, Hebrew, Cyrillic, Greek, Vietnamese, CJK, and symbols render crisply with zero
/// missing-glyph `□` boxes while keeping `boughbyte.exe` lean and standalone.
#[allow(dead_code)]
pub fn install_unicode_fallback_fonts(ctx: &egui::Context) {
    let fonts = build_unicode_font_definitions();
    ctx.set_fonts(fonts);
}

/// Builds `FontDefinitions` with system Unicode fallback fonts appended to both
/// `Proportional` and `Monospace` fallback chains (after egui's crisp default fonts).
pub fn build_unicode_font_definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();

    #[cfg(windows)]
    {
        let fonts_dir = windows_fonts_dir();
        if fonts_dir.is_dir() {
            // 1. Primary UI fallback: Latin, Arabic (+ Presentation Forms A/B), Hebrew, Cyrillic, Greek, Vietnamese
            try_add_first_available_font(
                &mut fonts,
                &fonts_dir,
                "win_ui_unicode",
                &[("segoeui.ttf", 0), ("tahoma.ttf", 0), ("arial.ttf", 0)],
            );

            // 2. Simplified Chinese (and broad CJK ideographs)
            try_add_first_available_font(
                &mut fonts,
                &fonts_dir,
                "win_cjk_sc",
                &[("msyh.ttc", 0), ("simsun.ttc", 0)],
            );

            // 3. Japanese Kana + Kanji
            try_add_first_available_font(
                &mut fonts,
                &fonts_dir,
                "win_cjk_jp",
                &[("YuGothR.ttc", 0), ("meiryo.ttc", 0), ("msgothic.ttc", 0)],
            );

            // 4. Korean Hangul
            try_add_first_available_font(
                &mut fonts,
                &fonts_dir,
                "win_cjk_kr",
                &[("malgun.ttf", 0)],
            );

            // 5. Unicode Symbols
            try_add_first_available_font(
                &mut fonts,
                &fonts_dir,
                "win_symbols",
                &[("seguisym.ttf", 0)],
            );
        }
    }

    fonts
}

#[cfg(windows)]
fn windows_fonts_dir() -> PathBuf {
    std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("Fonts")
}

#[cfg(windows)]
fn try_add_first_available_font(
    fonts: &mut FontDefinitions,
    fonts_dir: &Path,
    font_key: &str,
    candidates: &[(&str, u32)],
) -> bool {
    for &(file_name, index) in candidates {
        let path = fonts_dir.join(file_name);
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if !looks_like_valid_sfnt(&bytes) {
            continue;
        }
        let mut data = FontData::from_owned(bytes);
        data.index = index;
        fonts.font_data.insert(font_key.to_string(), Arc::new(data));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .push(font_key.to_string());
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push(font_key.to_string());
        return true;
    }
    false
}

/// Quick header validation for TrueType/OpenType/TrueType Collection files so we never pass
/// a truncated or non-font file into egui's font loader.
#[cfg(windows)]
fn looks_like_valid_sfnt(bytes: &[u8]) -> bool {
    if bytes.len() < 12 {
        return false;
    }
    matches!(
        &bytes[0..4],
        [0x00, 0x01, 0x00, 0x00] | b"OTTO" | b"true" | b"typ1" | b"ttcf"
    )
}

/// Shapes Arabic/Persian/Urdu cursive glyphs into Presentation Forms-B/A (including Lam-Alef
/// ligatures) and applies Unicode BiDi visual reordering for RTL scripts so egui renders
/// international file and folder names naturally.
///
/// - **Fast path**: pure ASCII strings return `Cow::Borrowed(text)` with zero allocation.
/// - **UI-only**: never use this to mutate underlying filesystem paths, search indices, or exports.
pub fn shape_for_display(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }

    let mut has_arabic = false;
    let mut has_rtl = false;

    for ch in text.chars() {
        if is_arabic_script(ch) {
            has_arabic = true;
            has_rtl = true;
            break;
        }
        if is_rtl_script(ch) {
            has_rtl = true;
        }
    }

    if !has_arabic && !has_rtl {
        return Cow::Borrowed(text);
    }

    let shaped = if has_arabic {
        shape_arabic_text(text)
    } else {
        text.to_string()
    };

    Cow::Owned(reorder_bidi_visual(&shaped))
}

/// Word-wraps logical text to `max_chars_per_line` BEFORE applying Arabic shaping and per-line
/// BiDi visual reordering so multi-line Arabic paragraphs (such as AI explanations and chat
/// replies) read naturally from top line to bottom line inside egui.
pub fn shape_multiline_for_display(text: &str, max_chars_per_line: usize) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }

    let has_rtl = text
        .chars()
        .any(|c| is_arabic_script(c) || is_rtl_script(c));
    if !has_rtl {
        return Cow::Borrowed(text);
    }

    let limit = max_chars_per_line.max(18);
    let mut out = String::with_capacity(text.len() + 32);
    let mut first_out_line = true;

    for raw_line in text.split('\n') {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            if !first_out_line {
                out.push('\n');
            }
            first_out_line = false;
            continue;
        }

        let mut cur = String::new();
        let mut cur_len = 0usize;
        for word in line.split_whitespace() {
            let wlen = word.chars().count();
            if cur_len > 0 && cur_len + 1 + wlen > limit {
                if !first_out_line {
                    out.push('\n');
                }
                first_out_line = false;
                out.push_str(shape_for_display(&cur).as_ref());
                cur.clear();
                cur_len = 0;
            }
            if cur_len > 0 {
                cur.push(' ');
                cur_len += 1;
            }
            cur.push_str(word);
            cur_len += wlen;
        }
        if !cur.is_empty() {
            if !first_out_line {
                out.push('\n');
            }
            first_out_line = false;
            out.push_str(shape_for_display(&cur).as_ref());
        }
    }

    Cow::Owned(out)
}

#[inline]
fn is_arabic_script(c: char) -> bool {
    matches!(
        c as u32,
        0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF
    )
}

#[inline]
fn is_rtl_script(c: char) -> bool {
    matches!(
        c as u32,
        0x0590..=0x05FF // Hebrew
            | 0x0600..=0x06FF // Arabic
            | 0x0700..=0x074F // Syriac
            | 0x0750..=0x077F // Arabic Supplement
            | 0x0780..=0x07BF // Thaana
            | 0x07C0..=0x07FF // NKo
            | 0x08A0..=0x08FF // Arabic Extended-A
            | 0xFB1D..=0xFDFF // Hebrew + Arabic Presentation Forms-A
            | 0xFE70..=0xFEFF // Arabic Presentation Forms-B
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JoinType {
    /// Connects to both previous and next letters (e.g. `ب`, `س`, `م`, `ل`).
    Dual,
    /// Connects only to the previous letter (e.g. `ا`, `د`, `ر`, `و`, `ة`).
    Right,
    /// Causes joining on both sides without changing shape itself (`ـ` Tatweel, ZWJ).
    JoinCausing,
    /// Transparent combining mark (harakat/diacritics); skipped when inspecting neighbors.
    Transparent,
    /// Non-joining character (Latin, digits, spaces, punctuation, standalone `ء`).
    NonJoining,
}

#[derive(Debug, Clone, Copy)]
struct ArabicForms {
    isolated: char,
    final_form: Option<char>,
    initial: Option<char>,
    medial: Option<char>,
}

impl ArabicForms {
    const fn dual(iso: char, fin: char, init: char, med: char) -> Self {
        Self {
            isolated: iso,
            final_form: Some(fin),
            initial: Some(init),
            medial: Some(med),
        }
    }

    const fn right(iso: char, fin: char) -> Self {
        Self {
            isolated: iso,
            final_form: Some(fin),
            initial: None,
            medial: None,
        }
    }

    const fn non_joining(iso: char) -> Self {
        Self {
            isolated: iso,
            final_form: None,
            initial: None,
            medial: None,
        }
    }
}

#[inline]
fn is_transparent_arabic_mark(c: char) -> bool {
    matches!(
        c as u32,
        0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            | 0xFE70..=0xFE7F
    )
}

fn arabic_forms(c: char) -> Option<ArabicForms> {
    match c {
        // Standalone Hamza (non-joining)
        '\u{0621}' => Some(ArabicForms::non_joining('\u{FE80}')), // ء

        // Standard Arabic Right-joining letters
        '\u{0622}' => Some(ArabicForms::right('\u{FE81}', '\u{FE82}')), // آ
        '\u{0623}' => Some(ArabicForms::right('\u{FE83}', '\u{FE84}')), // أ
        '\u{0624}' => Some(ArabicForms::right('\u{FE85}', '\u{FE86}')), // ؤ
        '\u{0625}' => Some(ArabicForms::right('\u{FE87}', '\u{FE88}')), // إ
        '\u{0627}' => Some(ArabicForms::right('\u{FE8D}', '\u{FE8E}')), // ا
        '\u{0629}' => Some(ArabicForms::right('\u{FE93}', '\u{FE94}')), // ة
        '\u{062F}' => Some(ArabicForms::right('\u{FEA9}', '\u{FEAA}')), // د
        '\u{0630}' => Some(ArabicForms::right('\u{FEAB}', '\u{FEAC}')), // ذ
        '\u{0631}' => Some(ArabicForms::right('\u{FEAD}', '\u{FEAE}')), // ر
        '\u{0632}' => Some(ArabicForms::right('\u{FEAF}', '\u{FEB0}')), // ز
        '\u{0648}' => Some(ArabicForms::right('\u{FEED}', '\u{FEEE}')), // و
        '\u{0649}' => Some(ArabicForms::right('\u{FEEF}', '\u{FEF0}')), // ى

        // Standard Arabic Dual-joining letters
        '\u{0626}' => Some(ArabicForms::dual(
            '\u{FE89}', '\u{FE8A}', '\u{FE8B}', '\u{FE8C}',
        )), // ئ
        '\u{0628}' => Some(ArabicForms::dual(
            '\u{FE8F}', '\u{FE90}', '\u{FE91}', '\u{FE92}',
        )), // ب
        '\u{062A}' => Some(ArabicForms::dual(
            '\u{FE95}', '\u{FE96}', '\u{FE97}', '\u{FE98}',
        )), // ت
        '\u{062B}' => Some(ArabicForms::dual(
            '\u{FE99}', '\u{FE9A}', '\u{FE9B}', '\u{FE9C}',
        )), // ث
        '\u{062C}' => Some(ArabicForms::dual(
            '\u{FE9D}', '\u{FE9E}', '\u{FE9F}', '\u{FEA0}',
        )), // ج
        '\u{062D}' => Some(ArabicForms::dual(
            '\u{FEA1}', '\u{FEA2}', '\u{FEA3}', '\u{FEA4}',
        )), // ح
        '\u{062E}' => Some(ArabicForms::dual(
            '\u{FEA5}', '\u{FEA6}', '\u{FEA7}', '\u{FEA8}',
        )), // خ
        '\u{0633}' => Some(ArabicForms::dual(
            '\u{FEB1}', '\u{FEB2}', '\u{FEB3}', '\u{FEB4}',
        )), // س
        '\u{0634}' => Some(ArabicForms::dual(
            '\u{FEB5}', '\u{FEB6}', '\u{FEB7}', '\u{FEB8}',
        )), // ش
        '\u{0635}' => Some(ArabicForms::dual(
            '\u{FEB9}', '\u{FEBA}', '\u{FEBB}', '\u{FEBC}',
        )), // ص
        '\u{0636}' => Some(ArabicForms::dual(
            '\u{FEBD}', '\u{FEBE}', '\u{FEBF}', '\u{FEC0}',
        )), // ض
        '\u{0637}' => Some(ArabicForms::dual(
            '\u{FEC1}', '\u{FEC2}', '\u{FEC3}', '\u{FEC4}',
        )), // ط
        '\u{0638}' => Some(ArabicForms::dual(
            '\u{FEC5}', '\u{FEC6}', '\u{FEC7}', '\u{FEC8}',
        )), // ظ
        '\u{0639}' => Some(ArabicForms::dual(
            '\u{FEC9}', '\u{FECA}', '\u{FECB}', '\u{FECC}',
        )), // ع
        '\u{063A}' => Some(ArabicForms::dual(
            '\u{FECD}', '\u{FECE}', '\u{FECF}', '\u{FED0}',
        )), // غ
        '\u{0641}' => Some(ArabicForms::dual(
            '\u{FED1}', '\u{FED2}', '\u{FED3}', '\u{FED4}',
        )), // ف
        '\u{0642}' => Some(ArabicForms::dual(
            '\u{FED5}', '\u{FED6}', '\u{FED7}', '\u{FED8}',
        )), // ق
        '\u{0643}' => Some(ArabicForms::dual(
            '\u{FED9}', '\u{FEDA}', '\u{FEDB}', '\u{FEDC}',
        )), // ك
        '\u{0644}' => Some(ArabicForms::dual(
            '\u{FEDD}', '\u{FEDE}', '\u{FEDF}', '\u{FEE0}',
        )), // ل
        '\u{0645}' => Some(ArabicForms::dual(
            '\u{FEE1}', '\u{FEE2}', '\u{FEE3}', '\u{FEE4}',
        )), // م
        '\u{0646}' => Some(ArabicForms::dual(
            '\u{FEE5}', '\u{FEE6}', '\u{FEE7}', '\u{FEE8}',
        )), // ن
        '\u{0647}' => Some(ArabicForms::dual(
            '\u{FEE9}', '\u{FEEA}', '\u{FEEB}', '\u{FEEC}',
        )), // ه
        '\u{064A}' => Some(ArabicForms::dual(
            '\u{FEF1}', '\u{FEF2}', '\u{FEF3}', '\u{FEF4}',
        )), // ي

        // Persian / Urdu / Extended Arabic letters (Presentation Forms-A)
        '\u{0671}' => Some(ArabicForms::right('\u{FB50}', '\u{FB51}')), // ٱ Alef Wasla
        '\u{0679}' => Some(ArabicForms::dual(
            '\u{FB66}', '\u{FB67}', '\u{FB68}', '\u{FB69}',
        )), // ٹ Tteh
        '\u{067E}' => Some(ArabicForms::dual(
            '\u{FB56}', '\u{FB57}', '\u{FB58}', '\u{FB59}',
        )), // پ Peh
        '\u{0686}' => Some(ArabicForms::dual(
            '\u{FB7A}', '\u{FB7B}', '\u{FB7C}', '\u{FB7D}',
        )), // چ Tcheh
        '\u{0688}' => Some(ArabicForms::right('\u{FB88}', '\u{FB89}')), // ڈ Ddal
        '\u{0691}' => Some(ArabicForms::right('\u{FB8C}', '\u{FB8D}')), // ڑ Rreh
        '\u{0698}' => Some(ArabicForms::right('\u{FB8A}', '\u{FB8B}')), // ژ Jeh
        '\u{06A9}' => Some(ArabicForms::dual(
            '\u{FB8E}', '\u{FB8F}', '\u{FB90}', '\u{FB91}',
        )), // ک Keheh
        '\u{06AF}' => Some(ArabicForms::dual(
            '\u{FB92}', '\u{FB93}', '\u{FB94}', '\u{FB95}',
        )), // گ Gaf
        '\u{06BA}' => Some(ArabicForms::right('\u{FB9E}', '\u{FB9F}')), // ں Noon Ghunna
        '\u{06BE}' => Some(ArabicForms::dual(
            '\u{FBAA}', '\u{FBAB}', '\u{FBAC}', '\u{FBAD}',
        )), // ھ Heh Doachashmee
        '\u{06C1}' => Some(ArabicForms::dual(
            '\u{FBA6}', '\u{FBA7}', '\u{FBA8}', '\u{FBA9}',
        )), // ہ Heh Goal
        '\u{06CC}' => Some(ArabicForms::dual(
            '\u{FBFC}', '\u{FBFD}', '\u{FBFE}', '\u{FBFF}',
        )), // ی Farsi Yeh
        '\u{06D2}' => Some(ArabicForms::right('\u{FBAE}', '\u{FBAF}')), // ے Yeh Barree
        '\u{06D3}' => Some(ArabicForms::right('\u{FBB0}', '\u{FBB1}')), // ۓ Yeh Barree w/ Hamza
        _ => None,
    }
}

fn join_type(c: char) -> JoinType {
    if c == '\u{0640}' || c == '\u{200D}' {
        return JoinType::JoinCausing;
    }
    if is_transparent_arabic_mark(c) {
        return JoinType::Transparent;
    }
    match arabic_forms(c) {
        Some(f) if f.initial.is_some() => JoinType::Dual,
        Some(f) if f.final_form.is_some() => JoinType::Right,
        _ => JoinType::NonJoining,
    }
}

fn lam_alef_ligature(alef: char, join_prev: bool) -> Option<char> {
    match (alef, join_prev) {
        ('\u{0622}', false) => Some('\u{FEF5}'), // لآ isolated
        ('\u{0622}', true) => Some('\u{FEF6}'),  // ـلآ final
        ('\u{0623}', false) => Some('\u{FEF7}'), // لأ isolated
        ('\u{0623}', true) => Some('\u{FEF8}'),  // ـلأ final
        ('\u{0625}', false) => Some('\u{FEF9}'), // لإ isolated
        ('\u{0625}', true) => Some('\u{FEFA}'),  // ـلإ final
        ('\u{0627}', false) => Some('\u{FEFB}'), // لا isolated
        ('\u{0627}', true) => Some('\u{FEFC}'),  // ـلا final
        _ => None,
    }
}

/// Reshapes logical-order Arabic/Persian/Urdu text into connected Presentation Forms-B/A,
/// handling right-joining vs dual-joining classes, Tatweel, transparent harakat/diacritics,
/// and mandatory Lam-Alef ligatures.
fn shape_arabic_text(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let types: Vec<JoinType> = chars.iter().copied().map(join_type).collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len() + 16);

    let prev_join_type = |idx: usize| -> JoinType {
        let mut j = idx;
        while j > 0 {
            j -= 1;
            if types[j] != JoinType::Transparent {
                return types[j];
            }
        }
        JoinType::NonJoining
    };

    let next_non_transparent = |idx: usize| -> Option<usize> {
        let mut j = idx + 1;
        while j < len {
            if types[j] != JoinType::Transparent {
                return Some(j);
            }
            j += 1;
        }
        None
    };

    let mut i = 0usize;
    while i < len {
        let ch = chars[i];
        let prev_t = prev_join_type(i);
        let prev_connects = matches!(prev_t, JoinType::Dual | JoinType::JoinCausing);

        // Mandatory Lam-Alef ligature (even with transparent diacritics between Lam and Alef)
        if ch == '\u{0644}'
            && let Some(next_idx) = next_non_transparent(i)
            && let Some(lig) = lam_alef_ligature(chars[next_idx], prev_connects)
        {
            out.push(lig);
            // Keep any diacritics that sat between Lam and Alef attached after the ligature
            for &mark in &chars[(i + 1)..next_idx] {
                out.push(mark);
            }
            i = next_idx + 1;
            continue;
        }

        if let Some(forms) = arabic_forms(ch) {
            let next_t = next_non_transparent(i)
                .map(|j| types[j])
                .unwrap_or(JoinType::NonJoining);
            let next_connects = matches!(
                next_t,
                JoinType::Dual | JoinType::Right | JoinType::JoinCausing
            );

            let shaped_char = match (prev_connects, next_connects) {
                (true, true) => forms.medial.or(forms.final_form).unwrap_or(forms.isolated),
                (true, false) => forms.final_form.unwrap_or(forms.isolated),
                (false, true) => forms.initial.unwrap_or(forms.isolated),
                (false, false) => forms.isolated,
            };
            out.push(shaped_char);
        } else {
            out.push(ch);
        }

        i += 1;
    }

    out
}

/// Applies Unicode BiDi visual reordering per line so pure RTL strings and mixed RTL+LTR
/// strings (e.g., `"مشروع BoughByte 2026.zip"`, `"C:\\مجلد عربي\\ملف.txt"`) render in
/// natural reading order inside egui's LTR glyph painter.
fn reorder_bidi_visual(text: &str) -> String {
    if !text.contains('\n') {
        return reorder_bidi_line_or_path(text);
    }

    let mut out = String::with_capacity(text.len());
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let (clean, had_cr) = match line.strip_suffix('\r') {
            Some(stripped) => (stripped, true),
            None => (line, false),
        };
        out.push_str(&reorder_bidi_line_or_path(clean));
        if had_cr {
            out.push('\r');
        }
    }
    out
}

/// For Windows paths (`\`-delimited), applies BiDi reordering per path component under LTR
/// base direction (UAX #9 HL4) so directory hierarchy stays left-to-right (`C:\parent\child`)
/// while every Arabic/RTL folder or file name renders naturally right-to-left.
fn reorder_bidi_line_or_path(line: &str) -> String {
    if line.is_empty() || line.is_ascii() {
        return line.to_string();
    }

    if line.contains('\\') {
        let mut out = String::with_capacity(line.len());
        for (idx, seg) in line.split('\\').enumerate() {
            if idx > 0 {
                out.push('\\');
            }
            if seg.is_empty() || seg.is_ascii() {
                out.push_str(seg);
            } else {
                out.push_str(&reorder_bidi_line(seg, Some(unicode_bidi::Level::ltr())));
            }
        }
        return out;
    }

    reorder_bidi_line(line, None)
}

fn reorder_bidi_line(line: &str, default_level: Option<unicode_bidi::Level>) -> String {
    if line.is_empty() || line.is_ascii() {
        return line.to_string();
    }

    let bidi_info = BidiInfo::new(line, default_level);
    let mut out = String::with_capacity(line.len());

    for para in &bidi_info.paragraphs {
        let range = para.range.clone();
        let (levels, runs) = bidi_info.visual_runs(para, range);
        for run in runs {
            let slice = &line[run.clone()];
            if levels[run.start].is_rtl() {
                push_reversed_rtl_run(&mut out, slice);
            } else {
                out.push_str(slice);
            }
        }
    }

    out
}

/// Reverses an RTL run into left-to-right visual glyph order while keeping combining marks
/// attached right after their base glyph and mirroring paired BiDi brackets.
fn push_reversed_rtl_run(out: &mut String, run: &str) {
    let mut clusters: Vec<(usize, usize)> = Vec::new();
    let mut start: Option<usize> = None;

    for (byte_idx, ch) in run.char_indices() {
        if is_combining_mark(ch) && start.is_some() {
            continue;
        }
        if let Some(prev_start) = start {
            clusters.push((prev_start, byte_idx));
        }
        start = Some(byte_idx);
    }
    if let Some(last_start) = start {
        clusters.push((last_start, run.len()));
    }

    for (c_start, c_end) in clusters.into_iter().rev() {
        for ch in run[c_start..c_end].chars() {
            out.push(mirror_bidi_bracket(ch));
        }
    }
}

#[inline]
fn is_combining_mark(c: char) -> bool {
    is_transparent_arabic_mark(c)
        || matches!(
            c as u32,
            0x0300..=0x036F | 0x0591..=0x05BD | 0x05BF | 0x05C1..=0x05C2 | 0x05C4..=0x05C5 | 0x05C7
        )
}

#[inline]
fn mirror_bidi_bracket(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_fast_path_borrows_without_allocation() {
        let input = r"C:\Program Files\BoughByte\boughbyte.exe";
        let res = shape_for_display(input);
        assert!(matches!(res, Cow::Borrowed(_)));
        assert_eq!(res.as_ref(), input);
    }

    #[test]
    fn pure_arabic_words_shape_into_connected_presentation_forms_and_rtl_order() {
        // "مجلد" = م(init) + ج(med) + ل(med) + د(final)
        // Visual L->R order reverses to: د(final) ل(med) ج(med) م(init)
        let shaped = shape_for_display("مجلد");
        let chars: Vec<char> = shaped.chars().collect();
        assert_eq!(chars, vec!['\u{FEAA}', '\u{FEE0}', '\u{FEA0}', '\u{FEE3}']);

        // "برنامج" = ب(init) + ر(fin) + ن(init) + ا(fin) + م(init) + ج(fin)
        // Visual L->R order reverses to: ج(fin) م(init) ا(fin) ن(init) ر(fin) ب(init)
        let prog = shape_for_display("برنامج");
        let prog_chars: Vec<char> = prog.chars().collect();
        assert_eq!(
            prog_chars,
            vec![
                '\u{FE9E}', '\u{FEE3}', '\u{FE8E}', '\u{FEE7}', '\u{FEAE}', '\u{FE91}'
            ]
        );
    }

    #[test]
    fn arabic_lam_alef_ligature_isolated_and_final_forms() {
        // "السلام عليكم": contains الـ -> ل + ا (connected after س? No, ا is right-joining,
        // so ا(iso) ل(init) س(med) ل+ا(final ligature U+FEFC) م(iso) ...)
        let greeting = shape_for_display("السلام عليكم");
        assert!(
            greeting.contains('\u{FEFC}'),
            "expected final Lam-Alef ligature (U+FEFC) in 'السلام عليكم', got: {greeting:?}"
        );
        // Must have two words separated by space, with 'عليكم' visually on the left of 'السلام'
        let parts: Vec<&str> = greeting.split(' ').collect();
        assert_eq!(parts.len(), 2);
        // Visually leftmost word is 'عليكم' (ending in final meem U+FEE2 on its far left)
        assert_eq!(parts[0].chars().next(), Some('\u{FEE2}'));
        // Visually rightmost word is 'السلام' (starting with isolated alef U+FE8D on its far right)
        assert_eq!(parts[1].chars().last(), Some('\u{FE8D}'));

        // Isolated Lam-Alef: "لا" -> single char U+FEFB
        assert_eq!(shape_for_display("لا").as_ref(), "\u{FEFB}");
        // Lam-Alef with Hamza above connected after Beh: "بلأ" -> ب(init) + ـلأ(final U+FEF8)
        // Reversed visually: U+FEF8, U+FE91
        let bala = shape_for_display("بلأ");
        assert_eq!(
            bala.chars().collect::<Vec<_>>(),
            vec!['\u{FEF8}', '\u{FE91}']
        );
    }

    #[test]
    fn multiline_arabic_wraps_in_logical_order_before_visual_reordering() {
        let text = "مجلد مؤقت يمكن حذفه بأمان بدون تأثير على جهازك";
        let wrapped = shape_multiline_for_display(text, 20);
        let lines: Vec<&str> = wrapped.lines().collect();
        assert!(
            lines.len() >= 2,
            "expected Arabic sentence to wrap into >= 2 lines, got: {lines:?}"
        );
        // Line 1 must contain the beginning ("مجلد") rather than the end ("جهازك")
        let shaped_first_word = shape_for_display("مجلد");
        let shaped_last_word = shape_for_display("جهازك");
        assert!(lines[0].contains(shaped_first_word.as_ref()));
        assert!(lines.last().unwrap().contains(shaped_last_word.as_ref()));
    }

    #[test]
    fn mixed_arabic_with_numbers_and_latin_preserves_ltr_runs() {
        // "مشروع 2026" -> RTL paragraph: visual order has "2026" (LTR intact!) on left,
        // space, and shaped/reversed "مشروع" on right.
        let mixed = shape_for_display("مشروع 2026");
        assert!(
            mixed.starts_with("2026 "),
            "expected LTR digits on left in RTL paragraph, got: {mixed:?}"
        );
        assert!(mixed.contains('\u{FEE3}')); // initial meem

        // Full Windows path starts with LTR drive letter -> LTR paragraph,
        // Arabic segments shaped & reversed in place while path structure stays L->R.
        let path = shape_for_display(r"C:\مجلد\ملف.txt");
        assert!(path.starts_with(r"C:\"), "got: {path:?}");
        assert!(path.ends_with(".txt"), "got: {path:?}");
        // "ملف" shaped = م(init U+FEE3) ل(med U+FEE0) ف(fin U+FED2) -> reversed: U+FED2 U+FEE0 U+FEE3
        assert!(path.contains("\u{FED2}\u{FEE0}\u{FEE3}"), "got: {path:?}");
    }

    #[test]
    fn non_arabic_unicode_passes_through_cleanly() {
        for sample in ["Документы", "プロジェクト", "中文文件夹", "한국어폴더"]
        {
            let res = shape_for_display(sample);
            assert_eq!(res.as_ref(), sample);
            assert!(matches!(res, Cow::Borrowed(_)));
        }
    }

    #[test]
    fn persian_and_urdu_letters_shape_properly() {
        // "پنجره" -> پ(init U+FB58) ن(med U+FEE8) ج(med U+FEA0) ر(fin U+FEAE) ه(iso U+FEE9)
        let persian = shape_for_display("پنجره");
        assert_eq!(
            persian.chars().collect::<Vec<_>>(),
            vec!['\u{FEE9}', '\u{FEAE}', '\u{FEA0}', '\u{FEE8}', '\u{FB58}']
        );
    }

    #[test]
    fn system_unicode_fallback_fonts_load_into_egui_without_error() {
        let ctx = egui::Context::default();
        install_unicode_fallback_fonts(&ctx);
        #[cfg(windows)]
        {
            let defs = build_unicode_font_definitions();
            assert!(
                defs.font_data.contains_key("win_ui_unicode"),
                "expected Windows UI Unicode fallback font (segoeui/tahoma/arial) to load"
            );
            // Force egui to initialize its font atlas and verify Arabic + CJK glyph resolution
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                ctx.fonts(|fonts| {
                    for sample in ["مجلد عربي 2026", "中文文件夹", "プロジェクト", "한국어"]
                    {
                        let galley = fonts.layout_no_wrap(
                            shape_for_display(sample).into_owned(),
                            egui::FontId::proportional(13.0),
                            egui::Color32::WHITE,
                        );
                        assert!(
                            galley.size().x > 10.0,
                            "expected rendered width > 10px for {sample}"
                        );
                    }
                });
            });
        }
    }
}
