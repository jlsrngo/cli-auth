//! Standalone engine-style API server: origin guard + optional HTTP Basic auth.
//!
//! Mirrors the auth behaviour of Arunika's `cors_and_auth_middleware` for the
//! Local-CLI auth endpoints:
//! - browser `Origin` headers from non-loopback sites are rejected with `403`;
//! - if `ARUNIKA_SERVER_PASSWORD` / `Arunika_SERVER_PASSWORD` is set, requests
//!   must carry `Authorization: Basic <base64(user:pass)>` (or `?auth_token=` /
//!   `?token=` with the base64 of `user:pass`);
//! - username comes from `ARUNIKA_SERVER_USERNAME` / `Arunika_SERVER_USERNAME`
//!   and defaults to `arunika`;
//! - when no password is configured the API is open on loopback (origin guard
//!   still applies).

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::Response,
    Router,
};
use base64::Engine as _;
use std::sync::Arc;

const CORS_METHODS: &str = "GET, POST, PUT, PATCH, DELETE, OPTIONS";
const CORS_HEADERS: &str = "Content-Type, Authorization, x-arunika-directory, x-opencode-directory, x-arunika-workspace, x-arunika-ticket, x-opencode-ticket";

/// Resolved Basic auth settings for the API server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthConfig {
    pub username: String,
    pub password: Option<String>,
}

impl AuthConfig {
    /// Read the same env vars as Arunika's engine.
    pub fn from_env() -> Self {
        let password = std::env::var("Arunika_SERVER_PASSWORD")
            .or_else(|_| std::env::var("ARUNIKA_SERVER_PASSWORD"))
            .unwrap_or_default();
        let username = std::env::var("Arunika_SERVER_USERNAME")
            .or_else(|_| std::env::var("ARUNIKA_SERVER_USERNAME"))
            .unwrap_or_else(|_| "arunika".to_string());
        Self {
            username,
            password: if password.is_empty() {
                None
            } else {
                Some(password)
            },
        }
    }

    pub fn disabled() -> Self {
        Self {
            username: "arunika".to_string(),
            password: None,
        }
    }

    pub fn enabled(&self) -> bool {
        self.password.is_some()
    }

    fn expected_pair(&self) -> Option<String> {
        self.password
            .as_ref()
            .map(|pass| format!("{}:{}", self.username, pass))
    }

    fn matches_basic(&self, provided: &str) -> bool {
        match self.expected_pair() {
            Some(pair) => {
                let expected = format!(
                    "Basic {}",
                    base64::engine::general_purpose::STANDARD.encode(pair.as_bytes())
                );
                provided == expected
            }
            None => true,
        }
    }

    fn matches_query(&self, query: &str) -> bool {
        let Some(pair) = self.expected_pair() else {
            return true;
        };
        for part in query.split('&') {
            let Some((key, value)) = part.split_once('=') else {
                continue;
            };
            if key != "auth_token" && key != "token" {
                continue;
            }
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(value)
                .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(value))
                .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(value));
            if let Ok(bytes) = decoded {
                if bytes == pair.as_bytes() {
                    return true;
                }
            }
        }
        false
    }
}

/// Loopback origins allowed to call the API from a browser.
pub fn is_allowed_origin(origin: &str) -> bool {
    origin == "http://localhost"
        || origin == "https://localhost"
        || origin.starts_with("http://localhost:")
        || origin.starts_with("https://localhost:")
        || origin == "http://127.0.0.1"
        || origin.starts_with("http://127.0.0.1:")
}

/// True when a `Host` header points at loopback (used by the standalone tests).
pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return true;
    }
    let host_only = if trimmed.starts_with('[') {
        trimmed
            .split(']')
            .next()
            .map(|s| format!("{}]", s))
            .unwrap_or_else(|| trimmed.clone())
    } else {
        trimmed.split(':').next().unwrap_or(&trimmed).to_string()
    };
    matches!(
        host_only.as_str(),
        "127.0.0.1" | "localhost" | "[::1]" | "::1"
    )
}

fn json_response(status: StatusCode, body: &'static str) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .unwrap()
}

async fn guard_and_auth_middleware(
    State(auth): State<Arc<AuthConfig>>,
    req: Request,
    next: Next,
) -> Response {
    let origin_hdr = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    if let Some(origin) = origin_hdr.as_deref() {
        if !is_allowed_origin(origin) {
            return json_response(
                StatusCode::FORBIDDEN,
                r#"{"error":"Forbidden: cross-site browser access to the local auth API is blocked"}"#,
            );
        }
    }

    if req.method() == Method::OPTIONS {
        return Response::builder()
            .status(StatusCode::NO_CONTENT)
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(header::ACCESS_CONTROL_ALLOW_METHODS, CORS_METHODS)
            .header(header::ACCESS_CONTROL_ALLOW_HEADERS, CORS_HEADERS)
            .body(Body::empty())
            .unwrap();
    }

    if auth.enabled() {
        let provided = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let mut authorized = auth.matches_basic(provided);
        if !authorized {
            if let Some(query) = req.uri().query() {
                authorized = auth.matches_query(query);
            }
        }
        if !authorized {
            return json_response(StatusCode::UNAUTHORIZED, r#"{"error":"Unauthorized"}"#);
        }
    }

    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(CORS_METHODS),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(CORS_HEADERS),
    );
    resp
}

/// Combined API router: Local-CLI auth + OAuth routes guarded by origin guard
/// and Basic auth configured from the environment.
pub fn api_router() -> Router {
    api_router_with_auth(AuthConfig::from_env())
}

/// Same as [`api_router`] with explicit auth settings (useful for embedding/tests).
pub fn api_router_with_auth(auth: AuthConfig) -> Router {
    crate::provider::router().layer(middleware::from_fn_with_state(
        Arc::new(auth),
        guard_and_auth_middleware,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_origins_match_engine_contract() {
        for origin in [
            "http://localhost",
            "http://localhost:5173",
            "https://localhost:4096",
            "http://127.0.0.1",
            "http://127.0.0.1:4096",
        ] {
            assert!(is_allowed_origin(origin), "{origin} should be allowed");
        }
        for origin in [
            "https://evil.example",
            "http://localhost.evil.com",
            "http://127.0.0.1.evil.com",
            "null",
        ] {
            assert!(!is_allowed_origin(origin), "{origin} should be rejected");
        }
    }

    #[test]
    fn loopback_hosts_match_engine_contract() {
        assert!(is_loopback_host("127.0.0.1:4096"));
        assert!(is_loopback_host("localhost:4096"));
        assert!(is_loopback_host("[::1]:4096"));
        assert!(is_loopback_host(""));
        assert!(!is_loopback_host("192.168.1.50:4096"));
        assert!(!is_loopback_host("evil.example"));
    }

    #[test]
    fn basic_and_query_tokens_match_configured_password() {
        let cfg = AuthConfig {
            username: "arunika".to_string(),
            password: Some("rahasia".to_string()),
        };
        let good = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("arunika:rahasia")
        );
        assert!(cfg.matches_basic(&good));
        assert!(!cfg.matches_basic(""));
        assert!(!cfg.matches_basic("Basic c2FsYWg6c2FsYWg="));

        let token = base64::engine::general_purpose::STANDARD.encode("arunika:rahasia");
        assert!(cfg.matches_query(&format!("foo=1&auth_token={}", token)));
        assert!(!cfg.matches_query("foo=1&auth_token=c2FsYWg6c2FsYWg="));
        assert!(!cfg.matches_query("auth_token=%%%"));

        let open = AuthConfig::disabled();
        assert!(!open.enabled());
        assert!(open.matches_basic("anything"));
        assert!(open.matches_query(""));
    }
}
