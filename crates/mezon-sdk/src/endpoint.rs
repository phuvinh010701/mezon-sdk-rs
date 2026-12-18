//! Endpoint normalisation (research Q9): servers may return scheme-less or scheme-prefixed hosts.
//!
//! Rules: an explicit scheme wins (no silent upgrade or downgrade); a missing scheme means TLS
//! iff `use_ssl`; the default port is 443 for TLS and 80 otherwise; insecure endpoints are
//! rejected unless `allow_insecure` is set.

use std::fmt;

use crate::error::{Error, Result};

/// A normalised host endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    secure: bool,
    host: String,
    port: u16,
}

impl Endpoint {
    /// Parse `host`, `host:port`, or `scheme://host[:port][/path]` (http, https, ws, wss, tcp, tls).
    ///
    /// # Errors
    /// [`Error::InvalidInput`] for empty/invalid hosts, unknown schemes, or insecure endpoints
    /// when `allow_insecure` is false.
    pub fn parse(input: &str, use_ssl: bool, allow_insecure: bool) -> Result<Self> {
        let input = input.trim();
        if input.is_empty() {
            return Err(Error::InvalidInput("empty endpoint".into()));
        }
        let (secure, rest) = match input.split_once("://") {
            Some((scheme, rest)) => {
                let secure = match scheme.to_ascii_lowercase().as_str() {
                    "https" | "wss" | "tls" => true,
                    "http" | "ws" | "tcp" => false,
                    other => {
                        return Err(Error::InvalidInput(format!("unsupported scheme {other:?}")));
                    }
                };
                (secure, rest)
            }
            None => (use_ssl, input),
        };
        if !secure && !allow_insecure {
            return Err(Error::InvalidInput(
                "insecure endpoint rejected (allow_insecure is off)".into(),
            ));
        }
        let url = url::Url::parse(&format!("https://{rest}"))
            .map_err(|e| Error::InvalidInput(format!("invalid endpoint: {e}")))?;
        let host = url
            .host_str()
            .map(|h| h.trim_start_matches('[').trim_end_matches(']'))
            .filter(|h| !h.is_empty())
            .ok_or_else(|| Error::InvalidInput("endpoint has no host".into()))?
            .to_owned();
        if url.username() != "" || url.password().is_some() {
            return Err(Error::InvalidInput(
                "credentials in endpoint are not allowed".into(),
            ));
        }
        // `https` is only a parsing aid: url drops the default 443, so default per our own scheme.
        let port = url.port().unwrap_or(if secure { 443 } else { 80 });
        Ok(Self { secure, host, port })
    }

    /// Whether TLS is used.
    #[must_use]
    pub fn is_secure(&self) -> bool {
        self.secure
    }

    /// Host name or IP literal.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// TCP port.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// `http(s)://host:port` base URL.
    #[must_use]
    pub fn http_base(&self) -> String {
        format!("{}://{self}", if self.secure { "https" } else { "http" })
    }

    /// `ws(s)://host:port` base URL (no path, no credentials).
    #[must_use]
    pub fn ws_base(&self) -> String {
        format!("{}://{self}", if self.secure { "wss" } else { "ws" })
    }
}

/// Formats as `host:port` (IPv6 literals are bracketed).
impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str, ssl: bool, insecure: bool) -> Result<Endpoint> {
        Endpoint::parse(s, ssl, insecure)
    }

    #[test]
    fn scheme_less_follows_use_ssl() {
        let e = p("gw.mezon.ai", true, false).unwrap();
        assert_eq!((e.is_secure(), e.port()), (true, 443));
        assert_eq!(e.ws_base(), "wss://gw.mezon.ai:443");
        let e = p("socket.test:7350", false, true).unwrap();
        assert_eq!((e.is_secure(), e.port()), (false, 7350));
    }

    #[test]
    fn explicit_scheme_wins_no_silent_upgrade() {
        assert!(p("ws://h", true, false).is_err());
        let e = p("ws://h", true, true).unwrap();
        assert!(!e.is_secure());
        assert_eq!(e.port(), 80);
        assert!(p("wss://h:8443/ws", false, false).unwrap().is_secure());
        assert_eq!(
            p("https://api.example.com", false, false)
                .unwrap()
                .http_base(),
            "https://api.example.com:443"
        );
    }

    #[test]
    fn rejects_bad_input() {
        for bad in [
            "",
            "  ",
            "ftp://x",
            "https://",
            "https://u:p@h",
            "http://[::1",
        ] {
            assert!(p(bad, true, true).is_err(), "{bad}");
        }
    }

    #[test]
    fn ipv6_display() {
        assert_eq!(
            p("https://[::1]:9000", true, false).unwrap().to_string(),
            "[::1]:9000"
        );
    }
}
