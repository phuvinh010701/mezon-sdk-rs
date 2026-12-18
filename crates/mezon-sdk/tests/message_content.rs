//! `ChannelMessageContent` JSON (docs/research/messages.md §2, §4).

use mezon_sdk::ChannelId;
use mezon_sdk::message::{ChannelMessageContent, HashtagOnMessage, MarkdownType};

#[test]
fn example_1_plain() {
    assert_eq!(
        ChannelMessageContent::text("hello").to_json().unwrap(),
        r#"{"t":"hello"}"#
    );
    assert_eq!(ChannelMessageContent::default().to_json().unwrap(), "{}");
}

#[test]
fn hashtag_accepts_legacy_key_and_numeric_ids() {
    let c = ChannelMessageContent::from_json(
        r##"{"t":"#a","hg":[{"channelid":123,"s":0,"e":2}],"ej":[{"emojiid":456,"s":0,"e":1}]}"##,
    )
    .unwrap();
    assert_eq!(
        c.hashtags.as_ref().unwrap()[0],
        HashtagOnMessage {
            channel_id: ChannelId(123),
            s: 0,
            e: 2
        }
    );
    assert_eq!(c.emojis.as_ref().unwrap()[0].emojiid, "456");
    assert_eq!(
        c.to_json().unwrap(),
        r##"{"t":"#a","hg":[{"channelId":"123","s":0,"e":2}],"ej":[{"emojiid":"456","s":0,"e":1}]}"##
    );
}

#[test]
fn unknown_keys_and_markdown_types_round_trip() {
    let json = r#"{"t":"x","mk":[{"type":"lk_ogp","s":0,"e":1},{"type":"new","s":0,"e":1}],"cvtt":{"a":1},"isCard":true}"#;
    let c = ChannelMessageContent::from_json(json).unwrap();
    let mk = c.markdown.as_ref().unwrap();
    assert_eq!(mk[0].kind, Some(MarkdownType::LinkOgp));
    assert_eq!(mk[1].kind, Some(MarkdownType::Other("new".into())));
    assert_eq!(c.to_json().unwrap(), json);
}

#[test]
fn received_components_and_embeds_round_trip() {
    let json = r##"{"t":"x","embed":[{"color":"#fff","title":"T","fields":[{"name":"n","value":"v","inputs":{"id":"r","type":5,"component":[{"label":"a","value":"1"}],"max_options":2}}],"canvas":1}],"components":[{"components":[{"id":"b","type":1,"component":{"label":"B","style":1,"disable":true}}]}]}"##;
    let c = ChannelMessageContent::from_json(json).unwrap();
    assert_eq!(c.to_json().unwrap(), json);
}

#[test]
fn invalid_json_is_a_protocol_error() {
    let err = ChannelMessageContent::from_json("{").unwrap_err();
    assert_eq!(err.kind(), mezon_sdk::ErrorKind::Protocol);
}
