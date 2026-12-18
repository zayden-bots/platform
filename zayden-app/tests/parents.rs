use sqlx::PgPool;
use zayden_app::parents::{ensure_guild, ensure_user, upsert_user};

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn ensure_guild_is_idempotent(pool: PgPool) {
    ensure_guild(&pool, 7).await.expect("query runs");
    ensure_guild(&pool, 7).await.expect("query runs");

    let count = sqlx::query_scalar!("SELECT count(*) FROM guilds WHERE id = 7")
        .fetch_one(&pool)
        .await
        .expect("query runs");
    assert_eq!(count, Some(1));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn ensure_user_keeps_first_username(pool: PgPool) {
    ensure_user(&pool, 9, "first").await.expect("query runs");
    ensure_user(&pool, 9, "second").await.expect("query runs");

    let name = sqlx::query_scalar!("SELECT username FROM users WHERE id = 9")
        .fetch_one(&pool)
        .await
        .expect("query runs");
    assert_eq!(name, "first");
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn upsert_user_updates_username(pool: PgPool) {
    upsert_user(&pool, 9, "first").await.expect("query runs");
    upsert_user(&pool, 9, "second").await.expect("query runs");

    let name = sqlx::query_scalar!("SELECT username FROM users WHERE id = 9")
        .fetch_one(&pool)
        .await
        .expect("query runs");
    assert_eq!(name, "second");
}
