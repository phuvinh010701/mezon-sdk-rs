//! Embed cards and forms (TS `InteractiveBuilder`, Python `interactive_message.py`).

use std::hash::{BuildHasher, RandomState};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::component::{
    AnimationConfig, InputProps, MessageComponent, RadioOption, SelectOption, SelectProps,
};

/// Default footer text of a built embed.
pub const DEFAULT_FOOTER_TEXT: &str = "Powered by Mezon";
/// Default footer icon of a built embed.
pub const DEFAULT_FOOTER_ICON: &str = "https://cdn.mezon.vn/1837043892743049216/1840654271217930240/1827994776956309500/857_0246x0w.webp";
/// The colours a new embed picks from (TS `getRandomColor` palette).
pub const EMBED_PALETTE: [&str; 18] = [
    "#1ABC9C", "#11806A", "#57F287", "#1F8B4C", "#3498DB", "#206694", "#9B59B6", "#71368A",
    "#E91E63", "#AD1457", "#F1C40F", "#C27C0E", "#E67E22", "#A84300", "#ED4245", "#992D22",
    "#BCC0C0", "#FFFF00",
];

/// An embed card (`IInteractiveMessageProps`). Field order follows the TS builder's insertion order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Embed {
    /// Side colour, `#RRGGBB`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Fields (text or form inputs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<EmbedField>>,
    /// RFC 3339 timestamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    /// Footer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<EmbedFooter>,
    /// Author line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<EmbedAuthor>,
    /// Body text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Thumbnail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<EmbedThumbnail>,
    /// Main image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<EmbedImage>,
    /// Title link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Keys not modelled above, preserved verbatim.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// An embed field: `{"name","value","inline"?,"options"?,"inputs"?,"max_options"?}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EmbedField {
    /// Label.
    #[serde(default)]
    pub name: String,
    /// Text (the description for form fields).
    #[serde(default)]
    pub value: String,
    /// Shown inline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline: Option<bool>,
    /// Legacy options list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<Value>>,
    /// The form component of this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<MessageComponent>,
    /// Field-level maximum selections (TS puts it inside `inputs`; kept for input compatibility).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_options: Option<u32>,
}

/// Footer: `{"text","icon_url"?}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbedFooter {
    /// Text.
    #[serde(default)]
    pub text: String,
    /// Icon URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
}

/// Author: `{"name","icon_url"?,"url"?}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbedAuthor {
    /// Name.
    #[serde(default)]
    pub name: String,
    /// Icon URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    /// Link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Thumbnail: `{"url"}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbedThumbnail {
    /// Image URL.
    #[serde(default)]
    pub url: String,
}

/// Image: `{"url","width","height"}` (sizes default to `"auto"`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbedImage {
    /// Image URL.
    #[serde(default)]
    pub url: String,
    /// CSS width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<String>,
    /// CSS height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<String>,
}

/// Options of [`InteractiveBuilder::input_field`].
#[derive(Debug, Clone, Default, PartialEq)]
#[must_use]
pub struct InputOptions {
    default_value: Option<Value>,
    input_type: Option<String>,
    textarea: bool,
}

impl InputOptions {
    /// Default options: empty default value, type `text`, single line.
    pub fn new() -> Self {
        Self::default()
    }

    /// Initial value (string or number).
    pub fn default_value(mut self, v: impl Into<Value>) -> Self {
        self.default_value = Some(v.into());
        self
    }

    /// HTML input type (`text`, `number`, …).
    pub fn input_type(mut self, t: impl Into<String>) -> Self {
        self.input_type = Some(t.into());
        self
    }

    /// Multi-line input.
    pub fn textarea(mut self, yes: bool) -> Self {
        self.textarea = yes;
        self
    }
}

/// Builds an [`Embed`] with the TS defaults: a palette colour, an empty field list, the current time and
/// the "Powered by Mezon" footer. Colour and time can be overridden for deterministic output.
///
/// ```
/// use mezon_sdk::message::interactive::InteractiveBuilder;
///
/// let embed = InteractiveBuilder::new()
///     .title("T")
///     .color("#3498DB")
///     .timestamp_str("2026-12-18T02:00:00.000Z")
///     .field("N", "V", true)
///     .description("D")
///     .build();
/// let json = serde_json::to_string(&embed).unwrap_or_default();
/// assert!(json.starts_with(r##"{"color":"#3498DB","title":"T","fields":[{"name":"N","value":"V","inline":true}]"##));
/// ```
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct InteractiveBuilder {
    embed: Embed,
}

impl Default for InteractiveBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl InteractiveBuilder {
    /// A builder with the default colour, timestamp and footer.
    pub fn new() -> Self {
        Self {
            embed: Embed {
                color: Some(random_color().to_owned()),
                fields: Some(Vec::new()),
                timestamp: Some(rfc3339_millis(SystemTime::now())),
                footer: Some(EmbedFooter {
                    text: DEFAULT_FOOTER_TEXT.to_owned(),
                    icon_url: Some(DEFAULT_FOOTER_ICON.to_owned()),
                }),
                ..Embed::default()
            },
        }
    }

    /// Title.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.embed.title = Some(title.into());
        self
    }

    /// Colour, `#RRGGBB`.
    pub fn color(mut self, color: impl Into<String>) -> Self {
        self.embed.color = Some(color.into());
        self
    }

    /// Title link.
    pub fn url(mut self, url: impl Into<String>) -> Self {
        self.embed.url = Some(url.into());
        self
    }

    /// Author line.
    pub fn author(
        mut self,
        name: impl Into<String>,
        icon_url: Option<&str>,
        url: Option<&str>,
    ) -> Self {
        self.embed.author = Some(EmbedAuthor {
            name: name.into(),
            icon_url: icon_url.map(str::to_owned),
            url: url.map(str::to_owned),
        });
        self
    }

    /// Body text.
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.embed.description = Some(description.into());
        self
    }

    /// Thumbnail image.
    pub fn thumbnail(mut self, url: impl Into<String>) -> Self {
        self.embed.thumbnail = Some(EmbedThumbnail { url: url.into() });
        self
    }

    /// Main image; missing sizes become `"auto"`.
    pub fn image(
        mut self,
        url: impl Into<String>,
        width: Option<&str>,
        height: Option<&str>,
    ) -> Self {
        self.embed.image = Some(EmbedImage {
            url: url.into(),
            width: Some(width.unwrap_or("auto").to_owned()),
            height: Some(height.unwrap_or("auto").to_owned()),
        });
        self
    }

    /// Footer, replacing the default.
    pub fn footer(mut self, text: impl Into<String>, icon_url: Option<&str>) -> Self {
        self.embed.footer = Some(EmbedFooter {
            text: text.into(),
            icon_url: icon_url.map(str::to_owned),
        });
        self
    }

    /// Timestamp from a clock value (RFC 3339, milliseconds, `Z`).
    pub fn timestamp(mut self, at: SystemTime) -> Self {
        self.embed.timestamp = Some(rfc3339_millis(at));
        self
    }

    /// Timestamp as a preformatted string.
    pub fn timestamp_str(mut self, at: impl Into<String>) -> Self {
        self.embed.timestamp = Some(at.into());
        self
    }

    fn push(mut self, field: EmbedField) -> Self {
        self.embed.fields.get_or_insert_with(Vec::new).push(field);
        self
    }

    fn form(self, name: String, description: Option<&str>, inputs: MessageComponent) -> Self {
        self.push(EmbedField {
            name,
            value: description.unwrap_or_default().to_owned(),
            inputs: Some(inputs),
            ..EmbedField::default()
        })
    }

    /// A text field.
    pub fn field(self, name: impl Into<String>, value: impl Into<String>, inline: bool) -> Self {
        self.push(EmbedField {
            name: name.into(),
            value: value.into(),
            inline: Some(inline),
            ..EmbedField::default()
        })
    }

    /// A text input; the inner component id is `<id>-component`.
    pub fn input_field(
        self,
        id: &str,
        name: impl Into<String>,
        placeholder: Option<&str>,
        options: InputOptions,
        description: Option<&str>,
    ) -> Self {
        let props = InputProps {
            id: format!("{id}-component"),
            placeholder: placeholder.map(str::to_owned),
            default_value: Some(options.default_value.unwrap_or_else(|| Value::from(""))),
            input_type: Some(options.input_type.unwrap_or_else(|| "text".to_owned())),
            textarea: Some(options.textarea),
            extra: Map::new(),
        };
        self.form(name.into(), description, MessageComponent::input(id, props))
    }

    /// A select / dropdown.
    pub fn select_field(
        self,
        id: &str,
        name: impl Into<String>,
        options: Vec<SelectOption>,
        selected: Option<SelectOption>,
        description: Option<&str>,
    ) -> Self {
        let props = SelectProps::new(options, selected);
        self.form(
            name.into(),
            description,
            MessageComponent::select(id, props),
        )
    }

    /// A radio group; `max_options` enables multiple choice.
    pub fn radio_field(
        self,
        id: &str,
        name: impl Into<String>,
        options: Vec<RadioOption>,
        description: Option<&str>,
        max_options: Option<u32>,
    ) -> Self {
        let radio = MessageComponent::radio(id, options, max_options);
        self.form(name.into(), description, radio)
    }

    /// A date picker.
    pub fn date_picker_field(
        self,
        id: &str,
        name: impl Into<String>,
        description: Option<&str>,
    ) -> Self {
        self.form(name.into(), description, MessageComponent::date_picker(id))
    }

    /// An animation.
    pub fn animation(
        self,
        id: &str,
        config: AnimationConfig,
        name: Option<&str>,
        description: Option<&str>,
    ) -> Self {
        let name = name.unwrap_or_default().to_owned();
        self.form(name, description, MessageComponent::animation(id, config))
    }

    /// The embed.
    #[must_use]
    pub fn build(self) -> Embed {
        self.embed
    }
}

fn random_color() -> &'static str {
    let h = RandomState::new().hash_one(SystemTime::now());
    let len = EMBED_PALETTE.len() as u64;
    let i = usize::try_from(h % len).unwrap_or_default();
    EMBED_PALETTE.get(i).copied().unwrap_or("#3498DB")
}

/// Formats a time as RFC 3339 UTC with milliseconds, like JavaScript `Date.toISOString()`.
/// Times before 1970 are clamped to the epoch.
///
/// ```
/// use std::time::{Duration, UNIX_EPOCH};
/// use mezon_sdk::message::interactive::rfc3339_millis;
///
/// let t = UNIX_EPOCH + Duration::from_millis(1_766_023_200_123);
/// assert_eq!(rfc3339_millis(t), "2025-12-18T02:00:00.123Z");
/// ```
#[must_use]
pub fn rfc3339_millis(at: SystemTime) -> String {
    let d = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs();
    let days = i64::try_from(secs / 86_400).unwrap_or(i64::MAX / 2);
    let rem = secs % 86_400;
    let (y, m, day) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60,
        d.subsec_millis()
    )
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 to (year, month, day).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn timestamp_format() {
        assert_eq!(rfc3339_millis(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        let leap = UNIX_EPOCH + Duration::from_secs(951_782_400); // 2000-02-29
        assert_eq!(rfc3339_millis(leap), "2000-02-29T00:00:00.000Z");
        let t = UNIX_EPOCH + Duration::from_secs(1_797_559_200);
        assert_eq!(rfc3339_millis(t), "2026-12-18T02:00:00.000Z");
    }

    #[test]
    fn colour_from_palette() {
        let c = InteractiveBuilder::new().build().color.unwrap();
        assert!(EMBED_PALETTE.contains(&c.as_str()));
    }
}
