//! Shared HTTP plumbing: JSON POST with timeout, bounded error snippets, URL normalisation.

use std::time::Duration;

use crate::error::{Error, Result, Service};

const MAX_BODY: usize = 4 * 1024 * 1024;
const ERROR_SNIPPET: usize = 1024;

#[derive(Debug, Clone)]
pub(crate) struct Transport {
    client: reqwest::Client,
    timeout: Duration,
}

/// Validates an absolute http(s) URL and strips trailing slashes.
pub(crate) fn normalize_base(url: &str) -> Result<String> {
    let parsed = url::Url::parse(url)
        .map_err(|_| Error::InvalidInput("endpoint must be an absolute URL"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(Error::InvalidInput("endpoint scheme must be http or https"));
    }
    Ok(url.trim_end_matches('/').to_owned())
}

pub(crate) fn snippet(body: &[u8]) -> String {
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

#[derive(Debug)]
enum ReadError {
    TooLarge,
    Http(reqwest::Error),
}

/// Read at most `cap` bytes, streaming. With `truncate` the rest is ignored (error snippets);
/// otherwise a longer body is an error and reading stops as soon as the cap is passed.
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

impl Transport {
    pub(crate) fn new(timeout: Duration) -> Result<Self> {
        if timeout.is_zero() {
            return Err(Error::InvalidInput("timeout must be greater than zero"));
        }
        let client = reqwest::Client::builder()
            .user_agent(concat!("mezon-mmn-rs/", env!("CARGO_PKG_VERSION")))
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| Error::Network {
                context: "building http client",
                source: Box::new(e.without_url()),
            })?;
        Ok(Self { client, timeout })
    }

    fn map_err(&self, context: &'static str, e: reqwest::Error) -> Error {
        if e.is_timeout() {
            Error::Timeout(self.timeout)
        } else {
            Error::Network {
                context,
                source: Box::new(e.without_url()),
            }
        }
    }

    /// POSTs a JSON body and returns the success body. Non-2xx => [`Error::Http`].
    pub(crate) async fn post_json(
        &self,
        service: Service,
        context: &'static str,
        url: &str,
        body: Vec<u8>,
    ) -> Result<bytes::Bytes> {
        let resp = self
            .client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::ACCEPT, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| self.map_err(context, e))?;
        let status = resp.status();
        if !status.is_success() {
            let body = read_capped(resp, ERROR_SNIPPET, true)
                .await
                .unwrap_or_default();
            return Err(Error::Http {
                service,
                status: status.as_u16(),
                body_snippet: snippet(&body),
            });
        }
        let body = read_capped(resp, MAX_BODY, false)
            .await
            .map_err(|e| match e {
                ReadError::TooLarge => {
                    Error::Protocol(format!("response larger than {MAX_BODY} bytes"))
                }
                ReadError::Http(e) => self.map_err(context, e),
            })?;
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_urls() {
        assert_eq!(normalize_base("https://h/a/").unwrap(), "https://h/a");
        assert_eq!(normalize_base("http://h:1//").unwrap(), "http://h:1");
        assert!(normalize_base("ftp://h").is_err());
        assert!(normalize_base("/relative").is_err());
        assert!(Transport::new(Duration::ZERO).is_err());
    }

    #[test]
    fn snippet_is_bounded_on_char_boundary() {
        let body = "é".repeat(2000);
        let s = snippet(body.as_bytes());
        assert!(s.len() <= ERROR_SNIPPET);
    }

    #[tokio::test]
    async fn bodies_are_capped_while_streaming() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![1_u8; 300]))
            .mount(&server)
            .await;
        let get = || async { reqwest::get(server.uri()).await.unwrap() };
        assert!(matches!(
            read_capped(get().await, 299, false).await,
            Err(ReadError::TooLarge)
        ));
        assert_eq!(
            read_capped(get().await, 300, false).await.unwrap().len(),
            300
        );
        assert_eq!(read_capped(get().await, 10, true).await.unwrap().len(), 10);
    }

    #[tokio::test]
    async fn oversized_success_bodies_are_protocol_errors() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b' '; MAX_BODY + 1]))
            .mount(&server)
            .await;
        let t = Transport::new(Duration::from_secs(5)).unwrap();
        let r = t
            .post_json(Service::Mmn, "test", &server.uri(), b"{}".to_vec())
            .await;
        assert!(matches!(r, Err(Error::Protocol(_))), "{r:?}");
    }
}
