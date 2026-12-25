use std::sync::Arc;

use serenity::all::{CommandInteraction, Context};
use tracing::{error, warn};
use zayden_app::state::AppState;
use zayden_core::fragment::command_path;
use zayden_core::{Capabilities, Identity};

use crate::handler::Handler;
use crate::{CommandRegistry, Result};

impl Handler {
    pub async fn interaction_autocomplete(
        ctx: &Context,
        interaction: &CommandInteraction,
        app: Arc<AppState>,
        caps: Arc<Capabilities>,
        registry: Arc<CommandRegistry>,
        me: Identity,
    ) -> Result<()> {
        match registry.run_autocomplete(ctx, interaction, app, caps, me).await {
            Some(Ok(())) => {},
            Some(Err(err)) => {
                error!(
                    error = ?err,
                    command = command_path(&interaction.data),
                    user = interaction.user().name.as_str(),
                    "autocomplete handler error",
                );
            },
            None => warn!(
                "Unknown autocomplete command: {}",
                command_path(&interaction.data)
            ),
        }

        Ok(())
    }
}
