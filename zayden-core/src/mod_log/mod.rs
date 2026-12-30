mod channels;
mod entry;

use std::time::Duration;

pub use channels::{set_channels, test};
pub use entry::{Entry, mention};
use serde_json::Value;
use serenity::all::{ChannelId, CreateAllowedMentions, Http, HttpError, RoleId};
use sqlx::{PgConnection, PgPool};
use tokio::time::timeout;
use tracing::warn;
use zayden_app::applications::Slot;
use zayden_app::mod_log::{self, LogPayload, Source};
use zayden_app::tasks::Task;

use crate::error::HandlerError;
use crate::post::Post;
use crate::retry::is_transient;
use crate::snowflake::as_u64;

/// Shorter than the runner's own limit, which would drop the entry.
const SEND_WITHIN: Duration = Duration::from_secs(60);

pub async fn write(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
    source: Source,
    key: &str,
    post: Post<'_>,
) -> sqlx::Result<bool> {
    let quiet = post.allowed_mentions(CreateAllowedMentions::new());
    queue(conn, guild, slot, source, key, &quiet).await
}

pub async fn write_to(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
    source: Source,
    key: &str,
    post: Post<'_>,
    role: RoleId,
) -> sqlx::Result<bool> {
    let mentions = CreateAllowedMentions::new().roles(vec![role]);
    let post = post.allowed_mentions(mentions);
    queue(conn, guild, slot, source, key, &post).await
}

pub(crate) fn quiet(entry: &Entry) -> sqlx::Result<Value> {
    encode(&entry.post().allowed_mentions(CreateAllowedMentions::new()))
}

async fn queue(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
    source: Source,
    key: &str,
    post: &Post<'_>,
) -> sqlx::Result<bool> {
    mod_log::write(conn, guild, slot, source, key, encode(post)?).await
}

fn encode(post: &Post<'_>) -> sqlx::Result<Value> {
    serde_json::to_value(post.to_message())
        .map_err(|e| sqlx::Error::Encode(Box::new(e)))
}

fn arrived(error: &serenity::Error) -> bool {
    matches!(
        error,
        serenity::Error::Http(HttpError::Request(e)) if e.is_decode() || e.is_body()
    )
}

pub async fn deliver(
    http: &Http,
    pool: &PgPool,
    slot: Slot,
    task: &Task,
) -> Result<(), HandlerError> {
    let entry: LogPayload = task.payload().map_err(HandlerError::new)?;
    let channel = ChannelId::new(as_u64(entry.channel)).widen();
    let mut message = entry.message.clone();
    if let Some(fields) = message.as_object_mut() {
        // Discord ignores a second message with the same nonce for a few minutes.
        fields.insert("nonce".to_owned(), task.id.to_string().into());
        fields.insert("enforce_nonce".to_owned(), true.into());
    }

    let send = http.send_message(channel, Vec::new(), &message);
    let error = match timeout(SEND_WITHIN, send).await {
        Ok(Ok(_)) => return Ok(()),
        Ok(Err(error)) if arrived(&error) => {
            warn!(?error, key = task.key, "answer to a log entry not read");
            return Ok(());
        },
        Ok(Err(error)) if !is_transient(&error) => return Err(error.into()),
        Ok(Err(error)) => HandlerError::from(error),
        Err(elapsed) => HandlerError::new(elapsed),
    };

    let mut conn = pool.acquire().await?;
    if mod_log::retry(&mut conn, slot, &task.key, &entry).await? {
        let (key, attempt) = (&task.key, entry.attempt);
        warn!(?error, key, attempt, "log entry failed, trying again later");
        return Ok(());
    }
    Err(error)
}
