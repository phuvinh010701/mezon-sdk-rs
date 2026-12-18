//! Minimal JWT claim reader (ADR-0012). Signatures are NOT verified: the server is the only verifier.

use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;

use crate::error::{Error, Result};

/// The claims the SDK cares about.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct Claims {
    /// Expiry, seconds since the Unix epoch.
    pub exp: Option<i64>,
    /// User id (number or string on the wire).
    #[serde(default, deserialize_with = "lenient_i64")]
    pub uid: Option<i64>,
    /// Session variables.
    #[serde(default)]
    pub vrs: HashMap<String, String>,
}

fn lenient_i64<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum V {
        N(i64),
        S(String),
    }
    Ok(match Option::<V>::deserialize(d)? {
        Some(V::N(n)) => Some(n),
        Some(V::S(s)) => s.trim().parse().ok(),
        None => None,
    })
}

/// Decode the payload of a compact JWT without verifying it.
pub(crate) fn decode_claims(token: &str) -> Result<Claims> {
    let mut parts = token.split('.');
    let (Some(_header), Some(payload), Some(_sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Error::Protocol("token is not a three-part JWT".into()));
    };
    let bytes = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .map_err(|_| Error::Protocol("token payload is not base64url".into()))?;
    serde_json::from_slice(&bytes)
        .map_err(|_| Error::Protocol("token payload is not valid JSON".into()))
}

#[cfg(test)]
pub(crate) fn make_test_token(payload: &serde_json::Value) -> String {
    let enc = |b: &[u8]| URL_SAFE_NO_PAD.encode(b);
    format!(
        "{}.{}.{}",
        enc(b"{\"alg\":\"none\"}"),
        enc(payload.to_string().as_bytes()),
        enc(b"sig")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_exp_uid_vrs() {
        let t = make_test_token(&json!({"exp": 1_900_000_000, "uid": "42", "vrs": {"a": "b"}}));
        let c = decode_claims(&t).unwrap();
        assert_eq!(c.exp, Some(1_900_000_000));
        assert_eq!(c.uid, Some(42));
        assert_eq!(c.vrs["a"], "b");
    }

    #[test]
    fn numeric_uid_and_missing_claims() {
        let c = decode_claims(&make_test_token(&json!({"uid": 7}))).unwrap();
        assert_eq!((c.uid, c.exp), (Some(7), None));
    }

    #[test]
    fn rejects_malformed() {
        for bad in [
            "",
            "a.b",
            "a.b.c.d",
            "a.!!!.c",
            "a.e30.c.",
            "x.bm90anNvbg.y",
        ] {
            assert!(decode_claims(bad).is_err(), "{bad}");
        }
    }
}
