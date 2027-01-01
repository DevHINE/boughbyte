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
/// Pollinations Classic free API enforces a 16,000-char total cap across all messages.
/// Keeping our payload strictly <= 13,600 chars leaves generous headroom for JSON envelope overhead.
const INSTANT_FREE_MAX_TOTAL_CHARS: usize = 13_600;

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
        .user_agent("BoughByte/0.5.0 (Windows Disk Analyzer)")
        .build()
}

fn chat_completions_url(provider: AiProvider, base_url: &str) -> String {
    if provider == AiProvider::InstantFree {
        return "https://text.pollinations.ai/openai".to_string();
    }
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/chat/completions")
    }
}

fn models_list_url(provider: AiProvider, base_url: &str) -> String {
    if provider == AiProvider::OpenRouter {
        return "https://openrouter.ai/api/v1/models".to_string();
    }
    if provider == AiProvider::InstantFree {
        return "https://text.pollinations.ai/models".to_string();
    }
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        format!("{}/models", trimmed.trim_end_matches("/chat/completions"))
    } else {
        format!("{trimmed}/models")
    }
}

fn fit_messages_to_budget(messages: &[Value], max_total_chars: usize) -> Vec<Value> {
    let mut out: Vec<Value> = messages.to_vec();
    let total_chars = |msgs: &[Value]| -> usize {
        msgs.iter()
            .filter_map(|m| m.get("content").and_then(|c| c.as_str()))
            .map(|s| s.chars().count() + 24)
            .sum()
    };

    // 1. Drop oldest intermediate chat history turns first (keeping system [0] and latest user [last])
    while out.len() > 2 && total_chars(&out) > max_total_chars {
        out.remove(1);
    }

    // 2. If still over budget, trim the largest message content cleanly on newline boundaries
    let mut cur_total = total_chars(&out);
    if cur_total > max_total_chars && !out.is_empty() {
        let excess = cur_total - max_total_chars;
        if let Some((idx, len)) = out
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                m.get("content")
                    .and_then(|c| c.as_str())
                    .map(|s| (i, s.chars().count()))
            })
            .max_by_key(|&(_, len)| len)
        {
            let target_len = len.saturating_sub(excess + 64).max(1200);
            if let Some(s) = out[idx].get("content").and_then(|c| c.as_str()) {
                let trimmed = crate::ai::analyzer::truncate_multiline_budget(s, target_len);
                if let Some(obj) = out[idx].as_object_mut() {
                    obj.insert("content".to_string(), Value::String(trimmed));
                }
            }
        }
        cur_total = total_chars(&out);
        // Final hard clamp if multiple messages were huge
        if cur_total > max_total_chars {
            let per_msg = (max_total_chars / out.len().max(1)).max(800);
            for m in &mut out {
                if let Some(s) = m.get("content").and_then(|c| c.as_str())
                    && s.chars().count() > per_msg
                {
                    let trimmed = crate::ai::analyzer::truncate_multiline_budget(s, per_msg);
                    if let Some(obj) = m.as_object_mut() {
                        obj.insert("content".to_string(), Value::String(trimmed));
                    }
                }
            }
        }
    }

    out
}

fn call_chat_single(
    provider: AiProvider,
    base_url: &str,
    api_key: &str,
    model: &str,
    messages: &[Value],
    max_tokens: u32,
    temperature: f32,
) -> Result<(String, String), (u16, String)> {
    let url = chat_completions_url(provider, base_url);
    let fitted_messages = if provider == AiProvider::InstantFree {
        fit_messages_to_budget(messages, INSTANT_FREE_MAX_TOTAL_CHARS)
    } else {
        messages.to_vec()
    };
    let payload = json!({
        "model": model,
        "messages": fitted_messages,
        "temperature": temperature,
        "max_tokens": max_tokens,
    });

    let agent = build_agent(REQUEST_TIMEOUT_SECS);
    let mut req = agent
        .post(&url)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json");

    if !api_key.is_empty() && provider != AiProvider::InstantFree {
        req = req.set("Authorization", &format!("Bearer {api_key}"));
    }
    if provider == AiProvider::OpenRouter {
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
                if s.len() > 240 {
                    format!("{}...", &s[..240])
                } else {
                    s.to_string()
                }
            });
            return Err((code, format_http_error(code, provider, &detail)));
        }
        Err(ureq::Error::Transport(t)) => {
            return Err((
                0,
                format!("Network error contacting {}: {t}", provider.short_label()),
            ));
        }
    };

    let body: Value = resp.into_json().map_err(|e| {
        (
            0,
            format!("Invalid JSON response from {}: {e}", provider.short_label()),
        )
    })?;

    let actual_model = body
        .get("model")
        .and_then(|v| v.as_str())
        .map(prettify_model_name)
        .unwrap_or_else(|| model.to_string());

    let content = extract_assistant_text(&body).ok_or_else(|| {
        (
            0,
            format!(
                "{} returned an empty response. Try another model or retry.",
                provider.short_label()
            ),
        )
    })?;

    Ok((content, actual_model))
}

fn prettify_model_name(raw: &str) -> String {
    if raw.contains("nemotron-lightning-3p5") {
        "Nemotron 3.5 30B (Free)".to_string()
    } else if let Some(tail) = raw.rsplit('/').next() {
        tail.to_string()
    } else {
        raw.to_string()
    }
}

/// Calls the configured AI provider with **automatic smart fallback**:
/// - If an OpenRouter `:free` model is temporarily unavailable (404/429/402), automatically
///   falls back to `openrouter/free`.
/// - If a cloud provider has no API key yet, automatically uses Instant Free AI (zero setup!).
fn call_openai_compatible_chat(
    settings: &AiSettings,
    messages: &[Value],
    max_tokens: u32,
    temperature: f32,
) -> Result<(String, String), String> {
    let api_key = settings.active_api_key().trim();

    // Seamless zero-friction experience: if the user picked a key-based provider without entering
    // a key yet, transparently run on Instant Free AI so it still works immediately!
    if settings.provider.requires_api_key() && api_key.is_empty() {
        return call_chat_single(
            AiProvider::InstantFree,
            AiProvider::InstantFree.default_base_url(),
            "",
            AiProvider::InstantFree.default_model(),
            messages,
            max_tokens,
            temperature,
        )
        .map_err(|(_, msg)| msg);
    }

    let base_url = settings.active_base_url();
    let model = settings.active_model();

    match call_chat_single(
        settings.provider,
        &base_url,
        api_key,
        &model,
        messages,
        max_tokens,
        temperature,
    ) {
        Ok(res) => Ok(res),
        Err((code, err_msg)) => {
            // Auto-retry once with ultra-compact prompt if ANY provider ever returns HTTP 413
            if code == 413 {
                let compact_msgs = fit_messages_to_budget(messages, 9_500);
                if let Ok(retried) = call_chat_single(
                    settings.provider,
                    &base_url,
                    api_key,
                    &model,
                    &compact_msgs,
                    max_tokens,
                    temperature,
                ) {
                    return Ok(retried);
                }
            }
            // Auto-fallback on OpenRouter if a specific `:free` model rotated or rate-limited
            if settings.provider == AiProvider::OpenRouter
                && model != "openrouter/free"
                && matches!(code, 402 | 404 | 429 | 502 | 503)
                && let Ok(fallback) = call_chat_single(
                    AiProvider::OpenRouter,
                    &base_url,
                    api_key,
                    "openrouter/free",
                    messages,
                    max_tokens,
                    temperature,
                )
            {
                return Ok(fallback);
            }
            // Auto-fallback to Instant Free AI on temporary free-tier quota limit
            if settings.provider != AiProvider::InstantFree
                && settings.provider != AiProvider::OllamaLocal
                && matches!(code, 402 | 429)
                && let Ok(fallback) = call_chat_single(
                    AiProvider::InstantFree,
                    AiProvider::InstantFree.default_base_url(),
                    "",
                    AiProvider::InstantFree.default_model(),
                    messages,
                    max_tokens,
                    temperature,
                )
            {
                return Ok(fallback);
            }
            Err(err_msg)
        }
    }
}

fn extract_assistant_text(body: &Value) -> Option<String> {
    let msg = body.get("choices")?.get(0)?.get("message")?;
    if let Some(s) = msg.get("content").and_then(|v| v.as_str()) {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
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
            "Authentication failed (HTTP {code}) for {}. Check your API key or switch to Instant Free AI. ({detail})",
            provider.short_label()
        ),
        404 => format!(
            "Model not found (HTTP 404) on {}. Try Refresh Models or Instant Free AI. ({detail})",
            provider.short_label()
        ),
        429 => format!(
            "Rate limit reached (HTTP 429) on {}. Wait a moment or pick another free model. ({detail})",
            provider.short_label()
        ),
        _ => format!("{} error (HTTP {code}): {detail}", provider.short_label()),
    }
}

/// Fetches live available models from the selected provider.
pub fn fetch_provider_models(settings: &AiSettings) -> Result<Vec<(String, String)>, String> {
    if settings.provider == AiProvider::InstantFree {
        return Ok(vec![(
            "openai".to_string(),
            "Instant Free AI — Nemotron 3.5 30B (No Key)".to_string(),
        )]);
    }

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
                    "Could not reach local AI at {base_url}. Make sure Ollama or LM Studio is running. ({t})"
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

/// Quick connection test to verify responsiveness.
pub fn test_provider_connection(settings: &AiSettings) -> Result<ConnectionTestResult, String> {
    let start = Instant::now();
    let msgs = vec![
        json!({"role": "system", "content": "Reply with OK."}),
        json!({"role": "user", "content": "Ping"}),
    ];
    let (reply, model_used) = call_openai_compatible_chat(settings, &msgs, 32, 0.0)?;
    Ok(ConnectionTestResult {
        model_used,
        latency_ms: start.elapsed().as_millis() as u64,
        reply_preview: reply.chars().take(60).collect(),
    })
}

/// Runs a Deep Dependency-Aware AI Disk Audit over the full-device dossier!
pub fn run_ai_deep_audit(
    settings: &AiSettings,
    dossier: &str,
    tree: &ScanTree,
    privacy: &PathPrivacyMap,
    language_instruction: &str,
) -> Result<AiAuditResult, String> {
    let system_prompt = format!(
        "You are BoughByte AI, a senior Windows 10/11 storage, software-dependency, gaming, and hardware driver specialist.\n\
         Analyze the user's Windows disk & Registry snapshot deeply and identify up to 14 high-value findings:\n\
         1. SAFE items with ZERO impact (driver installer caches, temp/shader caches, crash dumps, old installers, rebuildable dev caches, browser/app caches).\n\
         2. UNINSTALLED APP LEFTOVERS: Heavy AppData/ProgramData folders marked [NOT-in-registry] that belong to apps/games no longer installed.\n\
         3. UNUSED GAMES & HEAVY DORMANT APPS: Games or large folders untouched for months — explicitly note if they are linked to launchers (Steam/Epic/Riot), anti-cheat (Vanguard), or Saved Games / AppData saves so the user uninstalls cleanly!\n\
         4. DEPENDENCY & LINKED-FILE WARNINGS: If a folder is linked to another installed app, game, or driver, list those dependencies in `related_paths` and explain the exact `impact`.\n\
         5. DRIVERS & SYSTEM CORE: Identify GPU/hardware drivers, unknown AppData/ProgramData directories, AI model weights, WSL/Docker disks, and mark Windows OS core / active DriverStore as `do_not_delete`.\n\n\
         STRICT SAFETY RULE: NEVER mark System32, WinSxS, active DriverStore\\FileRepository, Program Files roots, or user profile roots as `safe`.\n\
         {language_instruction}\n\n\
         Return ONLY valid JSON matching this schema:\n\
         {{\n\
           \"summary\": \"2-3 sentence executive summary of space usage, biggest safe wins, and unused games/apps\",\n\
           \"findings\": [\n\
             {{\n\
               \"title\": \"Short clear title\",\n\
               \"path\": \"EXACT path copied verbatim from the snapshot\",\n\
               \"category\": \"temp_cache | driver_leftover | unused_old | build_artifact | installer_archive | game_media | appdata_leftover | orphan_leftover | ai_weights_vm | system_protected | other\",\n\
               \"safety\": \"safe | caution | do_not_delete\",\n\
               \"app_status\": \"Short tag like: Safe Cache, Unused Game, Uninstalled Leftover, Driver Leftover, Linked Component, Protected OS\",\n\
               \"reason\": \"What program, game, or driver owns this and why it matters\",\n\
               \"impact\": \"1 short sentence: exact consequence if deleted\",\n\
               \"related_paths\": [\"Optional linked folder/app name if connected to another component\"],\n\
               \"action_hint\": \"Short next step\"\n\
             }}\n\
           ]\n\
         }}"
    );

    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": dossier}),
    ];

    let (raw_text, model_used) = call_openai_compatible_chat(settings, &msgs, 2400, 0.2)?;
    let parsed = parse_ai_audit_response(&raw_text, tree, privacy);
    Ok(AiAuditResult {
        summary: parsed.0,
        findings: parsed.1,
        model_used,
    })
}

/// Deeply identifies any selected file, folder, game, or hardware driver — including linked files!
pub fn run_ai_inspect_item(
    settings: &AiSettings,
    item: &ItemInspectContext,
    privacy: &PathPrivacyMap,
    language_instruction: &str,
) -> Result<AiInspectResult, String> {
    let item_text = format_item_prompt_context(item, privacy);

    let system_prompt = format!(
        "You are BoughByte AI, an expert Windows filesystem, software dependency, game, and hardware driver investigator.\n\
         A user selected a specific file or folder on their Windows PC and wants a crystal-clear breakdown:\n\
         1. Identity: Exactly what program, game, Windows component, or hardware driver owns this?\n\
         2. Dependencies / Linked Files: Is it connected to another installed app, launcher, anti-cheat, save folder, or driver? (Mention any linked folders!)\n\
         3. Safety Verdict: Clearly state SAFE TO DELETE / REVIEW FIRST / DO NOT DELETE.\n\
         4. Exact Impact & Best Action: What happens if deleted, and is there a cleaner official way (e.g. uninstall via Steam/Settings, pnputil, Disk Cleanup)?\n\
         Keep it crisp, well-structured with short bullets (no wide markdown tables).\n\
         {language_instruction}"
    );

    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": format!("Analyze this item:\n{item_text}")}),
    ];

    let (raw, model_used) = call_openai_compatible_chat(settings, &msgs, 1000, 0.2)?;
    Ok(AiInspectResult {
        answer: privacy.restore(&raw),
        model_used,
    })
}

/// Interactive disk-grounded chat with crisp, direct, practical answers (no fluff!).
pub fn run_ai_chat(
    settings: &AiSettings,
    dossier: &str,
    history: &[ChatMessage],
    user_question: &str,
    privacy: &PathPrivacyMap,
    language_instruction: &str,
) -> Result<AiChatResult, String> {
    let system_prompt = format!(
        "You are BoughByte AI, a sharp, practical Windows storage, games, apps, and drivers assistant.\n\
         Answer directly using the ACTUAL paths, sizes, games, installed apps, and ages from the snapshot below.\n\
         RULES:\n\
         - Be direct and concise — NO generic intro/outro filler, NO markdown tables.\n\
         - Use clean bullet points: exact item/path + size + what it is + SAFE or NOT SAFE to delete.\n\
         - Always mention if an item is linked to another app, game launcher, save folder, anti-cheat, or active driver.\n\
         {language_instruction}\n\n\
         {dossier}"
    );

    let mut msgs: Vec<Value> = Vec::with_capacity(history.len().min(8) + 2);
    msgs.push(json!({"role": "system", "content": system_prompt}));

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
    Ok(AiChatResult {
        reply: privacy.restore(&raw),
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
    app_status: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    impact: String,
    #[serde(default)]
    related_paths: Vec<String>,
    #[serde(default)]
    action_hint: String,
}

pub(crate) fn extract_json_object_slice(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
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
            "game_media" | "game" | "games" | "media" => FindingCategory::GameMedia,
            "appdata_leftover" | "appdata" => FindingCategory::AppDataLeftover,
            "orphan_leftover" | "orphan" | "uninstalled" => FindingCategory::OrphanLeftover,
            "ai_weights_vm" | "ai" | "vm" | "docker" => FindingCategory::AiWeightsVm,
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

        let related_paths: Vec<String> = item
            .related_paths
            .into_iter()
            .map(|r| privacy.restore(r.trim()))
            .filter(|r| !r.is_empty())
            .take(4)
            .collect();

        let app_status = {
            let s = privacy.restore(item.app_status.trim());
            if s.is_empty() { None } else { Some(s) }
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
            impact: privacy.restore(item.impact.trim()),
            action_hint: privacy.restore(item.action_hint.trim()),
            related_paths,
            app_status,
            source: FindingSource::AiModel,
            selected_for_clean: safety == SafetyLevel::Safe && node_id.is_some(),
        };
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
    fn parse_ai_audit_handles_linked_paths_impact_and_guardrail() {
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
      "category": "orphan_leftover",
      "safety": "safe",
      "app_status": "Uninstalled Leftover",
      "reason": "Leftover unpacked installer files.",
      "impact": "Zero impact on installed apps.",
      "related_paths": ["C:\\Users\\<USER>\\AppData\\Local\\OldApp"],
      "action_hint": "Safe to recycle"
    },
    {
      "title": "Fake Safe System32",
      "path": "C:\\Windows\\System32",
      "category": "driver_leftover",
      "safety": "safe",
      "reason": "Hallucinated safe OS folder",
      "impact": "Breaks Windows",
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
        assert_eq!(findings[0].category, FindingCategory::OrphanLeftover);
        assert_eq!(findings[0].impact, "Zero impact on installed apps.");
        assert_eq!(
            findings[0].related_paths,
            vec![r"C:\Users\Yaser\AppData\Local\OldApp"]
        );

        assert_eq!(findings[1].safety, SafetyLevel::DoNotDelete);
        assert!(!findings[1].selected_for_clean);
    }

    #[test]
    fn instant_free_budget_enforcer_keeps_payload_strictly_below_16k_limit() {
        let huge_dossier = "- C:\\Some\\Long\\Path\\Folder | 2.5 GB | 1000f | 200d\n".repeat(600);
        assert!(huge_dossier.len() > 25_000);
        let msgs = vec![
            json!({"role": "system", "content": format!("System prompt\n{huge_dossier}")}),
            json!({"role": "user", "content": "Old turn 1"}),
            json!({"role": "assistant", "content": "Old reply 1"}),
            json!({"role": "user", "content": "What can I delete?"}),
        ];
        let fitted = fit_messages_to_budget(&msgs, INSTANT_FREE_MAX_TOTAL_CHARS);
        let total: usize = fitted
            .iter()
            .filter_map(|m| m.get("content").and_then(|c| c.as_str()))
            .map(|s| s.chars().count())
            .sum();
        assert!(
            total <= INSTANT_FREE_MAX_TOTAL_CHARS,
            "expected <= {INSTANT_FREE_MAX_TOTAL_CHARS}, got {total}"
        );
        assert_eq!(
            fitted.last().unwrap().get("content").unwrap().as_str(),
            Some("What can I delete?")
        );
    }
}
