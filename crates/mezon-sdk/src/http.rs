//! HTTP transport: authentication and the gateway's healthy-endpoint query (the only HTTP calls the
//! TypeScript SDK still makes besides play-media).
//!
//! Evidence: docs/research/http-auth.md (A1/A2, H1): authenticate is `POST /v2/apps/authenticate/token`
//! with a JSON body and a protobuf `Session` response; non-2xx bodies are kept as a 1 KiB snippet.
//! Bodies are read chunk by chunk and abandoned as soon as they pass the size cap.

use std::time::Duration;

use secrecy::{ExposeSecret as _, SecretString};
use tokio::time::Instant;

use crate::config::Config;
use crate::endpoint::Endpoint;
use crate::error::{Error, Result};
use crate::session::{EndpointUpdate, Session};

const AUTH_PATH: &str = "/v2/apps/authenticate/token";
const HEALTHY_PATH: &str = "/v2/healthy/endpoint";
const MAX_BODY: usize = 16 * 1024 * 1024;
/// Largest healthy-endpoint answer accepted (a handful of URLs).
const MAX_HEALTHY_BODY: usize = 64 * 1024;
const ERROR_SNIPPET: usize = 1024;
/// Minimum spacing between two healthy-endpoint queries (TS `HEALTHY_ENDPOINT_MIN_INTERVAL_MS`).
pub(crate) const HEALTHY_MIN_INTERVAL: Duration = Duration::from_secs(15);

/// Read at most `cap` bytes of `resp`, streaming. With `truncate` the rest is ignored (error
/// snippets); otherwise a longer body is an error and reading stops at the cap.
async fn read_capped(
    mut resp: reqwest::Response,
    cap: usize,
    truncate: bool,
) -> std::result::Result<bytes::Bytes, ReadError> {
    if !truncate
        && resp
            .content_length()
            .is_some_and(|n| usize::try_from(n).map_or(true, |n| n > cap))
    {
        return Err(ReadError::TooLarge);
    }
    let mut buf = bytes::BytesMut::new();
    while let Some(chunk) = resp.chunk().await.map_err(ReadError::Http)? {
        if buf.len() + chunk.len() > cap {
            if truncate {
                buf.extend_from_slice(&chunk[..cap - buf.len()]);
                break;
            }
            return Err(ReadError::TooLarge);
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf.freeze())
}

#[derive(Debug)]
enum ReadError {
    TooLarge,
    Http(reqwest::Error),
}

/// Refuse an `api_url` that downgrades an HTTPS login to plain HTTP (TS `assertNoApiUrlDowngrade`).
pub(crate) fn check_api_url(login: &Endpoint, api_url: &str) -> Result<()> {
    let api_url = api_url.trim();
    if login.is_secure()
        && !api_url.is_empty()
        && !api_url
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
    {
        return Err(Error::Protocol(
            "refusing non-HTTPS api_url after HTTPS login".into(),
        ));
    }
    Ok(())
}

/// Outcome of a healthy-endpoint query. Like the TS SDK it never fails: problems become
/// [`Healthy::Unavailable`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Healthy {
    /// The gateway named the endpoints to use.
    Endpoint(EndpointUpdate),
    /// 401/403: the session is no longer accepted; re-authenticate.
    Unauthorized,
    /// Any other status, a network error, a bad body or a refused downgrade.
    Unavailable,
}

/// Spaces healthy-endpoint queries at least [`HEALTHY_MIN_INTERVAL`] apart.
#[derive(Debug, Default)]
pub(crate) struct HealthyThrottle {
    last: Option<Instant>,
}

impl HealthyThrottle {
    /// Whether a query may be sent now; records the attempt when it may.
    pub(crate) fn try_acquire(&mut self, now: Instant) -> bool {
        if self
            .last
            .is_some_and(|t| now.duration_since(t) < HEALTHY_MIN_INTERVAL)
        {
            return false;
        }
        self.last = Some(now);
        true
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Http {
    client: reqwest::Client,
    config_timeout: std::time::Duration,
}

impl Http {
    pub(crate) fn new(config: &Config) -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(config.user_agent.clone())
            .timeout(config.request_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| Error::network("building http client", e))?;
        Ok(Self {
            client,
            config_timeout: config.request_timeout,
        })
    }

    fn map_err(&self, context: &'static str, e: reqwest::Error) -> Error {
        if e.is_timeout() {
            Error::Timeout(self.config_timeout)
        } else {
            Error::network(context, e.without_url())
        }
    }

    async fn read_ok(
        &self,
        context: &'static str,
        resp: reqwest::Response,
        cap: usize,
    ) -> Result<bytes::Bytes> {
        let status = resp.status();
        if !status.is_success() {
            let body = read_capped(resp, ERROR_SNIPPET, true)
                .await
                .unwrap_or_default();
            return Err(Error::Http {
                status: status.as_u16(),
                body_snippet: snippet(&body),
            });
        }
        read_capped(resp, cap, false).await.map_err(|e| match e {
            ReadError::TooLarge => Error::Protocol(format!("response larger than {cap} bytes")),
            ReadError::Http(e) => self.map_err(context, e),
        })
    }

    /// Authenticate the bot and return a [`Session`].
    pub(crate) async fn authenticate(&self, config: &Config) -> Result<Session> {
        let url = format!("{}{AUTH_PATH}", config.login.http_base());
        let body = serde_json::json!({
            "account": { "appid": config.client_id.to_string(), "token": config.api_key.expose_secret() }
        });
        let resp = self
            .client
            .post(url)
            .basic_auth(config.api_key.expose_secret(), Some(""))
            .header(reqwest::header::ACCEPT, "application/x-protobuf")
            .header(reqwest::header::CONTENT_TYPE, "application/proto")
            .body(body.to_string())
            .send()
            .await
            .map_err(|e| self.map_err("authenticate", e))?;
        let status = resp.status();
        let bytes = self
            .read_ok("authenticate", resp, MAX_BODY)
            .await
            .map_err(|e| match e {
                // The live gateway answers 400 ("Access token is required.") for a wrong api key.
                Error::Http {
                    status: 400 | 401 | 403,
                    body_snippet,
                } => Error::Auth(format!("rejected by server: {body_snippet}")),
                other => other,
            })?;
        if status == reqwest::StatusCode::NO_CONTENT || bytes.is_empty() {
            return Err(Error::Auth("server returned an empty session".into()));
        }
        let proto = crate::session_wire::decode(&bytes)?;
        let session = Session::from_proto(proto)?;
        check_api_url(&config.login, &session.api_url)?;
        Ok(session)
    }

    /// `GET {login}/v2/healthy/endpoint` with `Authorization: Bearer <credential>`.
    pub(crate) async fn healthy_endpoint(
        &self,
        login: &Endpoint,
        credential: &SecretString,
    ) -> Healthy {
        let url = format!("{}{HEALTHY_PATH}", login.http_base());
        let resp = match self
            .client
            .get(url)
            .bearer_auth(credential.expose_secret())
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::debug!(error = %e.without_url(), "healthy endpoint unreachable");
                return Healthy::Unavailable;
            }
        };
        let status = resp.status().as_u16();
        if matches!(status, 401 | 403) {
            return Healthy::Unauthorized;
        }
        if !resp.status().is_success() {
            tracing::debug!(status, "healthy endpoint answered with an error");
            return Healthy::Unavailable;
        }
        let Ok(body) = read_capped(resp, MAX_HEALTHY_BODY, false).await else {
            return Healthy::Unavailable;
        };
        let Ok(update) = serde_json::from_slice::<EndpointUpdate>(&body) else {
            tracing::debug!("healthy endpoint body is not the expected JSON");
            return Healthy::Unavailable;
        };
        if let Some(api) = update.api_url.as_deref()
            && let Err(e) = check_api_url(login, api)
        {
            tracing::warn!(error = %e, "ignoring healthy-endpoint answer");
            return Healthy::Unavailable;
        }
        Healthy::Endpoint(update)
    }
}

fn snippet(body: &[u8]) -> String {
    let mut s = String::from_utf8_lossy(&body[..body.len().min(ERROR_SNIPPET)]).into_owned();
    if s.len() > ERROR_SNIPPET {
        let mut cut = ERROR_SNIPPET;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
    s
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    async fn get(server: &MockServer, body: Vec<u8>, status: u16) -> reqwest::Response {
        Mock::given(method("GET"))
            .and(path("/x"))
            .respond_with(ResponseTemplate::new(status).set_body_bytes(body))
            .mount(server)
            .await;
        reqwest::get(format!("{}/x", server.uri())).await.unwrap()
    }

    #[tokio::test]
    async fn bodies_over_the_cap_are_refused() {
        let server = MockServer::start().await;
        let resp = get(&server, vec![7; 100], 200).await;
        assert!(matches!(
            read_capped(resp, 99, false).await,
            Err(ReadError::TooLarge)
        ));
        let resp = reqwest::get(format!("{}/x", server.uri())).await.unwrap();
        assert_eq!(read_capped(resp, 100, false).await.unwrap().len(), 100);
    }

    #[tokio::test]
    async fn error_bodies_are_truncated_not_refused() {
        let server = MockServer::start().await;
        let resp = get(&server, vec![b'e'; 5000], 500).await;
        assert_eq!(read_capped(resp, 10, true).await.unwrap().len(), 10);
    }

    #[test]
    fn snippets_stay_on_char_boundaries() {
        assert!(snippet("é".repeat(2000).as_bytes()).len() <= ERROR_SNIPPET);
    }

    #[test]
    fn https_login_refuses_http_api_url() {
        let secure = Endpoint::parse("gw.example", true, false).unwrap();
        let plain = Endpoint::parse("http://gw.example", true, true).unwrap();
        assert!(check_api_url(&secure, "http://api.example").is_err());
        assert!(check_api_url(&secure, "api.example").is_err());
        assert!(check_api_url(&secure, "HTTPS://api.example").is_ok());
        assert!(check_api_url(&secure, "").is_ok());
        assert!(check_api_url(&plain, "http://api.example").is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn throttle_spaces_queries_fifteen_seconds_apart() {
        let mut t = HealthyThrottle::default();
        assert!(t.try_acquire(Instant::now()));
        assert!(!t.try_acquire(Instant::now()));
        tokio::time::advance(Duration::from_secs(14)).await;
        assert!(!t.try_acquire(Instant::now()));
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(t.try_acquire(Instant::now()));
    }

    fn http() -> Http {
        let cfg = Config::builder()
            .client_id(crate::UserId(1))
            .api_key(String::from("k"))
            .build()
            .unwrap();
        Http::new(&cfg).unwrap()
    }

    fn login(server: &MockServer) -> Endpoint {
        Endpoint::parse(&server.uri(), false, true).unwrap()
    }

    #[tokio::test]
    async fn healthy_endpoint_sends_the_bearer_and_parses_the_json() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(HEALTHY_PATH))
            .and(header("authorization", "Bearer sid"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"api_url":"http://a","ws_url":"w:1","tcp_url":"t:2","session_id":"s2","user_id":"9"}"#,
            ))
            .expect(1)
            .mount(&server)
            .await;
        let got = http()
            .healthy_endpoint(&login(&server), &SecretString::from("sid".to_owned()))
            .await;
        let Healthy::Endpoint(u) = got else {
            panic!("{got:?}")
        };
        assert_eq!(u.ws_url.as_deref(), Some("w:1"));
        assert_eq!(u.tcp_url.as_deref(), Some("t:2"));
        assert_eq!(u.session_id.as_deref(), Some("s2"));
    }

    #[tokio::test]
    async fn healthy_endpoint_maps_statuses_and_bad_bodies() {
        let tok = SecretString::from("t".to_owned());
        for (status, body, want) in [
            (401, "", Healthy::Unauthorized),
            (403, "", Healthy::Unauthorized),
            (500, "", Healthy::Unavailable),
            (200, "not json", Healthy::Unavailable),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path(HEALTHY_PATH))
                .respond_with(ResponseTemplate::new(status).set_body_string(body))
                .mount(&server)
                .await;
            assert_eq!(
                http().healthy_endpoint(&login(&server), &tok).await,
                want,
                "{status}"
            );
        }
        // Unreachable gateway.
        let dead = Endpoint::parse("http://127.0.0.1:1", false, true).unwrap();
        assert_eq!(
            http().healthy_endpoint(&dead, &tok).await,
            Healthy::Unavailable
        );
    }
}
