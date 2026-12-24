//! End-to-end tests for the standalone Local-CLI bridge server.
//!
//! Spawns the real bridge on a free loopback port with an isolated temp home,
//! then exercises `/health`, `/v1/models`, `/v1/chat/completions` (auth-missing
//! and validation paths) and the browser origin guard.

use std::sync::Once;
use std::time::Duration;

use cli_auth::bridge::{start_bridge_server, LOCAL_CLI_BRIDGE_PORT};
use cli_auth::cred_store::{set_credential, CredentialEntry};
use serde_json::{json, Value};

static HOME_INIT: Once = Once::new();

fn init_home() -> std::path::PathBuf {
    let mut out = std::path::PathBuf::new();
    HOME_INIT.call_once(|| {
        let dir = std::env::temp_dir().join(format!("cli_auth_bridge_home_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("USERPROFILE", &dir);
        std::env::set_var("HOME", &dir);
    });
    out.push(std::env::var("USERPROFILE").unwrap());
    out
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

async fn read_json(resp: reqwest::Response) -> Value {
    let status = resp.status();
    let text = resp.text().await.expect("response text");
    serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("non-JSON response ({}): {} :: {}", status, e, text))
}

#[tokio::test]
async fn bridge_end_to_end_health_models_chat_and_origin_guard() {
    let home = init_home();
    let port = free_port();
    let actual = start_bridge_server(port)
        .await
        .expect("bridge should start");
    assert_eq!(actual, port, "requested free port should be used");

    // Starting again on the same port must detect and reuse the running bridge.
    let reused = start_bridge_server(actual)
        .await
        .expect("bridge reuse should succeed");
    assert_eq!(reused, actual);

    let info_path = home.join(".arunika").join("bridge-info.json");
    let info: Value =
        serde_json::from_str(&std::fs::read_to_string(&info_path).expect("bridge-info.json"))
            .unwrap();
    assert_eq!(info["port"], actual);
    assert_eq!(info["url"], format!("http://127.0.0.1:{actual}/v1"));
    assert_eq!(info["healthy"], true);

    let base = format!("http://127.0.0.1:{actual}");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();

    // /health with an empty credential store: nothing connected yet.
    let health = read_json(client.get(format!("{base}/health")).send().await.unwrap()).await;
    assert_eq!(health["ok"], true);
    assert_eq!(health["service"], "arunika-local-cli-bridge");
    for source in ["codex", "claude", "opencode", "kiro", "antigravity", "groq"] {
        assert_eq!(health[source], false, "{source} should start disconnected");
    }

    // /v1/models is empty until a CLI credential exists.
    let models = read_json(
        client
            .get(format!("{base}/v1/models"))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(models["object"], "list");
    assert_eq!(models["data"].as_array().unwrap().len(), 0);

    // Chat without credentials must fail closed with the adapter's message.
    let chat_body = json!({
        "model": "claude-sonnet-4-6",
        "messages": [{ "role": "user", "content": "halo" }],
        "stream": false
    });
    let resp = client
        .post(format!("{base}/v1/chat/completions"))
        .json(&chat_body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED);
    let body = read_json(resp).await;
    assert_eq!(
        body["error"]["message"],
        "Claude CLI credentials not found."
    );

    let resp = client
        .post(format!("{base}/v1/chat/completions"))
        .json(&json!({ "model": "unknown-model", "messages": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED);
    let body = read_json(resp).await;
    assert_eq!(body["error"]["message"], "Codex CLI credentials not found.");

    // Cross-site browser origins are blocked on the bridge.
    let resp = client
        .post(format!("{base}/v1/chat/completions"))
        .header("Origin", "https://evil.example")
        .json(&chat_body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::FORBIDDEN);

    // Loopback origin passes the guard and reaches JSON validation.
    let resp = client
        .post(format!("{base}/v1/chat/completions"))
        .header("Origin", "http://localhost:5173")
        .header("Content-Type", "application/json")
        .body("{not-json")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);
    let body = read_json(resp).await;
    assert!(body["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("Invalid JSON"));

    // Register credentials in the isolated store: /health and /v1/models reflect them.
    set_credential(CredentialEntry {
        source: "claude".to_string(),
        access_token: "sk-ant-test-token".to_string(),
        expires_at: Some(4_102_444_800_000), // 2100-01-01, far future
        account_email: Some("claude@example.test".to_string()),
        ..Default::default()
    });
    set_credential(CredentialEntry {
        source: "kiro".to_string(),
        access_token: "kiro-test-token".to_string(),
        expires_at: Some(4_102_444_800_000),
        region: Some("us-east-1".to_string()),
        ..Default::default()
    });

    let health = read_json(client.get(format!("{base}/health")).send().await.unwrap()).await;
    assert_eq!(health["claude"], true);
    assert_eq!(health["kiro"], true);
    assert_eq!(health["codex"], false);

    let models = read_json(
        client
            .get(format!("{base}/v1/models"))
            .send()
            .await
            .unwrap(),
    )
    .await;
    let ids: Vec<&str> = models["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["id"].as_str())
        .collect();
    assert!(ids.contains(&"claude-sonnet-4-6"), "ids: {ids:?}");
    assert!(ids.contains(&"kiro/claude-haiku-4.5"), "ids: {ids:?}");
    assert!(!ids.iter().any(|id| id.starts_with("opencode/")));

    // The stored credential is also visible through the public store API.
    let creds = cli_auth::cred_store::get_all_credentials();
    assert!(creds.contains_key("claude"));
    assert!(creds.contains_key("kiro"));

    // Default port constant stays compatible with Arunika's bridge.
    assert_eq!(LOCAL_CLI_BRIDGE_PORT, 20188);
}
