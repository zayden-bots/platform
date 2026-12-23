use std::collections::{HashMap, HashSet};

use sqlx::PgPool;
use zayden_app::privacy::{choices, overridden, set};

const PROFILE: &str = "profile.jellyfin";
const OTHER: &str = "profile.levels";

const USER: i64 = 1;
const FRIEND: i64 = 2;
const STRANGER: i64 = 3;

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn choices_are_saved_and_replaced(pool: PgPool) {
    assert_eq!(choices(&pool, USER).await.unwrap(), HashMap::new());

    let mut conn = pool.acquire().await.unwrap();
    set(&mut conn, USER, &[(PROFILE, true), (OTHER, false)]).await.unwrap();
    set(&mut conn, FRIEND, &[(PROFILE, false)]).await.unwrap();
    assert_eq!(
        choices(&pool, USER).await.unwrap(),
        HashMap::from([(PROFILE.to_owned(), true), (OTHER.to_owned(), false)])
    );

    set(&mut conn, USER, &[(PROFILE, false)]).await.unwrap();
    assert_eq!(
        choices(&pool, USER).await.unwrap(),
        HashMap::from([(PROFILE.to_owned(), false), (OTHER.to_owned(), false)])
    );
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn the_last_choice_for_a_feature_wins(pool: PgPool) {
    let mut conn = pool.acquire().await.unwrap();
    set(&mut conn, USER, &[(PROFILE, true), (PROFILE, false)]).await.unwrap();

    assert_eq!(
        choices(&pool, USER).await.unwrap(),
        HashMap::from([(PROFILE.to_owned(), false)])
    );
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn saving_nothing_changes_nothing(pool: PgPool) {
    let mut conn = pool.acquire().await.unwrap();
    set(&mut conn, USER, &[]).await.unwrap();

    assert_eq!(choices(&pool, USER).await.unwrap(), HashMap::new());
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn saving_again_moves_the_change_time(pool: PgPool) {
    let mut conn = pool.acquire().await.unwrap();
    set(&mut conn, USER, &[(PROFILE, true)]).await.unwrap();

    sqlx::query!("UPDATE privacy_choices SET changed_at = now() - interval '1 day'")
        .execute(&pool)
        .await
        .unwrap();

    set(&mut conn, USER, &[(PROFILE, true)]).await.unwrap();

    let recent = sqlx::query_scalar!(
        r#"SELECT changed_at > now() - interval '1 minute' AS "recent!"
           FROM privacy_choices WHERE user_id = $1"#,
        USER
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(recent);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn overridden_finds_only_explicit_matching_choices(pool: PgPool) {
    let mut conn = pool.acquire().await.unwrap();
    set(&mut conn, USER, &[(PROFILE, true)]).await.unwrap();
    set(&mut conn, FRIEND, &[(PROFILE, false), (OTHER, true)]).await.unwrap();
    let everyone = [USER, FRIEND, STRANGER];

    assert_eq!(
        overridden(&pool, PROFILE, true, &everyone).await.unwrap(),
        HashSet::from([USER])
    );
    assert_eq!(
        overridden(&pool, PROFILE, false, &everyone).await.unwrap(),
        HashSet::from([FRIEND])
    );
    assert_eq!(
        overridden(&pool, PROFILE, true, &[FRIEND, STRANGER]).await.unwrap(),
        HashSet::new()
    );
    assert_eq!(overridden(&pool, PROFILE, true, &[]).await.unwrap(), HashSet::new());
}
