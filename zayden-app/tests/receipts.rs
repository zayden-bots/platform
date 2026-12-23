use std::pin::pin;
use std::time::Duration;

use sqlx::PgPool;
use tokio::time::timeout;
use zayden_app::applications::Slot;
use zayden_app::receipts::{KEEP, claim, purge};

const CONSUMER: &str = "levels";
const USER: i64 = 1;
const KEY: &str = "message:10";

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn claim_now(
    pool: &PgPool,
    consumer: &str,
    slot: Slot,
    user: i64,
    key: &str,
) -> bool {
    let mut conn = pool.acquire().await.expect("a connection");
    claim(&mut conn, consumer, slot, user, key).await.expect("the claim runs")
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn an_activity_is_claimed_once(pool: PgPool) {
    assert!(claim_now(&pool, CONSUMER, Slot::Zayden, USER, KEY).await);
    assert!(!claim_now(&pool, CONSUMER, Slot::Zayden, USER, KEY).await);

    assert!(claim_now(&pool, "milestones", Slot::Zayden, USER, KEY).await);
    assert!(claim_now(&pool, CONSUMER, Slot::Maria, USER, KEY).await);
    assert!(claim_now(&pool, CONSUMER, Slot::Zayden, 2, KEY).await);
    assert!(claim_now(&pool, CONSUMER, Slot::Zayden, USER, "message:11").await);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_rolled_back_claim_is_free(pool: PgPool) {
    let mut tx = pool.begin().await.unwrap();
    assert!(claim(&mut tx, CONSUMER, Slot::Zayden, USER, KEY).await.unwrap());
    tx.rollback().await.unwrap();

    assert!(claim_now(&pool, CONSUMER, Slot::Zayden, USER, KEY).await);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn two_transactions_cannot_both_claim(pool: PgPool) {
    let mut first = pool.begin().await.unwrap();
    let mut second = pool.begin().await.unwrap();
    assert!(claim(&mut first, CONSUMER, Slot::Zayden, USER, KEY).await.unwrap());

    {
        let mut blocked =
            pin!(claim(&mut second, CONSUMER, Slot::Zayden, USER, KEY));
        assert!(
            timeout(Duration::from_millis(500), &mut blocked).await.is_err(),
            "the second claim waits for the first transaction"
        );
        first.commit().await.unwrap();
        assert!(!blocked.await.unwrap());
    }
    second.commit().await.unwrap();
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn purge_removes_only_old_receipts(pool: PgPool) {
    assert!(claim_now(&pool, CONSUMER, Slot::Zayden, USER, "old").await);
    assert!(claim_now(&pool, CONSUMER, Slot::Zayden, USER, "recent").await);
    sqlx::query!(
        "UPDATE activity_receipts
         SET at = now() - CASE key WHEN 'old' THEN interval '91 days'
                                   ELSE interval '89 days' END"
    )
    .execute(&pool)
    .await
    .unwrap();

    assert_eq!(purge(&pool, KEEP).await.unwrap(), 1);

    assert!(claim_now(&pool, CONSUMER, Slot::Zayden, USER, "old").await);
    assert!(!claim_now(&pool, CONSUMER, Slot::Zayden, USER, "recent").await);
}
