//! Realtime payloads built from `OutgoingMessage` (docs/research/messages.md §3, §4, §6).

use mezon_sdk::message::{
    AttachmentBuilder, ChannelMessageContent, ChannelType, MessageCode, MessageTarget,
    OutgoingMessage, ReferenceBuilder, RichText, StreamMode, ephemeral_delete, remove_message,
};
use mezon_sdk::protocol::rtapi::ChannelMessageSend;
use mezon_sdk::{ChannelId, ClanId, ErrorKind, MessageId, UserId};
use prost::Message as _;
use std::fmt::Write as _;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn channel() -> MessageTarget {
    MessageTarget::new(
        ClanId(1_779_484_504_377_790_001),
        ChannelId(1_779_484_504_377_790_002),
        StreamMode::Channel,
        true,
    )
}

#[test]
fn example_9_protobuf_golden() {
    let mut text = RichText::new("@Alice hi");
    text.mention_user(UserId(1_779_484_504_377_790_464), "Alice")
        .unwrap();
    let send = OutgoingMessage::from(text).to_send(&channel()).unwrap();
    let mention = hex(&send.mentions[0].encode_to_vec());
    assert_eq!(mention, "1080a080b6a8f7ffd8181a05416c6963654006");
    let bytes = send.encode_to_vec();
    assert_eq!(
        hex(&bytes),
        "08b19c80b6a8f7ffd81810b29c80b6a8f7ffd8181a117b2274223a2240416c696365206869227d22131080a080b6a8f7ffd8181a05416c696365400638025801"
    );
    assert_eq!(ChannelMessageSend::decode(bytes.as_slice()).unwrap(), send);
}

#[test]
fn example_7_mention_everyone() {
    let send = OutgoingMessage::text("@here hello")
        .mention_everyone(true)
        .to_send(&channel())
        .unwrap();
    assert_eq!(send.content, r#"{"t":"@here hello"}"#);
    assert!(send.mention_everyone && send.mentions.is_empty());
}

#[test]
fn send_carries_every_field() {
    let attachment = AttachmentBuilder::new("https://x/a.png")
        .filename("a.png")
        .build()
        .unwrap();
    let reference = ReferenceBuilder::reply_to(MessageId(5), UserId(6))
        .content(&ChannelMessageContent::text("hi"))
        .unwrap()
        .build()
        .unwrap();
    let send = OutgoingMessage::text("ok")
        .attachment(attachment.clone())
        .reference(reference.clone())
        .anonymous(true)
        .avatar("https://x/me.png")
        .code(MessageCode(3))
        .topic(MessageId(77))
        .to_send(&channel())
        .unwrap();
    assert_eq!(send.attachments, [attachment]);
    assert_eq!(send.references[0].content, r#"{"t":"hi"}"#);
    assert_eq!(send.references, [reference]);
    assert!(send.anonymous_message && send.is_public);
    assert_eq!(
        (
            send.avatar.as_str(),
            send.code,
            send.topic_id,
            send.mode,
            send.id
        ),
        ("https://x/me.png", 3, 77, 2, 0)
    );
}

#[test]
fn validation() {
    let bad = MessageTarget::new(ClanId(1), ChannelId(0), StreamMode::Channel, true);
    assert_eq!(
        OutgoingMessage::text("x").to_send(&bad).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    let long = OutgoingMessage::text("x".repeat(4000));
    assert!(long.to_send(&channel()).is_err());
    assert!(
        long.clone()
            .max_content_units(10_000)
            .to_send(&channel())
            .is_ok()
    );
    assert!(
        OutgoingMessage::text("x")
            .to_update(&channel(), MessageId(0), 0)
            .is_err()
    );
    assert!(
        OutgoingMessage::text("x")
            .to_ephemeral(&channel(), &[])
            .is_err()
    );
    assert!(
        OutgoingMessage::text("x")
            .to_ephemeral(&channel(), &[UserId(0)])
            .is_err()
    );
    assert!(remove_message(&channel(), MessageId(0), None, false).is_err());
    assert!(
        MessageTarget::from_channel_type(ClanId(1), ChannelId(2), ChannelType::Forum, true)
            .is_err()
    );
}

#[test]
fn dm_target_uses_clan_zero() {
    let send = OutgoingMessage::text("hi")
        .to_send(&MessageTarget::dm(ChannelId(9)))
        .unwrap();
    assert_eq!(
        (send.clan_id, send.channel_id, send.mode, send.is_public),
        (0, 9, 4, false)
    );
}

#[test]
fn update_payload() {
    let u = OutgoingMessage::text("edited")
        .topic(MessageId(8))
        .to_update(&channel(), MessageId(3), 1_700_000_000)
        .unwrap();
    assert_eq!(u.content, r#"{"t":"edited"}"#);
    assert_eq!(
        (u.message_id, u.topic_id, u.create_time_seconds, u.mode),
        (3, 8, 1_700_000_000, 2)
    );
    assert!(u.is_update_msg_topic && u.is_public && !u.hide_editted);
    let plain = OutgoingMessage::text("e")
        .to_update(&channel(), MessageId(3), 0)
        .unwrap();
    assert!(!plain.is_update_msg_topic);
}

#[test]
fn ephemeral_send_update_delete() {
    let receivers = [UserId(10), UserId(11)];
    let e = OutgoingMessage::text("only you")
        .to_ephemeral(&channel(), &receivers)
        .unwrap();
    assert_eq!(e.receiver_ids, [10, 11]);
    let m = e.message.unwrap();
    assert_eq!((m.code, m.id), (12, 0));

    let u = OutgoingMessage::text("v2")
        .to_ephemeral_update(&channel(), MessageId(55), &receivers)
        .unwrap();
    let m = u.message.unwrap();
    assert_eq!((m.code, m.id), (14, 55));

    let d = ephemeral_delete(&channel(), MessageId(55), &receivers).unwrap();
    let m = d.message.unwrap();
    assert_eq!(
        (m.code, m.id, m.content.as_str()),
        (15, 55, r#"{"t":"deleteEphemeral"}"#)
    );
    assert!(m.mentions.is_empty() && m.attachments.is_empty() && m.references.is_empty());
}

#[test]
fn remove_payload() {
    let r = remove_message(&channel(), MessageId(4), Some(MessageId(9)), true).unwrap();
    assert_eq!((r.message_id, r.topic_id, r.mode), (4, 9, 2));
    assert!(r.has_attachment && r.is_public);
}

#[test]
fn mode_mapping() {
    let cases = [
        (ChannelType::Dm, Some(4)),
        (ChannelType::Group, Some(3)),
        (ChannelType::Channel, Some(2)),
        (ChannelType::App, Some(2)),
        (ChannelType::MezonVoice, Some(2)),
        (ChannelType::Thread, Some(6)),
        (ChannelType::GmeetVoice, None),
    ];
    for (t, mode) in cases {
        assert_eq!(t.stream_mode().map(StreamMode::as_i32), mode, "{t:?}");
        assert_eq!(ChannelType::from_i32(t.as_i32()), Some(t));
    }
    assert_eq!(StreamMode::Thread.channel_type(), ChannelType::Thread);
    assert_eq!(StreamMode::from_i32(5), Some(StreamMode::Clan));
}
