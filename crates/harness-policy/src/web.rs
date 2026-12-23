//! Outbound network policy: which web destinations the agent may reach, and how
//! much network access sandboxed `bash` commands get.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use harness_proto::PolicyDecision;
use serde::{Deserialize, Serialize};
use url::{Host, Url};

/// Documentation and package hosts that need no approval.
///
/// Entries also match subdomains, so only hosts whose operator controls every subdomain
/// belong here. Shared hosting (`github.io`, `readthedocs.io`, `vercel.app`) must stay out:
/// site owners there can read request logs, which would make them an exfiltration channel.
const DEFAULT_ALLOWED_DOMAINS: &[&str] = &[
    "docs.rs",
    "crates.io",
    "doc.rust-lang.org",
    "blog.rust-lang.org",
    "docs.python.org",
    "peps.python.org",
    "pypi.org",
    "go.dev",
    "nodejs.org",
    "npmjs.com",
    "registry.npmjs.org",
    "developer.mozilla.org",
    "typescriptlang.org",
    "react.dev",
    "kubernetes.io",
    "docs.docker.com",
    "docs.github.com",
    "github.com",
    "raw.githubusercontent.com",
    "docs.aws.amazon.com",
    "cloud.google.com",
    "learn.microsoft.com",
    "developer.hashicorp.com",
    "postgresql.org",
    "sqlite.org",
    "developers.openai.com",
    "platform.openai.com",
    "modelcontextprotocol.io",
    "rfc-editor.org",
    "stackoverflow.com",
];

/// What happens when a request is neither trusted nor blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkAccess {
    /// Run without asking.
    Allow,
    /// Pause for human approval.
    #[default]
    Ask,
    /// Refuse.
    Deny,
}

impl NetworkAccess {
    pub fn decide(self, reason: impl Into<String>) -> PolicyDecision {
        let reason = reason.into();
        match self {
            Self::Allow => PolicyDecision::Allow,
            Self::Ask => PolicyDecision::RequireApproval { reason },
            Self::Deny => PolicyDecision::Deny { reason },
        }
    }
}

/// A validated host pattern: a domain (also matching its subdomains) or an IP address.
#[derive(Debug, Clone, PartialEq, Eq)]
struct HostPattern {
    host: Host<String>,
    port: Option<u16>,
}

impl HostPattern {
    fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.trim().trim_start_matches("*.");
        let invalid = || format!("`{raw}` is not a valid domain; use a form like `docs.rs`");
        if raw.is_empty() || raw.contains(['/', '?', '#', '@', '*', ' ']) {
            return Err(invalid());
        }
        // `Url` normalizes case, IDNs, and odd IP spellings the same way it will for requests.
        let url = Url::parse(&format!("http://{raw}/")).map_err(|_| invalid())?;
        let has_port = raw.rsplit_once(':').is_some_and(|(head, port)| {
            !head.contains(':') || head.ends_with(']') && !port.is_empty()
        });
        Ok(Self {
            host: strip_root_dot(url.host().ok_or_else(invalid)?.to_owned()),
            port: has_port.then(|| url.port_or_known_default()).flatten(),
        })
    }

    fn matches(&self, host: &Host<String>) -> bool {
        match (&self.host, host) {
            (Host::Domain(want), Host::Domain(got)) => {
                got == want
                    || got
                        .strip_suffix(want.as_str())
                        .is_some_and(|head| head.ends_with('.'))
            }
            (want, got) => want == got,
        }
    }
}

fn strip_root_dot(host: Host<String>) -> Host<String> {
    match host {
        Host::Domain(d) => Host::Domain(d.trim_end_matches('.').to_string()),
        ip => ip,
    }
}

/// Destination rules shared by the policy engine and the web tools themselves, so a
/// redirect or a custom `PolicyEngine` cannot reach something these rules forbid.
#[derive(Debug, Clone)]
pub struct WebPolicy {
    allowed: Vec<HostPattern>,
    blocked: Vec<HostPattern>,
    private: Vec<HostPattern>,
    unlisted: NetworkAccess,
}

impl Default for WebPolicy {
    fn default() -> Self {
        Self::new(&[], &[], &[], NetworkAccess::Ask).expect("built-in domains are valid")
    }
}

impl WebPolicy {
    /// `allowed` extends the built-in documentation hosts. `private` names internal hosts that
    /// may resolve to non-public addresses; everything else is limited to the public internet.
    pub fn new(
        allowed: &[String],
        blocked: &[String],
        private: &[String],
        unlisted: NetworkAccess,
    ) -> Result<Self, String> {
        fn parse(list: &[String]) -> Result<Vec<HostPattern>, String> {
            list.iter()
                .filter(|s| !s.trim().is_empty())
                .map(|s| HostPattern::parse(s))
                .collect()
        }
        let mut all_allowed = DEFAULT_ALLOWED_DOMAINS
            .iter()
            .map(|s| HostPattern::parse(s))
            .collect::<Result<Vec<_>, _>>()?;
        all_allowed.extend(parse(allowed)?);
        Ok(Self {
            allowed: all_allowed,
            blocked: parse(blocked)?,
            private: parse(private)?,
            unlisted,
        })
    }

    /// Decides whether `web_fetch` may request `url`. Blocks beat every other rule.
    pub fn check_url(&self, url: &Url) -> PolicyDecision {
        let deny = |reason: String| PolicyDecision::Deny { reason };
        if !matches!(url.scheme(), "http" | "https") {
            return deny(format!("`{}:` URLs are not allowed", url.scheme()));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return deny("URLs containing credentials are not allowed".into());
        }
        let Some(host) = url.host().map(|h| strip_root_dot(h.to_owned())) else {
            return deny("URL has no host".into());
        };
        if self.blocked.iter().any(|p| p.matches(&host)) {
            return deny(format!("`{host}` is on the blocked domain list"));
        }
        // Internal hosts are an explicit operator choice, so plain HTTP and custom ports are fine.
        if self.is_private_host(url) {
            return PolicyDecision::Allow;
        }
        if url.scheme() != "https" || url.port().is_some() {
            return deny("only https:// URLs on the default port are allowed".into());
        }
        if !matches!(host, Host::Domain(_)) {
            return deny("URLs must use a domain name, not an IP address".into());
        }
        if self.allowed.iter().any(|p| p.matches(&host)) {
            return PolicyDecision::Allow;
        }
        self.unlisted
            .decide(format!("`{host}` is not on the trusted domain list"))
    }

    /// Whether the operator listed this URL's host and port as an internal destination.
    pub fn is_private_host(&self, url: &Url) -> bool {
        let (Some(host), Some(port)) = (url.host(), url.port_or_known_default()) else {
            return false;
        };
        let host = strip_root_dot(host.to_owned());
        self.private.iter().any(|p| {
            p.matches(&host)
                && match p.port {
                    Some(want) => want == port,
                    None => matches!(port, 80 | 443),
                }
        })
    }

    /// Blocked domains in the form search backends accept.
    pub fn blocked_domains(&self) -> Vec<String> {
        self.blocked
            .iter()
            .filter_map(|p| match &p.host {
                Host::Domain(d) => Some(d.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn is_blocked(&self, url: &Url) -> bool {
        url.host()
            .map(|h| strip_root_dot(h.to_owned()))
            .is_some_and(|h| self.blocked.iter().any(|p| p.matches(&h)))
    }
}

/// Whether an address may be contacted. `private_ok` admits internal networks for hosts the
/// operator listed, but cloud metadata and other special-purpose addresses are never reachable.
pub fn ip_allowed(ip: IpAddr, private_ok: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => v4_allowed(v4, private_ok),
        IpAddr::V6(v6) => v6_allowed(v6, private_ok),
    }
}

fn v4_allowed(ip: Ipv4Addr, private_ok: bool) -> bool {
    // Metadata endpoints outside link-local space: Alibaba Cloud and Azure's host agent.
    if matches!(ip.octets(), [100, 100, 100, 200] | [168, 63, 129, 16]) {
        return false;
    }
    match ip.octets() {
        [10, ..] | [127, ..] | [192, 168, ..] => private_ok,
        [172, b, ..] if b & 0xf0 == 16 => private_ok,
        [100, b, ..] if b & 0xc0 == 64 => private_ok,
        // "This network", link-local, protocol assignments, documentation, benchmarking,
        // 6to4 relay anycast, multicast, and reserved space.
        [0, ..] | [169, 254, ..] | [192, 0, 0, _] | [192, 0, 2, _] | [192, 88, 99, _] => false,
        [198, 18 | 19, ..] | [198, 51, 100, _] | [203, 0, 113, _] => false,
        [first, ..] => first < 224,
    }
}

fn v6_allowed(ip: Ipv6Addr, private_ok: bool) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return v4_allowed(v4, private_ok);
    }
    let s = ip.segments();
    // NAT64 embeds the real IPv4 destination in the low 32 bits.
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let [a, b] = s[6].to_be_bytes();
        let [c, d] = s[7].to_be_bytes();
        return v4_allowed(Ipv4Addr::new(a, b, c, d), private_ok);
    }
    if ip == Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254) {
        return false; // AWS metadata over IPv6
    }
    if ip.is_loopback() || s[0] & 0xfe00 == 0xfc00 {
        return private_ok;
    }
    // Only global unicast, minus Teredo and friends, documentation, and 6to4.
    let special = (s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
        || s[0] == 0x2002
        || (s[0] == 0x3fff && s[1] < 0x1000);
    s[0] & 0xe000 == 0x2000 && !special
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn check(policy: &WebPolicy, url: &str) -> PolicyDecision {
        policy.check_url(&Url::parse(url).unwrap())
    }

    fn denied(policy: &WebPolicy, url: &str) -> bool {
        matches!(check(policy, url), PolicyDecision::Deny { .. })
    }

    #[test]
    fn trusted_hosts_pass_and_unknown_hosts_ask() {
        let p = WebPolicy::default();
        assert_eq!(check(&p, "https://docs.rs/tokio"), PolicyDecision::Allow);
        assert_eq!(check(&p, "https://DOCS.RS./tokio"), PolicyDecision::Allow);
        assert_eq!(
            check(&p, "https://gist.github.com/x"),
            PolicyDecision::Allow
        );
        for url in [
            "https://example.com/",
            "https://evildocs.rs/",
            "https://docs.rs.evil.com/",
            "https://attacker.github.io/",
        ] {
            assert!(
                matches!(check(&p, url), PolicyDecision::RequireApproval { .. }),
                "{url}"
            );
        }
    }

    #[test]
    fn unsafe_urls_are_denied_outright() {
        let p = WebPolicy::default();
        for url in [
            "http://docs.rs/",
            "https://docs.rs:8443/",
            "https://user:pw@docs.rs/",
            "file:///etc/passwd",
            "https://127.0.0.1/",
            "https://2130706433/",
            "https://0x7f.1/",
            "https://[::1]/",
            "https://169.254.169.254/latest/meta-data",
        ] {
            assert!(denied(&p, url), "{url}");
        }
    }

    #[test]
    fn blocks_win_and_private_hosts_are_port_scoped() {
        let p = WebPolicy::new(
            &strings(&["corp.example"]),
            &strings(&["gist.github.com", "bad.corp.example"]),
            &strings(&["wiki.internal", "localhost:3000", "10.0.0.5:8080"]),
            NetworkAccess::Deny,
        )
        .unwrap();
        assert_eq!(check(&p, "https://a.corp.example/"), PolicyDecision::Allow);
        assert!(denied(&p, "https://bad.corp.example/"));
        assert!(denied(&p, "https://gist.github.com/"));
        assert!(denied(&p, "https://example.com/"));
        assert_eq!(check(&p, "http://wiki.internal/"), PolicyDecision::Allow);
        assert_eq!(check(&p, "http://localhost:3000/"), PolicyDecision::Allow);
        assert_eq!(check(&p, "http://10.0.0.5:8080/"), PolicyDecision::Allow);
        // The harness daemon itself listens on localhost, so other ports must stay closed.
        assert!(denied(&p, "http://localhost:4800/"));
        assert!(denied(&p, "http://wiki.internal:9200/"));
        assert!(denied(&p, "http://10.0.0.5/"));
    }

    #[test]
    fn rejects_malformed_patterns() {
        for bad in ["https://docs.rs", "docs.rs/tokio", "*", "a b", "x@y"] {
            assert!(HostPattern::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(HostPattern::parse("[::1]:3000").unwrap().port, Some(3000));
        assert_eq!(HostPattern::parse("[::1]").unwrap().port, None);
        assert_eq!(HostPattern::parse("wiki:80").unwrap().port, Some(80));
    }

    #[test]
    fn only_public_addresses_are_reachable_by_default() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        for public in [
            "1.1.1.1",
            "151.101.1.1",
            "2606:4700::1111",
            "64:ff9b::101:101",
        ] {
            assert!(ip_allowed(ip(public), false), "{public}");
        }
        for internal in [
            "10.1.2.3",
            "127.0.0.1",
            "172.31.0.1",
            "192.168.1.1",
            "100.64.0.1",
            "::1",
            "fd12::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
        ] {
            assert!(!ip_allowed(ip(internal), false), "{internal}");
            assert!(ip_allowed(ip(internal), true), "{internal}");
        }
        for never in [
            "169.254.169.254",
            "::ffff:169.254.169.254",
            "64:ff9b::a9fe:a9fe",
            "fd00:ec2::254",
            "100.100.100.200",
            "168.63.129.16",
            "0.0.0.0",
            "::",
            "fe80::1",
            "224.0.0.1",
            "255.255.255.255",
            "2002:a00:1::",
            "2001::1",
            "ff02::1",
        ] {
            assert!(!ip_allowed(ip(never), true), "{never}");
        }
    }
}
