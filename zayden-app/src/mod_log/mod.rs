mod event;

use std::collections::{BTreeSet, HashMap, HashSet};

pub use event::{Event, Flag, Row, Source};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgExecutor};

use crate::applications::Slot;
use crate::parents::ensure_guild;
use crate::tasks::{NewTask, ScheduledTasks};

pub const LOG_TASK: &str = "platform.log";

pub const KEEP_TRYING: SignedDuration = SignedDuration::from_hours(24);
const RETRY: SignedDuration = SignedDuration::from_mins(1);
const BACKOFF: u32 = 6;
const BLURPLE: u32 = 0x0072_89da;
const MAX_DESCRIPTION: usize = 4096;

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

    async fn load_each(
        executor: impl PgExecutor<'_>,
        guilds: &[i64],
    ) -> sqlx::Result<HashMap<i64, Self>> {
        let rows = sqlx::query!(
            "SELECT guild_id, source, channel_id FROM mod_log_channels
             WHERE guild_id = ANY($1)",
            guilds
        )
        .fetch_all(executor)
        .await?;
        let mut each: HashMap<i64, Self> = HashMap::new();
        for row in rows {
            let channels = each.entry(row.guild_id).or_default();
            channels.0.insert(row.source, row.channel_id);
        }
        Ok(each)
    }

    #[must_use]
    pub fn choice(&self, row: impl Into<Row>) -> Choice {
        self.0.get(row.into().key()).map_or(Choice::Follow, |channel| {
            channel.map_or(Choice::Off, Choice::Channel)
        })
    }

    #[must_use]
    pub fn channel(&self, event: Event) -> Option<i64> {
        self.channel_of(event)
    }

    #[must_use]
    pub fn channel_of(&self, row: impl Into<Row>) -> Option<i64> {
        let row = row.into();
        match self.choice(row) {
            Choice::Follow => self.channel_of(row.follows()?),
            Choice::Off => None,
            Choice::Channel(channel) => Some(channel),
        }
    }

    #[must_use]
    pub fn keeps_texts(&self) -> bool {
        [
            Event::MessagesEdited,
            Event::MessagesDeleted,
            Event::MessagesDeletedTogether,
        ]
        .into_iter()
        .any(|event| self.channel(event).is_some())
    }
}

impl FromIterator<(Row, Choice)> for Channels {
    fn from_iter<T: IntoIterator<Item = (Row, Choice)>>(choices: T) -> Self {
        let stored = choices.into_iter().filter_map(|(row, choice)| {
            let channel = match choice {
                Choice::Follow => return None,
                Choice::Off => None,
                Choice::Channel(channel) => Some(channel),
            };
            Some((row.key().to_owned(), channel))
        });
        Self(stored.collect())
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
    event: Event,
) -> sqlx::Result<Option<i64>> {
    Ok(Channels::load(executor, guild).await?.channel(event))
}

pub async fn keeping_texts(
    executor: impl PgExecutor<'_>,
    guilds: &[i64],
) -> sqlx::Result<HashSet<i64>> {
    let each = Channels::load_each(executor, guilds).await?;
    let keeping = each.into_iter().filter(|(_, channels)| channels.keeps_texts());
    Ok(keeping.map(|(guild, _)| guild).collect())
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
    row: impl Into<Row>,
    choice: Choice,
) -> sqlx::Result<()> {
    let key = row.into().key();
    let channel = match choice {
        Choice::Follow => {
            sqlx::query!(
                "DELETE FROM mod_log_channels WHERE guild_id = $1 AND source = $2",
                guild,
                key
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
        key,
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
    event: Event,
    key: &str,
    message: Value,
) -> sqlx::Result<bool> {
    let Some(channel) = channel(&mut *conn, guild, event).await? else {
        return Ok(false);
    };
    // Without the event, or what an older binary queued would be posted twice.
    let key = format!("{}:{key}", event.source().key());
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
    event: Event,
    affected: &[Source],
    change: Change<'_>,
) -> sqlx::Result<()> {
    let channels = Channels::load(&mut *conn, guild).await?;
    let told: BTreeSet<i64> = affected
        .iter()
        .flat_map(|source| source.events())
        .chain([&event])
        .filter_map(|event| channels.channel(*event))
        .collect();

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
