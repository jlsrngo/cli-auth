use axum::{
    body::Body,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use bytes::Bytes;
use futures_util::{stream, StreamExt};
use serde_json::{json, Value};
use std::collections::VecDeque;

use super::extract_content_text;
use super::schema::normalize_openai_schema;
use crate::cred_store::{decode_jwt_payload, ensure_fresh_credential, refresh_credential_source};

fn normalize_codex_model(model: &str) -> &str {
    model.strip_prefix("codex/").unwrap_or(model)
}

fn build_codex_reasoning_config(body: &Value) -> Value {
    let raw = body
        .get("reasoning_effort")
        .or_else(|| body.pointer("/reasoning/effort"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase());
    let effort = match raw.as_deref() {
        Some("low") => "low",
        Some("medium") => "medium",
        Some("high") | Some("tiered") => "high",
        Some("xhigh") => "xhigh",
        _ => "medium",
    };
    json!({
        "effort": effort,
        "summary": "auto"
    })
}

enum CodexSseEvent {
    TextDelta(String),
    ReasoningDelta(String),
    ToolCall(Value),
}

fn parse_codex_sse_line(line: &str) -> Option<CodexSseEvent> {
    let trimmed = line.trim();
    if !trimmed.starts_with("data:") {
        return None;
    }
    let data_str = trimmed.trim_start_matches("data:").trim();
    if data_str.is_empty() || data_str == "[DONE]" {
        return None;
    }
    let evt = serde_json::from_str::<Value>(data_str).ok()?;
    let etype = evt.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if etype == "response.output_text.delta" {
        let d = evt.get("delta").and_then(|v| v.as_str())?;
        if !d.is_empty() {
            return Some(CodexSseEvent::TextDelta(d.to_string()));
        }
    } else if etype == "response.reasoning_summary_text.delta"
        || etype == "response.reasoning_text.delta"
    {
        let d = evt.get("delta").and_then(|v| v.as_str())?;
        if !d.is_empty() {
            return Some(CodexSseEvent::ReasoningDelta(d.to_string()));
        }
    } else if etype == "response.output_item.done" {
        if let Some(item) = evt.get("item") {
            if item.get("type").and_then(|v| v.as_str()) == Some("function_call") {
                let call_id = item
                    .get("call_id")
                    .or_else(|| item.get("id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("call_0");
                let name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("tool");
                let args = item
                    .get("arguments")
                    .and_then(|v| v.as_str())
                    .unwrap_or("{}");
                return Some(CodexSseEvent::ToolCall(json!({
                    "id": call_id,
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": args
                    }
                })));
            }
        }
    }
    None
}

fn format_openai_sse_chunk(chat_id: &str, created: u64, model: &str, delta: Value, finish: Value) -> Bytes {
    Bytes::from(format!(
        "data: {}\n\n",
        json!({
            "id": chat_id,
            "object": "chat.completion.chunk",
            "created": created,
            "model": model,
            "choices": [{
                "index": 0,
                "delta": delta,
                "finish_reason": finish
            }]
        })
    ))
}

fn stream_codex_response(model: String, resp: reqwest::Response) -> Response {
    struct StreamState<S> {
        upstream: S,
        buf: String,
        pending: VecDeque<Bytes>,
        model: String,
        chat_id: String,
        created: u64,
        tool_idx: usize,
        saw_tool: bool,
        finished: bool,
    }

    let state = StreamState {
        upstream: resp.bytes_stream(),
        buf: String::new(),
        pending: VecDeque::new(),
        model,
        chat_id: arunika_contracts::paths::gen_id("chatcmpl"),
        created: arunika_contracts::paths::now_ms() / 1000,
        tool_idx: 0,
        saw_tool: false,
        finished: false,
    };

    let body_stream = stream::unfold(state, |mut st| async move {
        loop {
            if let Some(chunk) = st.pending.pop_front() {
                return Some((Ok::<Bytes, std::io::Error>(chunk), st));
            }
            if st.finished {
                return None;
            }
            match st.upstream.next().await {
                Some(Ok(bytes)) => {
                    st.buf.push_str(&String::from_utf8_lossy(&bytes));
                    while let Some(nl) = st.buf.find('\n') {
                        let line = st.buf[..nl].to_string();
                        st.buf.drain(..=nl);
                        if let Some(ev) = parse_codex_sse_line(&line) {
                            match ev {
                                CodexSseEvent::TextDelta(d) => {
                                    st.pending.push_back(format_openai_sse_chunk(
                                        &st.chat_id,
                                        st.created,
                                        &st.model,
                                        json!({ "role": "assistant", "content": d }),
                                        Value::Null,
                                    ));
                                }
                                CodexSseEvent::ReasoningDelta(d) => {
                                    st.pending.push_back(format_openai_sse_chunk(
                                        &st.chat_id,
                                        st.created,
                                        &st.model,
                                        json!({ "role": "assistant", "reasoning_content": d }),
                                        Value::Null,
                                    ));
                                }
                                CodexSseEvent::ToolCall(tc) => {
                                    let idx = st.tool_idx;
                                    st.tool_idx += 1;
                                    st.saw_tool = true;
                                    st.pending.push_back(format_openai_sse_chunk(
                                        &st.chat_id,
                                        st.created,
                                        &st.model,
                                        json!({
                                            "tool_calls": [{
                                                "index": idx,
                                                "id": tc.get("id").cloned().unwrap_or_else(|| json!("call_0")),
                                                "type": "function",
                                                "function": tc.get("function").cloned().unwrap_or_else(|| json!({}))
                                            }]
                                        }),
                                        Value::Null,
                                    ));
                                }
                            }
                        }
                    }
                }
                Some(Err(_)) | None => {
                    let tail = std::mem::take(&mut st.buf);
                    if let Some(ev) = parse_codex_sse_line(&tail) {
                        match ev {
                            CodexSseEvent::TextDelta(d) => {
                                st.pending.push_back(format_openai_sse_chunk(
                                    &st.chat_id,
                                    st.created,
                                    &st.model,
                                    json!({ "role": "assistant", "content": d }),
                                    Value::Null,
                                ));
                            }
                            CodexSseEvent::ReasoningDelta(d) => {
                                st.pending.push_back(format_openai_sse_chunk(
                                    &st.chat_id,
                                    st.created,
                                    &st.model,
                                    json!({ "role": "assistant", "reasoning_content": d }),
                                    Value::Null,
                                ));
                            }
                            CodexSseEvent::ToolCall(tc) => {
                                let idx = st.tool_idx;
                                st.tool_idx += 1;
                                st.saw_tool = true;
                                st.pending.push_back(format_openai_sse_chunk(
                                    &st.chat_id,
                                    st.created,
                                    &st.model,
                                    json!({
                                        "tool_calls": [{
                                            "index": idx,
                                            "id": tc.get("id").cloned().unwrap_or_else(|| json!("call_0")),
                                            "type": "function",
                                            "function": tc.get("function").cloned().unwrap_or_else(|| json!({}))
                                        }]
                                    }),
                                    Value::Null,
                                ));
                            }
                        }
                    }
                    let finish = if st.saw_tool { "tool_calls" } else { "stop" };
                    st.pending.push_back(format_openai_sse_chunk(
                        &st.chat_id,
                        st.created,
                        &st.model,
                        json!({}),
                        json!(finish),
                    ));
                    st.pending.push_back(Bytes::from_static(b"data: [DONE]\n\n"));
                    st.finished = true;
                }
            }
        }
    });

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(body_stream))
        .unwrap()
}

pub(crate) async fn handle_codex_request(body: Value, model: &str, is_stream: bool) -> Response {
    let mut cred = match ensure_fresh_credential("codex").await {
        Some(c) => c,
        None => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": { "message": "Codex CLI credentials not found." } })),
            )
                .into_response()
        }
    };

    let account_id = cred
        .account_id
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            decode_jwt_payload(&cred.access_token).and_then(|p| {
                p.pointer("/https:~1~1api.openai.com~1auth/chatgpt_account_id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
        })
        .unwrap_or_default();

    let messages = body
        .get("messages")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut sys_parts = Vec::new();
    let mut input = Vec::new();

    for m in &messages {
        let role = m.get("role").and_then(|v| v.as_str()).unwrap_or("user");
        if role == "system" || role == "developer" {
            let txt = extract_content_text(m.get("content"));
            if !txt.trim().is_empty() {
                sys_parts.push(txt);
            }
            continue;
        }
        if role == "tool" {
            let call_id = m
                .get("tool_call_id")
                .or_else(|| m.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("call_0");
            let out_str = extract_content_text(m.get("content"));
            input.push(json!({
                "type": "function_call_output",
                "call_id": call_id,
                "output": out_str
            }));
            continue;
        }
        if role == "assistant" {
            let txt = extract_content_text(m.get("content"));
            if !txt.is_empty() {
                input.push(json!({
                    "type": "message",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": txt }]
                }));
            }
            if let Some(tcs) = m.get("tool_calls").and_then(|v| v.as_array()) {
                for tc in tcs {
                    let call_id = tc.get("id").and_then(|v| v.as_str()).unwrap_or("call_0");
                    let name = tc
                        .pointer("/function/name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("tool");
                    let args = tc
                        .pointer("/function/arguments")
                        .and_then(|v| v.as_str())
                        .unwrap_or("{}");
                    input.push(json!({
                        "type": "function_call",
                        "call_id": call_id,
                        "name": name,
                        "arguments": args
                    }));
                }
            }
            continue;
        }
        if let Some(arr) = m.get("content").and_then(|v| v.as_array()) {
            let mut content_parts = Vec::new();
            for item in arr {
                let itype = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if itype == "text" || itype == "input_text" {
                    if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                        content_parts.push(json!({ "type": "input_text", "text": t }));
                    }
                } else if itype == "image_url" {
                    if let Some(url) = item.pointer("/image_url/url").and_then(|v| v.as_str()) {
                        content_parts.push(json!({
                            "type": "input_image",
                            "image_url": url
                        }));
                    }
                }
            }
            if !content_parts.is_empty() {
                input.push(json!({
                    "type": "message",
                    "role": "user",
                    "content": content_parts
                }));
                continue;
            }
        }

        let txt = extract_content_text(m.get("content"));
        input.push(json!({
            "type": "message",
            "role": "user",
            "content": [{ "type": "input_text", "text": txt }]
        }));
    }

    let mut codex_payload = json!({
        "model": normalize_codex_model(model),
        "instructions": if sys_parts.is_empty() { "You are a helpful assistant.".to_string() } else { sys_parts.join("\n\n") },
        "input": input,
        "reasoning": build_codex_reasoning_config(&body),
        "stream": true,
        "store": false
    });

    if let Some(tools) = body.get("tools").and_then(|v| v.as_array()) {
        let mapped: Vec<Value> = tools
            .iter()
            .map(|t| {
                if let Some(fn_obj) = t.get("function") {
                    let raw_params = fn_obj
                        .get("parameters")
                        .cloned()
                        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                    json!({
                        "type": "function",
                        "name": fn_obj.get("name"),
                        "description": fn_obj.get("description").and_then(|v| v.as_str()).unwrap_or(""),
                        "parameters": normalize_openai_schema(&raw_params)
                    })
                } else {
                    t.clone()
                }
            })
            .collect();
        if !mapped.is_empty() {
            codex_payload["tools"] = Value::Array(mapped);
        }
    }

    let client = super::shared_http_client();

    let mut req_builder = client
        .post("https://chatgpt.com/backend-api/codex/responses")
        .header("Content-Type", "application/json")
        .header("Authorization", format!("Bearer {}", cred.access_token))
        .header("originator", "codex_cli_rs")
        .header("Accept", "text/event-stream");
    if !account_id.is_empty() {
        req_builder = req_builder.header("ChatGPT-Account-ID", &account_id);
    }

    let mut resp = match req_builder.json(&codex_payload).send().await {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": { "message": format!("Codex request error: {}", e) } })),
            )
                .into_response()
        }
    };

    if resp.status() == StatusCode::UNAUTHORIZED || resp.status() == StatusCode::FORBIDDEN {
        if let Some(refreshed) = refresh_credential_source("codex", &cred).await {
            cred = refreshed;
            let mut rb2 = client
                .post("https://chatgpt.com/backend-api/codex/responses")
                .header("Content-Type", "application/json")
                .header("Authorization", format!("Bearer {}", cred.access_token))
                .header("originator", "codex_cli_rs")
                .header("Accept", "text/event-stream");
            if !account_id.is_empty() {
                rb2 = rb2.header("ChatGPT-Account-ID", &account_id);
            }
            if let Ok(r2) = rb2.json(&codex_payload).send().await {
                resp = r2;
            }
        }
    }

    if !resp.status().is_success() {
        let st = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        return (
            st,
            Json(json!({ "error": { "message": format!("Codex error ({}): {}", st, txt) } })),
        )
            .into_response();
    }

    if is_stream {
        return stream_codex_response(model.to_string(), resp);
    }

    let sse_text = resp.text().await.unwrap_or_default();
    let mut full_text = String::new();
    let mut thought_text = String::new();
    let mut tool_calls = Vec::new();

    for line in sse_text.lines() {
        if let Some(ev) = parse_codex_sse_line(line) {
            match ev {
                CodexSseEvent::TextDelta(d) => full_text.push_str(&d),
                CodexSseEvent::ReasoningDelta(d) => thought_text.push_str(&d),
                CodexSseEvent::ToolCall(tc) => tool_calls.push(tc),
            }
        }
    }

    super::make_completion_response_with_reasoning(model, full_text, thought_text, tool_calls)
}

#[cfg(test)]
mod tests {
    use super::build_codex_reasoning_config;
    use serde_json::json;

    #[test]
    fn builds_codex_reasoning_config_with_summary_auto() {
        assert_eq!(
            build_codex_reasoning_config(&json!({})),
            json!({ "effort": "medium", "summary": "auto" })
        );
        assert_eq!(
            build_codex_reasoning_config(&json!({ "reasoning_effort": "low" })),
            json!({ "effort": "low", "summary": "auto" })
        );
        assert_eq!(
            build_codex_reasoning_config(&json!({ "reasoning_effort": "tiered" })),
            json!({ "effort": "high", "summary": "auto" })
        );
        assert_eq!(
            build_codex_reasoning_config(&json!({ "reasoning": { "effort": "high" } })),
            json!({ "effort": "high", "summary": "auto" })
        );
    }
}

