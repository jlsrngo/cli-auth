//! Standalone Local-CLI auth runtime extracted from Arunika's `arunika-llm-runtime`.
//!
//! Modules:
//! - [`cred_store`]: credential store, harvesting from installed local CLIs, OAuth
//!   start/poll/refresh flows and quota parsers.
//! - [`bridge`]: local OpenAI-compatible bridge (`/health`, `/v1/models`,
//!   `/v1/chat/completions`) on port 20188 by default.
//! - [`provider`]: engine-style HTTP handlers (`/api/providers/local-cli/*`,
//!   `/api/oauth/:provider/*`).
//! - [`server`]: Basic-auth + origin-guard middleware and the combined API router.
//! - [`paths`] and [`perf`]: local replacements for the `arunika_contracts`
//!   helpers used by the copied sources.
//!
//! `extern crate self as arunika_contracts` keeps the copied source files that
//! refer to `arunika_contracts::paths::*` / `arunika_contracts::perf::*`
//! compiling unchanged inside this crate.

extern crate self as arunika_contracts;

pub mod bridge;
pub mod cred_store;
pub mod paths;
pub mod perf;
pub mod provider;
pub mod server;
