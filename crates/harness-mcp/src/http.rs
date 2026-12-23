//! Streamable HTTP with the same credentials that model endpoints use.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::BoxStream;
use harness_providers::AuthStrategy;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect::Policy;
use rmcp::model::ClientJsonRpcMessage;
use rmcp::transport::streamable_http_client::{
    SseError, StreamableHttpClient, StreamableHttpClientTransport,
    StreamableHttpClientTransportConfig, StreamableHttpError, StreamableHttpPostResponse,
    StreamableHttpResponseLimits,
};
use sse_stream::Sse;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REDIRECTS: usize = 5;

type Headers = HashMap<HeaderName, HeaderValue>;
type HttpResult<T> = Result<T, StreamableHttpError<reqwest::Error>>;

/// Headers sent with every request to a server.
#[derive(Clone, Default)]
pub struct FixedHeaders(HeaderMap);

impl FixedHeaders {
    /// The error names the header but never its value, which may be a secret.
    pub fn new(headers: impl IntoIterator<Item = (String, String)>) -> Result<Self, String> {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            let key = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| format!("invalid header name `{name}`"))?;
            let mut value = HeaderValue::from_str(&value)
                .map_err(|_| format!("invalid value for header `{name}`"))?;
            value.set_sensitive(true);
            map.insert(key, value);
        }
        Ok(Self(map))
    }
}

pub(crate) fn transport(
    url: &str,
    headers: &FixedHeaders,
    auth: Arc<dyn AuthStrategy>,
) -> Result<StreamableHttpClientTransport<Client>, String> {
    // The library the rest of the binary uses. Fails only if one is already installed.
    #[allow(deprecated)] // Newer rustls releases prefer aws-lc-rs, which adds a C build.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let http = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .redirect(same_origin())
        .build()
        .map_err(|err| format!("could not set up HTTP: {err}"))?;
    let client = Client {
        http,
        headers: headers.0.clone(),
        auth,
    };
    Ok(StreamableHttpClientTransport::with_client(
        client,
        StreamableHttpClientTransportConfig::with_uri(url),
    ))
}

/// Follows only redirects that keep the message and do not take the credentials elsewhere.
fn same_origin() -> Policy {
    Policy::custom(|attempt| {
        let first = attempt.previous().first();
        let same_origin = first.is_some_and(|url| url.origin() == attempt.url().origin());
        let keeps_message = matches!(attempt.status().as_u16(), 307 | 308);
        if same_origin && keeps_message && attempt.previous().len() <= MAX_REDIRECTS {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

/// Adds credentials to each request, because short-lived tokens change during a session.
#[derive(Clone)]
pub(crate) struct Client {
    http: reqwest::Client,
    headers: HeaderMap,
    auth: Arc<dyn AuthStrategy>,
}

impl Client {
    async fn add_headers(&self, mut headers: Headers) -> HttpResult<Headers> {
        let mut ours = self.headers.clone();
        self.auth
            .apply_headers(&mut ours)
            .await
            .map_err(|err| std::io::Error::other(err.to_string()))?;
        // The map holds one value for each name, so every name is present.
        headers.extend(ours.into_iter().filter_map(|(name, v)| Some((name?, v))));
        Ok(headers)
    }

    /// Sends a request, and once more if the server rejected a token that can be renewed.
    async fn send<T, F, Fut>(&self, headers: Headers, request: F) -> HttpResult<T>
    where
        F: Fn(Headers) -> Fut,
        Fut: Future<Output = HttpResult<T>>,
    {
        let result = request(self.add_headers(headers.clone()).await?).await;
        let result = match result {
            Err(err) if is_unauthorized(&err) && self.auth.invalidate().await => {
                request(self.add_headers(headers).await?).await
            }
            result => result,
        };
        // The URL can hold a key.
        result.map_err(|err| match err {
            StreamableHttpError::Client(err) => StreamableHttpError::Client(err.without_url()),
            err => err,
        })
    }
}

fn is_unauthorized(err: &StreamableHttpError<reqwest::Error>) -> bool {
    match err {
        StreamableHttpError::AuthRequired(_) => true,
        // How the SDK reports a 401 that has no `WWW-Authenticate` header.
        StreamableHttpError::UnexpectedServerResponse(text) => text.starts_with("HTTP 401"),
        _ => false,
    }
}

impl StreamableHttpClient for Client {
    type Error = reqwest::Error;

    async fn post_message(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_header: Option<String>,
        custom_headers: Headers,
    ) -> HttpResult<StreamableHttpPostResponse> {
        let limits = StreamableHttpResponseLimits::default();
        self.post_message_with_response_limits(
            uri,
            message,
            session_id,
            auth_header,
            custom_headers,
            limits,
        )
        .await
    }

    async fn post_message_with_response_limits(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_header: Option<String>,
        custom_headers: Headers,
        limits: StreamableHttpResponseLimits,
    ) -> HttpResult<StreamableHttpPostResponse> {
        self.send(custom_headers, |headers| {
            self.http.post_message_with_response_limits(
                uri.clone(),
                message.clone(),
                session_id.clone(),
                auth_header.clone(),
                headers,
                limits,
            )
        })
        .await
    }

    async fn delete_session(
        &self,
        uri: Arc<str>,
        session_id: Arc<str>,
        auth_header: Option<String>,
        custom_headers: Headers,
    ) -> HttpResult<()> {
        self.send(custom_headers, |headers| {
            self.http.delete_session(
                uri.clone(),
                session_id.clone(),
                auth_header.clone(),
                headers,
            )
        })
        .await
    }

    async fn get_stream(
        &self,
        uri: Arc<str>,
        session_id: Option<Arc<str>>,
        last_event_id: Option<String>,
        auth_header: Option<String>,
        custom_headers: Headers,
    ) -> HttpResult<BoxStream<'static, Result<Sse, SseError>>> {
        // The SDK's client applies the default size limit here.
        self.send(custom_headers, |headers| {
            self.http.get_stream(
                uri.clone(),
                session_id.clone(),
                last_event_id.clone(),
                auth_header.clone(),
                headers,
            )
        })
        .await
    }
}
