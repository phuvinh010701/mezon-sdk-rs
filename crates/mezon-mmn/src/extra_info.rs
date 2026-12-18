//! The `extra_info` JSON object attached to transfers. Its exact text is signed.

use serde_json::Value;

/// `type` value of a plain token transfer.
///
/// ```
/// assert_eq!(mezon_mmn::TRANSFER_TOKEN, "transfer_token");
/// ```
pub const TRANSFER_TOKEN: &str = "transfer_token";

/// An insertion-ordered JSON object. Re-inserting a key replaces its value in place,
/// matching JavaScript object-spread semantics of the reference SDK.
///
/// ```
/// use mezon_mmn::ExtraInfo;
///
/// let mut info = ExtraInfo::new();
/// info.insert("a", "1").insert("b", "2").insert("a", "3");
/// assert_eq!(info.to_json_string(), r#"{"a":"3","b":"2"}"#);
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtraInfo {
    entries: Vec<(String, Value)>,
}

impl ExtraInfo {
    /// An empty object.
    ///
    /// ```
    /// assert!(mezon_mmn::ExtraInfo::new().is_empty());
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `key` to `value`, keeping the key's original position if it already exists.
    ///
    /// ```
    /// let mut info = mezon_mmn::ExtraInfo::new();
    /// info.insert("tags", vec!["a", "b"]);
    /// assert_eq!(info.to_json_string(), r#"{"tags":["a","b"]}"#);
    /// ```
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<Value>) -> &mut Self {
        let key = key.into();
        let value = value.into();
        match self.entries.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => self.entries.push((key, value)),
        }
        self
    }

    /// Looks up a value.
    ///
    /// ```
    /// let mut info = mezon_mmn::ExtraInfo::new();
    /// info.insert("k", "v");
    /// assert_eq!(info.get("k").and_then(|v| v.as_str()), Some("v"));
    /// ```
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// Whether the object has no entries.
    ///
    /// ```
    /// assert!(mezon_mmn::ExtraInfo::default().is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterates entries in insertion order.
    ///
    /// ```
    /// let mut info = mezon_mmn::ExtraInfo::new();
    /// info.insert("x", 1);
    /// assert_eq!(info.iter().count(), 1);
    /// ```
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// Compact JSON text (no whitespace), keys in insertion order.
    ///
    /// ```
    /// assert_eq!(mezon_mmn::ExtraInfo::new().to_json_string(), "{}");
    /// ```
    pub fn to_json_string(&self) -> String {
        let mut out = String::from("{");
        for (i, (k, v)) in self.entries.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&Value::String(k.clone()).to_string());
            out.push(':');
            out.push_str(&v.to_string());
        }
        out.push('}');
        out
    }
}

/// Builds the `extra_info` of a token transfer exactly like the reference TypeScript SDK:
/// `ExtraAttribute`, `UserSenderUsername`, `type`, then `custom` entries, then
/// `UserSenderId` and `UserReceiverId` (which always win).
///
/// ```
/// let info = mezon_mmn::transfer_extra_info("1", "2", None, None, &mezon_mmn::ExtraInfo::new());
/// assert_eq!(
///     info.to_json_string(),
///     r#"{"ExtraAttribute":"","UserSenderUsername":"","type":"transfer_token","UserSenderId":"1","UserReceiverId":"2"}"#
/// );
/// ```
pub fn transfer_extra_info(
    sender_id: &str,
    receiver_id: &str,
    sender_name: Option<&str>,
    extra_attribute: Option<&str>,
    custom: &ExtraInfo,
) -> ExtraInfo {
    let mut info = ExtraInfo::new();
    info.insert("ExtraAttribute", extra_attribute.unwrap_or_default())
        .insert("UserSenderUsername", sender_name.unwrap_or_default())
        .insert("type", TRANSFER_TOKEN);
    for (k, v) in custom.iter() {
        info.insert(k, v.clone());
    }
    info.insert("UserSenderId", sender_id)
        .insert("UserReceiverId", receiver_id);
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_entries_override_in_place_and_ids_win() {
        let mut custom = ExtraInfo::new();
        custom
            .insert("type", "give_coffee")
            .insert("UserSenderId", "evil")
            .insert("note", "q\"x");
        let info = transfer_extra_info("1", "2", Some("bob"), Some("attr"), &custom);
        assert_eq!(
            info.to_json_string(),
            r#"{"ExtraAttribute":"attr","UserSenderUsername":"bob","type":"give_coffee","UserSenderId":"1","note":"q\"x","UserReceiverId":"2"}"#
        );
    }
}
