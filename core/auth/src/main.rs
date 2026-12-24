//! Standalone `cli-auth` binary: runs the Local-CLI bridge and the auth API.
//!
//! Defaults:
//! - bridge: `http://127.0.0.1:20188` (`/health`, `/v1/models`, `/v1/chat/completions`)
//! - API:    `http://127.0.0.1:4096`  (`/api/providers/local-cli/*`, `/api/oauth/:provider/*`)
//!
//! The API uses the same Basic auth env vars as Arunika:
//! `ARUNIKA_SERVER_USERNAME` (default `arunika`) and `ARUNIKA_SERVER_PASSWORD`
//! (empty = auth disabled, loopback only).

use cli_auth::bridge::{start_bridge_server, LOCAL_CLI_BRIDGE_PORT};
use cli_auth::paths::arunika_dot_dir;
use cli_auth::server::{api_router_with_auth, AuthConfig};
use serde_json::json;
use tokio::net::TcpListener;

const DEFAULT_API_PORT: u16 = 4096;

const HELP: &str = "\
cli-auth - standalone Local-CLI auth runtime + OpenAI-compatible bridge

USAGE:
    cli-auth [OPTIONS]

OPTIONS:
    --port <PORT>           API port (default: env PORT or 4096)
    --bridge-port <PORT>    Bridge port (default: env CLI_AUTH_BRIDGE_PORT or 20188)
    --no-bridge             Do not start the Local-CLI bridge
    --no-api                Do not start the auth API server
    -h, --help              Show this help
    -V, --version           Show version

ENV:
    ARUNIKA_SERVER_USERNAME   Basic auth username (default: arunika)
    ARUNIKA_SERVER_PASSWORD   Basic auth password (empty = disabled)
    PORT                      API port if --port is not passed
    CLI_AUTH_BRIDGE_PORT      Bridge port if --bridge-port is not passed
";

#[derive(Debug, Clone)]
struct Options {
    port: u16,
    bridge_port: u16,
    no_bridge: bool,
    no_api: bool,
}

enum Parsed {
    Run(Options),
    Print(String),
}

fn env_port(key: &str, default: u16) -> Result<u16, String> {
    match std::env::var(key) {
        Ok(raw) if !raw.trim().is_empty() => raw
            .trim()
            .parse::<u16>()
            .map_err(|_| format!("invalid {key} value: {raw:?}")),
        _ => Ok(default),
    }
}

fn parse_port(flag: &str, raw: &str) -> Result<u16, String> {
    raw.trim()
        .parse::<u16>()
        .map_err(|_| format!("invalid value for {flag}: {raw:?}"))
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Parsed, String> {
    let mut opts = Options {
        port: env_port("PORT", DEFAULT_API_PORT)?,
        bridge_port: env_port("CLI_AUTH_BRIDGE_PORT", LOCAL_CLI_BRIDGE_PORT)?,
        no_bridge: false,
        no_api: false,
    };
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Parsed::Print(HELP.to_string())),
            "-V" | "--version" => {
                return Ok(Parsed::Print(format!(
                    "cli-auth {}\n",
                    env!("CARGO_PKG_VERSION")
                )))
            }
            "--port" => {
                let raw = it.next().ok_or("--port needs a value")?;
                opts.port = parse_port("--port", &raw)?;
            }
            "--bridge-port" => {
                let raw = it.next().ok_or("--bridge-port needs a value")?;
                opts.bridge_port = parse_port("--bridge-port", &raw)?;
            }
            "--no-bridge" => opts.no_bridge = true,
            "--no-api" => opts.no_api = true,
            other => return Err(format!("unknown argument: {other}\n\n{HELP}")),
        }
    }
    if opts.no_bridge && opts.no_api {
        return Err("--no-bridge and --no-api cannot be combined".to_string());
    }
    Ok(Parsed::Run(opts))
}

fn write_engine_info(
    api_port: u16,
    bridge_port: u16,
    basic_auth: bool,
) -> Option<std::path::PathBuf> {
    let path = arunika_dot_dir().join("engine-info.json");
    let payload = json!({
        "port": api_port,
        "hostname": "127.0.0.1",
        "url": format!("http://127.0.0.1:{}", api_port),
        "bridgePort": bridge_port,
        "bridgeUrl": format!("http://127.0.0.1:{}/v1", bridge_port),
        "pid": std::process::id(),
        "runtime": "cli-auth standalone",
        "version": env!("CARGO_PKG_VERSION"),
        "auth": if basic_auth { "basic" } else { "none" },
    });
    let raw = serde_json::to_string_pretty(&payload).ok()?;
    std::fs::write(&path, raw).ok()?;
    Some(path)
}

async fn wait_for_ctrl_c() {
    let _ = tokio::signal::ctrl_c().await;
}

async fn run() -> Result<(), String> {
    let opts = match parse_args(std::env::args().skip(1))? {
        Parsed::Print(text) => {
            print!("{}", text);
            return Ok(());
        }
        Parsed::Run(opts) => opts,
    };

    let auth = AuthConfig::from_env();
    let mut bridge_port = opts.bridge_port;

    if !opts.no_bridge {
        bridge_port = start_bridge_server(opts.bridge_port)
            .await
            .map_err(|e| format!("failed to start Local-CLI bridge: {e}"))?;
        cli_auth::cred_store::register_local_cli_to_config(bridge_port);
        println!(
            "[cli-auth] Local-CLI Bridge listening on http://127.0.0.1:{}/v1",
            bridge_port
        );
    }

    if opts.no_api {
        println!("[cli-auth] API disabled; press Ctrl+C to stop.");
        wait_for_ctrl_c().await;
        return Ok(());
    }

    let listener = match TcpListener::bind(("127.0.0.1", opts.port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!(
                "[cli-auth] port {} unavailable ({}), falling back to an ephemeral port",
                opts.port, e
            );
            TcpListener::bind(("127.0.0.1", 0))
                .await
                .map_err(|e| format!("failed to bind auth API: {e}"))?
        }
    };
    let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(opts.port);
    let info_path = write_engine_info(actual_port, bridge_port, auth.enabled());

    println!(
        "[cli-auth] Auth API listening on http://127.0.0.1:{} (basic auth: {})",
        actual_port,
        if auth.enabled() { "on" } else { "off" }
    );
    if let Some(path) = info_path {
        println!("[cli-auth] engine-info written to {}", path.display());
    }

    let app = api_router_with_auth(auth);
    axum::serve(listener, app)
        .with_graceful_shutdown(wait_for_ctrl_c())
        .await
        .map_err(|e| format!("API server error: {e}"))
}

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("[cli-auth] error: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_defaults_and_flags() {
        match parse_args(Vec::new()).unwrap() {
            Parsed::Run(o) => {
                assert_eq!(o.bridge_port, LOCAL_CLI_BRIDGE_PORT);
                assert!(!o.no_bridge);
                assert!(!o.no_api);
            }
            _ => panic!("expected run"),
        }
        match parse_args(vec![
            "--port".to_string(),
            "5000".to_string(),
            "--bridge-port".to_string(),
            "21000".to_string(),
            "--no-bridge".to_string(),
        ])
        .unwrap()
        {
            Parsed::Run(o) => {
                assert_eq!(o.port, 5000);
                assert_eq!(o.bridge_port, 21000);
                assert!(o.no_bridge);
                assert!(!o.no_api);
            }
            _ => panic!("expected run"),
        }
        assert!(parse_args(vec!["--port".to_string()]).is_err());
        assert!(parse_args(vec!["--port".to_string(), "abc".to_string()]).is_err());
        assert!(parse_args(vec!["--nope".to_string()]).is_err());
        assert!(parse_args(vec!["--no-bridge".to_string(), "--no-api".to_string()]).is_err());
        assert!(matches!(
            parse_args(vec!["--help".to_string()]).unwrap(),
            Parsed::Print(_)
        ));
    }
}
