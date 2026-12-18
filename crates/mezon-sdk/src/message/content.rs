//! The JSON document carried in the `content` string of a channel message.
//!
//! The wire field is a protobuf `string` holding compact JSON (as `JSON.stringify` emits it in the
//! TypeScript SDK): unset fields are omitted, non-ASCII is not escaped. See `docs/research/messages.md` §2-3.

use std::borrow::Cow;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use super::interactive::{ActionRow, Embed};
use crate::error::{Error, Result};
use crate::id::ChannelId;

/// Maximum size of a serialised [`ChannelMessageContent`], in UTF-16 code units (the TypeScript SDK's
/// `JSON.stringify(content).length > 4000` check).
pub const MAX_CONTENT_UTF16_UNITS: usize = 4000;

/// The structured body of a channel message (`ChannelMessageContent` in the TypeScript SDK).
///
/// All offsets (`s`/`e`) are UTF-16 code units into [`text`](Self::text), `s` inclusive and `e` exclusive;
/// use [`RichText`](super::RichText) or [`utf16_range`](super::utf16_range) to compute them.
/// Keys this SDK does not model (the web client uses many more) are kept in [`extra`](Self::extra) so a
/// received message re-serialises without loss.
///
/// ```
/// use mezon_sdk::message::ChannelMessageContent;
///
/// let content = ChannelMessageContent::text("hello");
/// assert_eq!(content.to_json()?, r#"{"t":"hello"}"#);
/// # Ok::<(), mezon_sdk::Error>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChannelMessageContent {
    /// Message text (`t`).
    #[serde(rename = "t", default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Thread or topic title (`contentThread`).
    #[serde(
        rename = "contentThread",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub content_thread: Option<String>,
    /// Channel hashtags (`hg`).
    #[serde(rename = "hg", default, skip_serializing_if = "Option::is_none")]
    pub hashtags: Option<Vec<HashtagOnMessage>>,
    /// Custom emojis (`ej`).
    #[serde(rename = "ej", default, skip_serializing_if = "Option::is_none")]
    pub emojis: Option<Vec<EmojiOnMessage>>,
    /// Link ranges (`lk`).
    #[serde(rename = "lk", default, skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<TextRange>>,
    /// Markdown ranges (`mk`).
    #[serde(rename = "mk", default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<Vec<MarkdownOnMessage>>,
    /// Voice-room link ranges (`vk`).
    #[serde(rename = "vk", default, skip_serializing_if = "Option::is_none")]
    pub voice_links: Option<Vec<TextRange>>,
    /// Embed / form cards (`embed`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embed: Option<Vec<Embed>>,
    /// Rows of interactive components (`components`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<Vec<ActionRow>>,
    /// Keys not modelled above, preserved verbatim.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ChannelMessageContent {
    /// Content holding only text.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            ..Self::default()
        }
    }

    /// Appends an embed card.
    ///
    /// ```
    /// use mezon_sdk::message::{ChannelMessageContent, interactive::InteractiveBuilder};
    ///
    /// let content = ChannelMessageContent::default()
    ///     .with_embed(InteractiveBuilder::new().title("Poll").build());
    /// assert_eq!(content.embed.map(|e| e.len()), Some(1));
    /// ```
    #[must_use]
    pub fn with_embed(mut self, embed: Embed) -> Self {
        self.embed.get_or_insert_with(Vec::new).push(embed);
        self
    }

    /// Appends a row of interactive components.
    ///
    /// ```
    /// use mezon_sdk::message::ChannelMessageContent;
    /// use mezon_sdk::message::interactive::{ButtonBuilder, ButtonStyle};
    ///
    /// let row = ButtonBuilder::new().add_button("ok", "OK", ButtonStyle::PRIMARY).into_row();
    /// let content = ChannelMessageContent::text("Pick").with_row(row);
    /// assert!(content.to_json()?.contains(r#""id":"ok""#));
    /// # Ok::<(), mezon_sdk::Error>(())
    /// ```
    #[must_use]
    pub fn with_row(mut self, row: ActionRow) -> Self {
        self.components.get_or_insert_with(Vec::new).push(row);
        self
    }

    /// Compact JSON, without the size check.
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string(self)
            .map_err(|e| Error::InvalidInput(format!("cannot serialise message content: {e}")))
    }

    /// Compact JSON, rejected when longer than [`MAX_CONTENT_UTF16_UNITS`].
    ///
    /// ```
    /// use mezon_sdk::message::ChannelMessageContent;
    ///
    /// assert!(ChannelMessageContent::text("hi").to_json_checked().is_ok());
    /// assert!(ChannelMessageContent::text("x".repeat(5000)).to_json_checked().is_err());
    /// ```
    pub fn to_json_checked(&self) -> Result<String> {
        self.to_json_with_limit(MAX_CONTENT_UTF16_UNITS)
    }

    /// Compact JSON, rejected when longer than `limit` UTF-16 code units.
    pub fn to_json_with_limit(&self, limit: usize) -> Result<String> {
        let json = self.to_json()?;
        check_len(&json, limit)?;
        Ok(json)
    }

    /// Parses the JSON found in a message's `content` field.
    ///
    /// ```
    /// use mezon_sdk::message::ChannelMessageContent;
    ///
    /// let c = ChannelMessageContent::from_json(r#"{"t":"hi","cvtt":{"a":1}}"#)?;
    /// assert_eq!(c.text.as_deref(), Some("hi"));
    /// assert!(c.extra.contains_key("cvtt"));
    /// # Ok::<(), mezon_sdk::Error>(())
    /// ```
    pub fn from_json(json: &str) -> Result<Self> {
        serde_json::from_str(json)
            .map_err(|e| Error::Protocol(format!("invalid message content json: {e}")))
    }
}

pub(crate) fn check_len(json: &str, limit: usize) -> Result<()> {
    let units = json.encode_utf16().count();
    if units > limit {
        return Err(Error::InvalidInput(format!(
            "message content is {units} UTF-16 units, the limit is {limit}"
        )));
    }
    Ok(())
}

/// A plain `{s, e}` range (links, voice links). UTF-16 code units, `e` exclusive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TextRange {
    /// Start offset (inclusive).
    #[serde(default)]
    pub s: i32,
    /// End offset (exclusive).
    #[serde(default)]
    pub e: i32,
}

impl TextRange {
    /// Builds a range.
    #[must_use]
    pub const fn new(s: i32, e: i32) -> Self {
        Self { s, e }
    }
}

/// A channel hashtag (`hg` entry). Serialised as `{"channelId":"…","s":…,"e":…}`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HashtagOnMessage {
    /// The linked channel. Accepts the legacy `channelid` key on input.
    #[serde(rename = "channelId", alias = "channelid", default)]
    pub channel_id: ChannelId,
    /// Start offset (inclusive).
    #[serde(default)]
    pub s: i32,
    /// End offset (exclusive).
    #[serde(default)]
    pub e: i32,
}

/// A custom emoji (`ej` entry). Serialised as `{"emojiid":"…","s":…,"e":…}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EmojiOnMessage {
    /// Emoji id (a decimal string on the wire).
    #[serde(default, deserialize_with = "string_or_number")]
    pub emojiid: String,
    /// Start offset (inclusive).
    #[serde(default)]
    pub s: i32,
    /// End offset (exclusive).
    #[serde(default)]
    pub e: i32,
}

/// A markdown range (`mk` entry). Serialised as `{"type":"…","s":…,"e":…}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MarkdownOnMessage {
    /// Markdown kind.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<MarkdownType>,
    /// Start offset (inclusive).
    #[serde(default)]
    pub s: i32,
    /// End offset (exclusive).
    #[serde(default)]
    pub e: i32,
}

/// Markdown kinds. Unknown strings round-trip through [`MarkdownType::Other`].
///
/// ```
/// use mezon_sdk::message::MarkdownType;
///
/// assert_eq!(MarkdownType::from("b"), MarkdownType::Bold);
/// assert_eq!(MarkdownType::from("zz").as_str(), "zz");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MarkdownType {
    /// Triple-backtick block (`t`).
    Triple,
    /// Single-backtick span (`s`).
    Single,
    /// Preformatted block (`pre`).
    Pre,
    /// Inline code (`c`).
    Code,
    /// Bold (`b`).
    Bold,
    /// Italic (`i`, web client).
    Italic,
    /// Strikethrough (`st`, web client).
    Strikethrough,
    /// Underline (`u`, web client).
    Underline,
    /// Spoiler (`sp`, web client).
    Spoiler,
    /// Link (`lk`).
    Link,
    /// Voice-room link (`vk`).
    VoiceLink,
    /// `YouTube` link (`lk_yt`).
    LinkYoutube,
    /// Facebook link (`lk_fb`, web client).
    LinkFacebook,
    /// `TikTok` link (`lk_tt`, web client).
    LinkTiktok,
    /// Open-graph preview link (`lk_ogp`, web client).
    LinkOgp,
    /// Any other value, preserved.
    Other(String),
}

impl MarkdownType {
    /// The wire string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Triple => "t",
            Self::Single => "s",
            Self::Pre => "pre",
            Self::Code => "c",
            Self::Bold => "b",
            Self::Italic => "i",
            Self::Strikethrough => "st",
            Self::Underline => "u",
            Self::Spoiler => "sp",
            Self::Link => "lk",
            Self::VoiceLink => "vk",
            Self::LinkYoutube => "lk_yt",
            Self::LinkFacebook => "lk_fb",
            Self::LinkTiktok => "lk_tt",
            Self::LinkOgp => "lk_ogp",
            Self::Other(s) => s,
        }
    }
}

impl From<&str> for MarkdownType {
    fn from(s: &str) -> Self {
        match s {
            "t" => Self::Triple,
            "s" => Self::Single,
            "pre" => Self::Pre,
            "c" => Self::Code,
            "b" => Self::Bold,
            "i" => Self::Italic,
            "st" => Self::Strikethrough,
            "u" => Self::Underline,
            "sp" => Self::Spoiler,
            "lk" => Self::Link,
            "vk" => Self::VoiceLink,
            "lk_yt" => Self::LinkYoutube,
            "lk_fb" => Self::LinkFacebook,
            "lk_tt" => Self::LinkTiktok,
            "lk_ogp" => Self::LinkOgp,
            other => Self::Other(other.to_owned()),
        }
    }
}

impl fmt::Display for MarkdownType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for MarkdownType {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for MarkdownType {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = Cow::<'de, str>::deserialize(d)?;
        Ok(Self::from(s.as_ref()))
    }
}

/// Accepts an id rendered as a JSON string or number (older clients send numbers).
fn string_or_number<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    match Value::deserialize(d)? {
        Value::String(s) => Ok(s),
        Value::Number(n) => Ok(n.to_string()),
        Value::Null => Ok(String::new()),
        other => Err(serde::de::Error::custom(format!(
            "expected an id string or number, got {other}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omits_unset_fields_and_keeps_unicode_raw() {
        let c = ChannelMessageContent::text("😀 ok");
        assert_eq!(c.to_json().unwrap(), r#"{"t":"😀 ok"}"#);
    }

    #[test]
    fn markdown_unknown_round_trips() {
        let m: MarkdownOnMessage = serde_json::from_str(r#"{"type":"zz","s":1,"e":2}"#).unwrap();
        assert_eq!(m.kind, Some(MarkdownType::Other("zz".into())));
        assert_eq!(
            serde_json::to_string(&m).unwrap(),
            r#"{"type":"zz","s":1,"e":2}"#
        );
    }

    #[test]
    fn limit_counts_utf16_units() {
        // {"t":"…"} adds 8 units; each 😀 is 2 units.
        let at_limit = ChannelMessageContent::text("😀".repeat(1996));
        assert_eq!(at_limit.to_json().unwrap().encode_utf16().count(), 4000);
        assert!(at_limit.to_json_checked().is_ok());
        let over = ChannelMessageContent::text(format!("{}a", "😀".repeat(1996)));
        let err = over.to_json_checked().unwrap_err();
        assert_eq!(err.kind(), crate::error::ErrorKind::InvalidInput);
        assert!(over.to_json_with_limit(5000).is_ok());
    }
}
