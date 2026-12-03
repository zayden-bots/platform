use serenity::all::{
    CommandInteraction,
    ComponentInteraction,
    CreateComponent,
    CreateEmbed,
    CreateInteractionResponse,
    CreateInteractionResponseMessage,
    EditMessage,
    GenericChannelId,
    MessageId,
};
use serenity::http::Http;

fn message(
    embed: CreateEmbed<'static>,
    components: Vec<CreateComponent<'static>>,
) -> CreateInteractionResponseMessage<'static> {
    CreateInteractionResponseMessage::new().embed(embed).components(components)
}

pub async fn reply<E: From<serenity::Error>>(
    http: &Http,
    interaction: &CommandInteraction,
    embed: CreateEmbed<'static>,
    components: Vec<CreateComponent<'static>>,
) -> Result<(), E> {
    interaction
        .create_response(
            http,
            CreateInteractionResponse::Message(message(embed, components)),
        )
        .await?;
    Ok(())
}

pub async fn reply_component<E: From<serenity::Error>>(
    http: &Http,
    interaction: &ComponentInteraction,
    embed: CreateEmbed<'static>,
    components: Vec<CreateComponent<'static>>,
) -> Result<(), E> {
    interaction
        .create_response(
            http,
            CreateInteractionResponse::Message(message(embed, components)),
        )
        .await?;
    Ok(())
}

pub async fn update<E: From<serenity::Error>>(
    http: &Http,
    interaction: &ComponentInteraction,
    embed: CreateEmbed<'static>,
    components: Vec<CreateComponent<'static>>,
) -> Result<(), E> {
    interaction
        .create_response(
            http,
            CreateInteractionResponse::UpdateMessage(message(embed, components)),
        )
        .await?;
    Ok(())
}

/// Returns `false` when the message is gone or no longer visible (HTTP 403/404).
pub async fn edit_if_present(
    http: &Http,
    channel: GenericChannelId,
    message: MessageId,
    edit: EditMessage<'_>,
) -> serenity::Result<bool> {
    match channel.edit_message(http, message, edit).await {
        Ok(_) => Ok(true),
        Err(serenity::Error::Http(error))
            if error
                .status_code()
                .is_some_and(|status| matches!(status.as_u16(), 403 | 404)) =>
        {
            Ok(false)
        },
        Err(error) => Err(error),
    }
}
