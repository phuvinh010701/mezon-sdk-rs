//! Interactive JSON snapshots (docs/research/messages.md §4 examples 6 and 10, §5).

use mezon_sdk::message::ChannelMessageContent;
use mezon_sdk::message::interactive::{
    AnimationConfig, ButtonBuilder, ButtonProps, ButtonStyle, InputOptions, InteractiveBuilder,
    RadioOption, SelectOption,
};

fn fixed() -> InteractiveBuilder {
    InteractiveBuilder::new()
        .color("#3498DB")
        .timestamp_str("2026-12-18T02:00:00.000Z")
}

const FOOTER: &str = r#""footer":{"text":"Powered by Mezon","icon_url":"https://cdn.mezon.vn/1837043892743049216/1840654271217930240/1827994776956309500/857_0246x0w.webp"}"#;

#[test]
fn example_6_buttons() {
    let row = ButtonBuilder::new()
        .add_button("btn1", "Click Me", ButtonStyle::PRIMARY)
        .add_button("btn2", "Danger", ButtonStyle::DANGER)
        .into_row();
    let json = ChannelMessageContent::text("Pick")
        .with_row(row)
        .to_json()
        .unwrap();
    assert_eq!(
        json,
        r#"{"t":"Pick","components":[{"components":[{"id":"btn1","type":1,"component":{"label":"Click Me","style":1}},{"id":"btn2","type":1,"component":{"label":"Danger","style":4}}]}]}"#
    );
}

#[test]
fn button_url_and_disable() {
    let b = ButtonBuilder::new()
        .add_link_button("l", "Go", "https://mezon.ai")
        .add_button_props(
            "d",
            ButtonProps::new("No", ButtonStyle::SECONDARY).disabled(true),
        )
        .add_button_props(
            "e",
            ButtonProps::new("Yes", ButtonStyle::SUCCESS).disabled(false),
        )
        .build();
    assert_eq!(
        serde_json::to_string(&b).unwrap(),
        r#"[{"id":"l","type":1,"component":{"label":"Go","style":5,"url":"https://mezon.ai"}},{"id":"d","type":1,"component":{"label":"No","style":2,"disable":true}},{"id":"e","type":1,"component":{"label":"Yes","style":3}}]"#
    );
    assert_eq!(
        ButtonBuilder::new()
            .add_button("a", "A", ButtonStyle::PRIMARY)
            .clear()
            .build(),
        []
    );
}

#[test]
fn example_10_embed() {
    let embed = fixed()
        .title("T")
        .description("D")
        .field("N", "V", true)
        .build();
    let json = ChannelMessageContent::default()
        .with_embed(embed)
        .to_json()
        .unwrap();
    assert_eq!(
        json,
        format!(
            r##"{{"embed":[{{"color":"#3498DB","title":"T","fields":[{{"name":"N","value":"V","inline":true}}],"timestamp":"2026-12-18T02:00:00.000Z",{FOOTER},"description":"D"}}]}}"##
        )
    );
}

#[test]
fn embed_setters() {
    let embed = fixed()
        .url("https://u")
        .author("A", Some("https://i"), None)
        .thumbnail("https://t")
        .image("https://img", Some("100px"), None)
        .footer("F", None)
        .build();
    assert_eq!(
        serde_json::to_string(&embed).unwrap(),
        r##"{"color":"#3498DB","fields":[],"timestamp":"2026-12-18T02:00:00.000Z","footer":{"text":"F"},"author":{"name":"A","icon_url":"https://i"},"thumbnail":{"url":"https://t"},"image":{"url":"https://img","width":"100px","height":"auto"},"url":"https://u"}"##
    );
}

#[test]
fn form_fields_match_ts_shapes() {
    let embed = fixed()
        .input_field("email", "Email", Some("you@x"), InputOptions::new(), None)
        .input_field(
            "age",
            "Age",
            None,
            InputOptions::new()
                .default_value(18)
                .input_type("number")
                .textarea(true),
            Some("years"),
        )
        .select_field(
            "size",
            "Size",
            vec![SelectOption::new("L", "l"), SelectOption::new("S", "s")],
            Some(SelectOption::new("S", "s")),
            None,
        )
        .radio_field(
            "r",
            "Pick",
            vec![
                RadioOption::new("a", "1"),
                RadioOption {
                    name: Some("g".into()),
                    ..RadioOption::new("b", "2")
                },
            ],
            None,
            Some(2),
        )
        .radio_field("r1", "One", vec![RadioOption::new("a", "1")], None, None)
        .date_picker_field("d", "When", Some("date"))
        .animation(
            "an",
            AnimationConfig {
                url_image: "i".into(),
                url_position: "p".into(),
                pool: vec!["f1".into()],
                repeat: Some(3),
                duration: None,
            },
            None,
            None,
        )
        .build();
    let fields: Vec<String> = embed
        .fields
        .unwrap()
        .iter()
        .map(|f| serde_json::to_string(f).unwrap())
        .collect();
    assert_eq!(
        fields,
        [
            r#"{"name":"Email","value":"","inputs":{"id":"email","type":3,"component":{"id":"email-component","placeholder":"you@x","defaultValue":"","type":"text","textarea":false}}}"#,
            r#"{"name":"Age","value":"years","inputs":{"id":"age","type":3,"component":{"id":"age-component","defaultValue":18,"type":"number","textarea":true}}}"#,
            r#"{"name":"Size","value":"","inputs":{"id":"size","type":2,"component":{"options":[{"label":"L","value":"l"},{"label":"S","value":"s"}],"valueSelected":{"label":"S","value":"s"}}}}"#,
            r#"{"name":"Pick","value":"","inputs":{"id":"r","type":5,"component":[{"label":"a","value":"1"},{"label":"b","value":"2","name":"g"}],"max_options":2}}"#,
            r#"{"name":"One","value":"","inputs":{"id":"r1","type":5,"component":[{"label":"a","value":"1"}]}}"#,
            r#"{"name":"When","value":"date","inputs":{"id":"d","type":4,"component":{}}}"#,
            r#"{"name":"","value":"","inputs":{"id":"an","type":6,"component":{"url_image":"i","url_position":"p","pool":["f1"],"repeat":3}}}"#,
        ]
    );
}

#[test]
fn built_embed_round_trips() {
    let embed = fixed()
        .title("T")
        .select_field("s", "S", vec![SelectOption::new("a", "1")], None, None)
        .build();
    let content = ChannelMessageContent::default().with_embed(embed);
    let json = content.to_json().unwrap();
    assert_eq!(ChannelMessageContent::from_json(&json).unwrap(), content);
}
