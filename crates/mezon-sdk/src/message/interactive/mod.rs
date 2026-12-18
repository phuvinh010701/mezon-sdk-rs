//! Interactive content: buttons, embed cards and form components.
//!
//! ```
//! use mezon_sdk::message::ChannelMessageContent;
//! use mezon_sdk::message::interactive::{ButtonBuilder, ButtonStyle, InteractiveBuilder, SelectOption};
//!
//! let embed = InteractiveBuilder::new()
//!     .title("Order")
//!     .select_field("size", "Size", vec![SelectOption::new("Large", "l")], None, None)
//!     .build();
//! let buttons = ButtonBuilder::new().add_button("submit", "Submit", ButtonStyle::SUCCESS);
//! let content = ChannelMessageContent::default().with_embed(embed).with_row(buttons.into_row());
//! assert!(content.to_json_checked().is_ok());
//! ```

mod button;
mod component;
mod embed;

pub use button::ButtonBuilder;
pub use component::{
    ActionRow, AnimationConfig, ButtonProps, ButtonStyle, ComponentProps, ComponentType,
    InputProps, MessageComponent, RadioOption, SelectOption, SelectProps, SelectType,
};
pub use embed::{
    DEFAULT_FOOTER_ICON, DEFAULT_FOOTER_TEXT, EMBED_PALETTE, Embed, EmbedAuthor, EmbedField,
    EmbedFooter, EmbedImage, EmbedThumbnail, InputOptions, InteractiveBuilder, rfc3339_millis,
};
