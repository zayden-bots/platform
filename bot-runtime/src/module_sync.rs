use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use serenity::all::{
    CommandId,
    CommandPermissionType,
    CreateCommand,
    Guild,
    GuildId,
    Http,
    RoleId,
};
use tokio::sync::broadcast::error::RecvError;
use tokio::time::sleep;
use tracing::{error, warn};
use zayden_app::events::AppEvent;
use zayden_app::guilds::{GuildPresence, JoinKind};
use zayden_app::modules::ModuleStates;
use zayden_app::state::AppState;
use zayden_core::{Identity, as_i64, is_transient};

use crate::{CommandRegistry, Result};

const COMMAND_SYNC_ATTEMPTS: u32 = 4;
const COMMAND_SYNC_BACKOFF: Duration = Duration::from_secs(2);

pub async fn seed(
    http: &Http,
    app: &AppState,
    registry: &CommandRegistry,
    guild: &Guild,
    joined_at: Timestamp,
    join: JoinKind,
    me: Identity,
) -> Result<Arc<ModuleStates>> {
    let guild_id = as_i64(guild.id.get());

    let imported = if app.modules.needs_import(guild_id, me.slot).await?
        && serves(app, me, guild_id).await?
    {
        imported_disabled(http, registry, guild.id).await?
    } else {
        HashSet::new()
    };

    Ok(app
        .modules
        .seed(guild_id, me.application_i64(), me.slot, joined_at, join, &imported)
        .await?)
}

async fn serves(app: &AppState, me: Identity, guild_id: i64) -> sqlx::Result<bool> {
    let serving = app.serving.fetch(guild_id, me.slot).await?;
    Ok(serving.is_some_and(|bot| bot.application_id == me.application_id.get()))
}

async fn imported_disabled(
    http: &Http,
    registry: &CommandRegistry,
    guild_id: GuildId,
) -> serenity::Result<HashSet<&'static str>> {
    let (commands, permissions) = tokio::try_join!(
        guild_id.get_commands(http),
        guild_id.get_commands_permissions(http),
    )?;

    let everyone = RoleId::new(guild_id.get());

    let denied = permissions
        .iter()
        .filter(|command| {
            command.permissions.iter().any(|p| {
                !p.permission
                    && p.kind == CommandPermissionType::Role
                    && p.id.to_role_id() == everyone
            })
        })
        .map(|command| command.id)
        .collect::<HashSet<CommandId>>();

    let ids = commands
        .iter()
        .map(|command| (command.name.as_str(), command.id))
        .collect::<HashMap<_, _>>();

    // One leftover command's override says nothing about a mostly shared module.
    let shared = registry.modules_with_fragments();

    Ok(registry
        .commands_by_module()
        .into_iter()
        .filter(|(module, _names)| !shared.contains(module))
        .filter(|(_module, names)| {
            let known = names
                .iter()
                .filter_map(|name| ids.get(name.as_ref()))
                .collect::<Vec<_>>();

            !known.is_empty() && known.iter().all(|id| denied.contains(*id))
        })
        .map(|(module, _names)| module)
        .collect())
}

pub async fn sync_commands(
    http: &Http,
    registry: &CommandRegistry,
    guild_id: GuildId,
    states: &ModuleStates,
) -> serenity::Result<()> {
    let commands = registry.definitions_for(guild_id, states);
    set_commands(http, guild_id, &commands).await
}

async fn set_commands(
    http: &Http,
    guild_id: GuildId,
    commands: &[CreateCommand<'_>],
) -> serenity::Result<()> {
    let mut backoff = COMMAND_SYNC_BACKOFF;

    for attempt in 1..=COMMAND_SYNC_ATTEMPTS {
        let Err(e) = guild_id.set_commands(http, commands).await else {
            return Ok(());
        };

        if attempt == COMMAND_SYNC_ATTEMPTS || !is_transient(&e) {
            return Err(e);
        }

        warn!(
            error = ?e,
            %guild_id,
            attempt,
            ?backoff,
            "command registration failed, retrying",
        );

        sleep(backoff).await;
        backoff = backoff.saturating_mul(2);
    }

    Ok(())
}

async fn resync(
    http: &Http,
    app: &AppState,
    registry: &CommandRegistry,
    me: Identity,
    guild_id: GuildId,
) -> Result<()> {
    let present = GuildPresence::is_present(
        &app.db,
        as_i64(guild_id.get()),
        me.application_i64(),
    )
    .await?;

    if !present {
        return Ok(());
    }

    match serves(app, me, as_i64(guild_id.get())).await {
        Ok(true) => {},
        Ok(false) => return Ok(()),
        Err(e) => {
            warn!(
                error = ?e,
                %guild_id,
                "failed to resolve the serving application; skipping command resync"
            );
            return Ok(());
        },
    }

    let states = app.modules.refresh(as_i64(guild_id.get()), me.slot).await?;
    sync_commands(http, registry, guild_id, &states).await?;
    Ok(())
}

async fn resync_all(
    http: &Http,
    app: &AppState,
    registry: &CommandRegistry,
    me: Identity,
) {
    let guilds =
        match GuildPresence::present_guilds(&app.db, me.application_i64()).await {
            Ok(guilds) => guilds,
            Err(e) => {
                error!(error = ?e, "failed to list guilds for a command resync");
                return;
            },
        };

    for guild_id in guilds {
        let guild_id = GuildId::new(guild_id.cast_unsigned());

        if let Err(e) = resync(http, app, registry, me, guild_id).await {
            error!(error = ?e, %guild_id, "failed to re-register commands on resync");
        }
    }
}

pub fn spawn_listener(
    http: Arc<Http>,
    app: Arc<AppState>,
    registry: Arc<CommandRegistry>,
    me: Identity,
) {
    tokio::spawn(async move {
        let mut rx = app.subscribe();

        loop {
            match rx.recv().await {
                Ok(AppEvent::ModulesChanged { guild_id, slot }) => {
                    if guild_id == 0 || slot != me.slot {
                        continue;
                    }

                    let guild_id = GuildId::new(guild_id);

                    if let Err(e) =
                        resync(&http, &app, &registry, me, guild_id).await
                    {
                        error!(
                            error = ?e,
                            %guild_id,
                            "failed to re-register commands after a module change"
                        );
                    }
                },
                Ok(AppEvent::Resync) => {
                    resync_all(&http, &app, &registry, me).await;
                },
                Ok(
                    AppEvent::ConfigChanged(_)
                    | AppEvent::EntitlementChanged(_)
                    | AppEvent::PatreonPost(_)
                    | AppEvent::YoutubeUpload(_)
                    | AppEvent::HostingPaid(_)
                    | AppEvent::ServingChanged(_)
                    | AppEvent::CustomBotsChanged(_)
                    | AppEvent::LoadoutsChanged
                    | AppEvent::TaskScheduled(_)
                    | AppEvent::DeliveryChanged(_)
                    | AppEvent::WebhookBroken { .. }
                    | AppEvent::DeadlockApp(_),
                ) => {},
                Err(RecvError::Lagged(n)) => {
                    app.modules.invalidate_all();
                    warn!(
                        n,
                        "module listener lagged; missed module changes apply on \
                         the next restart"
                    );
                },
                Err(RecvError::Closed) => break,
            }
        }
    });
}
