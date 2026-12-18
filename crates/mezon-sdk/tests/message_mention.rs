//! UTF-16 offset rules (docs/research/messages.md §1.2 and §4).

use mezon_sdk::message::{MarkdownType, RichText, TextRange, find_token, utf16_range, utf16_slice};
use mezon_sdk::{ChannelId, UserId};
use proptest::prelude::*;
use proptest::sample::Index;

fn u(i: i32) -> usize {
    usize::try_from(i).unwrap_or(usize::MAX)
}

fn range_of(text: &str, token: &str) -> TextRange {
    let start = text.find(token).unwrap_or(usize::MAX);
    utf16_range(text, start..start.saturating_add(token.len())).unwrap_or_default()
}

#[test]
fn golden_offset_table() {
    let cases: &[(&str, &str, (i32, i32))] = &[
        ("@Alice hi", "@Alice", (0, 6)),
        ("😀 @Bob hi", "@Bob", (3, 7)),
        ("Hi 👨‍👩‍👧 @An and @Bình!", "@An", (12, 15)),
        ("Hi 👨‍👩‍👧 @An and @Bình!", "@Bình", (20, 25)),
        ("e\u{301} café @Zoë", "@Zoë", (8, 12)),
        ("🇻🇳🇻🇳 #general ok", "#general", (9, 17)),
    ];
    for (text, token, (s, e)) in cases {
        let r = range_of(text, token);
        assert_eq!((r.s, r.e), (*s, *e), "{text:?} / {token:?}");
        assert_eq!(utf16_slice(text, u(*s), u(*e)), Some(*token));
    }
}

#[test]
fn example_2_emoji_before_mention() {
    let mut rt = RichText::new("😀 @Bob hi");
    rt.mention_user(UserId(42), "Bob").unwrap();
    let (content, mentions) = rt.into_parts();
    assert_eq!(content.to_json().unwrap(), r#"{"t":"😀 @Bob hi"}"#);
    let m = &mentions[0];
    assert_eq!(
        (m.user_id, m.username.as_str(), m.s, m.e),
        (42, "Bob", 3, 7)
    );
}

#[test]
fn example_3_zwj_family_multi_mention() {
    let mut rt = RichText::new("Hi 👨‍👩‍👧 @An and @Bình!");
    rt.mention_user(UserId(1), "An")
        .unwrap()
        .mention_user(UserId(2), "@Bình")
        .unwrap();
    let (_, m) = rt.into_parts();
    assert_eq!((m[0].user_id, m[0].s, m[0].e), (1, 12, 15));
    assert_eq!(
        (m[1].user_id, m[1].username.as_str(), m[1].s, m[1].e),
        (2, "Bình", 20, 25)
    );
}

#[test]
fn example_4_flags_and_hashtag() {
    let mut rt = RichText::new("🇻🇳🇻🇳 #general ok");
    rt.hashtag(ChannelId(1_779_484_504_377_790_464), "general")
        .unwrap();
    let (content, _) = rt.into_parts();
    assert_eq!(
        content.to_json().unwrap(),
        r#"{"t":"🇻🇳🇻🇳 #general ok","hg":[{"channelId":"1779484504377790464","s":9,"e":17}]}"#
    );
}

#[test]
fn example_5_hashtag_emoji_markdown() {
    let mut rt = RichText::new("#general :smile: **x**");
    rt.hashtag(ChannelId(1_779_484_504_377_790_464), "#general")
        .unwrap()
        .emoji("1783455465049239552", ":smile:")
        .unwrap()
        .markdown(MarkdownType::Bold, "**x**")
        .unwrap();
    let (content, _) = rt.into_parts();
    assert_eq!(
        content.to_json().unwrap(),
        r##"{"t":"#general :smile: **x**","hg":[{"channelId":"1779484504377790464","s":0,"e":8}],"ej":[{"emojiid":"1783455465049239552","s":9,"e":16}],"mk":[{"type":"b","s":17,"e":22}]}"##
    );
}

#[test]
fn role_mention_sets_rolename() {
    let mut rt = RichText::new("ping @mods now");
    rt.mention_role(77, "mods").unwrap();
    let m = &rt.mentions()[0];
    assert_eq!(
        (m.role_id, m.rolename.as_str(), m.user_id, m.s, m.e),
        (77, "mods", 0, 5, 10)
    );
}

#[test]
fn links_and_voice_links() {
    let mut rt = RichText::new("😀 https://mezon.ai and https://meet.mezon.ai/x");
    rt.link("https://mezon.ai")
        .unwrap()
        .voice_link("https://meet.mezon.ai/x")
        .unwrap();
    let (c, _) = rt.into_parts();
    assert_eq!(c.links.unwrap()[0], TextRange::new(3, 19));
    assert_eq!(c.voice_links.unwrap()[0], TextRange::new(24, 47));
}

#[test]
fn absent_token_is_an_error() {
    let mut rt = RichText::new("hello");
    assert!(rt.mention_user(UserId(1), "Bob").is_err());
    assert!(rt.emoji("1", ":x:").is_err());
    assert!(find_token("hello", "", 0).is_err());
    assert!(find_token("😀", "x", 1).is_err()); // cursor inside a char
}

fn text_strategy() -> impl Strategy<Value = String> {
    prop_oneof![any::<String>(), "[a-zé\u{301}😀👨‍👩‍👧🇻🇳 @#:*]{0,40}",]
}

proptest! {
    #[test]
    fn utf16_slice_inverts_utf16_range(text in text_strategy(), a in any::<Index>(), b in any::<Index>()) {
        let bounds: Vec<usize> = text.char_indices().map(|(i, _)| i).chain([text.len()]).collect();
        let (x, y) = (*a.get(&bounds), *b.get(&bounds));
        let (start, end) = (x.min(y), x.max(y));
        let r = utf16_range(&text, start..end).unwrap();
        prop_assert_eq!(utf16_slice(&text, u(r.s), u(r.e)), Some(&text[start..end]));
        prop_assert_eq!(u(r.s), text[..start].encode_utf16().count());
    }

    #[test]
    fn found_mentions_slice_back_to_the_token(prefix in text_strategy(), name in "[A-Za-zà-ỹ]{1,8}") {
        let text = format!("{prefix} @{name} end");
        let mut rt = RichText::new(text.clone());
        rt.mention_user(UserId(1), &name).unwrap();
        let m = &rt.mentions()[0];
        let token = format!("@{name}");
        prop_assert_eq!(utf16_slice(&text, u(m.s), u(m.e)), Some(token.as_str()));
    }
}
