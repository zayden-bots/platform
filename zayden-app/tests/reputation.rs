use std::collections::BTreeMap;

use sqlx::PgPool;
use zayden_app::applications::Slot;
use zayden_app::reputation::{
    Happened,
    Member,
    Record,
    Summary,
    add,
    between,
    summary,
    void,
};

const HOME: i64 = 10;
const AWAY: i64 = 11;
const USER: i64 = 1;
const OTHER: i64 = 2;
const THIRD: i64 = 3;
const MODERATOR: i64 = 9;
const SOLD: &str = "market.sold";
const BOUGHT: &str = "market.bought";
const RUN: &str = "lfg.run";

const SALE: Record<'static> = Record {
    guild: HOME,
    slot: Slot::Zayden,
    topic: SOLD,
    key: "market:1",
    user: USER,
    witness: OTHER,
};
const PURCHASE: Record<'static> =
    Record { topic: BOUGHT, user: OTHER, witness: USER, ..SALE };

const MEMBER: Member = Member { guild: HOME, slot: Slot::Zayden, user: USER };
const THE_SALE: Happened<'static> =
    Happened { guild: HOME, slot: Slot::Zayden, key: "market:1" };

async fn save(pool: &PgPool, records: &[Record<'_>]) -> sqlx::Result<u64> {
    let mut conn = pool.acquire().await?;
    add(&mut conn, records).await
}

fn counted(topics: &[(&str, i64)], total: i64, people: i64) -> Summary {
    let topics: BTreeMap<_, _> =
        topics.iter().map(|(topic, count)| ((*topic).to_owned(), *count)).collect();
    Summary { topics, total, people }
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_record_counts_once(pool: PgPool) -> sqlx::Result<()> {
    assert_eq!(save(&pool, &[SALE, PURCHASE]).await?, 2);
    assert_eq!(save(&pool, &[SALE, PURCHASE]).await?, 0);
    assert_eq!(save(&pool, &[]).await?, 0);

    let topics = [SOLD, BOUGHT];
    assert_eq!(summary(&pool, MEMBER, &topics).await?, counted(&[(SOLD, 1)], 1, 1));
    let other = Member { user: OTHER, ..MEMBER };
    assert_eq!(summary(&pool, other, &topics).await?, counted(&[(BOUGHT, 1)], 1, 1));
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn several_witnesses_are_one_thing_and_several_people(
    pool: PgPool,
) -> sqlx::Result<()> {
    let run = Record { topic: RUN, key: "lfg:1", ..SALE };
    save(&pool, &[run, Record { witness: THIRD, ..run }]).await?;

    assert_eq!(summary(&pool, MEMBER, &[RUN]).await?, counted(&[(RUN, 1)], 1, 2));
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn the_same_person_counts_once_over_topics(pool: PgPool) -> sqlx::Result<()> {
    save(&pool, &[
        SALE,
        Record { key: "market:2", ..SALE },
        Record { topic: BOUGHT, key: "market:3", ..SALE },
        Record { topic: RUN, key: "lfg:1", witness: THIRD, ..SALE },
    ])
    .await?;

    assert_eq!(
        summary(&pool, MEMBER, &[SOLD, BOUGHT]).await?,
        counted(&[(BOUGHT, 1), (SOLD, 2)], 3, 1)
    );
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_member_cannot_confirm_themselves(pool: PgPool) -> sqlx::Result<()> {
    let refused = save(&pool, &[Record { witness: USER, ..SALE }]).await;

    assert!(matches!(
        refused,
        Err(sqlx::Error::Database(e)) if e.is_check_violation()
    ));
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_voided_record_stays_void(pool: PgPool) -> sqlx::Result<()> {
    save(&pool, &[SALE, PURCHASE, Record { key: "market:2", ..SALE }]).await?;
    let mut conn = pool.acquire().await?;

    assert_eq!(void(&mut conn, THE_SALE, MODERATOR, "fake").await?, 2);
    assert_eq!(void(&mut conn, THE_SALE, MODERATOR, "again").await?, 0);
    assert_eq!(add(&mut conn, &[SALE]).await?, 0);

    assert_eq!(summary(&pool, MEMBER, &[SOLD]).await?, counted(&[(SOLD, 1)], 1, 1));
    assert_eq!(between(&pool, MEMBER, OTHER).await?, 1);
    let reasons = sqlx::query_scalar!(
        r#"SELECT void_reason AS "reason!" FROM reputation_records
           WHERE voided_by = $1"#,
        MODERATOR
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(reasons, ["fake", "fake"]);
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn other_servers_and_bots_are_not_counted(pool: PgPool) -> sqlx::Result<()> {
    save(&pool, &[Record { guild: AWAY, ..SALE }, Record {
        slot: Slot::Maria,
        ..SALE
    }])
    .await?;

    assert_eq!(summary(&pool, MEMBER, &[SOLD]).await?, Summary::default());
    assert_eq!(between(&pool, MEMBER, OTHER).await?, 0);
    let mut conn = pool.acquire().await?;
    assert_eq!(void(&mut conn, THE_SALE, MODERATOR, "fake").await?, 0);
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_trade_between_two_members_counts_once(pool: PgPool) -> sqlx::Result<()> {
    save(&pool, &[
        SALE,
        PURCHASE,
        Record { key: "market:2", witness: THIRD, ..SALE },
        Record { topic: BOUGHT, key: "market:3", ..SALE },
    ])
    .await?;

    assert_eq!(between(&pool, MEMBER, OTHER).await?, 2);
    let other = Member { user: OTHER, ..MEMBER };
    assert_eq!(between(&pool, other, USER).await?, 2);
    Ok(())
}
