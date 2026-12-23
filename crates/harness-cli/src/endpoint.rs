//! Which model server to use, and how to reach and authenticate to it.
//!
//! OpenAI is built in. Private cloud and self-hosted servers are named in the operator's
//! `config.toml`. That file is never read from a project, because an endpoint decides where
//! prompts and credentials go, and a token command is arbitrary code.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use clap::{parser::ValueSource, ArgMatches, Args, ValueEnum};
use harness_providers::{
    is_loopback_url, AuthStrategy, CommandTokenRefresher, ComposedHttpProvider, DynamicBearerAuth,
    HttpOptions, NoAuth, OpenAiDialectKind, RefreshingBearerAuth,
};
use serde::Deserialize;

use crate::mcp::{McpSettings, ServerEntry};

/// Name of the built-in endpoint.
pub const OPENAI: &str = "openai";
const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
const OPENAI_MODEL: &str = "gpt-6.2-sol";

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliDialect {
    OpenaiChat,
    OpenaiResponses,
}

impl From<CliDialect> for OpenAiDialectKind {
    fn from(d: CliDialect) -> Self {
        match d {
            CliDialect::OpenaiChat => OpenAiDialectKind::OpenaiChat,
            CliDialect::OpenaiResponses => OpenAiDialectKind::OpenaiResponses,
        }
    }
}

#[derive(Args, Debug)]
pub struct EndpointArgs {
    /// Model server to use: `openai`, or a name from `config.toml`.
    #[arg(short, long, env = "HARNESS_ENDPOINT", global = true)]
    endpoint: Option<String>,

    /// Endpoint configuration file (defaults to `~/.config/harness/config.toml`).
    #[arg(long, env = "HARNESS_CONFIG", value_name = "FILE", global = true)]
    config: Option<PathBuf>,

    /// API key for the endpoint (defaults to `OPENAI_API_KEY`, or the variable in `config.toml`).
    #[arg(long, env = "OPENAI_API_KEY", hide_env_values = true, global = true)]
    api_key: Option<String>,

    /// Model ID or deployment name (defaults to the endpoint's model, or `gpt-6.2-sol` on OpenAI).
    #[arg(short, long, env = "HARNESS_MODEL", global = true)]
    model: Option<String>,

    /// Wire dialect: `openai-responses` for /responses or `openai-chat` for /chat/completions.
    /// By default, /responses is used on OpenAI and for its reasoning models (`gpt-5+`, `o3`, `codex`).
    #[arg(long, env = "HARNESS_OPENAI_DIALECT", value_enum, global = true)]
    dialect: Option<CliDialect>,

    /// Base URL of an OpenAI-compatible server (defaults to `https://api.openai.com/v1`).
    #[arg(long, env = "OPENAI_BASE_URL", global = true)]
    base_url: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigFile {
    default_endpoint: Option<String>,
    #[serde(default)]
    endpoints: BTreeMap<String, EndpointConfig>,
    #[serde(default)]
    mcp_servers: BTreeMap<String, ServerEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EndpointConfig {
    base_url: String,
    model: Option<String>,
    dialect: Option<OpenAiDialectKind>,
    api_version: Option<String>,
    #[serde(default)]
    auth: AuthConfig,
    ca_file: Option<PathBuf>,
    client_cert_file: Option<PathBuf>,
    client_key_file: Option<PathBuf>,
    read_timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AuthConfig {
    #[default]
    None,
    BearerEnv {
        env: String,
    },
    HeaderEnv {
        header: String,
        env: String,
    },
    Command {
        command: Vec<String>,
        #[serde(default = "default_token_ttl")]
        ttl_secs: u64,
    },
}

/// `az` guarantees its tokens for at least five minutes.
fn default_token_ttl() -> u64 {
    300
}

#[derive(Clone)]
pub enum Credentials {
    None,
    /// A key the operator can type in or replace.
    Key(Arc<DynamicBearerAuth>),
    /// Short-lived tokens printed by this program.
    Command(String),
}

/// A resolved model server.
#[derive(Clone)]
pub struct Endpoint {
    pub name: String,
    pub base_url: String,
    /// Model for new sessions.
    pub model: String,
    pub auth: Arc<dyn AuthStrategy>,
    pub credentials: Credentials,
    /// Set when the operator chose a wire dialect, so switching models leaves it alone.
    dialect: Option<OpenAiDialectKind>,
    api_version: Option<String>,
    http: HttpOptions,
}

impl Endpoint {
    pub fn is_builtin(&self) -> bool {
        self.name == OPENAI
    }

    pub fn key(&self) -> Option<&Arc<DynamicBearerAuth>> {
        match &self.credentials {
            Credentials::Key(key) => Some(key),
            _ => None,
        }
    }

    pub fn dialect_for(&self, model: &str) -> OpenAiDialectKind {
        self.dialect
            .unwrap_or_else(|| OpenAiDialectKind::auto_for_endpoint(model, Some(&self.base_url)))
    }

    /// Keeps the wire dialect matched to the model unless the operator pinned one.
    pub async fn sync_dialect(&self, provider: &ComposedHttpProvider, model: &str) {
        provider.set_dialect_kind(self.dialect_for(model)).await;
    }

    pub fn provider(&self) -> Result<ComposedHttpProvider> {
        ComposedHttpProvider::with_http_options(
            &self.name,
            &self.base_url,
            self.api_version.clone(),
            &self.model,
            self.auth.clone(),
            self.dialect_for(&self.model).dialect(),
            &self.http,
        )
        .with_context(|| format!("endpoint `{}`", self.name))
    }

    /// Fails early when nobody will be able to type in a missing key.
    pub fn require_key(&self) -> Result<()> {
        match self.key() {
            Some(key) if !key.has_token() => bail!(
                "no API key for endpoint `{}`: export {}, add it to ~/.config/harness/.env, or pass --api-key",
                self.name,
                key.env_var()
            ),
            _ => Ok(()),
        }
    }

    /// Whether credentials cross a network unencrypted.
    pub fn sends_credentials_in_clear(&self) -> bool {
        !matches!(self.credentials, Credentials::None)
            && self.base_url.starts_with("http://")
            && !is_loopback_url(&self.base_url)
    }
}

impl EndpointArgs {
    /// Combines flags, environment, and the operator's config file.
    ///
    /// `project_env` names the variables that came from a project's `.env`; token commands
    /// run without them.
    pub fn resolve(
        &self,
        matches: &ArgMatches,
        config_dir: Option<&Path>,
        project_env: &[String],
    ) -> Result<Endpoint> {
        let flag = |id| matches.value_source(id) == Some(ValueSource::CommandLine);
        let (config, config_dir) = self.load_config(config_dir)?;
        let name = match (&self.endpoint, config.default_endpoint) {
            (Some(name), _) => name.clone(),
            // An explicit URL means "this server", not the configured default.
            (None, Some(name)) if !flag("base_url") => name,
            _ => OPENAI.into(),
        };
        if name == OPENAI {
            return self.openai();
        }

        let mut endpoints = config.endpoints;
        let Some(entry) = endpoints.remove(&name) else {
            let known: Vec<&str> = std::iter::once(OPENAI)
                .chain(endpoints.keys().map(String::as_str))
                .collect();
            bail!("unknown endpoint `{name}`; available: {}", known.join(", "));
        };
        if flag("base_url") {
            bail!("--base-url cannot be combined with endpoint `{name}`, which sets its own");
        }
        let typed_key = self.api_key.clone().filter(|_| flag("api_key"));
        let typed_model = self.model.clone().filter(|_| flag("model"));
        let typed_dialect = self.dialect.filter(|_| flag("dialect"));
        entry
            .resolve(
                name.clone(),
                typed_key,
                // HARNESS_MODEL usually names an OpenAI model, so the endpoint's own comes first.
                typed_model,
                self.model.clone(),
                typed_dialect.map(Into::into),
                &config_dir,
                project_env,
            )
            .with_context(|| format!("endpoint `{name}`"))
    }

    /// The MCP servers in the operator's config file.
    pub fn mcp_settings(
        &self,
        enabled: bool,
        config_dir: Option<&Path>,
        project_env: &[String],
    ) -> Result<McpSettings> {
        let (config, config_dir) = self.load_config(config_dir)?;
        Ok(McpSettings {
            enabled,
            servers: config.mcp_servers,
            config_dir,
            project_env: project_env.to_vec(),
        })
    }

    fn openai(&self) -> Result<Endpoint> {
        let key = Arc::new(DynamicBearerAuth::new(
            self.api_key.clone(),
            "OPENAI_API_KEY",
        ));
        Ok(Endpoint {
            name: OPENAI.into(),
            base_url: self
                .base_url
                .clone()
                .filter(|url| !url.trim().is_empty())
                .unwrap_or_else(|| OPENAI_BASE_URL.into()),
            model: self.model.clone().unwrap_or_else(|| OPENAI_MODEL.into()),
            auth: key.clone(),
            credentials: Credentials::Key(key),
            dialect: self.dialect.map(Into::into),
            api_version: None,
            http: HttpOptions::default(),
        })
    }

    /// The parsed file and the directory it is in. A missing default file is an empty one.
    fn load_config(&self, default_dir: Option<&Path>) -> Result<(ConfigFile, PathBuf)> {
        let path = match (&self.config, default_dir) {
            (Some(path), _) => std::path::absolute(path)?,
            (None, Some(dir)) if dir.join("config.toml").is_file() => {
                std::path::absolute(dir.join("config.toml"))?
            }
            _ => return Ok((ConfigFile::default(), PathBuf::new())),
        };
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let config: ConfigFile =
            toml::from_str(&text).with_context(|| format!("invalid {}", path.display()))?;
        if config.endpoints.contains_key(OPENAI) {
            bail!(
                "{}: `{OPENAI}` is built in; give the endpoint another name",
                path.display()
            );
        }
        let dir = path.parent().unwrap_or(Path::new("/")).to_path_buf();
        Ok((config, dir))
    }
}

impl AuthConfig {
    /// `project_env` is as for [`EndpointArgs::resolve`].
    pub fn resolve(
        self,
        typed_key: Option<String>,
        config_dir: &Path,
        project_env: &[String],
    ) -> Result<(Credentials, Arc<dyn AuthStrategy>)> {
        Ok(match self {
            AuthConfig::None => (Credentials::None, Arc::new(NoAuth)),
            AuthConfig::BearerEnv { env } => {
                harness_sandbox::mark_sensitive_env_var(&env);
                let key = Arc::new(DynamicBearerAuth::new(typed_key, env));
                (Credentials::Key(key.clone()), key)
            }
            AuthConfig::HeaderEnv { header, env } => {
                harness_sandbox::mark_sensitive_env_var(&env);
                let key = Arc::new(DynamicBearerAuth::new(typed_key, env).with_header(&header)?);
                (Credentials::Key(key.clone()), key)
            }
            AuthConfig::Command { command, ttl_secs } => {
                let program = command
                    .first()
                    .filter(|program| !program.is_empty())
                    .context("auth.command must name a program")?
                    .clone();
                let refresher = CommandTokenRefresher {
                    argv: command,
                    // Tokens are renewed a minute early, so anything shorter is never reused.
                    ttl: Duration::from_secs(ttl_secs),
                    cwd: config_dir.to_path_buf(),
                    withheld_env: project_env.to_vec(),
                };
                let auth = RefreshingBearerAuth::new(Arc::new(refresher));
                (Credentials::Command(program), Arc::new(auth))
            }
        })
    }
}

/// A path from the config file: relative to the file's directory, with `~` for the home directory.
pub fn config_path(config_dir: &Path, path: &Path) -> PathBuf {
    match (path.strip_prefix("~"), std::env::var_os("HOME")) {
        (Ok(rest), Some(home)) => PathBuf::from(home).join(rest),
        (Ok(_), None) => path.to_path_buf(),
        (Err(_), _) => config_dir.join(path),
    }
}

impl EndpointConfig {
    #[allow(clippy::too_many_arguments)]
    fn resolve(
        self,
        name: String,
        typed_key: Option<String>,
        typed_model: Option<String>,
        fallback_model: Option<String>,
        typed_dialect: Option<OpenAiDialectKind>,
        config_dir: &Path,
        project_env: &[String],
    ) -> Result<Endpoint> {
        check_base_url(&self.base_url)?;
        if typed_key.is_some()
            && !matches!(
                self.auth,
                AuthConfig::BearerEnv { .. } | AuthConfig::HeaderEnv { .. }
            )
        {
            bail!("--api-key has no effect here; this endpoint does not use an API key");
        }
        let (credentials, auth) = self.auth.resolve(typed_key, config_dir, project_env)?;
        let path = |p: PathBuf| config_path(config_dir, &p);
        let client_cert = match (self.client_cert_file, self.client_key_file) {
            (Some(cert), Some(key)) => Some((path(cert), path(key))),
            (None, None) => None,
            _ => bail!("client_cert_file and client_key_file must be set together"),
        };
        Ok(Endpoint {
            name,
            base_url: self.base_url,
            model: typed_model
                .or(self.model)
                .or(fallback_model)
                .context("no model: set `model` in config.toml or pass --model")?,
            auth,
            credentials,
            dialect: typed_dialect.or(self.dialect),
            api_version: self.api_version,
            http: HttpOptions {
                ca_file: self.ca_file.map(path),
                client_cert,
                read_timeout: self.read_timeout_secs.map(Duration::from_secs),
            },
        })
    }
}

fn check_base_url(raw: &str) -> Result<()> {
    let url = url::Url::parse(raw).map_err(|e| anyhow!("invalid base_url: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("base_url must start with https:// or http://");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("base_url must not contain credentials; use `auth`");
    }
    if url.query().is_some() || url.fragment().is_some() {
        bail!("base_url must not contain `?` or `#`; use `api_version` for Azure's version");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{Command, FromArgMatches};

    const CONFIG: &str = r#"
default_endpoint = "local"

[endpoints.local]
base_url = "http://localhost:11434/v1"
model = "qwen3"
read_timeout_secs = 600

[endpoints.azure]
base_url = "https://acme.openai.azure.com/openai/v1"
model = "prod-gpt"
dialect = "openai-responses"
auth = { type = "header_env", header = "api-key", env = "HARNESS_TEST_AZURE" }

[endpoints.vertex]
base_url = "https://aiplatform.googleapis.com/v1/projects/p/locations/global/endpoints/openapi"
auth = { type = "command", command = ["gcloud", "print-token"] }
ca_file = "corp-ca.pem"
"#;

    fn resolve_with(config: &str, args: &[&str]) -> Result<Endpoint> {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("harness-cfg-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("config.toml"), config)?;
        let argv = std::iter::once("harness").chain(args.iter().copied());
        let matches = EndpointArgs::augment_args(Command::new("harness")).get_matches_from(argv);
        let endpoint = EndpointArgs::from_arg_matches(&matches)?.resolve(&matches, Some(&dir), &[]);
        std::fs::remove_dir_all(&dir)?;
        endpoint
    }

    fn error(config: &str, args: &[&str]) -> String {
        match resolve_with(config, args) {
            Ok(endpoint) => panic!("expected an error, got endpoint `{}`", endpoint.name),
            Err(err) => format!("{err:#}"),
        }
    }

    #[test]
    fn picks_the_endpoint_and_its_model() {
        let local = resolve_with(CONFIG, &[]).unwrap();
        assert_eq!(
            (local.name.as_str(), local.model.as_str()),
            ("local", "qwen3")
        );
        assert!(local.key().is_none());
        assert_eq!(local.http.read_timeout, Some(Duration::from_secs(600)));
        assert_eq!(local.dialect_for("qwen3"), OpenAiDialectKind::OpenaiChat);

        let azure = resolve_with(CONFIG, &["-e", "azure", "-m", "other", "--api-key", "k"]);
        let azure = azure.unwrap();
        assert_eq!(azure.model, "other");
        assert!(azure.key().unwrap().has_token());
        assert_eq!(azure.dialect_for("any"), OpenAiDialectKind::OpenaiResponses);

        let vertex = resolve_with(CONFIG, &["-e", "vertex", "-m", "google/g"]).unwrap();
        assert!(matches!(&vertex.credentials, Credentials::Command(p) if p == "gcloud"));
        let ca = vertex.http.ca_file.unwrap();
        assert!(ca.is_absolute() && ca.ends_with("corp-ca.pem"), "{ca:?}");
    }

    #[test]
    fn openai_stays_reachable_and_an_explicit_url_beats_the_default() {
        assert!(resolve_with(CONFIG, &["-e", "openai"])
            .unwrap()
            .is_builtin());
        let url = ["--base-url", "http://llm.corp/v1"];
        assert_eq!(
            resolve_with(CONFIG, &url).unwrap().base_url,
            "http://llm.corp/v1"
        );
        assert!(resolve_with("", &[]).unwrap().is_builtin());
    }

    #[test]
    fn configured_endpoints_never_fall_back_to_the_openai_key() {
        let azure = resolve_with(CONFIG, &["-e", "azure"]).unwrap();
        assert_eq!(azure.key().unwrap().env_var(), "HARNESS_TEST_AZURE");
        let err = azure.require_key().unwrap_err().to_string();
        assert!(err.contains("HARNESS_TEST_AZURE"), "{err}");
        assert!(harness_sandbox::is_sensitive_env_var("HARNESS_TEST_AZURE"));
    }

    #[test]
    fn mistakes_are_explained() {
        assert!(error(CONFIG, &["-e", "nope"]).contains("available: openai, azure, local"));
        assert!(error(CONFIG, &["-e", "local", "--api-key", "k"]).contains("--api-key"));
        assert!(error(CONFIG, &["-e", "local", "--base-url", "http://x"]).contains("--base-url"));
        let one = |body: &str| {
            error(
                &format!("[endpoints.a]\nmodel = \"m\"\n{body}"),
                &["-e", "a"],
            )
        };
        assert!(one("base_url = \"ftp://x\"").contains("https://"));
        assert!(one("base_url = \"https://u:p@x\"").contains("credentials"));
        assert!(one("base_url = \"https://x\"\napi_key = \"sk\"").contains("api_key"));
        assert!(
            one("base_url = \"https://x\"\nclient_cert_file = \"c\"").contains("client_key_file")
        );
        let openai = "[endpoints.openai]\nbase_url = \"https://x\"";
        assert!(error(openai, &[]).contains("built in"));
    }

    #[test]
    fn plain_http_with_credentials_is_flagged() {
        let clear = |url: &str, auth: &str| {
            let config = format!("[endpoints.a]\nmodel = \"m\"\nbase_url = \"{url}\"\n{auth}");
            resolve_with(&config, &["-e", "a"])
                .unwrap()
                .sends_credentials_in_clear()
        };
        let key = "auth = { type = \"bearer_env\", env = \"HARNESS_TEST_K\" }";
        assert!(clear("http://gpu.corp/v1", key));
        assert!(!clear("http://gpu.corp/v1", ""));
        assert!(!clear("http://localhost:8000/v1", key));
        assert!(!clear("https://gpu.corp/v1", key));
    }

    #[test]
    fn the_example_file_is_valid() {
        let example = include_str!("../../../harness.example.toml");
        let config: ConfigFile = toml::from_str(example).unwrap();
        for name in config.endpoints.keys() {
            resolve_with(example, &["-e", name, "-m", "m"]).unwrap();
        }
        assert!(!config.endpoints.is_empty() && !config.mcp_servers.is_empty());
    }
}
