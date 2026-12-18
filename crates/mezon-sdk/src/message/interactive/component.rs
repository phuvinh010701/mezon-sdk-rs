//! Interactive components: buttons, selects, inputs, radios, date pickers, animations.
//!
//! JSON shapes follow the TypeScript SDK (`interfaces/client.ts`, `ButtonBuilder.ts`, `InteractiveMessage.ts`).
//! Unknown component types and unknown props round-trip unchanged.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

/// Component type (`EMessageComponentType`). Unknown values are representable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ComponentType(pub u8);

impl ComponentType {
    /// Button (1).
    pub const BUTTON: Self = Self(1);
    /// Select / dropdown (2).
    pub const SELECT: Self = Self(2);
    /// Text input (3).
    pub const INPUT: Self = Self(3);
    /// Date picker (4).
    pub const DATEPICKER: Self = Self(4);
    /// Radio group (5).
    pub const RADIO: Self = Self(5);
    /// Animation (6).
    pub const ANIMATION: Self = Self(6);
    /// Grid (7, web client).
    pub const GRID: Self = Self(7);
}

/// Button style (`EButtonMessageStyle`). Unknown values are representable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ButtonStyle(pub u8);

impl ButtonStyle {
    /// Primary (1).
    pub const PRIMARY: Self = Self(1);
    /// Secondary (2).
    pub const SECONDARY: Self = Self(2);
    /// Success (3).
    pub const SUCCESS: Self = Self(3);
    /// Danger (4).
    pub const DANGER: Self = Self(4);
    /// Link (5).
    pub const LINK: Self = Self(5);
}

/// What a select lists (`EMessageSelectType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SelectType(pub u8);

impl SelectType {
    /// Free text options (1).
    pub const TEXT: Self = Self(1);
    /// Users (2).
    pub const USER: Self = Self(2);
    /// Roles (3).
    pub const ROLE: Self = Self(3);
    /// Channels (4).
    pub const CHANNEL: Self = Self(4);
}

/// A row of components (`IMessageActionRow`): `{"components":[…]}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActionRow {
    /// The components, left to right.
    #[serde(default)]
    pub components: Vec<MessageComponent>,
}

impl ActionRow {
    /// A row with the given components.
    #[must_use]
    pub fn new(components: Vec<MessageComponent>) -> Self {
        Self { components }
    }
}

/// One component: `{"id":…,"type":…,"component":{…}}` (plus `max_options` for radio groups in embeds).
///
/// ```
/// use mezon_sdk::message::interactive::{ButtonProps, ButtonStyle, MessageComponent};
///
/// let b = MessageComponent::button("ok", ButtonProps::new("OK", ButtonStyle::SUCCESS));
/// assert_eq!(
///     serde_json::to_string(&b).unwrap_or_default(),
///     r#"{"id":"ok","type":1,"component":{"label":"OK","style":3}}"#
/// );
/// ```
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MessageComponent {
    /// Component id, echoed back in click / selection events.
    pub id: String,
    /// Component type.
    #[serde(rename = "type")]
    pub kind: ComponentType,
    /// Type-specific props.
    pub component: ComponentProps,
    /// Maximum selections of a multi-choice radio group.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_options: Option<u32>,
    /// Keys not modelled above, preserved verbatim.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl MessageComponent {
    fn of(id: impl Into<String>, kind: ComponentType, component: ComponentProps) -> Self {
        Self {
            id: id.into(),
            kind,
            component,
            max_options: None,
            extra: Map::new(),
        }
    }

    /// A button.
    #[must_use]
    pub fn button(id: impl Into<String>, props: ButtonProps) -> Self {
        Self::of(id, ComponentType::BUTTON, ComponentProps::Button(props))
    }

    /// A select / dropdown.
    #[must_use]
    pub fn select(id: impl Into<String>, props: SelectProps) -> Self {
        Self::of(id, ComponentType::SELECT, ComponentProps::Select(props))
    }

    /// A text input.
    #[must_use]
    pub fn input(id: impl Into<String>, props: InputProps) -> Self {
        Self::of(id, ComponentType::INPUT, ComponentProps::Input(props))
    }

    /// A radio group; `max_options` enables multiple choice.
    #[must_use]
    pub fn radio(
        id: impl Into<String>,
        options: Vec<RadioOption>,
        max_options: Option<u32>,
    ) -> Self {
        let mut c = Self::of(id, ComponentType::RADIO, ComponentProps::Radio(options));
        c.max_options = max_options.filter(|n| *n > 0);
        c
    }

    /// A date picker (`component` is `{}`).
    #[must_use]
    pub fn date_picker(id: impl Into<String>) -> Self {
        Self::of(
            id,
            ComponentType::DATEPICKER,
            ComponentProps::DatePicker(Map::new()),
        )
    }

    /// An animation.
    #[must_use]
    pub fn animation(id: impl Into<String>, config: AnimationConfig) -> Self {
        Self::of(
            id,
            ComponentType::ANIMATION,
            ComponentProps::Animation(config),
        )
    }
}

#[derive(Deserialize)]
struct RawComponent {
    #[serde(default)]
    id: String,
    #[serde(rename = "type", default)]
    kind: ComponentType,
    #[serde(default)]
    component: Value,
    #[serde(default)]
    max_options: Option<u32>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl<'de> Deserialize<'de> for MessageComponent {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = RawComponent::deserialize(d)?;
        Ok(Self {
            id: raw.id,
            component: ComponentProps::from_value(raw.kind, raw.component),
            kind: raw.kind,
            max_options: raw.max_options,
            extra: raw.extra,
        })
    }
}

/// Type-specific props, chosen by [`MessageComponent::kind`]. Anything that does not match the expected
/// shape is kept as [`ComponentProps::Other`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum ComponentProps {
    /// Button props.
    Button(ButtonProps),
    /// Select props.
    Select(SelectProps),
    /// Input props.
    Input(InputProps),
    /// Radio options (a JSON array).
    Radio(Vec<RadioOption>),
    /// Date picker props (normally empty).
    DatePicker(Map<String, Value>),
    /// Animation config.
    Animation(AnimationConfig),
    /// Unknown type or unexpected shape.
    Other(Value),
}

impl ComponentProps {
    fn from_value(kind: ComponentType, v: Value) -> Self {
        fn typed<T: serde::de::DeserializeOwned>(v: &Value) -> Option<T> {
            serde_json::from_value(v.clone()).ok()
        }
        let parsed = match kind {
            ComponentType::BUTTON => typed(&v).map(Self::Button),
            ComponentType::SELECT => typed(&v).map(Self::Select),
            ComponentType::INPUT => typed(&v).map(Self::Input),
            ComponentType::RADIO => typed(&v).map(Self::Radio),
            ComponentType::DATEPICKER => typed(&v).map(Self::DatePicker),
            ComponentType::ANIMATION => typed(&v).map(Self::Animation),
            _ => None,
        };
        parsed.unwrap_or(Self::Other(v))
    }
}

/// Button props (`IButtonMessage`): `{"label","style","url"?,"disable"?}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ButtonProps {
    /// Text on the button.
    pub label: String,
    /// Style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<ButtonStyle>,
    /// Target URL for link buttons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Disabled (`disable` on the wire).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disable: Option<bool>,
    /// Keys not modelled above (e.g. the web client's `icon`), preserved verbatim.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ButtonProps {
    /// A button with a label and style.
    #[must_use]
    pub fn new(label: impl Into<String>, style: ButtonStyle) -> Self {
        Self {
            label: label.into(),
            style: Some(style),
            ..Self::default()
        }
    }

    /// Sets the link URL.
    #[must_use]
    pub fn url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }

    /// Disables the button (emitted only when `true`, like the Python SDK).
    #[must_use]
    pub fn disabled(mut self, yes: bool) -> Self {
        self.disable = yes.then_some(true);
        self
    }
}

/// A select option: `{"label","value"}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectOption {
    /// Shown text.
    pub label: String,
    /// Value reported on selection.
    pub value: String,
    /// Keys not modelled above (the web client's `description`, `default`), preserved verbatim.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SelectOption {
    /// An option.
    #[must_use]
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            extra: Map::new(),
        }
    }
}

/// Select props: `{"options":[…],"valueSelected"?:{…}}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SelectProps {
    /// The options.
    #[serde(default)]
    pub options: Vec<SelectOption>,
    /// Pre-selected option.
    #[serde(
        rename = "valueSelected",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub value_selected: Option<SelectOption>,
    /// Keys not modelled above (web client `type`, `placeholder`, …), preserved verbatim.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SelectProps {
    /// Select props with options and an optional pre-selection.
    #[must_use]
    pub fn new(options: Vec<SelectOption>, value_selected: Option<SelectOption>) -> Self {
        Self {
            options,
            value_selected,
            extra: Map::new(),
        }
    }
}

/// Text input props: `{"id","placeholder"?,"defaultValue","type","textarea"}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InputProps {
    /// Inner component id (TS uses `<field id>-component`).
    #[serde(default)]
    pub id: String,
    /// Placeholder text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// Initial value (string or number).
    #[serde(
        rename = "defaultValue",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub default_value: Option<Value>,
    /// HTML input type, e.g. `text`, `number`.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub input_type: Option<String>,
    /// Multi-line input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub textarea: Option<bool>,
    /// Keys not modelled above (web client `required`, …), preserved verbatim.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A radio option: `{"label","value","name"?,"description"?,"style"?,"disabled"?}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RadioOption {
    /// Shown text.
    pub label: String,
    /// Value reported on selection.
    pub value: String,
    /// Group name (multiple choice).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Secondary text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<ButtonStyle>,
    /// Disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
}

impl RadioOption {
    /// An option.
    #[must_use]
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            ..Self::default()
        }
    }
}

/// Animation config: `{"url_image","url_position","pool","repeat"?,"duration"?}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnimationConfig {
    /// Sprite sheet URL.
    pub url_image: String,
    /// Sprite positions URL.
    pub url_position: String,
    /// Frame names.
    #[serde(default)]
    pub pool: Vec<String>,
    /// Repeat count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<u32>,
    /// Duration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_type_round_trips() {
        let json = r#"{"id":"g","type":7,"component":{"rows":[1,2]},"zz":true}"#;
        let c: MessageComponent = serde_json::from_str(json).unwrap();
        assert!(matches!(c.component, ComponentProps::Other(_)));
        assert_eq!(serde_json::to_string(&c).unwrap(), json);
    }

    #[test]
    fn known_type_with_bad_shape_is_kept() {
        let json = r#"{"id":"b","type":1,"component":"oops"}"#;
        let c: MessageComponent = serde_json::from_str(json).unwrap();
        assert_eq!(c.component, ComponentProps::Other(Value::from("oops")));
        assert_eq!(serde_json::to_string(&c).unwrap(), json);
    }

    #[test]
    fn button_extra_props_round_trip() {
        let json = r#"{"id":"b","type":1,"component":{"label":"x","style":2,"icon":"PLAY"}}"#;
        let c: MessageComponent = serde_json::from_str(json).unwrap();
        assert!(matches!(c.component, ComponentProps::Button(_)));
        assert_eq!(serde_json::to_string(&c).unwrap(), json);
    }
}
