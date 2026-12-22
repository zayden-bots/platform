use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures::future::join_all;
use serenity::all::{FullEvent, GatewayIntents, Message};
use tracing::error;
use zayden_app::state::AppState;
use zayden_app::tasks::Task;
use zayden_core::ctx::{EventCtx, StartCtx, TaskCtx};
use zayden_core::module::{EventKind, Module, Screen};
use zayden_core::{
    Capabilities,
    CapabilityBuilder,
    CronResult,
    HandlerError,
    Identity,
    ModuleError,
    OverlapError,
    RegistryBuilder,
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

    /// Typing events arrive for every channel, so only bots that use them ask.
    #[must_use]
    pub fn intents(&self) -> GatewayIntents {
        if self.routes.contains_key(&EventKind::TypingStart) {
            BASE_INTENTS | GatewayIntents::GUILD_MESSAGE_TYPING
        } else {
            BASE_INTENTS
        }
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
        for module in self.routed(EventKind::Message) {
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

    pub async fn dispatch(&self, cx: &EventCtx<'_>, ev: &FullEvent) {
        let Some(kind) = EventKind::of(ev) else {
            return;
        };

        let results = join_all(self.routed(kind).map(|module| async move {
            (module.id(), module.on_event(cx, ev).await)
        }))
        .await;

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
