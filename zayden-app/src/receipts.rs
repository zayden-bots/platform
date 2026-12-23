use jiff::SignedDuration;
use sqlx::{PgConnection, PgPool};

use crate::applications::Slot;

/// How long a receipt is kept.
pub const KEEP: SignedDuration = SignedDuration::from_hours(90 * 24);

/// Records that `consumer` handled an activity; `false` when it already had. Call it
/// in the effect's transaction, so a rollback gives the activity back.
pub async fn claim(
    conn: &mut PgConnection,
    consumer: &str,
    slot: Slot,
    user: i64,
    key: &str,
) -> sqlx::Result<bool> {
    let result = sqlx::query!(
        "INSERT INTO activity_receipts (consumer, slot, user_id, key)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT DO NOTHING",
        consumer,
        slot.as_str(),
        user,
        key
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// Deletes receipts old enough that nothing retries them.
pub async fn purge(pool: &PgPool, older_than: SignedDuration) -> sqlx::Result<u64> {
    let result = sqlx::query!(
        "DELETE FROM activity_receipts WHERE at < now() - make_interval(secs => $1)",
        older_than.as_secs_f64()
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}
