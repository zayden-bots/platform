use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::Arc;

use serenity::all::GuildId;
use tracing::warn;
use zayden_app::applications::Slot;
use zayden_app::modules::ModuleStates;
use zayden_app::state::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    pub guild: Option<GuildId>,
    pub slot: Slot,
}

impl Scope {
    #[must_use]
    pub const fn new(guild: Option<GuildId>, slot: Slot) -> Self {
        Self { guild, slot }
    }
}

type Entry = (&'static str, Box<dyn Any + Send + Sync>);

#[derive(Default)]
pub struct CapabilityBuilder {
    entries: HashMap<TypeId, Vec<Entry>>,
}

impl CapabilityBuilder {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn offer<C: ?Sized + Send + Sync + 'static>(
        &mut self,
        module: &'static str,
        cap: Arc<C>,
    ) {
        self.entries
            .entry(TypeId::of::<Arc<C>>())
            .or_default()
            .push((module, Box::new(cap)));
    }

    #[must_use]
    pub fn build(self, app: Arc<AppState>) -> Capabilities {
        Capabilities { entries: self.entries, app }
    }
}

pub struct Capabilities {
    entries: HashMap<TypeId, Vec<Entry>>,
    app: Arc<AppState>,
}

impl Capabilities {
    #[must_use]
    pub fn empty(app: Arc<AppState>) -> Self {
        CapabilityBuilder::new().build(app)
    }

    /// First enabled provider in registration order.
    pub async fn get<C: ?Sized + Send + Sync + 'static>(
        &self,
        scope: Scope,
    ) -> Option<Arc<C>> {
        let entries = self.entries.get(&TypeId::of::<Arc<C>>())?;
        let states = self.states(scope).await?;

        entries
            .iter()
            .filter(|(module, _)| enabled(states.as_deref(), module))
            .find_map(downcast)
            .map(|(_, cap)| cap)
    }

    pub async fn all<C: ?Sized + Send + Sync + 'static>(
        &self,
        scope: Scope,
    ) -> Vec<(&'static str, Arc<C>)> {
        let Some(entries) = self.entries.get(&TypeId::of::<Arc<C>>()) else {
            return Vec::new();
        };
        let Some(states) = self.states(scope).await else {
            return Vec::new();
        };

        entries
            .iter()
            .filter(|(module, _)| enabled(states.as_deref(), module))
            .filter_map(downcast)
            .collect()
    }

    /// Every provider in registration order, enabled or not; for registration only.
    #[must_use]
    pub fn offered<C: ?Sized + Send + Sync + 'static>(
        &self,
    ) -> Vec<(&'static str, Arc<C>)> {
        self.entries
            .get(&TypeId::of::<Arc<C>>())
            .into_iter()
            .flatten()
            .filter_map(downcast)
            .collect()
    }

    /// `None` fails closed; `Some(None)` applies no filter.
    async fn states(&self, scope: Scope) -> Option<Option<Arc<ModuleStates>>> {
        let Some(guild) = scope.guild else {
            return Some(None);
        };

        match self.app.modules.states(guild.get().cast_signed(), scope.slot).await {
            Ok(states) => Some(Some(states)),
            Err(e) => {
                warn!(
                    error = ?e,
                    guild_id = %guild,
                    slot = scope.slot.as_str(),
                    "failed to read module states; no capability provided"
                );
                None
            },
        }
    }
}

fn downcast<C: ?Sized + Send + Sync + 'static>(
    (module, cap): &Entry,
) -> Option<(&'static str, Arc<C>)> {
    cap.downcast_ref::<Arc<C>>().map(|cap| (*module, Arc::clone(cap)))
}

fn enabled(states: Option<&ModuleStates>, module: &str) -> bool {
    states.is_none_or(|states| states.get(module) != Some(&false))
}
