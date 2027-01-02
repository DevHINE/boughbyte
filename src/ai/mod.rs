pub mod analyzer;
pub mod client;

use crate::model::NodeId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// Target language for AI replies (mirrors UI `AppLanguage` inside the core library crate).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AiLanguage {
    #[default]
    En,
    Ar,
    Es,
    Fr,
    De,
    Tr,
    Ru,
    Zh,
    Ja,
    Ko,
}

impl AiLanguage {
    pub fn from_code(code: &str) -> Self {
        match code.trim().to_ascii_lowercase().as_str() {
            "ar" => Self::Ar,
            "es" => Self::Es,
            "fr" => Self::Fr,
            "de" => Self::De,
            "tr" => Self::Tr,
            "ru" => Self::Ru,
            "zh" => Self::Zh,
            "ja" => Self::Ja,
            "ko" => Self::Ko,
            _ => Self::En,
        }
    }

    pub fn english_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Ar => "Arabic (العربية)",
            Self::Es => "Spanish (Español)",
            Self::Fr => "French (Français)",
            Self::De => "German (Deutsch)",
            Self::Tr => "Turkish (Türkçe)",
            Self::Ru => "Russian (Русский)",
            Self::Zh => "Simplified Chinese (简体中文)",
            Self::Ja => "Japanese (日本語)",
            Self::Ko => "Korean (한국어)",
        }
    }

    /// Strict top-of-system-prompt language lock so models never drift into another language.
    pub fn system_rule(self) -> &'static str {
        match self {
            Self::En => {
                "CRITICAL LANGUAGE RULE: Write 100% of your reply in English ONLY. Never reply in Arabic, Chinese, Russian, Spanish, or any other language."
            }
            Self::Ar => {
                "CRITICAL LANGUAGE RULE: Write 100% of your reply in natural, clear Arabic (العربية) ONLY. NEVER reply in English, Chinese, Russian, or any other language. Keep only actual Windows file paths, folder/app names (like Steam, NVIDIA), and file extensions in Latin script."
            }
            Self::Es => {
                "CRITICAL LANGUAGE RULE: Write 100% of your reply in natural Spanish (Español) ONLY. Never reply in English, Chinese, Arabic, or any other language. Keep exact Windows file paths and app names verbatim."
            }
            Self::Fr => {
                "CRITICAL LANGUAGE RULE: Write 100% of your reply in natural French (Français) ONLY. Never reply in English, Chinese, Arabic, or any other language. Keep exact Windows file paths and app names verbatim."
            }
            Self::De => {
                "CRITICAL LANGUAGE RULE: Write 100% of your reply in natural German (Deutsch) ONLY. Never reply in English, Chinese, Arabic, or any other language. Keep exact Windows file paths and app names verbatim."
            }
            Self::Tr => {
                "CRITICAL LANGUAGE RULE: Write 100% of your reply in natural Turkish (Türkçe) ONLY. Never reply in English, Chinese, Arabic, or any other language. Keep exact Windows file paths and app names verbatim."
            }
            Self::Ru => {
                "CRITICAL LANGUAGE RULE: Write 100% of your reply in natural Russian (Русский) ONLY. Never reply in English, Chinese, Arabic, or any other language. Keep exact Windows file paths and app names verbatim."
            }
            Self::Zh => {
                "CRITICAL LANGUAGE RULE: Write 100% of your reply in natural Simplified Chinese (简体中文) ONLY. Never reply in English, Arabic, Russian, or any other language. Keep exact Windows file paths and app names verbatim."
            }
            Self::Ja => {
                "CRITICAL LANGUAGE RULE: Write 100% of your reply in natural Japanese (日本語) ONLY. Never reply in English, Chinese, Arabic, or any other language. Keep exact Windows file paths and app names verbatim."
            }
            Self::Ko => {
                "CRITICAL LANGUAGE RULE: Write 100% of your reply in natural Korean (한국어) ONLY. Never reply in English, Chinese, Arabic, or any other language. Keep exact Windows file paths and app names verbatim."
            }
        }
    }

    /// Short reminder written IN the target language itself, appended at the end of the user turn
    /// where small & free LLMs pay maximum attention.
    pub fn native_user_reminder(self) -> &'static str {
        match self {
            Self::En => "[Important: Reply strictly in English only, concisely and clearly.]",
            Self::Ar => {
                "[تنبيه مهم: أجب باللغة العربية فقط بشكل مختصر وواضح. لا ترد بالإنجليزية أو بأي لغة أخرى.]"
            }
            Self::Es => {
                "[Muy importante: Responde estrictamente solo en español, de forma breve y clara.]"
            }
            Self::Fr => {
                "[Très important : Réponds strictement en français uniquement, de façon concise et claire.]"
            }
            Self::De => {
                "[Sehr wichtig: Antworte ausschließlich auf Deutsch, kurz und klar.]"
            }
            Self::Tr => "[Çok önemli: Sadece Türkçe olarak kısa ve net yanıt ver.]",
            Self::Ru => {
                "[Очень важно: Отвечай строго только на русском языке, кратко и понятно.]"
            }
            Self::Zh => "[非常重要：请严格仅使用简体中文简明清晰地回答，不要使用其他语言。]",
            Self::Ja => {
                "[重要：必ず日本語のみで簡潔かつ分かりやすく回答してください。他の言語は使わないでください。]"
            }
            Self::Ko => {
                "[매우 중요: 반드시 한국어로만 간결하고 명확하게 답변하세요. 다른 언어를 사용하지 마세요.]"
            }
        }
    }

    pub fn native_audit_reminder(self) -> &'static str {
        match self {
            Self::En => {
                "[Write all JSON text values (summary, title, app_status, reason, impact, action_hint) in English only. Keep JSON keys, enum values, and paths exact.]"
            }
            Self::Ar => {
                "[مهم جداً: اكتب كل القيم النصية في JSON (summary, title, app_status, reason, impact, action_hint) باللغة العربية فقط، مع إبقاء مفاتيح JSON والمسارات وقيم category/safety كما هي.]"
            }
            Self::Es => {
                "[Escribe todos los valores de texto JSON (summary, title, app_status, reason, impact, action_hint) solo en español. Mantén claves JSON, enums y rutas exactos.]"
            }
            Self::Fr => {
                "[Écris toutes les valeurs texte JSON (summary, title, app_status, reason, impact, action_hint) uniquement en français. Garde les clés JSON, enums et chemins exacts.]"
            }
            Self::De => {
                "[Schreibe alle JSON-Textwerte (summary, title, app_status, reason, impact, action_hint) ausschließlich auf Deutsch. Behalte JSON-Schlüssel, Enums und Pfade exakt bei.]"
            }
            Self::Tr => {
                "[Tüm JSON metin değerlerini (summary, title, app_status, reason, impact, action_hint) yalnızca Türkçe yaz. JSON anahtarlarını, enum değerlerini ve yolları aynen koru.]"
            }
            Self::Ru => {
                "[Пиши все текстовые значения JSON (summary, title, app_status, reason, impact, action_hint) строго на русском языке. Ключи JSON, enum и пути оставь без изменений.]"
            }
            Self::Zh => {
                "[所有 JSON 文本值（summary、title、app_status、reason、impact、action_hint）必须仅使用简体中文编写；保持 JSON 键名、枚举值和文件路径不变。]"
            }
            Self::Ja => {
                "[JSONのテキスト値（summary, title, app_status, reason, impact, action_hint）はすべて日本語のみで書いてください。JSONキー・enum値・パスはそのまま保持してください。]"
            }
            Self::Ko => {
                "[모든 JSON 텍스트 값(summary, title, app_status, reason, impact, action_hint)은 반드시 한국어로만 작성하세요. JSON 키, enum 값, 경로는 그대로 유지하세요.]"
            }
        }
    }

    pub fn inspect_user_prefix(self) -> &'static str {
        match self {
            Self::En => "Analyze this Windows item and explain it in English only:",
            Self::Ar => "حلّل هذا العنصر واشرحه باللغة العربية فقط:",
            Self::Es => "Analiza este elemento de Windows y explícalo solo en español:",
            Self::Fr => "Analyse cet élément Windows et explique-le uniquement en français :",
            Self::De => "Analysiere dieses Windows-Element und erkläre es ausschließlich auf Deutsch:",
            Self::Tr => "Bu Windows öğesini analiz et ve yalnızca Türkçe açıkla:",
            Self::Ru => "Проанализируй этот элемент Windows и объясни его только на русском:",
            Self::Zh => "分析此 Windows 项目并仅使用简体中文说明：",
            Self::Ja => "このWindows項目を分析し、日本語のみで説明してください：",
            Self::Ko => "이 Windows 항목을 분석하고 한국어로만 설명해 주세요:",
        }
    }

    /// Resolves the best reply language for interactive chat:
    /// - If the user clearly typed in a specific non-Latin script (Arabic, Russian, Chinese,
    ///   Japanese, Korean), always match the user's message language!
    /// - If the user typed a clear multi-word English sentence while using a non-Latin UI,
    ///   match English!
    /// - Otherwise (including paths, filenames, short keywords, or matching UI language),
    ///   strictly follow `ui_lang`.
    pub fn resolve_for_chat(ui_lang: Self, user_question: &str) -> Self {
        let prose = strip_paths_and_tokens(user_question);
        let counts = count_scripts(&prose);
        if counts.arabic >= 2 {
            return Self::Ar;
        }
        if counts.cyrillic >= 2 {
            return Self::Ru;
        }
        if counts.hangul >= 2 {
            return Self::Ko;
        }
        if counts.kana >= 2 {
            return Self::Ja;
        }
        if counts.cjk_han >= 2 {
            return Self::Zh;
        }
        if counts.latin >= 10
            && !matches!(
                ui_lang,
                Self::En | Self::Es | Self::Fr | Self::De | Self::Tr
            )
            && count_english_stopwords(&prose) >= 3
        {
            return Self::En;
        }
        ui_lang
    }

    /// Verifies that an AI model's reply is actually written in `target` rather than drifting
    /// into English, Chinese, Russian, etc. Strips Windows file paths, extensions, and verdict tags
    /// first so legitimate technical names never cause false positives.
    pub fn reply_matches_language(reply: &str, target: Self) -> bool {
        let prose = strip_paths_and_tokens(reply);
        let c = count_scripts(&prose);
        let total = c.total();
        if total < 8 {
            return true;
        }

        match target {
            Self::Ar => {
                c.arabic >= 4
                    && (c.arabic * 100 / total) >= 35
                    && (c.cjk_han + c.kana + c.hangul + c.cyrillic) < 4
            }
            Self::Ru => {
                c.cyrillic >= 4
                    && (c.cyrillic * 100 / total) >= 35
                    && (c.arabic + c.cjk_han + c.kana + c.hangul) < 4
            }
            Self::Zh => {
                c.cjk_han >= 3 && (c.arabic + c.cyrillic + c.hangul) < 4 && c.kana < c.cjk_han
            }
            Self::Ja => (c.kana + c.cjk_han) >= 3 && (c.arabic + c.cyrillic + c.hangul) < 4,
            Self::Ko => c.hangul >= 3 && (c.arabic + c.cyrillic) < 4,
            Self::En => {
                c.latin >= 4
                    && ((c.arabic + c.cyrillic + c.cjk_han + c.kana + c.hangul) * 100 / total) < 12
            }
            Self::Es | Self::Fr | Self::De | Self::Tr => {
                let non_latin = c.arabic + c.cyrillic + c.cjk_han + c.kana + c.hangul;
                if c.latin < 4 || (non_latin * 100 / total) >= 12 {
                    return false;
                }
                // Catch blatant English drift on European/Turkish languages when prose is substantial
                let en_hits = count_english_stopwords(&prose);
                let target_hits = count_latin_lang_markers(&prose, target);
                !(en_hits >= 5 && target_hits == 0)
            }
        }
    }
}

#[derive(Default, Debug, Clone, Copy)]
struct ScriptCounts {
    latin: usize,
    arabic: usize,
    cyrillic: usize,
    cjk_han: usize,
    kana: usize,
    hangul: usize,
}

impl ScriptCounts {
    fn total(self) -> usize {
        self.latin + self.arabic + self.cyrillic + self.cjk_han + self.kana + self.hangul
    }
}

fn count_scripts(s: &str) -> ScriptCounts {
    let mut c = ScriptCounts::default();
    for ch in s.chars() {
        let code = ch as u32;
        if ch.is_ascii_alphabetic() || matches!(code, 0x00C0..=0x024F | 0x1E00..=0x1EFF) {
            c.latin += 1;
        } else if matches!(code, 0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF) {
            c.arabic += 1;
        } else if matches!(code, 0x0400..=0x052F) {
            c.cyrillic += 1;
        } else if matches!(code, 0x3040..=0x30FF | 0x31F0..=0x31FF) {
            c.kana += 1;
        } else if matches!(code, 0xAC00..=0xD7AF | 0x1100..=0x11FF) {
            c.hangul += 1;
        } else if matches!(code, 0x4E00..=0x9FFF | 0x3400..=0x4DBF) {
            c.cjk_han += 1;
        }
    }
    c
}

/// Removes Windows paths (`C:\...`), URLs, file extensions, size units, and standard verdict tags
/// before inspecting natural-language script distribution.
fn strip_paths_and_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.lines() {
        let t = line.trim();
        let upper = t.to_ascii_uppercase();
        if matches!(
            upper.as_str(),
            "SAFE" | "SAFE TO DELETE" | "REVIEW" | "REVIEW FIRST" | "CAUTION" | "DO NOT DELETE" | "PROTECTED"
        ) {
            continue;
        }
        for tok in t.split_whitespace() {
            let clean = tok.trim_matches(|ch: char| {
                matches!(ch, '"' | '\'' | '`' | '(' | ')' | '[' | ']' | ',' | ';' | ':')
            });
            if clean.is_empty() {
                continue;
            }
            // Skip Windows drive paths, UNC paths, slash paths, URLs, and dot-extensions
            if clean.contains('\\')
                || clean.contains("://")
                || (clean.starts_with('/') && clean.len() > 2)
                || (clean.starts_with('.') && clean.len() <= 8)
                || (clean.len() >= 2 && clean.as_bytes()[1] == b':')
                || clean.contains("<USER>")
            {
                continue;
            }
            // Skip pure filenames with extensions like `appinfo.vdf` or `boughbyte.exe`
            if let Some((_, ext)) = clean.rsplit_once('.')
                && !ext.is_empty()
                && ext.len() <= 5
                && ext.chars().all(|ch| ch.is_ascii_alphanumeric())
                && clean.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
            {
                continue;
            }
            out.push_str(clean);
            out.push(' ');
        }
    }
    out
}

fn count_english_stopwords(prose: &str) -> usize {
    prose
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| {
            matches!(
                w.to_ascii_lowercase().as_str(),
                "the"
                    | "this"
                    | "that"
                    | "these"
                    | "with"
                    | "from"
                    | "your"
                    | "you"
                    | "can"
                    | "should"
                    | "would"
                    | "delete"
                    | "remove"
                    | "folder"
                    | "files"
                    | "file"
                    | "safe"
                    | "what"
                    | "which"
                    | "without"
                    | "safely"
                    | "impact"
                    | "unused"
                    | "space"
                    | "clean"
            )
        })
        .count()
}

fn count_latin_lang_markers(prose: &str, lang: AiLanguage) -> usize {
    let mut hits = 0usize;
    for raw_w in prose.split(|c: char| !c.is_alphabetic()) {
        let w = raw_w.to_lowercase();
        let matched = match lang {
            AiLanguage::Es => matches!(
                w.as_str(),
                "el" | "la" | "los" | "las" | "que" | "para" | "con" | "una" | "uno" | "este"
                    | "esta" | "carpeta" | "archivo" | "archivos" | "eliminar" | "seguro"
                    | "espacio" | "puede" | "puedes"
            ) || raw_w.chars().any(|c| matches!(c, 'ñ' | 'Ñ' | 'á' | 'é' | 'í' | 'ó' | 'ú' | '¿' | '¡')),
            AiLanguage::Fr => matches!(
                w.as_str(),
                "le" | "la" | "les" | "des" | "une" | "dans" | "pour" | "avec" | "est" | "sont"
                    | "ce" | "cette" | "dossier" | "fichier" | "fichiers" | "supprimer" | "espace"
                    | "vous" | "peut"
            ) || raw_w.chars().any(|c| matches!(c, 'é' | 'è' | 'ê' | 'à' | 'ç' | 'ù' | 'ô')),
            AiLanguage::De => matches!(
                w.as_str(),
                "der" | "die" | "das" | "und" | "ist" | "sind" | "ein" | "eine" | "mit" | "für"
                    | "von" | "ordner" | "datei" | "dateien" | "löschen" | "sicher" | "kann"
                    | "nicht" | "wird"
            ) || raw_w.chars().any(|c| matches!(c, 'ä' | 'ö' | 'ü' | 'ß' | 'Ä' | 'Ö' | 'Ü')),
            AiLanguage::Tr => matches!(
                w.as_str(),
                "bu" | "ve" | "bir" | "için" | "ile" | "klasör" | "dosya" | "dosyalar" | "silmek"
                    | "güvenli" | "alan" | "etki" | "olarak" | "değil" | "silebilirsiniz"
            ) || raw_w.chars().any(|c| matches!(c, 'ğ' | 'Ğ' | 'ş' | 'Ş' | 'ı' | 'İ' | 'ö' | 'ü' | 'ç')),
            _ => false,
        };
        if matched {
            hits += 1;
        }
    }
    hits
}

/// Supported built-in & external free AI providers + offline Ollama/LM Studio + Custom OpenAI API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AiProvider {
    /// Zero-setup built-in free AI (no API key or account needed — works on click #1!).
    #[default]
    InstantFree,
    OpenRouter,
    Gemini,
    Groq,
    OllamaLocal,
    Custom,
}

impl AiProvider {
    pub const ALL: [AiProvider; 6] = [
        AiProvider::InstantFree,
        AiProvider::OpenRouter,
        AiProvider::Gemini,
        AiProvider::Groq,
        AiProvider::OllamaLocal,
        AiProvider::Custom,
    ];

    pub fn id(self) -> &'static str {
        match self {
            AiProvider::InstantFree => "instant_free",
            AiProvider::OpenRouter => "openrouter",
            AiProvider::Gemini => "gemini",
            AiProvider::Groq => "groq",
            AiProvider::OllamaLocal => "ollama",
            AiProvider::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AiProvider::InstantFree => "Instant Free AI (No Key Needed)",
            AiProvider::OpenRouter => "OpenRouter (14+ Free Models)",
            AiProvider::Gemini => "Google Gemini (Free Tier)",
            AiProvider::Groq => "Groq (Ultra-Fast Free)",
            AiProvider::OllamaLocal => "Local AI (Ollama / LM Studio)",
            AiProvider::Custom => "Custom OpenAI API",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            AiProvider::InstantFree => "Free AI",
            AiProvider::OpenRouter => "OpenRouter",
            AiProvider::Gemini => "Gemini",
            AiProvider::Groq => "Groq",
            AiProvider::OllamaLocal => "Local AI",
            AiProvider::Custom => "Custom AI",
        }
    }

    pub fn tagline(self) -> &'static str {
        match self {
            AiProvider::InstantFree => {
                "Works immediately out of the box — zero signup, zero API key"
            }
            AiProvider::OpenRouter => "Auto-router + 14+ live :free models, no credit card",
            AiProvider::Gemini => "Google AI Studio free tier, huge context, no credit card",
            AiProvider::Groq => "Blazing-fast LPU inference free tier, no credit card",
            AiProvider::OllamaLocal => "100% offline & private on your PC, zero API key",
            AiProvider::Custom => "Any OpenAI-compatible server (Mistral, DeepSeek, Together...)",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            AiProvider::InstantFree => "https://text.pollinations.ai/openai",
            AiProvider::OpenRouter => "https://openrouter.ai/api/v1",
            AiProvider::Gemini => "https://generativelanguage.googleapis.com/v1beta/openai",
            AiProvider::Groq => "https://api.groq.com/openai/v1",
            AiProvider::OllamaLocal => "http://localhost:11434/v1",
            AiProvider::Custom => "https://api.openai.com/v1",
        }
    }

    pub fn free_key_url(self) -> Option<&'static str> {
        match self {
            AiProvider::InstantFree => None,
            AiProvider::OpenRouter => Some("https://openrouter.ai/keys"),
            AiProvider::Gemini => Some("https://aistudio.google.com/apikey"),
            AiProvider::Groq => Some("https://console.groq.com/keys"),
            AiProvider::OllamaLocal => Some("https://ollama.com/download"),
            AiProvider::Custom => None,
        }
    }

    pub fn free_key_button_label(self) -> &'static str {
        match self {
            AiProvider::OllamaLocal => "Download Ollama (Free)",
            _ => "Get Free Key",
        }
    }

    pub fn requires_api_key(self) -> bool {
        matches!(
            self,
            AiProvider::OpenRouter | AiProvider::Gemini | AiProvider::Groq
        )
    }

    pub fn default_model(self) -> &'static str {
        match self {
            AiProvider::InstantFree => "openai",
            AiProvider::OpenRouter => "openrouter/free",
            AiProvider::Gemini => "gemini-2.5-flash",
            AiProvider::Groq => "openai/gpt-oss-120b",
            AiProvider::OllamaLocal => "llama3.2",
            AiProvider::Custom => "gpt-4o-mini",
        }
    }

    pub fn preset_models(self) -> &'static [(&'static str, &'static str)] {
        match self {
            AiProvider::InstantFree => &[("openai", "Instant Free AI — Nemotron 3.5 30B (No Key)")],
            AiProvider::OpenRouter => &[
                ("openrouter/free", "Auto Free Router (Best Live Free Model)"),
                (
                    "nvidia/nemotron-3.5-super-vl:free",
                    "NVIDIA Nemotron 3.5 Super (Free)",
                ),
                (
                    "prime-intellect/intellect-4:free",
                    "Prime Intellect 4 (Free)",
                ),
                ("z-ai/glm-latest:free", "Z-AI GLM Latest (Free)"),
                ("recursive/flint-v1.1:free", "Recursive Flint 1.1 (Free)"),
                ("liquid/lfm-3-1.7b:free", "Liquid LFM 3 Fast (Free)"),
                ("scaledown/toolcall:free", "ScaleDown Toolcall (Free)"),
                ("particle-ai/particle-1:free", "Particle 1 (Free)"),
                (
                    "meta-llama/llama-3.3-70b-instruct:free",
                    "Llama 3.3 70B Instruct (Free)",
                ),
                ("google/gemma-3-27b-it:free", "Gemma 3 27B (Free)"),
                ("qwen/qwen3-coder:free", "Qwen3 Coder (Free)"),
                ("deepseek/deepseek-r1-0528:free", "DeepSeek R1 (Free)"),
            ],
            AiProvider::Gemini => &[
                ("gemini-2.5-flash", "Gemini 2.5 Flash (Recommended)"),
                ("gemini-2.5-flash-lite", "Gemini 2.5 Flash-Lite (Fastest)"),
                ("gemma-3-27b-it", "Gemma 3 27B (Open Weight)"),
            ],
            AiProvider::Groq => &[
                ("openai/gpt-oss-120b", "GPT-OSS 120B (Smartest)"),
                ("openai/gpt-oss-20b", "GPT-OSS 20B (Ultra Fast)"),
                ("qwen/qwen3-32b", "Qwen3 32B (Multilingual)"),
            ],
            AiProvider::OllamaLocal => &[
                ("llama3.2", "Llama 3.2 (Local)"),
                ("qwen2.5:7b", "Qwen 2.5 7B (Local)"),
                ("gemma3:12b", "Gemma 3 12B (Local)"),
                ("deepseek-r1:8b", "DeepSeek R1 8B (Local)"),
                ("phi4", "Phi-4 14B (Local)"),
                ("mistral", "Mistral 7B (Local)"),
            ],
            AiProvider::Custom => &[("gpt-4o-mini", "Custom Model ID")],
        }
    }
}

/// Curated 1-click quick-pick entry combining provider + model so users can browse 20+ built-in
/// models from a single unified selector without touching URLs or complicated settings.
#[derive(Debug, Clone, Copy)]
pub struct QuickModelChoice {
    pub provider: AiProvider,
    pub model_id: &'static str,
    pub display_name: &'static str,
    pub badge: &'static str,
}

pub const QUICK_MODEL_CATALOG: &[QuickModelChoice] = &[
    QuickModelChoice {
        provider: AiProvider::InstantFree,
        model_id: "openai",
        display_name: "Instant Free AI (Nemotron 3.5 30B)",
        badge: "NO KEY",
    },
    QuickModelChoice {
        provider: AiProvider::OpenRouter,
        model_id: "openrouter/free",
        display_name: "OpenRouter Auto Free Router",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::OpenRouter,
        model_id: "nvidia/nemotron-3.5-super-vl:free",
        display_name: "NVIDIA Nemotron 3.5 Super",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::OpenRouter,
        model_id: "prime-intellect/intellect-4:free",
        display_name: "Prime Intellect 4",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::OpenRouter,
        model_id: "z-ai/glm-latest:free",
        display_name: "Z-AI GLM Latest",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::OpenRouter,
        model_id: "recursive/flint-v1.1:free",
        display_name: "Recursive Flint 1.1",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::OpenRouter,
        model_id: "liquid/lfm-3-1.7b:free",
        display_name: "Liquid LFM 3 Fast",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::OpenRouter,
        model_id: "meta-llama/llama-3.3-70b-instruct:free",
        display_name: "Meta Llama 3.3 70B",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::OpenRouter,
        model_id: "google/gemma-3-27b-it:free",
        display_name: "Google Gemma 3 27B",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::OpenRouter,
        model_id: "qwen/qwen3-coder:free",
        display_name: "Qwen3 Coder",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::OpenRouter,
        model_id: "deepseek/deepseek-r1-0528:free",
        display_name: "DeepSeek R1",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::Gemini,
        model_id: "gemini-2.5-flash",
        display_name: "Google Gemini 2.5 Flash",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::Gemini,
        model_id: "gemini-2.5-flash-lite",
        display_name: "Google Gemini 2.5 Flash-Lite",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::Gemini,
        model_id: "gemma-3-27b-it",
        display_name: "Google Gemma 3 27B (AI Studio)",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::Groq,
        model_id: "openai/gpt-oss-120b",
        display_name: "Groq GPT-OSS 120B (Fast)",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::Groq,
        model_id: "openai/gpt-oss-20b",
        display_name: "Groq GPT-OSS 20B (Instant)",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::Groq,
        model_id: "qwen/qwen3-32b",
        display_name: "Groq Qwen3 32B",
        badge: "FREE KEY",
    },
    QuickModelChoice {
        provider: AiProvider::OllamaLocal,
        model_id: "llama3.2",
        display_name: "Local Ollama — Llama 3.2",
        badge: "OFFLINE",
    },
    QuickModelChoice {
        provider: AiProvider::OllamaLocal,
        model_id: "qwen2.5:7b",
        display_name: "Local Ollama — Qwen 2.5 7B",
        badge: "OFFLINE",
    },
    QuickModelChoice {
        provider: AiProvider::OllamaLocal,
        model_id: "gemma3:12b",
        display_name: "Local Ollama — Gemma 3 12B",
        badge: "OFFLINE",
    },
    QuickModelChoice {
        provider: AiProvider::OllamaLocal,
        model_id: "deepseek-r1:8b",
        display_name: "Local Ollama — DeepSeek R1 8B",
        badge: "OFFLINE",
    },
    QuickModelChoice {
        provider: AiProvider::OllamaLocal,
        model_id: "phi4",
        display_name: "Local Ollama — Phi-4 14B",
        badge: "OFFLINE",
    },
];

/// Persisted AI configuration stored inside AppSettings (never leaked to Feedback or exports).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub provider: AiProvider,
    pub model: String,
    /// Per-provider API keys keyed by `AiProvider::id()`.
    pub api_keys: HashMap<String, String>,
    /// Per-provider remembered model selection keyed by `AiProvider::id()`.
    pub provider_models: HashMap<String, String>,
    /// Custom base URL used for `AiProvider::Custom`.
    pub custom_base_url: String,
    /// Local Ollama/LM Studio base URL override.
    pub local_base_url: String,
    /// Replace `C:\Users\<username>` with `C:\Users\<USER>` before sending to cloud models.
    pub anonymize_username: bool,
    /// Threshold in days to flag large unused/dormant items and games.
    pub unused_days_threshold: u32,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            provider: AiProvider::InstantFree,
            model: AiProvider::InstantFree.default_model().to_string(),
            api_keys: HashMap::new(),
            provider_models: HashMap::new(),
            custom_base_url: AiProvider::Custom.default_base_url().to_string(),
            local_base_url: AiProvider::OllamaLocal.default_base_url().to_string(),
            anonymize_username: true,
            unused_days_threshold: 180,
        }
    }
}

impl AiSettings {
    pub fn active_api_key(&self) -> &str {
        self.api_keys
            .get(self.provider.id())
            .map(String::as_str)
            .unwrap_or("")
    }

    pub fn set_active_api_key(&mut self, key: String) {
        self.api_keys.insert(self.provider.id().to_string(), key);
    }

    pub fn active_base_url(&self) -> String {
        match self.provider {
            AiProvider::OllamaLocal => {
                let u = self.local_base_url.trim();
                if u.is_empty() {
                    AiProvider::OllamaLocal.default_base_url().to_string()
                } else {
                    u.trim_end_matches('/').to_string()
                }
            }
            AiProvider::Custom => {
                let u = self.custom_base_url.trim();
                if u.is_empty() {
                    AiProvider::Custom.default_base_url().to_string()
                } else {
                    u.trim_end_matches('/').to_string()
                }
            }
            other => other.default_base_url().to_string(),
        }
    }

    pub fn active_model(&self) -> String {
        let m = self.model.trim();
        if m.is_empty() {
            self.provider.default_model().to_string()
        } else {
            m.to_string()
        }
    }

    pub fn active_model_friendly_name(&self) -> String {
        let cur_model = self.active_model();
        if let Some(choice) = QUICK_MODEL_CATALOG
            .iter()
            .find(|c| c.provider == self.provider && c.model_id == cur_model)
        {
            return choice.display_name.to_string();
        }
        format!("{} • {}", self.provider.short_label(), cur_model)
    }

    pub fn select_quick_choice(&mut self, provider: AiProvider, model_id: &str) {
        if self.provider != provider {
            if !self.model.trim().is_empty() {
                self.provider_models.insert(
                    self.provider.id().to_string(),
                    self.model.trim().to_string(),
                );
            }
            self.provider = provider;
        }
        self.model = model_id.to_string();
        self.provider_models
            .insert(provider.id().to_string(), model_id.to_string());
    }

    pub fn switch_provider(&mut self, next: AiProvider) {
        if self.provider == next {
            return;
        }
        if !self.model.trim().is_empty() {
            self.provider_models.insert(
                self.provider.id().to_string(),
                self.model.trim().to_string(),
            );
        }
        self.provider = next;
        self.model = self
            .provider_models
            .get(next.id())
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| next.default_model().to_string());
    }

    pub fn is_ready_without_key_prompt(&self) -> bool {
        if !self.provider.requires_api_key() {
            return true;
        }
        !self.active_api_key().trim().is_empty()
    }

    /// Maximum character budget for the disk dossier so free-tier APIs never hit HTTP 413 or TPM caps.
    pub fn recommended_dossier_chars(&self) -> usize {
        if self.provider == AiProvider::InstantFree
            || (self.provider.requires_api_key() && self.active_api_key().trim().is_empty())
        {
            8_200
        } else if self.provider == AiProvider::Groq {
            10_500
        } else {
            18_000
        }
    }

    pub fn sanitized(mut self) -> Self {
        if self.model.trim().is_empty() {
            self.model = self.provider.default_model().to_string();
        }
        self.unused_days_threshold = self.unused_days_threshold.clamp(30, 1095);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SafetyLevel {
    Safe,
    Caution,
    DoNotDelete,
}

impl SafetyLevel {
    pub fn label(self) -> &'static str {
        match self {
            SafetyLevel::Safe => "SAFE",
            SafetyLevel::Caution => "REVIEW",
            SafetyLevel::DoNotDelete => "PROTECTED",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FindingCategory {
    TempCache,
    DriverLeftover,
    UnusedOld,
    BuildArtifact,
    InstallerArchive,
    GameMedia,
    AppDataLeftover,
    OrphanLeftover,
    AiWeightsVm,
    SystemProtected,
    Other,
}

impl FindingCategory {
    pub fn label(self) -> &'static str {
        match self {
            FindingCategory::TempCache => "Temp & Cache",
            FindingCategory::DriverLeftover => "Drivers",
            FindingCategory::UnusedOld => "Unused / Old",
            FindingCategory::BuildArtifact => "Dev & Build",
            FindingCategory::InstallerArchive => "Installers",
            FindingCategory::GameMedia => "Games & Media",
            FindingCategory::AppDataLeftover => "App Data",
            FindingCategory::OrphanLeftover => "Uninstalled Leftover",
            FindingCategory::AiWeightsVm => "AI / VMs",
            FindingCategory::SystemProtected => "System Core",
            FindingCategory::Other => "Other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FindingSource {
    LocalHeuristic,
    AiModel,
}

#[derive(Debug, Clone)]
pub struct AuditFinding {
    pub id: String,
    pub title: String,
    pub path: PathBuf,
    pub node_id: Option<NodeId>,
    pub allocated: u64,
    pub size: u64,
    pub file_count: u64,
    pub days_unused: Option<u32>,
    pub category: FindingCategory,
    pub safety: SafetyLevel,
    pub reason: String,
    pub impact: String,
    pub action_hint: String,
    /// Cross-folder / cross-file dependencies & linked items discovered in the scan tree.
    pub related_paths: Vec<String>,
    /// Optional status tag such as "Installed App", "Uninstalled Leftover", "Unused Game", "Hardware Driver".
    pub app_status: Option<String>,
    pub source: FindingSource,
    pub selected_for_clean: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SmartAuditReport {
    pub findings: Vec<AuditFinding>,
    pub ai_summary: Option<String>,
    pub ai_model_used: Option<String>,
    pub installed_apps_count: usize,
    pub generated_at_secs: i64,
    pub scanned_target_label: String,
}

impl SmartAuditReport {
    pub fn total_safe_bytes(&self) -> u64 {
        self.findings
            .iter()
            .filter(|f| f.safety == SafetyLevel::Safe)
            .fold(0u64, |acc, f| acc.saturating_add(f.allocated))
    }

    pub fn total_caution_bytes(&self) -> u64 {
        self.findings
            .iter()
            .filter(|f| f.safety == SafetyLevel::Caution)
            .fold(0u64, |acc, f| acc.saturating_add(f.allocated))
    }

    pub fn selected_safe_items(&self) -> Vec<(NodeId, PathBuf, String, u64)> {
        self.findings
            .iter()
            .filter(|f| f.selected_for_clean && f.safety == SafetyLevel::Safe)
            .filter_map(|f| {
                f.node_id
                    .map(|nid| (nid, f.path.clone(), f.title.clone(), f.allocated))
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatRole {
    User,
    Assistant,
}

#[derive(Debug, Clone)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
    pub model_label: Option<String>,
}

/// Redacts Windows usernames (`C:\Users\<name>\...`) before sending paths to cloud AI APIs,
/// and restores them back when displaying/resolving AI recommendations locally.
#[derive(Debug, Clone)]
pub struct PathPrivacyMap {
    enabled: bool,
    usernames: Vec<String>,
}

impl PathPrivacyMap {
    pub fn new(enabled: bool) -> Self {
        let mut usernames = Vec::new();
        if enabled {
            if let Ok(u) = std::env::var("USERNAME") {
                let trimmed = u.trim();
                if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("Public") {
                    usernames.push(trimmed.to_string());
                }
            }
            if let Some(home) = dirs::home_dir()
                && let Some(name) = home.file_name().and_then(|s| s.to_str())
                && !name.is_empty()
                && !usernames.iter().any(|u| u.eq_ignore_ascii_case(name))
            {
                usernames.push(name.to_string());
            }
        }
        Self { enabled, usernames }
    }

    pub fn with_username_for_test(enabled: bool, username: &str) -> Self {
        Self {
            enabled,
            usernames: if enabled && !username.is_empty() {
                vec![username.to_string()]
            } else {
                Vec::new()
            },
        }
    }

    pub fn primary_username(&self) -> Option<&str> {
        self.usernames.first().map(String::as_str)
    }

    pub fn redact(&self, text: &str) -> String {
        if !self.enabled || self.usernames.is_empty() {
            return text.to_string();
        }
        let mut out = text.to_string();
        for user in &self.usernames {
            out = replace_users_segment_ci(&out, user, "<USER>");
        }
        out
    }

    pub fn restore(&self, text: &str) -> String {
        if !self.enabled {
            return text.to_string();
        }
        let Some(primary) = self.primary_username() else {
            return text.to_string();
        };
        replace_users_segment_ci(text, "<USER>", primary)
    }
}

fn replace_users_segment_ci(input: &str, needle_user: &str, replacement_user: &str) -> String {
    if needle_user.is_empty() {
        return input.to_string();
    }
    let lower = input.to_ascii_lowercase();
    let target_bs = format!("\\users\\{}", needle_user.to_ascii_lowercase());
    let target_fs = format!("/users/{}", needle_user.to_ascii_lowercase());
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < input.len() {
        let matched = if lower[i..].starts_with(&target_bs) {
            Some(('\\', target_bs.len()))
        } else if lower[i..].starts_with(&target_fs) {
            Some(('/', target_fs.len()))
        } else {
            None
        };

        if let Some((sep, mlen)) = matched {
            let after = i + mlen;
            let boundary_ok = after >= bytes.len()
                || matches!(
                    bytes[after],
                    b'\\' | b'/' | b' ' | b'"' | b'\'' | b',' | b')' | b'\n' | b'\r'
                );
            if boundary_ok {
                let users_slice = &input[i + 1..i + 6];
                out.push(sep);
                out.push_str(users_slice);
                out.push(sep);
                out.push_str(replacement_user);
                i = after;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_provider_is_instant_free_and_catalog_has_20_plus_models() {
        let s = AiSettings::default();
        assert_eq!(s.provider, AiProvider::InstantFree);
        assert!(s.is_ready_without_key_prompt());
        assert!(QUICK_MODEL_CATALOG.len() >= 20);
    }

    #[test]
    fn privacy_map_redacts_and_restores_windows_usernames() {
        let map = PathPrivacyMap::with_username_for_test(true, "Yaser");
        let orig = r"C:\Users\yaser\AppData\Local\Temp\big.tmp";
        let redacted = map.redact(orig);
        assert_eq!(redacted, r"C:\Users\<USER>\AppData\Local\Temp\big.tmp");
        assert_eq!(
            map.restore(&redacted),
            r"C:\Users\Yaser\AppData\Local\Temp\big.tmp"
        );
    }

    #[test]
    fn ai_settings_switch_provider_remembers_models() {
        let mut s = AiSettings::default();
        s.select_quick_choice(AiProvider::OpenRouter, "google/gemma-3-27b-it:free");
        assert_eq!(s.provider, AiProvider::OpenRouter);
        assert_eq!(s.active_model(), "google/gemma-3-27b-it:free");

        s.switch_provider(AiProvider::Gemini);
        assert_eq!(s.provider, AiProvider::Gemini);
        assert_eq!(s.active_model(), "gemini-2.5-flash");

        s.switch_provider(AiProvider::OpenRouter);
        assert_eq!(s.active_model(), "google/gemma-3-27b-it:free");
    }

    #[test]
    fn ai_language_resolution_and_mismatch_detection() {
        // User types Arabic even when UI is English -> Arabic
        assert_eq!(
            AiLanguage::resolve_for_chat(AiLanguage::En, "وش أقدر أحذف بأمان من C:\\Steam؟"),
            AiLanguage::Ar
        );
        // User pastes a Windows path while UI is Arabic -> Arabic
        assert_eq!(
            AiLanguage::resolve_for_chat(AiLanguage::Ar, r"C:\Program Files (x86)\Steam\millennium"),
            AiLanguage::Ar
        );
        // User writes an English sentence while UI is Arabic -> English
        assert_eq!(
            AiLanguage::resolve_for_chat(
                AiLanguage::Ar,
                "What files can I safely delete from this folder?"
            ),
            AiLanguage::En
        );

        // Valid Arabic reply with English paths/verdict passes
        let good_ar = "SAFE\n- مجلد C:\\Program Files (x86)\\Steam\\crashes يحتوي على تقارير أعطال قديمة.\n- حذفه آمن تماماً ولا يؤثر على الألعاب.";
        assert!(AiLanguage::reply_matches_language(good_ar, AiLanguage::Ar));

        // English reply when Arabic was requested -> detected as mismatch!
        let bad_en_for_ar = "SAFE\n- This folder contains old crash dumps from Steam.\n- Deleting it is completely safe and will free up space.";
        assert!(!AiLanguage::reply_matches_language(
            bad_en_for_ar,
            AiLanguage::Ar
        ));

        // Chinese hallucination when Arabic or English was requested -> detected as mismatch!
        let bad_zh = "这个文件夹包含旧的崩溃转储文件，可以安全删除以释放磁盘空间。";
        assert!(!AiLanguage::reply_matches_language(bad_zh, AiLanguage::Ar));
        assert!(!AiLanguage::reply_matches_language(bad_zh, AiLanguage::En));
        assert!(AiLanguage::reply_matches_language(bad_zh, AiLanguage::Zh));

        // English reply when Turkish was requested -> detected as mismatch!
        assert!(!AiLanguage::reply_matches_language(
            "This folder contains unused cache files that you can safely delete without any impact on your system.",
            AiLanguage::Tr
        ));
        assert!(AiLanguage::reply_matches_language(
            "Bu klasör eski önbellek dosyalarını içerir ve sisteminize etkisi olmadan güvenle silebilirsiniz.",
            AiLanguage::Tr
        ));
    }
}
