use std::borrow::Cow;
use std::fmt::Display;

use serenity::all::{
    ButtonStyle,
    CreateActionRow,
    CreateButton,
    CreateCommand,
    CreateComponent,
    InteractionContext,
};

#[must_use]
pub fn guild_command(
    name: &'static str,
    description: &'static str,
) -> CreateCommand<'static> {
    CreateCommand::new(name)
        .description(description)
        .contexts(vec![InteractionContext::Guild].into())
}

#[must_use]
pub fn button(
    custom_id: impl Display,
    label: impl Into<Cow<'static, str>>,
    style: ButtonStyle,
) -> CreateButton<'static> {
    CreateButton::new(custom_id.to_string()).label(label).style(style)
}

#[must_use]
pub fn button_row(buttons: Vec<CreateButton<'static>>) -> CreateComponent<'static> {
    CreateComponent::ActionRow(CreateActionRow::buttons(buttons))
}
