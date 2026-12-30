use std::borrow::Cow;
use std::sync::Arc;

use serenity::all::{
    CommandInteraction,
    ComponentInteraction,
    Context,
    CreateInteractionResponse,
    CreateInteractionResponseMessage,
    ModalInteraction,
    Ready,
    ResolvedOption,
    ResolvedValue,
};
use zayden_app::config::BotConfig;
use zayden_app::mod_log::Editor;
use zayden_app::state::AppState;

use crate::Identity;
use crate::capability::Capabilities;
use crate::snowflake::as_i64;

pub struct ModuleCtx<'a> {
    pub app: &'a Arc<AppState>,
    pub config: &'a BotConfig,
    pub me: Identity,
}

impl ModuleCtx<'_> {
    #[must_use]
    pub const fn worker(&self) -> WorkerModuleCtx<'_> {
        WorkerModuleCtx { app: self.app, config: self.config }
    }
}

pub struct WorkerModuleCtx<'a> {
    pub app: &'a Arc<AppState>,
    pub config: &'a BotConfig,
}

pub struct StartCtx<'a> {
    pub ctx: &'a Context,
    pub app: Arc<AppState>,
    pub caps: Arc<Capabilities>,
    pub ready: &'a Ready,
    pub me: Identity,
}

pub struct TaskCtx<'a> {
    pub ctx: &'a Context,
    pub app: Arc<AppState>,
    pub caps: Arc<Capabilities>,
    pub me: Identity,
}

/// Unwraps `depth` levels of subcommand nesting; empty when a level is missing.
#[must_use]
pub fn strip_levels(
    mut options: Vec<ResolvedOption<'_>>,
    depth: u8,
) -> Vec<ResolvedOption<'_>> {
    for _ in 0..depth {
        options = options
            .into_iter()
            .find_map(|option| {
                if let ResolvedValue::SubCommand(nested)
                | ResolvedValue::SubCommandGroup(nested) = option.value
                {
                    Some(nested.into_vec())
                } else {
                    None
                }
            })
            .unwrap_or_default();
    }
    options
}

pub struct InvocationCtx<'a> {
    pub ctx: &'a Context,
    pub interaction: &'a CommandInteraction,
    pub app: Arc<AppState>,
    pub caps: Arc<Capabilities>,
    pub me: Identity,
    /// How many umbrella levels precede this handler's own options.
    pub depth: u8,
}

impl InvocationCtx<'_> {
    #[must_use]
    pub fn options(&self) -> Vec<ResolvedOption<'_>> {
        strip_levels(self.interaction.data.options(), self.depth)
    }

    #[must_use]
    pub fn editor(&self) -> Editor {
        let user = as_i64(self.interaction.user().id.get());
        Editor { user, slot: self.me.slot }
    }
}

pub struct EventCtx<'a> {
    pub ctx: &'a Context,
    pub app: Arc<AppState>,
    pub caps: Arc<Capabilities>,
    pub me: Identity,
}

pub struct ComponentCtx<'a> {
    pub ctx: &'a Context,
    pub interaction: &'a ComponentInteraction,
    pub app: Arc<AppState>,
    pub caps: Arc<Capabilities>,
    pub me: Identity,
}

impl ComponentCtx<'_> {
    pub async fn ephemeral(
        &self,
        content: impl Into<Cow<'_, str>>,
    ) -> serenity::Result<()> {
        self.interaction
            .create_response(
                &self.ctx.http,
                CreateInteractionResponse::Message(
                    CreateInteractionResponseMessage::new()
                        .content(content.into())
                        .ephemeral(true),
                ),
            )
            .await
    }
}

pub struct ModalCtx<'a> {
    pub ctx: &'a Context,
    pub interaction: &'a ModalInteraction,
    pub app: Arc<AppState>,
    pub caps: Arc<Capabilities>,
    pub me: Identity,
}

pub struct AutocompleteCtx<'a> {
    pub ctx: &'a Context,
    pub interaction: &'a CommandInteraction,
    pub app: Arc<AppState>,
    pub caps: Arc<Capabilities>,
    pub me: Identity,
    /// How many umbrella levels precede this handler's own options.
    pub depth: u8,
}

impl AutocompleteCtx<'_> {
    #[must_use]
    pub fn options(&self) -> Vec<ResolvedOption<'_>> {
        strip_levels(self.interaction.data.options(), self.depth)
    }
}
