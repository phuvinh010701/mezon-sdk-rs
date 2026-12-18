//! Typed RPC wrappers against the mock gateway: golden request fields and decoded responses.
#![allow(
    clippy::pedantic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    dead_code,
    unreachable_pub
)]

mod support;

use std::sync::{Arc, Mutex};

use mezon_protocol::api::{
    ChannelDescList, ChannelDescription, ClanDesc, ClanDescList, ClanEmoji, ClanSticker,
    CreateChannelDescRequest, DefaultNotificationCategory, EmojiListedResponse,
    ListChannelDescsRequest, ListChannelDetailRequest, ListChannelUsersRequest,
    ListClanDescRequest, ListQuickMenuAccessRequest, NotificationChannel, NotificationClan,
    NotificationSetting, NotificationUserChannel, QuickMenuAccess, QuickMenuAccessList, Role,
    RoleList, RoleListEventRequest, RoleListEventResponse, StickerListedResponse,
    UpdateRoleRequest, VoiceChannelUser, VoiceChannelUserList,
};
use mezon_protocol::rtapi::envelope::Message as Msg;
use mezon_protocol::rtapi::{CheckNameExistedEvent, Envelope};
use mezon_sdk::message::ChannelType;
use mezon_sdk::rpc::{ChannelQuery, MAX_PAGES};
use mezon_sdk::{ChannelId, ClanId, Client, Error, UserId};
use prost::Message as _;
use support::{Gateway, raw_frame};

/// (api name, api index, request body) of every API call the mock saw.
type Seen = Arc<Mutex<Vec<(String, i32, Vec<u8>)>>>;
/// Answers an API call with a body, or an error code.
type Api = Arc<dyn Fn(&str, &[u8]) -> Result<Vec<u8>, u16> + Send + Sync>;

fn reply(e: &Envelope, m: Msg) -> Vec<u8> {
    Envelope {
        cid: e.cid,
        message: Some(m),
    }
    .encode_to_vec()
}

/// A gateway answering API requests with `api` (plus joins, name checks and pings), connected.
async fn setup(api: Api) -> (Gateway, Client, Seen) {
    let gw = Gateway::start().await;
    let seen: Seen = Arc::default();
    let s2 = seen.clone();
    gw.ws
        .set_responder(Arc::new(move |e: &Envelope| match &e.message {
            Some(Msg::ApiRequestEvent(r)) => {
                s2.lock()
                    .unwrap()
                    .push((r.api_name.clone(), r.api_index, r.body.to_vec()));
                let cid = u16::try_from(e.cid).unwrap();
                match api(&r.api_name, &r.body) {
                    Ok(body) => vec![raw_frame(cid, 0xFF, &body)],
                    Err(code) => vec![raw_frame(cid, (u32::from(code) << 16) | 0xFF, b"denied")],
                }
            }
            Some(Msg::ChannelJoin(j)) => vec![reply(e, Msg::ChannelJoin(*j))],
            Some(Msg::CheckNameExistedEvent(c)) => vec![reply(
                e,
                Msg::CheckNameExistedEvent(CheckNameExistedEvent {
                    exist: c.name == "taken",
                    ..c.clone()
                }),
            )],
            Some(Msg::Ping(_)) => vec![reply(e, Msg::Pong(Default::default()))],
            _ => vec![],
        }));
    let c = gw.client();
    c.connect().await.unwrap();
    (gw, c, seen)
}

fn calls(seen: &Seen) -> Vec<(String, i32, Vec<u8>)> {
    seen.lock().unwrap().clone()
}

#[tokio::test]
async fn list_clans_sends_an_empty_request_and_decodes_the_list() {
    let (_gw, c, seen) = setup(Arc::new(|name, _| {
        assert_eq!(name, "ListClanDescs");
        Ok(ClanDescList {
            clandesc: vec![
                ClanDesc {
                    clan_id: 1,
                    clan_name: "a".into(),
                    ..Default::default()
                },
                ClanDesc {
                    clan_id: 2,
                    clan_name: "b".into(),
                    ..Default::default()
                },
            ],
        }
        .encode_to_vec())
    }))
    .await;
    let clans = c.list_clans().await.unwrap();
    assert_eq!(clans.iter().map(|c| c.clan_id).collect::<Vec<_>>(), [1, 2]);
    let seen = calls(&seen);
    assert_eq!((seen[0].0.as_str(), seen[0].1), ("ListClanDescs", 2));
    assert_eq!(
        ListClanDescRequest::decode(&seen[0].2[..]).unwrap(),
        ListClanDescRequest::default()
    );
    c.shutdown().await;
}

#[tokio::test]
async fn list_channels_encodes_the_query() {
    let (_gw, c, seen) = setup(Arc::new(|_, _| {
        Ok(ChannelDescList {
            // The live gateway answers with every type, whatever was asked for.
            channeldesc: [(9, 1), (10, 10)]
                .map(|(channel_id, r#type)| ChannelDescription {
                    channel_id,
                    r#type,
                    ..Default::default()
                })
                .to_vec(),
        }
        .encode_to_vec())
    }))
    .await;
    let list = c
        .list_channels(
            ChannelQuery::clan(ClanId(7))
                .channel_type(ChannelType::Channel)
                .limit(50),
        )
        .await
        .unwrap();
    assert_eq!(list.iter().map(|d| d.channel_id).collect::<Vec<_>>(), [9]);
    let seen = calls(&seen);
    assert_eq!((seen[0].0.as_str(), seen[0].1), ("ListChannelDescs", 0));
    let req = ListChannelDescsRequest::decode(&seen[0].2[..]).unwrap();
    assert_eq!((req.clan_id, req.channel_type, req.limit), (7, 1, 50));
    c.shutdown().await;
}

#[tokio::test]
async fn create_dm_channel_creates_a_private_dm_then_joins_it() {
    let (gw, c, seen) = setup(Arc::new(|name, _| {
        assert_eq!(name, "CreateChannelDesc");
        Ok(ChannelDescription {
            channel_id: 900,
            r#type: 3,
            user_ids: vec![42],
            ..Default::default()
        }
        .encode_to_vec())
    }))
    .await;
    let desc = c.create_dm_channel(UserId(42)).await.unwrap();
    assert_eq!(desc.channel_id, 900);
    let seen = calls(&seen);
    assert_eq!(seen[0].1, 66);
    let req = CreateChannelDescRequest::decode(&seen[0].2[..]).unwrap();
    assert_eq!(
        req,
        CreateChannelDescRequest {
            r#type: 3,
            channel_private: 1,
            user_ids: vec![42],
            ..Default::default()
        }
    );
    // the join follows the create
    let mut join = None;
    while join.is_none() {
        if let Some(Msg::ChannelJoin(j)) = gw.ws.next_request().await.message {
            join = Some(j);
        }
    }
    let j = join.unwrap();
    assert_eq!(
        (j.clan_id, j.channel_id, j.channel_type, j.is_public),
        (0, 900, 3, false)
    );
    let err = c.create_dm_channel(UserId(0)).await.unwrap_err();
    assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
    c.shutdown().await;
}

#[tokio::test]
async fn channel_detail_and_voice_users() {
    let (_gw, c, seen) = setup(Arc::new(|name, _| match name {
        "ListChannelDetail" => Ok(ChannelDescription {
            channel_id: 5,
            channel_label: "gen".into(),
            ..Default::default()
        }
        .encode_to_vec()),
        "ListChannelVoiceUsers" => Ok(VoiceChannelUserList {
            voice_channel_users: vec![VoiceChannelUser {
                channel_id: 6,
                user_ids: vec!["1".into()],
                ..Default::default()
            }],
        }
        .encode_to_vec()),
        other => panic!("{other}"),
    }))
    .await;
    assert_eq!(
        c.channel_detail(ChannelId(5)).await.unwrap().channel_label,
        "gen"
    );
    let users = c
        .list_channel_voice_users(
            ClanId(3),
            Some((ChannelId(6), ChannelType::MezonVoice)),
            500,
        )
        .await
        .unwrap();
    assert_eq!(users[0].channel_id, 6);
    for bad in [0, 501] {
        assert!(matches!(
            c.list_channel_voice_users(ClanId(3), None, bad).await,
            Err(Error::InvalidInput(_))
        ));
    }
    assert!(matches!(
        c.channel_detail(ChannelId(0)).await,
        Err(Error::InvalidInput(_))
    ));
    let seen = calls(&seen);
    assert_eq!(seen.len(), 2, "invalid input never reaches the wire");
    assert_eq!(seen[0].1, 39);
    assert_eq!(
        ListChannelDetailRequest::decode(&seen[0].2[..])
            .unwrap()
            .channel_id,
        5
    );
    assert_eq!(seen[1].1, 44);
    let req = ListChannelUsersRequest::decode(&seen[1].2[..]).unwrap();
    assert_eq!(
        (req.clan_id, req.channel_id, req.channel_type, req.limit),
        (3, 6, 10, 500)
    );
    c.shutdown().await;
}

#[tokio::test]
async fn update_role_accepts_an_empty_reply() {
    let (_gw, c, seen) = setup(Arc::new(|_, _| Ok(vec![]))).await;
    let req = UpdateRoleRequest {
        role_id: 11,
        clan_id: 3,
        title: Some("mods".into()),
        add_user_ids: vec![5],
        ..Default::default()
    };
    c.update_role(&req).await.unwrap();
    assert!(matches!(
        c.update_role(&UpdateRoleRequest::default()).await,
        Err(Error::InvalidInput(_))
    ));
    let seen = calls(&seen);
    assert_eq!((seen.len(), seen[0].1), (1, 114));
    assert_eq!(UpdateRoleRequest::decode(&seen[0].2[..]).unwrap(), req);
    c.shutdown().await;
}

fn role_page(cursor: &str, ids: &[i64]) -> Vec<u8> {
    RoleListEventResponse {
        cursor: cursor.into(),
        roles: Some(RoleList {
            roles: ids
                .iter()
                .map(|&id| Role {
                    id,
                    ..Default::default()
                })
                .collect(),
            max_level_permission: 0,
        }),
        ..Default::default()
    }
    .encode_to_vec()
}

#[tokio::test]
async fn list_roles_follows_the_cursor_until_it_is_empty() {
    let (_gw, c, seen) = setup(Arc::new(|_, body| {
        let req = RoleListEventRequest::decode(body).unwrap();
        assert_eq!(req.clan_id, 3);
        Ok(match req.cursor.as_str() {
            "" => role_page("p2", &[1, 2]),
            "p2" => role_page("", &[3]),
            other => panic!("cursor {other}"),
        })
    }))
    .await;
    let roles = c.list_roles(ClanId(3)).await.unwrap();
    assert_eq!(roles.iter().map(|r| r.id).collect::<Vec<_>>(), [1, 2, 3]);
    assert!(
        calls(&seen)
            .iter()
            .all(|(n, i, _)| n == "ListRoles" && *i == 4)
    );
    assert_eq!(calls(&seen).len(), 2);
    c.shutdown().await;
}

#[tokio::test]
async fn list_roles_is_bounded_and_stops_on_a_repeated_cursor() {
    let (_gw, c, seen) = setup(Arc::new(|_, body| {
        let req = RoleListEventRequest::decode(body).unwrap();
        Ok(if req.clan_id == 1 {
            role_page(&format!("{}x", req.cursor), &[1]) // never ends
        } else {
            role_page("same", &[2]) // repeats its cursor
        })
    }))
    .await;
    let err = c.list_roles(ClanId(1)).await.unwrap_err();
    assert!(matches!(err, Error::Protocol(_)), "{err:?}");
    assert_eq!(calls(&seen).len(), MAX_PAGES);
    assert_eq!(c.list_roles(ClanId(2)).await.unwrap().len(), 2);
    assert_eq!(calls(&seen).len(), MAX_PAGES + 2);
    c.shutdown().await;
}

#[tokio::test]
async fn quick_menu_access_defaults_to_this_bot() {
    let (_gw, c, seen) = setup(Arc::new(|name, _| match name {
        "ListQuickMenuAccess" => Ok(QuickMenuAccessList {
            list_menus: vec![QuickMenuAccess {
                id: 8,
                menu_name: "m".into(),
                ..Default::default()
            }],
        }
        .encode_to_vec()),
        _ => Ok(vec![]),
    }))
    .await;
    let sent = c
        .add_quick_menu_access(QuickMenuAccess {
            clan_id: 3,
            menu_name: "deploy".into(),
            action_msg: "/deploy".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(sent.id > 0);
    assert_eq!((sent.bot_id, sent.menu_type), (1234, 1));
    c.delete_quick_menu_access(QuickMenuAccess {
        id: sent.id,
        ..Default::default()
    })
    .await
    .unwrap();
    let list = c.list_quick_menu_access(ChannelId(4), 1).await.unwrap();
    assert_eq!(list[0].id, 8);
    let seen = calls(&seen);
    assert_eq!(seen.iter().map(|s| s.1).collect::<Vec<_>>(), [177, 176, 12]);
    assert_eq!(QuickMenuAccess::decode(&seen[0].2[..]).unwrap(), sent);
    let del = QuickMenuAccess::decode(&seen[1].2[..]).unwrap();
    assert_eq!((del.id, del.bot_id), (sent.id, 1234));
    let list_req = ListQuickMenuAccessRequest::decode(&seen[2].2[..]).unwrap();
    assert_eq!(
        (list_req.bot_id, list_req.channel_id, list_req.menu_type),
        (1234, 4, 1)
    );
    c.shutdown().await;
}

#[tokio::test]
async fn check_duplicate_clan_name_uses_the_realtime_event() {
    let (gw, c, _seen) = setup(Arc::new(|n, _| panic!("{n}"))).await;
    assert!(c.check_duplicate_clan_name("taken").await.unwrap());
    let mut req = None;
    while req.is_none() {
        if let Some(Msg::CheckNameExistedEvent(e)) = gw.ws.next_request().await.message {
            req = Some(e);
        }
    }
    assert_eq!(req.unwrap().name, "taken");
    assert!(!c.check_duplicate_clan_name("free").await.unwrap());
    c.shutdown().await;
}

#[tokio::test]
async fn emojis_stickers_and_user_channels_replace_the_dead_socket_queries() {
    let (_gw, c, seen) = setup(Arc::new(|name, body| {
        assert!(body.is_empty(), "{name} takes no body");
        Ok(match name {
            "GetListEmojisByUserId" => EmojiListedResponse {
                emoji_list: vec![
                    ClanEmoji {
                        id: 1,
                        clan_id: 3,
                        ..Default::default()
                    },
                    ClanEmoji {
                        id: 2,
                        clan_id: 4,
                        ..Default::default()
                    },
                ],
            }
            .encode_to_vec(),
            "GetListStickersByUserId" => StickerListedResponse {
                stickers: vec![
                    ClanSticker {
                        id: 5,
                        clan_id: 3,
                        ..Default::default()
                    },
                    ClanSticker {
                        id: 6,
                        clan_id: 4,
                        ..Default::default()
                    },
                ],
            }
            .encode_to_vec(),
            "ListChannelByUserId" => ChannelDescList {
                channeldesc: vec![ChannelDescription {
                    channel_id: 77,
                    ..Default::default()
                }],
            }
            .encode_to_vec(),
            other => panic!("{other}"),
        })
    }))
    .await;
    let ids = |v: Vec<ClanEmoji>| v.into_iter().map(|e| e.id).collect::<Vec<_>>();
    assert_eq!(ids(c.list_emojis(Some(ClanId(3))).await.unwrap()), [1]);
    assert_eq!(ids(c.list_emojis(None).await.unwrap()), [1, 2]);
    let st = c.list_stickers(Some(ClanId(4))).await.unwrap();
    assert_eq!(st.iter().map(|s| s.id).collect::<Vec<_>>(), [6]);
    assert_eq!(c.list_channels_by_user().await.unwrap()[0].channel_id, 77);
    let seen = calls(&seen);
    assert_eq!(
        seen.iter().map(|s| s.1).collect::<Vec<_>>(),
        [16, 16, 25, 32]
    );
    c.shutdown().await;
}

#[tokio::test]
async fn notification_settings() {
    let (_gw, c, seen) = setup(Arc::new(|name, _| {
        Ok(match name {
            "GetNotificationChannel" | "GetNotificationCategory" => NotificationUserChannel {
                id: 1,
                notification_setting_type: 2,
                ..Default::default()
            }
            .encode_to_vec(),
            "GetNotificationClan" => NotificationSetting {
                id: 3,
                notification_setting_type: 1,
            }
            .encode_to_vec(),
            other => panic!("{other}"),
        })
    }))
    .await;
    assert_eq!(
        c.notification_channel_setting(ChannelId(5))
            .await
            .unwrap()
            .notification_setting_type,
        2
    );
    assert_eq!(c.notification_category_setting(6).await.unwrap().id, 1);
    assert_eq!(c.notification_clan_setting(ClanId(7)).await.unwrap().id, 3);
    let seen = calls(&seen);
    assert_eq!(seen.iter().map(|s| s.1).collect::<Vec<_>>(), [13, 204, 9]);
    assert_eq!(
        NotificationChannel::decode(&seen[0].2[..])
            .unwrap()
            .channel_id,
        5
    );
    assert_eq!(
        DefaultNotificationCategory::decode(&seen[1].2[..])
            .unwrap()
            .category_id,
        6
    );
    assert_eq!(NotificationClan::decode(&seen[2].2[..]).unwrap().clan_id, 7);
    c.shutdown().await;
}

#[tokio::test]
async fn server_error_codes_and_garbage_bodies_are_typed_errors() {
    let (_gw, c, _seen) = setup(Arc::new(|name, _| match name {
        "ListClanDescs" => Err(403),
        _ => Ok(vec![0xFF, 0xFF, 0xFF]),
    }))
    .await;
    let err = c.list_clans().await.unwrap_err();
    assert!(matches!(err, Error::Server { code: 403, .. }), "{err:?}");
    let err = c.channel_detail(ChannelId(1)).await.unwrap_err();
    assert!(matches!(err, Error::Protocol(_)), "{err:?}");
    c.shutdown().await;
}

#[tokio::test]
async fn rpcs_need_a_connection() {
    let gw = Gateway::start().await;
    let c = gw.client();
    assert!(matches!(c.list_clans().await, Err(Error::Disconnected)));
}
