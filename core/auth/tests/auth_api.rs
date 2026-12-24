//! Integration tests for the auth API router (origin guard + Basic auth +
//! Local-CLI/OAuth route wiring), using in-process `tower::ServiceExt::oneshot`.

use std::sync::Once;

use axum::body::{to_bytes, Body};
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::Router;
use base64::Engine as _;
use cli_auth::server::{api_router_with_auth, AuthConfig};
use serde_json::{json, Value};
use tower::ServiceExt;

const USER: &str = "arunika";
const PASS: &str = "rahasia";

static HOME_INIT: Once = Once::new();

/// Point credential/config paths at a throwaway home so tests never touch the
/// real `~/.arunika` or `~/.config/arunika`.
fn init_home() {
    HOME_INIT.call_once(|| {
        let dir = std::env::temp_dir().join(format!("cli_auth_api_home_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::env::set_var("USERPROFILE", &dir);
        std::env::set_var("HOME", &dir);
    });
}

fn auth_config() -> AuthConfig {
    AuthConfig {
        username: USER.to_string(),
        password: Some(PASS.to_string()),
    }
}

fn basic_header() -> String {
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{USER}:{PASS}"))
    )
}

fn query_token() -> String {
    base64::engine::general_purpose::STANDARD.encode(format!("{USER}:{PASS}"))
}

fn request(
    method: &str,
    uri: &str,
    body: Option<Value>,
    auth: Option<&str>,
    origin: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(a) = auth {
        builder = builder.header(header::AUTHORIZATION, a);
    }
    if let Some(o) = origin {
        builder = builder.header(header::ORIGIN, o);
    }
    match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    }
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let resp = app.clone().oneshot(req).await.expect("router call");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .expect("response body");
    let json = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
    (status, headers, json)
}

#[tokio::test]
async fn requires_basic_auth_or_query_token_when_password_configured() {
    init_home();
    let app = api_router_with_auth(auth_config());
    let status_uri = "/api/providers/local-cli/oauth/status";
    let payload = json!({ "requestId": "missing" });

    let (status, _, body) = send(
        &app,
        request("POST", status_uri, Some(payload.clone()), None, None),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "Unauthorized" }));

    let wrong = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode("arunika:salah")
    );
    let (status, _, _) = send(
        &app,
        request(
            "POST",
            status_uri,
            Some(payload.clone()),
            Some(&wrong),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let good = basic_header();
    let (status, _, body) = send(
        &app,
        request("POST", status_uri, Some(payload.clone()), Some(&good), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["requestId"], "missing");
    assert_eq!(body["data"]["status"], "error");
    assert_eq!(body["data"]["message"], "OAuth session not found");

    let uri = format!("{status_uri}?auth_token={}", query_token());
    let (status, _, body) = send(&app, request("POST", &uri, Some(payload), None, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["status"], "error");
}

#[tokio::test]
async fn rejects_cross_site_origin_and_allows_loopback_origin() {
    init_home();
    let app = api_router_with_auth(auth_config());
    let good = basic_header();
    let uri = "/api/providers/local-cli/oauth/status";
    let payload = json!({ "requestId": "missing" });

    let (status, _, body) = send(
        &app,
        request(
            "POST",
            uri,
            Some(payload.clone()),
            Some(&good),
            Some("https://evil.example"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body["error"].as_str().unwrap_or("").contains("Forbidden"));

    let (status, headers, body) = send(
        &app,
        request(
            "POST",
            uri,
            Some(payload),
            Some(&good),
            Some("http://localhost:5173"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["status"], "error");
    assert_eq!(
        headers
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("*")
    );

    let (status, headers, _) = send(
        &app,
        request("OPTIONS", uri, None, None, Some("http://localhost:5173")),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let allow_headers = headers
        .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(allow_headers.contains("Authorization"));

    let (status, _, _) = send(
        &app,
        request("OPTIONS", uri, None, None, Some("https://evil.example")),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn open_when_password_not_configured() {
    init_home();
    let app = api_router_with_auth(AuthConfig::disabled());
    let (status, _, body) = send(
        &app,
        request(
            "POST",
            "/api/providers/local-cli/oauth/status",
            Some(json!({ "requestId": "missing" })),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["status"], "error");

    let (status, _, body) = send(
        &app,
        request("GET", "/api/oauth/nope/start", None, None, None),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["message"]
        .as_str()
        .unwrap_or("")
        .contains("Unsupported OAuth provider: nope"));
}

#[tokio::test]
async fn routes_local_cli_oauth_start_errors() {
    init_home();
    let app = api_router_with_auth(auth_config());
    let good = basic_header();

    let (status, _, body) = send(
        &app,
        request(
            "POST",
            "/api/providers/local-cli/oauth/start",
            Some(json!({ "target": "bogus-target", "openBrowser": false })),
            Some(&good),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "Unsupported OAuth target: bogus-target");
    assert_eq!(body["data"]["status"], "error");

    // DELETE of an unknown source goes through the local_cli handler.
    // remove_credential() returns true because it records the signed-out marker.
    let (status, _, body) = send(
        &app,
        request(
            "DELETE",
            "/api/providers/local-cli/bogus-target",
            None,
            Some(&good),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], true);
    assert!(cli_auth::cred_store::is_signed_out("bogus-target"));
}
