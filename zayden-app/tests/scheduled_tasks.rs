use jiff::{SignedDuration, Timestamp};
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use zayden_app::applications::{ApplicationStore, NewApplication, Slot};
use zayden_app::tasks::{NewTask, ScheduledTasks, Task};

const APP: i64 = 1001;
const OTHER: i64 = 1002;
const GUILD: i64 = 10;

fn new_task(kind: &'static str, key: &str, run_at: Timestamp) -> NewTask {
    NewTask { kind, key: key.to_owned(), run_at, payload: json!({ "n": 1 }) }
}

fn ago(hours: i64) -> Timestamp {
    Timestamp::now() - SignedDuration::from_hours(hours)
}

fn ahead(hours: i64) -> Timestamp {
    Timestamp::now() + SignedDuration::from_hours(hours)
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn keys(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar!("SELECT key FROM scheduled_tasks ORDER BY key")
        .fetch_all(pool)
        .await
        .expect("the key lookup runs")
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn replace_inserts_and_replaces_by_prefix(pool: PgPool) {
    ScheduledTasks::replace(&pool, APP, "a:2:", &[new_task("k", "a:2:x", ahead(1))])
        .await
        .unwrap();
    ScheduledTasks::replace(&pool, APP, "a:1:", &[
        new_task("k", "a:1:x", ahead(1)),
        new_task("k", "a:1:y", ahead(2)),
    ])
    .await
    .unwrap();
    assert_eq!(keys(&pool).await, ["a:1:x", "a:1:y", "a:2:x"]);

    ScheduledTasks::replace(&pool, APP, "a:1:", &[new_task("k", "a:1:z", ahead(1))])
        .await
        .unwrap();
    assert_eq!(keys(&pool).await, ["a:1:z", "a:2:x"]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn ensure_keeps_existing_tasks(pool: PgPool) {
    let original = ago(1);
    ScheduledTasks::replace(&pool, APP, "e:", &[new_task("k", "e:old", original)])
        .await
        .unwrap();
    let claimed = ScheduledTasks::claim_due(&pool, APP, &["k"], 10).await.unwrap();

    ScheduledTasks::ensure(&pool, APP, &[
        new_task("k", "e:old", ahead(5)),
        new_task("k", "e:new", ahead(1)),
    ])
    .await
    .unwrap();

    assert_eq!(keys(&pool).await, ["e:new", "e:old"]);
    let old = sqlx::query!(
        r#"SELECT run_at AS "run_at!: jiff_sqlx::Timestamp",
                  claimed_at AS "claimed_at: jiff_sqlx::Timestamp",
                  attempts
           FROM scheduled_tasks WHERE key = 'e:old'"#
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(old.run_at.to_jiff(), claimed[0].run_at);
    assert_eq!(
        old.claimed_at.map(jiff_sqlx::Timestamp::to_jiff),
        Some(claimed[0].claimed_at)
    );
    assert_eq!(old.attempts, 1);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn claim_due_returns_only_due_tasks_of_the_app_and_kinds(pool: PgPool) {
    ScheduledTasks::replace(&pool, APP, "due", &[new_task("k", "due", ago(1))])
        .await
        .unwrap();
    ScheduledTasks::replace(&pool, APP, "later", &[new_task(
        "k",
        "later",
        ahead(1),
    )])
    .await
    .unwrap();
    ScheduledTasks::replace(&pool, APP, "kind", &[new_task(
        "other",
        "kind",
        ago(1),
    )])
    .await
    .unwrap();
    ScheduledTasks::replace(&pool, OTHER, "app", &[new_task("k", "app", ago(1))])
        .await
        .unwrap();

    let claimed = ScheduledTasks::claim_due(&pool, APP, &["k"], 10).await.unwrap();

    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].key, "due");
    assert_eq!(claimed[0].attempts, 1);
    assert_eq!(claimed[0].payload, json!({ "n": 1 }));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_claimed_task_is_not_claimed_twice(pool: PgPool) {
    ScheduledTasks::replace(&pool, APP, "due", &[new_task("k", "due", ago(1))])
        .await
        .unwrap();

    let first = ScheduledTasks::claim_due(&pool, APP, &["k"], 10).await.unwrap();
    let second = ScheduledTasks::claim_due(&pool, APP, &["k"], 10).await.unwrap();

    assert_eq!(first.len(), 1);
    assert_eq!(second, Vec::<Task>::new());
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn complete_deletes_the_claimed_task(pool: PgPool) {
    ScheduledTasks::replace(&pool, APP, "due", &[new_task("k", "due", ago(1))])
        .await
        .unwrap();
    let claimed = ScheduledTasks::claim_due(&pool, APP, &["k"], 10).await.unwrap();

    assert!(ScheduledTasks::complete(&pool, &claimed[0]).await.unwrap());
    assert_eq!(keys(&pool).await, Vec::<String>::new());
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn complete_keeps_a_task_rescheduled_while_it_ran(pool: PgPool) {
    ScheduledTasks::replace(&pool, APP, "due", &[new_task("k", "due", ago(1))])
        .await
        .unwrap();
    let claimed = ScheduledTasks::claim_due(&pool, APP, &["k"], 10).await.unwrap();

    ScheduledTasks::replace(&pool, APP, "due", &[new_task("k", "due", ahead(1))])
        .await
        .unwrap();

    assert!(!ScheduledTasks::complete(&pool, &claimed[0]).await.unwrap());
    let unclaimed = sqlx::query_scalar!(
        r#"SELECT claimed_at IS NULL AS "unclaimed!" FROM scheduled_tasks
           WHERE key = 'due'"#
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(unclaimed);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn release_stale_releases_old_claims_and_drops_exhausted_ones(pool: PgPool) {
    ScheduledTasks::replace(&pool, APP, "t:", &[
        new_task("k", "t:keep", ago(1)),
        new_task("k", "t:drop", ago(1)),
    ])
    .await
    .unwrap();
    ScheduledTasks::claim_due(&pool, APP, &["k"], 10).await.unwrap();
    sqlx::query!(
        "UPDATE scheduled_tasks
         SET claimed_at = now() - interval '1 hour',
             attempts = CASE WHEN key = 't:drop' THEN 5 ELSE 1 END"
    )
    .execute(&pool)
    .await
    .unwrap();

    let dropped: Vec<Task> =
        ScheduledTasks::release_stale(&pool, APP).await.unwrap();

    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].key, "t:drop");
    assert_eq!(keys(&pool).await, ["t:keep"]);
    let unclaimed = sqlx::query_scalar!(
        r#"SELECT claimed_at IS NULL AS "unclaimed!" FROM scheduled_tasks"#
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(unclaimed);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn next_due_is_the_earliest_unclaimed(pool: PgPool) {
    assert_eq!(ScheduledTasks::next_due(&pool, APP, &["k"]).await.unwrap(), None);

    let soon = ahead(1);
    ScheduledTasks::replace(&pool, APP, "t:", &[
        new_task("k", "t:soon", soon),
        new_task("k", "t:late", ahead(5)),
    ])
    .await
    .unwrap();
    ScheduledTasks::replace(&pool, APP, "claimed", &[new_task(
        "k",
        "claimed",
        ago(1),
    )])
    .await
    .unwrap();
    ScheduledTasks::claim_due(&pool, APP, &["k"], 10).await.unwrap();

    let next = ScheduledTasks::next_due(&pool, APP, &["k"]).await.unwrap().unwrap();
    assert!(next.as_microsecond().abs_diff(soon.as_microsecond()) < 1_000);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn purge_abandoned_spares_recent_claims_fresh_and_other_kinds(pool: PgPool) {
    ScheduledTasks::replace(&pool, APP, "claimed:", &[
        new_task("platform.post", "claimed:new", ago(3)),
        new_task("platform.post", "claimed:old", ago(3)),
    ])
    .await
    .unwrap();
    ScheduledTasks::claim_due(&pool, APP, &["platform.post"], 10).await.unwrap();
    sqlx::query!(
        "UPDATE scheduled_tasks SET claimed_at = now() - interval '2 hours'
         WHERE key = 'claimed:old'"
    )
    .execute(&pool)
    .await
    .unwrap();
    ScheduledTasks::replace(&pool, APP, "t:", &[
        new_task("platform.post", "t:old", ago(3)),
        new_task("platform.post", "t:fresh", Timestamp::now()),
        new_task("lfg_reminder", "t:lfg", ago(3)),
    ])
    .await
    .unwrap();

    let purged = ScheduledTasks::purge_abandoned(
        &pool,
        &["platform.post", "platform.dm"],
        SignedDuration::from_hours(1),
    )
    .await
    .unwrap();

    assert_eq!(purged, 2);
    assert_eq!(keys(&pool).await, ["claimed:new", "t:fresh", "t:lfg"]);
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn register_default(pool: &PgPool) {
    let app = NewApplication {
        application_id: APP,
        slot: Slot::Zayden,
        bot_user_id: APP,
        name: Slot::Zayden.name(),
        avatar: None,
    };
    ApplicationStore::register_default(pool, &app)
        .await
        .expect("the application registers");
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn upsert(pool: &PgPool, slot: Slot, task: &NewTask) -> bool {
    let mut conn = pool.acquire().await.expect("a connection");
    ScheduledTasks::upsert_for_guild(&mut conn, GUILD, slot, task)
        .await
        .expect("the upsert runs")
}

struct Row {
    application_id: i64,
    run_at: Timestamp,
    claimed: bool,
    attempts: i16,
    payload: serde_json::Value,
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn only_row(pool: &PgPool) -> Row {
    let row = sqlx::query!(
        r#"SELECT application_id,
                  run_at AS "run_at!: jiff_sqlx::Timestamp",
                  claimed_at IS NOT NULL AS "claimed!",
                  attempts,
                  payload
           FROM scheduled_tasks"#
    )
    .fetch_one(pool)
    .await
    .expect("one task");
    Row {
        application_id: row.application_id,
        run_at: row.run_at.to_jiff(),
        claimed: row.claimed,
        attempts: row.attempts,
        payload: row.payload,
    }
}

fn close(left: Timestamp, right: Timestamp) -> bool {
    left.as_microsecond().abs_diff(right.as_microsecond()) < 1_000
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn upsert_for_guild_targets_the_serving_application(pool: PgPool) {
    register_default(&pool).await;

    assert!(!upsert(&pool, Slot::Maria, &new_task("k", "g", ahead(1))).await);
    assert_eq!(keys(&pool).await, Vec::<String>::new());

    assert!(upsert(&pool, Slot::Zayden, &new_task("k", "g", ahead(1))).await);
    assert_eq!(keys(&pool).await, ["g"]);
    assert_eq!(only_row(&pool).await.application_id, APP);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn upsert_for_guild_keeps_the_earlier_time_while_waiting(pool: PgPool) {
    register_default(&pool).await;
    let first = ahead(1);
    upsert(&pool, Slot::Zayden, &new_task("k", "g", first)).await;

    let later =
        NewTask { payload: json!({ "n": 2 }), ..new_task("k", "g", ahead(5)) };
    assert!(upsert(&pool, Slot::Zayden, &later).await);
    let row = only_row(&pool).await;
    assert!(close(row.run_at, first));
    assert_eq!(row.payload, json!({ "n": 2 }));

    let earlier = ago(1);
    upsert(&pool, Slot::Zayden, &new_task("k", "g", earlier)).await;
    assert!(close(only_row(&pool).await.run_at, earlier));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn upsert_for_guild_rearms_a_running_task(pool: PgPool) {
    register_default(&pool).await;
    upsert(&pool, Slot::Zayden, &new_task("k", "g", ago(1))).await;
    let claimed = ScheduledTasks::claim_due(&pool, APP, &["k"], 10).await.unwrap();
    assert_eq!(claimed.len(), 1);
    assert!(only_row(&pool).await.claimed);

    let soon = Timestamp::now() + SignedDuration::from_secs(10);
    assert!(upsert(&pool, Slot::Zayden, &new_task("k", "g", soon)).await);

    let row = only_row(&pool).await;
    assert!(!row.claimed);
    assert_eq!(row.attempts, 0);
    assert!(close(row.run_at, soon));
    assert!(!ScheduledTasks::complete(&pool, &claimed[0]).await.unwrap());
    assert_eq!(keys(&pool).await, ["g"]);
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn ensure_for_guild(
    conn: &mut PgConnection,
    slot: Slot,
    tasks: &[NewTask],
) -> u64 {
    ScheduledTasks::ensure_for_guild(conn, GUILD, slot, tasks)
        .await
        .expect("the tasks are queued")
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn ensure_for_guild_queues_once_for_the_serving_application(pool: PgPool) {
    register_default(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let first = ahead(1);
    let tasks = [new_task("k", "g:1", first), new_task("k", "g:2", ahead(2))];

    assert_eq!(ensure_for_guild(&mut conn, Slot::Maria, &tasks).await, 0);
    assert_eq!(ensure_for_guild(&mut conn, Slot::Zayden, &[]).await, 0);
    assert_eq!(keys(&pool).await, Vec::<String>::new());

    assert_eq!(ensure_for_guild(&mut conn, Slot::Zayden, &tasks[..1]).await, 1);
    let again = [new_task("k", "g:1", ahead(9)), tasks[1].clone()];
    assert_eq!(ensure_for_guild(&mut conn, Slot::Zayden, &again).await, 1);

    let claimed = ScheduledTasks::claim_due(&pool, APP, &["k"], 10).await.unwrap();
    assert_eq!(claimed, Vec::<Task>::new(), "nothing is due yet");
    let rows = sqlx::query!(
        r#"SELECT application_id, key, payload,
                  run_at AS "run_at!: jiff_sqlx::Timestamp"
           FROM scheduled_tasks ORDER BY key"#
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| (row.application_id, row.key.as_str(), &row.payload))
            .collect::<Vec<_>>(),
        [(APP, "g:1", &tasks[0].payload), (APP, "g:2", &tasks[1].payload)]
    );
    assert!(close(rows[0].run_at.to_jiff(), first));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn ensure_for_guild_is_undone_by_a_rollback(pool: PgPool) {
    register_default(&pool).await;
    let mut tx = pool.begin().await.unwrap();

    let tasks = [new_task("k", "g", ahead(1))];
    assert_eq!(ensure_for_guild(&mut tx, Slot::Zayden, &tasks).await, 1);
    tx.rollback().await.unwrap();

    assert_eq!(keys(&pool).await, Vec::<String>::new());
}

#[test]
fn is_stale_after_ten_minutes() {
    let run_at = Timestamp::now();
    let task = Task {
        id: 1,
        application_id: APP,
        kind: "k".to_owned(),
        key: "k".to_owned(),
        run_at,
        payload: json!({}),
        claimed_at: run_at,
        attempts: 1,
    };

    assert!(!task.is_stale(run_at + SignedDuration::from_mins(9)));
    assert!(task.is_stale(run_at + SignedDuration::from_mins(11)));
}
