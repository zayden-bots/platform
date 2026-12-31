use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use jiff::Timestamp;

const MINUTE_MS: i64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seat {
    pub channel: i64,
    pub deafened: bool,
    pub bot: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceMove {
    pub guild: i64,
    pub user: i64,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub at: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceMinutes {
    pub guild: i64,
    pub user: i64,
    pub minutes: i64,
}

/// `since` means nothing without seats, so a default entry is safe to settle.
#[derive(Default)]
struct GuildVoice {
    seats: HashMap<i64, Seat>,
    afk: Option<i64>,
    since: Timestamp,
    earned_ms: HashMap<i64, i64>,
}

impl GuildVoice {
    fn settle(&mut self, now: Timestamp) -> &mut Self {
        let elapsed = now.as_millisecond() - self.since.as_millisecond();
        self.since = now;
        if elapsed <= 0 {
            return self;
        }

        let afk = self.afk;
        let counts =
            |seat: &Seat| !seat.bot && !seat.deafened && Some(seat.channel) != afk;

        let mut company = HashMap::<i64, usize>::new();
        for seat in self.seats.values().filter(|seat| counts(seat)) {
            *company.entry(seat.channel).or_default() += 1;
        }

        for (user, seat) in &self.seats {
            if counts(seat) && company.get(&seat.channel).is_some_and(|n| *n >= 2) {
                *self.earned_ms.entry(*user).or_default() += elapsed;
            }
        }
        self
    }

    fn take(&mut self, guild: i64, taken: &mut Vec<VoiceMinutes>) {
        let seats = &self.seats;
        self.earned_ms.retain(|user, ms| {
            let minutes = *ms / MINUTE_MS;
            if minutes > 0 {
                taken.push(VoiceMinutes { guild, user: *user, minutes });
            }
            *ms %= MINUTE_MS;
            *ms > 0 && seats.contains_key(user)
        });
    }

    /// The AFK channel arrives once with the guild, so it must outlive the seats.
    fn is_idle(&self) -> bool {
        self.seats.is_empty() && self.earned_ms.is_empty() && self.afk.is_none()
    }
}

#[derive(Default)]
pub struct Presence {
    guilds: Mutex<HashMap<i64, GuildVoice>>,
}

impl Presence {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sync_guild(
        &self,
        guild: i64,
        afk: Option<i64>,
        seats: impl IntoIterator<Item = (i64, Seat)>,
        now: Timestamp,
    ) {
        let seats = seats.into_iter().collect();

        self.change(guild, now, |voice| {
            voice.seats = seats;
            voice.afk = afk;
        });
    }

    pub fn set_afk(&self, guild: i64, afk: Option<i64>, now: Timestamp) {
        self.change(guild, now, |voice| voice.afk = afk);
    }

    pub fn drop_guild(&self, guild: i64, now: Timestamp) {
        self.change(guild, now, |voice| {
            voice.seats.clear();
            voice.afk = None;
        });
    }

    pub fn update(
        &self,
        guild: i64,
        user: i64,
        seat: Option<Seat>,
        now: Timestamp,
    ) -> VoiceMove {
        let before = self.change(guild, now, |voice| match seat {
            Some(seat) => voice.seats.insert(user, seat),
            None => voice.seats.remove(&user),
        });

        VoiceMove {
            guild,
            user,
            from: before.map(|seat| seat.channel),
            to: seat.map(|seat| seat.channel),
            at: now,
        }
    }

    #[must_use]
    pub fn channel_of(&self, guild: i64, user: i64) -> Option<i64> {
        self.lock().get(&guild)?.seats.get(&user).map(|seat| seat.channel)
    }

    #[must_use]
    pub fn occupants(&self, guild: i64, channel: i64) -> Vec<i64> {
        self.seated(guild, |seat| seat.channel == channel)
    }

    /// Everyone in the channel except bots, deafened people included.
    #[must_use]
    pub fn humans(&self, guild: i64, channel: i64) -> Vec<i64> {
        self.seated(guild, |seat| seat.channel == channel && !seat.bot)
    }

    /// Whole minutes earned since the last take, by guild and user.
    #[must_use]
    pub fn take_minutes(&self, now: Timestamp) -> Vec<VoiceMinutes> {
        let mut taken = Vec::new();
        self.lock().retain(|guild, voice| {
            voice.settle(now).take(*guild, &mut taken);
            !voice.is_idle()
        });

        taken.sort_unstable_by_key(|entry| (entry.guild, entry.user));
        taken
    }

    /// Returns minutes that could not be saved, so the next take has them again.
    pub fn put_back(&self, minutes: &[VoiceMinutes]) {
        let mut guilds = self.lock();
        for entry in minutes {
            *guilds
                .entry(entry.guild)
                .or_default()
                .earned_ms
                .entry(entry.user)
                .or_default() += entry.minutes * MINUTE_MS;
        }
    }

    /// Settles first, so time up to `now` is earned under the state before the
    /// change.
    fn change<T>(
        &self,
        guild: i64,
        now: Timestamp,
        apply: impl FnOnce(&mut GuildVoice) -> T,
    ) -> T {
        apply(self.lock().entry(guild).or_default().settle(now))
    }

    fn seated(&self, guild: i64, wanted: impl Fn(&Seat) -> bool) -> Vec<i64> {
        let mut users = self
            .lock()
            .get(&guild)
            .into_iter()
            .flat_map(|voice| &voice.seats)
            .filter(|(_, seat)| wanted(seat))
            .map(|(user, _)| *user)
            .collect::<Vec<_>>();
        users.sort_unstable();
        users
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<i64, GuildVoice>> {
        self.guilds.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
