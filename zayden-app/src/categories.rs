use std::collections::HashMap;
use std::iter;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// A thread, its channel and its category.
const MOST_LEVELS: usize = 3;

type ByChannel = HashMap<i64, i64>;

#[derive(Default)]
pub struct Categories {
    guilds: Mutex<HashMap<i64, ByChannel>>,
}

impl Categories {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sync_guild(
        &self,
        guild: i64,
        channels: impl IntoIterator<Item = (i64, Option<i64>)>,
    ) {
        let channels = channels
            .into_iter()
            .filter_map(|(channel, category)| Some((channel, category?)))
            .collect();
        self.lock().insert(guild, channels);
    }

    pub fn drop_guild(&self, guild: i64) {
        self.lock().remove(&guild);
    }

    pub fn set(&self, guild: i64, channel: i64, category: Option<i64>) {
        if let Some(category) = category {
            self.lock().entry(guild).or_default().insert(channel, category);
        } else if let Some(channels) = self.lock().get_mut(&guild) {
            channels.remove(&channel);
        }
    }

    #[must_use]
    pub fn around(&self, guild: i64, channel: i64) -> Vec<i64> {
        let guilds = self.lock();
        let above = |channel: &i64| guilds.get(&guild)?.get(channel).copied();
        iter::successors(Some(channel), above).take(MOST_LEVELS).collect()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<i64, ByChannel>> {
        self.guilds.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
