//! Parses and validates `proxy`, and the one place credentials are removed.
//!
//! The service validates proxies itself: wreq ignores a scheme it does not recognize and
//! connects directly, so `Proxy::all("ftp://host:1")` succeeds and then bypasses the proxy.
//! Since a clearance is bound to the IP address it was obtained from, a silently dropped proxy
//! makes the returned cookie useless. The port is required for every scheme because wreq
//! defaults only SOCKS to 1080, which would leave the serial key ambiguous.

use std::fmt;
use std::sync::LazyLock;

use regex::Regex;
use url::Url;

/// The sentinel for a direct connection, compared character for character.
pub(crate) const DIRECT: &str = "direct";

/// A proxy from a request, validated, with its credentials kept apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proxy {
    /// The proxy as given, to hand to the solver unchanged. Carries credentials: never log it.
    raw: String,
    /// `scheme://host:port` in lowercase, or `direct`. Requests with the same key run one at a
    /// time: they share an exit address.
    key: String,
}

/// Why a proxy was refused. The reasons never echo the proxy, which may carry credentials.
#[derive(Debug, PartialEq, Eq)]
pub enum InvalidProxy {
    /// Not `direct`, and not `scheme://[user:pass@]host:port`.
    Malformed,
    /// The scheme is not one of `http`, `https`, `socks5`, `socks5h`.
    Scheme,
    /// Every scheme requires a port.
    Port,
    /// No path, query, or fragment.
    Extra,
}

impl fmt::Display for InvalidProxy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed => {
                formatter.write_str("expected `direct` or `scheme://[user:pass@]host:port`")
            }
            Self::Scheme => {
                formatter.write_str("the scheme must be http, https, socks5, or socks5h")
            }
            Self::Port => formatter.write_str("the proxy needs a port"),
            Self::Extra => formatter.write_str("the proxy takes no path, query, or fragment"),
        }
    }
}

/// Whether `raw` is the direct-connection sentinel. Case and whitespace are significant.
#[must_use]
pub(crate) fn is_direct(raw: &str) -> bool {
    raw == DIRECT
}

impl Proxy {
    /// Validates a nonempty proxy. Absence, `null`, and the empty string are `proxy_required`
    /// and are checked before this.
    ///
    /// # Errors
    ///
    /// Returns the reason for refusal, which never carries the proxy.
    pub fn parse(raw: &str) -> Result<Self, InvalidProxy> {
        if is_direct(raw) {
            return Ok(Self {
                raw: raw.to_owned(),
                key: DIRECT.to_owned(),
            });
        }
        let url = Url::parse(raw).map_err(|_| InvalidProxy::Malformed)?;
        if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h") {
            return Err(InvalidProxy::Scheme);
        }
        let host = url.host_str().ok_or(InvalidProxy::Malformed)?;
        // `Url` drops a port that equals the scheme's default, so read the authority's port
        // from the text: an explicit `:443` is a port, a bare host is not.
        let port = match url.port() {
            Some(port) => Some(port),
            None if authority_names_a_port(raw) => url.port_or_known_default(),
            None => None,
        }
        .ok_or(InvalidProxy::Port)?;
        if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
            return Err(InvalidProxy::Extra);
        }
        let key = format!("{}://{host}:{port}", url.scheme()).to_lowercase();
        Ok(Self {
            raw: raw.to_owned(),
            key,
        })
    }

    /// The proxy to hand to the solver, exactly as the caller wrote it.
    #[must_use]
    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// The serial key: the proxy without credentials, lowercased. Also the `proxy_host` to
    /// report.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }
}

/// Whether the authority of `raw` ends in `:<digits>` or `]:<digits>`, outside any credentials.
fn authority_names_a_port(raw: &str) -> bool {
    let after_scheme = raw.split_once("://").map_or(raw, |(_, rest)| rest);
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    match host_port.rsplit_once(':') {
        Some((host, port)) => {
            !host.is_empty() && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
        }
        None => false,
    }
}

/// Removes credentials from a proxy address, keeping `scheme://host:port`: everything between
/// `://` and the last `@` before a `/` goes. The direct sentinel passes through. Meant for
/// strings that failed validation, so the key of a validated proxy never needs it.
#[must_use]
pub(crate) fn redact_proxy(proxy: &str) -> String {
    static CREDENTIALS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([a-zA-Z][a-zA-Z0-9+.-]*://)[^/]*@").expect("a static regex")
    });
    CREDENTIALS.replace(proxy, "$1").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(raw: &str) -> String {
        Proxy::parse(raw)
            .unwrap_or_else(|error| panic!("{raw}: {error}"))
            .key()
            .to_owned()
    }

    /// The four schemes, with and without credentials, case-insensitive in scheme and host.
    #[test]
    fn accepts_the_four_schemes_with_a_port() {
        for (raw, expected) in [
            (
                "http://proxy.example.com:8080",
                "http://proxy.example.com:8080",
            ),
            (
                "https://Proxy.Example.com:443",
                "https://proxy.example.com:443",
            ),
            ("socks5://10.0.0.1:1080", "socks5://10.0.0.1:1080"),
            (
                "socks5h://[2001:db8::1]:1080",
                "socks5h://[2001:db8::1]:1080",
            ),
            ("HTTP://h:1/", "http://h:1"),
            ("https://h:443", "https://h:443"),
            ("https://u:p@h:443", "https://h:443"),
            ("http://[::1]:80", "http://[::1]:80"),
            (
                "http://user:pass@proxy.example.com:8080",
                "http://proxy.example.com:8080",
            ),
            ("socks5://u%40x:p@h.example:1", "socks5://h.example:1"),
            // wreq reads the authority after the last `@`; the key follows it.
            ("http://u:p@ss@h:1", "http://h:1"),
        ] {
            assert_eq!(key(raw), expected, "{raw}");
        }
        // Same host and port with other credentials is one exit address, so one key.
        assert_eq!(key("http://a:b@h.example:1"), key("http://c:d@h.example:1"));
        assert_eq!(key("http://H.example:1"), key("http://h.example:1"));
        // The solver gets the string as written, credentials included.
        let raw = "http://user:pass@proxy.example.com:8080";
        assert_eq!(Proxy::parse(raw).unwrap().raw(), raw);
        // Direct is its own key.
        let direct = Proxy::parse("direct").unwrap();
        assert_eq!(direct.key(), "direct");
        assert_ne!(direct.key(), key("socks5://h:1"));
    }

    /// wreq ignores unknown schemes and connects directly, so each of these must be refused
    /// here, and never reach `Proxy::all`.
    #[test]
    fn refuses_schemes_wreq_would_ignore() {
        for raw in [
            "ftp://h:1",
            "ftp://user:secret@h:1",
            "ws://h:1",
            "wss://h:1",
            "socks4://h:1",
            "socks4a://h:1",
            "direct://",
        ] {
            assert_eq!(
                Proxy::parse(raw),
                Err(InvalidProxy::Scheme),
                "{raw} must be refused"
            );
        }
        // Neither a scheme nor the sentinel: not a proxy address at all. `DIRECT` and `none`
        // are not `direct`, which compares character for character.
        for raw in ["h:1", "//h:1", "DIRECT", "none"] {
            assert!(Proxy::parse(raw).is_err(), "{raw} must be refused");
        }
    }

    /// A missing port is refused for every scheme, since wreq would default only SOCKS.
    #[test]
    fn refuses_a_missing_port() {
        for raw in [
            "http://h",
            "https://h",
            "socks5://h",
            "socks5h://h",
            "http://u:p@h",
            "http://h:",
            "socks5://u:p@h",
        ] {
            assert_eq!(Proxy::parse(raw), Err(InvalidProxy::Port), "{raw}");
        }
    }

    #[test]
    fn refuses_paths_queries_fragments_and_malformed_input() {
        for raw in ["http://h:1/path", "http://h:1?x=1", "http://h:1#f"] {
            assert_eq!(Proxy::parse(raw), Err(InvalidProxy::Extra), "{raw}");
        }
        for raw in [
            "",
            "http://",
            "http://:1",
            "@h:1",
            "http://h:1@",
            "http://h:abc",
        ] {
            assert_eq!(Proxy::parse(raw), Err(InvalidProxy::Malformed), "{raw}");
        }
        // The reason never carries the proxy or its credentials.
        let error = Proxy::parse("ftp://user:secret@h:1").unwrap_err();
        assert!(!error.to_string().contains("secret"));
    }

    /// Credentials never survive redaction, for every scheme and awkward input. The last `@`
    /// before any `/` ends them, as wreq reads it.
    #[test]
    fn redaction_strips_credentials() {
        for (raw, redacted) in [
            (
                "http://user:pass@proxy.example.com:8080",
                "http://proxy.example.com:8080",
            ),
            ("https://u:p@h:1", "https://h:1"),
            ("socks5://u:p@h:1", "socks5://h:1"),
            ("socks5h://u@h:1", "socks5h://h:1"),
            ("http://u:p@ss@h:1", "http://h:1"),
            ("http://u:p@ss@h:1/x@y", "http://h:1/x@y"),
            (
                "http://proxy.example.com:8080",
                "http://proxy.example.com:8080",
            ),
            ("direct", "direct"),
            ("", ""),
            ("not a proxy", "not a proxy"),
            ("http://", "http://"),
        ] {
            assert_eq!(redact_proxy(raw), redacted, "{raw}");
        }
    }
}
