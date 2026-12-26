use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use jiff::Timestamp;
use serenity::all::{
    CommandData,
    CommandInteraction,
    ComponentInteraction,
    Context,
    CreateAutocompleteResponse,
    CreateCommand,
    CreateInteractionResponse,
    CreateInteractionResponseFollowup,
    CreateInteractionResponseMessage,
    GuildId,
    MessageFlags,
    ModalInteraction,
    Permissions,
};
use tracing::field::Empty;
use tracing::{Instrument, info_span, warn};
use zayden_app::entitlement::{EntitlementScope, Tier};
use zayden_app::modules::ModuleStates;
use zayden_app::state::AppState;
pub use zayden_core::OverlapError;
use zayden_core::cooldown::{Cooldown, CooldownPeriod};
use zayden_core::ctx::{AutocompleteCtx, ComponentCtx, InvocationCtx, ModalCtx};
use zayden_core::error::HandlerError;
use zayden_core::fragment::{
    CommandFragment,
    assemble,
    command_path,
    fragment_path,
    missing_permissions,
};
use zayden_core::module::{
    ModuleAutocomplete,
    ModuleCommand,
    ModuleComponent,
    ModuleModal,
};
pub use zayden_core::registry::RegistryBuilder;
use zayden_core::scope::{CommandMetadata, CommandScope};
use zayden_core::{
    Capabilities,
    CooldownSubject,
    Cooldowns,
    DispatchMap,
    Identity,
    invoker,
};

const MODULE_OFF: &str = "This module is turned off for this server.";

/// The fragment an interaction resolves to.
pub struct FragmentMatch<'a> {
    pub path: &'a str,
    pub depth: u8,
    pub fragment: &'a dyn CommandFragment,
}

impl FragmentMatch<'_> {
    /// Discord enforces a command's own default permissions, but not a fragment's.
    fn missing_permissions(&self, interaction: &CommandInteraction) -> Permissions {
        missing_permissions(
            self.fragment.metadata().required_perms,
            self.fragment.umbrella().default_permissions,
            interaction.member().and_then(|member| member.permissions),
        )
    }
}

enum Target<'a> {
    Command(&'a str, &'a dyn ModuleCommand),
    Fragment(FragmentMatch<'a>),
}

impl Target<'_> {
    const fn path(&self) -> &str {
        match self {
            Self::Command(name, _) => name,
            Self::Fragment(found) => found.path,
        }
    }

    const fn depth(&self) -> u8 {
        match self {
            Self::Command(..) => 0,
            Self::Fragment(found) => found.depth,
        }
    }

    fn module(&self) -> Option<&'static str> {
        match self {
            Self::Command(_, command) => command.module(),
            Self::Fragment(found) => found.fragment.module(),
        }
    }

    fn metadata(&self) -> CommandMetadata {
        match self {
            Self::Command(_, command) => command.metadata(),
            Self::Fragment(found) => found.fragment.metadata(),
        }
    }

    fn cooldown(&self, interaction: &CommandInteraction) -> Option<Cooldown> {
        match self {
            Self::Command(_, command) => command.cooldown(interaction),
            Self::Fragment(found) => found.fragment.cooldown(interaction),
        }
    }

    fn missing_permissions(&self, interaction: &CommandInteraction) -> Permissions {
        match self {
            Self::Command(..) => Permissions::empty(),
            Self::Fragment(found) => found.missing_permissions(interaction),
        }
    }

    async fn run(&self, cx: &InvocationCtx<'_>) -> Result<(), HandlerError> {
        match self {
            Self::Command(_, command) => command.run(cx).await,
            Self::Fragment(found) => found.fragment.run(cx).await,
        }
    }
}

pub struct CommandRegistry {
    commands: HashMap<Cow<'static, str>, Arc<dyn ModuleCommand>>,
    components: DispatchMap<dyn ModuleComponent>,
    modals: DispatchMap<dyn ModuleModal>,
    autocompletes: HashMap<Cow<'static, str>, Arc<dyn ModuleAutocomplete>>,
    fragments: Vec<Arc<dyn CommandFragment>>,
    fragments_by_path: HashMap<String, Arc<dyn CommandFragment>>,
    cooldowns: Cooldowns<(u64, String, CooldownSubject)>,
}

impl CommandRegistry {
    #[must_use]
    pub fn from_builder(builder: RegistryBuilder) -> Arc<Self> {
        let parts = builder.into_parts();
        let fragments_by_path = parts
            .fragments
            .iter()
            .map(|fragment| (fragment_path(&**fragment), Arc::clone(fragment)))
            .collect();
        Arc::new(Self {
            commands: parts.commands,
            components: parts.components,
            modals: parts.modals,
            autocompletes: parts.autocompletes,
            fragments: parts.fragments,
            fragments_by_path,
            cooldowns: Cooldowns::new(),
        })
    }

    #[must_use]
    pub fn definitions_for(
        &self,
        guild_id: GuildId,
        states: &ModuleStates,
    ) -> Vec<CreateCommand<'static>> {
        let enabled = |module: &str| states.get(module) != Some(&false);

        self.commands
            .values()
            .filter(|cmd| match cmd.scope() {
                CommandScope::Global => true,
                CommandScope::Guilds(ids) => ids.contains(&guild_id),
                CommandScope::ExcludeGuilds(ids) => !ids.contains(&guild_id),
            })
            .filter(|cmd| cmd.module().is_none_or(enabled))
            .map(|cmd| cmd.definition())
            .chain(assemble(&self.fragments, enabled))
            .collect()
    }

    /// Superset of any guild's `definitions_for`: every module on, scopes ignored.
    #[must_use]
    pub fn all_definitions(&self) -> Vec<CreateCommand<'static>> {
        self.commands
            .values()
            .map(|cmd| cmd.definition())
            .chain(assemble(&self.fragments, |_| true))
            .collect()
    }

    #[must_use]
    pub fn commands_by_module(
        &self,
    ) -> BTreeMap<&'static str, Vec<Cow<'static, str>>> {
        let mut map: BTreeMap<&'static str, Vec<Cow<'static, str>>> =
            BTreeMap::new();

        for cmd in self.commands.values() {
            if let Some(module) = cmd.module() {
                map.entry(module).or_default().push(cmd.name());
            }
        }
        for fragment in &self.fragments {
            if let Some(module) = fragment.module() {
                map.entry(module)
                    .or_default()
                    .push(Cow::Owned(fragment_path(&**fragment)));
            }
        }

        map
    }

    #[must_use]
    pub fn modules_with_fragments(&self) -> BTreeSet<&'static str> {
        self.fragments.iter().filter_map(|fragment| fragment.module()).collect()
    }

    /// `None` when a `ModuleCommand` owns the name or no fragment has the path.
    #[must_use]
    pub fn fragment_for(&self, data: &CommandData) -> Option<FragmentMatch<'_>> {
        if self.commands.contains_key(data.name.as_str()) {
            return None;
        }

        let invoked = command_path(data);
        let (path, fragment) =
            self.fragments_by_path.get_key_value(&invoked).or_else(|| {
                let (group, _) = invoked.rsplit_once(' ')?;
                self.fragments_by_path.get_key_value(group)
            })?;

        Some(FragmentMatch {
            path,
            depth: if fragment.group().is_some() { 2 } else { 1 },
            fragment: &**fragment,
        })
    }

    fn resolve(&self, data: &CommandData) -> Option<Target<'_>> {
        self.commands.get_key_value(data.name.as_str()).map_or_else(
            || self.fragment_for(data).map(Target::Fragment),
            |(name, command)| Some(Target::Command(name, &**command)),
        )
    }

    pub async fn run_command(
        &self,
        ctx: &Context,
        interaction: &CommandInteraction,
        app: Arc<AppState>,
        caps: Arc<Capabilities>,
        me: Identity,
    ) -> Option<Result<(), HandlerError>> {
        let target = self.resolve(&interaction.data)?;
        let span = info_span!(
            "command",
            module = target.module().unwrap_or("core"),
            command = target.path(),
            outcome = Empty,
        );

        if let (Some(module), Some(guild_id)) =
            (target.module(), interaction.guild_id)
            && module_disabled(&app, me, guild_id, module).await
        {
            reply_ephemeral(ctx, interaction, MODULE_OFF.to_string()).await;
            span.record("outcome", "disabled");
            return Some(Ok(()));
        }

        let missing = target.missing_permissions(interaction);
        if !missing.is_empty() {
            reply_ephemeral(ctx, interaction, permission_message(missing)).await;
            span.record("outcome", "forbidden");
            return Some(Ok(()));
        }

        let required = target.metadata().required_tier;
        if required != Tier::Free {
            let scope = interaction.guild_id.map_or_else(
                || EntitlementScope::User(interaction.user().id.get()),
                |gid| {
                    EntitlementScope::UserInGuild(
                        interaction.user().id.get(),
                        gid.get(),
                    )
                },
            );
            if !app.entitlements.allows(scope, required).await {
                reply_ephemeral(ctx, interaction, upgrade_message(&app)).await;
                span.record("outcome", "upgrade_required");
                return Some(Ok(()));
            }
        }

        let cooldown = target.cooldown(interaction);
        let mut acquired = None;
        if let Some(cooldown) = cooldown {
            let period = match cooldown.period {
                CooldownPeriod::Fixed(period) => Some(period),
                CooldownPeriod::PerTier { .. } => {
                    let tier = match interaction.guild_id {
                        Some(guild_id) => {
                            zayden_core::tier::server_tier(
                                &ctx.http,
                                &app.entitlements,
                                guild_id,
                            )
                            .await
                        },
                        None => {
                            app.entitlements
                                .user_tier(interaction.user().id.get())
                                .await
                        },
                    };
                    cooldown.period_for(tier)
                },
            };

            if let Some(period) = period {
                let subject = cooldown.subject(
                    interaction.guild_id,
                    interaction.channel_id,
                    interaction.user().id,
                );
                let key = (
                    me.application_id.get(),
                    cooldown.bucket_or(target.path()).to_owned(),
                    subject,
                );
                match self.cooldowns.try_acquire(key.clone(), period) {
                    Ok(lease) => acquired = Some((key, lease)),
                    Err(remaining) => {
                        let content = zayden_core::cooldown::message(
                            cooldown.message,
                            remaining,
                            Timestamp::now().as_second(),
                        );
                        reply_ephemeral(ctx, interaction, content).await;
                        span.record("outcome", "cooldown");
                        return Some(Ok(()));
                    },
                }
            }
        }

        let depth = target.depth();
        let cx = InvocationCtx { ctx, interaction, app, caps, me, depth };
        let result = target.run(&cx).instrument(span.clone()).await;
        if result.is_err()
            && cooldown.is_some_and(|cooldown| cooldown.release_on_error)
            && let Some((key, lease)) = acquired
        {
            self.cooldowns.release(key, lease);
        }
        span.record("outcome", outcome(&result));
        Some(result)
    }

    pub async fn run_component(
        &self,
        ctx: &Context,
        interaction: &ComponentInteraction,
        app: Arc<AppState>,
        caps: Arc<Capabilities>,
        me: Identity,
    ) -> Option<Result<(), HandlerError>> {
        let comp = Arc::clone(self.components.lookup(&interaction.data.custom_id)?);
        let span = info_span!(
            "component",
            module = comp.module().unwrap_or("core"),
            outcome = Empty,
        );

        if let (Some(module), Some(guild_id)) = (comp.module(), interaction.guild_id)
            && module_disabled(&app, me, guild_id, module).await
        {
            let strip = !comp.keep_when_disabled()
                && !interaction.message.flags.is_some_and(|flags| {
                    flags.contains(MessageFlags::IS_COMPONENTS_V2)
                });

            if strip {
                let response = CreateInteractionResponse::UpdateMessage(
                    CreateInteractionResponseMessage::new().components(Vec::new()),
                );
                if let Err(e) =
                    interaction.create_response(&ctx.http, response).await
                {
                    warn!(?e, "failed to strip components of disabled module");
                }
                let followup = CreateInteractionResponseFollowup::new()
                    .ephemeral(true)
                    .content(MODULE_OFF);
                if let Err(e) =
                    interaction.create_followup(&ctx.http, followup).await
                {
                    warn!(?e, "failed to send disabled module notice");
                }
            } else {
                reply_component_ephemeral(ctx, interaction, MODULE_OFF.to_string())
                    .await;
            }
            span.record("outcome", "disabled");
            return Some(Ok(()));
        }

        let refusal = comp.guard(&interaction.data.custom_id).refusal(
            interaction.user().id,
            interaction.member().and_then(|member| member.permissions),
            invoker(&interaction.message),
        );
        if let Some(content) = refusal {
            reply_component_ephemeral(ctx, interaction, content).await;
            span.record("outcome", "forbidden");
            return Some(Ok(()));
        }

        let required = comp.required_tier();
        if required != Tier::Free {
            let scope = interaction.guild_id.map_or_else(
                || EntitlementScope::User(interaction.user().id.get()),
                |gid| {
                    EntitlementScope::UserInGuild(
                        interaction.user().id.get(),
                        gid.get(),
                    )
                },
            );
            if !app.entitlements.allows(scope, required).await {
                reply_component_ephemeral(ctx, interaction, upgrade_message(&app))
                    .await;
                span.record("outcome", "upgrade_required");
                return Some(Ok(()));
            }
        }

        let cx = ComponentCtx { ctx, interaction, app, caps, me };
        let result = comp.run(&cx).instrument(span.clone()).await;
        span.record("outcome", outcome(&result));
        Some(result)
    }

    pub async fn run_modal(
        &self,
        ctx: &Context,
        interaction: &ModalInteraction,
        app: Arc<AppState>,
        caps: Arc<Capabilities>,
        me: Identity,
    ) -> Option<Result<(), HandlerError>> {
        let modal = Arc::clone(self.modals.lookup(&interaction.data.custom_id)?);
        let span = info_span!(
            "modal",
            module = modal.module().unwrap_or("core"),
            outcome = Empty,
        );

        if let (Some(module), Some(guild_id)) =
            (modal.module(), interaction.guild_id)
            && module_disabled(&app, me, guild_id, module).await
        {
            reply_modal_ephemeral(ctx, interaction, MODULE_OFF.to_string()).await;
            span.record("outcome", "disabled");
            return Some(Ok(()));
        }

        let refusal = modal.guard(&interaction.data.custom_id).refusal(
            interaction.user().id,
            interaction.member().and_then(|member| member.permissions),
            interaction.message.as_deref().and_then(invoker),
        );
        if let Some(content) = refusal {
            reply_modal_ephemeral(ctx, interaction, content).await;
            span.record("outcome", "forbidden");
            return Some(Ok(()));
        }

        let required = modal.required_tier();
        if required != Tier::Free {
            let scope = interaction.guild_id.map_or_else(
                || EntitlementScope::User(interaction.user().id.get()),
                |gid| {
                    EntitlementScope::UserInGuild(
                        interaction.user().id.get(),
                        gid.get(),
                    )
                },
            );
            if !app.entitlements.allows(scope, required).await {
                reply_modal_ephemeral(ctx, interaction, upgrade_message(&app)).await;
                span.record("outcome", "upgrade_required");
                return Some(Ok(()));
            }
        }

        let cx = ModalCtx { ctx, interaction, app, caps, me };
        let result = modal.run(&cx).instrument(span.clone()).await;
        span.record("outcome", outcome(&result));
        Some(result)
    }

    pub async fn run_autocomplete(
        &self,
        ctx: &Context,
        interaction: &CommandInteraction,
        app: Arc<AppState>,
        caps: Arc<Capabilities>,
        me: Identity,
    ) -> Option<Result<(), HandlerError>> {
        if let Some(found) = self.fragment_for(&interaction.data) {
            let disabled = match (found.fragment.module(), interaction.guild_id) {
                (Some(module), Some(guild_id)) => {
                    module_disabled(&app, me, guild_id, module).await
                },
                _ => false,
            };
            if disabled || !found.missing_permissions(interaction).is_empty() {
                let empty = CreateInteractionResponse::Autocomplete(
                    CreateAutocompleteResponse::new(),
                );
                return Some(
                    interaction
                        .create_response(&ctx.http, empty)
                        .await
                        .map_err(HandlerError::from),
                );
            }
            let depth = found.depth;
            let cx = AutocompleteCtx { ctx, interaction, app, caps, me, depth };
            return Some(found.fragment.autocomplete(&cx).await);
        }

        let auto =
            Arc::clone(self.autocompletes.get(interaction.data.name.as_str())?);
        let cx = AutocompleteCtx { ctx, interaction, app, caps, me, depth: 0 };
        Some(auto.run(&cx).await)
    }
}

async fn module_disabled(
    app: &AppState,
    me: Identity,
    guild_id: GuildId,
    module: &str,
) -> bool {
    match app.modules.states(guild_id.get().cast_signed(), me.slot).await {
        Ok(states) => states.get(module) == Some(&false),
        Err(e) => {
            warn!(?e, %guild_id, module, "failed to read module state; allowing command");
            false
        },
    }
}

const fn outcome<T, E>(result: &Result<T, E>) -> &'static str {
    if result.is_ok() { "ok" } else { "error" }
}

// Discord's client calls a guild a server.
fn permission_message(missing: Permissions) -> String {
    let names = missing.get_permission_names().join(", ").replace("Guild", "Server");
    format!("You need the {names} permission(s) to use this.")
}

fn upgrade_message(app: &AppState) -> String {
    app.upgrade_url.as_deref().map_or_else(
        || "This command requires a premium subscription.".to_string(),
        |url| {
            format!("This command requires a premium subscription. Upgrade at {url}")
        },
    )
}

async fn reply_component_ephemeral(
    ctx: &Context,
    interaction: &ComponentInteraction,
    content: String,
) {
    let response = CreateInteractionResponse::Message(
        CreateInteractionResponseMessage::new().ephemeral(true).content(content),
    );

    if let Err(e) = interaction.create_response(&ctx.http, response).await {
        warn!(?e, "failed to send ephemeral component reply");
    }
}

async fn reply_modal_ephemeral(
    ctx: &Context,
    interaction: &ModalInteraction,
    content: String,
) {
    let response = CreateInteractionResponse::Message(
        CreateInteractionResponseMessage::new().ephemeral(true).content(content),
    );

    if let Err(e) = interaction.create_response(&ctx.http, response).await {
        warn!(?e, "failed to send ephemeral modal reply");
    }
}

async fn reply_ephemeral(
    ctx: &Context,
    interaction: &CommandInteraction,
    content: String,
) {
    let response = CreateInteractionResponse::Message(
        CreateInteractionResponseMessage::new().ephemeral(true).content(content),
    );

    if let Err(e) = interaction.create_response(&ctx.http, response).await {
        warn!(?e, "failed to send ephemeral command reply");
    }
}
