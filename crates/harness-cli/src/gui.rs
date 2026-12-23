//! `4harness gui` and what the browser interface can see and change of this program's setup.

use std::collections::HashMap;
use std::io::{BufRead, IsTerminal};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use async_trait::async_trait;
use harness_core::HarnessEngine;
use harness_providers::{
    CompletionRequest, ComposedHttpProvider, ModelProvider, ProviderError, ProviderResponse,
    ProviderStreamChunk,
};
use harness_server::{Controls, Daemon, Logins};
use serde_json::{json, Map, Value};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

use crate::endpoint::{Credentials, Endpoint};

/// Tried first, so that the address usually stays the same.
const PORT: u16 = 4801;

/// Sends each request in the wire dialect of its own model. A daemon's sessions run side by side
/// and can use different models, so they cannot share one provider's dialect.
pub struct ModelRouter {
    endpoint: Endpoint,
    providers: Mutex<HashMap<String, Arc<ComposedHttpProvider>>>,
}

impl ModelRouter {
    pub fn new(endpoint: Endpoint) -> Result<Self> {
        let router = Self {
            endpoint,
            providers: Mutex::default(),
        };
        // Reports a bad endpoint now instead of at the first message.
        router.provider(&router.endpoint.model)?;
        Ok(router)
    }

    fn provider(&self, model: &str) -> Result<Arc<ComposedHttpProvider>> {
        let mut providers = self.providers.lock().expect("provider lock poisoned");
        if let Some(provider) = providers.get(model) {
            return Ok(provider.clone());
        }
        let mut endpoint = self.endpoint.clone();
        endpoint.model = model.to_string();
        let provider = Arc::new(endpoint.provider()?);
        providers.insert(model.to_string(), provider.clone());
        Ok(provider)
    }
}

#[async_trait]
impl ModelProvider for ModelRouter {
    fn provider_name(&self) -> &str {
        &self.endpoint.name
    }

    fn default_model(&self) -> &str {
        &self.endpoint.model
    }

    async fn stream_completion(
        &self,
        request: CompletionRequest,
        chunks: mpsc::UnboundedSender<ProviderStreamChunk>,
    ) -> Result<ProviderResponse, ProviderError> {
        let provider = self
            .provider(&request.model)
            .map_err(|err| ProviderError::Protocol(format!("{err:#}")))?;
        provider.stream_completion(request, chunks).await
    }
}

/// What the browser interface shows besides sessions.
pub struct Setup {
    pub router: Arc<ModelRouter>,
    pub db_path: PathBuf,
    pub auto_approve: bool,
    pub mcp_servers: Vec<String>,
    pub mcp_problems: Mutex<Vec<String>>,
}

#[async_trait]
impl Controls for Setup {
    fn info(&self) -> Map<String, Value> {
        let endpoint = &self.router.endpoint;
        let key = match &endpoint.credentials {
            Credentials::None => json!({ "kind": "none" }),
            Credentials::Command(program) => json!({ "kind": "command", "program": program }),
            Credentials::Key(key) => json!({ "kind": "key", "masked": key.masked_token() }),
        };
        let problems = self.mcp_problems.lock().expect("mcp lock poisoned").clone();
        let info = json!({
            "endpoint": endpoint.name,
            "base_url": endpoint.base_url,
            "key": key,
            "database": self.db_path,
            "auto_approve": self.auto_approve,
            "mcp_servers": self.mcp_servers,
            "mcp_problems": problems,
        });
        match info {
            Value::Object(info) => info,
            _ => Map::new(),
        }
    }

    async fn list_models(&self) -> Result<Vec<String>, String> {
        let provider = self.router.provider(&self.router.endpoint.model);
        let provider = provider.map_err(|err| format!("{err:#}"))?;
        provider.list_models().await.map_err(|err| err.to_string())
    }

    fn set_key(&self, key: &str) -> Result<(), String> {
        match self.router.endpoint.key() {
            Some(current) => current.set_token(key).map_err(|err| err.to_string()),
            None => Err("this endpoint does not use an API key".into()),
        }
    }
}

/// Serves the interface on this machine only, and opens it in the default browser.
pub async fn run(
    engine: Arc<HarnessEngine>,
    setup: Arc<Setup>,
    workspace: PathBuf,
    port: Option<u16>,
    open: bool,
) -> Result<()> {
    let listener = match port {
        Some(port) => TcpListener::bind(("127.0.0.1", port))
            .await
            .with_context(|| format!("cannot use port {port}"))?,
        None => match TcpListener::bind(("127.0.0.1", PORT)).await {
            Ok(listener) => listener,
            Err(_) => TcpListener::bind(("127.0.0.1", 0)).await?,
        },
    };
    let base = format!("http://{}", listener.local_addr()?);
    let logins = Arc::new(Logins::default());
    let shown = workspace.display().to_string();
    let daemon = Daemon {
        engine,
        workspace,
        // Only the browser needs access, and it signs in with a link.
        token: uuid::Uuid::new_v4().simple().to_string()
            + &uuid::Uuid::new_v4().simple().to_string(),
        logins: logins.clone(),
        controls: Some(setup),
    };

    println!("4Harness is running for {shown}\n");
    let show = move || {
        let link = format!("{base}/login?code={}", logins.new_link());
        println!("  {link}");
        if open && !open_browser(&link) {
            println!("  Could not open a browser. Open the link above yourself.");
        }
    };
    show();
    println!("\n  The link works once. Press enter for a new one, ctrl+c to stop.");
    if std::io::stdin().is_terminal() {
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                if line.is_err() {
                    break;
                }
                show();
            }
        });
    }
    harness_server::serve(listener, daemon).await?;
    Ok(())
}

fn open_browser(url: &str) -> bool {
    let (program, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else {
        ("xdg-open", &[])
    };
    let quiet = std::process::Stdio::null;
    std::process::Command::new(program)
        .args(args)
        .arg(url)
        .stdin(quiet())
        .stdout(quiet())
        .stderr(quiet())
        .status()
        .is_ok_and(|status| status.success())
}
