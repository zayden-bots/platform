use jiff::civil::date;
use jiff::{SignedDuration, Timestamp};
use sqlx::PgPool;
use zayden_app::applications::Slot;
use zayden_app::ledger;
use zayden_app::stats::{self, Bump, StatDef};

const GUILD: i64 = 10;
const USER: i64 = 100;
const CHANNEL: i64 = 500;
const WINS: StatDef = StatDef::counter("game.wins");
const BEST: StatDef = StatDef::max("game.best");
const OWN: StatDef = StatDef::counter("own.xp");

const fn of(stat: StatDef, amount: i64) -> Bump {
    Bump { user: USER, stat, amount }
}

fn at(time: &str) -> Timestamp {
    time.parse().unwrap_or(Timestamp::UNIX_EPOCH)
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn bump_at(pool: &PgPool, key: &str, bumps: &[Bump], time: Timestamp) {
    let mut conn = pool.acquire().await.expect("a connection");
    stats::bump_at(&mut conn, Slot::Zayden, Some(GUILD), key, bumps, time)
        .await
        .expect("the bump runs");
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn rebuild(pool: &PgPool, except: &[&str]) -> u64 {
    let mut tx = pool.begin().await.expect("a transaction");
    let changed = ledger::rebuild_stat_values(&mut tx, except)
        .await
        .expect("the rebuild runs");
    tx.commit().await.expect("the rebuild commits");
    changed
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn values(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar!(
        r#"SELECT concat_ws(' ', stat, period, bucket, value, reached_at) AS "line!"
           FROM stat_values ORDER BY stat, period, bucket"#
    )
    .fetch_all(pool)
    .await
    .expect("the values are read")
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn add_keeps_one_row_a_day_per_channel(pool: PgPool) {
    let mut tx = pool.begin().await.unwrap();
    for (channel, wins, best) in
        [(CHANNEL, 2, 5), (CHANNEL, 3, 4), (CHANNEL + 1, 7, 1)]
    {
        let bumps = [of(WINS, wins), of(BEST, best)];
        ledger::add(&mut tx, Slot::Zayden, Some(GUILD), Some(channel), &bumps)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();

    let rows = sqlx::query!(
        "SELECT stat, channel_id, kind, value FROM activity_days
         ORDER BY stat, channel_id"
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| {
                (row.stat.as_str(), row.channel_id, row.kind.as_str(), row.value)
            })
            .collect::<Vec<_>>(),
        [
            (BEST.key, CHANNEL, "max", 5),
            (BEST.key, CHANNEL + 1, "max", 1),
            (WINS.key, CHANNEL, "counter", 5),
            (WINS.key, CHANNEL + 1, "counter", 7),
        ]
    );
    let logged =
        sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM activity_log"#)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(logged, 0);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn purge_keeps_the_daily_sums(pool: PgPool) {
    let days_ago =
        |days: i64| Timestamp::now() - SignedDuration::from_hours(days * 24);
    bump_at(&pool, "old", &[of(WINS, 1)], days_ago(91)).await;
    bump_at(&pool, "recent", &[of(WINS, 2)], days_ago(89)).await;

    assert_eq!(ledger::purge(&pool, ledger::KEEP).await.unwrap(), 1);

    let logged = sqlx::query_scalar!("SELECT key FROM activity_log")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(logged, ["recent"]);
    let days = sqlx::query_scalar!("SELECT value FROM activity_days ORDER BY day")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(days, [1, 2]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn rebuild_repairs_the_values(pool: PgPool) {
    sqlx::query!(
        "INSERT INTO activity_days
             (guild_id, slot, stat, day, user_id, kind, value, reached_at)
         VALUES ($1, 'zayden', $2, '-infinity', $3, 'counter', 100, '2025-01-01Z')",
        GUILD,
        WINS.key,
        USER
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO stat_values
             (stat, slot, guild_id, user_id, period, bucket, value, reached_at)
         VALUES ($1, 'zayden', $2, $3, 'all', '-infinity', 100, '2025-01-01Z')",
        WINS.key,
        GUILD,
        USER
    )
    .execute(&pool)
    .await
    .unwrap();
    for (key, time, wins, best) in [
        ("1", "2025-05-20T12:00:00Z", 1, 4),
        ("2", "2025-06-03T12:00:00Z", 2, 9),
        ("3", "2025-06-04T12:00:00Z", 3, 9),
        ("4", "2025-06-10T12:00:00Z", 4, 2),
    ] {
        bump_at(&pool, key, &[of(WINS, wins), of(BEST, best)], at(time)).await;
    }
    assert_eq!(rebuild(&pool, &[]).await, 0);
    let held = values(&pool).await;

    sqlx::query!(
        "UPDATE stat_values SET value = value + 5, reached_at = now()
         WHERE stat = $1 AND period = 'all'",
        WINS.key
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query!(
        "DELETE FROM stat_values WHERE stat = $1 AND period = 'all'",
        BEST.key
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO stat_values (stat, slot, guild_id, user_id, period, bucket, value)
         VALUES ('game.ghost', 'zayden', $1, $2, 'all', '-infinity', 1)",
        GUILD,
        USER
    )
    .execute(&pool)
    .await
    .unwrap();

    assert_eq!(rebuild(&pool, &[]).await, 3);
    assert_eq!(values(&pool).await, held);
    assert_eq!(rebuild(&pool, &[]).await, 0);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn rebuild_leaves_older_periods_and_excepted_stats_alone(pool: PgPool) {
    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(ledger::first_full_day(&mut conn).await.unwrap(), None);

    bump_at(&pool, "1", &[of(WINS, 3)], at("2025-06-04T12:00:00Z")).await;
    sqlx::query!(
        "INSERT INTO stat_values (stat, slot, guild_id, user_id, period, bucket, value)
         VALUES ($1, 'zayden', $2, $3, 'week', '2025-05-26', 42)",
        WINS.key,
        GUILD,
        USER
    )
    .execute(&pool)
    .await
    .unwrap();
    ledger::add(&mut conn, Slot::Zayden, Some(GUILD), None, &[of(OWN, 8)])
        .await
        .unwrap();
    assert_eq!(
        ledger::first_full_day(&mut conn).await.unwrap(),
        Some(date(2025, 6, 5))
    );
    let held = values(&pool).await;

    assert_eq!(rebuild(&pool, &[OWN.key]).await, 0);
    assert_eq!(values(&pool).await, held);
}
