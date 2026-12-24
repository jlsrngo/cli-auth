//! Provider HTTP handlers extracted from Arunika's `arunika-llm-runtime`.
//!
//! Only the Local-CLI auth related modules are kept here:
//! - [`config`]: read/write `~/.config/arunika/arunika.json` (unchanged copy).
//! - [`local_cli`]: `/api/providers/local-cli/*` handlers (unchanged copy).
//! - [`cli_diagnostics`]: ping evaluation + card states (standalone port probe).
//! - [`oauth`]: `/api/oauth/:provider/*` profile login (unchanged copy).

pub mod cli_diagnostics;
pub mod config;
pub mod local_cli;
pub mod oauth;

pub use config::{read_arunika_config, write_arunika_config};

use axum::{
    routing::{delete, get, post},
    Router,
};

/// Router for the Local-CLI auth + OAuth API (same paths as Arunika's engine).
///
/// The caller is expected to wrap this with the auth middleware from
/// [`crate::server`] (`api_router()` does both).
pub fn router() -> Router {
    Router::new()
        .merge(oauth::router())
        .route(
            "/api/providers/local-cli/status",
            get(local_cli::handle_local_cli_status),
        )
        .route(
            "/providers/local-cli/status",
            get(local_cli::handle_local_cli_status),
        )
        .route(
            "/api/providers/local-cli/ping",
            post(cli_diagnostics::handle_local_cli_ping),
        )
        .route(
            "/providers/local-cli/ping",
            post(cli_diagnostics::handle_local_cli_ping),
        )
        .route(
            "/api/providers/local-cli/quotas",
            get(local_cli::handle_local_cli_quotas),
        )
        .route(
            "/api/providers/local-cli/quota",
            get(local_cli::handle_local_cli_quota_post),
        )
        .route(
            "/api/providers/local-cli/quotas",
            post(local_cli::handle_local_cli_quota_post),
        )
        .route(
            "/providers/local-cli/quota",
            get(local_cli::handle_local_cli_quota_post),
        )
        .route(
            "/api/providers/local-cli/models",
            post(local_cli::handle_local_cli_models),
        )
        .route(
            "/providers/local-cli/models",
            post(local_cli::handle_local_cli_models),
        )
        .route(
            "/api/providers/local-cli/discovered",
            get(local_cli::handle_local_cli_discovered),
        )
        .route(
            "/providers/local-cli/discovered",
            get(local_cli::handle_local_cli_discovered),
        )
        .route(
            "/api/providers/local-cli/connect",
            post(local_cli::handle_local_cli_connect),
        )
        .route(
            "/providers/local-cli/connect",
            post(local_cli::handle_local_cli_connect),
        )
        .route(
            "/api/providers/local-cli/login",
            post(local_cli::handle_local_cli_login),
        )
        .route(
            "/providers/local-cli/login",
            post(local_cli::handle_local_cli_login),
        )
        .route(
            "/api/providers/local-cli/inject",
            post(local_cli::handle_local_cli_inject),
        )
        .route(
            "/providers/local-cli/inject",
            post(local_cli::handle_local_cli_inject),
        )
        .route(
            "/api/providers/local-cli/oauth/start",
            post(local_cli::handle_local_cli_oauth_start),
        )
        .route(
            "/providers/local-cli/oauth/start",
            post(local_cli::handle_local_cli_oauth_start),
        )
        .route(
            "/api/providers/local-cli/oauth/status",
            post(local_cli::handle_local_cli_oauth_status),
        )
        .route(
            "/providers/local-cli/oauth/status",
            post(local_cli::handle_local_cli_oauth_status),
        )
        .route(
            "/api/providers/local-cli/harvest",
            post(local_cli::handle_local_cli_harvest),
        )
        .route(
            "/api/providers/local-cli/signin",
            post(local_cli::handle_local_cli_signin),
        )
        .route(
            "/api/providers/local-cli/token",
            post(local_cli::handle_local_cli_token),
        )
        .route(
            "/api/providers/local-cli/refresh",
            post(local_cli::handle_local_cli_refresh),
        )
        .route(
            "/providers/local-cli/refresh",
            post(local_cli::handle_local_cli_refresh),
        )
        .route(
            "/api/providers/local-cli/:source",
            delete(local_cli::handle_local_cli_delete),
        )
}
