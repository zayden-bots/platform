use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use sqlx::PgPool;
use zayden_app::applications::{ApplicationStore, Keyring, NewApplication, Slot};
use zayden_app::entitlement::Tier;
use zayden_app::guilds::GuildPresence;
use zayden_app::logged_messages::{Kept, Said, forget, keep, purge, read, window};
use zayden_app::mod_log::{Choice, Event, Row, Source, choose, keeping_texts, lock};

const KEY: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";
const OTHER_KEY: &str = "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=";
const GUILD: i64 = 1;
const ZAYDEN: i64 = 300;
const MARIA: i64 = 301;

#[expect(
    clippy::unwrap_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
fn keyring(key: &str) -> Keyring {
    Keyring::parse(&format!("1:{key}"), "1").unwrap()
}

fn said(text: &str) -> Said {
    Said {
        author: 50,
        name: "some_one".to_owned(),
        bot: false,
        text: text.to_owned(),
        files: vec!["cat.png".to_owned()],
    }
}

fn kept(message: i64, guild: i64, text: &str, hours: i64) -> Kept {
    // Postgres keeps microseconds.
    let now = Timestamp::from_second(Timestamp::now().as_second());
    Kept {
        message,
        guild,
        said: Some(said(text)),
        expires_at: now.unwrap_or_default() + SignedDuration::from_hours(hours),
    }
}

/// A server with this log that Zayden is in.
#[expect(
    clippy::unwrap_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn server(pool: &PgPool, guild: i64) {
    for (id, slot) in [(ZAYDEN, Slot::Zayden), (MARIA, Slot::Maria)] {
        let bot = NewApplication {
            application_id: id,
            slot,
            bot_user_id: id,
            name: slot.name(),
            avatar: None,
        };
        ApplicationStore::register_default(pool, &bot).await.unwrap();
        GuildPresence::joined(pool, guild, id, Timestamp::now()).await.unwrap();
    }
    pick(pool, guild, Source::Messages, Choice::Channel(70)).await;
}

#[expect(
    clippy::unwrap_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn pick(pool: &PgPool, guild: i64, row: impl Into<Row>, choice: Choice) {
    let mut conn = pool.acquire().await.unwrap();
    choose(&mut conn, guild, row, choice).await.unwrap();
}

#[expect(
    clippy::unwrap_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn left(pool: &PgPool) -> Vec<i64> {
    let ids = sqlx::query_scalar!(
        "SELECT message_id FROM logged_messages ORDER BY message_id"
    );
    ids.fetch_all(pool).await.unwrap()
}

#[test]
fn a_better_plan_looks_back_further() {
    let days = |tier| window(tier).as_hours() / 24;
    assert_eq!([Tier::Free, Tier::Pro, Tier::Ultra].map(days), [1, 7, 30]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn what_was_said_comes_back_until_it_runs_out(pool: PgPool) {
    server(&pool, GUILD).await;
    let keys = keyring(KEY);
    let mut conn = pool.acquire().await.unwrap();
    let first = kept(1, GUILD, "hello", 1);
    let left_out = Kept { said: None, ..kept(2, GUILD, "", 1) };
    let old = kept(3, GUILD, "old", -1);
    let all = [first.clone(), left_out.clone(), old];
    keep(&mut conn, &keys, &all).await.unwrap();

    let found = read(&pool, &keys, &[1, 2, 3, 4]).await.unwrap();
    assert_eq!(found.get(&1), Some(&first));
    assert_eq!(found.get(&2), Some(&left_out));
    assert_eq!(found.len(), 2);

    let edited = kept(1, GUILD, "hello again", 2);
    keep(&mut conn, &keys, std::slice::from_ref(&edited)).await.unwrap();
    let found = read(&pool, &keys, &[1]).await.unwrap();
    assert_eq!(found.get(&1), Some(&edited));

    forget(&pool, &[1]).await.unwrap();
    assert_eq!(left(&pool).await, [2, 3]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn the_text_is_encrypted(pool: PgPool) {
    server(&pool, GUILD).await;
    let mut conn = pool.acquire().await.unwrap();
    let message = kept(1, GUILD, "hello", 1);
    keep(&mut conn, &keyring(KEY), &[message]).await.unwrap();

    let stored = sqlx::query_scalar!("SELECT ciphertext FROM logged_messages")
        .fetch_one(&pool)
        .await
        .unwrap()
        .unwrap();
    assert!(!stored.windows(5).any(|part| part == b"hello"));
    assert!(!stored.windows(8).any(|part| part == b"some_one"));

    let found = read(&pool, &keyring(OTHER_KEY), &[1]).await.unwrap();
    assert!(found.is_empty(), "a message that can't be opened isn't an error");

    sqlx::query!("UPDATE logged_messages SET author_id = 51")
        .execute(&pool)
        .await
        .unwrap();
    let found = read(&pool, &keyring(KEY), &[1]).await.unwrap();
    assert!(found.is_empty(), "nobody else can be made its author");
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_purge_removes_what_ran_out_or_isnt_wanted(pool: PgPool) {
    let (off, gone) = (2, 3);
    for guild in [GUILD, off, gone] {
        server(&pool, guild).await;
    }
    let messages =
        [kept(1, GUILD, "", 1), kept(2, GUILD, "", -1), kept(3, off, "", 1)];
    let mut conn = pool.acquire().await.unwrap();
    keep(&mut conn, &keyring(KEY), &messages).await.unwrap();
    keep(&mut conn, &keyring(KEY), &[kept(4, gone, "", 1)]).await.unwrap();

    assert_eq!(purge(&pool).await.unwrap(), 1);
    assert_eq!(left(&pool).await, [1, 3, 4]);

    pick(&pool, off, Source::Messages, Choice::Off).await;
    GuildPresence::left(&pool, gone, ZAYDEN).await.unwrap();
    assert_eq!(purge(&pool).await.unwrap(), 2, "Maria doesn't have this log");
    assert_eq!(left(&pool).await, [1]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_purge_leaves_the_texts_of_a_log_that_is_being_switched_on(pool: PgPool) {
    server(&pool, GUILD).await;
    pick(&pool, GUILD, Source::Messages, Choice::Off).await;
    let mut conn = pool.acquire().await.unwrap();
    keep(&mut conn, &keyring(KEY), &[kept(1, GUILD, "", 1)]).await.unwrap();

    let mut saving = pool.begin().await.unwrap();
    lock(&mut saving, GUILD).await.unwrap();
    let on = Choice::Channel(70);
    choose(&mut saving, GUILD, Source::Messages, on).await.unwrap();
    let purging = tokio::spawn({
        let pool = pool.clone();
        async move { purge(&pool).await }
    });
    while sqlx::query_scalar!(
        r#"SELECT count(*) AS "waiting!" FROM pg_stat_activity
           WHERE datname = current_database() AND wait_event_type = 'Lock'"#
    )
    .fetch_one(&pool)
    .await
    .unwrap()
        == 0
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    saving.commit().await.unwrap();

    assert_eq!(purging.await.unwrap().unwrap(), 0);
    assert_eq!(left(&pool).await, [1]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_purge_leaves_what_a_single_event_needs(pool: PgPool) {
    let to = Choice::Channel(70);
    let messages = Row::from(Source::Messages);
    let servers = [
        (1, messages, to, true),
        (2, Event::MessagesDeleted.into(), to, true),
        (3, Event::MessagesPinned.into(), to, false),
        (4, Source::Voice.into(), to, false),
        (5, Event::MessagesEdited.into(), Choice::Off, false),
    ];
    let mut conn = pool.acquire().await.unwrap();
    for (guild, row, choice, _) in servers {
        server(&pool, guild).await;
        pick(&pool, guild, messages, Choice::Follow).await;
        pick(&pool, guild, row, choice).await;
        let message = kept(guild, guild, "", 1);
        keep(&mut conn, &keyring(KEY), &[message]).await.unwrap();
    }

    let guilds = servers.map(|(guild, ..)| guild);
    let keeping = keeping_texts(&pool, &guilds).await.unwrap();
    for (guild, row, _, keeps) in servers {
        assert_eq!(keeping.contains(&guild), keeps, "{row}");
    }
    assert_eq!(purge(&pool).await.unwrap(), 3);
    assert_eq!(left(&pool).await, [1, 2]);
}
