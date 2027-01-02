use crate::ai::analyzer::{ItemInspectContext, apply_safety_guardrail, format_item_prompt_context};
use crate::ai::{
    AiLanguage, AiProvider, AiSettings, AuditFinding, ChatMessage, ChatRole, FindingCategory,
    FindingSource, PathPrivacyMap, SafetyLevel,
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

/// Extracts `Retry after <N>s` cooldown seconds from rate-limit responses (e.g. Pollinations HTTP 402).
pub(crate) fn parse_retry_after_secs(detail: &str) -> Option<u64> {
    let lower = detail.to_ascii_lowercase();
    for marker in ["retry after ", "retry in ", "wait "] {
        if let Some(pos) = lower.find(marker) {
            let rest = &lower[pos + marker.len()..];
            let digits: String = rest
                .chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(secs) = digits.parse::<u64>() {
                return Some(secs);
            }
        }
    }
    None
}

/// Attempts a quick fallback to any configured free-key provider or running local Ollama
/// when Instant Free AI hits its temporary per-IP cooldown.
fn try_secondary_free_fallbacks(
    settings: &AiSettings,
    messages: &[Value],
    max_tokens: u32,
    temperature: f32,
) -> Option<(String, String)> {
    // 1. Any provider the user already saved a free key for (Groq / Gemini / OpenRouter)
    for provider in [AiProvider::Groq, AiProvider::Gemini, AiProvider::OpenRouter] {
        if provider == settings.provider {
            continue;
        }
        let key = settings
            .api_keys
            .get(provider.id())
            .map(String::as_str)
            .unwrap_or("")
            .trim();
        if !key.is_empty() {
            let model = settings
                .provider_models
                .get(provider.id())
                .filter(|m| !m.trim().is_empty())
                .map(String::as_str)
                .unwrap_or_else(|| provider.default_model());
            if let Ok(ok) = call_chat_single(
                provider,
                provider.default_base_url(),
                key,
                model,
                messages,
                max_tokens,
                temperature,
            ) {
                return Some(ok);
            }
        }
    }

    // 2. Fast local Ollama probe (350ms connect timeout -> zero delay if not installed!)
    let local_url = if settings.local_base_url.trim().is_empty() {
        AiProvider::OllamaLocal.default_base_url()
    } else {
        settings.local_base_url.trim()
    };
    let probe_agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_millis(350))
        .timeout_read(Duration::from_millis(500))
        .build();
    let models_url = models_list_url(AiProvider::OllamaLocal, local_url);
    if let Ok(resp) = probe_agent.get(&models_url).call()
        && let Ok(body) = resp.into_json::<Value>()
        && let Some(first_model) = body
            .get("data")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|m| m.get("id"))
            .and_then(|s| s.as_str())
        && let Ok(ok) = call_chat_single(
            AiProvider::OllamaLocal,
            local_url,
            "",
            first_model,
            messages,
            max_tokens,
            temperature,
        )
    {
        return Some(ok);
    }

    None
}

/// Calls Instant Free AI with automatic smart wait-and-retry for short cooldowns (`<= 20s`)
/// and transparent fallback to any configured key provider or running local Ollama.
fn call_instant_free_resilient(
    settings: &AiSettings,
    messages: &[Value],
    max_tokens: u32,
    temperature: f32,
) -> Result<(String, String), String> {
    let base = AiProvider::InstantFree.default_base_url();
    let model = AiProvider::InstantFree.default_model();

    match call_chat_single(
        AiProvider::InstantFree,
        base,
        "",
        model,
        messages,
        max_tokens,
        temperature,
    ) {
        Ok(res) => Ok(res),
        Err((402 | 429 | 502 | 503, err_msg)) => {
            // 1. Try any already-configured free key provider or local Ollama first (instant!)
            if let Some(fallback) =
                try_secondary_free_fallbacks(settings, messages, max_tokens, temperature)
            {
                return Ok(fallback);
            }

            // 2. If Pollinations says `Retry after Xs` and X <= 20s, wait smoothly and retry once!
            if let Some(wait_secs) = parse_retry_after_secs(&err_msg)
                && wait_secs <= 20
            {
                std::thread::sleep(Duration::from_secs(wait_secs.saturating_add(1)));
                if let Ok(retried) = call_chat_single(
                    AiProvider::InstantFree,
                    base,
                    "",
                    model,
                    messages,
                    max_tokens,
                    temperature,
                ) {
                    return Ok(retried);
                }
            }

            // 3. Friendly, clean message (no ugly raw HTTP 402 dump)
            if let Some(wait_secs) = parse_retry_after_secs(&err_msg) {
                Err(format!(
                    "Free AI is cooling down — please try again in {wait_secs}s, or add a free Gemini/Groq/OpenRouter key in View -> AI Models for instant unlimited replies."
                ))
            } else {
                Err("Free AI is temporarily busy — wait a few seconds and try again, or add a free Gemini/Groq key in View -> AI Models.".to_string())
            }
        }
        Err((413, _)) => {
            let compact = fit_messages_to_budget(messages, 9_500);
            call_chat_single(
                AiProvider::InstantFree,
                base,
                "",
                model,
                &compact,
                max_tokens,
                temperature,
            )
            .map_err(|(_, m)| m)
        }
        Err((_, err_msg)) => Err(err_msg),
    }
}

/// Calls the configured AI provider with **automatic smart fallback**:
/// - If an OpenRouter `:free` model is temporarily unavailable (404/429/402), automatically
///   falls back to `openrouter/free`.
/// - If a cloud provider has no API key yet, automatically uses Instant Free AI (zero setup!).
/// - If Instant Free AI hits a brief cooldown (`Retry after Xs <= 20s`), waits & retries seamlessly!
fn call_openai_compatible_chat(
    settings: &AiSettings,
    messages: &[Value],
    max_tokens: u32,
    temperature: f32,
) -> Result<(String, String), String> {
    let api_key = settings.active_api_key().trim();

    if settings.provider == AiProvider::InstantFree
        || (settings.provider.requires_api_key() && api_key.is_empty())
    {
        return call_instant_free_resilient(settings, messages, max_tokens, temperature);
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
                && let Ok(fallback) =
                    call_instant_free_resilient(settings, messages, max_tokens, temperature)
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

/// Runs a fast 1-shot rewrite strictly into `target_lang` whenever a free/small LLM drifts
/// into another language despite the system & user reminders.
fn enforce_reply_language(
    settings: &AiSettings,
    raw_reply: String,
    model_used: String,
    target_lang: AiLanguage,
    max_tokens: u32,
) -> (String, String) {
    if AiLanguage::reply_matches_language(&raw_reply, target_lang) {
        return (raw_reply, model_used);
    }

    let rewrite_sys = format!(
        "{}\n\
         You are a precise translator and editor. Rewrite the user's message strictly into {} ONLY.\n\
         RULES:\n\
         - Preserve the exact meaning, verdict tag (SAFE / REVIEW / DO NOT DELETE if present on Line 1), Windows file paths, folder/app names, and concise bullet structure.\n\
         - NO raw Markdown (no ###, **, __, or backticks).\n\
         - Output ONLY the rewritten text in {}, nothing else.",
        target_lang.system_rule(),
        target_lang.english_name(),
        target_lang.english_name()
    );
    let rewrite_user = format!(
        "{raw_reply}\n\n{}",
        target_lang.native_user_reminder()
    );
    let msgs = vec![
        json!({"role": "system", "content": rewrite_sys}),
        json!({"role": "user", "content": rewrite_user}),
    ];

    if let Ok((rewritten, rewrite_model)) =
        call_openai_compatible_chat(settings, &msgs, max_tokens, 0.1)
        && !rewritten.trim().is_empty()
        && AiLanguage::reply_matches_language(&rewritten, target_lang)
    {
        return (rewritten, rewrite_model);
    }

    (raw_reply, model_used)
}

/// Runs a Deep Dependency-Aware AI Disk Audit over the full-device dossier!
pub fn run_ai_deep_audit(
    settings: &AiSettings,
    dossier: &str,
    tree: &ScanTree,
    privacy: &PathPrivacyMap,
    target_lang: AiLanguage,
) -> Result<AiAuditResult, String> {
    let system_prompt = format!(
        "{}\n\n\
         You are BoughByte AI, a senior Windows 10/11 storage, software-dependency, gaming, and hardware driver specialist.\n\
         Analyze the user's Windows disk & Registry snapshot deeply and identify up to 14 high-value findings:\n\
         1. SAFE items with ZERO impact (driver installer caches, temp/shader caches, crash dumps, old installers, rebuildable dev caches, browser/app caches).\n\
         2. UNINSTALLED APP LEFTOVERS: Heavy AppData/ProgramData folders marked [NOT-in-registry] that belong to apps/games no longer installed.\n\
         3. UNUSED GAMES & HEAVY DORMANT APPS: Games or large folders untouched for months — explicitly note if they are linked to launchers (Steam/Epic/Riot), anti-cheat (Vanguard), or Saved Games / AppData saves so the user uninstalls cleanly!\n\
         4. DEPENDENCY & LINKED-FILE WARNINGS: If a folder is linked to another installed app, game, or driver, list those dependencies in `related_paths` and explain the exact `impact`.\n\
         5. DRIVERS & SYSTEM CORE: Identify GPU/hardware drivers, unknown AppData/ProgramData directories, AI model weights, WSL/Docker disks, and mark Windows OS core / active DriverStore as `do_not_delete`.\n\n\
         STRICT SAFETY RULE: NEVER mark System32, WinSxS, active DriverStore\\FileRepository, Program Files roots, or user profile roots as `safe`.\n\
         ALL human-readable JSON values (`summary`, `title`, `app_status`, `reason`, `impact`, `action_hint`) MUST be written strictly in {}.\n\n\
         Return ONLY valid JSON matching this schema:\n\
         {{\n\
           \"summary\": \"2-3 sentence executive summary in {}\",\n\
           \"findings\": [\n\
             {{\n\
               \"title\": \"Short clear title in {}\",\n\
               \"path\": \"EXACT path copied verbatim from the snapshot\",\n\
               \"category\": \"temp_cache | driver_leftover | unused_old | build_artifact | installer_archive | game_media | appdata_leftover | orphan_leftover | ai_weights_vm | system_protected | other\",\n\
               \"safety\": \"safe | caution | do_not_delete\",\n\
               \"app_status\": \"Short tag in {}\",\n\
               \"reason\": \"What owns this and why it matters (in {})\",\n\
               \"impact\": \"1 short sentence: exact consequence if deleted (in {})\",\n\
               \"related_paths\": [\"Optional linked folder/app name\"],\n\
               \"action_hint\": \"Short next step in {}\"\n\
             }}\n\
           ]\n\
         }}",
        target_lang.system_rule(),
        target_lang.english_name(),
        target_lang.english_name(),
        target_lang.english_name(),
        target_lang.english_name(),
        target_lang.english_name(),
        target_lang.english_name(),
        target_lang.english_name(),
    );

    let user_content = format!("{dossier}\n\n{}", target_lang.native_audit_reminder());
    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_content}),
    ];

    let (raw_text, mut model_used) = call_openai_compatible_chat(settings, &msgs, 2400, 0.2)?;
    let mut parsed = parse_ai_audit_response(&raw_text, tree, privacy);

    // Language verification on parsed audit text; if the model drifted into another language,
    // do a clean 1-shot JSON translation pass preserving exact paths & enum values.
    let mut sample_text = parsed.0.clone();
    for f in parsed.1.iter().take(4) {
        sample_text.push(' ');
        sample_text.push_str(&f.title);
        sample_text.push(' ');
        sample_text.push_str(&f.reason);
    }
    if !sample_text.trim().is_empty() && !AiLanguage::reply_matches_language(&sample_text, target_lang)
        && let Some(json_slice) = extract_json_object_slice(&raw_text)
    {
        let translate_sys = format!(
            "{}\n\
             Translate ONLY the human-readable string values (`summary`, `title`, `app_status`, `reason`, `impact`, `action_hint`) of the given JSON into {} ONLY.\n\
             Keep JSON structure, keys, `path`, `category`, `safety`, and `related_paths` EXACTLY unchanged. Return ONLY valid JSON.",
            target_lang.system_rule(),
            target_lang.english_name()
        );
        let translate_msgs = vec![
            json!({"role": "system", "content": translate_sys}),
            json!({"role": "user", "content": format!("{json_slice}\n\n{}", target_lang.native_audit_reminder())}),
        ];
        if let Ok((fixed_raw, fixed_model)) =
            call_openai_compatible_chat(settings, &translate_msgs, 2400, 0.1)
        {
            let reparsed = parse_ai_audit_response(&fixed_raw, tree, privacy);
            if !reparsed.1.is_empty() || !reparsed.0.is_empty() {
                parsed = reparsed;
                model_used = fixed_model;
            }
        }
    }

    Ok(AiAuditResult {
        summary: parsed.0,
        findings: parsed.1,
        model_used,
    })
}

/// Builds a crisp, structured instant local fallback answer for `run_ai_inspect_item`
/// when the free cloud AI is temporarily cooling down, so the user still gets immediate clarity.
fn build_local_inspect_fallback(item: &ItemInspectContext, target_lang: AiLanguage) -> String {
    let is_arabic = target_lang == AiLanguage::Ar;
    let verdict = if item.protected_warning.is_some() {
        "DO NOT DELETE"
    } else if item
        .local_hint
        .as_deref()
        .is_some_and(|h| h.starts_with("[SAFE]"))
    {
        "SAFE"
    } else {
        "REVIEW"
    };

    let mut lines = Vec::new();
    lines.push(verdict.to_string());

    if let Some(ref warn) = item.protected_warning {
        if is_arabic {
            lines.push(
                "- مسار نظام أو درايفر أساسي محمي في ويندوز — لا تحذفه يدوياً حتى لا يتأثر استقرار النظام."
                    .to_string(),
            );
        } else {
            lines.push(format!("- {warn}"));
        }
    } else if let Some(ref hint) = item.local_hint {
        let clean_hint = hint
            .trim_start_matches("[SAFE]")
            .trim_start_matches("[REVIEW]")
            .trim_start_matches("[PROTECTED]")
            .trim();
        lines.push(format!("- {clean_hint}"));
    } else if is_arabic {
        lines.push(format!(
            "- العنصر: {} ({}).",
            item.name,
            crate::model::format_bytes(item.allocated, crate::model::SizeUnit::Auto)
        ));
        lines.push(
            "- تحقّق من محتواه قبل الحذف، أو أعد المحاولة بعد ثوانٍ لتحليل AI أعمق.".to_string(),
        );
    } else {
        lines.push(format!(
            "- Item: {} ({}).",
            item.name,
            crate::model::format_bytes(item.allocated, crate::model::SizeUnit::Auto)
        ));
        lines.push(
            "- Review contents before deleting, or retry AI in a few seconds for deeper analysis."
                .to_string(),
        );
    }

    if !item.related_paths.is_empty() {
        let joined = item.related_paths.join(", ");
        if is_arabic {
            lines.push(format!("- مجلدات مرتبطة: {joined}"));
        } else {
            lines.push(format!("- Linked: {joined}"));
        }
    }

    lines.join("\n")
}

/// Deeply identifies any selected file, folder, game, or hardware driver — cleanly and concisely!
pub fn run_ai_inspect_item(
    settings: &AiSettings,
    item: &ItemInspectContext,
    privacy: &PathPrivacyMap,
    target_lang: AiLanguage,
) -> Result<AiInspectResult, String> {
    let item_text = format_item_prompt_context(item, privacy);

    let system_prompt = format!(
        "{}\n\n\
         You are BoughByte AI, a concise Windows storage & software advisor.\n\
         Explain the selected item in a super clean, simple, easy-to-read format strictly in {}.\n\
         STRICT STYLE RULES:\n\
         - NO robotic intros (NEVER say 'As a researcher...', 'Here is the breakdown...').\n\
         - NO raw markdown symbols (NEVER write ###, **, __, `, or numbered section headers).\n\
         - Keep the entire reply SHORT (4 to 5 crisp lines max!).\n\
         - Write ALL explanation text in {} ONLY (keep only actual Windows file/app names like Steam or crashes as-is).\n\
         EXACT FORMAT:\n\
         Line 1: ONLY one verdict tag: SAFE  or  REVIEW  or  DO NOT DELETE\n\
         Line 2: - What it is (1 short clear sentence in {})\n\
         Line 3: - Impact if deleted (1 short clear sentence in {}; mention linked app/saves only if relevant)\n\
         Line 4: - Best action (1 short practical recommendation in {})",
        target_lang.system_rule(),
        target_lang.english_name(),
        target_lang.english_name(),
        target_lang.english_name(),
        target_lang.english_name(),
        target_lang.english_name(),
    );

    let user_msg = format!(
        "{}\n{item_text}\n\n{}",
        target_lang.inspect_user_prefix(),
        target_lang.native_user_reminder()
    );

    let msgs = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_msg}),
    ];

    match call_openai_compatible_chat(settings, &msgs, 420, 0.15) {
        Ok((raw, model_used)) => {
            let (checked, final_model) =
                enforce_reply_language(settings, raw, model_used, target_lang, 420);
            Ok(AiInspectResult {
                answer: privacy.restore(&checked),
                model_used: final_model,
            })
        }
        Err(err) if err.contains("cooling down") || err.contains("temporarily busy") => {
            // Even if free cloud AI is cooling down, return a crisp instant local answer!
            Ok(AiInspectResult {
                answer: build_local_inspect_fallback(item, target_lang),
                model_used: "Instant Local Analysis".to_string(),
            })
        }
        Err(err) => Err(err),
    }
}

/// Interactive disk-grounded chat with crisp, clean, practical answers (no markdown clutter!).
pub fn run_ai_chat(
    settings: &AiSettings,
    dossier: &str,
    history: &[ChatMessage],
    user_question: &str,
    privacy: &PathPrivacyMap,
    ui_lang: AiLanguage,
) -> Result<AiChatResult, String> {
    let target_lang = AiLanguage::resolve_for_chat(ui_lang, user_question);

    let system_prompt = format!(
        "{}\n\n\
         You are BoughByte AI, a clean, friendly Windows disk cleanup assistant.\n\
         Answer directly in {} ONLY using the ACTUAL paths, sizes, games, installed apps, and ages below.\n\
         STRICT STYLE RULES:\n\
         - Be very short, clear, and easy to scan (max 5-7 concise lines).\n\
         - NO raw markdown clutter (NO ### headers, NO **bold** stars, NO backticks, NO tables).\n\
         - NO robotic intros or outros.\n\
         - Use simple `- ` lines: Item name (Size) — short reason + safe or keep.\n\
         - Mention linked apps/saves/drivers briefly when relevant.\n\
         - NEVER switch to any other language; reply 100% in {}.\n\n\
         {dossier}",
        target_lang.system_rule(),
        target_lang.english_name(),
        target_lang.english_name(),
    );

    let mut msgs: Vec<Value> = Vec::with_capacity(history.len().min(8) + 2);
    msgs.push(json!({"role": "system", "content": system_prompt}));

    // Skip prior assistant turns written in a mismatched language so they don't pull the model
    // back into the wrong language after switching languages!
    let start = history.len().saturating_sub(8);
    for m in &history[start..] {
        if m.role == ChatRole::Assistant
            && !AiLanguage::reply_matches_language(&m.content, target_lang)
        {
            continue;
        }
        let role = match m.role {
            ChatRole::User => "user",
            ChatRole::Assistant => "assistant",
        };
        msgs.push(json!({"role": role, "content": privacy.redact(&m.content)}));
    }

    let anchored_question = format!(
        "{}\n\n{}",
        privacy.redact(user_question),
        target_lang.native_user_reminder()
    );
    msgs.push(json!({"role": "user", "content": anchored_question}));

    let (raw, model_used) = call_openai_compatible_chat(settings, &msgs, 700, 0.2)?;
    let (checked, final_model) =
        enforce_reply_language(settings, raw, model_used, target_lang, 700);
    Ok(AiChatResult {
        reply: privacy.restore(&checked),
        model_used: final_model,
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

    #[test]
    fn parse_retry_after_secs_extracts_pollinations_cooldown() {
        assert_eq!(
            parse_retry_after_secs(
                "Free limit reached: 1 reply every 45 seconds per network. Retry after 4s, or get unlimited replies"
            ),
            Some(4)
        );
        assert_eq!(
            parse_retry_after_secs("Please wait 12s before retrying"),
            Some(12)
        );
        assert_eq!(parse_retry_after_secs("Unknown error"), None);
    }
}
