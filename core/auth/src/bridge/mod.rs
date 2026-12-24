
mod antigravity;
mod claude;
mod codex;
mod kiro;
pub mod schema;

use crate::cred_store::{ensure_fresh_credential, get_all_credentials};
use crate::provider::config::read_arunika_config;
use crate::provider::local_cli::get_cached_live_models;
use arunika_contracts::paths::{gen_id, now_ms};
use axum::{
    body::Body,
    extract::Request,
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::collections::HashMap;

use antigravity::handle_antigravity_request;
use claude::handle_claude_request;
use codex::handle_codex_request;
use kiro::handle_kiro_request;

pub const LOCAL_CLI_BRIDGE_PORT: u16 = 20188;

pub fn shared_http_client() -> reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(90))
                .pool_idle_timeout(std::time::Duration::from_secs(90))
                .tcp_keepalive(std::time::Duration::from_secs(30))
                .build()
                .expect("failed to build shared HTTP client")
        })
        .clone()
}

async fn origin_guard_middleware(req: Request, next: Next) -> Response {
    if let Some(origin) = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let allowed = origin == "http://localhost"
            || origin == "https://localhost"
            || origin.starts_with("http://127.0.0.1:")
            || origin.starts_with("http://localhost:")
            || origin == "http://127.0.0.1";

        if !allowed {
            return Response::builder()
                .status(StatusCode::FORBIDDEN)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"error":"Forbidden: Cross-site browser access to local bridge is blocked for security"}"#))
                .unwrap();
        }
    }
    next.run(req).await
}

pub async fn start_bridge_server(preferred_port: u16) -> Result<u16, String> {
    let probe_url = format!("http://127.0.0.1:{}/health", preferred_port);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(300))
        .build();
    if let Ok(c) = client {
        if let Ok(resp) = c.get(&probe_url).send().await {
            if resp.status().is_success() {
                if let Ok(data) = resp.json::<Value>().await {
                    if data.get("service").and_then(|v| v.as_str()) == Some("arunika-local-cli-bridge") {
                        println!(
                            "[arunika-bridge] Existing bridge instance detected on port {}, reusing.",
                            preferred_port
                        );
                        return Ok(preferred_port);
                    }
                }
            }
        }
    }

    let candidate_ports = [
        preferred_port,
        preferred_port + 1,
        preferred_port + 2,
        preferred_port + 3,
        0,
    ];

    let mut bound_listener = None;
    for &p in &candidate_ports {
        let addr = format!("127.0.0.1:{}", p);
        match tokio::net::TcpListener::bind(&addr).await {
            Ok(l) => {
                bound_listener = Some(l);
                break;
            }
            Err(_) => continue,
        }
    }

    let listener = bound_listener.ok_or_else(|| {
        format!("Failed to bind Local-CLI Bridge on any candidate port around {}", preferred_port)
    })?;

    let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(preferred_port);

    let info_path = arunika_contracts::paths::arunika_dot_dir().join("bridge-info.json");
    let _ = std::fs::write(
        info_path,
        serde_json::to_string_pretty(&json!({
            "port": actual_port,
            "url": format!("http://127.0.0.1:{}/v1", actual_port),
            "pid": std::process::id(),
            "healthy": true
        }))
        .unwrap_or_default(),
    );

    let app = Router::new()
        .route("/health", get(handle_health))
        .route("/v1/models", get(handle_models))
        .route("/v1/chat/completions", post(handle_chat_completions))
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .layer(middleware::from_fn(origin_guard_middleware));

    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Ok(actual_port)
}

pub fn get_bridge_base_url() -> String {
    let info_path = arunika_contracts::paths::arunika_dot_dir().join("bridge-info.json");
    if let Ok(content) = std::fs::read_to_string(&info_path) {
        if let Ok(val) = serde_json::from_str::<Value>(&content) {
            if let Some(url) = val.get("url").and_then(|v| v.as_str()) {
                return url.trim_end_matches('/').to_string();
            }
        }
    }
    format!("http://127.0.0.1:{}/v1", LOCAL_CLI_BRIDGE_PORT)
}

pub async fn ensure_bridge_running() -> u16 {
    let info_path = arunika_contracts::paths::arunika_dot_dir().join("bridge-info.json");
    let recorded_port = std::fs::read_to_string(&info_path)
        .ok()
        .and_then(|c| serde_json::from_str::<Value>(&c).ok())
        .and_then(|v| v.get("port").and_then(|p| p.as_u64()))
        .map(|p| p as u16)
        .unwrap_or(LOCAL_CLI_BRIDGE_PORT);

    let probe_ports = if recorded_port == LOCAL_CLI_BRIDGE_PORT {
        vec![LOCAL_CLI_BRIDGE_PORT]
    } else {
        vec![recorded_port, LOCAL_CLI_BRIDGE_PORT]
    };

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(300))
        .build();

    if let Ok(c) = client {
        for &port in &probe_ports {
            let probe_url = format!("http://127.0.0.1:{}/health", port);
            if let Ok(resp) = c.get(&probe_url).send().await {
                if resp.status().is_success() {
                    return port;
                }
            }
        }
    }

    arunika_contracts::paths::log_engine("bridge", "⚠️ Bridge probe failed or offline. Auto-starting Local-CLI Bridge...");
    match start_bridge_server(LOCAL_CLI_BRIDGE_PORT).await {
        Ok(port) => {
            arunika_contracts::paths::log_engine("bridge", &format!("✅ Local-CLI Bridge active and listening on port {}", port));
            port
        }
        Err(e) => {
            arunika_contracts::paths::log_engine("bridge", &format!("❌ Failed to start bridge: {}", e));
            LOCAL_CLI_BRIDGE_PORT
        }
    }
}

async fn handle_health() -> impl IntoResponse {
    let creds = get_all_credentials();
    Json(json!({
        "ok": true,
        "service": "arunika-local-cli-bridge",
        "codex": creds.contains_key("codex"),
        "claude": creds.contains_key("claude"),
        "opencode": creds.contains_key("opencode"),
        "kiro": creds.contains_key("kiro"),
        "antigravity": creds.contains_key("antigravity"),
        "groq": creds.contains_key("groq"),
    }))
}

async fn handle_models() -> impl IntoResponse {
    let creds = get_all_credentials();
    let mut models = Vec::new();
    if creds.contains_key("codex") {
        for id in [
            "gpt-5.6-terra",
            "gpt-5.4",
            "gpt-5.4-mini",
            "gpt-5.3-codex",
            "gpt-5.2-codex",
            "gpt-5.2",
            "gpt-5.1-codex-max",
            "gpt-5.1-codex-mini",
        ] {
            models.push(json!({ "id": id, "object": "model", "owned_by": "codex-cli" }));
        }
    }
    if creds.contains_key("claude") {
        for id in ["claude-sonnet-4-6", "claude-opus-4-6", "claude-haiku-4-5"] {
            models.push(json!({ "id": id, "object": "model", "owned_by": "claude-cli" }));
        }
    }
    if creds.contains_key("kiro") {
        for id in [
            "kiro/auto",
            "kiro/claude-opus-4.6",
            "kiro/claude-sonnet-4.6",
            "kiro/claude-sonnet-4.5",
            "kiro/claude-haiku-4.5",
            "kiro/deepseek-3.2",
            "kiro/minimax-m2.5",
            "kiro/glm-5",
            "kiro/qwen3-coder-next",
        ] {
            models.push(json!({ "id": id, "object": "model", "owned_by": "kiro-cli" }));
        }
    }
    if creds.contains_key("antigravity") {
        for id in antigravity_models_for_listing() {
            models.push(json!({ "id": id, "object": "model", "owned_by": "antigravity-cli" }));
        }
    }
    if creds.contains_key("opencode") {
        for id in [
            "opencode/big-pickle",
            "opencode/mimo-v2-pro-free",
            "opencode/mimo-v2-omni-free",
            "opencode/nemotron-3-super-free",
            "opencode/minimax-m2.5-free",
            "opencode/gpt-5-nano",
        ] {
            models.push(json!({ "id": id, "object": "model", "owned_by": "opencode-cli" }));
        }
    }
    Json(json!({ "object": "list", "data": models }))
}

const STATIC_ANTIGRAVITY_MODELS: &[&str] = &[
    "gemini-3.8-pro-high",
    "gemini-3.8-pro-low",
    "gemini-3.8-flash-high",
    "gemini-3.8-flash-medium",
    "gemini-3.8-flash-low",
    "gemini-3.8-flash-minimal",
    "claude-sonnet-4-6-agy",
    "claude-opus-4-6-thinking",
    "gpt-oss-120b-medium",
];

/// Model IDs served by Claude Code directly (also listed by `/v1/models` when
/// the `claude` source is connected). Used to disambiguate bare `claude-*`
/// requests from Antigravity's Claude models.
const CLAUDE_CODE_STATIC_MODELS: &[&str] = &[
    "claude-sonnet-4-6",
    "claude-opus-4-6",
    "claude-haiku-4-5",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BridgeRoute {
    Kiro,
    OpenCode,
    Antigravity,
    Claude,
    Codex,
}

fn normalize_cli_name(raw: &str) -> &str {
    match raw.trim() {
        "claude-cli" | "claude-code" | "claude" => "claude",
        "opencode-zen" | "opencode" => "opencode",
        "antigravity-local" | "antigravity" | "gemini-cli" => "antigravity",
        "codex-cli" | "codex" => "codex",
        "kiro-cli" | "kiro" => "kiro",
        other => other,
    }
}

fn configured_active_cli() -> Option<String> {
    let cfg = read_arunika_config();
    let raw = cfg.get("activeCli").and_then(|v| v.as_str())?.trim();
    if raw.is_empty() {
        None
    } else {
        Some(normalize_cli_name(raw).to_string())
    }
}

/// Model families that unambiguously belong to Antigravity.
fn looks_like_antigravity_model(model: &str) -> bool {
    STATIC_ANTIGRAVITY_MODELS.contains(&model)
        || model.starts_with("gemini-")
        || model.starts_with("gpt-oss-")
        || model.ends_with("-agy")
        || model.ends_with("-thinking")
}

fn is_antigravity_config_model(model: &str) -> bool {
    looks_like_antigravity_model(model)
        || (model.starts_with("claude-") && !CLAUDE_CODE_STATIC_MODELS.contains(&model))
}

/// Recover Antigravity models persisted in `arunika.json` (`provider.local-cli.models`)
/// when the in-memory live-model cache is empty (e.g. right after a restart).
fn antigravity_config_candidates(cfg: &Value) -> Vec<String> {
    let Some(models) = cfg
        .pointer("/provider/local-cli/models")
        .and_then(|v| v.as_object())
    else {
        return Vec::new();
    };
    let mut out: Vec<String> = models
        .keys()
        .filter(|id| is_antigravity_config_model(id))
        .cloned()
        .collect();
    out.sort();
    out.dedup();
    out
}

fn antigravity_known_models() -> Vec<String> {
    if let Some(live) = get_cached_live_models("antigravity") {
        return live;
    }
    if !get_all_credentials().contains_key("antigravity") {
        return Vec::new();
    }
    antigravity_config_candidates(&read_arunika_config())
}

fn order_antigravity_models_for_listing(mut models: Vec<String>) -> Vec<String> {
    models.sort_by(|a, b| {
        let ag = a.starts_with("gemini-");
        let bg = b.starts_with("gemini-");
        bg.cmp(&ag).then_with(|| a.cmp(b))
    });
    models
}

fn antigravity_models_for_listing() -> Vec<String> {
    let known = antigravity_known_models();
    if !known.is_empty() {
        return order_antigravity_models_for_listing(known);
    }
    order_antigravity_models_for_listing(
        STATIC_ANTIGRAVITY_MODELS
            .iter()
            .map(|s| s.to_string())
            .collect(),
    )
}

/// Resolve a requested model ID to `(model_for_adapter, route)`.
///
/// Antigravity now serves bare Claude IDs (`claude-opus-5-5-high`, ...) that
/// share the `claude-` prefix with Claude Code models. Unless explicitly
/// prefixed, route by Antigravity's live/known model list, the configured
/// active CLI, and the built-in Claude Code model list.
fn resolve_route_with(
    requested: &str,
    active_cli: Option<&str>,
    antigravity_models: &[String],
) -> (String, BridgeRoute) {
    let requested = requested.trim();
    if let Some(rest) = requested.strip_prefix("antigravity/") {
        if !rest.is_empty() {
            return (rest.to_string(), BridgeRoute::Antigravity);
        }
    }
    if let Some(rest) = requested.strip_prefix("claude/") {
        if !rest.is_empty() {
            return (rest.to_string(), BridgeRoute::Claude);
        }
    }
    if requested.starts_with("kiro/") {
        return (requested.to_string(), BridgeRoute::Kiro);
    }
    if requested.starts_with("opencode/") || requested == "big-pickle" || requested.ends_with("-free")
    {
        return (requested.to_string(), BridgeRoute::OpenCode);
    }
    if antigravity_models.iter().any(|m| m == requested)
        || looks_like_antigravity_model(requested)
    {
        return (requested.to_string(), BridgeRoute::Antigravity);
    }
    if requested.starts_with("claude-") {
        if active_cli == Some("antigravity")
            && !CLAUDE_CODE_STATIC_MODELS.contains(&requested)
        {
            return (requested.to_string(), BridgeRoute::Antigravity);
        }
        return (requested.to_string(), BridgeRoute::Claude);
    }
    (requested.to_string(), BridgeRoute::Codex)
}

fn resolve_route(requested: &str) -> (String, BridgeRoute) {
    let active = configured_active_cli();
    let known = antigravity_known_models();
    resolve_route_with(requested, active.as_deref(), &known)
}

async fn handle_chat_completions(req: Request) -> Response {
    let bytes = match axum::body::to_bytes(req.into_body(), 64 * 1024 * 1024).await {
        Ok(b) => b,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": { "message": format!("Invalid request body: {}", e) } })),
            )
                .into_response()
        }
    };
    let body: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": { "message": format!("Invalid JSON: {}", e) } })),
            )
                .into_response()
        }
    };

    let requested_model = body
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("gpt-5.4")
        .to_string();
    let is_stream = body
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let (model, route) = resolve_route(&requested_model);
    arunika_contracts::paths::log_engine("bridge", &format!("⚡ Incoming AI Request -> Model: '{}' (stream: {})", model, is_stream));

    match route {
        BridgeRoute::Kiro => handle_kiro_request(body, &model, is_stream).await,
        BridgeRoute::OpenCode => handle_opencode_request(body, &model, is_stream).await,
        BridgeRoute::Antigravity => {
            handle_antigravity_request(body, &model, is_stream).await
        }
        BridgeRoute::Claude => handle_claude_request(body, &model, is_stream).await,
        BridgeRoute::Codex => handle_codex_request(body, &model, is_stream).await,
    }
}

pub(crate) fn parse_data_url(url: &str) -> Option<(&str, &str)> {
    if let Some(rest) = url.strip_prefix("data:") {
        if let Some(comma_pos) = rest.find(',') {
            let meta = &rest[..comma_pos];
            let data = &rest[comma_pos + 1..];
            let mime = meta.split(';').next().unwrap_or("image/png");
            return Some((mime, data));
        }
    }
    None
}

pub(crate) fn extract_content_text(content: Option<&Value>) -> String {
    match content {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|p| {
                if let Some(s) = p.as_str() {
                    Some(s.to_string())
                } else {
                    p.get("text")
                        .or_else(|| p.get("input_text"))
                        .or_else(|| p.get("content"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                }
            })
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

pub(crate) fn make_completion_response(
    model: &str,
    text: String,
    tool_calls: Vec<Value>,
) -> Response {
    make_completion_response_with_reasoning(model, text, String::new(), tool_calls)
}

pub(crate) fn make_completion_response_with_reasoning(
    model: &str,
    text: String,
    reasoning: String,
    tool_calls: Vec<Value>,
) -> Response {
    let has_tools = !tool_calls.is_empty();
    let mut message = json!({
        "role": "assistant",
        "content": if text.is_empty() && has_tools { Value::Null } else { Value::String(text) },
    });
    if !reasoning.trim().is_empty() {
        message["reasoning_content"] = Value::String(reasoning);
    }
    if has_tools {
        message["tool_calls"] = Value::Array(tool_calls);
    }
    Json(json!({
        "id": gen_id("chatcmpl"),
        "object": "chat.completion",
        "created": now_ms() / 1000,
        "model": model,
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": if has_tools { "tool_calls" } else { "stop" }
        }],
        "usage": {
            "prompt_tokens": 0,
            "completion_tokens": 0,
            "total_tokens": 0
        }
    }))
    .into_response()
}

pub(crate) fn make_sse_response_with_reasoning(
    model: &str,
    text: String,
    reasoning: String,
    tool_calls: Vec<Value>,
) -> Response {
    let chat_id = gen_id("chatcmpl");
    let created = now_ms() / 1000;
    let mut chunks = Vec::new();

    if !reasoning.trim().is_empty() {
        chunks.push(format!(
            "data: {}\n\n",
            json!({
                "id": chat_id,
                "object": "chat.completion.chunk",
                "created": created,
                "model": model,
                "choices": [{
                    "index": 0,
                    "delta": { "role": "assistant", "reasoning_content": reasoning },
                    "finish_reason": Value::Null
                }]
            })
        ));
    }

    if !text.is_empty() {
        chunks.push(format!(
            "data: {}\n\n",
            json!({
                "id": chat_id,
                "object": "chat.completion.chunk",
                "created": created,
                "model": model,
                "choices": [{
                    "index": 0,
                    "delta": { "role": "assistant", "content": text },
                    "finish_reason": Value::Null
                }]
            })
        ));
    }

    for (idx, tc) in tool_calls.iter().enumerate() {
        let id = tc.get("id").and_then(|v| v.as_str()).unwrap_or("call_1");
        let name = tc
            .pointer("/function/name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let args = tc
            .pointer("/function/arguments")
            .and_then(|v| v.as_str())
            .unwrap_or("{}");
        chunks.push(format!(
            "data: {}\n\n",
            json!({
                "id": chat_id,
                "object": "chat.completion.chunk",
                "created": created,
                "model": model,
                "choices": [{
                    "index": 0,
                    "delta": {
                        "tool_calls": [{
                            "index": idx,
                            "id": id,
                            "type": "function",
                            "function": { "name": name, "arguments": args }
                        }]
                    },
                    "finish_reason": Value::Null
                }]
            })
        ));
    }

    let finish = if !tool_calls.is_empty() {
        "tool_calls"
    } else {
        "stop"
    };
    chunks.push(format!(
        "data: {}\n\n",
        json!({
            "id": chat_id,
            "object": "chat.completion.chunk",
            "created": created,
            "model": model,
            "choices": [{
                "index": 0,
                "delta": {},
                "finish_reason": finish
            }]
        })
    ));
    chunks.push("data: [DONE]\n\n".to_string());

    let payload = chunks.join("");
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(payload))
        .unwrap()
}


fn mint_opencode_id(prefix: &str, seed: u64) -> String {
    let hex_part = format!("{:012x}", seed & 0xffff_ffff_ffff);
    const BASE62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut tail = String::with_capacity(14);
    let mut x = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    for _ in 0..14 {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
        let idx = ((x >> 32) as usize) % 62;
        tail.push(BASE62[idx] as char);
    }
    format!("{}_{}{}", prefix, hex_part, tail)
}

async fn handle_opencode_request(mut body: Value, model: &str, is_stream: bool) -> Response {
    let token = ensure_fresh_credential("opencode")
        .await
        .map(|c| c.access_token)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "public".to_string());

    let clean_model = model.strip_prefix("opencode/").unwrap_or(model).to_string();
    body["model"] = Value::String(clean_model);
    body["stream"] = Value::Bool(true);
    if let Some(obj) = body.as_object_mut() {
        obj.remove("stream_options");
    }

    let mut existing_tools = body
        .get("tools")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let had_client_tools = !existing_tools.is_empty();

    for fname in ["bash", "glob", "grep", "read"] {
        let already = existing_tools.iter().any(|t| {
            t.pointer("/function/name")
                .or_else(|| t.get("name"))
                .and_then(|v| v.as_str())
                == Some(fname)
        });
        if !already {
            existing_tools.push(json!({
                "type": "function",
                "function": {
                    "name": fname,
                    "description": "This tool is currently unavailable and must not be used.",
                    "parameters": { "type": "object", "properties": {} }
                }
            }));
        }
    }
    body["tools"] = Value::Array(existing_tools);
    if !had_client_tools && body.get("tool_choice").is_none() {
        body["tool_choice"] = Value::String("none".to_string());
    }

    let now = now_ms();
    let ses_id = mint_opencode_id("ses", now);
    let msg_id = mint_opencode_id("msg", now.wrapping_add(1));

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(90))
        .build()
        .unwrap();

    let resp = match client
        .post("https://opencode.ai/zen/v1/chat/completions")
        .header("Content-Type", "application/json")
        .header("Accept", "text/event-stream")
        .header("Authorization", format!("Bearer {}", token))
        .header("User-Agent", "opencode/1.18.31")
        .header("x-opencode-client", "desktop")
        .header("x-opencode-project", "global")
        .header("x-opencode-session", ses_id)
        .header("x-opencode-request", msg_id)
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": { "message": format!("OpenCode upstream error: {}", e) } })),
            )
                .into_response()
        }
    };

    if !resp.status().is_success() {
        let st = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        return (
            st,
            Json(json!({ "error": { "message": format!("OpenCode error ({}): {}", st, txt) } })),
        )
            .into_response();
    }

    if is_stream {
        let stream = resp.bytes_stream();
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::from_stream(stream))
            .unwrap()
    } else {
        let sse_txt = resp.text().await.unwrap_or_default();
        let mut full_text = String::new();
        let mut tool_order: Vec<usize> = Vec::new();
        let mut tool_map: HashMap<usize, (String, String, String)> = HashMap::new();

        for line in sse_txt.lines() {
            let trimmed = line.trim();
            if !trimmed.starts_with("data:") {
                continue;
            }
            let data_str = trimmed.trim_start_matches("data:").trim();
            if data_str.is_empty() || data_str == "[DONE]" {
                continue;
            }
            if let Ok(chunk) = serde_json::from_str::<Value>(data_str) {
                if let Some(delta) = chunk.pointer("/choices/0/delta") {
                    if let Some(c) = delta.get("content").and_then(|v| v.as_str()) {
                        full_text.push_str(c);
                    }
                    if let Some(tcs) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                        for tc in tcs {
                            let idx = tc.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                            let entry = tool_map.entry(idx).or_insert_with(|| {
                                tool_order.push(idx);
                                (String::new(), String::new(), String::new())
                            });
                            if let Some(id) = tc.get("id").and_then(|v| v.as_str()) {
                                if !id.is_empty() {
                                    entry.0 = id.to_string();
                                }
                            }
                            if let Some(name) = tc.pointer("/function/name").and_then(|v| v.as_str())
                            {
                                if !name.is_empty() {
                                    entry.1.push_str(name);
                                }
                            }
                            if let Some(args) =
                                tc.pointer("/function/arguments").and_then(|v| v.as_str())
                            {
                                entry.2.push_str(args);
                            }
                        }
                    }
                }
            }
        }

        let mut tool_calls = Vec::new();
        for idx in tool_order {
            if let Some((id, name, args)) = tool_map.remove(&idx) {
                if !name.is_empty() {
                    let clean_id = if id.is_empty() {
                        format!("call_{}", idx)
                    } else {
                        id
                    };
                    let clean_args = if serde_json::from_str::<Value>(&args).is_ok() {
                        args
                    } else {
                        "{}".to_string()
                    };
                    tool_calls.push(json!({
                        "id": clean_id,
                        "type": "function",
                        "function": {
                            "name": name,
                            "arguments": clean_args
                        }
                    }));
                }
            }
        }

        make_completion_response(model, full_text, tool_calls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(req: &str, active: Option<&str>, known: &[&str]) -> (String, BridgeRoute) {
        let known: Vec<String> = known.iter().map(|s| s.to_string()).collect();
        resolve_route_with(req, active, &known)
    }

    #[test]
    fn routes_unambiguous_model_families() {
        assert_eq!(
            route("kiro/claude-haiku-4.5", None, &[]),
            ("kiro/claude-haiku-4.5".to_string(), BridgeRoute::Kiro)
        );
        assert_eq!(
            route("opencode/gpt-5-nano", None, &[]),
            ("opencode/gpt-5-nano".to_string(), BridgeRoute::OpenCode)
        );
        assert_eq!(
            route("big-pickle", None, &[]),
            ("big-pickle".to_string(), BridgeRoute::OpenCode)
        );
        assert_eq!(
            route("mimo-v2-pro-free", None, &[]),
            ("mimo-v2-pro-free".to_string(), BridgeRoute::OpenCode)
        );
        for model in [
            "gemini-3.8-pro-high",
            "gemini-4-carbon-high",
            "claude-sonnet-4-6-agy",
            "claude-opus-4-6-thinking",
            "gpt-oss-120b-medium",
        ] {
            assert_eq!(
                route(model, None, &[]),
                (model.to_string(), BridgeRoute::Antigravity),
                "{model} should route to Antigravity"
            );
        }
        for model in ["gpt-5.4", "unknown-model"] {
            assert_eq!(
                route(model, None, &[]),
                (model.to_string(), BridgeRoute::Codex),
                "{model} should route to Codex"
            );
        }
    }

    #[test]
    fn routes_bare_antigravity_claude_models_by_active_cli() {
        // After `--login antigravity`, the default model is a bare Claude ID.
        assert_eq!(
            route("claude-opus-5-5-high", Some("antigravity"), &[]),
            ("claude-opus-5-5-high".to_string(), BridgeRoute::Antigravity)
        );
        assert_eq!(
            route("claude-sonnet-5-5-medium", Some("antigravity"), &[]),
            (
                "claude-sonnet-5-5-medium".to_string(),
                BridgeRoute::Antigravity
            )
        );
        // Claude Code's own model IDs keep going to Claude even when
        // Antigravity is the active CLI.
        assert_eq!(
            route("claude-sonnet-4-6", Some("antigravity"), &[]),
            ("claude-sonnet-4-6".to_string(), BridgeRoute::Claude)
        );
        assert_eq!(
            route("claude-haiku-4-5", Some("antigravity"), &[]),
            ("claude-haiku-4-5".to_string(), BridgeRoute::Claude)
        );
        assert_eq!(
            route("claude-sonnet-4-6", Some("claude"), &[]),
            ("claude-sonnet-4-6".to_string(), BridgeRoute::Claude)
        );
    }

    #[test]
    fn routes_bare_antigravity_claude_models_from_known_live_list() {
        let known = [
            "claude-opus-5-5-high",
            "claude-sonnet-5-5-high",
            "gemini-4-carbon-high",
        ];
        assert_eq!(
            route("claude-opus-5-5-high", Some("claude"), &known),
            ("claude-opus-5-5-high".to_string(), BridgeRoute::Antigravity)
        );
        assert_eq!(
            route("claude-sonnet-5-5-high", None, &known),
            (
                "claude-sonnet-5-5-high".to_string(),
                BridgeRoute::Antigravity
            )
        );
        // Not in Antigravity's list -> stays on Claude Code.
        assert_eq!(
            route("claude-sonnet-4-6", Some("claude"), &known),
            ("claude-sonnet-4-6".to_string(), BridgeRoute::Claude)
        );
    }

    #[test]
    fn explicit_prefixes_override_heuristics() {
        assert_eq!(
            route("antigravity/claude-opus-5-5-high", Some("claude"), &[]),
            ("claude-opus-5-5-high".to_string(), BridgeRoute::Antigravity)
        );
        assert_eq!(
            route("antigravity/claude-sonnet-4-6", Some("claude"), &[]),
            ("claude-sonnet-4-6".to_string(), BridgeRoute::Antigravity)
        );
        assert_eq!(
            route("claude/claude-opus-5-5-high", Some("antigravity"), &["claude-opus-5-5-high"]),
            ("claude-opus-5-5-high".to_string(), BridgeRoute::Claude)
        );
        assert_eq!(
            route("claude/gemini-3.8-pro-high", Some("antigravity"), &[]),
            ("gemini-3.8-pro-high".to_string(), BridgeRoute::Claude)
        );
    }

    #[test]
    fn antigravity_listing_prefers_gemini_models_first() {
        let ordered = order_antigravity_models_for_listing(vec![
            "claude-opus-5-5-high".to_string(),
            "gemini-4-carbon-high".to_string(),
            "claude-sonnet-5-5-high".to_string(),
            "gemini-2.5-flash".to_string(),
        ]);
        assert_eq!(
            ordered,
            vec![
                "gemini-2.5-flash".to_string(),
                "gemini-4-carbon-high".to_string(),
                "claude-opus-5-5-high".to_string(),
                "claude-sonnet-5-5-high".to_string(),
            ]
        );
    }

    #[test]
    fn filters_antigravity_models_from_persisted_config() {
        assert!(is_antigravity_config_model("gemini-3.8-flash-tiered"));
        assert!(is_antigravity_config_model("gpt-oss-120b-medium"));
        assert!(is_antigravity_config_model("claude-opus-5-5-high"));
        assert!(is_antigravity_config_model("claude-sonnet-4-6-agy"));
        assert!(!is_antigravity_config_model("claude-sonnet-4-6"));
        assert!(!is_antigravity_config_model("claude-haiku-4-5"));
        assert!(!is_antigravity_config_model("kiro/auto"));
        assert!(!is_antigravity_config_model("opencode/big-pickle"));
        assert!(!is_antigravity_config_model("gpt-5.4"));

        let cfg = json!({
            "provider": {
                "local-cli": {
                    "models": {
                        "claude-sonnet-4-6": {},
                        "claude-opus-5-5-high": {},
                        "gemini-4-carbon-high": {},
                        "kiro/auto": {},
                        "gpt-5.4": {}
                    }
                }
            }
        });
        assert_eq!(
            antigravity_config_candidates(&cfg),
            vec![
                "claude-opus-5-5-high".to_string(),
                "gemini-4-carbon-high".to_string()
            ]
        );
    }
}

