pub mod analyzer;
pub mod client;

use crate::model::NodeId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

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
}
