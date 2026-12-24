use arunika_contracts::paths::{arunika_config_dir, arunika_data_dir, home_dir, now_ms};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

pub fn normalize_provider_entry(pid: &str, raw_val: &Value) -> Value {
    let name = raw_val
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(pid);

    let base_url = raw_val
        .pointer("/options/baseURL")
        .or_else(|| raw_val.pointer("/api/url"))
        .or_else(|| raw_val.get("api").filter(|v| v.is_string()))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let api_key = raw_val
        .pointer("/options/apiKey")
        .or_else(|| raw_val.pointer("/request/body/apiKey"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let models = raw_val
        .get("models")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let priority = raw_val
        .get("priority")
        .or_else(|| raw_val.pointer("/options/priority"))
        .and_then(|v| v.as_u64())
        .unwrap_or(1);

    let active = raw_val
        .get("active")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let ptype = raw_val
        .get("type")
        .or_else(|| raw_val.pointer("/api/type"))
        .and_then(|v| v.as_str())
        .unwrap_or("openai");

    json!({
        "id": pid,
        "name": name,
        "type": ptype,
        "npm": raw_val.get("npm").and_then(|v| v.as_str()).unwrap_or("@ai-sdk/openai-compatible"),
        "api": {
            "type": "aisdk",
            "package": "@ai-sdk/openai-compatible",
            "url": base_url
        },
        "request": {
            "body": {
                "apiKey": api_key
            }
        },
        "options": {
            "baseURL": base_url,
            "apiKey": api_key,
            "priority": priority
        },
        "models": models,
        "active": active,
        "priority": priority
    })
}

fn strip_jsonc_comments(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    let mut in_str = false;
    let mut escaped = false;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn strip_trailing_commas(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    let mut in_str = false;
    let mut escaped = false;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == ',' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && (chars[j] == '}' || chars[j] == ']') {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

pub fn substitute_config_text(raw: &str, base_dir: Option<&std::path::Path>) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(pos) = rest.find('{') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        if let Some(end) = after.find('}') {
            let token = &after[..end];
            if let Some(var) = token.strip_prefix("env:") {
                if let Ok(val) = std::env::var(var) {
                    out.push_str(&val);
                }
                rest = &after[end + 1..];
                continue;
            }
            if let Some(file) = token.strip_prefix("file:") {
                let trimmed = file.trim();
                let path = if let Some(home_rel) = trimmed.strip_prefix("~/") {
                    home_dir().join(home_rel)
                } else {
                    let p = std::path::Path::new(trimmed);
                    if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        base_dir.unwrap_or(std::path::Path::new(".")).join(p)
                    }
                };
                let content = std::fs::read_to_string(&path)
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let escaped = serde_json::to_string(&content).unwrap_or_else(|_| "\"\"".to_string());
                if escaped.len() >= 2 {
                    out.push_str(&escaped[1..escaped.len() - 1]);
                }
                rest = &after[end + 1..];
                continue;
            }
        }
        out.push('{');
        rest = after;
    }
    out.push_str(rest);
    out
}

pub fn parse_config_text(raw: &str, base_dir: Option<&std::path::Path>) -> Option<Value> {
    let stripped = raw.trim_start_matches('\u{feff}');
    let substituted = substitute_config_text(stripped, base_dir);
    if let Ok(v) = serde_json::from_str::<Value>(&substituted) {
        return Some(v);
    }
    let cleaned = strip_trailing_commas(&strip_jsonc_comments(&substituted));
    serde_json::from_str::<Value>(&cleaned).ok()
}

struct ConfigCacheEntry {
    path: std::path::PathBuf,
    mtime: Option<std::time::SystemTime>,
    value: Value,
}

static CONFIG_CACHE: OnceLock<RwLock<Option<ConfigCacheEntry>>> = OnceLock::new();
static CANDIDATES_MERGED_ONCE: AtomicBool = AtomicBool::new(false);

fn config_cache() -> &'static RwLock<Option<ConfigCacheEntry>> {
    CONFIG_CACHE.get_or_init(|| RwLock::new(None))
}

pub fn invalidate_arunika_config_cache() {
    if let Ok(mut guard) = config_cache().write() {
        *guard = None;
    }
}

fn file_mtime(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

pub fn merge_candidate_providers_once(val: &mut Value, main_path: &std::path::Path) {
    let db_candidates = [
        home_dir().join(".arunika").join("arunika.json"),
        arunika_config_dir().join("config.json"),
        home_dir().join(".arunika").join("config.json"),
        arunika_config_dir().join("Arunika.json.bak-before-kiro-repair"),
        home_dir()
            .join(".arunika")
            .join("scratch")
            .join(".arunika")
            .join("config.json"),
        home_dir()
            .join(".arunika")
            .join("scratch")
            .join(".arunika")
            .join("arunika.json"),
        home_dir().join(".config").join("arunaki").join("arunaki.json"),
        home_dir().join(".arunaki").join("arunaki.json"),
    ];

    for cand_path in &db_candidates {
        if *cand_path == main_path {
            continue;
        }
        if let Ok(raw) = std::fs::read_to_string(cand_path) {
            if let Some(cand_val) = parse_config_text(&raw, cand_path.parent()) {
                let maps = [
                    cand_val.get("provider").and_then(|v| v.as_object()),
                    cand_val.get("providers").and_then(|v| v.as_object()),
                ];
                for map_opt in maps.into_iter().flatten() {
                    for (pid, pval) in map_opt {
                        if pid == "local-cli" {
                            continue;
                        }
                        let existing_key = val
                            .pointer(&format!("/provider/{}/options/apiKey", pid))
                            .or_else(|| val.pointer(&format!("/provider/{}/request/body/apiKey", pid)))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");

                        if existing_key.trim().is_empty() {
                            let norm = normalize_provider_entry(pid, pval);
                            let has_key = norm
                                .pointer("/options/apiKey")
                                .and_then(|v| v.as_str())
                                .map(|s| !s.trim().is_empty())
                                .unwrap_or(false);
                            if has_key {
                                val["provider"][pid] = norm;
                            }
                        }
                    }
                }
            }
        }
    }
}

fn read_arunika_config_cached(
    main_path: &std::path::Path,
    cache: &RwLock<Option<ConfigCacheEntry>>,
    allow_candidate_merge: bool,
) -> Value {
    let cur_mtime = file_mtime(main_path);
    if let Ok(guard) = cache.read() {
        if let Some(entry) = guard.as_ref() {
            if entry.path == main_path && entry.mtime == cur_mtime {
                return entry.value.clone();
            }
        }
    }

    let main_dir = main_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(arunika_config_dir);
    let mut val = if let Ok(raw) = std::fs::read_to_string(main_path) {
        parse_config_text(&raw, Some(&main_dir)).unwrap_or_else(|| json!({}))
    } else {
        json!({})
    };

    if !val.is_object() {
        val = json!({});
    }
    if val.get("provider").and_then(|v| v.as_object()).is_none() {
        val["provider"] = json!({});
    }

    if allow_candidate_merge && !CANDIDATES_MERGED_ONCE.swap(true, Ordering::SeqCst) {
        merge_candidate_providers_once(&mut val, main_path);
    }

    val["providers"] = val["provider"].clone();

    if let Ok(mut guard) = cache.write() {
        *guard = Some(ConfigCacheEntry {
            path: main_path.to_path_buf(),
            mtime: cur_mtime,
            value: val.clone(),
        });
    }

    val
}

pub fn read_arunika_config() -> Value {
    let started = std::time::Instant::now();
    let main_path = arunika_config_dir().join("arunika.json");
    let val = read_arunika_config_cached(&main_path, config_cache(), true);
    arunika_contracts::perf::record_metric(
        "engine.read_arunika_config",
        started.elapsed().as_secs_f64() * 1000.0,
        Some("wrote_config=false"),
    );
    val
}

pub fn merge_json_value(base: &mut Value, overlay: &Value) {
    match (base, overlay) {
        (Value::Object(base_map), Value::Object(overlay_map)) => {
            for (k, v) in overlay_map {
                match base_map.get_mut(k) {
                    Some(existing) if existing.is_object() && v.is_object() => {
                        merge_json_value(existing, v);
                    }
                    _ => {
                        base_map.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, o) => *b = o.clone(),
    }
}

fn merge_config_file(cfg: &mut Value, path: &std::path::Path, base_dir: Option<&std::path::Path>) {
    if let Ok(raw) = std::fs::read_to_string(path) {
        if let Some(overlay) = parse_config_text(&raw, base_dir.or_else(|| path.parent())) {
            if overlay.is_object() {
                merge_json_value(cfg, &overlay);
            }
        }
    }
}

fn merge_config_dir(cfg: &mut Value, dir: &std::path::Path) {
    for file in [
        "opencode.json",
        "opencode.jsonc",
        "arunika.json",
        "arunika.jsonc",
    ] {
        merge_config_file(cfg, &dir.join(file), Some(dir));
    }
}

pub fn managed_config_dir() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("ARUNIKA_MANAGED_CONFIG_DIR")
        .or_else(|_| std::env::var("OPENCODE_TEST_MANAGED_CONFIG_DIR"))
    {
        if !dir.trim().is_empty() {
            return std::path::PathBuf::from(dir.trim());
        }
    }
    if cfg!(windows) {
        let base = std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".to_string());
        std::path::PathBuf::from(base).join("opencode")
    } else if cfg!(target_os = "macos") {
        std::path::PathBuf::from("/Library/Application Support/opencode")
    } else {
        std::path::PathBuf::from("/etc/opencode")
    }
}

fn collect_workspace_ancestors(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut chain = Vec::new();
    let mut cur = Some(root);
    while let Some(dir) = cur {
        chain.push(dir.to_path_buf());
        if dir.join(".git").exists() {
            break;
        }
        cur = dir.parent();
    }
    chain.reverse();
    chain
}

pub fn read_project_config(workspace_dir: &str) -> Value {
    let mut cfg = read_arunika_config();
    let opencode_global = home_dir().join(".config").join("opencode");
    for file in ["config.json", "opencode.json", "opencode.jsonc"] {
        merge_config_file(&mut cfg, &opencode_global.join(file), Some(&opencode_global));
    }
    let arunika_global = arunika_config_dir();
    for file in ["opencode.json", "opencode.jsonc", "arunika.jsonc"] {
        merge_config_file(&mut cfg, &arunika_global.join(file), Some(&arunika_global));
    }

    if let Ok(custom_path) =
        std::env::var("ARUNIKA_CONFIG").or_else(|_| std::env::var("OPENCODE_CONFIG"))
    {
        let trimmed = custom_path.trim();
        if !trimmed.is_empty() {
            let p = std::path::Path::new(trimmed);
            merge_config_file(&mut cfg, p, p.parent());
        }
    }

    if !workspace_dir.trim().is_empty() {
        let root = std::path::Path::new(workspace_dir);
        for ancestor in collect_workspace_ancestors(root) {
            merge_config_dir(&mut cfg, &ancestor);
            merge_config_dir(&mut cfg, &ancestor.join(".opencode"));
            merge_config_dir(&mut cfg, &ancestor.join(".arunika"));
        }
    }

    if let Ok(custom_dir) =
        std::env::var("ARUNIKA_CONFIG_DIR").or_else(|_| std::env::var("OPENCODE_CONFIG_DIR"))
    {
        let trimmed = custom_dir.trim();
        if !trimmed.is_empty() {
            merge_config_dir(&mut cfg, std::path::Path::new(trimmed));
        }
    }

    if let Ok(raw_content) = std::env::var("ARUNIKA_CONFIG_CONTENT")
        .or_else(|_| std::env::var("OPENCODE_CONFIG_CONTENT"))
    {
        let trimmed = raw_content.trim();
        if !trimmed.is_empty() {
            let base = if workspace_dir.trim().is_empty() {
                None
            } else {
                Some(std::path::Path::new(workspace_dir))
            };
            if let Some(overlay) = parse_config_text(trimmed, base) {
                if overlay.is_object() {
                    merge_json_value(&mut cfg, &overlay);
                }
            }
        }
    }

    let managed = managed_config_dir();
    if managed.exists() {
        merge_config_dir(&mut cfg, &managed);
    }

    cfg
}

pub async fn fetch_remote_well_known_config(base_url: &str, token: Option<&str>) -> Option<Value> {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let url = format!("{}/.well-known/opencode", trimmed);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .ok()?;
    let mut req = client.get(&url);
    if let Some(tok) = token.filter(|t| !t.trim().is_empty()) {
        req = req.header("Authorization", format!("Bearer {}", tok));
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let text = resp.text().await.ok()?;
    let parsed = parse_config_text(&text, None)?;
    if let Some(inner) = parsed.get("config").filter(|v| v.is_object()) {
        Some(inner.clone())
    } else if parsed.is_object() {
        Some(parsed)
    } else {
        None
    }
}

pub async fn read_project_config_with_remote(
    workspace_dir: &str,
    remote_urls: &[(&str, Option<&str>)],
) -> Value {
    let mut cfg = json!({});
    for (url, tok) in remote_urls {
        if let Some(remote_cfg) = fetch_remote_well_known_config(url, *tok).await {
            merge_json_value(&mut cfg, &remote_cfg);
        }
    }
    if let Ok(env_urls) = std::env::var("ARUNIKA_WELL_KNOWN_URLS")
        .or_else(|_| std::env::var("OPENCODE_WELL_KNOWN_URLS"))
    {
        for url in env_urls.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()) {
            if let Some(remote_cfg) = fetch_remote_well_known_config(url, None).await {
                merge_json_value(&mut cfg, &remote_cfg);
            }
        }
    }
    let local = read_project_config(workspace_dir);
    merge_json_value(&mut cfg, &local);
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_provider_entry_both_schemas() {
        let modern = json!({
            "name": "Custom Provider",
            "type": "openai",
            "options": {
                "baseURL": "https://api.custom.com/v1",
                "apiKey": "sk-123456",
                "priority": 1
            }
        });
        let norm_modern = normalize_provider_entry("custom", &modern);
        assert_eq!(norm_modern.pointer("/options/apiKey").and_then(|v| v.as_str()), Some("sk-123456"));
        assert_eq!(norm_modern.pointer("/options/baseURL").and_then(|v| v.as_str()), Some("https://api.custom.com/v1"));
        assert_eq!(norm_modern.pointer("/request/body/apiKey").and_then(|v| v.as_str()), Some("sk-123456"));

        let opencode_style = json!({
            "name": "Legacy DB Provider",
            "api": {
                "url": "https://kenari.id/v1"
            },
            "request": {
                "body": {
                    "apiKey": "kn-legacy-token"
                }
            }
        });
        let norm_legacy = normalize_provider_entry("legacy", &opencode_style);
        assert_eq!(norm_legacy.pointer("/options/apiKey").and_then(|v| v.as_str()), Some("kn-legacy-token"));
        assert_eq!(norm_legacy.pointer("/options/baseURL").and_then(|v| v.as_str()), Some("https://kenari.id/v1"));
        assert_eq!(norm_legacy.pointer("/request/body/apiKey").and_then(|v| v.as_str()), Some("kn-legacy-token"));
    }

    #[test]
    fn test_read_arunika_config_discovers_db_providers() {
        let cfg = read_arunika_config();
        let providers_obj = cfg.get("provider").or_else(|| cfg.get("providers")).and_then(|v| v.as_object());
        assert!(providers_obj.is_some());
        let map = providers_obj.unwrap();
        if map.contains_key("kenari") {
            let key = map["kenari"].pointer("/options/apiKey").and_then(|v| v.as_str()).unwrap_or("");
            assert!(!key.is_empty(), "API key must not not be empty");
        }
    }

    #[test]
    fn test_config_cache_does_not_write_on_read_and_invalidates_after_write() {
        let dir = std::env::temp_dir().join(format!("arunika_cfg_cache_{}", now_ms()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg_path = dir.join("arunika.json");
        let cache: RwLock<Option<ConfigCacheEntry>> = RwLock::new(None);

        let initial = read_arunika_config_cached(&cfg_path, &cache, false);
        assert!(initial.get("provider").is_some());
        assert!(
            !cfg_path.exists(),
            "read_arunika_config must never write to disk on read"
        );

        std::fs::write(&cfg_path, r#"{"default_model":"m1","provider":{}}"#).unwrap();
        let first = read_arunika_config_cached(&cfg_path, &cache, false);
        assert_eq!(first["default_model"].as_str(), Some("m1"));

        let second = read_arunika_config_cached(&cfg_path, &cache, false);
        assert_eq!(second["default_model"].as_str(), Some("m1"));

        std::thread::sleep(std::time::Duration::from_millis(25));
        std::fs::write(&cfg_path, r#"{"default_model":"m2","provider":{}}"#).unwrap();
        if let Ok(mut g) = cache.write() {
            *g = None;
        }
        let after_invalidate = read_arunika_config_cached(&cfg_path, &cache, false);
        assert_eq!(after_invalidate["default_model"].as_str(), Some("m2"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_read_project_config_merges_workspace_overrides() {
        let dir = std::env::temp_dir().join(format!("arunika_cfg_test_{}", now_ms()));
        let _ = std::fs::create_dir_all(dir.join(".arunika"));
        std::fs::write(
            dir.join(".arunika").join("arunika.json"),
            r#"{"permission":{"bash":"allow","edit":{"*.md":"deny"}},"agent":{"build":{"steps":42}}}"#,
        )
        .unwrap();

        let cfg = read_project_config(&dir.to_string_lossy());
        assert_eq!(cfg.pointer("/permission/bash").and_then(|v| v.as_str()), Some("allow"));
        assert_eq!(cfg.pointer("/permission/edit/*.md").and_then(|v| v.as_str()), Some("deny"));
        assert_eq!(cfg.pointer("/agent/build/steps").and_then(|v| v.as_u64()), Some(42));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_read_project_config_layers_env_dir_content_and_managed() {
        let base = std::env::temp_dir().join(format!("arunika_cfg_layers_{}", now_ms()));
        let ws = base.join("repo").join("sub");
        let custom_dir = base.join("custom_dir");
        let managed_dir = base.join("managed_dir");
        let custom_file = base.join("custom.jsonc");
        std::fs::create_dir_all(base.join("repo").join(".git")).unwrap();
        std::fs::create_dir_all(ws.join(".opencode")).unwrap();
        std::fs::create_dir_all(&custom_dir).unwrap();
        std::fs::create_dir_all(&managed_dir).unwrap();

        std::fs::write(
            base.join("repo").join("opencode.jsonc"),
            r#"{"fromParent":true,"overrideMe":"parent"}"#,
        )
        .unwrap();
        std::fs::write(
            ws.join(".opencode").join("opencode.jsonc"),
            "{\"fromProject\":true,\"overrideMe\":\"project\",}",
        )
        .unwrap();
        std::fs::write(
            &custom_file,
            r#"{"fromCustomFile":true,"overrideMe":"custom_file"}"#,
        )
        .unwrap();
        std::fs::write(
            custom_dir.join("opencode.jsonc"),
            r#"{"fromCustomDir":true,"overrideMe":"custom_dir"}"#,
        )
        .unwrap();
        std::fs::write(
            managed_dir.join("opencode.jsonc"),
            r#"{"fromManaged":true,"overrideMe":"managed"}"#,
        )
        .unwrap();

        std::env::set_var("OPENCODE_CONFIG", &custom_file);
        std::env::set_var("OPENCODE_CONFIG_DIR", &custom_dir);
        std::env::set_var(
            "OPENCODE_CONFIG_CONTENT",
            r#"{"fromContent":true,"overrideMe":"content"}"#,
        );
        std::env::set_var("OPENCODE_TEST_MANAGED_CONFIG_DIR", &managed_dir);

        let cfg = read_project_config(&ws.to_string_lossy());
        assert_eq!(cfg.get("fromParent").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(cfg.get("fromProject").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            cfg.get("fromCustomFile").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            cfg.get("fromCustomDir").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(cfg.get("fromContent").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(cfg.get("fromManaged").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            cfg.get("overrideMe").and_then(|v| v.as_str()),
            Some("managed")
        );

        std::env::remove_var("OPENCODE_CONFIG");
        std::env::remove_var("OPENCODE_CONFIG_DIR");
        std::env::remove_var("OPENCODE_CONFIG_CONTENT");
        std::env::remove_var("OPENCODE_TEST_MANAGED_CONFIG_DIR");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn test_parse_config_text_jsonc_and_variable_substitution() {
        let parsed = parse_config_text(
            "\u{feff}// leading comment\n{\n  \"url\": \"https://example.com/a//b\",\n  /* block */\n  \"nested\": { \"arr\": [1, 2, 3,], },\n}\n",
            None,
        )
        .expect("jsonc should parse");
        assert_eq!(parsed["url"], "https://example.com/a//b");
        assert_eq!(parsed["nested"]["arr"][2], 3);

        std::env::set_var("ARUNIKA_CFG_TEST_TOKEN", "secret-token");
        let dir = std::env::temp_dir().join(format!("arunika_cfg_var_{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("instructions.txt"), "line \"one\"\nline two\n").unwrap();
        let raw = "{\"token\":\"{env:ARUNIKA_CFG_TEST_TOKEN}\",\"missing\":\"{env:ARUNIKA_CFG_DOES_NOT_EXIST}\",\"doc\":\"{file:instructions.txt}\",\"abs\":\"{file:missing.txt}\"}";
        let val = parse_config_text(raw, Some(&dir)).expect("substituted config should parse");
        assert_eq!(val["token"], "secret-token");
        assert_eq!(val["missing"], "");
        assert_eq!(val["doc"], "line \"one\"\nline two");
        assert_eq!(val["abs"], "");
        let _ = std::fs::remove_dir_all(&dir);
        std::env::remove_var("ARUNIKA_CFG_TEST_TOKEN");
    }

    #[tokio::test]
    async fn test_project_instance_cache_and_vcs_apply() {
        let dir = std::env::temp_dir().join(format!("arunika_vcs_test_{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_string_lossy().to_string();
        let inst1 = project_instance_for(&d);
        let inst2 = project_instance_for(&d);
        assert_eq!(inst1["id"], inst2["id"]);
        assert!(inst1["id"].as_str().unwrap_or("").starts_with("proj_"));
        assert_eq!(inst1["worktree"], inst2["worktree"]);

        let git_ok = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["init", "-q"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if git_ok {
            std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
            let patch = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1,2 @@\n hello\n+world\n";
            let res = handle_vcs_apply(Json(json!({ "patch": patch, "worktree": d }))).await;
            assert_eq!(res.status(), StatusCode::OK);
            let content = std::fs::read_to_string(dir.join("a.txt")).unwrap();
            assert!(content.contains("world"));
            let bad = handle_vcs_apply(Json(json!({ "patch": "not a patch", "worktree": d }))).await;
            assert_eq!(bad.status(), StatusCode::UNPROCESSABLE_ENTITY);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_remote_well_known_config_merges_under_local() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let body = r#"{"config":{"model":"remote/model","theme":"ocean"}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let dir = std::env::temp_dir().join(format!(
            "arunika_wk_test_{}",
            arunika_contracts::paths::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("arunika.json"), r#"{"model":"local/override"}"#).unwrap();

        let base_url = format!("http://{}", addr);
        let merged = read_project_config_with_remote(
            dir.to_str().unwrap(),
            &[(base_url.as_str(), Some("tok_123"))],
        )
        .await;
        assert_eq!(merged["theme"], "ocean");
        assert_eq!(merged["model"], "local/override");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

pub fn write_arunika_config(cfg: &Value) {
    let p = arunika_config_dir().join("arunika.json");
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(raw) = serde_json::to_string_pretty(cfg) {
        let _ = std::fs::write(&p, raw);
    }
    invalidate_arunika_config_cache();
}

pub async fn handle_config_get() -> Response {
    Json(read_arunika_config()).into_response()
}

fn current_dir_normalized() -> String {
    std::env::current_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
        .to_string_lossy()
        .replace('\\', "/")
}

fn git_output(dir: &str, args: &[&str]) -> Option<String> {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

pub fn detect_worktree(dir: &str) -> String {
    if let Some(top) = git_output(dir, &["rev-parse", "--show-toplevel"]) {
        return top.replace('\\', "/");
    }
    dir.replace('\\', "/").trim_end_matches('/').to_string()
}

pub fn project_id_for(worktree: &str) -> String {
    let mut hasher = DefaultHasher::new();
    worktree.to_lowercase().hash(&mut hasher);
    format!("proj_{:016x}", hasher.finish())
}

pub fn vcs_info(dir: &str) -> Value {
    let branch = git_output(dir, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let head = git_output(dir, &["rev-parse", "HEAD"]);
    let git = branch.is_some() || head.is_some();
    let dirty = if git {
        git_output(dir, &["status", "--porcelain"]).is_some()
    } else {
        false
    };
    json!({
        "branch": branch.unwrap_or_else(|| "main".to_string()),
        "head": head,
        "dirty": dirty,
        "git": git,
        "worktree": detect_worktree(dir)
    })
}

fn project_instances() -> &'static Mutex<HashMap<String, Value>> {
    static INSTANCES: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();
    INSTANCES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn project_instance_for(dir: &str) -> Value {
    let worktree = detect_worktree(dir);
    let mut guard = project_instances().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.get(&worktree) {
        return existing.clone();
    }
    let now = now_ms();
    let info = vcs_info(&worktree);
    let inst = json!({
        "id": project_id_for(&worktree),
        "worktree": worktree,
        "vcs": {
            "branch": info["branch"],
            "head": info["head"],
            "dirty": info["dirty"]
        },
        "time": { "created": now, "updated": now }
    });
    guard.insert(worktree, inst.clone());
    inst
}

pub async fn handle_project_list() -> Response {
    let cwd = current_dir_normalized();
    let current = project_instance_for(&cwd);
    let mut list = vec![current.clone()];
    if let Ok(guard) = project_instances().lock() {
        for (wt, inst) in guard.iter() {
            if wt != current["worktree"].as_str().unwrap_or("") {
                list.push(inst.clone());
            }
        }
    }
    Json(json!(list)).into_response()
}

pub async fn handle_project_current() -> Response {
    Json(project_instance_for(&current_dir_normalized())).into_response()
}

pub async fn handle_path_get() -> Response {
    let cwd = current_dir_normalized();
    Json(json!({
        "home": home_dir().to_string_lossy().replace('\\', "/"),
        "state": arunika_data_dir().to_string_lossy().replace('\\', "/"),
        "config": arunika_config_dir().to_string_lossy().replace('\\', "/"),
        "worktree": cwd,
        "directory": cwd
    }))
    .into_response()
}

pub async fn handle_vcs_get() -> Response {
    Json(vcs_info(&current_dir_normalized())).into_response()
}

pub async fn handle_vcs_apply(Json(body): Json<Value>) -> Response {
    let Some(patch) = body
        .get("patch")
        .or_else(|| body.get("diff"))
        .and_then(|v| v.as_str())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "patch is required" })),
        )
            .into_response();
    };
    let dir = body
        .get("worktree")
        .or_else(|| body.get("directory"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(current_dir_normalized);
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C")
        .arg(&dir)
        .args(["apply", "--whitespace=nowarn", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let spawned = cmd.spawn();
    let Ok(mut child) = spawned else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "failed to spawn git apply" })),
        )
            .into_response();
    };
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(patch.as_bytes());
    }
    match child.wait_with_output() {
        Ok(out) if out.status.success() => {
            Json(json!({ "applied": true, "worktree": detect_worktree(&dir) })).into_response()
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "applied": false, "error": stderr })),
            )
                .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "applied": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}
