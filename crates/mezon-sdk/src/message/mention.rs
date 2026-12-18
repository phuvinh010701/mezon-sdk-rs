//! UTF-16 offsets for mentions, hashtags, emojis, markdown and links.
//!
//! Mezon clients slice message text with JavaScript `substring`, so every `s`/`e` offset is a count of
//! UTF-16 code units over the `t` string, `s` inclusive and `e` exclusive (not bytes, not scalars, not
//! graphemes). See `docs/research/messages.md` §1.

use std::ops::Range;

use mezon_protocol::api::MessageMention;

use super::content::{
    ChannelMessageContent, EmojiOnMessage, HashtagOnMessage, MarkdownOnMessage, MarkdownType,
    TextRange,
};
use crate::error::{Error, Result};
use crate::id::{ChannelId, UserId};

/// Converts a byte range of `text` into UTF-16 offsets.
///
/// Fails when the range is out of bounds, not on `char` boundaries, or beyond `i32::MAX` units (the wire type).
///
/// ```
/// use mezon_sdk::message::{TextRange, utf16_range};
///
/// let text = "😀 @Bob hi";
/// let start = text.find("@Bob").unwrap_or_default();
/// assert_eq!(utf16_range(text, start..start + 4)?, TextRange::new(3, 7));
/// # Ok::<(), mezon_sdk::Error>(())
/// ```
pub fn utf16_range(text: &str, bytes: Range<usize>) -> Result<TextRange> {
    let (Some(head), Some(token)) = (text.get(..bytes.start), text.get(bytes.clone())) else {
        return Err(Error::InvalidInput(format!(
            "byte range {bytes:?} is out of bounds or not on a char boundary"
        )));
    };
    let s = head.encode_utf16().count();
    let e = s + token.encode_utf16().count();
    Ok(TextRange::new(to_i32(s)?, to_i32(e)?))
}

/// The substring addressed by UTF-16 offsets, or `None` when they are out of bounds, reversed, or split a
/// surrogate pair. Inverse of [`utf16_range`].
///
/// ```
/// use mezon_sdk::message::utf16_slice;
///
/// assert_eq!(utf16_slice("😀 @Bob hi", 3, 7), Some("@Bob"));
/// assert_eq!(utf16_slice("😀", 1, 2), None);
/// ```
#[must_use]
pub fn utf16_slice(text: &str, s: usize, e: usize) -> Option<&str> {
    if s > e {
        return None;
    }
    let start = utf16_to_byte(text, s)?;
    let end = utf16_to_byte(text, e)?;
    text.get(start..end)
}

fn utf16_to_byte(text: &str, unit: usize) -> Option<usize> {
    let mut units = 0;
    for (byte, ch) in text.char_indices() {
        if units == unit {
            return Some(byte);
        }
        if units > unit {
            return None;
        }
        units += ch.len_utf16();
    }
    (units == unit).then_some(text.len())
}

fn to_i32(n: usize) -> Result<i32> {
    i32::try_from(n)
        .map_err(|_| Error::InvalidInput(format!("offset {n} exceeds the int32 wire range")))
}

/// Finds the first occurrence of `token` in `text` starting at byte offset `from` and returns its byte range.
///
/// Fails when the token is empty, `from` is not a char boundary, or the token does not occur.
///
/// ```
/// use mezon_sdk::message::find_token;
///
/// let text = "@An and @An";
/// let first = find_token(text, "@An", 0)?;
/// assert_eq!(find_token(text, "@An", first.end)?, 8..11);
/// assert!(find_token(text, "@Bo", 0).is_err());
/// # Ok::<(), mezon_sdk::Error>(())
/// ```
pub fn find_token(text: &str, token: &str, from: usize) -> Result<Range<usize>> {
    if token.is_empty() {
        return Err(Error::InvalidInput(
            "cannot search for an empty token".into(),
        ));
    }
    let tail = text.get(from..).ok_or_else(|| {
        Error::InvalidInput(format!(
            "cursor {from} is out of bounds or not on a char boundary"
        ))
    })?;
    tail.find(token)
        .map(|i| from + i..from + i + token.len())
        .ok_or_else(|| {
            Error::InvalidInput(format!("token {token:?} not found in the message text"))
        })
}

/// A user mention with every [`MessageMention`] field set (`role_id`/`rolename` empty).
///
/// ```
/// use mezon_sdk::UserId;
/// use mezon_sdk::message::{TextRange, user_mention};
///
/// let m = user_mention(UserId(42), "Bob", TextRange::new(3, 7));
/// assert_eq!((m.user_id, m.s, m.e), (42, 3, 7));
/// ```
#[must_use]
pub fn user_mention(
    user_id: UserId,
    username: impl Into<String>,
    range: TextRange,
) -> MessageMention {
    MessageMention {
        id: 0,
        user_id: user_id.get(),
        username: username.into(),
        role_id: 0,
        rolename: String::new(),
        create_time_seconds: 0,
        s: range.s,
        e: range.e,
    }
}

/// A role mention with every [`MessageMention`] field set, including `rolename` (which the Python SDK drops).
///
/// ```
/// use mezon_sdk::message::{TextRange, role_mention};
///
/// let m = role_mention(7, "mods", TextRange::new(0, 5));
/// assert_eq!((m.role_id, m.rolename.as_str()), (7, "mods"));
/// ```
#[must_use]
pub fn role_mention(role_id: i64, rolename: impl Into<String>, range: TextRange) -> MessageMention {
    MessageMention {
        id: 0,
        user_id: 0,
        username: String::new(),
        role_id,
        rolename: rolename.into(),
        create_time_seconds: 0,
        s: range.s,
        e: range.e,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Mention,
    Hashtag,
    Emoji,
    Markdown,
    Link,
    VoiceLink,
}

/// Message text plus the entities that point into it, located by searching for their tokens.
///
/// Each call finds the first occurrence of its token that is not already used by an entity of the same
/// kind and that ends on a word boundary (a token ending in a letter, digit or `_` must not be followed by
/// one), so repeated names and prefixes (`@An` vs `@Anna`) work. A missing token is an error.
/// Offsets are UTF-16 code units.
///
/// ```
/// use mezon_sdk::{ChannelId, UserId};
/// use mezon_sdk::message::RichText;
///
/// let mut rt = RichText::new("Hi 👨‍👩‍👧 @An and @Bình! see #general");
/// rt.mention_user(UserId(1), "An")?
///     .mention_user(UserId(2), "Bình")?
///     .hashtag(ChannelId(9), "general")?;
/// let (content, mentions) = rt.into_parts();
/// assert_eq!((mentions[0].s, mentions[0].e), (12, 15));
/// assert_eq!((mentions[1].s, mentions[1].e), (20, 25));
/// assert!(content.hashtags.is_some());
/// # Ok::<(), mezon_sdk::Error>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct RichText {
    content: ChannelMessageContent,
    mentions: Vec<MessageMention>,
    used: Vec<(Kind, Range<usize>)>,
}

impl RichText {
    /// Starts from the message text.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            content: ChannelMessageContent::text(text),
            ..Self::default()
        }
    }

    /// The message text.
    #[must_use]
    pub fn text(&self) -> &str {
        self.content.text.as_deref().unwrap_or_default()
    }

    /// The mentions added so far.
    #[must_use]
    pub fn mentions(&self) -> &[MessageMention] {
        &self.mentions
    }

    fn locate(&mut self, kind: Kind, token: &str) -> Result<TextRange> {
        let text = self.content.text.as_deref().unwrap_or_default();
        let mut from = 0;
        loop {
            let found = find_token(text, token, from)?;
            let overlaps = self
                .used
                .iter()
                .any(|(k, r)| *k == kind && r.start < found.end && found.start < r.end);
            if !overlaps && ends_on_boundary(text, token, found.end) {
                let range = utf16_range(text, found.clone())?;
                self.used.push((kind, found));
                return Ok(range);
            }
            from = found.start + text[found.start..].chars().next().map_or(1, char::len_utf8);
        }
    }

    /// Mentions a user by the `@username` token (the `@` is added when missing).
    pub fn mention_user(&mut self, user_id: UserId, username: &str) -> Result<&mut Self> {
        let name = username.strip_prefix('@').unwrap_or(username);
        let range = self.locate(Kind::Mention, &format!("@{name}"))?;
        self.mentions.push(user_mention(user_id, name, range));
        Ok(self)
    }

    /// Mentions a role by the `@rolename` token (the `@` is added when missing).
    pub fn mention_role(&mut self, role_id: i64, rolename: &str) -> Result<&mut Self> {
        let name = rolename.strip_prefix('@').unwrap_or(rolename);
        let range = self.locate(Kind::Mention, &format!("@{name}"))?;
        self.mentions.push(role_mention(role_id, name, range));
        Ok(self)
    }

    /// Links a channel by the `#name` token (the `#` is added when missing).
    pub fn hashtag(&mut self, channel_id: ChannelId, name: &str) -> Result<&mut Self> {
        let name = name.strip_prefix('#').unwrap_or(name);
        let r = self.locate(Kind::Hashtag, &format!("#{name}"))?;
        push(
            &mut self.content.hashtags,
            HashtagOnMessage {
                channel_id,
                s: r.s,
                e: r.e,
            },
        );
        Ok(self)
    }

    /// Marks a custom emoji at the exact `token` (for example `:smile:`).
    pub fn emoji(&mut self, emoji_id: impl Into<String>, token: &str) -> Result<&mut Self> {
        let r = self.locate(Kind::Emoji, token)?;
        push(
            &mut self.content.emojis,
            EmojiOnMessage {
                emojiid: emoji_id.into(),
                s: r.s,
                e: r.e,
            },
        );
        Ok(self)
    }

    /// Marks a markdown range covering the exact `token` (markers included).
    pub fn markdown(&mut self, kind: MarkdownType, token: &str) -> Result<&mut Self> {
        let r = self.locate(Kind::Markdown, token)?;
        push(
            &mut self.content.markdown,
            MarkdownOnMessage {
                kind: Some(kind),
                s: r.s,
                e: r.e,
            },
        );
        Ok(self)
    }

    /// Marks a link covering the exact `token`.
    pub fn link(&mut self, token: &str) -> Result<&mut Self> {
        let r = self.locate(Kind::Link, token)?;
        push(&mut self.content.links, r);
        Ok(self)
    }

    /// Marks a voice-room link covering the exact `token`.
    pub fn voice_link(&mut self, token: &str) -> Result<&mut Self> {
        let r = self.locate(Kind::VoiceLink, token)?;
        push(&mut self.content.voice_links, r);
        Ok(self)
    }

    /// The content (text and entity ranges) and the mentions.
    #[must_use]
    pub fn into_parts(self) -> (ChannelMessageContent, Vec<MessageMention>) {
        (self.content, self.mentions)
    }
}

fn push<T>(slot: &mut Option<Vec<T>>, item: T) {
    slot.get_or_insert_with(Vec::new).push(item);
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn ends_on_boundary(text: &str, token: &str, end: usize) -> bool {
    let last_is_word = token.chars().next_back().is_some_and(is_word);
    let next_is_word = text[end..].chars().next().is_some_and(is_word);
    !(last_is_word && next_is_word)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_names_do_not_collide() {
        let mut rt = RichText::new("@Anna and @An");
        rt.mention_user(UserId(1), "An").unwrap();
        assert_eq!((rt.mentions()[0].s, rt.mentions()[0].e), (10, 13));
    }

    #[test]
    fn repeated_names_take_successive_occurrences() {
        let mut rt = RichText::new("@Bo @Bo");
        rt.mention_user(UserId(1), "Bo").unwrap();
        rt.mention_user(UserId(1), "Bo").unwrap();
        assert!(rt.mention_user(UserId(1), "Bo").is_err());
        let s: Vec<_> = rt.mentions().iter().map(|m| m.s).collect();
        assert_eq!(s, [0, 4]);
    }

    #[test]
    fn utf16_range_rejects_non_boundaries() {
        assert!(utf16_range("😀", 1..4).is_err());
        assert!(utf16_range("ab", 1..9).is_err());
    }
}
