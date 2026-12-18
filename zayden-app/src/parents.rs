use sqlx::PgExecutor;

pub async fn ensure_guild<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO guilds (id) VALUES ($1) ON CONFLICT (id) DO NOTHING",
        guild_id
    )
    .execute(executor)
    .await?;
    Ok(())
}

pub async fn ensure_user<'e>(
    executor: impl PgExecutor<'e>,
    user_id: i64,
    username: &str,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO users (id, username) VALUES ($1, $2) \
         ON CONFLICT (id) DO NOTHING",
        user_id,
        username
    )
    .execute(executor)
    .await?;
    Ok(())
}

pub async fn upsert_user<'e>(
    executor: impl PgExecutor<'e>,
    user_id: i64,
    username: &str,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO users (id, username) VALUES ($1, $2) \
         ON CONFLICT (id) DO UPDATE SET username = EXCLUDED.username",
        user_id,
        username
    )
    .execute(executor)
    .await?;
    Ok(())
}
