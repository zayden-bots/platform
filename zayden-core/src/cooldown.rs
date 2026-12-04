use std::hash::Hash;
use std::time::{Duration, Instant};

use moka::Expiry;
use moka::ops::compute::Op;
use moka::sync::Cache;
use serenity::all::{GenericChannelId, GuildId, UserId};
use zayden_app::entitlement::Tier;

pub const DEFAULT_CAPACITY: u64 = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CooldownScope {
    #[default]
    User,
    GuildUser,
    Guild,
    Channel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CooldownSubject {
    User(UserId),
    GuildUser(GuildId, UserId),
    Guild(GuildId),
    Channel(GenericChannelId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CooldownPeriod {
    Fixed(Duration),
    PerTier {
        free: Option<Duration>,
        pro: Option<Duration>,
        ultra: Option<Duration>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cooldown {
    pub period: CooldownPeriod,
    pub scope: CooldownScope,
    pub bucket: Option<&'static str>,
    pub message: Option<&'static str>,
    pub release_on_error: bool,
}

impl Cooldown {
    #[must_use]
    pub const fn new(period: Duration, scope: CooldownScope) -> Self {
        Self {
            period: CooldownPeriod::Fixed(period),
            scope,
            bucket: None,
            message: None,
            release_on_error: false,
        }
    }

    #[must_use]
    pub const fn tiered(
        free: Option<Duration>,
        pro: Option<Duration>,
        ultra: Option<Duration>,
        scope: CooldownScope,
    ) -> Self {
        Self {
            period: CooldownPeriod::PerTier { free, pro, ultra },
            scope,
            bucket: None,
            message: None,
            release_on_error: false,
        }
    }

    #[must_use]
    pub const fn shared(mut self, bucket: &'static str) -> Self {
        self.bucket = Some(bucket);
        self
    }

    #[must_use]
    pub const fn with_message(mut self, message: &'static str) -> Self {
        self.message = Some(message);
        self
    }

    #[must_use]
    pub const fn release_on_error(mut self) -> Self {
        self.release_on_error = true;
        self
    }

    #[must_use]
    pub const fn period_for(self, tier: Tier) -> Option<Duration> {
        match self.period {
            CooldownPeriod::Fixed(period) => Some(period),
            CooldownPeriod::PerTier { free, pro, ultra } => match tier {
                Tier::Free => free,
                Tier::Pro => pro,
                Tier::Ultra => ultra,
            },
        }
    }

    #[must_use]
    pub fn bucket_or<'a>(&self, command: &'a str) -> &'a str
    where
        'static: 'a,
    {
        self.bucket.unwrap_or(command)
    }

    // Guild scopes fall back to the user when there is no guild.
    #[must_use]
    pub const fn subject(
        self,
        guild: Option<GuildId>,
        channel: GenericChannelId,
        user: UserId,
    ) -> CooldownSubject {
        match (self.scope, guild) {
            (CooldownScope::GuildUser, Some(guild)) => {
                CooldownSubject::GuildUser(guild, user)
            },
            (CooldownScope::Guild, Some(guild)) => CooldownSubject::Guild(guild),
            (CooldownScope::Channel, _) => CooldownSubject::Channel(channel),
            _ => CooldownSubject::User(user),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Stamp {
    at: Instant,
    period: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease(Instant);

struct PeriodExpiry;

impl<K> Expiry<K, Stamp> for PeriodExpiry {
    fn expire_after_create(
        &self,
        _key: &K,
        value: &Stamp,
        _created_at: Instant,
    ) -> Option<Duration> {
        Some(value.period)
    }

    fn expire_after_update(
        &self,
        _key: &K,
        value: &Stamp,
        _updated_at: Instant,
        _duration_until_expiry: Option<Duration>,
    ) -> Option<Duration> {
        Some(value.period)
    }
}

pub struct Cooldowns<K> {
    cache: Cache<K, Stamp>,
}

impl<K: Hash + Eq + Clone + Send + Sync + 'static> Cooldowns<K> {
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY)
    }

    #[must_use]
    pub fn with_capacity(capacity: u64) -> Self {
        Self {
            cache: Cache::builder()
                .max_capacity(capacity)
                .expire_after(PeriodExpiry)
                .build(),
        }
    }

    /// Err carries the time left when `key` is still cooling down.
    pub fn try_acquire(&self, key: K, period: Duration) -> Result<Lease, Duration> {
        let now = Instant::now();
        let mut blocked = None;

        self.cache.entry(key).and_compute_with(|existing| {
            let remaining = existing.map_or(Duration::ZERO, |entry| {
                period.saturating_sub(
                    now.saturating_duration_since(entry.into_value().at),
                )
            });
            if remaining.is_zero() {
                Op::Put(Stamp { at: now, period })
            } else {
                blocked = Some(remaining);
                Op::Nop
            }
        });

        blocked.map_or(Ok(Lease(now)), Err)
    }

    pub fn release(&self, key: K, lease: Lease) {
        self.cache.entry(key).and_compute_with(|existing| match existing {
            Some(entry) if entry.value().at == lease.0 => Op::Remove,
            _ => Op::Nop,
        });
    }
}

impl<K: Hash + Eq + Clone + Send + Sync + 'static> Default for Cooldowns<K> {
    fn default() -> Self {
        Self::new()
    }
}

#[must_use]
pub fn whole_secs(remaining: Duration) -> i64 {
    let secs = remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0);
    i64::try_from(secs).unwrap_or(i64::MAX).max(1)
}

#[must_use]
pub fn message(lead: Option<&str>, remaining: Duration, now_unix: i64) -> String {
    let ready = now_unix.saturating_add(whole_secs(remaining));
    format!("{} Try again <t:{ready}:R>.", lead.unwrap_or("You're on cooldown."))
}
