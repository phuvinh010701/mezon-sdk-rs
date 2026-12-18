//! `playmedia` HTTP helper (docs/research/sse-voice.md section 4).
//!
//! `POST <media url>` with a JSON body and `Authorization: Bearer <session token>` (the session
//! JWT, not the API key). The response schema is undocumented, so it is returned as JSON.

use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::{Error, Result};

/// Default `playmedia` endpoint (TS and Python reference).
pub const DEFAULT_PLAY_MEDIA_URL: &str = "https://stn.mezon.ai/api/playmedia";

const MAX_RESPONSE: usize = 1 << 20;
const ERROR_SNIPPET: usize = 1024;

/// Body of a `playmedia` call.
///
/// ```
/// use mezon_sdk::agent::PlayMediaRequest;
///
/// let req = PlayMediaRequest::new("meeting-code", "bot-1", "Bot", "https://cdn.example/a.mp3", "song");
/// let json = serde_json::to_value(&req)?;
/// assert_eq!(json["room_name"], "meeting-code");
/// assert_eq!(json["participant_identity"], "bot-1");
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PlayMediaRequest {
    /// The voice channel's `meeting_code`.
    pub room_name: String,
    /// Participant identity shown in the room.
    pub participant_identity: String,
    /// Participant display name.
    pub participant_name: String,
    /// Media URL to play.
    pub url: String,
    /// Media name.
    pub name: String,
}

impl PlayMediaRequest {
    /// Build a request.
    #[must_use]
    pub fn new(
        room_name: impl Into<String>,
        participant_identity: impl Into<String>,
        participant_name: impl Into<String>,
        url: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            room_name: room_name.into(),
            participant_identity: participant_identity.into(),
            participant_name: participant_name.into(),
            url: url.into(),
            name: name.into(),
        }
    }
}

/// Build the `playmedia` request. Fails with [`Error::InvalidInput`] when `room_name` is empty
/// (the channel has no meeting code, i.e. it is not a voice channel).
pub(crate) fn build_play_media(
    client: &reqwest::Client,
    endpoint: &Url,
    session_token: &SecretString,
    req: &PlayMediaRequest,
) -> Result<reqwest::RequestBuilder> {
    if req.room_name.is_empty() {
        return Err(Error::InvalidInput(
            "channel is not a voice channel (no meeting code)".into(),
        ));
    }
    let body = serde_json::to_vec(req)
        .map_err(|e| Error::InvalidInput(format!("play media body: {e}")))?;
    let mut auth = reqwest::header::HeaderValue::from_str(&format!(
        "Bearer {}",
        session_token.expose_secret()
    ))
    .map_err(|_| Error::InvalidInput("session token is not a valid header value".into()))?;
    auth.set_sensitive(true);
    Ok(client
        .post(endpoint.clone())
        .header(reqwest::header::AUTHORIZATION, auth)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::ACCEPT, "application/json")
        .body(body))
}

/// Interpret a `playmedia` response: non-2xx is [`Error::Http`] with a 1 KiB snippet, 204 or an
/// empty body is `{}`, otherwise the body must be JSON.
pub(crate) fn parse_play_media_response(status: u16, body: &[u8]) -> Result<serde_json::Value> {
    if !(200..300).contains(&status) {
        let n = body.len().min(ERROR_SNIPPET);
        return Err(Error::Http {
            status,
            body_snippet: String::from_utf8_lossy(body.get(..n).unwrap_or_default()).into_owned(),
        });
    }
    if status == 204 || body.iter().all(u8::is_ascii_whitespace) {
        return Ok(serde_json::Value::Object(serde_json::Map::new()));
    }
    serde_json::from_slice(body)
        .map_err(|e| Error::Protocol(format!("play media response is not JSON: {e}")))
}

/// Send a `playmedia` request and parse the answer.
pub(crate) async fn play_media(
    client: &reqwest::Client,
    endpoint: &Url,
    session_token: &SecretString,
    req: &PlayMediaRequest,
) -> Result<serde_json::Value> {
    let resp = build_play_media(client, endpoint, session_token, req)?
        .send()
        .await
        .map_err(|e| Error::network("play media", e))?;
    let status = resp.status().as_u16();
    if resp
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE as u64)
    {
        return Err(Error::Protocol(format!(
            "play media response larger than {MAX_RESPONSE} bytes"
        )));
    }
    let body = resp
        .bytes()
        .await
        .map_err(|e| Error::network("play media", e))?;
    if body.len() > MAX_RESPONSE {
        return Err(Error::Protocol(format!(
            "play media response larger than {MAX_RESPONSE} bytes"
        )));
    }
    parse_play_media_response(status, &body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn req() -> PlayMediaRequest {
        PlayMediaRequest::new("mc-1", "bot-1", "Bot", "https://cdn.example/a.mp3", "a")
    }

    #[tokio::test]
    async fn posts_json_with_bearer() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/playmedia"))
            .and(header("authorization", "Bearer jwt-1"))
            .and(header("content-type", "application/json"))
            .and(body_json(serde_json::json!({
                "room_name": "mc-1", "participant_identity": "bot-1", "participant_name": "Bot",
                "url": "https://cdn.example/a.mp3", "name": "a"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})))
            .expect(1)
            .mount(&server)
            .await;
        let url = Url::parse(&format!("{}/api/playmedia", server.uri())).unwrap();
        let got = play_media(
            &reqwest::Client::new(),
            &url,
            &SecretString::from("jwt-1".to_owned()),
            &req(),
        )
        .await
        .unwrap();
        assert_eq!(got, serde_json::json!({"ok": true}));
    }

    #[tokio::test]
    async fn non_success_is_http_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(403).set_body_string("forbidden"))
            .mount(&server)
            .await;
        let url = Url::parse(&server.uri()).unwrap();
        let err = play_media(
            &reqwest::Client::new(),
            &url,
            &SecretString::from("t".to_owned()),
            &req(),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, Error::Http { status: 403, ref body_snippet } if body_snippet == "forbidden")
        );
    }

    #[test]
    fn response_parsing() {
        assert_eq!(
            parse_play_media_response(204, b"").unwrap(),
            serde_json::json!({})
        );
        assert_eq!(
            parse_play_media_response(200, b" ").unwrap(),
            serde_json::json!({})
        );
        assert!(matches!(
            parse_play_media_response(200, b"<html>"),
            Err(Error::Protocol(_))
        ));
    }

    #[test]
    fn empty_room_is_rejected_before_sending() {
        let mut r = req();
        r.room_name.clear();
        let url = Url::parse("https://stn.example/api/playmedia").unwrap();
        let err = build_play_media(
            &reqwest::Client::new(),
            &url,
            &SecretString::from("t".to_owned()),
            &r,
        )
        .unwrap_err();
        assert!(matches!(err, Error::InvalidInput(_)));
        assert_eq!(
            Url::parse(DEFAULT_PLAY_MEDIA_URL).unwrap().path(),
            "/api/playmedia"
        );
    }
}
