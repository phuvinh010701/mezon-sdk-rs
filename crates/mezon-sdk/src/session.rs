//! Session state returned by authentication. Secrets are wrapped and never printed (ADR-0011).

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use mezon_protocol::api;
use secrecy::SecretString;

use crate::error::{Error, Result};
use crate::id::UserId;
use crate::jwt;

/// An authenticated session.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Session {
    token: SecretString,
    refresh_token: SecretString,
    id_token: SecretString,
    /// Gateway session id (proto field 9); preferred over the token for `/v2/healthy/endpoint`.
    gateway_sid: SecretString,
    /// The authenticated user (bot) id.
    pub user_id: UserId,
    /// REST base returned by the server (scheme included).
    pub api_url: String,
    /// WebSocket endpoint as returned (may be scheme-less).
    pub ws_url: String,
    /// Abridged-TCP endpoint as returned, when the server offers one.
    pub tcp_url: Option<String>,
    /// Access-token expiry (Unix seconds) read from the JWT.
    pub expires_at: Option<i64>,
    /// Refresh-token expiry (Unix seconds) read from the JWT.
    pub refresh_expires_at: Option<i64>,
    /// Session variables carried in the JWT.
    pub vars: HashMap<String, String>,
}

/// Endpoints returned by `GET /v2/healthy/endpoint` (every field optional).
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Deserialize)]
pub(crate) struct EndpointUpdate {
    #[serde(default)]
    pub api_url: Option<String>,
    #[serde(default)]
    pub ws_url: Option<String>,
    #[serde(default)]
    pub tcp_url: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

impl EndpointUpdate {
    /// Whether applying it to `s` changes the realtime endpoint or the api base.
    pub(crate) fn changes(&self, s: &Session) -> bool {
        let differs = |new: &Option<String>, old: Option<&str>| {
            new.as_deref()
                .map(str::trim)
                .is_some_and(|n| !n.is_empty() && Some(n) != old.map(str::trim))
        };
        differs(&self.api_url, Some(&s.api_url))
            || differs(&self.ws_url, Some(&s.ws_url))
            || differs(&self.tcp_url, s.tcp_url.as_deref())
    }
}

fn non_empty(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

pub(crate) fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

impl Session {
    /// Build from the protobuf `Session` message, reading expiry from the JWTs.
    pub(crate) fn from_proto(p: api::Session) -> Result<Self> {
        if p.token.is_empty() {
            return Err(Error::Auth("server returned an empty token".into()));
        }
        let claims = jwt::decode_claims(&p.token)?;
        let refresh_exp = non_empty(p.refresh_token.clone())
            .and_then(|t| jwt::decode_claims(&t).ok())
            .and_then(|c| c.exp);
        let user_id = if p.user_id != 0 {
            p.user_id
        } else {
            claims.uid.unwrap_or(0)
        };
        Ok(Self {
            token: p.token.into(),
            refresh_token: p.refresh_token.into(),
            id_token: p.id_token.into(),
            gateway_sid: p.session_id.into(),
            user_id: UserId(user_id),
            api_url: p.api_url,
            ws_url: p.ws_url,
            tcp_url: non_empty(p.tcp_url),
            expires_at: claims.exp,
            refresh_expires_at: refresh_exp,
            vars: claims.vrs,
        })
    }

    /// The bearer token. Treat as a secret.
    #[must_use]
    pub fn token(&self) -> &SecretString {
        &self.token
    }

    /// The refresh token. Treat as a secret.
    #[must_use]
    pub fn refresh_token(&self) -> &SecretString {
        &self.refresh_token
    }

    /// The zkLogin id token. Treat as a secret.
    #[must_use]
    pub fn id_token(&self) -> &SecretString {
        &self.id_token
    }

    /// The gateway session id, when the server sent one. Treat as a secret.
    #[must_use]
    pub fn session_id(&self) -> Option<&SecretString> {
        use secrecy::ExposeSecret as _;
        (!self.gateway_sid.expose_secret().trim().is_empty()).then_some(&self.gateway_sid)
    }

    /// The credential for `/v2/healthy/endpoint`: the session id, else the access token (TS order).
    pub(crate) fn gateway_credential(&self) -> &SecretString {
        self.session_id().unwrap_or(&self.token)
    }

    /// A copy with the endpoints a healthy-endpoint answer carried; empty values keep the old ones.
    pub(crate) fn with_endpoints(&self, update: &EndpointUpdate) -> Self {
        let pick = |new: &Option<String>| {
            new.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let mut s = self.clone();
        if let Some(v) = pick(&update.api_url) {
            s.api_url = v;
        }
        if let Some(v) = pick(&update.ws_url) {
            s.ws_url = v;
        }
        if let Some(v) = pick(&update.tcp_url) {
            s.tcp_url = Some(v);
        }
        if let Some(v) = pick(&update.session_id) {
            s.gateway_sid = v.into();
        }
        s
    }

    /// True when the access token expires within `buffer_secs` (unknown expiry counts as valid).
    #[must_use]
    pub fn is_expired(&self, buffer_secs: i64) -> bool {
        self.expires_at
            .is_some_and(|exp| exp < now_unix().saturating_add(buffer_secs))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::jwt::make_test_token;

    fn proto(exp: i64) -> api::Session {
        api::Session {
            token: make_test_token(&json!({"exp": exp, "uid": 5, "vrs": {"k": "v"}})),
            refresh_token: make_test_token(&json!({"exp": exp + 1000})),
            api_url: "https://api.example.com".into(),
            ws_url: "sock.example.com".into(),
            ..Default::default()
        }
    }

    #[test]
    fn falls_back_to_uid_claim_and_reads_expiries() {
        let s = Session::from_proto(proto(2_000_000_000)).unwrap();
        assert_eq!(s.user_id, UserId(5));
        assert_eq!(s.expires_at, Some(2_000_000_000));
        assert_eq!(s.refresh_expires_at, Some(2_000_001_000));
        assert_eq!(s.vars["k"], "v");
        assert!(s.tcp_url.is_none());
    }

    #[test]
    fn expiry_buffer() {
        let now = now_unix();
        assert!(
            !Session::from_proto(proto(now + 3600))
                .unwrap()
                .is_expired(30)
        );
        assert!(Session::from_proto(proto(now + 10)).unwrap().is_expired(30));
        assert!(Session::from_proto(proto(now - 1)).unwrap().is_expired(0));
    }

    #[test]
    fn debug_never_prints_secrets() {
        let p = proto(2_000_000_000);
        let tok = p.token.clone();
        let s = Session::from_proto(p).unwrap();
        let dbg = format!("{s:?}");
        assert!(!dbg.contains(&tok));
        assert!(!dbg.contains(tok.split('.').nth(1).unwrap()));
    }

    #[test]
    fn empty_token_is_an_auth_error() {
        assert!(matches!(
            Session::from_proto(api::Session::default()),
            Err(Error::Auth(_))
        ));
    }

    #[test]
    fn session_id_is_a_secret_and_the_preferred_gateway_credential() {
        use secrecy::ExposeSecret as _;
        let mut p = proto(2_000_000_000);
        let s = Session::from_proto(p.clone()).unwrap();
        assert!(s.session_id().is_none());
        assert_eq!(
            s.gateway_credential().expose_secret(),
            s.token().expose_secret()
        );
        p.session_id = "sid-secret".into();
        let s = Session::from_proto(p).unwrap();
        assert_eq!(s.gateway_credential().expose_secret(), "sid-secret");
        assert!(!format!("{s:?}").contains("sid-secret"));
    }

    #[test]
    fn endpoint_updates_keep_old_values_for_empty_fields() {
        let s = Session::from_proto(proto(2_000_000_000)).unwrap();
        let u = EndpointUpdate {
            ws_url: Some(" new.example:443 ".into()),
            tcp_url: Some(String::new()),
            ..EndpointUpdate::default()
        };
        assert!(u.changes(&s));
        let n = s.with_endpoints(&u);
        assert_eq!(n.ws_url, "new.example:443");
        assert_eq!(n.api_url, s.api_url);
        assert!(n.tcp_url.is_none());
        assert!(!u.changes(&n), "applying twice is a no-op");
        assert!(!EndpointUpdate::default().changes(&s));
    }
}
