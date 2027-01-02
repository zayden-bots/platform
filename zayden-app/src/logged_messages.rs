use std::collections::HashMap;

use jiff::{SignedDuration, Timestamp};
use jiff_sqlx::ToSqlx;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgExecutor, PgPool};
use tracing::warn;

use crate::applications::{ApplicationError, Keyring, SealedMessage, SealedToken};
use crate::entitlement::Tier;
use crate::mod_log::{Channels, keeping_texts, lock};

pub const LEFT_OUT_FOR: SignedDuration = window(Tier::Ultra);
const PURGED_AT_ONCE: i64 = 10_000;

#[must_use]
pub const fn window(tier: Tier) -> SignedDuration {
    match tier {
        Tier::Free => SignedDuration::from_hours(24),
        Tier::Pro => SignedDuration::from_hours(7 * 24),
        Tier::Ultra => SignedDuration::from_hours(30 * 24),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    #[serde(skip)]
    pub author: i64,
    pub name: String,
    pub bot: bool,
    pub text: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub message: i64,
    pub guild: i64,
    pub said: Option<Said>,
    pub expires_at: Timestamp,
}

#[expect(
    trivial_casts,
    reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because TIMESTAMPTZ and arrays with nulls have no built-in mapping"
)]
pub async fn keep(
    conn: &mut PgConnection,
    keyring: &Keyring,
    messages: &[Kept],
) -> Result<(), ApplicationError> {
    let mut ids = Vec::with_capacity(messages.len());
    let mut guilds = Vec::with_capacity(messages.len());
    let mut authors = Vec::with_capacity(messages.len());
    let mut keys = Vec::with_capacity(messages.len());
    let mut nonces = Vec::with_capacity(messages.len());
    let mut ciphertexts = Vec::with_capacity(messages.len());
    let mut expiries = Vec::with_capacity(messages.len());
    for kept in messages {
        let sealed = match &kept.said {
            Some(said) => Some(seal(keyring, kept, said)?),
            None => None,
        };
        ids.push(kept.message);
        guilds.push(kept.guild);
        authors.push(kept.said.as_ref().map(|said| said.author));
        keys.push(sealed.as_ref().map(|sealed| sealed.key_id));
        let (nonce, ciphertext) =
            sealed.map(|sealed| (sealed.nonce, sealed.ciphertext)).unzip();
        nonces.push(nonce);
        ciphertexts.push(ciphertext);
        expiries.push(kept.expires_at.to_sqlx());
    }

    sqlx::query!(
        "INSERT INTO logged_messages
             (message_id, guild_id, author_id, key_id, nonce, ciphertext, expires_at)
         SELECT * FROM unnest(
             $1::bigint[], $2::bigint[], $3::bigint[], $4::smallint[],
             $5::bytea[], $6::bytea[], $7::timestamptz[]
         )
         ON CONFLICT (message_id) DO UPDATE SET
             author_id = EXCLUDED.author_id,
             key_id = EXCLUDED.key_id,
             nonce = EXCLUDED.nonce,
             ciphertext = EXCLUDED.ciphertext,
             expires_at = EXCLUDED.expires_at",
        &ids,
        &guilds,
        &authors as &[Option<i64>],
        &keys as &[Option<i16>],
        &nonces as &[Option<Vec<u8>>],
        &ciphertexts as &[Option<Vec<u8>>],
        &expiries as &[jiff_sqlx::Timestamp],
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn read(
    executor: impl PgExecutor<'_>,
    keyring: &Keyring,
    messages: &[i64],
) -> sqlx::Result<HashMap<i64, Kept>> {
    let rows = sqlx::query!(
        r#"SELECT message_id, guild_id, author_id, key_id, nonce, ciphertext,
               expires_at AS "expires_at: jiff_sqlx::Timestamp"
           FROM logged_messages
           WHERE message_id = ANY($1) AND expires_at > now()"#,
        messages
    )
    .fetch_all(executor)
    .await?;

    let kept = rows.into_iter().filter_map(|row| {
        let message = row.message_id;
        let said = match (row.author_id, row.key_id, row.nonce, row.ciphertext) {
            (Some(author), Some(key_id), Some(nonce), Some(ciphertext)) => {
                let sealed = SealedToken { key_id, nonce, ciphertext };
                let of = SealedMessage { message, guild: row.guild_id, author };
                Some(open(keyring, of, &sealed)?)
            },
            _ => None,
        };
        let expires_at = row.expires_at.to_jiff();
        Some((message, Kept { message, guild: row.guild_id, said, expires_at }))
    });
    Ok(kept.collect())
}

pub async fn forget(
    executor: impl PgExecutor<'_>,
    messages: &[i64],
) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM logged_messages WHERE message_id = ANY($1)", messages)
        .execute(executor)
        .await?;
    Ok(())
}

pub async fn forget_server(
    executor: impl PgExecutor<'_>,
    guild: i64,
) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM logged_messages WHERE guild_id = $1", guild)
        .execute(executor)
        .await?;
    Ok(())
}

pub async fn purge(pool: &PgPool) -> sqlx::Result<u64> {
    let mut purged = 0;
    loop {
        let expired = sqlx::query!(
            "DELETE FROM logged_messages WHERE message_id IN (
                 SELECT message_id FROM logged_messages
                 WHERE expires_at <= now() LIMIT $1
             )",
            PURGED_AT_ONCE
        )
        .execute(pool)
        .await?
        .rows_affected();
        purged += expired;
        if expired == 0 {
            break;
        }
    }

    let kept = sqlx::query!(
        r#"SELECT id, EXISTS (
               SELECT 1 FROM guild_presence
               JOIN applications USING (application_id)
               WHERE guild_id = guilds.id AND slot = 'zayden' AND left_at IS NULL
           ) AS "has_zayden!"
           FROM guilds
           WHERE EXISTS (SELECT 1 FROM logged_messages WHERE guild_id = guilds.id)"#
    )
    .fetch_all(pool)
    .await?;
    let ids: Vec<i64> = kept.iter().map(|guild| guild.id).collect();
    let keeping = keeping_texts(pool, &ids).await?;
    for guild in kept {
        if !(guild.has_zayden && keeping.contains(&guild.id)) {
            purged += purge_server(pool, guild.id, guild.has_zayden).await?;
        }
    }
    Ok(purged)
}

async fn purge_server(
    pool: &PgPool,
    guild: i64,
    has_zayden: bool,
) -> sqlx::Result<u64> {
    let mut purged = 0;
    loop {
        let mut tx = pool.begin().await?;
        // A log that was just switched on already has texts that it needs.
        lock(&mut tx, guild).await?;
        if has_zayden && Channels::load(&mut *tx, guild).await?.keeps_texts() {
            return Ok(purged);
        }
        let unwanted = sqlx::query!(
            "DELETE FROM logged_messages WHERE message_id IN (
                 SELECT message_id FROM logged_messages WHERE guild_id = $1 LIMIT $2
             )",
            guild,
            PURGED_AT_ONCE
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        purged += unwanted;
        if unwanted == 0 {
            return Ok(purged);
        }
    }
}

fn seal(
    keyring: &Keyring,
    kept: &Kept,
    said: &Said,
) -> Result<SealedToken, ApplicationError> {
    let of = SealedMessage {
        message: kept.message,
        guild: kept.guild,
        author: said.author,
    };
    let json =
        serde_json::to_string(said).map_err(|e| sqlx::Error::Encode(Box::new(e)))?;
    keyring.seal_message(of, &SecretString::from(json))
}

fn open(keyring: &Keyring, of: SealedMessage, sealed: &SealedToken) -> Option<Said> {
    let opened = keyring
        .open_message(of, sealed)
        .inspect_err(|error| {
            warn!(?error, ?of, "a logged message stays shut");
        })
        .ok()?;
    let said: Said = serde_json::from_str(opened.expose_secret())
        .inspect_err(|error| {
            warn!(?error, ?of, "a logged message is unreadable");
        })
        .ok()?;
    Some(Said { author: of.author, ..said })
}
