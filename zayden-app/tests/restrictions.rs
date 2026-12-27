use std::collections::HashSet;

use jiff::{SignedDuration, Timestamp};
use sqlx::PgPool;
use zayden_app::restrictions::{
    Action,
    NewRestriction,
    Restriction,
    among,
    is_restricted,
    lift,
    of_member,
    purge,
    restrict,
};

const HOME: i64 = 10;
const AWAY: i64 = 11;
const USER: i64 = 1;
const OTHER: i64 = 2;
const MODERATOR: i64 = 9;

const FOREVER: NewRestriction<'static> = NewRestriction {
    guild: HOME,
    user: USER,
    action: Action::Transfer,
    by: MODERATOR,
    reason: Some("alt accounts"),
    until: None,
};

/// Whole seconds, because Postgres keeps microseconds.
fn in_hours(hours: i64) -> Timestamp {
    let now = SignedDuration::from_secs(Timestamp::now().as_second());
    Timestamp::UNIX_EPOCH + now + SignedDuration::from_hours(hours)
}

async fn save(pool: &PgPool, new: &NewRestriction<'_>) -> sqlx::Result<()> {
    let mut conn = pool.acquire().await?;
    restrict(&mut conn, new).await
}

#[test]
fn every_action_has_its_own_key() {
    let keys: HashSet<_> =
        Action::ALL.iter().map(|action| action.as_str()).collect();
    assert_eq!(keys.len(), Action::ALL.len());
    for action in Action::ALL {
        assert_eq!(Action::parse(action.as_str()), Some(action));
    }
    assert_eq!(Action::parse("unknown"), None);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_restriction_covers_one_action_of_one_member_in_one_server(pool: PgPool) {
    save(&pool, &FOREVER).await.unwrap();

    for (guild, user, action, expected) in [
        (HOME, USER, Action::Transfer, true),
        (HOME, USER, Action::Xp, false),
        (HOME, OTHER, Action::Transfer, false),
        (AWAY, USER, Action::Transfer, false),
    ] {
        let found = is_restricted(&pool, guild, user, action).await.unwrap();
        assert_eq!(found, expected, "{guild} {user} {action:?}");
    }
    let found = among(&pool, HOME, &[OTHER, USER], Action::Transfer).await.unwrap();
    assert_eq!(found, HashSet::from([USER]));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_restriction_ends_by_itself(pool: PgPool) {
    let ended = NewRestriction { until: Some(in_hours(-1)), ..FOREVER };
    let running =
        NewRestriction { action: Action::Xp, until: Some(in_hours(1)), ..FOREVER };
    let forever = NewRestriction { action: Action::Suggestion, ..FOREVER };
    for new in [&ended, &running, &forever] {
        save(&pool, new).await.unwrap();
    }

    assert!(!is_restricted(&pool, HOME, USER, ended.action).await.unwrap());
    assert!(is_restricted(&pool, HOME, USER, running.action).await.unwrap());
    let actions = async || {
        let found = of_member(&pool, HOME, USER).await.unwrap();
        found.into_iter().map(|row| row.action).collect::<Vec<_>>()
    };
    assert_eq!(actions().await, [Action::Xp, Action::Suggestion]);

    assert_eq!(purge(&pool).await.unwrap(), 1);
    assert_eq!(purge(&pool).await.unwrap(), 0);
    assert_eq!(actions().await, [Action::Xp, Action::Suggestion]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_new_restriction_replaces_the_old_one(pool: PgPool) {
    save(&pool, &FOREVER).await.unwrap();
    let until = Some(in_hours(24));
    let shorter = NewRestriction { by: OTHER, reason: None, until, ..FOREVER };
    save(&pool, &shorter).await.unwrap();

    assert_eq!(of_member(&pool, HOME, USER).await.unwrap(), [Restriction {
        action: Action::Transfer,
        by: OTHER,
        reason: None,
        until,
    }]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn lifting_says_whether_it_changed_anything(pool: PgPool) {
    let lift = async |action| lift(&pool, HOME, USER, action).await.unwrap();
    assert!(!lift(Action::Transfer).await);

    save(&pool, &FOREVER).await.unwrap();
    assert!(!lift(Action::Xp).await);
    assert!(lift(Action::Transfer).await);
    assert!(!lift(Action::Transfer).await);
    assert!(!is_restricted(&pool, HOME, USER, Action::Transfer).await.unwrap());

    let ended = NewRestriction { until: Some(in_hours(-1)), ..FOREVER };
    save(&pool, &ended).await.unwrap();
    assert!(!lift(Action::Transfer).await, "it had already ended");
}
