use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, PgExecutor};

use crate::applications::Slot;
use crate::parents::ensure_guild;
use crate::tasks::{NewTask, ScheduledTasks};

pub const LOG_TASK: &str = "platform.log";

pub const KEEP_TRYING: SignedDuration = SignedDuration::from_hours(24);
const RETRY: SignedDuration = SignedDuration::from_mins(1);
const BACKOFF: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Marketplace,
    MarketplaceReports,
}

impl Source {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Marketplace => "marketplace",
            Self::MarketplaceReports => "marketplace.reports",
        }
    }

    const fn follows(self) -> Self {
        match self {
            Self::Marketplace | Self::MarketplaceReports => Self::Marketplace,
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
    let channel = sqlx::query_scalar!(
        "SELECT channel_id FROM mod_log_channels
         WHERE guild_id = $1 AND source IN ($2, $3, 'all')
         ORDER BY source = 'all', source <> $2
         LIMIT 1",
        guild,
        source.as_str(),
        source.follows().as_str()
    )
    .fetch_optional(executor)
    .await?;
    Ok(channel.flatten())
}

pub async fn own_channel(
    executor: impl PgExecutor<'_>,
    guild: i64,
    source: Source,
) -> sqlx::Result<Option<i64>> {
    let channel = sqlx::query_scalar!(
        "SELECT channel_id FROM mod_log_channels WHERE guild_id = $1 AND source = $2",
        guild,
        source.as_str()
    )
    .fetch_optional(executor)
    .await?;
    Ok(channel.flatten())
}

pub async fn set_own_channel(
    conn: &mut PgConnection,
    guild: i64,
    source: Source,
    to: Option<i64>,
) -> sqlx::Result<()> {
    if to.is_some() {
        return store(conn, guild, source, to).await;
    }
    sqlx::query!(
        "DELETE FROM mod_log_channels WHERE guild_id = $1 AND source = $2",
        guild,
        source.as_str()
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn set_channel(
    conn: &mut PgConnection,
    guild: i64,
    source: Source,
    to: Option<i64>,
) -> sqlx::Result<()> {
    if channel(&mut *conn, guild, source).await? == to {
        return Ok(());
    }
    store(conn, guild, source, to).await
}

async fn store(
    conn: &mut PgConnection,
    guild: i64,
    source: Source,
    to: Option<i64>,
) -> sqlx::Result<()> {
    ensure_guild(&mut *conn, guild).await?;
    sqlx::query!(
        "INSERT INTO mod_log_channels (guild_id, source, channel_id)
         VALUES ($1, $2, $3)
         ON CONFLICT (guild_id, source) DO UPDATE SET channel_id = EXCLUDED.channel_id",
        guild,
        source.as_str(),
        to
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

    let now = Timestamp::now();
    let payload =
        LogPayload { guild, channel, message, written_at: now, attempt: 0 };
    let task = NewTask {
        kind: LOG_TASK,
        key: format!("{guild}:{}:{key}", source.as_str()),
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
