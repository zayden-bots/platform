use std::collections::{BTreeMap, HashMap, HashSet};

use sqlx::{PgConnection, PgExecutor};

/// What a person changed from the defaults.
pub async fn choices(
    executor: impl PgExecutor<'_>,
    user: i64,
) -> sqlx::Result<HashMap<String, bool>> {
    let rows = sqlx::query!(
        "SELECT feature, allowed FROM privacy_choices WHERE user_id = $1",
        user
    )
    .fetch_all(executor)
    .await?;
    Ok(rows.into_iter().map(|row| (row.feature, row.allowed)).collect())
}

/// Saves choices, one upsert for all.
pub async fn set(
    conn: &mut PgConnection,
    user: i64,
    choices: &[(&str, bool)],
) -> sqlx::Result<()> {
    // One upsert cannot touch a row twice; the last choice for a feature wins.
    let merged: BTreeMap<&str, bool> = choices.iter().copied().collect();
    if merged.is_empty() {
        return Ok(());
    }

    let features: Vec<String> =
        merged.keys().map(|feature| (*feature).to_owned()).collect();
    let allowed: Vec<bool> = merged.into_values().collect();

    sqlx::query!(
        "INSERT INTO privacy_choices (user_id, feature, allowed)
         SELECT $1, c.feature, c.allowed
         FROM UNNEST($2::text[], $3::boolean[]) AS c (feature, allowed)
         ON CONFLICT (user_id, feature) DO UPDATE
         SET allowed = EXCLUDED.allowed, changed_at = now()",
        user,
        &features,
        &allowed
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Which of `users` explicitly chose `allowed` for the feature.
pub async fn overridden(
    executor: impl PgExecutor<'_>,
    feature: &str,
    allowed: bool,
    users: &[i64],
) -> sqlx::Result<HashSet<i64>> {
    // An argument spelled `allow…` makes clippy blame us for `sqlx`'s `#[allow]`.
    let wanted = allowed;
    let chosen = sqlx::query_scalar!(
        "SELECT user_id FROM privacy_choices
         WHERE feature = $1 AND allowed = $2 AND user_id = ANY($3)",
        feature,
        wanted,
        users
    )
    .fetch_all(executor)
    .await?;
    Ok(chosen.into_iter().collect())
}
