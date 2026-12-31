mod channels;
mod entry;

use std::time::Duration;

pub use channels::{set_channels, test};
pub use entry::{Entry, mention};
use jiff::Timestamp;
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

pub enum Unsent {
    Refused(HandlerError),
    Failed(HandlerError),
}

fn number(message: &mut Value, nonce: String) {
    if let Some(fields) = message.as_object_mut() {
        fields.entry("nonce").or_insert_with(|| nonce.into());
        fields.insert("enforce_nonce".to_owned(), true.into());
    }
}

async fn attempt(
    http: &Http,
    channel: i64,
    key: &str,
    message: &Value,
) -> Result<(), Unsent> {
    let to = ChannelId::new(as_u64(channel)).widen();
    let send = http.send_message(to, Vec::new(), message);
    match timeout(SEND_WITHIN, send).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(error)) if arrived(&error) => {
            warn!(?error, key, "answer to a log entry not read");
            Ok(())
        },
        Ok(Err(error)) if !is_transient(&error) => {
            Err(Unsent::Refused(error.into()))
        },
        Ok(Err(error)) => Err(Unsent::Failed(error.into())),
        Err(elapsed) => Err(Unsent::Failed(HandlerError::new(elapsed))),
    }
}

fn numbered(channel: i64, post: Post<'_>) -> sqlx::Result<(String, Value)> {
    let mut message = encode(&post.allowed_mentions(CreateAllowedMentions::new()))?;
    let at = Timestamp::now().as_microsecond();
    // 16 digits and 6 more, of the 25 characters that Discord takes.
    let key = format!("{at}{:06}", as_u64(channel) % 1_000_000);
    number(&mut message, key.clone());
    Ok((key, message))
}

pub async fn post_once(
    http: &Http,
    channel: i64,
    post: Post<'_>,
) -> Result<(), Unsent> {
    let (key, message) =
        numbered(channel, post).map_err(|error| Unsent::Refused(error.into()))?;
    attempt(http, channel, &key, &message).await
}

pub async fn post_now(
    http: &Http,
    pool: &PgPool,
    guild: i64,
    slot: Slot,
    channel: i64,
    post: Post<'_>,
) -> Result<(), HandlerError> {
    let (key, message) = numbered(channel, post)?;
    let error = match attempt(http, channel, &key, &message).await {
        Ok(()) => return Ok(()),
        Err(Unsent::Refused(error)) => return Err(error),
        Err(Unsent::Failed(error)) => error,
    };
    warn!(?error, guild, channel, "log entries failed, trying again later");
    let mut conn = pool.acquire().await?;
    mod_log::send(&mut conn, guild, slot, channel, &key, message).await?;
    Ok(())
}

pub async fn deliver(
    http: &Http,
    pool: &PgPool,
    slot: Slot,
    task: &Task,
) -> Result<(), HandlerError> {
    let entry: LogPayload = task.payload().map_err(HandlerError::new)?;
    let mut message = entry.message.clone();
    number(&mut message, task.id.to_string());

    let error = match attempt(http, entry.channel, &task.key, &message).await {
        Ok(()) => return Ok(()),
        Err(Unsent::Refused(error)) => return Err(error),
        Err(Unsent::Failed(error)) => error,
    };

    let mut conn = pool.acquire().await?;
    if mod_log::retry(&mut conn, slot, &task.key, &entry).await? {
        let (key, attempt) = (&task.key, entry.attempt);
        warn!(?error, key, attempt, "log entry failed, trying again later");
        return Ok(());
    }
    Err(error)
}
