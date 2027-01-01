use crate::ai::analyzer::{ItemInspectContext, apply_safety_guardrail, format_item_prompt_context};
use crate::ai::{
    AiProvider, AiSettings, AuditFinding, ChatMessage, ChatRole, FindingCategory, FindingSource,
    PathPrivacyMap, SafetyLevel,
};
use crate::model::ScanTree;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const REQUEST_TIMEOUT_SECS: u64 = 75;
const MODELS_TIMEOUT_SECS: u64 = 15;

#[derive(Debug, Clone)]
pub struct AiAuditResult {
    pub summary: String,
    pub findings: Vec<AuditFinding>,
    pub model_used: String,
}

#[derive(Debug, Clone)]
pub struct AiInspectResult {
    pub answer: String,
    pub model_used: String,
}

#[derive(Debug, Clone)]
pub struct AiChatResult {
    pub reply: String,
    pub model_used: String,
}

#[derive(Debug, Clone)]
pub struct ConnectionTestResult {
    pub model_used: String,
    pub latency_ms: u64,
    pub reply_preview: String,
}

fn build_agent(timeout_secs: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(timeout_secs))
        .timeout_write(Duration::from_secs(15))
        .user_agent("BoughByte/0.4.0 (Windows Disk Analyzer)")
        .build()
}

fn chat_completions_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/chat/completions")
    }
}

fn models_list_url(provider: AiProvider, base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if provider == AiProvider::OpenRouter {
        return "https://openrouter.ai/api/v1/models".to_string();
    }
    if trimmed.ends_with("/chat/completions") {
        format!("{}/models", trimmed.trim_end_matches("/chat/completions"))
    } else {
        format!("{trimmed}/models")
    }
}

fn call_openai_compatible_chat(
    settings: &AiSettings,
    messages: &[Value],
    max_tokens: u32,
    temperature: f32,
) -> Result<(String, String), String> {
    let api_key = settings.active_api_key().trim();
    if settings.provider.requires_api_key() && api_key.is_empty() {
        return Err(format!(
            "API key required for {}. Open AI Settings and click \"{}\" to get one for free.",
            settings.provider.label(),
            settings.provider.free_key_button_label()
        ));
    }

    let base_url = settings.active_base_url();
    let url = chat_completions_url(&base_url);
    let model = settings.active_model();

    let payload = json!({
        "model": model,
        "messages": messages,
        "temperature": temperature,
        "max_tokens": max_tokens,
    });

    let agent = build_agent(REQUEST_TIMEOUT_SECS);
    let mut req = agent
        .post(&url)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json");

    if !api_key.is_empty() {
        req = req.set("Authorization", &format!("Bearer {api_key}"));
    }
    if settings.provider == AiProvider::OpenRouter {
        req = req
            .set("HTTP-Referer", "https://github.com/DevHINE/boughbyte")
            .set("X-Title", "BoughByte Disk Analyzer");
    }

    let resp = match req.send_json(payload) {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => {
            let body = r.into_string().unwrap_or_default();
            let detail = extract_api_error(&body).unwrap_or_else(|| {
                let s = body.trim();
                if s.len() > 260 {
                    format!("{}...", &s[..260])
                } else {
                    s.to_string()
                }
            });
            return Err(format_http_error(code, settings.provider, &detail));
        }
        Err(ureq::Error::Transport(t)) => {
            return Err(format!(
                "Network error contacting {}: {t}",
                settings.provider.short_label()
            ));
        }
    };

    let body: Value = resp.into_json().map_err(|e| {
        format!(
            "Invalid JSON response from {}: {e}",
            settings.provider.short_label()
        )
    })?;

    let actual_model = body
        .get("model")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| model.clone());

    let content = extract_assistant_text(&body).ok_or_else(|| {
        format!(
            "{} returned an empty response. Try another model or retry.",
            settings.provider.short_label()
        )
    })?;

    Ok((content, actual_model))
}

fn extract_assistant_text(body: &Value) -> Option<String> {
    let msg = body.get("choices")?.get(0)?.get("message")?;
    if let Some(s) = msg.get("content").and_then(|v| v.as_str()) {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    // Some providers return array content parts
    if let Some(arr) = msg.get("content").and_then(|v| v.as_array()) {
        let mut combined = String::new();
        for part in arr {
            if let Some(t) = part.get("text").and_then(|v| v.as_str()) {
                combined.push_str(t);
            }
        }
        let trimmed = combined.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn extract_api_error(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    if let Some(m) = v
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
    {
        return Some(m.to_string());
    }
    if let Some(m) = v.get("error").and_then(|e| e.as_str()) {
        return Some(m.to_string());
    }
    if let Some(m) = v.get("message").and_then(|e| e.as_str()) {
        return Some(m.to_string());
    }
    None
}

fn format_http_error(code: u16, provider: AiProvider, detail: &str) -> String {
    match code {
        401 | 403 => format!(
            "Authentication failed (HTTP {code}) for {}. Check your API key. ({detail})",
            provider.short_label()
        ),
        404 => format!(
            "Model or endpoint not found (HTTP 404) on {}. Click \"Fetch Live Models\" or try `openrouter/free`. ({detail})",
            provider.short_label()
        ),
        429 => format!(
            "Free tier rate limit reached (HTTP 429) on {}. Wait a moment or switch to another free model/provider. ({detail})",
            provider.short_label()
        ),
        _ => format!("{} error (HTTP {code}): {detail}", provider.short_label()),
    }
}

/// Fetches live available models from the selected provider (for OpenRouter, filters & prioritizes
/// `:free` models and works even without an API key!).
pub fn fetch_provider_models(settings: &AiSettings) -> Result<Vec<(String, String)>, String> {
    let base_url = settings.active_base_url();
    let url = models_list_url(settings.provider, &base_url);
    let api_key = settings.active_api_key().trim();

    let agent = build_agent(MODELS_TIMEOUT_SECS);
    let mut req = agent.get(&url).set("Accept", "application/json");
    if !api_key.is_empty() {
        req = req.set("Authorization", &format!("Bearer {api_key}"));
    }

    let resp = match req.call() {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => {
            let body = r.into_string().unwrap_or_default();
            let detail = extract_api_error(&body).unwrap_or(body);
            return Err(format_http_error(code, settings.provider, &detail));
        }
        Err(ureq::Error::Transport(t)) => {
            if settings.provider == AiProvider::OllamaLocal {
                return Err(format!(
                    "Could not reach local AI server at {base_url}. Make sure Ollama or LM Studio is running. ({t})"
                ));
            }
            return Err(format!("Failed to fetch models: {t}"));
        }
    };

    let body: Value = resp
        .into_json()
        .map_err(|e| format!("Invalid JSON from /models: {e}"))?;

    let mut out: Vec<(String, String)> = Vec::new();
    if settings.provider == AiProvider::OpenRouter {
        out.push((
            "openrouter/free".to_string(),
            "Auto Free Router (Recommended)".to_string(),
        ));
    }

    if let Some(arr) = body.get("data").and_then(|v| v.as_array()) {
        for item in arr {
            let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            if settings.provider == AiProvider::OpenRouter {
                let is_free = id.ends_with(":free")
                    || item
                        .get("pricing")
                        .and_then(|p| p.get("prompt"))
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| s == "0" || s == "0.0");
                if !is_free || id == "openrouter/free" {
                    continue;
                }
            }
            let display = item
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| id.to_string());
            out.push((id.to_string(), display));
        }
    }

    if out.is_empty() {
        return Err("No models returned by this endpoint.".to_string());
    }
    out.truncate(45);
    Ok(out)
}

/// Quick connection test to verify API key + model responsiveness.
pub fn test_provider_connection(settings: &AiSettings) -> Result<ConnectionTestResult, String> {
    let start = Instant::now();
    let msgs = vec![
        json!({"role": "system", "content": "Reply with OK and nothing else."}),
        json!({"role": "user", "content": "Ping"}),
    ];
    let (reply, model_used) = call_openai_compatible_chat(settings, &msgs, 32, 0.0)?;
    Ok(ConnectionTestResult {
        model_used,
        latency_ms: start.elapsed().as_millis() as u64,
        reply_preview: reply.chars().take(60).collect(),
    })
}

/// Runs a Deep AI Disk Audit on the full-device dossier, identifying unknown software/driver
/// folders, unused bloat, safe cleanup opportunities, and system warnings in structured JSON.
pub fn run_ai_deep_audit(
    settings: &AiSettings,
    dossier: &str,
    tree: &ScanTree,
    privacy: &PathPrivacyMap,
) -> Result<AiAuditResult, String> {
    let lang_rule = settings.language.prompt_instruction();
    let system_prompt = format!(
        "You are BoughByte AI, an expert Windows 10/11 storage, drivers, and system cleanup analyst.\n\
         Analyze the user's Windows disk snapshot and identify up to 12 high-value findings:\n\
         - Safe items that can be deleted with ZERO negative impact (extracted driver setups, caches, temp files, crash dumps, old installers, rebuildable dev caches, orphaned app folders).\n\
         - Unused/old large folders, games, or archives that haven't been touched in months.\n\
         - Driver packages, GPU/hardware software, and unknown AppData/ProgramData folders — explain clearly WHAT software or hardware owns them!\n\
         - Critical Windows/driver paths that look big (like DriverStore, WinSxS, System32, hiberfil.sys) — mark them `do_not_delete` and advise safe official tools if applicable.\n\n\
         STRICT SAFETY RULE: NEVER mark Windows core OS folders (System32, WinSxS, active DriverStore\\FileRepository, Program Files roots, user profile roots) as `safe`.\n\
         {lang_rule}\n\n\
         Return ONLY a valid JSON object (no extra commentary outside JSON) with this exact schema:\n\
         {{\n\
           \"summary\": \"2-3 sentence executive overview of the drive health and biggest reclaim opportunities\",\n\
           \"findings\": [\n\
             {{\n\
               \"title\": \"Short clear title\",\n\
               \"path\": \"EXACT path copied verbatim from the snapshot\",\n\
               \"category\": \"temp_cache | driver_leftover | unused_old | build_artifact | installer_archive | game_media | appdata_leftover | system_protected | other\",\n\
               \"safety\": \"safe | caution | do_not_delete\",\n\
               \"reason\": \"Clear explanation of what program/driver/system component owns this and why it is safe or risky\",\n\
               \"action_hint\": \"Short practical next step\"\n\
             }}\n\
           ]\n\
         }}"
    );

    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": dossier}),
    ];

    let (raw_text, model_used) = call_openai_compatible_chat(settings, &msgs, 2200, 0.2)?;
    let parsed = parse_ai_audit_response(&raw_text, tree, privacy);
    Ok(AiAuditResult {
        summary: parsed.0,
        findings: parsed.1,
        model_used,
    })
}

/// Identifies a specific user-selected file, folder, or driver (`.sys`, `.inf`, unknown AppData dir, etc.).
pub fn run_ai_inspect_item(
    settings: &AiSettings,
    item: &ItemInspectContext,
    privacy: &PathPrivacyMap,
) -> Result<AiInspectResult, String> {
    let lang_rule = settings.language.prompt_instruction();
    let item_text = format_item_prompt_context(item, privacy);

    let system_prompt = format!(
        "You are BoughByte AI, an expert Windows filesystem, software, and hardware driver specialist.\n\
         A user selected a specific file or folder on their Windows PC and wants to know:\n\
         1. What exactly is it? (Which program, Windows component, game, or hardware driver owns it?)\n\
         2. Can it be safely deleted? Give a clear verdict: SAFE TO DELETE / REVIEW FIRST / DO NOT DELETE.\n\
         3. What happens if it is deleted? (And if there is a safer official way to clean it, mention it briefly.)\n\
         Keep the answer crisp, practical, well-structured, and easy to scan (no markdown tables).\n\
         {lang_rule}"
    );

    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": format!("Analyze this item:\n{item_text}")}),
    ];

    let (raw, model_used) = call_openai_compatible_chat(settings, &msgs, 900, 0.2)?;
    let restored = privacy.restore(&raw);
    Ok(AiInspectResult {
        answer: restored,
        model_used,
    })
}

/// Interactive disk-grounded chat with conversation history.
pub fn run_ai_chat(
    settings: &AiSettings,
    dossier: &str,
    history: &[ChatMessage],
    user_question: &str,
    privacy: &PathPrivacyMap,
) -> Result<AiChatResult, String> {
    let lang_rule = settings.language.prompt_instruction();
    let system_prompt = format!(
        "You are BoughByte AI, an intelligent Windows storage & driver advisor embedded inside BoughByte Disk Analyzer.\n\
         You have the user's real disk snapshot below. Answer specifically using the ACTUAL folders, files, sizes, ages, and drivers shown in the snapshot.\n\
         Be practical, accurate, and safety-first: always warn clearly before deleting anything related to active Windows system files or DriverStore.\n\
         Keep responses well-organized with short bullet points (avoid wide markdown tables).\n\
         {lang_rule}\n\n\
         {dossier}"
    );

    let mut msgs: Vec<Value> = Vec::with_capacity(history.len().min(8) + 2);
    msgs.push(json!({"role": "system", "content": system_prompt}));

    // Keep last 8 turns to stay comfortably within free-tier TPM limits.
    let start = history.len().saturating_sub(8);
    for m in &history[start..] {
        let role = match m.role {
            ChatRole::User => "user",
            ChatRole::Assistant => "assistant",
        };
        msgs.push(json!({"role": role, "content": privacy.redact(&m.content)}));
    }
    msgs.push(json!({"role": "user", "content": privacy.redact(user_question)}));

    let (raw, model_used) = call_openai_compatible_chat(settings, &msgs, 1400, 0.3)?;
    let restored = privacy.restore(&raw);
    Ok(AiChatResult {
        reply: restored,
        model_used,
    })
}

#[derive(Debug, Deserialize)]
struct RawAiAuditPayload {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    findings: Vec<RawAiFinding>,
}

#[derive(Debug, Deserialize)]
struct RawAiFinding {
    #[serde(default)]
    title: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    safety: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    action_hint: String,
}

pub(crate) fn extract_json_object_slice(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    // Strip ```json ... ``` fences if present
    let without_fence = if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest.find('\n').map(|i| &rest[i + 1..]).unwrap_or(rest);
        after_lang
            .rsplit_once("```")
            .map(|(a, _)| a)
            .unwrap_or(after_lang)
    } else {
        trimmed
    };
    let start = without_fence.find('{')?;
    let end = without_fence.rfind('}')?;
    if end >= start {
        Some(&without_fence[start..=end])
    } else {
        None
    }
}

pub(crate) fn parse_ai_audit_response(
    raw_text: &str,
    tree: &ScanTree,
    privacy: &PathPrivacyMap,
) -> (String, Vec<AuditFinding>) {
    let Some(json_slice) = extract_json_object_slice(raw_text) else {
        return (privacy.restore(raw_text.trim()), Vec::new());
    };
    let Ok(payload) = serde_json::from_str::<RawAiAuditPayload>(json_slice) else {
        return (privacy.restore(raw_text.trim()), Vec::new());
    };

    let summary = privacy.restore(payload.summary.trim());
    let now = chrono::Utc::now().timestamp();
    let mut findings = Vec::with_capacity(payload.findings.len());

    for (idx, item) in payload.findings.into_iter().enumerate() {
        let restored_path_str = privacy.restore(item.path.trim());
        if restored_path_str.is_empty() {
            continue;
        }
        let path = PathBuf::from(&restored_path_str);
        let node_id = tree.find_by_path(&path);

        let (allocated, size, file_count, days_unused) = if let Some(nid) = node_id
            && let Some(node) = tree.get(nid)
        {
            (
                node.allocated,
                node.size,
                node.file_count,
                crate::ai::analyzer::days_since(now, node.modified),
            )
        } else {
            (0, 0, 0, None)
        };

        let safety = match item.safety.trim().to_ascii_lowercase().as_str() {
            "safe" => SafetyLevel::Safe,
            "do_not_delete" | "protected" | "danger" | "unsafe" => SafetyLevel::DoNotDelete,
            _ => SafetyLevel::Caution,
        };

        let category = match item.category.trim().to_ascii_lowercase().as_str() {
            "temp_cache" | "temp" | "cache" => FindingCategory::TempCache,
            "driver_leftover" | "driver" | "drivers" => FindingCategory::DriverLeftover,
            "unused_old" | "unused" | "old" => FindingCategory::UnusedOld,
            "build_artifact" | "dev" | "build" => FindingCategory::BuildArtifact,
            "installer_archive" | "installer" | "archive" => FindingCategory::InstallerArchive,
            "game_media" | "game" | "media" => FindingCategory::GameMedia,
            "appdata_leftover" | "appdata" => FindingCategory::AppDataLeftover,
            "system_protected" | "system" => FindingCategory::SystemProtected,
            _ => FindingCategory::Other,
        };

        let title = if item.title.trim().is_empty() {
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("AI Finding")
                .to_string()
        } else {
            privacy.restore(item.title.trim())
        };

        let mut finding = AuditFinding {
            id: format!("ai_{idx}"),
            title,
            path,
            node_id,
            allocated,
            size,
            file_count,
            days_unused,
            category,
            safety,
            reason: privacy.restore(item.reason.trim()),
            action_hint: privacy.restore(item.action_hint.trim()),
            source: FindingSource::AiModel,
            selected_for_clean: safety == SafetyLevel::Safe && node_id.is_some(),
        };
        // CRITICAL: Always enforce local OS protection guardrail over AI output!
        apply_safety_guardrail(&mut finding);
        findings.push(finding);
    }

    (summary, findings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FILE_ATTR_DIRECTORY, FsNode, ScanStats};

    #[test]
    fn parse_ai_audit_handles_markdown_fences_privacy_and_guardrail() {
        let mut tree = ScanTree::new(PathBuf::from(r"C:\"), ScanStats::default());
        let users = tree.add_node(
            0,
            FsNode {
                id: 0,
                parent: None,
                name: "Users".into(),
                is_dir: true,
                size: 0,
                allocated: 0,
                file_count: 0,
                folder_count: 0,
                modified: 0,
                attributes: FILE_ATTR_DIRECTORY,
                is_reparse: false,
                is_cloud_offline: false,
                is_compressed: false,
                children: Vec::new(),
            },
        );
        let yaser = tree.add_node(
            users,
            FsNode {
                id: 0,
                parent: None,
                name: "Yaser".into(),
                is_dir: true,
                size: 0,
                allocated: 0,
                file_count: 0,
                folder_count: 0,
                modified: 0,
                attributes: FILE_ATTR_DIRECTORY,
                is_reparse: false,
                is_cloud_offline: false,
                is_compressed: false,
                children: Vec::new(),
            },
        );
        let old_dir = tree.add_node(
            yaser,
            FsNode {
                id: 0,
                parent: None,
                name: "OldInstallerCache".into(),
                is_dir: true,
                size: 500_000_000,
                allocated: 500_000_000,
                file_count: 42,
                folder_count: 2,
                modified: 1_600_000_000,
                attributes: FILE_ATTR_DIRECTORY,
                is_reparse: false,
                is_cloud_offline: false,
                is_compressed: false,
                children: Vec::new(),
            },
        );

        let raw = r#"```json
{
  "summary": "Your C:\\Users\\<USER> drive has old caches.",
  "findings": [
    {
      "title": "Old Installer Cache",
      "path": "C:\\Users\\<USER>\\OldInstallerCache",
      "category": "installer_archive",
      "safety": "safe",
      "reason": "Leftover unpacked installer files.",
      "action_hint": "Safe to recycle"
    },
    {
      "title": "Fake Safe System32",
      "path": "C:\\Windows\\System32",
      "category": "driver_leftover",
      "safety": "safe",
      "reason": "Hallucinated safe OS folder",
      "action_hint": "Delete"
    }
  ]
}
```"#;

        let privacy = PathPrivacyMap::with_username_for_test(true, "Yaser");
        let (summary, findings) = parse_ai_audit_response(raw, &tree, &privacy);
        assert!(summary.contains(r"C:\Users\Yaser"));
        assert_eq!(findings.len(), 2);

        assert_eq!(findings[0].node_id, Some(old_dir));
        assert_eq!(findings[0].allocated, 500_000_000);
        assert_eq!(findings[0].safety, SafetyLevel::Safe);
        assert!(findings[0].selected_for_clean);

        // Guardrail MUST downgrade System32 from "safe" -> DoNotDelete
        assert_eq!(findings[1].safety, SafetyLevel::DoNotDelete);
        assert!(!findings[1].selected_for_clean);
    }
}
