//! JSON-RPC 2.0 client for the MMN node.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::address::Address;
use crate::error::{Error, Result, Service};
use crate::transport::{Transport, normalize_base};
use crate::tx::SignedTx;

const MAX_REASON: usize = 1024;

/// Which nonce `account.getcurrentnonce` returns.
///
/// ```
/// assert_eq!(mezon_mmn::NonceTag::Pending.as_str(), "pending");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NonceTag {
    /// Nonce of the last confirmed transaction.
    Latest,
    /// Nonce including mempool transactions (use this for sending).
    Pending,
}

impl NonceTag {
    /// Wire value.
    ///
    /// ```
    /// assert_eq!(mezon_mmn::NonceTag::Latest.as_str(), "latest");
    /// ```
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Latest => "latest",
            Self::Pending => "pending",
        }
    }
}

/// Result of `account.getaccount`.
///
/// ```
/// let acc: mezon_mmn::Account = serde_json::from_str(
///     r#"{"address":"x","balance":"0","nonce":0,"decimals":6}"#).unwrap();
/// assert_eq!(acc.decimals, 6);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct Account {
    /// Account address.
    pub address: String,
    /// Balance in base units as a decimal string (may exceed `u128` in theory).
    pub balance: String,
    /// Confirmed nonce.
    #[serde(default)]
    pub nonce: u64,
    /// Decimals of the balance (6 on mainnet).
    #[serde(default)]
    pub decimals: u32,
}

/// Successful result of `tx.addtx`.
///
/// ```
/// let r: mezon_mmn::AddTxResponse = serde_json::from_str(r#"{"ok":true,"tx_hash":"h"}"#).unwrap();
/// assert_eq!(r.tx_hash, "h");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct AddTxResponse {
    /// Whether the node accepted the transaction.
    pub ok: bool,
    /// Transaction hash.
    #[serde(default)]
    pub tx_hash: String,
    /// Error text when `ok` is false (may be a JSON string with a `message` member).
    #[serde(default)]
    pub error: String,
}

#[derive(Deserialize)]
struct NonceResult {
    nonce: u64,
    #[serde(default)]
    error: String,
}

#[derive(Deserialize)]
struct RpcErrorBody {
    code: i64,
    #[serde(default)]
    message: String,
    #[serde(default)]
    data: Option<Value>,
}

#[derive(Deserialize)]
struct RpcResponse<R> {
    #[serde(default)]
    id: Option<Value>,
    result: Option<R>,
    error: Option<RpcErrorBody>,
}

#[derive(Serialize)]
struct RpcRequest<'a, P> {
    jsonrpc: &'static str,
    method: &'a str,
    params: P,
    id: u64,
}

/// JSON-RPC client for the MMN ledger (`POST` to the base URL, trailing slashes stripped).
///
/// ```no_run
/// use mezon_mmn::{Address, MmnClient, NonceTag};
/// # async fn demo() -> mezon_mmn::Result<()> {
/// let mmn = MmnClient::new(mezon_mmn::DEFAULT_MMN_URL, mezon_mmn::DEFAULT_TIMEOUT)?;
/// let addr = Address::from_user_id("1840000000000000001")?;
/// let nonce = mmn.current_nonce(&addr, NonceTag::Pending).await?;
/// let account = mmn.account(&addr).await?;
/// # let _ = (nonce, account); Ok(()) }
/// ```
#[derive(Debug)]
pub struct MmnClient {
    transport: Transport,
    url: String,
    next_id: AtomicU64,
}

impl MmnClient {
    /// Creates a client; `timeout` bounds each whole request.
    ///
    /// ```
    /// use std::time::Duration;
    /// assert!(mezon_mmn::MmnClient::new("https://node.example/mmn-api/", Duration::from_secs(5)).is_ok());
    /// assert!(mezon_mmn::MmnClient::new("not a url", Duration::from_secs(5)).is_err());
    /// ```
    pub fn new(base_url: &str, timeout: Duration) -> Result<Self> {
        Ok(Self {
            transport: Transport::new(timeout)?,
            url: normalize_base(base_url)?,
            next_id: AtomicU64::new(1),
        })
    }

    async fn call<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &'static str,
        params: P,
    ) -> Result<R> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let body = serde_json::to_vec(&RpcRequest {
            jsonrpc: "2.0",
            method,
            params,
            id,
        })
        .map_err(|e| Error::Protocol(format!("encoding {method} request: {e}")))?;
        let bytes = self
            .transport
            .post_json(Service::Mmn, method, &self.url, body)
            .await?;
        let resp: RpcResponse<R> = serde_json::from_slice(&bytes)
            .map_err(|e| Error::Protocol(format!("decoding {method} response: {e}")))?;
        if let Some(err) = resp.error {
            return Err(Error::JsonRpc {
                code: err.code,
                message: err.message,
                data: err.data,
            });
        }
        if let Some(got) = resp.id.as_ref().and_then(Value::as_u64)
            && got != id
        {
            return Err(Error::Protocol(format!(
                "{method}: response id {got} does not match request id {id}"
            )));
        }
        resp.result
            .ok_or_else(|| Error::Protocol(format!("{method}: response has no result")))
    }

    /// `account.getcurrentnonce`: the current nonce of `address` for `tag`.
    ///
    /// ```no_run
    /// # async fn demo(mmn: &mezon_mmn::MmnClient, addr: &mezon_mmn::Address) -> mezon_mmn::Result<()> {
    /// let next = mmn.current_nonce(addr, mezon_mmn::NonceTag::Pending).await? + 1;
    /// # let _ = next; Ok(()) }
    /// ```
    pub async fn current_nonce(&self, address: &Address, tag: NonceTag) -> Result<u64> {
        let r: NonceResult = self
            .call(
                "account.getcurrentnonce",
                json!({ "address": address.as_str(), "tag": tag.as_str() }),
            )
            .await?;
        if r.error.is_empty() {
            Ok(r.nonce)
        } else {
            Err(Error::Nonce(crate::transport::snippet(r.error.as_bytes())))
        }
    }

    /// `account.getaccount`: balance and nonce of `address`.
    ///
    /// ```no_run
    /// # async fn demo(mmn: &mezon_mmn::MmnClient, addr: &mezon_mmn::Address) -> mezon_mmn::Result<()> {
    /// let balance = mmn.account(addr).await?.balance;
    /// # let _ = balance; Ok(()) }
    /// ```
    pub async fn account(&self, address: &Address) -> Result<Account> {
        self.call("account.getaccount", json!({ "address": address.as_str() }))
            .await
    }

    /// `tx.addtx`: submits a signed transaction. `ok: false` becomes [`Error::TxRejected`].
    ///
    /// ```no_run
    /// # async fn demo(mmn: &mezon_mmn::MmnClient, tx: &mezon_mmn::SignedTx) -> mezon_mmn::Result<()> {
    /// let hash = mmn.add_tx(tx).await?.tx_hash;
    /// # let _ = hash; Ok(()) }
    /// ```
    pub async fn add_tx(&self, tx: &SignedTx) -> Result<AddTxResponse> {
        let r: AddTxResponse = self.call("tx.addtx", tx).await?;
        if r.ok {
            Ok(r)
        } else {
            Err(Error::TxRejected {
                message: rejection_reason(&r.error),
            })
        }
    }
}

/// The `message` of a JSON error string, else the raw text; bounded.
fn rejection_reason(raw: &str) -> String {
    let msg = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_owned))
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| raw.to_owned());
    let msg = if msg.is_empty() {
        String::from("no reason given")
    } else {
        msg
    };
    crate::transport::snippet(&msg.as_bytes()[..msg.len().min(MAX_REASON * 4)])
}

#[cfg(test)]
mod tests {
    use super::rejection_reason;

    #[test]
    fn reason_parsing() {
        assert_eq!(
            rejection_reason(r#"{"message":"nonce too low"}"#),
            "nonce too low"
        );
        assert_eq!(rejection_reason("plain"), "plain");
        assert_eq!(rejection_reason(""), "no reason given");
        assert_eq!(rejection_reason(r#"{"other":1}"#), r#"{"other":1}"#);
    }
}
