use jiff::SignedDuration;
use serde_json::Value;
use sqlx::{PgConnection, PgExecutor, PgPool};

use crate::applications::Slot;
use crate::parents::ensure_guild;

pub const KEEP: SignedDuration = SignedDuration::from_hours(24);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraftRef<'a> {
    pub slot: Slot,
    pub guild: i64,
    pub user: i64,
    pub form: &'a str,
}

pub async fn save(
    conn: &mut PgConnection,
    of: DraftRef<'_>,
    fields: &Value,
) -> sqlx::Result<()> {
    ensure_guild(&mut *conn, of.guild).await?;
    sqlx::query!(
        "INSERT INTO form_drafts (slot, guild_id, user_id, form, fields, expires_at)
         VALUES ($1, $2, $3, $4, $5, now() + make_interval(secs => $6))
         ON CONFLICT (slot, guild_id, user_id, form) DO UPDATE
         SET fields = EXCLUDED.fields, expires_at = EXCLUDED.expires_at",
        of.slot.as_str(),
        of.guild,
        of.user,
        of.form,
        fields,
        KEEP.as_secs_f64()
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn restore(
    conn: &mut PgConnection,
    of: DraftRef<'_>,
    fields: &Value,
) -> sqlx::Result<bool> {
    ensure_guild(&mut *conn, of.guild).await?;
    let result = sqlx::query!(
        "INSERT INTO form_drafts (slot, guild_id, user_id, form, fields, expires_at)
         VALUES ($1, $2, $3, $4, $5, now() + make_interval(secs => $6))
         ON CONFLICT (slot, guild_id, user_id, form) DO UPDATE
         SET fields = EXCLUDED.fields, expires_at = EXCLUDED.expires_at
         WHERE form_drafts.expires_at <= now()",
        of.slot.as_str(),
        of.guild,
        of.user,
        of.form,
        fields,
        KEEP.as_secs_f64()
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn load(
    executor: impl PgExecutor<'_>,
    of: DraftRef<'_>,
) -> sqlx::Result<Option<Value>> {
    sqlx::query_scalar!(
        "SELECT fields FROM form_drafts
         WHERE slot = $1 AND guild_id = $2 AND user_id = $3 AND form = $4
             AND expires_at > now()",
        of.slot.as_str(),
        of.guild,
        of.user,
        of.form
    )
    .fetch_optional(executor)
    .await
}

pub async fn take(
    conn: &mut PgConnection,
    of: DraftRef<'_>,
) -> sqlx::Result<Option<Value>> {
    sqlx::query_scalar!(
        "DELETE FROM form_drafts
         WHERE slot = $1 AND guild_id = $2 AND user_id = $3 AND form = $4
             AND expires_at > now()
         RETURNING fields",
        of.slot.as_str(),
        of.guild,
        of.user,
        of.form
    )
    .fetch_optional(conn)
    .await
}

pub async fn purge(pool: &PgPool) -> sqlx::Result<u64> {
    let result = sqlx::query!("DELETE FROM form_drafts WHERE expires_at <= now()")
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}
