use std::collections::{BTreeSet, HashMap, HashSet};

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgExecutor};

use crate::applications::Slot;
use crate::logged_messages::forget_server;
use crate::parents::ensure_guild;
use crate::tasks::{NewTask, ScheduledTasks};

pub const LOG_TASK: &str = "platform.log";

pub const KEEP_TRYING: SignedDuration = SignedDuration::from_hours(24);
const RETRY: SignedDuration = SignedDuration::from_mins(1);
const BACKOFF: u32 = 6;
const BLURPLE: u32 = 0x0072_89da;
const MAX_DESCRIPTION: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// The channel for every source without a choice of its own.
    All,
    Infractions,
    Honeypot,
    RoleGrants,
    Tickets,
    Settings,
    Marketplace,
    MarketplaceReports,
    Server,
    Members,
    Joins,
    Voice,
    Messages,
}

impl Source {
    pub const EACH: [Self; 12] = [
        Self::Infractions,
        Self::Honeypot,
        Self::RoleGrants,
        Self::Tickets,
        Self::Settings,
        Self::Marketplace,
        Self::MarketplaceReports,
        Self::Server,
        Self::Members,
        Self::Joins,
        Self::Voice,
        Self::Messages,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Infractions => "infractions",
            Self::Honeypot => "honeypot",
            Self::RoleGrants => "role_grants",
            Self::Tickets => "tickets",
            Self::Settings => "settings",
            Self::Marketplace => "marketplace",
            Self::MarketplaceReports => "marketplace.reports",
            Self::Server => "server",
            Self::Members => "members",
            Self::Joins => "joins",
            Self::Voice => "voice",
            Self::Messages => "messages",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "Main log",
            Self::Infractions => "Infractions",
            Self::Honeypot => "Honeypot",
            Self::RoleGrants => "Roles",
            Self::Tickets => "Tickets",
            Self::Settings => "Settings",
            Self::Marketplace => "Marketplace",
            Self::MarketplaceReports => "Marketplace reports",
            Self::Server => "Server",
            Self::Members => "Members",
            Self::Joins => "Joins",
            Self::Voice => "Voice",
            Self::Messages => "Messages",
        }
    }

    #[must_use]
    pub const fn follows(self) -> Option<Self> {
        match self {
            Self::All | Self::Joins | Self::Voice | Self::Messages => None,
            Self::Infractions
            | Self::Honeypot
            | Self::RoleGrants
            | Self::Tickets
            | Self::Settings
            | Self::Marketplace
            | Self::Server
            | Self::Members => Some(Self::All),
            Self::MarketplaceReports => Some(Self::Marketplace),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Editor {
    pub user: i64,
    pub slot: Slot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Follow,
    Off,
    Channel(i64),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Channels(HashMap<String, Option<i64>>);

impl Channels {
    pub async fn load(
        executor: impl PgExecutor<'_>,
        guild: i64,
    ) -> sqlx::Result<Self> {
        let rows = sqlx::query!(
            "SELECT source, channel_id FROM mod_log_channels WHERE guild_id = $1",
            guild
        )
        .fetch_all(executor)
        .await?;
        Ok(Self(rows.into_iter().map(|row| (row.source, row.channel_id)).collect()))
    }

    #[must_use]
    pub fn choice(&self, source: Source) -> Choice {
        self.0.get(source.as_str()).map_or(Choice::Follow, |channel| {
            channel.map_or(Choice::Off, Choice::Channel)
        })
    }

    #[must_use]
    pub fn channel(&self, source: Source) -> Option<i64> {
        match self.choice(source) {
            Choice::Follow => self.channel(source.follows()?),
            Choice::Off => None,
            Choice::Channel(channel) => Some(channel),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogPayload {
    pub guild: i64,
    pub channel: i64,
    /// A finished message, as Discord takes it.
    pub message: Value,
    pub written_at: Timestamp,
    pub attempt: u32,
}

fn encode(payload: &LogPayload) -> sqlx::Result<Value> {
    serde_json::to_value(payload).map_err(|e| sqlx::Error::Encode(Box::new(e)))
}

pub async fn channel(
    executor: impl PgExecutor<'_>,
    guild: i64,
    source: Source,
) -> sqlx::Result<Option<i64>> {
    Ok(Channels::load(executor, guild).await?.channel(source))
}

pub async fn with_channel(
    executor: impl PgExecutor<'_>,
    source: Source,
    guilds: &[i64],
) -> sqlx::Result<HashSet<i64>> {
    let found = sqlx::query_scalar!(
        "SELECT guild_id FROM mod_log_channels
         WHERE source = $1 AND channel_id IS NOT NULL AND guild_id = ANY($2)",
        source.as_str(),
        guilds
    )
    .fetch_all(executor)
    .await?;
    Ok(found.into_iter().collect())
}

pub async fn lock(conn: &mut PgConnection, guild: i64) -> sqlx::Result<()> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('mod_log:' || $1::bigint::text, 0))",
        guild
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn choose(
    conn: &mut PgConnection,
    guild: i64,
    source: Source,
    choice: Choice,
) -> sqlx::Result<()> {
    if source == Source::Messages && !matches!(choice, Choice::Channel(_)) {
        forget_server(&mut *conn, guild).await?;
    }
    let channel = match choice {
        Choice::Follow => {
            sqlx::query!(
                "DELETE FROM mod_log_channels WHERE guild_id = $1 AND source = $2",
                guild,
                source.as_str()
            )
            .execute(conn)
            .await?;
            return Ok(());
        },
        Choice::Off => None,
        Choice::Channel(channel) => Some(channel),
    };

    ensure_guild(&mut *conn, guild).await?;
    sqlx::query!(
        "INSERT INTO mod_log_channels (guild_id, source, channel_id)
         VALUES ($1, $2, $3)
         ON CONFLICT (guild_id, source) DO UPDATE SET channel_id = EXCLUDED.channel_id",
        guild,
        source.as_str(),
        channel
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn write(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
    source: Source,
    key: &str,
    message: Value,
) -> sqlx::Result<bool> {
    let Some(channel) = channel(&mut *conn, guild, source).await? else {
        return Ok(false);
    };
    let key = format!("{}:{key}", source.as_str());
    send(conn, guild, slot, channel, &key, message).await
}

#[derive(Debug, Clone, Copy)]
pub struct Change<'a> {
    pub key: &'a str,
    pub title: &'a str,
    pub head: &'a [(&'a str, &'a str)],
    pub lines: &'a [String],
}

impl Change<'_> {
    fn message(self, by: i64) -> Value {
        let id = by.cast_unsigned();
        let mut text = vec![format!("**By:** <@{id}> (`{id}`)")];
        let head = self.head.iter();
        text.extend(head.map(|(label, value)| format!("**{label}:** {value}")));
        if !self.lines.is_empty() {
            text.push(String::new());
            text.extend_from_slice(self.lines);
        }
        let text: String = text.join("\n").chars().take(MAX_DESCRIPTION).collect();
        json!({
            "embeds": [{
                "title": self.title,
                "description": text,
                "color": BLURPLE,
                "timestamp": Timestamp::now().to_string(),
            }],
            "allowed_mentions": { "parse": [] },
        })
    }
}

pub async fn write_change(
    conn: &mut PgConnection,
    guild: i64,
    by: Editor,
    sources: &[Source],
    change: Change<'_>,
) -> sqlx::Result<()> {
    let channels = Channels::load(&mut *conn, guild).await?;
    let told: BTreeSet<i64> =
        sources.iter().filter_map(|source| channels.channel(*source)).collect();

    let at = Timestamp::now().as_microsecond();
    for channel in told {
        let key = format!("settings:{}:{channel}:{at}", change.key);
        let message = change.message(by.user);
        send(&mut *conn, guild, by.slot, channel, &key, message).await?;
    }
    Ok(())
}

pub async fn send(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
    channel: i64,
    key: &str,
    message: Value,
) -> sqlx::Result<bool> {
    let now = Timestamp::now();
    let payload =
        LogPayload { guild, channel, message, written_at: now, attempt: 0 };
    let task = NewTask {
        kind: LOG_TASK,
        key: format!("{guild}:{key}"),
        run_at: now,
        payload: encode(&payload)?,
    };
    Ok(ScheduledTasks::ensure_for_guild(conn, guild, slot, &[task]).await? == 1)
}

pub async fn retry(
    conn: &mut PgConnection,
    slot: Slot,
    key: &str,
    payload: &LogPayload,
) -> sqlx::Result<bool> {
    let now = Timestamp::now();
    let delay = RETRY * 2_i32.pow(payload.attempt.min(BACKOFF));
    let run_at = now.checked_add(delay).unwrap_or(Timestamp::MAX);
    if run_at.duration_since(payload.written_at) > KEEP_TRYING {
        return Ok(false);
    }

    let next =
        LogPayload { attempt: payload.attempt.saturating_add(1), ..payload.clone() };
    let task = NewTask {
        kind: LOG_TASK,
        key: key.to_owned(),
        run_at,
        payload: encode(&next)?,
    };
    ScheduledTasks::upsert_for_guild(conn, payload.guild, slot, &task).await
}
