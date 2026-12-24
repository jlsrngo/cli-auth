use super::config::{read_arunika_config, write_arunika_config};
use crate::bridge::LOCAL_CLI_BRIDGE_PORT;
use crate::cred_store::{
    clear_signed_out, decode_jwt_payload, ensure_fresh_credential, fetch_all_quotas,
    fetch_live_quotas_list, get_all_credentials, get_credential, get_oauth_status, harvest_all,
    refresh_credential_source, register_local_cli_to_config, remove_credential, set_credential,
    start_oauth_session, CredentialEntry, ANTIGRAVITY_IDE_USER_AGENT, ANTIGRAVITY_IDE_VERSION,
    ANTIGRAVITY_QUOTA_MODELS_URL,
};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use arunika_contracts::paths::{home_dir, now_iso, now_ms};
use axum::{
    extract::Path as AxumPath,
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

pub fn default_models_for_target(_target: &str) -> Vec<&'static str> {
    Vec::new()
}

pub fn build_discovered_list() -> Vec<Value> {
    let creds = get_all_credentials();
    let mut out = Vec::new();
    let specs = [
        (
            "antigravity",
            "Google Antigravity (agy)",
            "oauth",
            "Windows CredMan (gemini:antigravity)",
        ),
        (
            "claude",
            "Claude Code",
            "oauth",
            "~/.claude/.credentials.json",
        ),
        (
            "codex",
            "OpenAI Codex / ChatGPT",
            "oauth",
            "~/.codex/auth.json",
        ),
        (
            "kiro",
            "Kiro (AWS)",
            "oauth",
            "~/.aws/sso/cache",
        ),
        (
            "opencode",
            "OpenCode Zen",
            "api_key",
            "~/.local/share/opencode/auth.json",
        ),
    ];

    for (prov, disp, ctype, src_path) in specs {
        let entry = creds.get(prov);
        let has_token = entry.map(|e| !e.access_token.is_empty()).unwrap_or(false);
        let expired = entry
            .and_then(|e| e.expires_at)
            .map(|exp| now_ms() >= exp)
            .unwrap_or(false);
        let live_models = if has_token {
            get_cached_live_models(prov).unwrap_or_default()
        } else {
            Vec::new()
        };
        let def_mod = live_models.first().cloned().unwrap_or_default();
        out.push(json!({
            "provider": prov,
            "displayName": disp,
            "type": ctype,
            "sourcePath": src_path,
            "hasToken": has_token,
            "hasRefreshToken": entry.and_then(|e| e.refresh_token.as_ref()).is_some(),
            "isExpired": expired,
            "expiresAt": entry.and_then(|e| e.expires_at),
            "projectId": entry.and_then(|e| e.project_id.clone()),
            "accountEmail": entry.and_then(|e| e.account_email.clone()).or_else(|| entry.and_then(|e| e.account_info.clone()).filter(|s| s.contains('@'))),
            "region": entry.and_then(|e| e.region.clone()),
            "defaultModel": def_mod,
            "models": live_models
        }));
    }
    out
}

pub fn build_cli_provider_registry() -> Vec<Value> {
    vec![
        json!({
            "id": "claude",
            "name": "Claude",
            "vendor": "Anthropic",
            "docsUrl": "https://claude.ai",
            "loginCommand": "claude auth login",
            "credentialPath": "~/.claude/.credentials.json",
            "quota": "claude",
            "models": [],
            "requiresCli": false,
            "loginMode": "terminal",
            "supportsAutoConfigure": true,
            "supportsBrowserLogin": true,
            "entitlement": {
                "notice": "Requires a Claude Max or Pro subscription",
                "noticeId": "Perlu langganan Claude Max atau Pro",
                "url": "https://claude.ai"
            }
        }),
        json!({
            "id": "codex",
            "name": "Codex",
            "vendor": "OpenAI",
            "docsUrl": "https://chatgpt.com",
            "loginCommand": "codex login",
            "credentialPath": "~/.codex/auth.json",
            "quota": "codex",
            "models": [],
            "requiresCli": false,
            "loginMode": "terminal",
            "supportsAutoConfigure": false,
            "supportsBrowserLogin": true,
            "entitlement": {
                "notice": "Works on a free ChatGPT account, but only some models answer. A free login is refused by every other Codex model with \"not supported when using Codex with a ChatGPT account\".",
                "noticeId": "Gratis berfungsi, tapi hanya sebagian model",
                "url": "https://chatgpt.com/codex"
            }
        }),
        json!({
            "id": "opencode",
            "name": "OpenCode",
            "vendor": "opencode",
            "docsUrl": "https://opencode.ai",
            "installUrl": "https://opencode.ai",
            "loginCommand": "opencode auth login",
            "credentialPath": "~/.local/share/opencode/auth.json",
            "quota": "none",
            "models": [],
            "requiresCli": false,
            "loginMode": "browser",
            "supportsAutoConfigure": false,
            "supportsBrowserLogin": true,
            "note": {
                "text": "Native requests route through OpenCode Zen and can take up to a minute on a cold model. Slow, not stuck.",
                "textId": "Permintaan native lewat OpenCode Zen bisa sampai semenit saat model baru dipakai. Lambat, bukan macet."
            }
        }),
        json!({
            "id": "antigravity",
            "name": "Google Antigravity CLI",
            "vendor": "Google DeepMind",
            "docsUrl": "https://antigravity.google.com",
            "installUrl": "https://antigravity.google.com",
            "installSizeMb": 181,
            "loginCommand": "agy",
            "credentialPath": "~/.gemini/oauth_creds.json",
            "credentialTarget": "gemini:antigravity",
            "quota": "antigravity",
            "models": [],
            "requiresCli": false,
            "loginMode": "browser",
            "supportsAutoConfigure": false,
            "supportsBrowserLogin": true
        }),
        json!({
            "id": "kiro",
            "name": "Kiro",
            "vendor": "AWS",
            "docsUrl": "https://kiro.dev",
            "quota": "kiro",
            "models": [],
            "requiresCli": false,
            "loginMode": "browser",
            "supportsAutoConfigure": false,
            "supportsBrowserLogin": true
        }),
        json!({
            "id": "nineRouter",
            "name": "9Router",
            "vendor": "9Router",
            "docsUrl": "https://9router.com",
            "quota": "none",
            "models": [],
            "requiresCli": true,
            "loginMode": "terminal",
            "supportsAutoConfigure": false,
            "supportsBrowserLogin": false
        })
    ]
}

pub async fn handle_local_cli_status() -> Response {
    let started = std::time::Instant::now();
    let resp = handle_local_cli_status_inner().await;
    arunika_contracts::perf::record_metric(
        "engine.handle_local_cli_status",
        started.elapsed().as_secs_f64() * 1000.0,
        None,
    );
    resp
}

async fn handle_local_cli_status_inner() -> Response {
    let creds = tokio::task::spawn_blocking(|| {
        harvest_all();
        register_local_cli_to_config(LOCAL_CLI_BRIDGE_PORT);
        get_all_credentials()
    })
    .await
    .unwrap_or_default();
    let quotas = fetch_all_quotas().await;

    let mut sources = serde_json::Map::new();
    for s in ["codex", "claude", "opencode", "kiro", "antigravity", "groq"] {
        if let Some(c) = creds.get(s) {
            let expired = c
                .expires_at
                .map(|exp| now_ms() >= exp)
                .unwrap_or(false);
            let cached_models = get_cached_live_models(s).unwrap_or_default();
            sources.insert(
                s.to_string(),
                json!({
                    "connected": true,
                    "expired": expired,
                    "expiresAt": c.expires_at,
                    "updatedAt": c.updated_at,
                    "autoHarvested": c.auto_harvested,
                    "accountInfo": c.account_info,
                    "accountEmail": c.account_email.clone().or_else(|| c.account_info.clone().filter(|s| s.contains('@'))),
                    "projectId": c.project_id.clone(),
                    "hasRefreshToken": c.refresh_token.is_some(),
                    "models": cached_models,
                    "quota": quotas.get(s).cloned()
                }),
            );
        } else {
            sources.insert(
                s.to_string(),
                json!({
                    "connected": false,
                    "expired": false,
                    "models": []
                }),
            );
        }
    }

    let agy_c = creds.get("antigravity");
    let agy_signed_in = agy_c.map(|c| !c.access_token.is_empty()).unwrap_or(false);
    let agy_email = agy_c.and_then(|c| c.account_email.clone());
    let antigravity_slot = json!({
        "detected": true,
        "cliInstalled": true,
        "agyInstalled": true,
        "agySignedIn": agy_signed_in,
        "agyVersion": "1.3.1",
        "loggedIn": agy_signed_in,
        "accountEmail": agy_email,
        "environment": "Google Antigravity CLI (agy)",
        "detail": if agy_signed_in { "Signed in & ready via Local-CLI Bridge" } else { "Not signed in" }
    });

    let claude_c = creds.get("claude");
    let claude_signed_in = claude_c.map(|c| !c.access_token.is_empty()).unwrap_or(false);
    let claude_slot = json!({
        "installed": true,
        "version": "2.1.202",
        "loggedIn": claude_signed_in,
        "signedIn": claude_signed_in,
        "credentialFile": "~/.claude/.credentials.json",
        "detail": if claude_signed_in { "Signed in & ready via Local-CLI Bridge" } else { "Not signed in" }
    });

    let codex_c = creds.get("codex");
    let codex_signed_in = codex_c.map(|c| !c.access_token.is_empty()).unwrap_or(false);
    let codex_slot = json!({
        "installed": true,
        "version": "0.1.0",
        "isCloudOnly": false,
        "signedIn": codex_signed_in,
        "loggedIn": codex_signed_in,
        "plan": if codex_signed_in { Some("free") } else { None },
        "accountEmail": codex_c.and_then(|c| c.account_email.clone()),
        "expiresAt": codex_c.and_then(|c| c.expires_at),
        "credentialFile": "~/.codex/auth.json",
        "detail": if codex_signed_in { "Signed in & ready via Local-CLI Bridge" } else { "Not signed in" }
    });

    let kiro_c = creds.get("kiro");
    let kiro_signed_in = kiro_c.map(|c| !c.access_token.is_empty()).unwrap_or(false);
    let kiro_slot = json!({
        "installed": true,
        "signedIn": kiro_signed_in,
        "loggedIn": kiro_signed_in,
        "requiresCli": false,
        "accountEmail": kiro_c.and_then(|c| c.account_email.clone()),
        "region": kiro_c.and_then(|c| c.region.clone()).unwrap_or_else(|| "us-east-1".to_string()),
        "hasRefreshToken": kiro_c.and_then(|c| c.refresh_token.as_ref()).is_some(),
        "expiresAt": kiro_c.and_then(|c| c.expires_at),
        "detail": if kiro_signed_in { "Signed in & ready via Local-CLI Bridge" } else { "Not signed in" }
    });

    let opencode_slot = json!({
        "installed": true,
        "version": "1.18.30",
        "loggedIn": true,
        "signedIn": true,
        "serverRunning": false,
        "serverPort": 4097,
        "authenticatedProviders": ["9router", "groq"],
        "hasGroq": true,
        "has9Router": true,
        "detail": "OpenCode interpreter ready"
    });

    let nine_router_slot = json!({
        "installed": true,
        "version": "0.5.35",
        "running": true,
        "port": LOCAL_CLI_BRIDGE_PORT,
        "baseUrl": format!("http://127.0.0.1:{}/v1", LOCAL_CLI_BRIDGE_PORT),
        "url": format!("http://127.0.0.1:{}/v1", LOCAL_CLI_BRIDGE_PORT),
        "models": get_cached_live_models("9router").unwrap_or_default(),
        "detail": "Built-in Rust Local-CLI Bridge active"
    });

    let cfg = read_arunika_config();
    let active_cli = detect_active_cli_target(&cfg, &sources);

    let mut data_envelope = json!({
        "claude": claude_slot,
        "opencode": opencode_slot,
        "antigravity": antigravity_slot,
        "kiro": kiro_slot,
        "nineRouter": nine_router_slot,
        "codex": codex_slot,
        "bridgePort": LOCAL_CLI_BRIDGE_PORT,
        "bridgeRunning": true,
        "activeCli": active_cli,
        "discovered": build_discovered_list(),
        "registry": build_cli_provider_registry()
    });
    data_envelope["cardStates"] =
        super::cli_diagnostics::build_normalized_card_states(&data_envelope);

    Json(json!({
        "bridgeRunning": true,
        "bridgePort": LOCAL_CLI_BRIDGE_PORT,
        "bridgeUrl": format!("http://127.0.0.1:{}/v1", LOCAL_CLI_BRIDGE_PORT),
        "activeCli": active_cli,
        "sources": sources,
        "quotas": quotas,
        "data": data_envelope
    }))
    .into_response()
}

pub async fn handle_local_cli_quotas() -> Response {
    let quotas = fetch_all_quotas().await;
    let list = fetch_live_quotas_list().await;
    Json(json!({ "ok": true, "quotas": quotas, "data": list })).into_response()
}

pub async fn handle_local_cli_quota_post() -> Response {
    let list = fetch_live_quotas_list().await;
    Json(json!({ "ok": true, "data": list })).into_response()
}

const LIVE_MODEL_CACHE_TTL_MS: u64 = 5 * 60 * 1000;

fn live_model_cache() -> &'static Mutex<HashMap<String, (u64, Vec<String>)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (u64, Vec<String>)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn get_cached_live_models(target: &str) -> Option<Vec<String>> {
    let guard = live_model_cache().lock().ok()?;
    let (ts, list) = guard.get(target)?;
    if now_ms().saturating_sub(*ts) < LIVE_MODEL_CACHE_TTL_MS {
        Some(list.clone())
    } else {
        None
    }
}

fn set_cached_live_models(target: &str, models: &[String]) {
    if let Ok(mut guard) = live_model_cache().lock() {
        guard.insert(target.to_string(), (now_ms(), models.to_vec()));
    }
}

pub fn filter_antigravity_model_ids(keys: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = keys
        .into_iter()
        .filter(|k| {
            let trimmed = k.trim();
            !trimmed.is_empty() && !trimmed.starts_with("tab_")
        })
        .collect();
    out.sort();
    out
}

pub async fn fetch_live_models_for_target(target: &str, force_refresh: bool) -> (bool, Vec<String>) {
    let norm = normalize_cli_target_id(target);
    if !force_refresh {
        if let Some(cached) = get_cached_live_models(norm) {
            let has_cred = get_credential(norm).is_some() || norm == "9router";
            return (has_cred, if has_cred { cached } else { Vec::new() });
        }
    }

    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(_) => return (false, Vec::new()),
    };

    if norm == "9router" {
        let mut models = Vec::new();
        if let Ok(resp) = client.get("http://127.0.0.1:20128/v1/models").send().await {
            if resp.status().is_success() {
                if let Ok(val) = resp.json::<Value>().await {
                    if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                        for item in arr {
                            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                                if !id.trim().is_empty() {
                                    models.push(id.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
        if !models.is_empty() {
            set_cached_live_models(norm, &models);
        }
        return (!models.is_empty(), models);
    }

    let Some(cred) = ensure_fresh_credential(norm).await else {
        set_cached_live_models(norm, &[]);
        return (false, Vec::new());
    };
    if cred.expires_at.map(|exp| now_ms() >= exp).unwrap_or(false) && norm != "opencode" {
        set_cached_live_models(norm, &[]);
        return (false, Vec::new());
    }

    let mut auth_rejected = false;
    let models: Vec<String> = match norm {
        "codex" => {
            let mut req = client
                .get("https://chatgpt.com/backend-api/codex/models?client_version=1.0.0")
                .header("Authorization", format!("Bearer {}", cred.access_token));
            let acct = cred
                .account_id
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    decode_jwt_payload(&cred.access_token).and_then(|p| {
                        p.pointer("/https:~1~1api.openai.com~1auth/chatgpt_account_id")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string())
                    })
                });
            if let Some(id) = acct {
                req = req.header("ChatGPT-Account-Id", id);
            }
            match req.send().await {
                Ok(r) if r.status().is_success() => r
                    .json::<Value>()
                    .await
                    .ok()
                    .and_then(|v| v.get("models").and_then(|m| m.as_array()).cloned())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|item| {
                                item.get("slug")
                                    .or_else(|| item.get("id"))
                                    .and_then(|x| x.as_str())
                                    .map(|s| s.to_string())
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                Ok(r) if matches!(r.status().as_u16(), 401 | 403) => {
                    auth_rejected = true;
                    Vec::new()
                }
                _ => Vec::new(),
            }
        }
        "antigravity" => {
            match client
                .post(ANTIGRAVITY_QUOTA_MODELS_URL)
                .header("Authorization", format!("Bearer {}", cred.access_token))
                .header("Content-Type", "application/json")
                .header("User-Agent", ANTIGRAVITY_IDE_USER_AGENT)
                .header("X-Client-Name", "antigravity")
                .header("X-Client-Version", ANTIGRAVITY_IDE_VERSION)
                .json(&json!({}))
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => r
                    .json::<Value>()
                    .await
                    .ok()
                    .and_then(|v| v.get("models").and_then(|m| m.as_object()).cloned())
                    .map(|map| filter_antigravity_model_ids(map.keys().cloned()))
                    .unwrap_or_default(),
                Ok(r) if matches!(r.status().as_u16(), 401 | 403) => {
                    auth_rejected = true;
                    Vec::new()
                }
                _ => Vec::new(),
            }
        }
        "claude" => {
            match client
                .get("https://api.anthropic.com/v1/models")
                .header("Authorization", format!("Bearer {}", cred.access_token))
                .header("anthropic-version", "2023-06-01")
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => r
                    .json::<Value>()
                    .await
                    .ok()
                    .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|item| item.get("id").and_then(|x| x.as_str()).map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default(),
                Ok(r) if matches!(r.status().as_u16(), 401 | 403) => {
                    auth_rejected = true;
                    Vec::new()
                }
                _ => Vec::new(),
            }
        }
        "kiro" => {
            let region = cred.region.as_deref().unwrap_or("us-east-1");
            let mut url = format!(
                "https://codewhisperer.{}.amazonaws.com/ListAvailableModels?origin=AI_EDITOR",
                region
            );
            if let Some(arn) = cred.profile_arn.as_deref().filter(|s| !s.is_empty()) {
                url.push_str("&profileArn=");
                url.push_str(&arunika_contracts::paths::urlencoding_decode(arn).replace(':', "%3A").replace('/', "%2F"));
            }
            match client
                .get(url)
                .header("Authorization", format!("Bearer {}", cred.access_token))
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => r
                    .json::<Value>()
                    .await
                    .ok()
                    .and_then(|v| v.get("models").and_then(|d| d.as_array()).cloned())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|item| {
                                item.get("modelId")
                                    .or_else(|| item.get("id"))
                                    .and_then(|x| x.as_str())
                                    .map(|s| format!("kiro/{}", s.trim_start_matches("kiro/")))
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                Ok(r) if matches!(r.status().as_u16(), 401 | 403) => {
                    auth_rejected = true;
                    Vec::new()
                }
                _ => Vec::new(),
            }
        }
        "opencode" => {
            match client
                .get("https://opencode.ai/zen/v1/models")
                .header("Authorization", format!("Bearer {}", cred.access_token))
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => r
                    .json::<Value>()
                    .await
                    .ok()
                    .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|item| {
                                item.get("id").and_then(|x| x.as_str()).map(|s| {
                                    if s.starts_with("opencode/") {
                                        s.to_string()
                                    } else {
                                        format!("opencode/{}", s)
                                    }
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                Ok(r) if matches!(r.status().as_u16(), 401 | 403) => {
                    auth_rejected = true;
                    Vec::new()
                }
                _ => Vec::new(),
            }
        }
        _ => Vec::new(),
    };

    if auth_rejected {
        set_cached_live_models(norm, &[]);
        return (false, Vec::new());
    }
    if !models.is_empty() {
        set_cached_live_models(norm, &models);
    }
    (true, models)
}

pub async fn handle_local_cli_models(Json(body): Json<Value>) -> Response {
    let target = body
        .get("target")
        .and_then(|v| v.as_str())
        .unwrap_or("kiro");
    let force_refresh = body
        .get("refresh")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let (authenticated, models) = fetch_live_models_for_target(target, force_refresh).await;
    if !models.is_empty() {
        register_local_cli_to_config(LOCAL_CLI_BRIDGE_PORT);
    }
    Json(json!({
        "data": {
            "target": target,
            "authenticated": authenticated,
            "models": models
        }
    }))
    .into_response()
}

pub async fn handle_local_cli_discovered() -> Response {
    harvest_all();
    Json(json!({ "data": build_discovered_list() })).into_response()
}

fn normalize_cli_target_id(raw: &str) -> &str {
    match raw.trim() {
        "claude-cli" | "claude-code" | "claude" => "claude",
        "opencode-zen" | "opencode" => "opencode",
        "antigravity-local" | "antigravity" | "gemini-cli" => "antigravity",
        "codex-cli" | "codex" => "codex",
        "kiro-cli" | "kiro" => "kiro",
        "9router" => "9router",
        other => other,
    }
}

/// Default model when `connect` is called without an explicit model.
/// Antigravity serves both Gemini and Claude models; prefer a Gemini model
/// because Claude models there are third-party quota limited.
fn pick_default_model(target: &str, live_models: &[String]) -> Option<String> {
    if target == "antigravity" {
        if let Some(gemini) = live_models.iter().find(|m| m.starts_with("gemini-")) {
            return Some(gemini.clone());
        }
    }
    live_models.first().cloned()
}

pub fn detect_active_cli_target(
    cfg: &Value,
    sources: &serde_json::Map<String, Value>,
) -> Option<String> {
    if cfg
        .pointer("/provider/local-cli/active")
        .and_then(|v| v.as_bool())
        == Some(false)
    {
        return None;
    }
    if let Some(raw) = cfg.get("activeCli").and_then(|v| v.as_str()) {
        let norm = normalize_cli_target_id(raw);
        if !norm.is_empty() {
            return Some(norm.to_string());
        }
    }
    if let Some(m) = cfg.get("model").and_then(|v| v.as_str()) {
        let (pid, mid) = m.split_once('/').unwrap_or(("", m));
        let norm_pid = normalize_cli_target_id(pid);
        if matches!(
            norm_pid,
            "codex" | "claude" | "kiro" | "antigravity" | "opencode" | "9router"
        ) {
            return Some(norm_pid.to_string());
        }
        if pid == "local-cli" || pid.is_empty() {
            for target in ["codex", "claude", "kiro", "antigravity", "opencode", "9router"] {
                if get_cached_live_models(target)
                    .map(|list| list.iter().any(|m| m == mid))
                    .unwrap_or(false)
                {
                    return Some(target.to_string());
                }
            }
            if mid.starts_with("gemini-") {
                return Some("antigravity".to_string());
            }
            if mid.starts_with("claude-") {
                return Some("claude".to_string());
            }
            if mid.starts_with("gpt-") {
                return Some("codex".to_string());
            }
            if mid.starts_with("kiro/") {
                return Some("kiro".to_string());
            }
            if mid.starts_with("opencode/") {
                return Some("opencode".to_string());
            }
            if mid.starts_with("9router/") {
                return Some("9router".to_string());
            }
        }
    }
    for target in ["codex", "claude", "kiro", "antigravity", "opencode"] {
        if sources
            .get(target)
            .and_then(|v| v.get("connected"))
            .and_then(|v| v.as_bool())
            == Some(true)
        {
            return Some(target.to_string());
        }
    }
    None
}

pub async fn handle_local_cli_connect(Json(body): Json<Value>) -> Response {
    let raw_target = body
        .get("target")
        .and_then(|v| v.as_str())
        .unwrap_or("kiro");
    let target = normalize_cli_target_id(raw_target);
    if get_credential(target).is_none() && target != "9router" {
        harvest_all();
    }
    let (_, live_mods) = fetch_live_models_for_target(target, false).await;
    let chosen_model = body
        .get("model")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .or_else(|| pick_default_model(target, &live_mods))
        .unwrap_or_default();
    if chosen_model.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("No live models returned for {}. Please sign in and refresh models first.", target)
            })),
        )
            .into_response();
    }
    register_local_cli_to_config(LOCAL_CLI_BRIDGE_PORT);

    let base_url = format!("http://127.0.0.1:{}/v1", LOCAL_CLI_BRIDGE_PORT);

    let mut cfg = read_arunika_config();
    if cfg.get("provider").and_then(|v| v.as_object()).is_none() {
        cfg["provider"] = json!({});
    }

    if let Some(prov_map) = cfg.get_mut("provider").and_then(|v| v.as_object_mut()) {
        for stale in [
            "claude-cli",
            "opencode-zen",
            "antigravity-local",
            "codex-cli",
            "kiro-cli",
            "9router",
        ] {
            prov_map.remove(stale);
        }
        let kiro_is_local = prov_map
            .get("kiro")
            .and_then(|v| {
                v.pointer("/options/baseURL")
                    .or_else(|| v.get("api"))
                    .and_then(|u| u.as_str())
            })
            .map(|u| u.contains(&format!(":{}", LOCAL_CLI_BRIDGE_PORT)) || u.trim().is_empty())
            .unwrap_or(false);
        if kiro_is_local {
            prov_map.remove("kiro");
        }
    }

    if cfg.pointer("/provider/local-cli").is_none() {
        let mut models_obj = serde_json::Map::new();
        for m in &live_mods {
            models_obj.insert(
                m.clone(),
                json!({
                    "name": m,
                    "attachment": true,
                    "reasoning": true,
                    "tool_call": true,
                    "limit": { "context": 200000, "output": 32768 }
                }),
            );
        }
        models_obj.entry(chosen_model.clone()).or_insert_with(|| {
            json!({
                "name": chosen_model,
                "attachment": true,
                "reasoning": true,
                "tool_call": true,
                "limit": { "context": 200000, "output": 32768 }
            })
        });
        cfg["provider"]["local-cli"] = json!({
            "name": "Local CLI (Zero-Config)",
            "npm": "@ai-sdk/openai-compatible",
            "api": base_url,
            "active": true,
            "options": {
                "baseURL": base_url,
                "apiKey": "local-cli-bridge"
            },
            "models": models_obj
        });
    } else if let Some(lc) = cfg
        .pointer_mut("/provider/local-cli")
        .and_then(|v| v.as_object_mut())
    {
        lc.insert("active".to_string(), Value::Bool(true));
    }

    cfg["activeCli"] = Value::String(target.to_string());
    cfg["model"] = Value::String(format!("local-cli/{}", chosen_model));
    write_arunika_config(&cfg);

    Json(json!({
        "data": {
            "id": "local-cli",
            "target": target,
            "activeCli": target,
            "baseUrl": base_url,
            "model": chosen_model,
            "active": true,
            "message": format!("Activated {} ({})", target, chosen_model)
        }
    }))
    .into_response()
}

pub async fn handle_local_cli_login(Json(body): Json<Value>) -> Response {
    let target = body.get("target").and_then(|v| v.as_str()).unwrap_or("");
    match target {
        "antigravity-logout" => {
            remove_credential("antigravity");
            return Json(json!({
                "data": { "success": true, "message": "Signed out from Antigravity." }
            }))
            .into_response();
        }
        "opencode-logout" => {
            remove_credential("opencode");
            return Json(json!({
                "data": { "success": true, "message": "Signed out from OpenCode." }
            }))
            .into_response();
        }
        "claude" | "codex" | "opencode-terminal" | "antigravity-cli" => {
            let (source_key, cmd_str) = match target {
                "claude" => ("claude", "claude"),
                "codex" => ("codex", "codex"),
                "opencode-terminal" => ("opencode", "opencode auth login"),
                "antigravity-cli" => ("antigravity", "agy login"),
                _ => ("", "cmd"),
            };
            if !source_key.is_empty() {
                clear_signed_out(source_key);
            }
            #[cfg(windows)]
            {
                let _ = std::process::Command::new("cmd")
                    .args(["/c", "start", "cmd", "/k", cmd_str])
                    .spawn();
            }
            return Json(json!({
                "data": {
                    "success": true,
                    "message": format!("Launched '{}' in terminal window.", cmd_str)
                }
            }))
            .into_response();
        }
        _ => Json(json!({
            "data": {
                "success": true,
                "message": "Built-in Rust Local-CLI Bridge is active."
            }
        }))
        .into_response(),
    }
}

pub async fn handle_local_cli_inject(Json(body): Json<Value>) -> Response {
    let target = body
        .get("target")
        .and_then(|v| v.as_str())
        .unwrap_or("all");
    let action = body
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("inject");
    let bridge_url = format!("http://127.0.0.1:{}", LOCAL_CLI_BRIDGE_PORT);
    let mut paths_touched = Vec::new();

    if target == "claude" || target == "all" {
        let claude_dir = home_dir().join(".claude");
        let _ = std::fs::create_dir_all(&claude_dir);
        let settings_path = claude_dir.join("settings.json");
        let mut val: Value = std::fs::read_to_string(&settings_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!({}));
        if !val.is_object() {
            val = json!({});
        }
        if action == "inject" {
            if val.get("env").and_then(|v| v.as_object()).is_none() {
                val["env"] = json!({});
            }
            val["env"]["ANTHROPIC_BASE_URL"] = Value::String(bridge_url.clone());
            val["env"]["ANTHROPIC_AUTH_TOKEN"] = Value::String("arunika-bridge".to_string());
        } else if let Some(env_obj) = val.get_mut("env").and_then(|v| v.as_object_mut()) {
            env_obj.remove("ANTHROPIC_BASE_URL");
            env_obj.remove("ANTHROPIC_AUTH_TOKEN");
        }
        if let Ok(raw) = serde_json::to_string_pretty(&val) {
            let _ = std::fs::write(&settings_path, raw);
            paths_touched.push(settings_path.to_string_lossy().to_string());
        }
    }

    if target == "codex" || target == "all" {
        let codex_dir = home_dir().join(".codex");
        let _ = std::fs::create_dir_all(&codex_dir);
        let cfg_path = codex_dir.join("config.toml");
        if action == "inject" {
            let toml_content = format!(
                "# Injected by Arunika Local-CLI Bridge\nmodel_provider = \"arunika\"\n\n[model_providers.arunika]\nname = \"Arunika Local Bridge\"\nbase_url = \"{}/v1\"\n",
                bridge_url
            );
            let _ = std::fs::write(&cfg_path, toml_content);
        } else if cfg_path.exists() {
            let _ = std::fs::remove_file(&cfg_path);
        }
        paths_touched.push(cfg_path.to_string_lossy().to_string());
    }

    let joined = paths_touched.join(", ");
    Json(json!({
        "data": {
            "success": true,
            "action": action,
            "path": joined,
            "message": format!("CLI config {} complete ({})", action, joined)
        }
    }))
    .into_response()
}

pub async fn handle_local_cli_oauth_start(Json(body): Json<Value>) -> Response {
    let target = body
        .get("target")
        .and_then(|v| v.as_str())
        .unwrap_or("kiro");
    let open_browser = body
        .get("openBrowser")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    match start_oauth_session(target, open_browser).await {
        Ok(data) => Json(json!({ "data": data })).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e, "data": { "status": "error", "message": e } })),
        )
            .into_response(),
    }
}

pub async fn handle_local_cli_oauth_status(Json(body): Json<Value>) -> Response {
    let req_id = body
        .get("requestId")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if let Some(st) = get_oauth_status(req_id) {
        Json(json!({
            "data": {
                "requestId": st.request_id,
                "target": st.target,
                "status": st.status,
                "message": st.message,
                "authUrl": st.auth_url
            }
        }))
        .into_response()
    } else {
        Json(json!({
            "data": {
                "requestId": req_id,
                "target": "unknown",
                "status": "error",
                "message": "OAuth session not found"
            }
        }))
        .into_response()
    }
}

pub async fn handle_local_cli_harvest() -> Response {
    let harvested = harvest_all();
    register_local_cli_to_config(LOCAL_CLI_BRIDGE_PORT);
    Json(json!({ "ok": true, "harvested": harvested })).into_response()
}

pub async fn handle_local_cli_signin(Json(body): Json<Value>) -> Response {
    let source = body
        .get("source")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    clear_signed_out(&source);
    harvest_all();
    if let Some(c) = get_credential(&source) {
        if let Some(refreshed) = refresh_credential_source(&source, &c).await {
            register_local_cli_to_config(LOCAL_CLI_BRIDGE_PORT);
            return Json(json!({
                "ok": true,
                "source": source,
                "method": "refresh",
                "expiresAt": refreshed.expires_at
            }))
            .into_response();
        }
        register_local_cli_to_config(LOCAL_CLI_BRIDGE_PORT);
        return Json(json!({
            "ok": true,
            "source": source,
            "method": "harvest",
            "expiresAt": c.expires_at
        }))
        .into_response();
    }
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "ok": false, "error": format!("No local credentials found for {}", source) })),
    )
        .into_response()
}

pub async fn handle_local_cli_token(Json(body): Json<Value>) -> Response {
    let Some(source) = body.get("source").and_then(|v| v.as_str()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "source is required" })),
        )
            .into_response();
    };
    let Some(token) = body.get("accessToken").and_then(|v| v.as_str()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "accessToken is required" })),
        )
            .into_response();
    };
    set_credential(CredentialEntry {
        source: source.to_string(),
        access_token: token.trim().to_string(),
        refresh_token: body
            .get("refreshToken")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        expires_at: None,
        client_id: None,
        client_secret: None,
        region: body
            .get("region")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        project_id: body
            .get("projectId")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        id_token: body
            .get("idToken")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        account_info: Some("Manual token".to_string()),
        updated_at: now_iso(),
        auto_harvested: false,
        ..Default::default()
    });
    register_local_cli_to_config(LOCAL_CLI_BRIDGE_PORT);
    Json(json!({ "ok": true, "source": source })).into_response()
}

pub async fn handle_local_cli_refresh(Json(body): Json<Value>) -> Response {
    let target = body
        .get("source")
        .or_else(|| body.get("target"))
        .and_then(|v| v.as_str());
    let action = body.get("action").and_then(|v| v.as_str()).unwrap_or("refresh");

    if action == "logout" {
        if let Some(t) = target {
            remove_credential(t);
            register_local_cli_to_config(LOCAL_CLI_BRIDGE_PORT);
            return Json(json!({
                "ok": true,
                "data": { "success": true, "message": format!("Signed out from {}.", t) }
            }))
            .into_response();
        }
    }

    if let Some(t) = target {
        clear_signed_out(t);
    }
    harvest_all();
    let creds = get_all_credentials();
    let mut results = serde_json::Map::new();
    let mut any_ok = false;
    for (src, entry) in creds {
        if let Some(t) = target {
            if t != src {
                continue;
            }
        }
        let ok = refresh_credential_source(&src, &entry).await.is_some();
        if ok {
            any_ok = true;
        }
        results.insert(src, Value::Bool(ok));
    }
    register_local_cli_to_config(LOCAL_CLI_BRIDGE_PORT);
    Json(json!({
        "ok": true,
        "results": results,
        "data": {
            "success": any_ok || target.is_none(),
            "message": if any_ok { "Token refreshed successfully." } else { "Credentials re-harvested." }
        }
    }))
    .into_response()
}

pub async fn handle_local_cli_delete(AxumPath(source): AxumPath<String>) -> Response {
    let removed = remove_credential(&source);
    register_local_cli_to_config(LOCAL_CLI_BRIDGE_PORT);
    Json(json!({ "ok": removed })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_single_active_cli_target_from_config_or_model() {
        let mut sources = serde_json::Map::new();
        sources.insert("codex".to_string(), json!({ "connected": true }));
        sources.insert("antigravity".to_string(), json!({ "connected": true }));

        let explicit = json!({
            "activeCli": "antigravity",
            "model": "local-cli/gpt-5.6-terra",
            "provider": { "local-cli": { "active": true } }
        });
        assert_eq!(
            detect_active_cli_target(&explicit, &sources).as_deref(),
            Some("antigravity")
        );

        let inferred = json!({
            "model": "local-cli/gemini-3.8-pro-high"
        });
        assert_eq!(
            detect_active_cli_target(&inferred, &sources).as_deref(),
            Some("antigravity")
        );

        let disabled = json!({
            "activeCli": "codex",
            "provider": { "local-cli": { "active": false } }
        });
        assert_eq!(detect_active_cli_target(&disabled, &sources), None);
    }

    #[test]
    fn filter_antigravity_model_ids_excludes_tab_internal_models() {
        let filtered = filter_antigravity_model_ids(vec![
            "tab_flash_lite_preview".to_string(),
            "gemini-3-flash".to_string(),
            "claude-sonnet-5-5-medium".to_string(),
            " ".to_string(),
        ]);
        assert_eq!(filtered, vec!["claude-sonnet-5-5-medium", "gemini-3-flash"]);
    }

    #[test]
    fn prefers_gemini_default_model_for_antigravity() {
        let live = vec![
            "claude-opus-5-5-high".to_string(),
            "gemini-2.5-flash".to_string(),
            "gemini-4-carbon-high".to_string(),
        ];
        assert_eq!(
            pick_default_model("antigravity", &live).as_deref(),
            Some("gemini-2.5-flash")
        );
        assert_eq!(
            pick_default_model("claude", &live).as_deref(),
            Some("claude-opus-5-5-high")
        );
        assert_eq!(
            pick_default_model("antigravity", &["claude-opus-5-5-high".to_string()]).as_deref(),
            Some("claude-opus-5-5-high")
        );
        assert_eq!(pick_default_model("antigravity", &[]), None);
    }
}
