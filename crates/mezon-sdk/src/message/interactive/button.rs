//! [`ButtonBuilder`]: a row of buttons (TS `ButtonBuilder`, Python `button_builder.py`).

use super::component::{ActionRow, ButtonProps, ButtonStyle, MessageComponent};

/// Collects buttons for one [`ActionRow`].
///
/// ```
/// use mezon_sdk::message::ChannelMessageContent;
/// use mezon_sdk::message::interactive::{ButtonBuilder, ButtonStyle};
///
/// let row = ButtonBuilder::new()
///     .add_button("btn1", "Click Me", ButtonStyle::PRIMARY)
///     .add_link_button("docs", "Docs", "https://mezon.ai")
///     .into_row();
/// let json = ChannelMessageContent::text("Pick").with_row(row).to_json()?;
/// assert!(json.contains(r#""url":"https://mezon.ai""#));
/// # Ok::<(), mezon_sdk::Error>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
#[must_use]
pub struct ButtonBuilder {
    components: Vec<MessageComponent>,
}

impl ButtonBuilder {
    /// An empty builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a button with a label and style.
    pub fn add_button(
        self,
        id: impl Into<String>,
        label: impl Into<String>,
        style: ButtonStyle,
    ) -> Self {
        self.add_button_props(id, ButtonProps::new(label, style))
    }

    /// Adds a link-style button opening `url`.
    pub fn add_link_button(
        self,
        id: impl Into<String>,
        label: impl Into<String>,
        url: impl Into<String>,
    ) -> Self {
        self.add_button_props(id, ButtonProps::new(label, ButtonStyle::LINK).url(url))
    }

    /// Adds a button with full props (URL, disabled, extra web-client keys).
    pub fn add_button_props(mut self, id: impl Into<String>, props: ButtonProps) -> Self {
        self.components.push(MessageComponent::button(id, props));
        self
    }

    /// Removes every button.
    pub fn clear(mut self) -> Self {
        self.components.clear();
        self
    }

    /// The buttons.
    #[must_use]
    pub fn build(self) -> Vec<MessageComponent> {
        self.components
    }

    /// The buttons as one row.
    #[must_use]
    pub fn into_row(self) -> ActionRow {
        ActionRow::new(self.components)
    }
}
