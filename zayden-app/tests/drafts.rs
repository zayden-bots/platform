use serde_json::{Value, json};
use sqlx::PgPool;
use zayden_app::applications::Slot;
use zayden_app::drafts::{DraftRef, load, purge, restore, save, take};

const SELL: DraftRef<'static> =
    DraftRef { slot: Slot::Zayden, guild: 10, user: 1, form: "market.sell" };

async fn keep(pool: &PgPool, of: DraftRef<'_>, fields: &Value) -> sqlx::Result<()> {
    let mut conn = pool.acquire().await?;
    save(&mut conn, of, fields).await
}

async fn expire(pool: &PgPool, of: DraftRef<'_>) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE form_drafts SET expires_at = now() - interval '1 second'
         WHERE form = $1",
        of.form
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_member_has_one_draft_per_form(pool: PgPool) -> sqlx::Result<()> {
    keep(&pool, SELL, &json!({ "item": "old" })).await?;
    keep(&pool, SELL, &json!({ "item": "new" })).await?;

    assert_eq!(load(&pool, SELL).await?, Some(json!({ "item": "new" })));
    for other in [
        DraftRef { form: "market.trade", ..SELL },
        DraftRef { user: 2, ..SELL },
        DraftRef { guild: 11, ..SELL },
        DraftRef { slot: Slot::Maria, ..SELL },
    ] {
        assert_eq!(load(&pool, other).await?, None, "{other:?}");
    }
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn an_expired_draft_is_gone(pool: PgPool) -> sqlx::Result<()> {
    let trade = DraftRef { form: "market.trade", ..SELL };
    keep(&pool, SELL, &json!(1)).await?;
    keep(&pool, trade, &json!(2)).await?;
    expire(&pool, SELL).await?;

    let mut conn = pool.acquire().await?;
    assert_eq!(load(&pool, SELL).await?, None);
    assert_eq!(take(&mut conn, SELL).await?, None);
    assert_eq!(purge(&pool).await?, 1);
    assert_eq!(load(&pool, trade).await?, Some(json!(2)));

    expire(&pool, trade).await?;
    keep(&pool, trade, &json!(3)).await?;
    assert_eq!(load(&pool, trade).await?, Some(json!(3)));
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_draft_is_taken_once(pool: PgPool) -> sqlx::Result<()> {
    keep(&pool, SELL, &json!(1)).await?;

    let mut tx = pool.begin().await?;
    assert_eq!(take(&mut tx, SELL).await?, Some(json!(1)));
    tx.rollback().await?;
    assert_eq!(load(&pool, SELL).await?, Some(json!(1)));

    let mut tx = pool.begin().await?;
    assert_eq!(take(&mut tx, SELL).await?, Some(json!(1)));
    tx.commit().await?;
    let mut conn = pool.acquire().await?;
    assert_eq!(take(&mut conn, SELL).await?, None);
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_draft_given_back_replaces_only_an_expired_one(
    pool: PgPool,
) -> sqlx::Result<()> {
    let mut conn = pool.acquire().await?;

    assert!(restore(&mut conn, SELL, &json!("first")).await?);
    assert!(!restore(&mut conn, SELL, &json!("second")).await?);
    assert_eq!(load(&pool, SELL).await?, Some(json!("first")));

    expire(&pool, SELL).await?;
    assert!(restore(&mut conn, SELL, &json!("second")).await?);
    assert_eq!(load(&pool, SELL).await?, Some(json!("second")));
    Ok(())
}
