use std::sync::atomic::{AtomicU64, Ordering};

use jiff::Timestamp;
use jiff::civil::{Date, date};
use sqlx::PgPool;
use zayden_app::applications::Slot;
use zayden_app::ledger;
use zayden_app::stats::{self, Bump, StatDef, StatPeriod, StatQuery, StatTotal};

const GUILD: i64 = 10;
const OTHER_GUILD: i64 = 20;
const USER: i64 = 100;
const WINS: StatDef = StatDef::counter("game.wins");
const DRAWS: StatDef = StatDef::counter("game.draws");
const BEST: StatDef = StatDef::max("game.best");

static NEXT_KEY: AtomicU64 = AtomicU64::new(0);

fn key() -> String {
    format!("test:{}", NEXT_KEY.fetch_add(1, Ordering::Relaxed))
}

const fn of(user: i64, stat: StatDef, amount: i64) -> Bump {
    Bump { user, stat, amount }
}

fn at(time: &str) -> Timestamp {
    time.parse().unwrap_or(Timestamp::UNIX_EPOCH)
}

const fn query(
    stats: &[StatDef],
    period: StatPeriod,
    start: Option<Date>,
) -> StatQuery<'_> {
    StatQuery { slot: Slot::Zayden, guild: Some(GUILD), stats, period, start }
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn bump(pool: &PgPool, bumps: &[Bump]) -> Vec<StatTotal> {
    let mut conn = pool.acquire().await.expect("a connection");
    stats::bump(&mut conn, Slot::Zayden, Some(GUILD), &key(), bumps)
        .await
        .expect("the bump runs")
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn bump_at(pool: &PgPool, bumps: &[Bump], time: &str) -> Vec<StatTotal> {
    let mut conn = pool.acquire().await.expect("a connection");
    stats::bump_at(&mut conn, Slot::Zayden, Some(GUILD), &key(), bumps, at(time))
        .await
        .expect("the bump runs")
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn read(pool: &PgPool, q: &StatQuery<'_>, users: &[i64]) -> Vec<(i64, i64)> {
    let mut values = stats::values(pool, q, users).await.expect("the read runs");
    values.sort_unstable();
    values
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn week_and_month_stay_apart_when_they_start_on_the_same_day(pool: PgPool) {
    let first = date(2026, 6, 1);
    bump_at(&pool, &[of(USER, WINS, 3)], "2026-06-01T12:00:00Z").await;
    bump_at(&pool, &[of(USER, WINS, 4)], "2026-06-10T12:00:00Z").await;

    let week = query(&[WINS], StatPeriod::Week, Some(first));
    assert_eq!(read(&pool, &week, &[USER]).await, [(USER, 3)]);
    let month = query(&[WINS], StatPeriod::Month, Some(first));
    assert_eq!(read(&pool, &month, &[USER]).await, [(USER, 7)]);
    let all = query(&[WINS], StatPeriod::All, None);
    assert_eq!(read(&pool, &all, &[USER]).await, [(USER, 7)]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn max_stats_keep_the_highest(pool: PgPool) {
    let rows = async || {
        sqlx::query!(
            r#"SELECT period, value,
                      reached_at AS "reached_at!: jiff_sqlx::Timestamp"
               FROM stat_values ORDER BY period"#
        )
        .fetch_all(&pool)
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.period, row.value, row.reached_at.to_jiff()))
        .collect::<Vec<_>>()
    };

    bump_at(&pool, &[of(USER, BEST, 5)], "2026-06-03T12:00:00Z").await;
    let after_five = rows().await;
    bump_at(&pool, &[of(USER, BEST, 9)], "2026-06-03T13:00:00Z").await;
    let after_nine = rows().await;
    let totals = bump_at(&pool, &[of(USER, BEST, 3)], "2026-06-03T14:00:00Z").await;
    let after_three = rows().await;

    assert_eq!(totals, [StatTotal {
        user: USER,
        stat: BEST.key.to_owned(),
        value: 9
    }]);
    assert_eq!(
        after_three
            .iter()
            .map(|(period, value, _)| (period.as_str(), *value))
            .collect::<Vec<_>>(),
        [("all", 9), ("month", 9), ("week", 9)]
    );
    assert_eq!(after_three, after_nine);
    assert!(
        after_five.iter().zip(&after_nine).all(|(five, nine)| nine.2 > five.2),
        "a new best is reached later"
    );
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn counters_add_up_and_duplicates_merge(pool: PgPool) {
    let merged = bump(&pool, &[of(USER, WINS, 2), of(USER, WINS, 3)]).await;
    assert_eq!(merged, [StatTotal {
        user: USER,
        stat: WINS.key.to_owned(),
        value: 5
    }]);

    let added = bump(&pool, &[of(USER, WINS, 4)]).await;
    assert_eq!(added[0].value, 9);

    for period in [StatPeriod::All, StatPeriod::Week, StatPeriod::Month] {
        let q = query(&[WINS], period, None);
        assert_eq!(read(&pool, &q, &[USER]).await, [(USER, 9)], "{period:?}");
    }
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn zero_and_negative_amounts_are_ignored(pool: PgPool) {
    let totals = bump(&pool, &[of(USER, WINS, 0), of(USER, BEST, -5)]).await;

    assert_eq!(totals, Vec::<StatTotal>::new());
    let rows =
        sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM stat_values"#)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(rows, 0);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn bump_returns_all_time_totals(pool: PgPool) {
    bump_at(&pool, &[of(USER, WINS, 5)], "2025-03-05T12:00:00Z").await;

    let totals =
        bump(&pool, &[of(USER + 1, WINS, 1), of(USER, WINS, 3), of(USER, DRAWS, 2)])
            .await;

    let total = |user, stat: StatDef, value| StatTotal {
        user,
        stat: stat.key.to_owned(),
        value,
    };
    assert_eq!(totals, [
        total(USER, DRAWS, 2),
        total(USER, WINS, 8),
        total(USER + 1, WINS, 1),
    ]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn ties_rank_whoever_got_there_first(pool: PgPool) {
    for (user, amount) in [(30, 10), (10, 10), (20, 20), (50, 5), (40, 10)] {
        bump(&pool, &[of(user, WINS, amount)]).await;
    }
    let expected = [(20, 20), (30, 10), (10, 10), (40, 10), (50, 5)];

    for period in [StatPeriod::All, StatPeriod::Week, StatPeriod::Month] {
        let q = query(&[WINS], period, None);
        let mut paged = Vec::new();
        for offset in [0, 2, 4] {
            paged.extend(stats::page(&pool, &q, 2, offset).await.unwrap());
        }
        assert_eq!(paged, expected, "{period:?}");

        for (position, (user, _)) in (1..).zip(expected) {
            let rank = stats::rank(&pool, &q, user).await.unwrap();
            assert_eq!(rank, Some(position), "{period:?} user {user}");
        }
        assert_eq!(stats::rank(&pool, &q, 999).await.unwrap(), None);
    }
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn several_counters_sum_and_guilds_filter(pool: PgPool) {
    let mut conn = pool.acquire().await.unwrap();
    for (slot, guild, bumps) in [
        (Slot::Zayden, GUILD, vec![of(USER, WINS, 1), of(USER, DRAWS, 2)]),
        (Slot::Zayden, OTHER_GUILD, vec![of(USER, WINS, 4)]),
        (Slot::Maria, GUILD, vec![of(USER, WINS, 100)]),
    ] {
        stats::bump(&mut conn, slot, Some(guild), &key(), &bumps).await.unwrap();
    }

    for (guild, expected) in [(Some(GUILD), 3), (Some(OTHER_GUILD), 4), (None, 7)] {
        for period in [StatPeriod::All, StatPeriod::Week, StatPeriod::Month] {
            let q = StatQuery { guild, ..query(&[WINS, DRAWS], period, None) };
            assert_eq!(
                read(&pool, &q, &[USER]).await,
                [(USER, expected)],
                "{guild:?} {period:?}"
            );
            assert_eq!(
                stats::page(&pool, &q, 10, 0).await.unwrap(),
                [(USER, expected)],
                "{guild:?} {period:?}"
            );
        }
    }
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_closed_period_is_read_by_its_first_day(pool: PgPool) {
    bump_at(&pool, &[of(USER, WINS, 5)], "2025-06-04T12:00:00Z").await;
    bump_at(&pool, &[of(USER, WINS, 2)], "2025-07-09T12:00:00Z").await;

    for (period, start, expected) in [
        (StatPeriod::Week, date(2025, 6, 2), 5),
        (StatPeriod::Month, date(2025, 6, 1), 5),
        (StatPeriod::Week, date(2025, 7, 7), 2),
        (StatPeriod::Month, date(2025, 7, 1), 2),
    ] {
        let q = query(&[WINS], period, Some(start));
        assert_eq!(read(&pool, &q, &[USER]).await, [(USER, expected)], "{start}");
        assert_eq!(stats::page(&pool, &q, 10, 0).await.unwrap(), [(USER, expected)]);
        assert_eq!(stats::rank(&pool, &q, USER).await.unwrap(), Some(1));
    }

    let running = query(&[WINS], StatPeriod::Week, None);
    assert_eq!(read(&pool, &running, &[USER]).await, Vec::<(i64, i64)>::new());
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn at_least_pages_by_user(pool: PgPool) {
    bump(&pool, &[
        of(1, WINS, 5),
        of(2, WINS, 1),
        of(3, WINS, 10),
        of(4, WINS, 5),
        of(5, WINS, 7),
        of(6, DRAWS, 50),
    ])
    .await;
    let mut conn = pool.acquire().await.unwrap();
    let other = [of(7, WINS, 50)];
    stats::bump(&mut conn, Slot::Zayden, Some(OTHER_GUILD), &key(), &other)
        .await
        .unwrap();

    for (after, expected) in
        [(0, vec![(1, 5), (3, 10)]), (3, vec![(4, 5), (5, 7)]), (5, vec![])]
    {
        let found =
            stats::at_least(&mut conn, Slot::Zayden, GUILD, WINS.key, 5, after, 2)
                .await
                .unwrap();
        assert_eq!(found, expected, "after {after}");
    }
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn stored_rows(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar!(
        r#"SELECT line AS "line!" FROM (
               SELECT 'log ' || l::text AS line FROM activity_log l
               UNION ALL SELECT 'day ' || d::text FROM activity_days d
               UNION ALL SELECT 'value ' || v::text FROM stat_values v
           ) lines ORDER BY line"#
    )
    .fetch_all(pool)
    .await
    .expect("the rows are read")
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_repeated_key_counts_once(pool: PgPool) {
    let mut conn = pool.acquire().await.unwrap();
    let guild = Some(GUILD);
    let first = stats::bump_at(
        &mut conn,
        Slot::Zayden,
        guild,
        "game:1",
        &[of(USER, WINS, 3)],
        at("2026-06-01T12:00:00Z"),
    )
    .await
    .unwrap();
    assert_eq!(first.len(), 1);
    let before = stored_rows(&pool).await;
    assert_eq!(before.len(), 5, "one log row, one day and three periods");

    let again = stats::bump_at(
        &mut conn,
        Slot::Zayden,
        guild,
        "game:1",
        &[of(USER, WINS, 4)],
        at("2026-06-02T12:00:00Z"),
    )
    .await
    .unwrap();

    assert_eq!(again, Vec::<StatTotal>::new());
    assert_eq!(stored_rows(&pool).await, before);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn the_same_key_counts_in_two_guilds(pool: PgPool) {
    let mut conn = pool.acquire().await.unwrap();

    for guild in [GUILD, OTHER_GUILD] {
        let totals =
            stats::bump(&mut conn, Slot::Zayden, Some(guild), "game:1", &[of(
                USER, WINS, 3,
            )])
            .await
            .unwrap();

        assert_eq!(
            totals,
            [StatTotal { user: USER, stat: WINS.key.to_owned(), value: 3 }],
            "guild {guild}"
        );
    }
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn the_ledger_agrees_with_the_values(pool: PgPool) {
    for (time, wins, best) in [
        ("2026-05-20T12:00:00Z", 1, 4),
        ("2026-06-28T23:59:59Z", 2, 9),
        ("2026-06-29T00:00:00Z", 3, 7),
        ("2026-06-30T23:59:59Z", 4, 9),
        ("2026-07-01T00:00:00Z", 5, 2),
        ("2026-07-01T00:00:01Z", 6, 8),
    ] {
        bump_at(&pool, &[of(USER, WINS, wins), of(USER, BEST, best)], time).await;
    }
    for (stat, total) in [(WINS, 21), (BEST, 9)] {
        let stats = [stat];
        let q = query(&stats, StatPeriod::All, None);
        assert_eq!(read(&pool, &q, &[USER]).await, [(USER, total)], "{stat:?}");
    }

    let mut tx = pool.begin().await.unwrap();
    assert_eq!(ledger::rebuild_stat_values(&mut tx, &[]).await.unwrap(), 0);
}

#[test]
fn period_starts() {
    let sunday = at("2026-06-07T23:59:59Z");
    let monday = at("2026-06-08T00:00:00Z");

    assert_eq!(StatPeriod::Week.start(sunday), Some(date(2026, 6, 1)));
    assert_eq!(StatPeriod::Week.start(monday), Some(date(2026, 6, 8)));
    assert_eq!(StatPeriod::Month.start(sunday), Some(date(2026, 6, 1)));
    assert_eq!(
        StatPeriod::Month.start(at("2026-05-31T23:59:59Z")),
        Some(date(2026, 5, 1))
    );
    assert_eq!(StatPeriod::All.start(sunday), None);
}

#[test]
fn closed_since() {
    let now = at("2026-06-24T12:00:00Z");
    let week = |last, now| StatPeriod::Week.closed_since(last, now);
    let latest = date(2026, 6, 15);

    assert_eq!(week(None, now), [latest]);
    assert_eq!(week(Some(latest), now), Vec::<Date>::new());
    assert_eq!(week(Some(date(2026, 5, 25)), now), [
        date(2026, 6, 1),
        date(2026, 6, 8),
        latest
    ]);
    assert_eq!(week(Some(date(2026, 4, 6)), now), [
        date(2026, 5, 25),
        date(2026, 6, 1),
        date(2026, 6, 8),
        latest
    ]);
}

#[test]
fn closed_since_waits_for_late_writes() {
    let week = |last, now| StatPeriod::Week.closed_since(last, at(now));
    let before = date(2026, 6, 8);

    assert_eq!(week(None, "2026-06-22T00:00:10Z"), [before]);
    assert_eq!(week(Some(before), "2026-06-22T00:00:10Z"), Vec::<Date>::new());
    assert_eq!(week(None, "2026-06-22T00:00:31Z"), [date(2026, 6, 15)]);
    assert_eq!(week(Some(before), "2026-06-22T00:00:31Z"), [date(2026, 6, 15)]);
}

#[test]
fn closed_since_has_no_periods_for_all_time() {
    let now = at("2026-06-24T12:00:00Z");

    assert_eq!(StatPeriod::All.closed_since(None, now), Vec::<Date>::new());
    assert_eq!(
        StatPeriod::All.closed_since(Some(date(2026, 1, 1)), now),
        Vec::<Date>::new()
    );
}

#[test]
fn closed_since_crosses_a_year_of_months() {
    let now = at("2027-01-15T12:00:00Z");

    assert_eq!(StatPeriod::Month.closed_since(None, now), [date(2026, 12, 1)]);
    assert_eq!(StatPeriod::Month.closed_since(Some(date(2026, 10, 1)), now), [
        date(2026, 11, 1),
        date(2026, 12, 1)
    ]);
}
