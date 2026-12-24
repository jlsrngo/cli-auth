use arunika_contracts::paths::{arunika_config_dir, arunika_dot_dir, gen_id, home_dir, now_iso, now_ms};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const ANTIGRAVITY_IDE_VERSION: &str = "2.33.0";
pub const ANTIGRAVITY_IDE_USER_AGENT: &str = "antigravity/hub/2.33.0 darwin/arm64";
pub const CLAUDE_CLI_VERSION: &str = "2.1.337";
pub const OPENCODE_CLI_VERSION: &str = "1.18.31";
pub const OPENCODE_USER_AGENT: &str = "opencode/1.18.31";
pub const ANTIGRAVITY_LOAD_CODE_ASSIST_URL: &str = "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist";
pub const ANTIGRAVITY_ONBOARD_USER_URL: &str = "https://cloudcode-pa.googleapis.com/v1internal:onboardUser";
pub const ANTIGRAVITY_QUOTA_MODELS_URL: &str = "https://daily-cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels";
pub const ANTIGRAVITY_QUOTA_SUMMARY_URL: &str = "https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary";
const CLAUDE_TOKEN_URL: &str = "https://api.anthropic.com/v1/oauth/token";
const CODEX_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const CLAUDE_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const OPENCODE_CONSOLE_SERVER: &str = "https://opencode.ai/console";
const OPENCODE_CLIENT_ID: &str = "opencode-cli";
const KIRO_ISSUER_URL: &str = "https://identitycenter.amazonaws.com/ssoins-722374e8c3c8e6c6";

pub fn antigravity_oauth_client() -> (String, String) {
    let cid = std::env::var("ANTIGRAVITY_OAUTH_CLIENT_ID")
        .or_else(|_| std::env::var("ARUNIKA_ANTIGRAVITY_CLIENT_ID"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_default();
    let csec = std::env::var("ANTIGRAVITY_OAUTH_CLIENT_SECRET")
        .or_else(|_| std::env::var("ARUNIKA_ANTIGRAVITY_CLIENT_SECRET"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_default();
    (cid, csec)
}

pub fn antigravity_platform_enum() -> u8 {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => 2,
        ("macos", _) => 1,
        ("linux", "aarch64") => 4,
        ("linux", _) => 3,
        ("windows", _) => 5,
        _ => 0,
    }
}

pub fn antigravity_client_metadata() -> Value {
    json!({
        "ideType": 9,
        "platform": antigravity_platform_enum(),
        "pluginType": 2
    })
}

pub fn is_valid_aws_region(region: &str) -> bool {
    let parts: Vec<&str> = region.split('-').collect();
    if parts.len() != 3 {
        return false;
    }
    parts[0].len() == 2
        && parts[0].bytes().all(|b| b.is_ascii_lowercase())
        && !parts[1].is_empty()
        && parts[1].bytes().all(|b| b.is_ascii_lowercase())
        && matches!(parts[2].len(), 1..=2)
        && parts[2].bytes().all(|b| b.is_ascii_digit())
}

pub fn is_loopback_origin(origin: &str) -> bool {
    let o = origin.trim();
    if o.is_empty() {
        return true;
    }
    let rest = if let Some(r) = o.strip_prefix("http://127.0.0.1") {
        r
    } else if let Some(r) = o.strip_prefix("http://localhost") {
        r
    } else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let Some(port) = rest.strip_prefix(':') else {
        return false;
    };
    !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
}

pub fn split_claude_code_state(code: &str, fallback_state: &str) -> (String, String) {
    if let Some((c, s)) = code.split_once('#') {
        let st = if s.is_empty() { fallback_state } else { s };
        (c.to_string(), st.to_string())
    } else {
        (code.to_string(), fallback_state.to_string())
    }
}

pub fn parse_callback_request(req_str: &str) -> (Option<String>, Option<String>, bool) {
    let mut origin_ok = true;
    for line in req_str.lines().skip(1) {
        if line.is_empty() {
            break;
        }
        if let Some((name, val)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("origin") {
                origin_ok = is_loopback_origin(val);
            }
        }
    }
    let first_line = req_str.lines().next().unwrap_or("");
    let path_part = first_line.split_whitespace().nth(1).unwrap_or("");
    let mut code_opt = None;
    let mut state_opt = None;
    if let Some((_, query)) = path_part.split_once('?') {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                let decoded = arunika_contracts::paths::urlencoding_decode(v);
                if k == "code" {
                    code_opt = Some(decoded);
                } else if k == "state" {
                    state_opt = Some(decoded);
                }
            }
        }
    }
    (code_opt, state_opt, origin_ok)
}

pub fn extract_cloudcode_project_id(val: Option<&Value>) -> Option<String> {
    val.and_then(|v| {
        v.as_str()
            .map(|s| s.trim().to_string())
            .or_else(|| v.get("id").and_then(|x| x.as_str()).map(|s| s.trim().to_string()))
    })
    .filter(|s| !s.is_empty())
}

pub fn refresh_lead_ms(source: &str) -> u64 {
    match source {
        "claude" => 4 * 60 * 60 * 1000,
        "codex" => 10 * 60 * 1000,
        _ => 5 * 60 * 1000,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CredentialEntry {
    #[serde(alias = "provider", default)]
    pub source: String,
    #[serde(default)]
    pub access_token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_arn: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_info: Option<String>,
    #[serde(default = "now_iso")]
    pub updated_at: String,
    #[serde(default)]
    pub auto_harvested: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CredentialStore {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub entries: HashMap<String, CredentialEntry>,
    #[serde(default)]
    pub signed_out: BTreeSet<String>,
}

fn default_version() -> u32 {
    1
}

static STORE_CACHE: OnceLock<Mutex<CredentialStore>> = OnceLock::new();

fn cred_file_path() -> PathBuf {
    arunika_dot_dir().join("local-cli-credentials.json")
}

fn load_store_from_disk() -> CredentialStore {
    load_store_from_path(&cred_file_path())
}

fn load_store_from_path(path: &std::path::Path) -> CredentialStore {
    let mut entries = HashMap::new();
    let mut signed_out = BTreeSet::new();
    if let Ok(raw) = std::fs::read_to_string(path) {
        let trimmed = raw.trim_start_matches('\u{feff}');
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if let Some(arr) = val
                .get("signedOut")
                .or_else(|| val.get("signed_out"))
                .and_then(|v| v.as_array())
            {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        let s = s.trim();
                        if !s.is_empty() {
                            signed_out.insert(s.to_string());
                        }
                    }
                }
            }
            let map_opt = val
                .get("entries")
                .and_then(|e| e.as_object())
                .or_else(|| val.as_object());
            if let Some(map) = map_opt {
                for (k, v) in map {
                    if k == "version" || k == "entries" || k == "signedOut" || k == "signed_out" {
                        continue;
                    }
                    if signed_out.contains(k) {
                        continue;
                    }
                    if let Ok(mut entry) = serde_json::from_value::<CredentialEntry>(v.clone()) {
                        if entry.source.is_empty() {
                            entry.source = k.clone();
                        }
                        if !entry.access_token.is_empty() {
                            entries.insert(k.clone(), entry);
                        }
                    }
                }
            }
        }
    }
    CredentialStore {
        version: 1,
        entries,
        signed_out,
    }
}

fn save_store_to_disk(store: &CredentialStore) {
    save_store_to_path(&cred_file_path(), store);
}

fn save_store_to_path(path: &std::path::Path, store: &CredentialStore) {
    let mut root_map = serde_json::Map::new();
    if let Ok(raw) = std::fs::read_to_string(path) {
        let trimmed = raw.trim_start_matches('\u{feff}');
        if let Ok(Value::Object(existing)) = serde_json::from_str::<Value>(trimmed) {
            if !existing.contains_key("entries") {
                root_map = existing;
            }
        }
    }

    root_map.retain(|k, _| store.entries.contains_key(k));

    for (k, entry) in &store.entries {
        let mut obj = root_map
            .get(k)
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        obj.insert("provider".to_string(), Value::String(k.clone()));
        if !obj.contains_key("displayName") {
            let disp = match k.as_str() {
                "codex" => "OpenAI Codex / ChatGPT",
                "kiro" => "Kiro (AWS)",
                "opencode" => "OpenCode Zen",
                "claude" => "Claude Code",
                "antigravity" => "Google Antigravity (agy)",
                _ => k.as_str(),
            };
            obj.insert("displayName".to_string(), Value::String(disp.to_string()));
        }
        if !obj.contains_key("type") {
            let t = if k == "opencode" { "api_key" } else { "oauth" };
            obj.insert("type".to_string(), Value::String(t.to_string()));
        }
        obj.insert(
            "accessToken".to_string(),
            Value::String(entry.access_token.clone()),
        );
        if let Some(ref rt) = entry.refresh_token {
            obj.insert("refreshToken".to_string(), Value::String(rt.clone()));
        }
        if let Some(ref it) = entry.id_token {
            obj.insert("idToken".to_string(), Value::String(it.clone()));
        }
        if let Some(exp) = entry.expires_at {
            obj.insert("expiresAt".to_string(), json!(exp));
        }
        if let Some(ref cid) = entry.client_id {
            obj.insert("clientId".to_string(), Value::String(cid.clone()));
        }
        if let Some(ref csec) = entry.client_secret {
            obj.insert("clientSecret".to_string(), Value::String(csec.clone()));
        }
        if let Some(ref reg) = entry.region {
            obj.insert("region".to_string(), Value::String(reg.clone()));
        }
        if let Some(ref parn) = entry.profile_arn {
            obj.insert("profileArn".to_string(), Value::String(parn.clone()));
        }
        if let Some(ref pid) = entry.project_id {
            obj.insert("projectId".to_string(), Value::String(pid.clone()));
        }
        if let Some(ref aid) = entry.account_id {
            obj.insert("accountId".to_string(), Value::String(aid.clone()));
        }
        if let Some(ref aem) = entry.account_email {
            obj.insert("accountEmail".to_string(), Value::String(aem.clone()));
        }
        obj.insert("lastRefreshAt".to_string(), json!(now_ms()));
        if !obj.contains_key("sourcePath") {
            obj.insert("sourcePath".to_string(), Value::String(String::new()));
        }
        root_map.insert(k.clone(), Value::Object(obj));
    }

    if store.signed_out.is_empty() {
        root_map.remove("signedOut");
    } else {
        root_map.insert(
            "signedOut".to_string(),
            Value::Array(
                store
                    .signed_out
                    .iter()
                    .map(|s| Value::String(s.clone()))
                    .collect(),
            ),
        );
    }

    if let Ok(raw) = serde_json::to_string_pretty(&Value::Object(root_map)) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
        let tmp_name = format!(
            ".{}.tmp.{}.{}",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("cred"),
            std::process::id(),
            now_ms()
        );
        let tmp_path = path.with_file_name(tmp_name);
        if std::fs::write(&tmp_path, raw.as_bytes()).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
            }
            if std::fs::rename(&tmp_path, path).is_err() {
                let _ = std::fs::remove_file(&tmp_path);
            }
        }
    }
}

fn with_store<F, R>(f: F) -> R
where
    F: FnOnce(&mut CredentialStore) -> R,
{
    let mutex = STORE_CACHE.get_or_init(|| Mutex::new(load_store_from_disk()));
    let mut guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

pub fn get_credential(source: &str) -> Option<CredentialEntry> {
    with_store(|store| store.entries.get(source).cloned())
}

pub fn set_credential(entry: CredentialEntry) {
    with_store(|store| {
        store.signed_out.remove(&entry.source);
        store.entries.insert(entry.source.clone(), entry);
        save_store_to_disk(store);
    });
}

pub fn remove_credential(source: &str) -> bool {
    with_store(|store| {
        let removed = store.entries.remove(source).is_some();
        let marked = store.signed_out.insert(source.to_string());
        if removed || marked {
            save_store_to_disk(store);
        }
        removed || marked
    })
}

pub fn clear_signed_out(source: &str) {
    with_store(|store| {
        if store.signed_out.remove(source) {
            save_store_to_disk(store);
        }
    });
}

pub fn is_signed_out(source: &str) -> bool {
    with_store(|store| store.signed_out.contains(source))
}

pub fn get_all_credentials() -> HashMap<String, CredentialEntry> {
    with_store(|store| store.entries.clone())
}

pub fn is_expired(entry: &CredentialEntry, buffer_ms: u64) -> bool {
    match entry.expires_at {
        None => false,
        Some(exp) => now_ms() + buffer_ms >= exp,
    }
}

pub fn decode_jwt_payload(jwt: &str) -> Option<Value> {
    let parts: Vec<&str> = jwt.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let payload_b64 = parts[1];
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload_b64))
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload_b64))
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(payload_b64))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn parse_iso_to_ms(iso: &str) -> Option<u64> {
    let s = iso.trim();
    if s.len() < 19 {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: u64 = s.get(5..7)?.parse().ok()?;
    let day: u64 = s.get(8..10)?.parse().ok()?;
    let hour: u64 = s.get(11..13)?.parse().ok()?;
    let min: u64 = s.get(14..16)?.parse().ok()?;
    let sec: u64 = s.get(17..19)?.parse().ok()?;

    let mut offset_secs: i64 = 0;
    if let Some(pos) = s[19..].find(|c| c == '+' || c == '-') {
        let tz_str = &s[19 + pos..];
        if tz_str.len() >= 6 {
            let sign = if tz_str.starts_with('+') { 1 } else { -1 };
            if let (Ok(tz_h), Ok(tz_m)) = (tz_str[1..3].parse::<i64>(), tz_str[4..6].parse::<i64>()) {
                offset_secs = sign * (tz_h * 3600 + tz_m * 60);
            }
        }
    }

    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m_adj = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * m_adj + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + (doe as i64) - 719468;
    if days < 0 {
        return None;
    }
    let local_secs = (days as i64) * 86400 + (hour * 3600 + min * 60 + sec) as i64;
    let utc_secs = local_secs - offset_secs;
    if utc_secs < 0 {
        return None;
    }
    Some((utc_secs as u64) * 1000)
}

#[cfg(windows)]
fn read_windows_generic_credential(target: &str) -> Option<String> {
    #[repr(C)]
    struct CREDENTIALW {
        flags: u32,
        cred_type: u32,
        target_name: *mut u16,
        comment: *mut u16,
        last_written: u64,
        credential_blob_size: u32,
        credential_blob: *const u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut std::ffi::c_void,
        target_alias: *mut u16,
        user_name: *mut u16,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn CredReadW(
            target_name: *const u16,
            cred_type: u32,
            flags: u32,
            credential: *mut *mut CREDENTIALW,
        ) -> i32;
        fn CredFree(buffer: *mut std::ffi::c_void);
    }

    let mut wide: Vec<u16> = target.encode_utf16().collect();
    wide.push(0);
    let mut pcred: *mut CREDENTIALW = std::ptr::null_mut();
    unsafe {
        let ok = CredReadW(wide.as_ptr(), 1, 0, &mut pcred);
        if ok == 0 || pcred.is_null() {
            return None;
        }
        let cred = &*pcred;
        let result = if !cred.credential_blob.is_null() && cred.credential_blob_size > 0 {
            let slice =
                std::slice::from_raw_parts(cred.credential_blob, cred.credential_blob_size as usize);
            Some(String::from_utf8_lossy(slice).to_string())
        } else {
            None
        };
        CredFree(pcred as *mut std::ffi::c_void);
        result
    }
}

#[cfg(not(windows))]
fn read_windows_generic_credential(_target: &str) -> Option<String> {
    None
}

fn harvest_codex() -> Option<CredentialEntry> {
    let auth_path = home_dir().join(".codex").join("auth.json");
    let raw = std::fs::read_to_string(auth_path).ok()?;
    let data: Value = serde_json::from_str(&raw).ok()?;
    let access_token = data
        .pointer("/tokens/access_token")
        .and_then(|v| v.as_str())?
        .to_string();
    let refresh_token = data
        .pointer("/tokens/refresh_token")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let id_token = data
        .pointer("/tokens/id_token")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let (account_email, account_id, plan) =
        extract_codex_claims(id_token.as_deref(), &access_token);

    let expires_at = decode_jwt_payload(&access_token)
        .and_then(|p| p.get("exp").and_then(|v| v.as_u64()))
        .map(|exp| exp * 1000);

    Some(CredentialEntry {
        source: "codex".to_string(),
        access_token,
        refresh_token,
        id_token,
        expires_at,
        client_id: None,
        client_secret: None,
        region: None,
        account_id,
        account_email,
        account_info: plan.map(|p| format!("ChatGPT {}", p)),
        updated_at: now_iso(),
        auto_harvested: true,
        ..Default::default()
    })
}

fn harvest_claude() -> Option<CredentialEntry> {
    let cred_path = home_dir().join(".claude").join(".credentials.json");
    let raw = std::fs::read_to_string(cred_path).ok()?;
    let data: Value = serde_json::from_str(&raw).ok()?;
    let oauth = data.get("claudeAiOauth")?;
    let access_token = oauth.get("accessToken").and_then(|v| v.as_str())?.to_string();
    let refresh_token = oauth
        .get("refreshToken")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let expires_at = oauth.get("expiresAt").and_then(|v| v.as_u64());
    let sub_type = oauth
        .get("subscriptionType")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");

    Some(CredentialEntry {
        source: "claude".to_string(),
        access_token,
        refresh_token,
        expires_at,
        client_id: None,
        client_secret: None,
        region: None,
        account_info: Some(format!("subscription: {}", sub_type)),
        updated_at: now_iso(),
        auto_harvested: true,
        ..Default::default()
    })
}

fn harvest_opencode() -> Option<CredentialEntry> {
    let auth_path = home_dir()
        .join(".local")
        .join("share")
        .join("opencode")
        .join("auth.json");
    let raw = std::fs::read_to_string(auth_path).ok()?;
    let data: Value = serde_json::from_str(&raw).ok()?;
    if let Some(oc) = data.get("opencode") {
        let token = oc
            .get("access")
            .or_else(|| oc.get("key"))
            .or_else(|| oc.get("token"))
            .and_then(|v| v.as_str())?;
        let expires_at = oc
            .get("expires")
            .and_then(|v| v.as_u64())
            .filter(|&e| e > 0);
        return Some(CredentialEntry {
            source: "opencode".to_string(),
            access_token: token.to_string(),
            refresh_token: oc
                .get("refresh")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            expires_at,
            client_id: None,
            client_secret: None,
            region: None,
            account_info: Some("provider: opencode".to_string()),
            updated_at: now_iso(),
            auto_harvested: true,
            ..Default::default()
        });
    }
    None
}

fn harvest_kiro() -> Option<CredentialEntry> {
    let sso_dir = home_dir().join(".aws").join("sso").join("cache");
    let entries = std::fs::read_dir(&sso_dir).ok()?;
    let mut best_entry: Option<CredentialEntry> = None;
    let mut best_exp: u64 = 0;
    let mut client_id: Option<String> = None;
    let mut client_secret: Option<String> = None;
    let mut region: Option<String> = None;

    for item in entries.flatten() {
        let path = item.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(data) = serde_json::from_str::<Value>(&raw) {
                if let (Some(cid), Some(csec)) = (
                    data.get("clientId").and_then(|v| v.as_str()),
                    data.get("clientSecret").and_then(|v| v.as_str()),
                ) {
                    if data.get("accessToken").is_none() {
                        client_id = Some(cid.to_string());
                        client_secret = Some(csec.to_string());
                        if let Some(r) = data.get("region").and_then(|v| v.as_str()) {
                            region = Some(r.to_string());
                        }
                    }
                }
                if let Some(at) = data.get("accessToken").and_then(|v| v.as_str()) {
                    let exp = data
                        .get("expiresAt")
                        .and_then(|v| v.as_str())
                        .and_then(parse_iso_to_ms)
                        .unwrap_or(0);
                    if exp >= best_exp {
                        best_exp = exp;
                        best_entry = Some(CredentialEntry {
                            source: "kiro".to_string(),
                            access_token: at.to_string(),
                            refresh_token: data
                                .get("refreshToken")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                            expires_at: if exp > 0 { Some(exp) } else { None },
                            client_id: data
                                .get("clientId")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                            client_secret: data
                                .get("clientSecret")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                            region: data
                                .get("region")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                            account_info: None,
                            updated_at: now_iso(),
                            auto_harvested: true,
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }

    if let Some(mut entry) = best_entry {
        if entry.client_id.is_none() {
            entry.client_id = client_id;
        }
        if entry.client_secret.is_none() {
            entry.client_secret = client_secret;
        }
        if entry.region.is_none() {
            entry.region = Some(region.unwrap_or_else(|| "us-east-1".to_string()));
        }
        return Some(entry);
    }
    None
}

fn harvest_antigravity() -> Option<CredentialEntry> {
    let raw = read_windows_generic_credential("gemini:antigravity")?;
    let trimmed = raw.trim_matches(char::from(0)).trim();
    let idx = trimmed.find('{')?;
    let data: Value = serde_json::from_str(&trimmed[idx..]).ok()?;
    let token_obj = data.get("token")?;
    let access_token = token_obj
        .get("access_token")
        .and_then(|v| v.as_str())?
        .to_string();
    let refresh_token = token_obj
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let expires_at = token_obj
        .get("expiry")
        .and_then(|v| v.as_str())
        .and_then(parse_iso_to_ms);

    let mut account_email = data
        .get("id_token_email")
        .or_else(|| data.get("email"))
        .or_else(|| data.get("user"))
        .or_else(|| data.get("account"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            token_obj
                .get("id_token")
                .and_then(|v| v.as_str())
                .and_then(decode_jwt_payload)
                .and_then(|p| p.get("email").and_then(|v| v.as_str()).map(|s| s.to_string()))
        });

    if account_email.is_none() {
        for word in trimmed.split(|c: char| c == '"' || c == ' ' || c == ',' || c == '\n') {
            if word.contains('@') && word.contains('.') && !word.contains('/') && !word.contains('\\') && word.len() >= 5 {
                account_email = Some(word.to_string());
                break;
            }
        }
    }

    let account_info = account_email
        .as_ref()
        .map(|e| e.clone())
        .or_else(|| Some("Google Cloud Code (agy)".to_string()));

    Some(CredentialEntry {
        source: "antigravity".to_string(),
        access_token,
        refresh_token,
        expires_at,
        client_id: None,
        client_secret: None,
        region: None,
        account_email,
        account_info,
        updated_at: now_iso(),
        auto_harvested: true,
        ..Default::default()
    })
}

pub fn harvest_all() -> HashMap<String, bool> {
    arunika_contracts::perf::timed("engine.harvest_all", || {
        let mut results = HashMap::new();
        let harvesters: [(&str, fn() -> Option<CredentialEntry>); 5] = [
            ("codex", harvest_codex),
            ("claude", harvest_claude),
            ("opencode", harvest_opencode),
            ("kiro", harvest_kiro),
            ("antigravity", harvest_antigravity),
        ];

        with_store(|store| {
            let mut changed = false;
            for (name, func) in harvesters {
                if store.signed_out.contains(name) {
                    results.insert(name.to_string(), false);
                    continue;
                }
                if let Some(harvested) = func() {
                    let should_update = match store.entries.get(name) {
                        None => true,
                        Some(existing) => {
                            if !existing.auto_harvested && existing.account_email.is_some() && existing.expires_at.unwrap_or(0) >= harvested.expires_at.unwrap_or(0) {
                                false
                            } else {
                                let h_exp = harvested.expires_at.unwrap_or(0);
                                let e_exp = existing.expires_at.unwrap_or(0);
                                h_exp > e_exp
                                    || harvested.access_token != existing.access_token
                                    || (existing.account_email.is_none() && harvested.account_email.is_some())
                                    || harvested.account_email != existing.account_email
                                    || harvested.account_info != existing.account_info
                            }
                        }
                    };
                    if should_update {
                        store.entries.insert(name.to_string(), harvested);
                        changed = true;
                    }
                    results.insert(name.to_string(), true);
                } else {
                    results.insert(name.to_string(), store.entries.contains_key(name));
                }
            }
            if changed {
                save_store_to_disk(store);
            }
        });

        results
    })
}

fn refresh_lock_for(source: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>> =
        OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(source.to_string())
        .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

pub async fn ensure_fresh_credential(source: &str) -> Option<CredentialEntry> {
    if is_signed_out(source) {
        return None;
    }
    let mut entry = get_credential(source);
    if entry.is_none() {
        let _ = tokio::task::spawn_blocking(harvest_all).await;
        entry = get_credential(source);
    }
    let entry = entry?;

    let lead = refresh_lead_ms(source);
    if !is_expired(&entry, lead) {
        return Some(entry);
    }

    if source == "opencode" && entry.refresh_token.is_none() {
        return Some(entry);
    }

    let lock = refresh_lock_for(source);
    let _guard = lock.lock().await;
    if let Some(latest) = get_credential(source) {
        if !is_expired(&latest, lead) {
            return Some(latest);
        }
        if let Some(refreshed) = refresh_credential_source_inner(source, &latest).await {
            return Some(refreshed);
        }
    }

    harvest_all();
    let reharvested = get_credential(source)?;
    if !is_expired(&reharvested, 0) {
        return Some(reharvested);
    }
    if !is_expired(&entry, 0) {
        Some(entry)
    } else {
        Some(reharvested)
    }
}

pub async fn refresh_credential_source(
    source: &str,
    entry: &CredentialEntry,
) -> Option<CredentialEntry> {
    let lock = refresh_lock_for(source);
    let _guard = lock.lock().await;
    refresh_credential_source_inner(source, entry).await
}

pub async fn load_antigravity_code_assist(
    client: &reqwest::Client,
    access_token: &str,
) -> Option<Value> {
    let resp = client
        .post(ANTIGRAVITY_LOAD_CODE_ASSIST_URL)
        .header("Authorization", format!("Bearer {}", access_token))
        .header("Content-Type", "application/json")
        .header("User-Agent", ANTIGRAVITY_IDE_USER_AGENT)
        .header("x-request-source", "local")
        .json(&json!({
            "metadata": antigravity_client_metadata(),
            "mode": 1
        }))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}

pub async fn onboard_antigravity_user(
    client: &reqwest::Client,
    access_token: &str,
    tier_id: &str,
) -> Option<String> {
    let metadata = antigravity_client_metadata();
    for _ in 0..5 {
        let resp = match client
            .post(ANTIGRAVITY_ONBOARD_USER_URL)
            .header("Authorization", format!("Bearer {}", access_token))
            .header("Content-Type", "application/json")
            .header("User-Agent", ANTIGRAVITY_IDE_USER_AGENT)
            .header("x-request-source", "local")
            .json(&json!({
                "tier_id": tier_id,
                "metadata": metadata
            }))
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
        {
            Ok(r) => r,
            Err(_) => return None,
        };
        let status = resp.status();
        if status.is_success() {
            if let Ok(data) = resp.json::<Value>().await {
                if data.get("done").and_then(|v| v.as_bool()) == Some(true) {
                    return extract_cloudcode_project_id(
                        data.pointer("/response/cloudaicompanionProject"),
                    );
                }
            }
        } else if status.as_u16() != 429 && status.as_u16() < 500 {
            return None;
        }
        tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
    }
    None
}

fn extract_codex_claims(id_token: Option<&str>, access_token: &str) -> (Option<String>, Option<String>, Option<String>) {
    let id_payload = id_token.and_then(decode_jwt_payload);
    let at_payload = decode_jwt_payload(access_token);
    let email = id_payload
        .as_ref()
        .and_then(|p| p.get("email").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .or_else(|| {
            at_payload.as_ref().and_then(|p| {
                p.get("email")
                    .or_else(|| p.pointer("/https:~1~1api.openai.com~1profile/email"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
        });
    let account_id = id_payload
        .as_ref()
        .and_then(|p| {
            p.pointer("/https:~1~1api.openai.com~1auth/chatgpt_account_id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .or_else(|| {
            at_payload.as_ref().and_then(|p| {
                p.pointer("/https:~1~1api.openai.com~1auth/chatgpt_account_id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
        });
    let plan = id_payload
        .as_ref()
        .and_then(|p| {
            p.pointer("/https:~1~1api.openai.com~1auth/chatgpt_plan_type")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .or_else(|| {
            at_payload.as_ref().and_then(|p| {
                p.pointer("/https:~1~1api.openai.com~1auth/chatgpt_plan_type")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
        });
    (email, account_id, plan)
}

async fn refresh_credential_source_inner(
    source: &str,
    entry: &CredentialEntry,
) -> Option<CredentialEntry> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .ok()?;

    match source {
        "antigravity" => {
            if let Some(ref rt) = entry.refresh_token {
                let (client_id, client_secret) = antigravity_oauth_client();
                let cid = entry
                    .client_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&client_id);
                let csec = entry
                    .client_secret
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&client_secret);
                if !cid.is_empty() && !csec.is_empty() {
                    let form_body = format!(
                        "grant_type=refresh_token&refresh_token={}&client_id={}&client_secret={}",
                        url_encode(rt),
                        url_encode(cid),
                        url_encode(csec)
                    );
                    if let Ok(resp) = client
                        .post("https://oauth2.googleapis.com/token")
                        .header("Content-Type", "application/x-www-form-urlencoded")
                        .header("Accept", "application/json")
                        .body(form_body)
                        .send()
                        .await
                    {
                        if resp.status().is_success() {
                            if let Ok(data) = resp.json::<Value>().await {
                                if let Some(new_at) = data.get("access_token").and_then(|v| v.as_str()) {
                                    let new_rt = data
                                        .get("refresh_token")
                                        .and_then(|v| v.as_str())
                                        .map(|s| s.to_string())
                                        .or_else(|| entry.refresh_token.clone());
                                    let expires_in = data
                                        .get("expires_in")
                                        .and_then(|v| v.as_u64())
                                        .unwrap_or(3600);
                                    let updated = CredentialEntry {
                                        source: "antigravity".to_string(),
                                        access_token: new_at.to_string(),
                                        refresh_token: new_rt,
                                        id_token: data
                                            .get("id_token")
                                            .and_then(|v| v.as_str())
                                            .map(|s| s.to_string())
                                            .or_else(|| entry.id_token.clone()),
                                        expires_at: Some(now_ms() + expires_in * 1000),
                                        client_id: Some(cid.to_string()),
                                        client_secret: Some(csec.to_string()),
                                        region: None,
                                        profile_arn: None,
                                        project_id: entry.project_id.clone(),
                                        account_id: entry.account_id.clone(),
                                        account_email: entry.account_email.clone(),
                                        account_info: entry.account_info.clone(),
                                        updated_at: now_iso(),
                                        auto_harvested: entry.auto_harvested,
                                    };
                                    set_credential(updated.clone());
                                    return Some(updated);
                                }
                            }
                        }
                    }
                }
            }
            if let Some(fresh) = harvest_antigravity() {
                if !is_expired(&fresh, 60_000) {
                    set_credential(fresh.clone());
                    return Some(fresh);
                }
            }
            let _ = tokio::task::spawn_blocking(|| {
                #[cfg(windows)]
                use std::os::windows::process::CommandExt;
                #[cfg(windows)]
                const CREATE_NO_WINDOW: u32 = 0x08000000;

                let mut cmd = std::process::Command::new("agy");
                cmd.arg("models");
                #[cfg(windows)]
                cmd.creation_flags(CREATE_NO_WINDOW);
                cmd.output()
            })
            .await;
            if let Some(fresh) = harvest_antigravity() {
                set_credential(fresh.clone());
                return Some(fresh);
            }
            None
        }
        "kiro" => {
            let mut cur = entry.clone();
            if cur.refresh_token.is_none() || cur.client_id.is_none() || cur.client_secret.is_none()
            {
                if let Some(h) = harvest_kiro() {
                    cur = h;
                }
            }
            let cid_opt = cur.client_id.as_ref();
            let csec_opt = cur.client_secret.as_ref();
            let rt_opt = cur.refresh_token.as_ref();
            let region = cur.region.as_deref().unwrap_or("us-east-1");
            if !is_valid_aws_region(region) {
                return None;
            }
            let url = format!("https://oidc.{}.amazonaws.com/token", region);

            if let (Some(cid), Some(csec), Some(rt)) = (cid_opt, csec_opt, rt_opt) {
                if let Ok(resp) = client
                    .post(&url)
                    .json(&json!({
                        "clientId": cid,
                        "clientSecret": csec,
                        "grantType": "refresh_token",
                        "refreshToken": rt,
                    }))
                    .send()
                    .await
                {
                    if resp.status().is_success() {
                        if let Ok(data) = resp.json::<Value>().await {
                            if let Some(new_at) = data.get("accessToken").and_then(|v| v.as_str()) {
                                let new_rt = data
                                    .get("refreshToken")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string())
                                    .or_else(|| cur.refresh_token.clone());
                                let expires_in = data
                                    .get("expiresIn")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(3600);

                                let updated = CredentialEntry {
                                    source: "kiro".to_string(),
                                    access_token: new_at.to_string(),
                                    refresh_token: new_rt,
                                    id_token: cur.id_token.clone(),
                                    expires_at: Some(now_ms() + expires_in * 1000),
                                    client_id: Some(cid.clone()),
                                    client_secret: Some(csec.clone()),
                                    region: Some(region.to_string()),
                                    profile_arn: cur.profile_arn.clone(),
                                    project_id: None,
                                    account_id: cur.account_id.clone(),
                                    account_email: cur.account_email.clone(),
                                    account_info: cur.account_info.clone(),
                                    updated_at: now_iso(),
                                    auto_harvested: cur.auto_harvested,
                                };
                                set_credential(updated.clone());
                                return Some(updated);
                            }
                        }
                    }
                }
            }

            if let Some(h) = harvest_kiro() {
                if !is_expired(&h, 0) {
                    set_credential(h.clone());
                    return Some(h);
                }
            }

            None
        }
        "codex" => {
            let rt = entry.refresh_token.as_ref()?;
            let form_body = format!(
                "grant_type=refresh_token&refresh_token={}&client_id={}&scope={}",
                url_encode(rt),
                url_encode(CODEX_CLIENT_ID),
                url_encode("openid profile email offline_access")
            );
            let resp = client
                .post("https://auth.openai.com/oauth/token")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("Accept", "application/json")
                .body(form_body)
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let data: Value = resp.json().await.ok()?;
            let new_at = data
                .get("access_token")
                .and_then(|v| v.as_str())?
                .to_string();
            let new_rt = data
                .get("refresh_token")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| entry.refresh_token.clone());
            let new_id_token = data
                .get("id_token")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| entry.id_token.clone());
            let (email, account_id, plan) = extract_codex_claims(new_id_token.as_deref(), &new_at);
            let expires_at = decode_jwt_payload(&new_at)
                .and_then(|p| p.get("exp").and_then(|v| v.as_u64()))
                .map(|exp| exp * 1000)
                .or_else(|| {
                    data.get("expires_in")
                        .and_then(|v| v.as_u64())
                        .map(|s| now_ms() + s * 1000)
                });
            let updated = CredentialEntry {
                source: "codex".to_string(),
                access_token: new_at,
                refresh_token: new_rt,
                id_token: new_id_token,
                expires_at,
                client_id: None,
                client_secret: None,
                region: None,
                profile_arn: entry.profile_arn.clone(),
                project_id: None,
                account_id: account_id.or_else(|| entry.account_id.clone()),
                account_email: email.or_else(|| entry.account_email.clone()),
                account_info: plan
                    .map(|p| format!("ChatGPT {}", p))
                    .or_else(|| entry.account_info.clone()),
                updated_at: now_iso(),
                auto_harvested: entry.auto_harvested,
            };
            set_credential(updated.clone());
            Some(updated)
        }
        "claude" => {
            let rt = entry.refresh_token.as_ref()?;
            let resp = client
                .post(CLAUDE_TOKEN_URL)
                .header("Accept", "application/json")
                .json(&json!({
                    "grant_type": "refresh_token",
                    "refresh_token": rt,
                    "client_id": CLAUDE_CLIENT_ID,
                }))
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let data: Value = resp.json().await.ok()?;
            let new_at = data
                .get("access_token")
                .and_then(|v| v.as_str())?
                .to_string();
            let new_rt = data
                .get("refresh_token")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| entry.refresh_token.clone());
            let expires_in = data
                .get("expires_in")
                .and_then(|v| v.as_u64())
                .unwrap_or(3600);
            let updated = CredentialEntry {
                source: "claude".to_string(),
                access_token: new_at,
                refresh_token: new_rt,
                id_token: entry.id_token.clone(),
                expires_at: Some(now_ms() + expires_in * 1000),
                client_id: None,
                client_secret: None,
                region: None,
                profile_arn: entry.profile_arn.clone(),
                project_id: None,
                account_id: entry.account_id.clone(),
                account_email: entry.account_email.clone(),
                account_info: entry.account_info.clone(),
                updated_at: now_iso(),
                auto_harvested: entry.auto_harvested,
            };
            set_credential(updated.clone());
            Some(updated)
        }
        "opencode" => {
            let rt = entry.refresh_token.as_ref()?;
            let resp = client
                .post(format!("{}/auth/device/token", OPENCODE_CONSOLE_SERVER))
                .header("Content-Type", "application/json")
                .header("Accept", "application/json")
                .header("User-Agent", OPENCODE_USER_AGENT)
                .json(&json!({
                    "grant_type": "refresh_token",
                    "refresh_token": rt,
                    "client_id": OPENCODE_CLIENT_ID
                }))
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let data: Value = resp.json().await.ok()?;
            let new_at = data
                .get("access_token")
                .and_then(|v| v.as_str())?
                .to_string();
            let new_rt = data
                .get("refresh_token")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| entry.refresh_token.clone());
            let expires_in = data
                .get("expires_in")
                .and_then(|v| v.as_u64())
                .unwrap_or(3600);
            let updated = CredentialEntry {
                source: "opencode".to_string(),
                access_token: new_at,
                refresh_token: new_rt,
                id_token: entry.id_token.clone(),
                expires_at: Some(now_ms() + expires_in * 1000),
                client_id: None,
                client_secret: None,
                region: None,
                profile_arn: None,
                project_id: None,
                account_id: entry.account_id.clone(),
                account_email: entry.account_email.clone(),
                account_info: entry.account_info.clone(),
                updated_at: now_iso(),
                auto_harvested: entry.auto_harvested,
            };
            set_credential(updated.clone());
            Some(updated)
        }
        _ => None,
    }
}

pub fn parse_reset_time_iso(val: Option<&Value>) -> Option<String> {
    let v = val?;
    if let Some(n) = v.as_f64() {
        if !n.is_finite() || n <= 0.0 {
            return None;
        }
        let ms = if n < 1e12 { (n * 1000.0) as i64 } else { n as i64 };
        return chrono::DateTime::from_timestamp_millis(ms)
            .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    }
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(ts) = trimmed.parse::<i64>() {
                let ms = if ts < 1_000_000_000_000 { ts * 1000 } else { ts };
                return chrono::DateTime::from_timestamp_millis(ms)
                    .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
            }
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
            return Some(dt.with_timezone(&chrono::Utc).to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
        }
        return Some(trimmed.to_string());
    }
    None
}

fn make_quota_bucket(
    id: &str,
    label: &str,
    used: f64,
    total: f64,
    remaining_pct: f64,
    unit: &str,
    reset_at: Option<String>,
) -> Value {
    let pct = remaining_pct.clamp(0.0, 100.0);
    let rem_val = (total - used).max(0.0);
    json!({
        "id": id,
        "label": label,
        "displayName": label,
        "used": used,
        "total": total,
        "remaining": pct.round() as i64,
        "remainingValue": rem_val,
        "remainingPercentage": pct,
        "unit": unit,
        "unlimited": false,
        "resetAt": reset_at,
        "exhausted": pct <= 0.0
    })
}

pub fn parse_antigravity_weekly_summary(data: &Value) -> Vec<Value> {
    let groups = data
        .get("groups")
        .and_then(|v| v.as_array())
        .or_else(|| data.pointer("/quotaSummary/groups").and_then(|v| v.as_array()));
    let Some(groups) = groups else {
        return Vec::new();
    };

    let mut out = Vec::new();
    let mut seen = BTreeSet::new();

    for group in groups {
        let display_name = group
            .get("displayName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        let buckets = match group.get("buckets").and_then(|v| v.as_array()) {
            Some(arr) => arr,
            None => continue,
        };

        let (weekly_key, weekly_name, session_key, session_name) = if display_name.contains("argon") {
            ("gemini_argon_weekly", "Gemini 4 Argon (Weekly)", "gemini_argon_session", "Gemini 4 Argon (5h)")
        } else if display_name.contains("gemini") {
            ("gemini_weekly", "Gemini (Weekly)", "gemini_session", "Gemini (5h)")
        } else if display_name.contains("claude") || display_name.contains("gpt") {
            ("claude_gpt_weekly", "Claude & GPT (Weekly)", "claude_gpt_session", "Claude & GPT (5h)")
        } else {
            continue;
        };

        for bucket in buckets {
            let window = bucket
                .get("window")
                .or_else(|| bucket.get("displayName"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_lowercase();
            let is_weekly = window.contains("weekly") || window.contains("7d") || window.contains("week");
            let disabled = bucket.get("disabled").and_then(|v| v.as_bool()).unwrap_or(false);
            if disabled && is_weekly {
                continue;
            }
            let frac = if disabled {
                0.0
            } else {
                match bucket.get("remainingFraction").and_then(|v| v.as_f64()) {
                    Some(f) if f.is_finite() => f.clamp(0.0, 1.0),
                    _ => continue,
                }
            };
            let (key, name) = if is_weekly {
                (weekly_key, weekly_name)
            } else {
                (session_key, session_name)
            };
            if !seen.insert(key.to_string()) {
                continue;
            }
            let total = 1000.0;
            let rem = (total * frac).round();
            let used = (total - rem).max(0.0);
            let reset_at = parse_reset_time_iso(bucket.get("resetTime"));
            out.push(make_quota_bucket(key, name, used, total, frac * 100.0, "", reset_at));
        }
    }
    out
}

pub fn parse_antigravity_model_quotas(data: &Value, is_free_tier: bool) -> Vec<Value> {
    if is_free_tier {
        return Vec::new();
    }
    let Some(models) = data.get("models").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    const IMPORTANT: &[&str] = &[
        "gemini-4-hydrogen-xhigh",
        "gemini-4-hydrogen-high",
        "gemini-4-hydrogen-medium",
        "gemini-4-hydrogen-low",
        "gemini-4-carbon-high",
        "gemini-4-carbon-medium",
        "gemini-4-carbon-low",
        "gemini-4-argon-high",
        "gemini-4-argon-medium",
        "gemini-4-argon-low",
        "gemini-4-neon-xhigh",
        "gemini-4-neon-high",
        "gemini-4-neon-medium",
        "gemini-4-neon-low",
        "gemini-3.8-flash-high",
        "gemini-3.8-flash-medium",
        "gemini-3.8-flash-low",
        "gemini-3.7-flash-high",
        "gemini-3.7-flash-medium",
        "gemini-3.7-flash-low",
        "gemini-3.6-flash-high",
        "gemini-3.6-flash-medium",
        "gemini-3.6-flash-low",
        "gemini-3.1-pro-high",
        "gemini-pro-agent",
        "gemini-3.1-pro-low",
        "claude-sonnet-5-5-max",
        "claude-sonnet-5-5-high",
        "claude-sonnet-5-5-medium",
        "claude-sonnet-5-5-low",
        "claude-sonnet-5-5",
        "claude-opus-5-5-max",
        "claude-opus-5-5-high",
        "claude-opus-5-5-medium",
        "claude-opus-5-5-low",
        "claude-opus-5-5",
        "claude-sonnet-4-6",
        "claude-opus-4-6-thinking",
        "gpt-oss-120b-medium",
        "gemini-3.1-flash-image",
    ];

    let mut out = Vec::new();
    for (key, info) in models {
        let is_internal = info.get("isInternal").and_then(|v| v.as_bool()).unwrap_or(false);
        if is_internal || !IMPORTANT.contains(&key.as_str()) {
            continue;
        }
        let Some(qi) = info.get("quotaInfo") else {
            continue;
        };
        let frac = qi
            .get("remainingFraction")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        let total = 1000.0;
        let rem = (total * frac).round();
        let used = (total - rem).max(0.0);
        let label = info
            .get("displayName")
            .and_then(|v| v.as_str())
            .unwrap_or(key.as_str());
        let reset_at = parse_reset_time_iso(qi.get("resetTime"));
        out.push(make_quota_bucket(key, label, used, total, frac * 100.0, "", reset_at));
    }
    out.sort_by(|a, b| {
        a.get("id")
            .and_then(|v| v.as_str())
            .cmp(&b.get("id").and_then(|v| v.as_str()))
    });
    out
}

pub fn reconcile_antigravity_quotas(model_buckets: &[Value], mut summary_buckets: Vec<Value>) -> Vec<Value> {
    let families: [(&str, fn(&str) -> bool); 3] = [
        ("gemini_argon_session", |id| id.starts_with("gemini-") && id.contains("argon")),
        ("gemini_session", |id| id.starts_with("gemini-") && !id.contains("image") && !id.contains("argon")),
        ("claude_gpt_session", |id| id.starts_with("claude-")),
    ];
    for (session_id, matcher) in families {
        let members: Vec<&Value> = model_buckets
            .iter()
            .filter(|b| b.get("id").and_then(|v| v.as_str()).map(matcher).unwrap_or(false))
            .collect();
        if members.is_empty() {
            continue;
        }
        let all_exhausted = members
            .iter()
            .all(|b| b.get("remainingPercentage").and_then(|v| v.as_f64()).unwrap_or(0.0) <= 0.0);
        if !all_exhausted {
            continue;
        }
        let max_reset = members
            .iter()
            .filter_map(|b| b.get("resetAt").and_then(|v| v.as_str()))
            .max()
            .map(|s| s.to_string());
        for s in &mut summary_buckets {
            if s.get("id").and_then(|v| v.as_str()) == Some(session_id) {
                if s.get("remainingPercentage").and_then(|v| v.as_f64()).unwrap_or(0.0) > 0.0 {
                    let total = s.get("total").and_then(|v| v.as_f64()).unwrap_or(1000.0);
                    s["used"] = json!(total);
                    s["remaining"] = json!(0);
                    s["remainingValue"] = json!(0.0);
                    s["remainingPercentage"] = json!(0.0);
                    s["exhausted"] = json!(true);
                    if let Some(ref mr) = max_reset {
                        s["resetAt"] = json!(mr);
                    }
                }
            }
        }
    }
    let mut combined = summary_buckets;
    combined.extend(model_buckets.iter().cloned());
    combined
}

pub fn parse_claude_quotas(data: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let Some(obj) = data.as_object() else {
        return out;
    };
    let push_window = |out: &mut Vec<Value>, id: &str, w: &Value| {
        if let Some(util) = w.get("utilization").and_then(|v| v.as_f64()) {
            let used = util.clamp(0.0, 100.0);
            let rem_pct = (100.0 - used).max(0.0);
            let reset_at = parse_reset_time_iso(w.get("resets_at"));
            out.push(make_quota_bucket(id, id, used, 100.0, rem_pct, "%", reset_at));
        }
    };
    if let Some(fh) = obj.get("five_hour") {
        push_window(&mut out, "session (5h)", fh);
    }
    if let Some(sd) = obj.get("seven_day") {
        push_window(&mut out, "weekly (7d)", sd);
    }
    for (key, val) in obj {
        if let Some(suffix) = key.strip_prefix("seven_day_") {
            let label = format!("weekly {} (7d)", suffix);
            push_window(&mut out, &label, val);
        }
    }
    if let Some(limits) = obj.get("limits").and_then(|v| v.as_array()) {
        for limit in limits {
            if limit.get("kind").and_then(|v| v.as_str()) != Some("weekly_scoped") {
                continue;
            }
            let model_name = limit
                .pointer("/scope/model/display_name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_lowercase())
                .unwrap_or_default();
            let Some(pct) = limit.get("percent").and_then(|v| v.as_f64()) else {
                continue;
            };
            if model_name.is_empty() {
                continue;
            }
            let used = pct.clamp(0.0, 100.0);
            let rem_pct = (100.0 - used).max(0.0);
            let label = format!("weekly {} (7d)", model_name);
            let reset_at = parse_reset_time_iso(limit.get("resets_at"));
            out.push(make_quota_bucket(&label, &label, used, 100.0, rem_pct, "%", reset_at));
        }
    }
    out
}

fn format_codex_window_duration(secs: u64) -> String {
    if secs >= 86_400 {
        format!("{}d", ((secs as f64) / 86_400.0).round() as u64)
    } else if secs >= 3_600 {
        format!("{}h", ((secs as f64) / 3_600.0).round() as u64)
    } else if secs >= 60 {
        format!("{}m", ((secs as f64) / 60.0).round() as u64)
    } else {
        format!("{}s", secs)
    }
}

fn format_codex_window_label(prefix: &str, kind: &str, window: &Value) -> String {
    let win_secs = window
        .get("limit_window_seconds")
        .or_else(|| window.get("window_seconds"))
        .and_then(|v| v.as_u64())
        .filter(|&s| s > 0);
    if prefix.is_empty() {
        match win_secs {
            Some(secs) if secs >= 25 * 86_400 => {
                format!("monthly ({})", format_codex_window_duration(secs))
            }
            Some(secs) if secs >= 6 * 86_400 => {
                format!("weekly ({})", format_codex_window_duration(secs))
            }
            Some(secs) => {
                format!("session ({})", format_codex_window_duration(secs))
            }
            None => {
                if kind == "session" {
                    "primary".to_string()
                } else {
                    "secondary".to_string()
                }
            }
        }
    } else {
        match win_secs {
            Some(secs) => format!("{} ({})", prefix, format_codex_window_duration(secs)),
            None => format!("{} ({})", prefix, kind),
        }
    }
}

fn append_codex_windows(out: &mut Vec<Value>, prefix: &str, snapshot: Option<&Value>) {
    let Some(snap) = snapshot else {
        return;
    };
    let rl = snap
        .get("rate_limit")
        .filter(|v| v.is_object())
        .unwrap_or(snap);
    for (kind, keys) in [
        ("session", ["primary_window", "primary"]),
        ("weekly", ["secondary_window", "secondary"]),
    ] {
        let win = rl
            .get(keys[0])
            .or_else(|| rl.get(keys[1]))
            .or_else(|| snap.get(keys[0]))
            .or_else(|| snap.get(keys[1]))
            .filter(|v| v.is_object());
        if let Some(w) = win {
            let used = w
                .get("used_percent")
                .or_else(|| w.get("percent_used"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
                .clamp(0.0, 100.0);
            let rem_pct = (100.0 - used).max(0.0);
            let reset_at = parse_reset_time_iso(
                w.get("reset_at")
                    .or_else(|| w.get("resets_at"))
                    .or_else(|| w.get("resetAt")),
            );
            let id = if prefix.is_empty() {
                kind.to_string()
            } else {
                format!("{}_{}", prefix, kind)
            };
            let label = format_codex_window_label(prefix, kind, w);
            out.push(make_quota_bucket(&id, &label, used, 100.0, rem_pct, "%", reset_at));
        }
    }
}

pub fn parse_codex_quotas(data: &Value) -> (String, Vec<Value>, bool, u64) {
    let mut buckets = Vec::new();
    let normal = data
        .get("rate_limit")
        .or_else(|| data.get("rate_limits"))
        .or_else(|| data.pointer("/rate_limits_by_limit_id/codex"));
    let review = data
        .get("code_review_rate_limit")
        .or_else(|| data.get("review_rate_limit"))
        .or_else(|| data.pointer("/rate_limits_by_limit_id/code_review"))
        .or_else(|| data.pointer("/rate_limits_by_limit_id/codex_review"))
        .or_else(|| data.pointer("/rate_limits_by_limit_id/review"))
        .or_else(|| {
            data.get("additional_rate_limits")
                .and_then(|v| v.as_array())
                .and_then(|arr| {
                    arr.iter().find(|e| {
                        let id = e
                            .get("limit_name")
                            .or_else(|| e.get("metered_feature"))
                            .or_else(|| e.get("id"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_lowercase();
                        id.contains("review")
                    })
                })
        });
    let spark = data
        .get("spark_rate_limit")
        .or_else(|| data.get("gpt_5_3_codex_spark_rate_limit"))
        .or_else(|| data.pointer("/rate_limits_by_limit_id/gpt-5.3-codex-spark"))
        .or_else(|| data.pointer("/rate_limits_by_limit_id/gpt_5_3_codex_spark"))
        .or_else(|| data.pointer("/rate_limits_by_limit_id/spark"))
        .or_else(|| {
            data.get("additional_rate_limits")
                .and_then(|v| v.as_array())
                .and_then(|arr| {
                    arr.iter().find(|e| {
                        let id = e
                            .get("limit_name")
                            .or_else(|| e.get("metered_feature"))
                            .or_else(|| e.get("id"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_lowercase();
                        id.contains("spark")
                    })
                })
        });

    append_codex_windows(&mut buckets, "", normal);
    append_codex_windows(&mut buckets, "review", review);
    append_codex_windows(&mut buckets, "spark", spark);

    let plan = data
        .get("plan_type")
        .or_else(|| data.pointer("/summary/plan"))
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    let limit_reached = normal
        .and_then(|s| s.get("limit_reached").or_else(|| s.pointer("/rate_limit/limit_reached")))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let reset_credits = data
        .pointer("/rate_limit_reset_credits/available_count")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    (plan, buckets, limit_reached, reset_credits)
}

pub fn parse_kiro_quotas(data: &Value) -> (String, Vec<Value>) {
    let mut buckets = Vec::new();
    let reset_at = parse_reset_time_iso(data.get("nextDateReset").or_else(|| data.get("resetDate")));
    if let Some(list) = data.get("usageBreakdownList").and_then(|v| v.as_array()) {
        for item in list {
            let rtype = item
                .get("resourceType")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_lowercase();
            let used = item
                .get("currentUsageWithPrecision")
                .or_else(|| item.get("currentUsage"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let total = item
                .get("usageLimitWithPrecision")
                .or_else(|| item.get("usageLimit"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let pct = if total > 0.0 {
                ((total - used) / total * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            let label = item
                .get("displayName")
                .or_else(|| item.get("resourceType"))
                .and_then(|v| v.as_str())
                .unwrap_or(&rtype);
            buckets.push(make_quota_bucket(&rtype, label, used, total, pct, "credits", reset_at.clone()));

            if let Some(ft) = item.get("freeTrialInfo") {
                let ft_used = ft
                    .get("currentUsageWithPrecision")
                    .or_else(|| ft.get("currentUsage"))
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                let ft_total = ft
                    .get("usageLimitWithPrecision")
                    .or_else(|| ft.get("usageLimit"))
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                let ft_pct = if ft_total > 0.0 {
                    ((ft_total - ft_used) / ft_total * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                };
                let ft_reset = parse_reset_time_iso(ft.get("freeTrialExpiry")).or_else(|| reset_at.clone());
                let ft_id = format!("{}_freetrial", rtype);
                let ft_label = format!("{} (Free Trial)", label);
                buckets.push(make_quota_bucket(&ft_id, &ft_label, ft_used, ft_total, ft_pct, "credits", ft_reset));
            }
        }
    }
    let plan = data
        .pointer("/subscriptionInfo/subscriptionTitle")
        .and_then(|v| v.as_str())
        .unwrap_or("Kiro")
        .to_string();
    (plan, buckets)
}

pub fn parse_opencode_quotas(data: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let Some(usage) = data.get("usage").and_then(|v| v.as_object()) else {
        return out;
    };
    for (period, label) in [("rolling", "Rolling"), ("weekly", "Weekly"), ("monthly", "Monthly")] {
        if let Some(q) = usage.get(period).and_then(|v| v.as_object()) {
            let pct = q
                .get("percent")
                .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok())));
            if let Some(p) = pct {
                let used = p.clamp(0.0, 100.0);
                let rem_pct = (100.0 - used).max(0.0);
                let reset_at = parse_reset_time_iso(q.get("resetsAt"));
                out.push(make_quota_bucket(period, label, used, 100.0, rem_pct, "%", reset_at));
            }
        }
    }
    out
}

fn quota_cache() -> &'static Mutex<HashMap<String, (u64, Value)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (u64, Value)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn claude_quota_cooldown() -> &'static Mutex<HashMap<String, u64>> {
    static CD: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    CD.get_or_init(|| Mutex::new(HashMap::new()))
}

pub async fn fetch_all_quotas() -> Value {
    let creds = get_all_credentials();
    let mut out = serde_json::Map::new();
    let cached_map = quota_cache()
        .lock()
        .ok()
        .map(|g| g.clone())
        .unwrap_or_default();

    for source in ["codex", "claude", "opencode", "kiro", "antigravity"] {
        if let Some(entry) = creds.get(source) {
            if let Some((_, cached)) = cached_map.get(source) {
                let plan = cached
                    .get("plan")
                    .and_then(|v| v.as_str())
                    .unwrap_or(source)
                    .to_string();
                let buckets = cached
                    .get("buckets")
                    .cloned()
                    .unwrap_or_else(|| Value::Array(Vec::new()));
                out.insert(
                    source.to_string(),
                    json!({
                        "source": source,
                        "plan": plan,
                        "message": cached.get("message").cloned(),
                        "windows": buckets,
                        "extraInfo": entry.account_info,
                        "fetchedAt": now_iso(),
                    }),
                );
                continue;
            }
            let plan = match source {
                "codex" => decode_jwt_payload(&entry.access_token)
                    .and_then(|p| {
                        p.pointer("/https:~1~1api.openai.com~1auth/chatgpt_plan_type")
                            .and_then(|v| v.as_str())
                            .map(|s| format!("ChatGPT {}", s))
                    })
                    .unwrap_or_else(|| "ChatGPT".to_string()),
                "claude" => entry
                    .account_info
                    .as_deref()
                    .map(|s| s.replace("subscription: ", "Claude "))
                    .unwrap_or_else(|| "Claude Code".to_string()),
                "opencode" => "OpenCode Zen".to_string(),
                "kiro" => format!("Kiro ({})", entry.region.as_deref().unwrap_or("us-east-1")),
                "antigravity" => "Google Antigravity".to_string(),
                _ => source.to_string(),
            };
            out.insert(
                source.to_string(),
                json!({
                    "source": source,
                    "plan": plan,
                    "windows": [],
                    "extraInfo": entry.account_info,
                    "fetchedAt": now_iso(),
                }),
            );
        }
    }

    Value::Object(out)
}

pub fn register_local_cli_to_config(bridge_port: u16) {
    let config_path = arunika_config_dir().join("arunika.json");
    let mut cfg: Value = if let Ok(raw) = std::fs::read_to_string(&config_path) {
        serde_json::from_str(&raw).unwrap_or_else(|_| json!({}))
    } else {
        json!({})
    };

    if !cfg.is_object() {
        cfg = json!({});
    }
    if cfg.get("provider").and_then(|v| v.as_object()).is_none() {
        cfg["provider"] = json!({});
    }

    let creds = get_all_credentials();
    let mut models = serde_json::Map::new();

    for source in ["codex", "claude", "kiro", "antigravity", "opencode", "9router"] {
        if source != "9router" && !creds.contains_key(source) {
            continue;
        }
        if let Some(live_list) = crate::provider::local_cli::get_cached_live_models(source) {
            let ctx_limit = if source == "antigravity" { 1_000_000 } else { 200_000 };
            let out_limit = if source == "antigravity" { 65_536 } else { 32_768 };
            for id in live_list {
                models.insert(
                    id.clone(),
                    json!({
                        "name": id,
                        "attachment": true,
                        "reasoning": true,
                        "tool_call": true,
                        "limit": { "context": ctx_limit, "output": out_limit }
                    }),
                );
            }
        }
    }

    if !models.is_empty() {
        let desired = json!({
            "name": "Local CLI (Zero-Config)",
            "npm": "@ai-sdk/openai-compatible",
            "api": format!("http://127.0.0.1:{}/v1", bridge_port),
            "options": {
                "baseURL": format!("http://127.0.0.1:{}/v1", bridge_port),
                "apiKey": "local-cli-bridge"
            },
            "models": models
        });
        if cfg["provider"].get("local-cli") != Some(&desired) {
            cfg["provider"]["local-cli"] = desired;
            let _ = std::fs::write(
                &config_path,
                serde_json::to_string_pretty(&cfg).unwrap_or_default(),
            );
            crate::provider::config::invalidate_arunika_config_cache();
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OauthResult {
    pub request_id: String,
    pub target: String,
    pub status: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_url: Option<String>,
    pub updated_at: u64,
}

static OAUTH_RESULTS: OnceLock<Mutex<HashMap<String, OauthResult>>> = OnceLock::new();

fn update_oauth_result(res: OauthResult) {
    let m = OAUTH_RESULTS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut guard) = m.lock() {
        guard.insert(res.request_id.clone(), res);
    }
}

pub fn get_oauth_status(request_id: &str) -> Option<OauthResult> {
    let m = OAUTH_RESULTS.get_or_init(|| Mutex::new(HashMap::new()));
    m.lock().ok()?.get(request_id).cloned()
}

pub fn is_safe_browser_url(url: &str) -> bool {
    if url.is_empty() || url.len() > 2048 {
        return false;
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return false;
    }
    !url.chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '&' | '|' | '^' | '%' | '"' | '\'' | '`' | '<' | '>'))
}

pub fn open_browser_url(url: &str) {
    if !is_safe_browser_url(url) {
        return;
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

fn generate_pkce_pair() -> (String, String) {
    let seed = format!(
        "{}-{}-{}-pkce-arunika-rust",
        now_ms(),
        std::process::id(),
        gen_id("pkce")
    );
    let mut hasher1 = Sha256::new();
    hasher1.update(seed.as_bytes());
    let hash1 = hasher1.finalize();
    let mut hasher2 = Sha256::new();
    hasher2.update(&hash1);
    hasher2.update(b"arunika-verifier");
    let hash2 = hasher2.finalize();
    let mut combined = Vec::with_capacity(64);
    combined.extend_from_slice(&hash1);
    combined.extend_from_slice(&hash2);
    let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&combined[..48]);

    let mut ch_hasher = Sha256::new();
    ch_hasher.update(verifier.as_bytes());
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ch_hasher.finalize());
    (verifier, challenge)
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

pub async fn start_oauth_session(target: &str, open_browser: bool) -> Result<Value, String> {
    let request_id = gen_id("oauth");
    let target_str = target.to_string();
    clear_signed_out(target);

    if target == "antigravity" {
        let (client_id, client_secret) = antigravity_oauth_client();
        if client_id.is_empty() || client_secret.is_empty() {
            return Err(
                "ANTIGRAVITY_OAUTH_CLIENT_ID and ANTIGRAVITY_OAUTH_CLIENT_SECRET are not configured. Set them in the environment or sign in via 'agy login'."
                    .to_string(),
            );
        }
        let state = gen_id("st");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("Failed to bind local OAuth callback port: {}", e))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let redirect_uri = format!("http://localhost:{}/callback", port);
        let scopes = [
            "https://www.googleapis.com/auth/cloud-platform",
            "https://www.googleapis.com/auth/userinfo.email",
            "https://www.googleapis.com/auth/userinfo.profile",
            "https://www.googleapis.com/auth/cclog",
            "https://www.googleapis.com/auth/experimentsandconfigs",
        ]
        .join(" ");
        let auth_url = format!(
            "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&response_type=code&redirect_uri={}&scope={}&state={}&access_type=offline&prompt=consent",
            url_encode(&client_id),
            url_encode(&redirect_uri),
            url_encode(&scopes),
            url_encode(&state)
        );

        update_oauth_result(OauthResult {
            request_id: request_id.clone(),
            target: target_str.clone(),
            status: "pending".to_string(),
            message: "Waiting for Google OAuth login in browser...".to_string(),
            auth_url: Some(auth_url.clone()),
            updated_at: now_ms(),
        });

        if open_browser {
            open_browser_url(&auth_url);
        }

        let req_id_clone = request_id.clone();
        let redirect_clone = redirect_uri.clone();
        tokio::spawn(async move {
            let accept_res = tokio::time::timeout(
                std::time::Duration::from_secs(300),
                listener.accept(),
            )
            .await;

            if let Ok(Ok((mut stream, _))) = accept_res {
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req_str = String::from_utf8_lossy(&buf[..n]);
                let (code_opt, state_opt, origin_ok) = parse_callback_request(&req_str);
                let state_ok = state_opt.as_deref() == Some(state.as_str());

                if !origin_ok || !state_ok || code_opt.is_none() {
                    let html = "HTTP/1.1 400 Bad Request\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<!DOCTYPE html><html><body style=\"background:#0c0c0e;color:#fff;font-family:sans-serif;display:flex;align-items:center;justify-content:center;height:100vh;margin:0\"><div style=\"text-align:center;padding:32px;border:1px solid #27272a;border-radius:16px\"><h2>OAuth Failed</h2><p style=\"color:#a1a1aa\">Invalid callback state or origin.</p></div></body></html>";
                    let _ = stream.write_all(html.as_bytes()).await;
                    let _ = stream.shutdown().await;
                    update_oauth_result(OauthResult {
                        request_id: req_id_clone,
                        target: "antigravity".to_string(),
                        status: "error".to_string(),
                        message: "OAuth callback validation failed.".to_string(),
                        auth_url: None,
                        updated_at: now_ms(),
                    });
                    return;
                }

                let html = "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<!DOCTYPE html><html><body style=\"background:#0c0c0e;color:#fff;font-family:sans-serif;display:flex;align-items:center;justify-content:center;height:100vh;margin:0\"><div style=\"text-align:center;padding:32px;border:1px solid #27272a;border-radius:16px\"><h2>Signed in to Arunika</h2><p style=\"color:#a1a1aa\">You can close this tab and return to Arunika.</p><script>setTimeout(()=>window.close(),1200)</script></div></body></html>";
                let _ = stream.write_all(html.as_bytes()).await;
                let _ = stream.shutdown().await;

                let code = code_opt.unwrap_or_default();
                let http = reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(20))
                    .build()
                    .unwrap_or_default();
                let form_body = format!(
                    "grant_type=authorization_code&client_id={}&client_secret={}&code={}&redirect_uri={}",
                    url_encode(&client_id),
                    url_encode(&client_secret),
                    url_encode(&code),
                    url_encode(&redirect_clone)
                );
                if let Ok(resp) = http
                    .post("https://oauth2.googleapis.com/token")
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .header("Accept", "application/json")
                    .body(form_body)
                    .send()
                    .await
                {
                    if resp.status().is_success() {
                        if let Ok(tok_json) = resp.json::<Value>().await {
                            if let Some(at) = tok_json.get("access_token").and_then(|v| v.as_str()) {
                                let rt = tok_json
                                    .get("refresh_token")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string());
                                let exp_in = tok_json
                                    .get("expires_in")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(3600);
                                let email = match http
                                    .get("https://www.googleapis.com/oauth2/v1/userinfo?alt=json")
                                    .header("Authorization", format!("Bearer {}", at))
                                    .header("x-request-source", "local")
                                    .send()
                                    .await
                                {
                                    Ok(ur) if ur.status().is_success() => ur
                                        .json::<Value>()
                                        .await
                                        .ok()
                                        .and_then(|u| {
                                            u.get("email")
                                                .and_then(|v| v.as_str())
                                                .map(|s| s.to_string())
                                        }),
                                    _ => None,
                                };

                                let mut project_id = None;
                                let mut tier_id = "legacy-tier".to_string();
                                if let Some(load_data) = load_antigravity_code_assist(&http, at).await {
                                    project_id = extract_cloudcode_project_id(
                                        load_data.get("cloudaicompanionProject"),
                                    );
                                    if let Some(tiers) = load_data
                                        .get("allowedTiers")
                                        .and_then(|v| v.as_array())
                                    {
                                        for tier in tiers {
                                            if tier.get("isDefault").and_then(|v| v.as_bool())
                                                == Some(true)
                                            {
                                                if let Some(tid) =
                                                    tier.get("id").and_then(|v| v.as_str())
                                                {
                                                    tier_id = tid.trim().to_string();
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                                if project_id.is_none() {
                                    project_id = onboard_antigravity_user(&http, at, &tier_id).await;
                                }

                                let info = email
                                    .clone()
                                    .or_else(|| Some("Google Antigravity".to_string()));
                                set_credential(CredentialEntry {
                                    source: "antigravity".to_string(),
                                    access_token: at.to_string(),
                                    refresh_token: rt,
                                    id_token: tok_json
                                        .get("id_token")
                                        .and_then(|v| v.as_str())
                                        .map(|s| s.to_string()),
                                    expires_at: Some(now_ms() + exp_in * 1000),
                                    client_id: Some(client_id.clone()),
                                    client_secret: Some(client_secret.clone()),
                                    project_id,
                                    account_email: email,
                                    account_info: info,
                                    updated_at: now_iso(),
                                    auto_harvested: false,
                                    ..Default::default()
                                });
                                register_local_cli_to_config(20188);
                                update_oauth_result(OauthResult {
                                    request_id: req_id_clone,
                                    target: "antigravity".to_string(),
                                    status: "success".to_string(),
                                    message: "Signed in to Google Antigravity via browser OAuth!"
                                        .to_string(),
                                    auth_url: None,
                                    updated_at: now_ms(),
                                });
                                return;
                            }
                        }
                    }
                }
            }

            update_oauth_result(OauthResult {
                request_id: req_id_clone,
                target: "antigravity".to_string(),
                status: "error".to_string(),
                message: "Google OAuth callback failed or timed out.".to_string(),
                auth_url: None,
                updated_at: now_ms(),
            });
        });

        return Ok(json!({
            "requestId": request_id,
            "target": target_str,
            "authUrl": auth_url
        }));
    }

    if target == "opencode" {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| e.to_string())?;
        let dev_resp = client
            .post(format!("{}/auth/device/code", OPENCODE_CONSOLE_SERVER))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .header("User-Agent", OPENCODE_USER_AGENT)
            .json(&json!({
                "client_id": OPENCODE_CLIENT_ID,
                "supports_org_scope": true
            }))
            .send()
            .await
            .map_err(|e| format!("OpenCode device sign-in failed: {}", e))?;
        if !dev_resp.status().is_success() {
            return Err(format!(
                "OpenCode device sign-in returned HTTP {}",
                dev_resp.status()
            ));
        }
        let dev_json: Value = dev_resp.json().await.map_err(|e| e.to_string())?;
        let device_code = dev_json
            .get("device_code")
            .and_then(|v| v.as_str())
            .ok_or("Missing device_code")?
            .to_string();
        let raw_url = dev_json
            .get("verification_uri_complete")
            .or_else(|| dev_json.get("verification_uri"))
            .and_then(|v| v.as_str())
            .ok_or("Missing verification_uri")?;
        let auth_url = if raw_url.starts_with("http") {
            raw_url.to_string()
        } else {
            format!(
                "https://opencode.ai/{}",
                raw_url.trim_start_matches('/')
            )
        };
        let interval_secs = dev_json
            .get("interval")
            .and_then(|v| v.as_u64())
            .unwrap_or(5)
            .max(2);

        update_oauth_result(OauthResult {
            request_id: request_id.clone(),
            target: target_str.clone(),
            status: "pending".to_string(),
            message: "Waiting for OpenCode confirmation in browser...".to_string(),
            auth_url: Some(auth_url.clone()),
            updated_at: now_ms(),
        });

        if open_browser {
            open_browser_url(&auth_url);
        }

        let req_id_clone = request_id.clone();
        tokio::spawn(async move {
            let deadline = now_ms() + 5 * 60 * 1000;
            while now_ms() < deadline {
                tokio::time::sleep(std::time::Duration::from_secs(interval_secs)).await;
                let poll = client
                    .post(format!("{}/auth/device/token", OPENCODE_CONSOLE_SERVER))
                    .header("Content-Type", "application/json")
                    .header("Accept", "application/json")
                    .header("User-Agent", OPENCODE_USER_AGENT)
                    .json(&json!({
                        "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
                        "device_code": device_code,
                        "client_id": OPENCODE_CLIENT_ID
                    }))
                    .send()
                    .await;
                if let Ok(resp) = poll {
                    if resp.status().is_success() {
                        if let Ok(tok_data) = resp.json::<Value>().await {
                            if let Some(at) = tok_data.get("access_token").and_then(|v| v.as_str()) {
                                let rt = tok_data
                                    .get("refresh_token")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string());
                                let exp_in = tok_data
                                    .get("expires_in")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(3600);
                                let user_json = match client
                                    .get(format!("{}/api/user", OPENCODE_CONSOLE_SERVER))
                                    .header("Authorization", format!("Bearer {}", at))
                                    .header("Accept", "application/json")
                                    .header("User-Agent", OPENCODE_USER_AGENT)
                                    .send()
                                    .await
                                {
                                    Ok(ur) if ur.status().is_success() => {
                                        ur.json::<Value>().await.ok()
                                    }
                                    _ => None,
                                };
                                let email = user_json
                                    .as_ref()
                                    .and_then(|u| u.get("email").and_then(|v| v.as_str()))
                                    .map(|s| s.to_string());
                                let account_id = user_json
                                    .as_ref()
                                    .and_then(|u| u.get("id").and_then(|v| v.as_str()))
                                    .map(|s| s.to_string());
                                set_credential(CredentialEntry {
                                    source: "opencode".to_string(),
                                    access_token: at.to_string(),
                                    refresh_token: rt,
                                    expires_at: Some(now_ms() + exp_in * 1000),
                                    account_id,
                                    account_email: email.clone(),
                                    account_info: email
                                        .or_else(|| Some("OpenCode Console".to_string())),
                                    updated_at: now_iso(),
                                    auto_harvested: false,
                                    ..Default::default()
                                });
                                register_local_cli_to_config(20188);
                                update_oauth_result(OauthResult {
                                    request_id: req_id_clone,
                                    target: "opencode".to_string(),
                                    status: "success".to_string(),
                                    message: "Signed in to OpenCode via browser OAuth!".to_string(),
                                    auth_url: None,
                                    updated_at: now_ms(),
                                });
                                return;
                            }
                        }
                    }
                }
            }
            update_oauth_result(OauthResult {
                request_id: req_id_clone,
                target: "opencode".to_string(),
                status: "error".to_string(),
                message: "OpenCode OAuth timed out.".to_string(),
                auth_url: None,
                updated_at: now_ms(),
            });
        });

        return Ok(json!({
            "requestId": request_id,
            "target": target_str,
            "authUrl": auth_url
        }));
    }

    if target == "kiro" {
        let region = "us-east-1";
        if !is_valid_aws_region(region) {
            return Err("Invalid AWS region".to_string());
        }
        let oidc_base = format!("https://oidc.{}.amazonaws.com", region);
        let start_url = "https://view.awsapps.com/start";
        let scopes = vec![
            "codewhisperer:completions",
            "codewhisperer:analysis",
            "codewhisperer:conversations",
            "codewhisperer:transformations",
            "codewhisperer:taskassist",
        ];

        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?;

        let reg_resp = client
            .post(format!("{}/client/register", oidc_base))
            .json(&json!({
                "clientName": "kiro-oauth-client",
                "clientType": "public",
                "scopes": scopes,
                "grantTypes": ["urn:ietf:params:oauth:grant-type:device_code", "refresh_token"],
                "issuerUrl": KIRO_ISSUER_URL
            }))
            .send()
            .await
            .map_err(|e| format!("Kiro client registration failed: {}", e))?;

        if !reg_resp.status().is_success() {
            return Err(format!("Kiro register returned HTTP {}", reg_resp.status()));
        }
        let reg_json: Value = reg_resp.json().await.map_err(|e| e.to_string())?;
        let client_id = reg_json
            .get("clientId")
            .and_then(|v| v.as_str())
            .ok_or("Missing clientId")?
            .to_string();
        let client_secret = reg_json
            .get("clientSecret")
            .and_then(|v| v.as_str())
            .ok_or("Missing clientSecret")?
            .to_string();

        let dev_resp = client
            .post(format!("{}/device_authorization", oidc_base))
            .json(&json!({
                "clientId": client_id,
                "clientSecret": client_secret,
                "startUrl": start_url
            }))
            .send()
            .await
            .map_err(|e| format!("Kiro device authorization failed: {}", e))?;

        if !dev_resp.status().is_success() {
            return Err(format!(
                "Kiro device_authorization returned HTTP {}",
                dev_resp.status()
            ));
        }
        let dev_json: Value = dev_resp.json().await.map_err(|e| e.to_string())?;
        let device_code = dev_json
            .get("deviceCode")
            .and_then(|v| v.as_str())
            .ok_or("Missing deviceCode")?
            .to_string();
        let auth_url = dev_json
            .get("verificationUriComplete")
            .or_else(|| dev_json.get("verificationUri"))
            .and_then(|v| v.as_str())
            .ok_or("Missing verificationUri")?
            .to_string();
        let interval_secs = dev_json
            .get("interval")
            .and_then(|v| v.as_u64())
            .unwrap_or(5)
            .max(2);

        update_oauth_result(OauthResult {
            request_id: request_id.clone(),
            target: target_str.clone(),
            status: "pending".to_string(),
            message: "Waiting for AWS Builder ID confirmation in browser...".to_string(),
            auth_url: Some(auth_url.clone()),
            updated_at: now_ms(),
        });

        if open_browser {
            open_browser_url(&auth_url);
        }

        let req_id_clone = request_id.clone();
        tokio::spawn(async move {
            let deadline = now_ms() + 5 * 60 * 1000;
            while now_ms() < deadline {
                tokio::time::sleep(std::time::Duration::from_secs(interval_secs)).await;
                let poll = client
                    .post(format!("{}/token", oidc_base))
                    .json(&json!({
                        "clientId": client_id,
                        "clientSecret": client_secret,
                        "grantType": "urn:ietf:params:oauth:grant-type:device_code",
                        "deviceCode": device_code
                    }))
                    .send()
                    .await;
                if let Ok(resp) = poll {
                    if resp.status().is_success() {
                        if let Ok(tok_data) = resp.json::<Value>().await {
                            if let Some(at) = tok_data.get("accessToken").and_then(|v| v.as_str()) {
                                let rt = tok_data
                                    .get("refreshToken")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string());
                                let exp_in = tok_data
                                    .get("expiresIn")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(3600);
                                set_credential(CredentialEntry {
                                    source: "kiro".to_string(),
                                    access_token: at.to_string(),
                                    refresh_token: rt,
                                    expires_at: Some(now_ms() + exp_in * 1000),
                                    client_id: Some(client_id.clone()),
                                    client_secret: Some(client_secret.clone()),
                                    region: Some(region.to_string()),
                                    profile_arn: tok_data
                                        .get("profileArn")
                                        .and_then(|v| v.as_str())
                                        .map(|s| s.to_string()),
                                    account_info: Some("AWS Builder ID".to_string()),
                                    updated_at: now_iso(),
                                    auto_harvested: false,
                                    ..Default::default()
                                });
                                register_local_cli_to_config(20188);
                                update_oauth_result(OauthResult {
                                    request_id: req_id_clone,
                                    target: "kiro".to_string(),
                                    status: "success".to_string(),
                                    message: "Signed in to Kiro (AWS) via browser OAuth!".to_string(),
                                    auth_url: None,
                                    updated_at: now_ms(),
                                });
                                return;
                            }
                        }
                    }
                }
            }
            update_oauth_result(OauthResult {
                request_id: req_id_clone,
                target: "kiro".to_string(),
                status: "error".to_string(),
                message: "Kiro OAuth timed out.".to_string(),
                auth_url: None,
                updated_at: now_ms(),
            });
        });

        return Ok(json!({
            "requestId": request_id,
            "target": target_str,
            "authUrl": auth_url
        }));
    }

    if target == "codex" || target == "claude" {
        let (verifier, challenge) = generate_pkce_pair();
        let state = gen_id("st");
        let bind_addr = if target == "codex" {
            "127.0.0.1:1455"
        } else {
            "127.0.0.1:0"
        };
        let listener = match tokio::net::TcpListener::bind(bind_addr).await {
            Ok(l) => l,
            Err(_) => tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .map_err(|e| format!("Failed to bind local OAuth callback port: {}", e))?,
        };
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let callback_path = if target == "codex" {
            "/auth/callback"
        } else {
            "/callback"
        };
        let redirect_uri = format!("http://localhost:{}{}", port, callback_path);

        let (auth_endpoint, token_endpoint, client_id, scopes) = if target == "codex" {
            (
                "https://auth.openai.com/oauth/authorize",
                "https://auth.openai.com/oauth/token",
                CODEX_CLIENT_ID,
                "openid profile email offline_access",
            )
        } else {
            (
                "https://claude.ai/oauth/authorize",
                CLAUDE_TOKEN_URL,
                CLAUDE_CLIENT_ID,
                "org:create_api_key user:profile user:inference",
            )
        };

        let mut auth_url = format!(
            "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
            auth_endpoint,
            url_encode(client_id),
            url_encode(&redirect_uri),
            url_encode(scopes),
            url_encode(&state),
            url_encode(&challenge)
        );
        if target == "codex" {
            auth_url.push_str("&id_token_add_organizations=true&codex_cli_simplified_flow=true&originator=codex_cli_rs");
        } else {
            auth_url.push_str("&code=true");
        }

        update_oauth_result(OauthResult {
            request_id: request_id.clone(),
            target: target_str.clone(),
            status: "pending".to_string(),
            message: "Waiting for browser OAuth login...".to_string(),
            auth_url: Some(auth_url.clone()),
            updated_at: now_ms(),
        });

        if open_browser {
            open_browser_url(&auth_url);
        }

        let req_id_clone = request_id.clone();
        let target_clone = target_str.clone();
        let client_id_str = client_id.to_string();
        let token_ep_str = token_endpoint.to_string();
        let redirect_clone = redirect_uri.clone();

        tokio::spawn(async move {
            let accept_res = tokio::time::timeout(
                std::time::Duration::from_secs(300),
                listener.accept(),
            )
            .await;

            if let Ok(Ok((mut stream, _))) = accept_res {
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req_str = String::from_utf8_lossy(&buf[..n]);
                let (code_opt, state_opt, origin_ok) = parse_callback_request(&req_str);
                let state_ok = state_opt
                    .as_deref()
                    .map(|s| s == state.as_str())
                    .unwrap_or(target_clone == "claude");

                if !origin_ok || !state_ok || code_opt.is_none() {
                    let html = "HTTP/1.1 400 Bad Request\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<!DOCTYPE html><html><body style=\"background:#0c0c0e;color:#fff;font-family:sans-serif;display:flex;align-items:center;justify-content:center;height:100vh;margin:0\"><div style=\"text-align:center;padding:32px;border:1px solid #27272a;border-radius:16px\"><h2>OAuth Failed</h2><p style=\"color:#a1a1aa\">Invalid callback state or origin.</p></div></body></html>";
                    let _ = stream.write_all(html.as_bytes()).await;
                    let _ = stream.shutdown().await;
                    update_oauth_result(OauthResult {
                        request_id: req_id_clone,
                        target: target_clone,
                        status: "error".to_string(),
                        message: "OAuth callback validation failed.".to_string(),
                        auth_url: None,
                        updated_at: now_ms(),
                    });
                    return;
                }

                let html = "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<!DOCTYPE html><html><body style=\"background:#0c0c0e;color:#fff;font-family:sans-serif;display:flex;align-items:center;justify-content:center;height:100vh;margin:0\"><div style=\"text-align:center;padding:32px;border:1px solid #27272a;border-radius:16px\"><h2>Signed in to Arunika</h2><p style=\"color:#a1a1aa\">You can close this tab and return to Arunika.</p><script>setTimeout(()=>window.close(),1200)</script></div></body></html>";
                let _ = stream.write_all(html.as_bytes()).await;
                let _ = stream.shutdown().await;

                if let Some(code) = code_opt {
                    let http = reqwest::Client::new();
                    let tok_res = if target_clone == "claude" {
                        let (auth_code, resolved_state) = split_claude_code_state(&code, &state);
                        http.post(&token_ep_str)
                            .header("Accept", "application/json")
                            .json(&json!({
                                "grant_type": "authorization_code",
                                "client_id": client_id_str,
                                "code": auth_code,
                                "redirect_uri": redirect_clone,
                                "code_verifier": verifier,
                                "state": resolved_state
                            }))
                            .send()
                            .await
                    } else {
                        let form_body = format!(
                            "grant_type=authorization_code&client_id={}&code={}&redirect_uri={}&code_verifier={}",
                            url_encode(&client_id_str),
                            url_encode(&code),
                            url_encode(&redirect_clone),
                            url_encode(&verifier)
                        );
                        http.post(&token_ep_str)
                            .header("Content-Type", "application/x-www-form-urlencoded")
                            .header("Accept", "application/json")
                            .body(form_body)
                            .send()
                            .await
                    };

                    if let Ok(resp) = tok_res {
                        if resp.status().is_success() {
                            if let Ok(tok_json) = resp.json::<Value>().await {
                                if let Some(at) =
                                    tok_json.get("access_token").and_then(|v| v.as_str())
                                {
                                    let rt = tok_json
                                        .get("refresh_token")
                                        .and_then(|v| v.as_str())
                                        .map(|s| s.to_string());
                                    let id_token = tok_json
                                        .get("id_token")
                                        .and_then(|v| v.as_str())
                                        .map(|s| s.to_string());
                                    let exp_in = tok_json
                                        .get("expires_in")
                                        .and_then(|v| v.as_u64())
                                        .unwrap_or(3600);
                                    let (email, account_id, plan) = if target_clone == "codex" {
                                        extract_codex_claims(id_token.as_deref(), at)
                                    } else {
                                        (
                                            decode_jwt_payload(at).and_then(|p| {
                                                p.get("email")
                                                    .and_then(|v| v.as_str())
                                                    .map(|s| s.to_string())
                                            }),
                                            None,
                                            None,
                                        )
                                    };
                                    set_credential(CredentialEntry {
                                        source: target_clone.clone(),
                                        access_token: at.to_string(),
                                        refresh_token: rt,
                                        id_token,
                                        expires_at: Some(now_ms() + exp_in * 1000),
                                        account_id,
                                        account_email: email,
                                        account_info: plan.map(|p| format!("ChatGPT {}", p)),
                                        updated_at: now_iso(),
                                        auto_harvested: false,
                                        ..Default::default()
                                    });
                                    register_local_cli_to_config(20188);
                                    update_oauth_result(OauthResult {
                                        request_id: req_id_clone,
                                        target: target_clone,
                                        status: "success".to_string(),
                                        message: "Browser OAuth sign-in succeeded!".to_string(),
                                        auth_url: None,
                                        updated_at: now_ms(),
                                    });
                                    return;
                                }
                            }
                        }
                    }
                }
            }

            update_oauth_result(OauthResult {
                request_id: req_id_clone,
                target: target_clone,
                status: "error".to_string(),
                message: "OAuth callback failed or timed out.".to_string(),
                auth_url: None,
                updated_at: now_ms(),
            });
        });

        return Ok(json!({
            "requestId": request_id,
            "target": target_str,
            "authUrl": auth_url
        }));
    }

    Err(format!("Unsupported OAuth target: {}", target))
}

pub async fn fetch_live_quotas_list() -> Vec<Value> {
    harvest_all();
    let creds = get_all_credentials();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap_or_default();

    let mut out = Vec::new();
    for prov in ["antigravity", "claude", "codex", "kiro", "opencode"] {
        let entry = if let Some(fresh) = ensure_fresh_credential(prov).await {
            fresh
        } else if let Some(e) = creds.get(prov).cloned() {
            e
        } else {
            out.push(json!({
                "provider": prov,
                "ok": false,
                "reason": "Not signed in",
                "message": "Not signed in",
                "buckets": []
            }));
            continue;
        };

        let entry = &entry;
        if is_expired(entry, 0) && prov != "opencode" {
            out.push(json!({
                "provider": prov,
                "ok": false,
                "reason": "Token expired",
                "message": "Token expired",
                "buckets": []
            }));
            continue;
        }

        let result = match prov {
            "antigravity" => {
                let sub_info = load_antigravity_code_assist(&client, &entry.access_token).await;
                let project_id = sub_info
                    .as_ref()
                    .and_then(|d| extract_cloudcode_project_id(d.get("cloudaicompanionProject")))
                    .or_else(|| entry.project_id.clone());
                let plan = sub_info
                    .as_ref()
                    .and_then(|d| d.pointer("/currentTier/name").and_then(|v| v.as_str()))
                    .unwrap_or("Unknown")
                    .to_string();
                let paid_tier_id = sub_info
                    .as_ref()
                    .and_then(|d| d.pointer("/paidTier/id").and_then(|v| v.as_str()))
                    .unwrap_or("");
                let is_free_tier = paid_tier_id.is_empty() || paid_tier_id == "free-tier";

                let body = match project_id {
                    Some(ref pid) => json!({ "project": pid }),
                    None => json!({}),
                };

                let mut model_buckets = Vec::new();
                let mut err_msg: Option<String> = None;
                match client
                    .post(ANTIGRAVITY_QUOTA_MODELS_URL)
                    .header("Authorization", format!("Bearer {}", entry.access_token))
                    .header("User-Agent", ANTIGRAVITY_IDE_USER_AGENT)
                    .header("Content-Type", "application/json")
                    .header("X-Client-Name", "antigravity")
                    .header("X-Client-Version", ANTIGRAVITY_IDE_VERSION)
                    .json(&body)
                    .send()
                    .await
                {
                    Ok(resp) if resp.status() == reqwest::StatusCode::FORBIDDEN => {
                        err_msg = Some("Antigravity quota API access forbidden. Chat may still work.".to_string());
                    }
                    Ok(resp) if resp.status() == reqwest::StatusCode::UNAUTHORIZED => {
                        err_msg = Some("Antigravity quota API authentication expired. Reconnect via Google OAuth.".to_string());
                    }
                    Ok(resp) if resp.status().is_success() => {
                        if let Ok(data) = resp.json::<Value>().await {
                            model_buckets = parse_antigravity_model_quotas(&data, is_free_tier);
                        }
                    }
                    Ok(resp) => {
                        err_msg = Some(format!("Antigravity API error: {}", resp.status()));
                    }
                    Err(e) => {
                        err_msg = Some(format!("Antigravity quota error: {}", e));
                    }
                }

                let mut summary_buckets = Vec::new();
                if let Ok(resp) = client
                    .post(ANTIGRAVITY_QUOTA_SUMMARY_URL)
                    .header("Authorization", format!("Bearer {}", entry.access_token))
                    .header("User-Agent", ANTIGRAVITY_IDE_USER_AGENT)
                    .header("Content-Type", "application/json")
                    .header("X-Client-Name", "antigravity")
                    .header("X-Client-Version", ANTIGRAVITY_IDE_VERSION)
                    .json(&body)
                    .send()
                    .await
                {
                    if resp.status().is_success() {
                        if let Ok(data) = resp.json::<Value>().await {
                            summary_buckets = parse_antigravity_weekly_summary(&data);
                        }
                    }
                }

                let buckets = reconcile_antigravity_quotas(&model_buckets, summary_buckets);
                let ok = !buckets.is_empty() || err_msg.is_none();
                json!({
                    "provider": "antigravity",
                    "ok": ok,
                    "plan": plan,
                    "message": err_msg,
                    "buckets": buckets
                })
            }
            "claude" => {
                let now = now_ms();
                let on_cooldown = claude_quota_cooldown()
                    .lock()
                    .ok()
                    .and_then(|g| g.get(&entry.access_token).copied())
                    .map(|until| now < until)
                    .unwrap_or(false);
                if on_cooldown {
                    if let Some((_, cached)) = quota_cache()
                        .lock()
                        .ok()
                        .and_then(|g| g.get("claude").cloned())
                    {
                        out.push(cached);
                        continue;
                    }
                    out.push(json!({
                        "provider": "claude",
                        "ok": false,
                        "plan": "Claude Code",
                        "message": "Claude usage API rate-limited (429). Cooling down.",
                        "buckets": []
                    }));
                    continue;
                }
                let mut buckets = Vec::new();
                let mut err_msg: Option<String> = None;
                match client
                    .get("https://api.anthropic.com/api/oauth/usage?cedar_ember=1")
                    .header("Authorization", format!("Bearer {}", entry.access_token))
                    .header("anthropic-beta", "oauth-2025-04-20")
                    .header("anthropic-version", "2023-06-01")
                    .header("User-Agent", format!("claude-cli/{} (external, cli)", CLAUDE_CLI_VERSION))
                    .send()
                    .await
                {
                    Ok(resp) if resp.status().is_success() => {
                        if let Ok(data) = resp.json::<Value>().await {
                            buckets = parse_claude_quotas(&data);
                        }
                    }
                    Ok(resp) if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS => {
                        if let Ok(mut cd) = claude_quota_cooldown().lock() {
                            cd.insert(entry.access_token.clone(), now + 180_000);
                        }
                        err_msg = Some("Claude usage API rate-limited (429).".to_string());
                    }
                    Ok(resp) => {
                        err_msg = Some(format!("Claude usage endpoint returned HTTP {}.", resp.status()));
                    }
                    Err(e) => {
                        err_msg = Some(format!("Claude usage error: {}", e));
                    }
                }
                json!({
                    "provider": "claude",
                    "ok": !buckets.is_empty(),
                    "plan": "Claude Code",
                    "message": err_msg,
                    "buckets": buckets
                })
            }
            "codex" => {
                match client
                    .get("https://chatgpt.com/backend-api/wham/usage")
                    .header("Authorization", format!("Bearer {}", entry.access_token))
                    .header("Accept", "application/json")
                    .send()
                    .await
                {
                    Ok(resp) if resp.status().is_success() => {
                        if let Ok(data) = resp.json::<Value>().await {
                            let (plan, buckets, limit_reached, reset_credits) =
                                parse_codex_quotas(&data);
                            json!({
                                "provider": "codex",
                                "ok": true,
                                "plan": plan,
                                "limitReached": limit_reached,
                                "resetCredits": { "availableCount": reset_credits },
                                "buckets": buckets
                            })
                        } else {
                            json!({
                                "provider": "codex",
                                "ok": false,
                                "plan": "unknown",
                                "message": "Invalid Codex usage response.",
                                "buckets": []
                            })
                        }
                    }
                    Ok(resp) => json!({
                        "provider": "codex",
                        "ok": false,
                        "message": format!("Codex connected. Usage API unavailable ({}).", resp.status()),
                        "buckets": []
                    }),
                    Err(e) => json!({
                        "provider": "codex",
                        "ok": false,
                        "message": format!("Failed to fetch Codex usage: {}", e),
                        "buckets": []
                    }),
                }
            }
            "kiro" => {
                let region = entry.region.as_deref().unwrap_or("us-east-1");
                if !is_valid_aws_region(region) {
                    out.push(json!({
                        "provider": "kiro",
                        "ok": false,
                        "plan": "Kiro",
                        "message": "Invalid AWS region configured.",
                        "buckets": []
                    }));
                    continue;
                }
                let mut body_map = serde_json::Map::new();
                body_map.insert("origin".to_string(), Value::String("AI_EDITOR".to_string()));
                body_map.insert("resourceType".to_string(), Value::String("AGENTIC_REQUEST".to_string()));
                if let Some(ref parn) = entry.profile_arn {
                    if !parn.trim().is_empty() {
                        body_map.insert("profileArn".to_string(), Value::String(parn.clone()));
                    }
                }
                let cw_host = format!("https://codewhisperer.{}.amazonaws.com", region);
                let q_host = format!("https://q.{}.amazonaws.com", region);
                let mut parsed: Option<(String, Vec<Value>)> = None;
                let mut last_err = String::new();

                let r1 = client
                    .get(format!("{}/getUsageLimits?isEmailRequired=true&origin=AI_EDITOR&resourceType=AGENTIC_REQUEST", cw_host))
                    .header("Authorization", format!("Bearer {}", entry.access_token))
                    .header("Accept", "application/json")
                    .send()
                    .await;
                if let Ok(resp) = r1 {
                    if resp.status().is_success() {
                        if let Ok(data) = resp.json::<Value>().await {
                            parsed = Some(parse_kiro_quotas(&data));
                        }
                    } else {
                        last_err = format!("HTTP {}", resp.status());
                    }
                }

                if parsed.is_none() {
                    let r2 = client
                        .post(&cw_host)
                        .header("Authorization", format!("Bearer {}", entry.access_token))
                        .header("Content-Type", "application/x-amz-json-1.0")
                        .header("x-amz-target", "AmazonCodeWhispererService.GetUsageLimits")
                        .header("Accept", "application/json")
                        .json(&Value::Object(body_map))
                        .send()
                        .await;
                    if let Ok(resp) = r2 {
                        if resp.status().is_success() {
                            if let Ok(data) = resp.json::<Value>().await {
                                parsed = Some(parse_kiro_quotas(&data));
                            }
                        } else {
                            last_err = format!("HTTP {}", resp.status());
                        }
                    }
                }

                if parsed.is_none() {
                    let mut url = format!("{}/getUsageLimits?origin=AI_EDITOR&resourceType=AGENTIC_REQUEST", q_host);
                    if let Some(ref parn) = entry.profile_arn {
                        if !parn.trim().is_empty() {
                            url.push_str("&profileArn=");
                            url.push_str(&url_encode(parn));
                        }
                    }
                    if let Ok(resp) = client
                        .get(&url)
                        .header("Authorization", format!("Bearer {}", entry.access_token))
                        .header("Accept", "application/json")
                        .send()
                        .await
                    {
                        if resp.status().is_success() {
                            if let Ok(data) = resp.json::<Value>().await {
                                parsed = Some(parse_kiro_quotas(&data));
                            }
                        } else {
                            last_err = format!("HTTP {}", resp.status());
                        }
                    }
                }

                if let Some((plan, buckets)) = parsed {
                    json!({
                        "provider": "kiro",
                        "ok": true,
                        "plan": plan,
                        "buckets": buckets
                    })
                } else {
                    json!({
                        "provider": "kiro",
                        "ok": false,
                        "plan": "Kiro",
                        "message": format!("Kiro usage API unavailable ({}).", if last_err.is_empty() { "network error" } else { &last_err }),
                        "buckets": []
                    })
                }
            }
            "opencode" => {
                let mut parsed_buckets = Vec::new();
                let mut plan = "OpenCode Zen".to_string();
                let mut err_msg: Option<String> = None;
                for (url, name) in [
                    ("https://opencode.ai/zen/v1/usage", "OpenCode Zen"),
                    ("https://opencode.ai/inference/go/v1/usage", "OpenCode Go"),
                ] {
                    match client
                        .get(url)
                        .header("Authorization", format!("Bearer {}", entry.access_token.trim()))
                        .header("Accept", "application/json")
                        .send()
                        .await
                    {
                        Ok(resp) if resp.status().is_success() => {
                            if let Ok(data) = resp.json::<Value>().await {
                                let b = parse_opencode_quotas(&data);
                                if !b.is_empty() {
                                    parsed_buckets = b;
                                    plan = name.to_string();
                                    err_msg = None;
                                    break;
                                }
                            }
                        }
                        Ok(resp) if resp.status() == reqwest::StatusCode::UNAUTHORIZED => {
                            err_msg = Some(format!("{} authentication failed.", name));
                        }
                        Ok(resp) if resp.status() == reqwest::StatusCode::FORBIDDEN => {
                            err_msg = Some(format!("{} subscription/billing required for usage.", name));
                        }
                        Ok(resp) => {
                            err_msg = Some(format!("{} usage API error ({}).", name, resp.status()));
                        }
                        Err(e) => {
                            err_msg = Some(format!("{} usage error: {}", name, e));
                        }
                    }
                }
                json!({
                    "provider": "opencode",
                    "ok": !parsed_buckets.is_empty(),
                    "plan": plan,
                    "message": err_msg,
                    "buckets": parsed_buckets
                })
            }
            _ => continue,
        };

        if result.get("ok").and_then(|v| v.as_bool()) == Some(true) {
            if let Ok(mut cache) = quota_cache().lock() {
                cache.insert(prov.to_string(), (now_ms(), result.clone()));
            }
        }
        out.push(result);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_store_deletes_removed_credentials_and_persists_signed_out() {
        let dir =
            std::env::temp_dir().join(format!("arunika_cred_signout_{}", arunika_contracts::paths::now_ms()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("local-cli-credentials.json");

        let mut store = CredentialStore::default();
        store.entries.insert(
            "antigravity".to_string(),
            CredentialEntry {
                source: "antigravity".to_string(),
                access_token: "tok_test_1".to_string(),
                ..Default::default()
            },
        );
        save_store_to_path(&path, &store);
        assert!(load_store_from_path(&path).entries.contains_key("antigravity"));

        store.entries.remove("antigravity");
        store.signed_out.insert("antigravity".to_string());
        save_store_to_path(&path, &store);

        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(raw.get("antigravity").is_none());
        let reloaded = load_store_from_path(&path);
        assert!(!reloaded.entries.contains_key("antigravity"));
        assert!(reloaded.signed_out.contains("antigravity"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oauth_helpers_match_9router_contracts() {
        let meta = antigravity_client_metadata();
        assert_eq!(meta["ideType"], json!(9));
        assert_eq!(meta["pluginType"], json!(2));
        assert!(meta["platform"].as_u64().unwrap() <= 5);

        assert!(is_valid_aws_region("us-east-1"));
        assert!(is_valid_aws_region("eu-central-1"));
        assert!(!is_valid_aws_region("us-east-1/evil"));
        assert!(!is_valid_aws_region("invalid"));

        assert!(is_loopback_origin(""));
        assert!(is_loopback_origin("http://127.0.0.1:4096"));
        assert!(is_loopback_origin("http://localhost:1455"));
        assert!(!is_loopback_origin("https://evil.example"));
        assert!(!is_loopback_origin("http://localhost.evil.com"));

        assert_eq!(
            split_claude_code_state("abc123#st_xyz", "fallback"),
            ("abc123".to_string(), "st_xyz".to_string())
        );
        assert_eq!(
            split_claude_code_state("abc123", "fallback"),
            ("abc123".to_string(), "fallback".to_string())
        );

        let (code, state, origin_ok) = parse_callback_request(
            "GET /callback?code=c%231&state=s_ok HTTP/1.1\r\nOrigin: http://localhost:1455\r\n\r\n",
        );
        assert_eq!(code.as_deref(), Some("c#1"));
        assert_eq!(state.as_deref(), Some("s_ok"));
        assert!(origin_ok);

        let (_, _, bad_origin) = parse_callback_request(
            "GET /callback?code=x&state=y HTTP/1.1\r\nOrigin: https://attacker.test\r\n\r\n",
        );
        assert!(!bad_origin);

        assert_eq!(
            extract_cloudcode_project_id(Some(&json!({ "id": "proj-1" }))).as_deref(),
            Some("proj-1")
        );
        assert_eq!(
            extract_cloudcode_project_id(Some(&json!("  proj-2  "))).as_deref(),
            Some("proj-2")
        );
        assert_eq!(extract_cloudcode_project_id(Some(&json!(""))), None);

        assert_eq!(refresh_lead_ms("claude"), 14_400_000);
        assert_eq!(refresh_lead_ms("codex"), 600_000);
        assert_eq!(refresh_lead_ms("antigravity"), 300_000);
    }

    #[test]
    fn save_store_persists_project_id_and_id_token() {
        let dir = std::env::temp_dir().join(format!(
            "arunika_cred_meta_{}",
            arunika_contracts::paths::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("local-cli-credentials.json");

        let mut store = CredentialStore::default();
        store.entries.insert(
            "antigravity".to_string(),
            CredentialEntry {
                source: "antigravity".to_string(),
                access_token: "tok_test_2".to_string(),
                project_id: Some("gold-thunder-77".to_string()),
                id_token: Some("id_tok_sample".to_string()),
                ..Default::default()
            },
        );
        save_store_to_path(&path, &store);

        let reloaded = load_store_from_path(&path);
        let entry = reloaded.entries.get("antigravity").unwrap();
        assert_eq!(entry.project_id.as_deref(), Some("gold-thunder-77"));
        assert_eq!(entry.id_token.as_deref(), Some("id_tok_sample"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quota_parsers_match_9router_formats() {
        assert_eq!(
            parse_reset_time_iso(Some(&json!(1_700_000_000))).as_deref(),
            Some("2023-11-14T22:13:20.000Z")
        );

        let weekly = parse_antigravity_weekly_summary(&json!({
            "groups": [
                {
                    "displayName": "Gemini 4 Argon",
                    "buckets": [
                        { "window": "weekly", "remainingFraction": 0.4, "resetTime": "2026-12-25T00:00:00Z" },
                        { "window": "5h", "disabled": true, "resetTime": "2026-12-21T18:00:00Z" }
                    ]
                },
                {
                    "displayName": "Claude & GPT",
                    "buckets": [
                        { "window": "weekly", "disabled": true },
                        { "window": "5h", "remainingFraction": 0.75, "resetTime": "2026-12-21T19:00:00Z" }
                    ]
                }
            ]
        }));
        assert_eq!(weekly.len(), 3);
        assert_eq!(weekly[0]["id"], "gemini_argon_weekly");
        assert_eq!(weekly[0]["total"], 1000.0);
        assert_eq!(weekly[0]["used"], 600.0);
        assert_eq!(weekly[0]["remaining"], 40);
        assert_eq!(weekly[1]["id"], "gemini_argon_session");
        assert_eq!(weekly[1]["remaining"], 0);
        assert_eq!(weekly[1]["exhausted"], true);
        assert_eq!(weekly[2]["id"], "claude_gpt_session");
        assert_eq!(weekly[2]["remaining"], 75);

        let ag_models = parse_antigravity_model_quotas(
            &json!({
                "models": {
                    "gemini-3.8-flash-high": {
                        "displayName": "Gemini 3.8 Flash (High)",
                        "quotaInfo": { "remainingFraction": 0.0, "resetTime": "2026-12-22T01:00:00Z" }
                    },
                    "internal-x": { "isInternal": true, "quotaInfo": { "remainingFraction": 0.5 } }
                }
            }),
            false,
        );
        assert_eq!(ag_models.len(), 1);
        assert!(parse_antigravity_model_quotas(&json!({ "models": {} }), true).is_empty());

        let claude = parse_claude_quotas(&json!({
            "five_hour": { "utilization": 87.0, "resets_at": "2026-12-21T16:00:00Z" },
            "seven_day": { "utilization": 25.0, "resets_at": "2026-12-28T00:00:00Z" },
            "seven_day_sonnet": { "utilization": 10.0, "resets_at": "2026-12-28T00:00:00Z" },
            "limits": [
                { "kind": "weekly_scoped", "percent": 50.0, "resets_at": "2026-12-28T00:00:00Z", "scope": { "model": { "display_name": "Fable" } } }
            ]
        }));
        assert_eq!(claude.len(), 4);
        assert_eq!(claude[0]["id"], "session (5h)");
        assert_eq!(claude[0]["remaining"], 13);

        let (cplan, cbuckets, climit, ccredits) = parse_codex_quotas(&json!({
            "plan_type": "plus",
            "rate_limit": {
                "limit_reached": false,
                "primary_window": { "used_percent": 20.0, "limit_window_seconds": 18000, "reset_at": 1_700_000_000 },
                "secondary_window": { "used_percent": 55.0, "limit_window_seconds": 604800 }
            },
            "code_review_rate_limit": { "primary_window": { "used_percent": 10.0, "limit_window_seconds": 86400 } },
            "rate_limit_reset_credits": { "available_count": 2 }
        }));
        assert_eq!(cplan, "plus");
        assert!(!climit);
        assert_eq!(ccredits, 2);
        assert_eq!(cbuckets.len(), 3);
        assert_eq!(cbuckets[0]["label"], "session (5h)");
        assert_eq!(cbuckets[0]["remaining"], 80);
        assert_eq!(cbuckets[1]["label"], "weekly (7d)");
        assert_eq!(cbuckets[2]["label"], "review (1d)");

        let (_, cfree_buckets, _, _) = parse_codex_quotas(&json!({
            "plan_type": "free",
            "rate_limit": {
                "primary_window": { "used_percent": 51.0, "limit_window_seconds": 2592000 },
                "secondary_window": null
            }
        }));
        assert_eq!(cfree_buckets.len(), 1);
        assert_eq!(cfree_buckets[0]["label"], "monthly (30d)");
        assert_eq!(cfree_buckets[0]["remaining"], 49);

        let (_, cfallback_buckets, _, _) = parse_codex_quotas(&json!({
            "plan_type": "unknown",
            "rate_limit": {
                "primary_window": { "used_percent": 10.0 },
                "secondary_window": { "used_percent": 0.0 }
            }
        }));
        assert_eq!(cfallback_buckets[0]["label"], "primary");
        assert_eq!(cfallback_buckets[1]["label"], "secondary");

        let (kplan, kbuckets) = parse_kiro_quotas(&json!({
            "subscriptionInfo": { "subscriptionTitle": "Kiro Free" },
            "nextDateReset": "2027-01-01T00:00:00Z",
            "usageBreakdownList": [{
                "resourceType": "AGENTIC_REQUEST",
                "displayName": "Credits",
                "currentUsageWithPrecision": 12.5,
                "usageLimitWithPrecision": 50.0,
                "freeTrialInfo": {
                    "currentUsageWithPrecision": 5.0,
                    "usageLimitWithPrecision": 500.0,
                    "freeTrialExpiry": "2027-02-01T00:00:00Z"
                }
            }]
        }));
        assert_eq!(kplan, "Kiro Free");
        assert_eq!(kbuckets.len(), 2);
        assert_eq!(kbuckets[0]["unit"], "credits");
        assert_eq!(kbuckets[0]["remainingValue"], 37.5);
        assert_eq!(kbuckets[0]["remaining"], 75);

        let oc = parse_opencode_quotas(&json!({
            "usage": {
                "rolling": { "percent": 30, "resetsAt": "2026-12-21T20:00:00Z" },
                "weekly": { "percent": "45", "resetsAt": "2026-12-28T00:00:00Z" }
            }
        }));
        assert_eq!(oc.len(), 2);
        assert_eq!(oc[0]["id"], "rolling");
        assert_eq!(oc[0]["remaining"], 70);
        assert_eq!(oc[1]["remaining"], 55);
    }
}
