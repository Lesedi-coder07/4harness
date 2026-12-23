//! `web_fetch`: download one page and return it as paged Markdown.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use harness_policy::{ip_allowed, WebPolicy};
use harness_proto::{PolicyDecision, ToolCall, ToolDefinition, ToolSource};
use harness_tools::{RawToolOutput, ToolExecutionContext, ToolHandler};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{ACCEPT, CONTENT_ENCODING, CONTENT_TYPE, LOCATION};
use reqwest::{Client, Response};
use serde::Deserialize;
use serde_json::json;
use url::{Host, Url};

use crate::html::{self, Page};

const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const PAGE_CHARS: usize = 20_000;
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
const CACHE_TTL: Duration = Duration::from_secs(600);
const CACHE_ENTRIES: usize = 16;

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("blocked by web policy: {0}")]
    Blocked(String),

    /// The new host needs its own policy decision, so the model has to ask for it explicitly.
    #[error("the page redirects to a different site: {0}\nCall web_fetch with that URL if you want to follow it.")]
    CrossSiteRedirect(Url),

    #[error("too many redirects")]
    TooManyRedirects,

    #[error("server returned HTTP {0}")]
    Status(u16),

    #[error("cannot read content of type `{0}`; only text formats are supported")]
    Unsupported(String),

    #[error("timed out after {}s", FETCH_TIMEOUT.as_secs())]
    Timeout,

    #[error("request failed: {0}")]
    Request(String),
}

impl From<reqwest::Error> for FetchError {
    fn from(err: reqwest::Error) -> Self {
        // The useful part (DNS refusal, TLS failure) is at the bottom of the source chain.
        let mut cause: &dyn std::error::Error = &err;
        while let Some(next) = cause.source() {
            cause = next;
        }
        Self::Request(cause.to_string())
    }
}

/// Resolves names but refuses any answer containing an address the agent may not reach.
struct GuardedResolver {
    private_ok: bool,
}

impl Resolve for GuardedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let private_ok = self.private_ok;
        Box::pin(async move {
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            if let Some(bad) = addrs.iter().find(|a| !ip_allowed(a.ip(), private_ok)) {
                return Err(format!(
                    "`{}` resolves to the non-public address {}",
                    name.as_str(),
                    bad.ip()
                )
                .into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

fn client(private_ok: bool) -> reqwest::Result<Client> {
    Client::builder()
        .dns_resolver(Arc::new(GuardedResolver { private_ok }))
        // A proxy would resolve names itself and bypass the guard above.
        .no_proxy()
        // Redirects are followed by hand so that each hop is checked.
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .connect_timeout(Duration::from_secs(10))
        .user_agent(concat!("harness/", env!("CARGO_PKG_VERSION")))
        .build()
}

struct Document {
    url: Url,
    page: Page,
    truncated: bool,
}

pub struct WebFetchTool {
    policy: Arc<WebPolicy>,
    public: Client,
    internal: Client,
    cache: Mutex<HashMap<String, (Instant, Arc<Document>)>>,
}

impl WebFetchTool {
    pub fn new(policy: Arc<WebPolicy>) -> Result<Self, FetchError> {
        Ok(Self {
            policy,
            public: client(false)?,
            internal: client(true)?,
            cache: Mutex::default(),
        })
    }

    async fn load(&self, mut url: Url) -> Result<Arc<Document>, FetchError> {
        url.set_fragment(None);
        let key = url.to_string();
        {
            let mut cache = self.cache.lock().expect("web cache lock poisoned");
            cache.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
            if let Some((_, doc)) = cache.get(&key) {
                return Ok(doc.clone());
            }
        }
        let doc = tokio::time::timeout(FETCH_TIMEOUT, self.download(url))
            .await
            .map_err(|_| FetchError::Timeout)??;
        let doc = Arc::new(doc);
        let mut cache = self.cache.lock().expect("web cache lock poisoned");
        if cache.len() >= CACHE_ENTRIES {
            let oldest = cache.iter().min_by_key(|(_, (at, _))| *at);
            if let Some(oldest) = oldest.map(|(k, _)| k.clone()) {
                cache.remove(&oldest);
            }
        }
        cache.insert(key, (Instant::now(), doc.clone()));
        Ok(doc)
    }

    async fn download(&self, mut url: Url) -> Result<Document, FetchError> {
        for _ in 0..=MAX_REDIRECTS {
            let response = self.send(&url).await?;
            let status = response.status();
            if !status.is_redirection() {
                if !status.is_success() {
                    return Err(FetchError::Status(status.as_u16()));
                }
                return read_document(url, response).await;
            }
            let mut next = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| url.join(v).ok())
                .ok_or(FetchError::Status(status.as_u16()))?;
            next.set_fragment(None);
            if !same_site(&url, &next) {
                match self.policy.check_url(&next) {
                    PolicyDecision::Allow => {}
                    PolicyDecision::Deny { reason } => return Err(FetchError::Blocked(reason)),
                    PolicyDecision::RequireApproval { .. } => {
                        return Err(FetchError::CrossSiteRedirect(next))
                    }
                }
            }
            url = next;
        }
        Err(FetchError::TooManyRedirects)
    }

    /// Sends one request. Approval was settled by the engine; hard denials are re-checked here.
    async fn send(&self, url: &Url) -> Result<Response, FetchError> {
        if let PolicyDecision::Deny { reason } = self.policy.check_url(url) {
            return Err(FetchError::Blocked(reason));
        }
        let private_ok = self.policy.is_private_host(url);
        // IP literals never reach the resolver, so they are checked here.
        let literal = match url.host() {
            Some(Host::Ipv4(ip)) => Some(IpAddr::V4(ip)),
            Some(Host::Ipv6(ip)) => Some(IpAddr::V6(ip)),
            _ => None,
        };
        if let Some(ip) = literal.filter(|ip| !ip_allowed(*ip, private_ok)) {
            return Err(FetchError::Blocked(format!("{ip} is not reachable")));
        }
        let client = if private_ok {
            &self.internal
        } else {
            &self.public
        };
        Ok(client
            .get(url.clone())
            // Many documentation sites serve clean Markdown when asked.
            .header(
                ACCEPT,
                "text/markdown, text/html;q=0.9, text/plain;q=0.8, */*;q=0.5",
            )
            .send()
            .await?)
    }
}

/// Same scheme, port, and host, ignoring a `www.` prefix.
fn same_site(a: &Url, b: &Url) -> bool {
    fn bare(url: &Url) -> Option<&str> {
        url.host_str().map(|h| h.strip_prefix("www.").unwrap_or(h))
    }
    a.scheme() == b.scheme()
        && a.port_or_known_default() == b.port_or_known_default()
        && bare(a) == bare(b)
}

async fn read_document(url: Url, mut response: Response) -> Result<Document, FetchError> {
    let header = |name| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let encoding = header(CONTENT_ENCODING);
    if !matches!(encoding.as_str(), "" | "identity") {
        return Err(FetchError::Unsupported(encoding.chars().take(80).collect()));
    }
    let mime = header(CONTENT_TYPE);
    let mime = mime.split(';').next().unwrap_or("").trim().to_string();
    if !is_text(&mime) {
        return Err(FetchError::Unsupported(mime.chars().take(80).collect()));
    }

    let mut body = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = response.chunk().await? {
        let room = MAX_BODY_BYTES - body.len();
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if chunk.len() > room {
            truncated = true;
            break;
        }
    }
    if body.contains(&0) {
        return Err(FetchError::Unsupported("binary data".into()));
    }

    let is_html = matches!(mime.as_str(), "text/html" | "application/xhtml+xml");
    let base = url.clone();
    let page = tokio::task::spawn_blocking(move || {
        let text = String::from_utf8_lossy(&body);
        if is_html {
            html::to_markdown(&text, &base)
        } else {
            Page {
                title: String::new(),
                markdown: text.into_owned(),
            }
        }
    })
    .await
    .map_err(|e| FetchError::Request(e.to_string()))?;
    Ok(Document {
        url,
        page,
        truncated,
    })
}

fn is_text(mime: &str) -> bool {
    mime.is_empty()
        || mime.starts_with("text/")
        || mime.ends_with("+json")
        || mime.ends_with("+xml") && !mime.starts_with("image/")
        || matches!(
            mime,
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/yaml"
                | "application/x-yaml"
                | "application/toml"
        )
}

/// Renders one page of the document, breaking at a line end where possible.
fn render(doc: &Document, offset: usize) -> Result<String, String> {
    let text = &doc.page.markdown;
    let total = text.chars().count();
    if offset > 0 && offset >= total {
        return Err(format!(
            "offset {offset} is past the end ({total} characters)"
        ));
    }
    let start = char_to_byte(text, offset);
    let hard_end = start + char_to_byte(&text[start..], PAGE_CHARS);
    let end = if hard_end < text.len() {
        text[start..hard_end]
            .rfind('\n')
            .map_or(hard_end, |i| start + i + 1)
    } else {
        hard_end
    };
    let slice = &text[start..end];
    let next = offset + slice.chars().count();

    let mut out = format!("URL: {}\n", doc.url);
    if next < total {
        out.push_str(&format!(
            "Characters {offset}-{next} of {total}. Continue with offset={next}.\n"
        ));
    }
    if doc.truncated {
        out.push_str("The page exceeded the download limit, so its end is missing.\n");
    }
    if text.trim().is_empty() {
        out.push_str("The page has no readable text; it probably needs JavaScript. Look for an API, raw file, or another source.\n");
    }
    let body = if offset == 0 && !doc.page.title.is_empty() {
        format!("Page title: {}\n\n{slice}", doc.page.title)
    } else {
        slice.to_string()
    };
    out.push_str(&crate::untrusted(&body));
    Ok(out)
}

fn char_to_byte(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(i, _)| i)
}

#[derive(Deserialize)]
struct FetchArgs {
    url: Url,
    #[serde(default)]
    offset: usize,
}

#[async_trait]
impl ToolHandler for WebFetchTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "web_fetch".into(),
            description: "Fetch one public web page over HTTPS and return it as Markdown. Use it for current documentation, changelogs, and issues, and prefer official sources matching the version this project uses. Never put secrets or private code in a URL. Unfamiliar domains may need approval.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Absolute https:// URL." },
                    "offset": { "type": "integer", "description": "Character offset to continue a long page from, as given by the previous result." }
                },
                "required": ["url"],
                "additionalProperties": false
            }),
            source: ToolSource::NativeRust,
        }
    }

    async fn execute(&self, call: &ToolCall, _ctx: &ToolExecutionContext) -> RawToolOutput {
        let args: FetchArgs = match serde_json::from_str(&call.arguments) {
            Ok(args) => args,
            Err(e) => return RawToolOutput::err(format!("invalid arguments for web_fetch: {e}")),
        };
        match self.load(args.url).await {
            Ok(doc) => match render(&doc, args.offset) {
                Ok(text) => RawToolOutput::ok(text),
                Err(e) => RawToolOutput::err(e),
            },
            Err(e) => RawToolOutput::err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};
    use axum::response::Html;
    use axum::routing::get;
    use axum::Router;
    use harness_policy::NetworkAccess;

    use super::*;

    async fn serve() -> u16 {
        let redirect = |to: &'static str| {
            get(move || async move { (StatusCode::FOUND, [(header::LOCATION, to)]) })
        };
        let app = Router::new()
            .route("/", get(|| async { Html("<title>T</title><h1>Hi</h1>") }))
            .route("/moved", redirect("/"))
            .route("/loop", redirect("/loop"))
            .route("/unknown", redirect("https://unknown.example/x"))
            .route("/metadata", redirect("http://169.254.169.254/latest/"))
            .route("/port", redirect("http://127.0.0.1:1/"))
            .route("/file", redirect("file:///etc/passwd"))
            .route("/huge", get(|| async { "x\n".repeat(MAX_BODY_BYTES) }))
            .route(
                "/image",
                get(|| async { ([(header::CONTENT_TYPE, "image/png")], "png") }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        port
    }

    fn tool(private: &[String]) -> WebFetchTool {
        let policy = WebPolicy::new(&[], &[], private, NetworkAccess::Ask).unwrap();
        WebFetchTool::new(Arc::new(policy)).unwrap()
    }

    async fn load(tool: &WebFetchTool, url: &str) -> Result<Arc<Document>, FetchError> {
        tool.load(Url::parse(url).unwrap()).await
    }

    #[tokio::test]
    async fn fetches_listed_internal_hosts_and_checks_every_redirect() {
        let port = serve().await;
        let tool = tool(&[format!("127.0.0.1:{port}")]);
        let at = |path: &str| format!("http://127.0.0.1:{port}{path}");

        let doc = load(&tool, &at("/moved#frag")).await.unwrap();
        assert_eq!(doc.url.as_str(), at("/"));
        assert_eq!(doc.page.markdown, "# Hi");

        assert!(matches!(
            load(&tool, &at("/loop")).await,
            Err(FetchError::TooManyRedirects)
        ));
        assert!(matches!(
            load(&tool, &at("/unknown")).await,
            Err(FetchError::CrossSiteRedirect(u)) if u.as_str() == "https://unknown.example/x"
        ));
        for path in ["/metadata", "/port", "/file"] {
            assert!(
                matches!(load(&tool, &at(path)).await, Err(FetchError::Blocked(_))),
                "{path}"
            );
        }
        assert!(matches!(
            load(&tool, &at("/image")).await,
            Err(FetchError::Unsupported(_))
        ));
        assert!(matches!(
            load(&tool, &at("/missing")).await,
            Err(FetchError::Status(404))
        ));
        let huge = load(&tool, &at("/huge")).await.unwrap();
        assert!(huge.truncated);
        assert_eq!(huge.page.markdown.len(), MAX_BODY_BYTES);
    }

    #[tokio::test]
    async fn listing_a_metadata_address_does_not_unlock_it() {
        let tool = tool(&["169.254.169.254".into()]);
        let result = load(&tool, "http://169.254.169.254/latest/meta-data").await;
        assert!(matches!(result, Err(FetchError::Blocked(_))));
    }

    #[tokio::test]
    async fn names_resolving_to_private_addresses_are_refused() {
        // An unlisted name passes the URL check once approved; DNS is the last line of defense.
        let err = tool(&[])
            .public
            .get("https://localhost/")
            .send()
            .await
            .map_err(FetchError::from)
            .unwrap_err();
        assert!(err.to_string().contains("non-public address"), "{err}");
    }

    #[test]
    fn long_pages_are_split_without_losing_text() {
        let markdown: String = (0..5_000).map(|i| format!("línea {i}\n")).collect();
        let doc = Document {
            url: Url::parse("https://docs.rs/x").unwrap(),
            page: Page {
                title: "T".into(),
                markdown: markdown.clone(),
            },
            truncated: false,
        };
        let total = markdown.chars().count();
        let mut offset = 0;
        let mut pages = 0;
        loop {
            let out = render(&doc, offset).unwrap();
            pages += 1;
            let Some((_, rest)) = out.split_once("offset=") else {
                assert!(out.contains("línea 4999\n"));
                break;
            };
            let next: usize = rest.split('.').next().unwrap().parse().unwrap();
            assert!(next > offset);
            offset = next;
        }
        assert_eq!(pages, total.div_ceil(PAGE_CHARS));
        assert!(render(&doc, total).is_err());
    }
}
