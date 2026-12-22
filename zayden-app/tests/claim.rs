use std::pin::pin;
use std::time::Duration;

use jiff::Timestamp;
use jiff::civil::{Date, date};
use sqlx::PgPool;
use tokio::time::timeout;
use zayden_app::claim::{claim, unclaimed};
use zayden_app::stats::StatPeriod;

const RULE: &str = "podium:1";
const OTHER_RULE: &str = "podium:2";

const fn week() -> Date {
    date(2026, 6, 15)
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn claim_now(pool: &PgPool, rule: &str, start: Date) -> bool {
    let mut conn = pool.acquire().await.expect("a connection");
    claim(&mut conn, rule, start).await.expect("the claim runs")
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_period_is_claimed_once(pool: PgPool) {
    assert!(claim_now(&pool, RULE, week()).await);
    assert!(!claim_now(&pool, RULE, week()).await);
    assert!(claim_now(&pool, OTHER_RULE, week()).await);
    assert!(claim_now(&pool, RULE, date(2026, 6, 8)).await);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_rolled_back_claim_is_free(pool: PgPool) {
    let mut tx = pool.begin().await.unwrap();
    assert!(claim(&mut tx, RULE, week()).await.unwrap());
    tx.rollback().await.unwrap();

    assert!(claim_now(&pool, RULE, week()).await);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn two_transactions_cannot_both_claim(pool: PgPool) {
    let mut first = pool.begin().await.unwrap();
    let mut second = pool.begin().await.unwrap();
    assert!(claim(&mut first, RULE, week()).await.unwrap());

    {
        let mut blocked = pin!(claim(&mut second, RULE, week()));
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
async fn unclaimed_starts_after_the_last_claim(pool: PgPool) {
    let now: Timestamp = "2026-06-24T12:00:00Z".parse().unwrap();
    let mut conn = pool.acquire().await.unwrap();
    let mut open = async |rule| {
        unclaimed(&mut conn, rule, StatPeriod::Week, now).await.unwrap()
    };

    assert_eq!(open(RULE).await, [week()]);

    claim_now(&pool, RULE, date(2026, 6, 1)).await;
    claim_now(&pool, RULE, date(2026, 5, 25)).await;
    assert_eq!(open(RULE).await, [date(2026, 6, 8), week()]);
    assert_eq!(open(OTHER_RULE).await, [week()]);

    claim_now(&pool, RULE, week()).await;
    assert_eq!(open(RULE).await, Vec::<Date>::new());
}
