//! Browser access. A client with the daemon's token asks for a one-time link; opening it gives
//! the browser a cookie, so the token itself never reaches a page or its URL.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::http::{header, HeaderMap, Method};
use subtle::ConstantTimeEq;
use uuid::Uuid;

pub const LINK_TTL: Duration = Duration::from_secs(120);
const SESSION_TTL: Duration = Duration::from_secs(12 * 60 * 60);
/// Cookies are shared between ports, so each daemon on a machine needs a name of its own.
fn cookie_name(headers: &HeaderMap) -> String {
    let host = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok());
    let port = host
        .and_then(|host| host.rsplit_once(':'))
        .and_then(|(_, port)| port.parse::<u16>().ok());
    match port {
        Some(port) => format!("harness_session_{port}"),
        None => "harness_session".into(),
    }
}

/// Unused links and signed-in browsers. Kept in memory: a restart signs everyone out.
#[derive(Default)]
pub struct Logins {
    links: Secrets,
    sessions: Secrets,
}

impl Logins {
    /// A code that signs in one browser, once.
    pub fn new_link(&self) -> String {
        self.links.issue(LINK_TTL)
    }

    /// Spends `code` and returns the `Set-Cookie` value for the browser that brought it.
    pub fn redeem(&self, code: &str, headers: &HeaderMap) -> Option<String> {
        // Set by a TLS proxy. Lying about it can only make the cookie stricter.
        let https = headers
            .get("x-forwarded-proto")
            .is_some_and(|proto| proto == "https");
        self.links.take(code).then(|| {
            let name = cookie_name(headers);
            let max_age = SESSION_TTL.as_secs();
            let secure = if https { "; Secure" } else { "" };
            format!(
                "{name}={}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}{secure}",
                self.sessions.issue(SESSION_TTL)
            )
        })
    }

    /// Signs the browser out and returns the `Set-Cookie` value that clears its cookie.
    pub fn sign_out(&self, headers: &HeaderMap) -> String {
        for value in cookies(headers) {
            self.sessions.take(value);
        }
        let name = cookie_name(headers);
        format!("{name}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0")
    }

    /// Whether a signed-in browser sent this from one of the daemon's own pages.
    pub fn allows(&self, method: &Method, headers: &HeaderMap) -> bool {
        is_same_origin(method, headers)
            && cookies(headers).any(|value| self.sessions.contains(value))
    }
}

fn cookies(headers: &HeaderMap) -> impl Iterator<Item = &str> {
    let wanted = cookie_name(headers);
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter(move |(name, _)| *name == wanted)
        .map(|(_, value)| value)
}

/// `SameSite` is not enough: browsers ignore the port, so a page from any other server on
/// localhost counts as the same site and its requests carry the cookie.
fn is_same_origin(method: &Method, headers: &HeaderMap) -> bool {
    let get = |name| headers.get(name).and_then(|value| value.to_str().ok());
    if let Some(site) = get("sec-fetch-site") {
        return site == "same-origin";
    }
    // Browsers leave that header out on plain HTTP to anything but localhost.
    match get("origin") {
        Some(origin) => origin
            .split_once("://")
            .is_some_and(|(_, host)| Some(host) == get("host")),
        None => method == Method::GET,
    }
}

#[derive(Default)]
struct Secrets(Mutex<Vec<(String, Instant)>>);

impl Secrets {
    fn issue(&self, ttl: Duration) -> String {
        let secret = Uuid::new_v4().simple().to_string() + &Uuid::new_v4().simple().to_string();
        self.live().push((secret.clone(), Instant::now() + ttl));
        secret
    }

    fn contains(&self, secret: &str) -> bool {
        self.live().iter().any(|(known, _)| same(known, secret))
    }

    fn take(&self, secret: &str) -> bool {
        let mut live = self.live();
        let before = live.len();
        live.retain(|(known, _)| !same(known, secret));
        live.len() < before
    }

    fn live(&self) -> MutexGuard<'_, Vec<(String, Instant)>> {
        let mut secrets = self.0.lock().expect("login lock poisoned");
        let now = Instant::now();
        secrets.retain(|(_, expires)| *expires > now);
        secrets
    }
}

fn same(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_expire() {
        let secrets = Secrets::default();
        let expired = secrets.issue(Duration::ZERO);
        let live = secrets.issue(LINK_TTL);
        assert!(!secrets.contains(&expired) && !secrets.take(&expired));
        assert!(secrets.contains(&live) && secrets.take(&live));
        assert!(!secrets.contains(&live));
    }
}
