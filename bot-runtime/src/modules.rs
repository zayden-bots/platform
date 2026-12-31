use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures::future::join_all;
use serenity::all::{
    Event,
    FullEvent,
    GatewayIntents,
    GuildId,
    Message,
    VoiceState,
};
use tracing::error;
use zayden_app::presence::VoiceMove;
use zayden_app::state::AppState;
use zayden_app::tasks::Task;
use zayden_core::ctx::{EventCtx, StartCtx, TaskCtx};
use zayden_core::module::{EventKind, Module, Screen};
use zayden_core::{
    Capabilities,
    CapabilityBuilder,
    CronResult,
    Gate,
    HandlerError,
    Identity,
    ModuleError,
    OverlapError,
    RegistryBuilder,
    Scope,
};

use crate::BotError;
use crate::error::ModuleErrors;

const BASE_INTENTS: GatewayIntents = GatewayIntents::GUILDS
    .union(GatewayIntents::GUILD_MEMBERS)
    .union(GatewayIntents::GUILD_MESSAGES)
    .union(GatewayIntents::GUILD_MESSAGE_REACTIONS)
    .union(GatewayIntents::GUILD_VOICE_STATES)
    .union(GatewayIntents::MESSAGE_CONTENT)
    .union(GatewayIntents::GUILD_PRESENCES)
    .union(GatewayIntents::GUILD_WEBHOOKS);

pub struct ModuleSet {
    modules: Vec<Box<dyn Module>>,
    routes: HashMap<EventKind, Vec<usize>>,
    task_routes: HashMap<&'static str, usize>,
}

/// Kinds a switched-off module never sees; the others reach it so it can clean up.
const fn gated(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::Message
            | EventKind::MessageUpdate
            | EventKind::ReactionAdd
            | EventKind::ReactionRemove
            | EventKind::TypingStart
            | EventKind::PresenceUpdate
    )
}

/// `gate` is `None` when the switches could not be read.
#[must_use]
pub fn may_see(module: &str, kind: EventKind, gate: Option<&Gate>) -> bool {
    !gated(kind) || gate.is_some_and(|gate| gate.allows(module))
}

/// Covers the kinds in `gated`; one missing here would never be gated.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "only the gated kinds need their guild"
)]
const fn guild_of(ev: &FullEvent) -> Option<GuildId> {
    match ev {
        FullEvent::Message { new_message } => new_message.guild_id,
        FullEvent::MessageUpdate { event, .. } => event.message.guild_id,
        FullEvent::ReactionAdd { add_reaction, .. } => add_reaction.guild_id,
        FullEvent::ReactionRemove { removed_reaction, .. } => {
            removed_reaction.guild_id
        },
        FullEvent::TypingStart { event } => event.guild_id,
        FullEvent::PresenceUpdate { new_data, .. } => new_data.guild_id,
        _ => None,
    }
}

fn log_failures(
    kind: EventKind,
    results: Vec<(&'static str, Result<(), HandlerError>)>,
) {
    for (id, result) in results {
        if let Err(e) = result {
            error!(
                module = id,
                event = ?kind,
                error = ?e,
                "module event handler failed",
            );
        }
    }
}

fn task_routes(
    modules: &[Box<dyn Module>],
) -> Result<HashMap<&'static str, usize>, BotError> {
    let mut routes = HashMap::new();
    for (idx, module) in modules.iter().enumerate() {
        for kind in module.task_kinds() {
            if kind.starts_with("platform.") || routes.insert(*kind, idx).is_some() {
                return Err(BotError::DuplicateTaskKind(kind));
            }
        }
        if let Some(kind) =
            module.retried_kinds().iter().find(|k| !module.task_kinds().contains(k))
        {
            return Err(BotError::Other(format!(
                "{} retries {kind}, which it doesn't run",
                module.id()
            )));
        }
    }
    Ok(routes)
}

impl ModuleSet {
    pub fn new(modules: Vec<Box<dyn Module>>) -> Result<Self, BotError> {
        let mut seen = HashSet::new();
        let mut routes: HashMap<EventKind, Vec<usize>> = HashMap::new();

        for (idx, module) in modules.iter().enumerate() {
            let id = module.id();
            if !seen.insert(id) {
                return Err(BotError::Other(format!("duplicate module id: {id}")));
            }
            for kind in module.events() {
                routes.entry(*kind).or_default().push(idx);
            }
        }

        let task_routes = task_routes(&modules)?;

        Ok(Self { modules, routes, task_routes })
    }

    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        self.modules.iter().map(|m| m.id().to_owned()).collect()
    }

    /// Typing and audit log events are frequent, so only bots that use them ask.
    #[must_use]
    pub fn intents(&self) -> GatewayIntents {
        let mut intents = BASE_INTENTS;
        for (kind, intent) in [
            (EventKind::TypingStart, GatewayIntents::GUILD_MESSAGE_TYPING),
            (EventKind::AuditLogEntry, GatewayIntents::GUILD_MODERATION),
        ] {
            if self.routes.contains_key(&kind) {
                intents |= intent;
            }
        }
        intents
    }

    pub fn register_all(
        &self,
        builder: &mut RegistryBuilder,
    ) -> Result<(), OverlapError> {
        for module in &self.modules {
            module.register(builder)?;
        }
        Ok(())
    }

    pub fn register_shared(
        &self,
        builder: &mut RegistryBuilder,
        caps: &Capabilities,
    ) -> Result<(), OverlapError> {
        for module in &self.modules {
            module.register_shared(builder, caps)?;
        }
        Ok(())
    }

    #[must_use]
    pub fn capabilities(&self, app: Arc<AppState>) -> Arc<Capabilities> {
        let mut builder = CapabilityBuilder::new();
        for module in &self.modules {
            module.provide(&mut builder);
        }
        Arc::new(builder.build(app))
    }

    #[must_use]
    pub fn entity_jobs(&self, me: Identity) -> Vec<CronResult> {
        self.modules.iter().flat_map(|module| module.entity_jobs(me)).collect()
    }

    #[must_use]
    pub fn task_kinds(&self) -> Vec<&'static str> {
        self.modules.iter().flat_map(|module| module.task_kinds()).copied().collect()
    }

    #[must_use]
    pub fn retries(&self, kind: &str) -> bool {
        self.task_routes
            .get(kind)
            .and_then(|idx| self.modules.get(*idx))
            .is_some_and(|module| module.retried_kinds().contains(&kind))
    }

    pub async fn run_task(
        &self,
        cx: &TaskCtx<'_>,
        task: &Task,
    ) -> Option<Result<(), HandlerError>> {
        let idx = *self.task_routes.get(task.kind.as_str())?;
        let module = self.modules.get(idx)?;
        Some(module.run_task(cx, task).await)
    }

    pub fn start(&self, cx: &StartCtx<'_>) {
        for module in &self.modules {
            module.on_start(cx);
        }
    }

    pub async fn screen_message(&self, cx: &EventCtx<'_>, msg: &Message) -> Screen {
        let modules = self.admitted(cx, EventKind::Message, msg.guild_id).await;
        for module in modules {
            match module.screen_message(cx, msg).await {
                Ok(Screen::Pass) => {},
                Ok(Screen::Consumed) => return Screen::Consumed,
                Err(e) => {
                    error!(
                        module = module.id(),
                        event = ?EventKind::Message,
                        error = ?e,
                        "message screen failed",
                    );
                    return Screen::Consumed;
                },
            }
        }
        Screen::Pass
    }

    pub fn observe(&self, cx: &EventCtx<'_>, ev: &Event) {
        for module in &self.modules {
            module.observe(cx, ev);
        }
    }

    pub async fn dispatch(&self, cx: &EventCtx<'_>, ev: &FullEvent) {
        let Some(kind) = EventKind::of(ev) else {
            return;
        };

        let modules = self.admitted(cx, kind, guild_of(ev)).await;
        let results = join_all(modules.into_iter().map(|module| async move {
            (module.id(), module.on_event(cx, ev).await)
        }))
        .await;

        log_failures(kind, results);
    }

    pub async fn voice(
        &self,
        cx: &EventCtx<'_>,
        moved: &VoiceMove,
        state: &VoiceState,
    ) {
        let kind = EventKind::VoiceStateUpdate;
        let results = join_all(self.routed(kind).map(|module| async move {
            (module.id(), module.on_voice(cx, moved, state).await)
        }))
        .await;

        log_failures(kind, results);
    }

    async fn admitted(
        &self,
        cx: &EventCtx<'_>,
        kind: EventKind,
        guild: Option<GuildId>,
    ) -> Vec<&dyn Module> {
        let gate = if gated(kind) && self.routes.contains_key(&kind) {
            cx.caps.gate(Scope::new(guild, cx.me.slot)).await
        } else {
            None
        };

        self.routed(kind)
            .filter(|module| may_see(module.id(), kind, gate.as_ref()))
            .collect()
    }

    fn routed(&self, kind: EventKind) -> impl Iterator<Item = &dyn Module> {
        self.routes
            .get(&kind)
            .into_iter()
            .flatten()
            .filter_map(|idx| self.modules.get(*idx).map(AsRef::as_ref))
    }
}

#[derive(Default)]
pub struct ModuleList {
    modules: Vec<Box<dyn Module>>,
    errors: Vec<ModuleError>,
}

impl ModuleList {
    pub fn add(&mut self, module: impl Module) -> &mut Self {
        self.modules.push(Box::new(module));
        self
    }

    pub fn try_add<M: Module>(
        &mut self,
        module: Result<M, ModuleError>,
    ) -> &mut Self {
        if let Some(module) = self.take(module) {
            self.add(module);
        }
        self
    }

    pub fn take<T>(&mut self, value: Result<T, ModuleError>) -> Option<T> {
        match value {
            Ok(value) => Some(value),
            Err(e) => {
                self.errors.push(e);
                None
            },
        }
    }

    pub fn finish(self) -> Result<Assembly, BotError> {
        task_routes(&self.modules)?;
        if self.errors.is_empty() {
            Ok(Assembly { modules: self.modules })
        } else {
            Err(BotError::Modules(ModuleErrors(self.errors)))
        }
    }
}

pub struct Assembly {
    pub modules: Vec<Box<dyn Module>>,
}
