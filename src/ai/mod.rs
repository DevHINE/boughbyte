pub mod analyzer;
pub mod client;

use crate::model::NodeId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// Supported external free AI providers + local Ollama/LM Studio + custom OpenAI-compatible APIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AiProvider {
    #[default]
    OpenRouter,
    Gemini,
    Groq,
    Pollinations,
    OllamaLocal,
    Custom,
}

impl AiProvider {
    pub const ALL: [AiProvider; 6] = [
        AiProvider::OpenRouter,
        AiProvider::Gemini,
        AiProvider::Groq,
        AiProvider::Pollinations,
        AiProvider::OllamaLocal,
        AiProvider::Custom,
    ];

    pub fn id(self) -> &'static str {
        match self {
            AiProvider::OpenRouter => "openrouter",
            AiProvider::Gemini => "gemini",
            AiProvider::Groq => "groq",
            AiProvider::Pollinations => "pollinations",
            AiProvider::OllamaLocal => "ollama",
            AiProvider::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AiProvider::OpenRouter => "OpenRouter (Free)",
            AiProvider::Gemini => "Google Gemini (Free)",
            AiProvider::Groq => "Groq (Free & Fast)",
            AiProvider::Pollinations => "Pollinations.AI",
            AiProvider::OllamaLocal => "Local AI (Ollama / LM Studio)",
            AiProvider::Custom => "Custom OpenAI API",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            AiProvider::OpenRouter => "OpenRouter",
            AiProvider::Gemini => "Gemini",
            AiProvider::Groq => "Groq",
            AiProvider::Pollinations => "Pollinations",
            AiProvider::OllamaLocal => "Local AI",
            AiProvider::Custom => "Custom AI",
        }
    }

    pub fn tagline(self) -> &'static str {
        match self {
            AiProvider::OpenRouter => "Dozens of :free models + auto-router, no credit card",
            AiProvider::Gemini => "Google AI Studio free tier, huge context, no credit card",
            AiProvider::Groq => "Ultra-fast LPU inference free tier, no credit card",
            AiProvider::Pollinations => "Community multi-model OpenAI-compatible gateway",
            AiProvider::OllamaLocal => "100% offline & private on your PC, no API key needed",
            AiProvider::Custom => "Any OpenAI-compatible URL (Mistral, DeepSeek, Together...)",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            AiProvider::OpenRouter => "https://openrouter.ai/api/v1",
            AiProvider::Gemini => "https://generativelanguage.googleapis.com/v1beta/openai",
            AiProvider::Groq => "https://api.groq.com/openai/v1",
            AiProvider::Pollinations => "https://gen.pollinations.ai/v1",
            AiProvider::OllamaLocal => "http://localhost:11434/v1",
            AiProvider::Custom => "https://api.openai.com/v1",
        }
    }

    pub fn free_key_url(self) -> Option<&'static str> {
        match self {
            AiProvider::OpenRouter => Some("https://openrouter.ai/keys"),
            AiProvider::Gemini => Some("https://aistudio.google.com/apikey"),
            AiProvider::Groq => Some("https://console.groq.com/keys"),
            AiProvider::Pollinations => Some("https://enter.pollinations.ai"),
            AiProvider::OllamaLocal => Some("https://ollama.com/download"),
            AiProvider::Custom => None,
        }
    }

    pub fn free_key_button_label(self) -> &'static str {
        match self {
            AiProvider::OllamaLocal => "Get Ollama (Free)",
            _ => "Get Free API Key",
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
            AiProvider::OpenRouter => "openrouter/free",
            AiProvider::Gemini => "gemini-2.5-flash",
            AiProvider::Groq => "openai/gpt-oss-120b",
            AiProvider::Pollinations => "openai",
            AiProvider::OllamaLocal => "llama3.2",
            AiProvider::Custom => "gpt-4o-mini",
        }
    }

    pub fn preset_models(self) -> &'static [(&'static str, &'static str)] {
        match self {
            AiProvider::OpenRouter => &[
                ("openrouter/free", "Auto Free Router (Recommended)"),
                (
                    "meta-llama/llama-3.3-70b-instruct:free",
                    "Llama 3.3 70B Instruct (Free)",
                ),
                ("google/gemma-3-27b-it:free", "Gemma 3 27B (Free)"),
                ("qwen/qwen3-coder:free", "Qwen3 Coder (Free)"),
                ("deepseek/deepseek-r1-0528:free", "DeepSeek R1 (Free)"),
                (
                    "mistralai/mistral-small-3.1-24b-instruct:free",
                    "Mistral Small 3.1 (Free)",
                ),
            ],
            AiProvider::Gemini => &[
                ("gemini-2.5-flash", "Gemini 2.5 Flash (Recommended)"),
                ("gemini-2.5-flash-lite", "Gemini 2.5 Flash-Lite (Fastest)"),
                ("gemma-3-27b-it", "Gemma 3 27B (Open Weight)"),
            ],
            AiProvider::Groq => &[
                ("openai/gpt-oss-120b", "GPT-OSS 120B (Recommended)"),
                ("openai/gpt-oss-20b", "GPT-OSS 20B (Ultra Fast)"),
                ("qwen/qwen3-32b", "Qwen3 32B (Great Multilingual)"),
            ],
            AiProvider::Pollinations => &[
                ("openai", "OpenAI Auto (Pollinations)"),
                ("gemini-fast", "Gemini Fast (Pollinations)"),
                ("mistral", "Mistral (Pollinations)"),
                ("deepseek", "DeepSeek (Pollinations)"),
            ],
            AiProvider::OllamaLocal => &[
                ("llama3.2", "Llama 3.2 (Local)"),
                ("qwen2.5:7b", "Qwen 2.5 7B (Local)"),
                ("gemma3:12b", "Gemma 3 12B (Local)"),
                ("deepseek-r1:8b", "DeepSeek R1 8B (Local)"),
            ],
            AiProvider::Custom => &[("gpt-4o-mini", "Custom Model ID")],
        }
    }
}

/// Preferred response language for AI explanations and chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AiLanguage {
    #[default]
    Arabic,
    English,
    Auto,
}

impl AiLanguage {
    pub const ALL: [AiLanguage; 3] = [AiLanguage::Arabic, AiLanguage::English, AiLanguage::Auto];

    pub fn label(self) -> &'static str {
        match self {
            AiLanguage::Arabic => "العربية",
            AiLanguage::English => "English",
            AiLanguage::Auto => "Auto",
        }
    }

    pub fn prompt_instruction(self) -> &'static str {
        match self {
            AiLanguage::Arabic => {
                "Respond clearly in natural Arabic (العربية), keeping exact Windows file paths, folder names, extensions, and driver names in their original Latin form."
            }
            AiLanguage::English => "Respond clearly and concisely in English.",
            AiLanguage::Auto => {
                "Match the user's language (Arabic or English). Default to clear English if unspecified, keeping exact file paths unchanged."
            }
        }
    }
}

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
    /// Custom base URL used for `AiProvider::OllamaLocal` or `AiProvider::Custom`.
    pub custom_base_url: String,
    /// Local Ollama/LM Studio base URL override.
    pub local_base_url: String,
    /// Preferred AI response language.
    pub language: AiLanguage,
    /// Replace `C:\Users\<username>` with `C:\Users\<USER>` before sending to cloud models.
    pub anonymize_username: bool,
    /// Threshold in days to flag large unused/dormant items.
    pub unused_days_threshold: u32,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            provider: AiProvider::OpenRouter,
            model: AiProvider::OpenRouter.default_model().to_string(),
            api_keys: HashMap::new(),
            provider_models: HashMap::new(),
            custom_base_url: AiProvider::Custom.default_base_url().to_string(),
            local_base_url: AiProvider::OllamaLocal.default_base_url().to_string(),
            language: AiLanguage::Arabic,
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

    pub fn switch_provider(&mut self, next: AiProvider) {
        if self.provider == next {
            return;
        }
        // Save current model for old provider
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

    pub fn is_configured_for_cloud(&self) -> bool {
        if !self.provider.requires_api_key() {
            return true;
        }
        !self.active_api_key().trim().is_empty()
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
            FindingCategory::AppDataLeftover => "App Leftovers",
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
    pub action_hint: String,
    pub source: FindingSource,
    pub selected_for_clean: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SmartAuditReport {
    pub findings: Vec<AuditFinding>,
    pub ai_summary: Option<String>,
    pub ai_model_used: Option<String>,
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
                // Preserve original casing of `Users`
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
    fn privacy_map_redacts_and_restores_windows_usernames() {
        let map = PathPrivacyMap::with_username_for_test(true, "Yaser");
        let orig = r"C:\Users\yaser\AppData\Local\Temp\big.tmp";
        let redacted = map.redact(orig);
        assert_eq!(redacted, r"C:\Users\<USER>\AppData\Local\Temp\big.tmp");
        assert_eq!(
            map.restore(&redacted),
            r"C:\Users\Yaser\AppData\Local\Temp\big.tmp"
        );

        let disabled = PathPrivacyMap::with_username_for_test(false, "Yaser");
        assert_eq!(disabled.redact(orig), orig);
    }

    #[test]
    fn ai_settings_switch_provider_remembers_models() {
        let mut s = AiSettings::default();
        assert_eq!(s.provider, AiProvider::OpenRouter);
        assert_eq!(s.active_model(), "openrouter/free");

        s.model = "google/gemma-3-27b-it:free".to_string();
        s.switch_provider(AiProvider::Gemini);
        assert_eq!(s.provider, AiProvider::Gemini);
        assert_eq!(s.active_model(), "gemini-2.5-flash");

        s.switch_provider(AiProvider::OpenRouter);
        assert_eq!(s.active_model(), "google/gemma-3-27b-it:free");
    }
}
