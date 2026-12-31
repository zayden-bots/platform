use std::pin::pin;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use sqlx::PgPool;
use tokio::time::timeout;
use zayden_app::applications::{ApplicationStore, NewApplication, Slot};
use zayden_app::parents::ensure_guild;
use zayden_app::role_grants::{
    self,
    Change,
    ChangeKind,
    Claim,
    Note,
    Outcome,
    ROLE_TASK,
    Resumed,
    RuleRef,
    Source,
};

const GUILD: i64 = 10;
const ZAYDEN: i64 = 1001;
const MARIA: i64 = 1002;
const ROLE: i64 = 500;
const OTHER_ROLE: i64 = 501;
const THIRD_ROLE: i64 = 502;
const RELEASED: &str = "Role rule no longer applies";

const fn zayden(source: Source, rule: &str) -> RuleRef<'_> {
    RuleRef { guild: GUILD, slot: Slot::Zayden, source, rule }
}

const MILESTONE: RuleRef<'static> = zayden(Source::Milestone, "1");
const PODIUM: RuleRef<'static> = zayden(Source::Podium, "2");
const VERIFY: RuleRef<'static> = zayden(Source::Verify, "3");
const MARIA_VERIFY: RuleRef<'static> =
    RuleRef { guild: GUILD, slot: Slot::Maria, source: Source::Verify, rule: "4" };

#[derive(Debug, PartialEq, Eq)]
struct Grant {
    user: i64,
    role: i64,
    slot: String,
    source: String,
}

fn grant(user: i64, role: i64, rule: RuleRef<'_>) -> Grant {
    Grant {
        user,
        role,
        slot: rule.slot.as_str().to_owned(),
        source: rule.source.as_str().to_owned(),
    }
}

const fn change(
    user: i64,
    role: i64,
    kind: ChangeKind,
    reason: &'static str,
) -> Change {
    Change { user, role, kind, reason }
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn setup(pool: &PgPool) {
    ensure_guild(pool, GUILD).await.expect("the guild is stored");
    for (slot, id) in [(Slot::Zayden, ZAYDEN), (Slot::Maria, MARIA)] {
        let app = NewApplication {
            application_id: id,
            slot,
            bot_user_id: id,
            name: slot.name(),
            avatar: None,
        };
        ApplicationStore::register_default(pool, &app)
            .await
            .expect("the application registers");
    }
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn add(pool: &PgPool, rule: RuleRef<'_>, role: i64, user: i64) {
    let mut conn = pool.acquire().await.expect("a connection");
    role_grants::add(&mut conn, rule, role, &[user])
        .await
        .expect("the grant is stored");
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn release(pool: &PgPool, rule: RuleRef<'_>) {
    let mut conn = pool.acquire().await.expect("a connection");
    role_grants::release(&mut conn, rule).await.expect("the rule is released");
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn claim_add(
    pool: &PgPool,
    slot: Slot,
    user: i64,
    role: i64,
) -> Option<Claim> {
    role_grants::claim_add(pool, GUILD, slot, user, role)
        .await
        .expect("the claim runs")
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn claim_remove(pool: &PgPool, user: i64, role: i64) -> Option<Claim> {
    role_grants::claim_remove(pool, GUILD, Slot::Zayden, user, role)
        .await
        .expect("the claim runs")
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn claim_resume(pool: &PgPool, user: i64) -> Option<(Claim, Resumed)> {
    role_grants::claim_resume(pool, GUILD, Slot::Zayden, user, ROLE)
        .await
        .expect("the claim runs")
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn settle(pool: &PgPool, claim: &Claim, outcome: Outcome) {
    role_grants::settle(pool, claim, outcome, None)
        .await
        .expect("the claim settles");
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn place(pool: &PgPool, user: i64, role: i64) {
    let claim = claim_add(pool, Slot::Zayden, user, role)
        .await
        .expect("the role is free to claim");
    settle(pool, &claim, Outcome::Placed).await;
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn note(pool: &PgPool, user: i64, role: i64, note: Note) {
    role_grants::note(pool, GUILD, Slot::Zayden, user, role, note)
        .await
        .expect("the note is stored");
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn pending(pool: &PgPool, slot: Slot) -> Vec<Change> {
    role_grants::pending(pool, GUILD, slot, 10).await.expect("pending runs")
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn grants(pool: &PgPool) -> Vec<Grant> {
    sqlx::query_as!(
        Grant,
        r#"SELECT user_id AS "user", role_id AS role, slot, source
           FROM role_grants ORDER BY user_id, role_id, slot, source"#
    )
    .fetch_all(pool)
    .await
    .expect("the grant lookup runs")
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn state(pool: &PgPool, user: i64, role: i64) -> Option<String> {
    sqlx::query_scalar!(
        "SELECT state FROM role_placements WHERE user_id = $1 AND role_id = $2",
        user,
        role
    )
    .fetch_optional(pool)
    .await
    .expect("the placement lookup runs")
}

struct Queued {
    application: i64,
    key: String,
    run_at: Timestamp,
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn queued(pool: &PgPool) -> Vec<Queued> {
    sqlx::query!(
        r#"SELECT application_id, key,
                  run_at AS "run_at!: jiff_sqlx::Timestamp"
           FROM scheduled_tasks WHERE kind = $1 ORDER BY application_id"#,
        ROLE_TASK
    )
    .fetch_all(pool)
    .await
    .expect("the task lookup runs")
    .into_iter()
    .map(|row| Queued {
        application: row.application_id,
        key: row.key,
        run_at: row.run_at.to_jiff(),
    })
    .collect()
}

async fn queued_for(pool: &PgPool) -> Vec<i64> {
    queued(pool).await.into_iter().map(|task| task.application).collect()
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn clear_tasks(pool: &PgPool) {
    sqlx::query!("DELETE FROM scheduled_tasks")
        .execute(pool)
        .await
        .expect("the tasks are deleted");
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn age(pool: &PgPool, user: i64) {
    sqlx::query!(
        "UPDATE role_placements SET changed_at = changed_at - interval '10 minutes'
         WHERE user_id = $1",
        user
    )
    .execute(pool)
    .await
    .expect("the row is aged");
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn set_holders_makes_users_the_only_holders(pool: PgPool) {
    setup(&pool).await;
    add(&pool, MILESTONE, THIRD_ROLE, 9).await;
    let bystander = || grant(9, THIRD_ROLE, MILESTONE);
    let mut conn = pool.acquire().await.unwrap();
    let mut hold = async |role, users: &[i64]| {
        role_grants::set_holders(&mut conn, PODIUM, role, users).await.unwrap()
    };
    clear_tasks(&pool).await;

    assert_eq!(hold(ROLE, &[1, 2]).await, 2);
    assert_eq!(grants(&pool).await, [
        grant(1, ROLE, PODIUM),
        grant(2, ROLE, PODIUM),
        bystander(),
    ]);
    assert_eq!(queued_for(&pool).await, [ZAYDEN]);

    assert_eq!(hold(ROLE, &[2, 3]).await, 2);
    assert_eq!(grants(&pool).await, [
        grant(2, ROLE, PODIUM),
        grant(3, ROLE, PODIUM),
        bystander(),
    ]);

    assert_eq!(hold(OTHER_ROLE, &[2, 3]).await, 4);
    let changed =
        || [grant(2, OTHER_ROLE, PODIUM), grant(3, OTHER_ROLE, PODIUM), bystander()];
    assert_eq!(grants(&pool).await, changed());

    clear_tasks(&pool).await;
    assert_eq!(hold(OTHER_ROLE, &[2, 3]).await, 0);
    assert_eq!(grants(&pool).await, changed());
    assert_eq!(queued_for(&pool).await, Vec::<i64>::new());
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn concurrent_set_holders_leave_one_holder(pool: PgPool) {
    // No application, so no task row for the second transaction to block on.
    ensure_guild(&pool, GUILD).await.unwrap();
    let mut first = pool.begin().await.unwrap();
    let mut second = pool.begin().await.unwrap();
    role_grants::set_holders(&mut first, PODIUM, ROLE, &[1]).await.unwrap();

    {
        let mut blocked =
            pin!(role_grants::set_holders(&mut second, PODIUM, ROLE, &[2]));
        assert!(
            timeout(Duration::from_millis(500), &mut blocked).await.is_err(),
            "the second call waits for the first transaction"
        );
        first.commit().await.unwrap();
        blocked.await.unwrap();
    }
    second.commit().await.unwrap();

    assert_eq!(grants(&pool).await, [grant(2, ROLE, PODIUM)]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_role_with_two_sources_survives_losing_one(pool: PgPool) {
    setup(&pool).await;
    add(&pool, MILESTONE, ROLE, 1).await;
    add(&pool, PODIUM, ROLE, 1).await;
    place(&pool, 1, ROLE).await;

    release(&pool, MILESTONE).await;
    assert_eq!(pending(&pool, Slot::Zayden).await, []);

    release(&pool, PODIUM).await;
    assert_eq!(pending(&pool, Slot::Zayden).await, [change(
        1,
        ROLE,
        ChangeKind::Remove,
        RELEASED
    )]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn release_queues_for_the_slot_that_placed_the_role(pool: PgPool) {
    setup(&pool).await;
    add(&pool, MILESTONE, ROLE, 1).await;
    place(&pool, 1, ROLE).await;
    add(&pool, MARIA_VERIFY, ROLE, 1).await;
    release(&pool, MILESTONE).await;
    clear_tasks(&pool).await;

    release(&pool, MARIA_VERIFY).await;

    let tasks = queued(&pool).await;
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].application, ZAYDEN);
    assert_eq!(tasks[0].key, format!("{GUILD}:zayden"));
    assert_eq!(pending(&pool, Slot::Zayden).await.len(), 1);
    assert_eq!(pending(&pool, Slot::Maria).await, []);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn pending_orders_removals_before_additions(pool: PgPool) {
    setup(&pool).await;
    add(&pool, PODIUM, ROLE, 9).await;
    place(&pool, 9, ROLE).await;
    release(&pool, PODIUM).await;
    add(&pool, MILESTONE, ROLE, 1).await;

    let remove = change(9, ROLE, ChangeKind::Remove, RELEASED);
    let added = change(1, ROLE, ChangeKind::Add, "Milestone reached");
    assert_eq!(pending(&pool, Slot::Zayden).await, [remove.clone(), added.clone()]);
    assert_eq!(
        role_grants::pending(&pool, GUILD, Slot::Zayden, 1).await.unwrap(),
        std::slice::from_ref(&remove)
    );

    add(&pool, VERIFY, ROLE, 5).await;
    let _ = claim_add(&pool, Slot::Zayden, 5, ROLE).await.unwrap();
    age(&pool, 5).await;
    assert_eq!(pending(&pool, Slot::Zayden).await, [
        change(5, ROLE, ChangeKind::Resume, RELEASED),
        remove,
        added,
    ]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_found_role_is_forgotten_not_removed(pool: PgPool) {
    setup(&pool).await;
    add(&pool, MILESTONE, ROLE, 1).await;
    note(&pool, 1, ROLE, Note::Found).await;
    assert_eq!(state(&pool, 1, ROLE).await.as_deref(), Some("found"));

    release(&pool, MILESTONE).await;
    role_grants::tidy(&pool, GUILD, Slot::Zayden).await.unwrap();

    assert_eq!(state(&pool, 1, ROLE).await, None);
    assert_eq!(pending(&pool, Slot::Zayden).await, []);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn claims_are_exclusive(pool: PgPool) {
    setup(&pool).await;
    assert_eq!(claim_add(&pool, Slot::Zayden, 1, ROLE).await, None);
    assert_eq!(state(&pool, 1, ROLE).await, None);

    add(&pool, MILESTONE, ROLE, 1).await;
    let claim = claim_add(&pool, Slot::Zayden, 1, ROLE).await.unwrap();
    assert_eq!(claim_add(&pool, Slot::Zayden, 1, ROLE).await, None);
    settle(&pool, &claim, Outcome::Placed).await;

    assert_eq!(claim_remove(&pool, 1, ROLE).await, None);
    assert_eq!(state(&pool, 1, ROLE).await.as_deref(), Some("placed"));

    release(&pool, MILESTONE).await;
    assert!(claim_remove(&pool, 1, ROLE).await.is_some());
    assert_eq!(claim_remove(&pool, 1, ROLE).await, None);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn only_the_latest_claim_settles(pool: PgPool) {
    setup(&pool).await;
    add(&pool, MILESTONE, ROLE, 1).await;
    let first = claim_add(&pool, Slot::Zayden, 1, ROLE).await.unwrap();
    age(&pool, 1).await;
    let (second, resumed) = claim_resume(&pool, 1).await.unwrap();
    assert_eq!(resumed, Resumed::Add);

    settle(&pool, &first, Outcome::Placed).await;
    assert_eq!(state(&pool, 1, ROLE).await.as_deref(), Some("adding"));
    settle(&pool, &first, Outcome::Removed).await;
    assert_eq!(state(&pool, 1, ROLE).await.as_deref(), Some("adding"));

    settle(&pool, &second, Outcome::Placed).await;
    assert_eq!(state(&pool, 1, ROLE).await.as_deref(), Some("placed"));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn settling_queues_a_run_when_grants_changed(pool: PgPool) {
    setup(&pool).await;

    add(&pool, VERIFY, THIRD_ROLE, 3).await;
    let unchanged = claim_add(&pool, Slot::Zayden, 3, THIRD_ROLE).await.unwrap();
    clear_tasks(&pool).await;
    settle(&pool, &unchanged, Outcome::Placed).await;
    assert_eq!(queued_for(&pool).await, Vec::<i64>::new());

    add(&pool, MILESTONE, ROLE, 1).await;
    let adding = claim_add(&pool, Slot::Zayden, 1, ROLE).await.unwrap();
    release(&pool, MILESTONE).await;
    clear_tasks(&pool).await;
    settle(&pool, &adding, Outcome::Placed).await;
    assert_eq!(queued_for(&pool).await, [ZAYDEN]);
    assert_eq!(pending(&pool, Slot::Zayden).await, [change(
        1,
        ROLE,
        ChangeKind::Remove,
        RELEASED
    )]);

    add(&pool, PODIUM, OTHER_ROLE, 2).await;
    place(&pool, 2, OTHER_ROLE).await;
    release(&pool, PODIUM).await;
    let removing = claim_remove(&pool, 2, OTHER_ROLE).await.unwrap();
    add(&pool, MARIA_VERIFY, OTHER_ROLE, 2).await;
    clear_tasks(&pool).await;
    settle(&pool, &removing, Outcome::Removed).await;
    assert_eq!(queued_for(&pool).await, [MARIA]);
    assert_eq!(pending(&pool, Slot::Maria).await, [change(
        2,
        OTHER_ROLE,
        ChangeKind::Add,
        "Verified user"
    )]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_cut_off_change_is_resumed_either_way(pool: PgPool) {
    setup(&pool).await;

    add(&pool, MILESTONE, ROLE, 1).await;
    let _ = claim_add(&pool, Slot::Zayden, 1, ROLE).await.unwrap();
    age(&pool, 1).await;

    add(&pool, PODIUM, ROLE, 2).await;
    let _ = claim_add(&pool, Slot::Zayden, 2, ROLE).await.unwrap();
    release(&pool, PODIUM).await;
    age(&pool, 2).await;

    add(&pool, VERIFY, ROLE, 3).await;
    let _ = claim_add(&pool, Slot::Zayden, 3, ROLE).await.unwrap();

    assert_eq!(pending(&pool, Slot::Zayden).await, [
        change(1, ROLE, ChangeKind::Resume, RELEASED),
        change(2, ROLE, ChangeKind::Resume, RELEASED),
    ]);
    assert_eq!(claim_resume(&pool, 1).await.unwrap().1, Resumed::Add);
    assert_eq!(state(&pool, 1, ROLE).await.as_deref(), Some("adding"));
    assert_eq!(claim_resume(&pool, 2).await.unwrap().1, Resumed::Remove);
    assert_eq!(state(&pool, 2, ROLE).await.as_deref(), Some("removing"));
    assert_eq!(claim_resume(&pool, 2).await, None);
    age(&pool, 2).await;
    assert_eq!(claim_resume(&pool, 2).await.unwrap().1, Resumed::RemoveAgain);
    assert_eq!(claim_resume(&pool, 3).await, None);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn rejoining_keeps_milestones_and_ends_verification(pool: PgPool) {
    const MARIA_ROLE: i64 = 503;
    const NEW_ROLE: i64 = 504;

    setup(&pool).await;
    add(&pool, MILESTONE, ROLE, 1).await;
    place(&pool, 1, ROLE).await;
    add(&pool, VERIFY, OTHER_ROLE, 1).await;
    place(&pool, 1, OTHER_ROLE).await;
    add(&pool, MARIA_VERIFY, MARIA_ROLE, 1).await;
    let claim = claim_add(&pool, Slot::Maria, 1, MARIA_ROLE).await.unwrap();
    settle(&pool, &claim, Outcome::Placed).await;
    sqlx::query!(
        "UPDATE role_placements SET changed_at = now() - interval '1 hour'"
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query!("UPDATE role_grants SET granted_at = now() - interval '1 hour'")
        .execute(&pool)
        .await
        .unwrap();
    let joined_at = Timestamp::now() - SignedDuration::from_mins(10);
    add(&pool, VERIFY, NEW_ROLE, 1).await;
    place(&pool, 1, NEW_ROLE).await;
    clear_tasks(&pool).await;

    let mut conn = pool.acquire().await.unwrap();
    for first in [true, false] {
        role_grants::member_joined(&mut conn, GUILD, Slot::Zayden, 1, joined_at)
            .await
            .unwrap();

        assert_eq!(grants(&pool).await, [
            grant(1, ROLE, MILESTONE),
            grant(1, MARIA_ROLE, MARIA_VERIFY),
            grant(1, NEW_ROLE, VERIFY),
        ]);
        assert_eq!(state(&pool, 1, ROLE).await, None);
        assert_eq!(state(&pool, 1, OTHER_ROLE).await, None);
        assert_eq!(state(&pool, 1, MARIA_ROLE).await.as_deref(), Some("placed"));
        assert_eq!(state(&pool, 1, NEW_ROLE).await.as_deref(), Some("placed"));
        assert_eq!(queued_for(&pool).await.contains(&ZAYDEN), first);
        if !first {
            assert_eq!(queued_for(&pool).await, Vec::<i64>::new());
        }
        clear_tasks(&pool).await;
    }
    assert_eq!(pending(&pool, Slot::Zayden).await, [change(
        1,
        ROLE,
        ChangeKind::Add,
        "Milestone reached"
    )]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn refused_changes_get_another_chance(pool: PgPool) {
    setup(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let mut retry = async || {
        role_grants::retry_refused(&mut conn, GUILD, Slot::Zayden).await.unwrap();
    };

    retry().await;
    assert_eq!(queued_for(&pool).await, Vec::<i64>::new());

    add(&pool, MILESTONE, ROLE, 1).await;
    place(&pool, 1, ROLE).await;
    clear_tasks(&pool).await;
    retry().await;
    assert_eq!(queued_for(&pool).await, Vec::<i64>::new());

    add(&pool, PODIUM, OTHER_ROLE, 2).await;
    note(&pool, 2, OTHER_ROLE, Note::AddRefused).await;
    add(&pool, VERIFY, THIRD_ROLE, 3).await;
    place(&pool, 3, THIRD_ROLE).await;
    release(&pool, VERIFY).await;
    let claim = claim_remove(&pool, 3, THIRD_ROLE).await.unwrap();
    settle(&pool, &claim, Outcome::RemoveRefused).await;
    assert_eq!(pending(&pool, Slot::Zayden).await, []);
    clear_tasks(&pool).await;

    retry().await;

    assert_eq!(state(&pool, 2, OTHER_ROLE).await, None);
    assert_eq!(state(&pool, 3, THIRD_ROLE).await.as_deref(), Some("placed"));
    assert_eq!(queued_for(&pool).await, [ZAYDEN]);
    assert_eq!(pending(&pool, Slot::Zayden).await, [
        change(3, THIRD_ROLE, ChangeKind::Remove, RELEASED),
        change(2, OTHER_ROLE, ChangeKind::Add, "Leaderboard place"),
    ]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn begin_add_waits_for_a_change_under_way(pool: PgPool) {
    setup(&pool).await;
    add(&pool, MILESTONE, ROLE, 1).await;
    place(&pool, 1, ROLE).await;
    release(&pool, MILESTONE).await;
    let _ = claim_remove(&pool, 1, ROLE).await.unwrap();
    clear_tasks(&pool).await;

    let claim = role_grants::begin_add(&pool, PODIUM, ROLE, 1).await.unwrap();

    assert_eq!(claim, None);
    assert_eq!(grants(&pool).await, [grant(1, ROLE, PODIUM)]);
    assert_eq!(state(&pool, 1, ROLE).await.as_deref(), Some("removing"));
    let tasks = queued(&pool).await;
    assert_eq!(tasks.len(), 1);
    assert!(tasks[0].run_at <= Timestamp::now(), "due now");

    add(&pool, MILESTONE, ROLE, 2).await;
    place(&pool, 2, ROLE).await;
    clear_tasks(&pool).await;

    let claim =
        role_grants::begin_add(&pool, PODIUM, ROLE, 2).await.unwrap().unwrap();

    assert_eq!(state(&pool, 2, ROLE).await.as_deref(), Some("adding"));
    let tasks = queued(&pool).await;
    assert_eq!(tasks.len(), 1);
    assert!(
        tasks[0].run_at > Timestamp::now() + SignedDuration::from_mins(4),
        "due after the cut-off"
    );
    settle(&pool, &claim, Outcome::Placed).await;
    assert_eq!(state(&pool, 2, ROLE).await.as_deref(), Some("placed"));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn begin_strip_respects_other_rules_and_found_roles(pool: PgPool) {
    setup(&pool).await;
    let strip = async |user| {
        role_grants::begin_strip(&pool, MILESTONE, ROLE, user).await.unwrap()
    };

    add(&pool, MILESTONE, ROLE, 1).await;
    add(&pool, PODIUM, ROLE, 1).await;
    place(&pool, 1, ROLE).await;
    assert_eq!(strip(1).await, None);
    assert_eq!(grants(&pool).await, [grant(1, ROLE, PODIUM)]);
    assert_eq!(state(&pool, 1, ROLE).await.as_deref(), Some("placed"));

    add(&pool, MILESTONE, ROLE, 2).await;
    note(&pool, 2, ROLE, Note::Found).await;
    assert_eq!(strip(2).await, None);
    assert_eq!(state(&pool, 2, ROLE).await, None);

    assert!(strip(3).await.is_some());
    assert_eq!(state(&pool, 3, ROLE).await.as_deref(), Some("removing"));

    add(&pool, MILESTONE, ROLE, 4).await;
    place(&pool, 4, ROLE).await;
    let claim = strip(4).await.unwrap();
    assert_eq!(state(&pool, 4, ROLE).await.as_deref(), Some("removing"));
    settle(&pool, &claim, Outcome::Removed).await;
    assert_eq!(state(&pool, 4, ROLE).await, None);
    assert_eq!(grants(&pool).await, [grant(1, ROLE, PODIUM)]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_role_held_by_other_means_is_not_removed(pool: PgPool) {
    setup(&pool).await;
    add(&pool, MILESTONE, ROLE, 1).await;
    let claim = claim_add(&pool, Slot::Zayden, 1, ROLE).await.unwrap();
    settle(&pool, &claim, Outcome::AddRefused).await;
    assert_eq!(state(&pool, 1, ROLE).await.as_deref(), Some("add_refused"));

    role_grants::record_held(&pool, MILESTONE, ROLE, 1).await.unwrap();
    assert_eq!(state(&pool, 1, ROLE).await.as_deref(), Some("found"));

    let claim = role_grants::begin_strip(&pool, MILESTONE, ROLE, 1).await.unwrap();
    assert_eq!(claim, None);
    assert_eq!(state(&pool, 1, ROLE).await, None);
    assert_eq!(grants(&pool).await, []);

    add(&pool, MILESTONE, ROLE, 2).await;
    place(&pool, 2, ROLE).await;
    role_grants::record_held(&pool, PODIUM, ROLE, 2).await.unwrap();
    assert_eq!(state(&pool, 2, ROLE).await.as_deref(), Some("placed"));
    assert_eq!(grants(&pool).await, [
        grant(2, ROLE, MILESTONE),
        grant(2, ROLE, PODIUM)
    ]);
}
