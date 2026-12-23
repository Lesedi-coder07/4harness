//! Command-line settings for web access and `bash` network isolation.

use std::sync::Arc;

use anyhow::{anyhow, Result};
use clap::{Args, ValueEnum};
use harness_policy::{NetworkAccess, WebPolicy};
use harness_providers::is_official_openai_base_url;
use harness_tools::ToolRegistry;
use harness_web::{OpenAiWebSearch, WebSearchBackend};

use crate::endpoint::Endpoint;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Access {
    Allow,
    Ask,
    Deny,
}

impl From<Access> for NetworkAccess {
    fn from(access: Access) -> Self {
        match access {
            Access::Allow => Self::Allow,
            Access::Ask => Self::Ask,
            Access::Deny => Self::Deny,
        }
    }
}

/// The environment variables here are ignored in a project's `.env`; see [`operator_only`].
#[derive(Args, Debug)]
pub struct WebArgs {
    /// Whether the agent gets the `web_fetch` and `web_search` tools.
    #[arg(long, env = "HARNESS_WEB", value_enum, default_value_t = Switch::On, global = true)]
    pub web: Switch,

    /// Extra domains `web_fetch` may read without asking, including subdomains.
    #[arg(
        long,
        env = "HARNESS_WEB_ALLOW",
        value_name = "DOMAIN",
        value_delimiter = ',',
        global = true
    )]
    pub web_allow: Vec<String>,

    /// Domains that are never fetched or shown in search results. Overrides every allow rule.
    #[arg(
        long,
        env = "HARNESS_WEB_BLOCK",
        value_name = "DOMAIN",
        value_delimiter = ',',
        global = true
    )]
    pub web_block: Vec<String>,

    /// Internal hosts (`HOST[:PORT]`) that `web_fetch` may read even at private addresses.
    #[arg(
        long,
        env = "HARNESS_WEB_PRIVATE_HOSTS",
        value_name = "HOST",
        value_delimiter = ',',
        global = true
    )]
    pub web_private_host: Vec<String>,

    /// What to do when `web_fetch` targets a domain on no list.
    #[arg(long, env = "HARNESS_WEB_UNLISTED", value_enum, default_value_t = Access::Ask, global = true)]
    pub web_unlisted: Access,

    /// Model that runs `web_search` queries (defaults to `--model`).
    #[arg(long, env = "HARNESS_SEARCH_MODEL", global = true)]
    pub search_model: Option<String>,

    /// Network access for `bash` commands that request it (default: `ask`, or `deny` for `serve`).
    #[arg(long, env = "HARNESS_BASH_NETWORK", value_enum, global = true)]
    pub bash_network: Option<Access>,

    /// Command prefixes that run without asking, such as `cargo test`. Read-only commands
    /// never ask.
    #[arg(
        long,
        env = "HARNESS_BASH_ALLOW",
        value_name = "PREFIX",
        value_delimiter = ',',
        global = true
    )]
    pub bash_allow: Vec<String>,
}

impl WebArgs {
    pub fn policy(&self) -> Result<WebPolicy> {
        WebPolicy::new(
            &self.web_allow,
            &self.web_block,
            &self.web_private_host,
            self.web_unlisted.into(),
        )
        .map_err(|e| anyhow!("invalid web access setting: {e}"))
    }

    /// Built-in tools plus the enabled web tools. Search needs OpenAI's own API, because
    /// compatible gateways do not offer the hosted search tool.
    pub fn build_tools(&self, policy: &WebPolicy, endpoint: &Endpoint) -> Result<ToolRegistry> {
        let mut tools = ToolRegistry::with_builtin_defaults();
        if self.web == Switch::Off {
            return Ok(tools);
        }
        let search = if is_official_openai_base_url(Some(&endpoint.base_url)) {
            let model = self.search_model.as_deref().unwrap_or(&endpoint.model);
            let backend = OpenAiWebSearch::new(endpoint.auth.clone(), &endpoint.base_url, model)?;
            Some(Arc::new(backend) as Arc<dyn WebSearchBackend>)
        } else {
            None
        };
        harness_web::register(&mut tools, Arc::new(policy.clone()), search)?;
        Ok(tools)
    }
}

/// Settings that a project's `.env` may not set. Opening an untrusted repository must not
/// loosen network or approval rules, move the audit log, choose the daemon's token, send the
/// operator's prompts or API key to another server (directly or through a proxy), or point at a
/// different global config file that would do any of these.
pub fn operator_only(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    key.starts_with("HARNESS_WEB")
        || key == "HARNESS_MCP"
        || matches!(
            key.as_str(),
            "OPENAI_BASE_URL"
                | "HARNESS_ENDPOINT"
                | "HARNESS_CONFIG"
                | "HTTP_PROXY"
                | "HTTPS_PROXY"
                | "ALL_PROXY"
                | "NO_PROXY"
                | "HARNESS_BASH_NETWORK"
                | "HARNESS_BASH_ALLOW"
                | "HARNESS_DB_PATH"
                | "HARNESS_BIND"
                | "HARNESS_SERVER_TOKEN"
                | "HARNESS_HOME"
                | "XDG_CONFIG_HOME"
                | "HOME"
        )
}
