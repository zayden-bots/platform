use std::borrow::Cow;

use async_trait::async_trait;
use serenity::all::{
    CommandInteraction,
    CreateCommand,
    FullEvent,
    Message,
    VoiceState,
};
use zayden_app::entitlement::Tier;
use zayden_app::presence::VoiceMove;
use zayden_app::tasks::Task;

use crate::Identity;
use crate::capability::{Capabilities, CapabilityBuilder};
use crate::cooldown::Cooldown;
use crate::cron::{CronCtx, CronResult, WorkerJobResult};
use crate::ctx::{
    AutocompleteCtx,
    ComponentCtx,
    EventCtx,
    InvocationCtx,
    ModalCtx,
    StartCtx,
    TaskCtx,
};
use crate::dispatch_map::OverlapError;
use crate::error::{HandlerError, ModuleError};
use crate::fragment::serialized_name;
use crate::guard::Guard;
use crate::registry::RegistryBuilder;
use crate::scope::{CommandMetadata, CommandScope, IdMatch};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventKind {
    GuildCreate,
    GuildMemberAddition,
    GuildMemberRemoval,
    Message,
    MessageUpdate,
    MessageDelete,
    ReactionAdd,
    ReactionRemove,
    PresenceUpdate,
    Ready,
    VoiceStateUpdate,
    ThreadCreate,
    ThreadDelete,
    ChannelDelete,
    TypingStart,
    AuditLogEntry,
}

impl EventKind {
    #[must_use]
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "FullEvent is non_exhaustive; unrouted kinds are None"
    )]
    pub const fn of(ev: &FullEvent) -> Option<Self> {
        match ev {
            FullEvent::GuildCreate { .. } => Some(Self::GuildCreate),
            FullEvent::GuildMemberAddition { .. } => Some(Self::GuildMemberAddition),
            FullEvent::GuildMemberRemoval { .. } => Some(Self::GuildMemberRemoval),
            FullEvent::Message { .. } => Some(Self::Message),
            FullEvent::MessageUpdate { .. } => Some(Self::MessageUpdate),
            FullEvent::MessageDelete { .. } => Some(Self::MessageDelete),
            FullEvent::ReactionAdd { .. } => Some(Self::ReactionAdd),
            FullEvent::ReactionRemove { .. } => Some(Self::ReactionRemove),
            FullEvent::PresenceUpdate { .. } => Some(Self::PresenceUpdate),
            FullEvent::Ready { .. } => Some(Self::Ready),
            FullEvent::ThreadCreate { .. } => Some(Self::ThreadCreate),
            FullEvent::ThreadDelete { .. } => Some(Self::ThreadDelete),
            FullEvent::ChannelDelete { .. } => Some(Self::ChannelDelete),
            FullEvent::TypingStart { .. } => Some(Self::TypingStart),
            FullEvent::GuildAuditLogEntryCreate { .. } => Some(Self::AuditLogEntry),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Pass,
    Consumed,
}

#[async_trait]
pub trait Module: Send + Sync + 'static {
    fn id(&self) -> &'static str;

    fn register(&self, b: &mut RegistryBuilder) -> Result<(), OverlapError>;

    /// Runs after every module's `register`, with every offered capability.
    fn register_shared(
        &self,
        _b: &mut RegistryBuilder,
        _caps: &Capabilities,
    ) -> Result<(), OverlapError> {
        Ok(())
    }

    fn events(&self) -> &'static [EventKind] {
        &[]
    }

    fn provide(&self, _caps: &mut CapabilityBuilder) {}

    /// Runs before every other message handler, for non-bot authors only.
    /// Returning `Consumed` stops all further handling of the message.
    async fn screen_message(
        &self,
        _cx: &EventCtx<'_>,
        _msg: &Message,
    ) -> Result<Screen, HandlerError> {
        Ok(Screen::Pass)
    }

    async fn on_event(
        &self,
        _cx: &EventCtx<'_>,
        _ev: &FullEvent,
    ) -> Result<(), HandlerError> {
        Ok(())
    }

    /// Runs for every voice change, even while the module is off, so it can clean
    /// up. Calls for the same member can overlap or finish out of order;
    /// `app.presence` is current.
    async fn on_voice(
        &self,
        _cx: &EventCtx<'_>,
        _moved: &VoiceMove,
        _state: &VoiceState,
    ) -> Result<(), HandlerError> {
        Ok(())
    }

    /// Runs in every bot process.
    fn entity_jobs(&self, _me: Identity) -> Vec<CronResult> {
        Vec::new()
    }

    /// Kinds this module runs from `scheduled_tasks`; unique across a bot's modules.
    fn task_kinds(&self) -> &'static [&'static str] {
        &[]
    }

    /// Kinds from `task_kinds` that run again, up to `MAX_ATTEMPTS` times in all,
    /// when they fail, panic or time out. They have to be safe to repeat.
    fn retried_kinds(&self) -> &'static [&'static str] {
        &[]
    }

    async fn run_task(
        &self,
        _cx: &TaskCtx<'_>,
        _task: &Task,
    ) -> Result<(), HandlerError> {
        Ok(())
    }

    /// Runs once per process, on the first `Ready`.
    fn on_start(&self, _cx: &StartCtx<'_>) {}
}

pub trait WorkerModule: Send + Sync + 'static {
    fn id(&self) -> &'static str;

    fn jobs(&self) -> Vec<WorkerJobResult>;

    fn on_start(&self, _cx: &CronCtx) {}
}

pub fn require<T>(
    module: &'static str,
    key: &'static str,
    value: Option<T>,
) -> Result<T, ModuleError> {
    value.ok_or(ModuleError::MissingConfig { module, key })
}

#[async_trait]
pub trait ModuleCommand: Send + Sync {
    fn name(&self) -> Cow<'static, str> {
        Cow::Owned(serialized_name(&self.definition()))
    }

    fn definition(&self) -> CreateCommand<'static>;

    fn module(&self) -> Option<&'static str> {
        None
    }

    fn scope(&self) -> CommandScope {
        CommandScope::Global
    }

    fn metadata(&self) -> CommandMetadata {
        CommandMetadata::default()
    }

    /// Source of truth for enforcement; defaults to `metadata().cooldown`.
    fn cooldown(&self, _interaction: &CommandInteraction) -> Option<Cooldown> {
        self.metadata().cooldown
    }

    async fn run(&self, cx: &InvocationCtx<'_>) -> Result<(), HandlerError>;
}

#[async_trait]
pub trait ModuleComponent: Send + Sync {
    fn id_match(&self) -> IdMatch;

    fn guard(&self, custom_id: &str) -> Guard;

    fn module(&self) -> Option<&'static str> {
        None
    }

    fn keep_when_disabled(&self) -> bool {
        false
    }

    fn required_tier(&self) -> Tier {
        Tier::Free
    }

    async fn run(&self, cx: &ComponentCtx<'_>) -> Result<(), HandlerError>;
}

#[async_trait]
pub trait ModuleModal: Send + Sync {
    fn id_match(&self) -> IdMatch;

    fn guard(&self, custom_id: &str) -> Guard;

    fn module(&self) -> Option<&'static str> {
        None
    }

    fn required_tier(&self) -> Tier {
        Tier::Free
    }

    async fn run(&self, cx: &ModalCtx<'_>) -> Result<(), HandlerError>;
}

#[async_trait]
pub trait ModuleAutocomplete: Send + Sync {
    fn command(&self) -> Cow<'static, str>;
    async fn run(&self, cx: &AutocompleteCtx<'_>) -> Result<(), HandlerError>;
}
