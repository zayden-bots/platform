use jiff::{SignedDuration, Timestamp};
use serde_json::json;
use sqlx::PgPool;
use zayden_app::applications::{ApplicationStore, NewApplication, Slot};
use zayden_app::mod_log::{
    Channels,
    Choice,
    KEEP_TRYING,
    LOG_TASK,
    LogPayload,
    Source,
    channel,
    choose,
    retry,
    write,
};
use zayden_app::parents::ensure_guild;
use zayden_app::tasks::{ScheduledTasks, Task};

const APP: i64 = 1001;
const GUILD: i64 = 10;

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn setup(pool: &PgPool, channels: &[(&str, Option<i64>)]) {
    ensure_guild(pool, GUILD).await.expect("the guild is stored");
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
    for (source, channel) in channels {
        sqlx::query!(
            "INSERT INTO mod_log_channels (guild_id, source, channel_id)
             VALUES ($1, $2, $3)",
            GUILD,
            *source,
            *channel
        )
        .execute(pool)
        .await
        .expect("the channel is stored");
    }
}

async fn log(pool: &PgPool, slot: Slot, key: &str) -> sqlx::Result<bool> {
    let mut conn = pool.acquire().await?;
    let message = json!({ "content": key });
    write(&mut conn, GUILD, slot, Source::Marketplace, key, message).await
}

async fn due(pool: &PgPool) -> sqlx::Result<Vec<Task>> {
    ScheduledTasks::claim_due(pool, APP, &[LOG_TASK], 10).await
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_source_uses_its_own_channel(pool: PgPool) -> sqlx::Result<()> {
    setup(&pool, &[("all", Some(70)), ("marketplace", Some(71))]).await;

    assert!(log(&pool, Slot::Zayden, "1").await?);

    let tasks = due(&pool).await?;
    let entry: LogPayload = tasks[0].payload().unwrap();
    assert_eq!((entry.guild, entry.channel, entry.attempt), (GUILD, 71, 0));
    assert_eq!(entry.message, json!({ "content": "1" }));
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_source_without_a_channel_uses_the_one_for_all(
    pool: PgPool,
) -> sqlx::Result<()> {
    setup(&pool, &[("all", Some(70)), ("infractions", Some(72))]).await;

    assert!(log(&pool, Slot::Zayden, "1").await?);

    let entry: LogPayload = due(&pool).await?[0].payload().unwrap();
    assert_eq!(entry.channel, 70);
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn the_channel_for_all_never_starts_joins_and_voice(
    pool: PgPool,
) -> sqlx::Result<()> {
    setup(&pool, &[("all", Some(70)), ("voice", Some(72))]).await;

    assert_eq!(channel(&pool, GUILD, Source::Joins).await?, None);
    assert_eq!(channel(&pool, GUILD, Source::Voice).await?, Some(72));
    assert_eq!(channel(&pool, GUILD, Source::Members).await?, Some(70));
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_source_that_is_off_logs_nothing(pool: PgPool) -> sqlx::Result<()> {
    setup(&pool, &[("all", Some(70)), ("marketplace", None)]).await;

    assert!(!log(&pool, Slot::Zayden, "1").await?);
    assert_eq!(due(&pool).await?, []);
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn nothing_is_logged_without_a_channel_or_a_bot(
    pool: PgPool,
) -> sqlx::Result<()> {
    setup(&pool, &[]).await;
    assert!(!log(&pool, Slot::Zayden, "1").await?);

    setup(&pool, &[("all", Some(70))]).await;
    assert!(!log(&pool, Slot::Maria, "1").await?, "no Maria serves the server");
    assert_eq!(due(&pool).await?, []);
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_key_is_queued_once_and_rolls_back_with_its_cause(
    pool: PgPool,
) -> sqlx::Result<()> {
    setup(&pool, &[("all", Some(70))]).await;

    let mut tx = pool.begin().await?;
    let message = json!({ "content": "gone" });
    let source = Source::Marketplace;
    assert!(write(&mut tx, GUILD, Slot::Zayden, source, "0", message).await?);
    tx.rollback().await?;

    assert!(log(&pool, Slot::Zayden, "1").await?);
    assert!(!log(&pool, Slot::Zayden, "1").await?);
    assert!(log(&pool, Slot::Zayden, "2").await?);
    assert_eq!(due(&pool).await?.len(), 2);
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_failed_entry_waits_longer_each_time(pool: PgPool) -> sqlx::Result<()> {
    setup(&pool, &[("all", Some(70))]).await;
    log(&pool, Slot::Zayden, "1").await?;
    let task = due(&pool).await?.remove(0);
    let entry: LogPayload = task.payload().unwrap();
    let mut conn = pool.acquire().await?;

    let mut waits = Vec::new();
    for attempt in [0, 1, 5, 6, 40] {
        let entry = LogPayload { attempt, ..entry.clone() };
        let before = Timestamp::now();
        assert!(retry(&mut conn, Slot::Zayden, &task.key, &entry).await?);
        assert!(!ScheduledTasks::complete(&pool, &task).await?, "queued again");

        let row = sqlx::query!(
            r#"SELECT run_at AS "run_at!: jiff_sqlx::Timestamp", payload
               FROM scheduled_tasks"#
        )
        .fetch_one(&pool)
        .await?;
        let next: LogPayload = serde_json::from_value(row.payload).unwrap();
        assert_eq!(next, LogPayload { attempt: attempt + 1, ..entry });
        let wait = row.run_at.to_jiff().duration_since(before);
        waits.push(wait.as_secs_f64().round() / 60.0);

        sqlx::query!("UPDATE scheduled_tasks SET claimed_at = now()")
            .execute(&pool)
            .await?;
    }
    assert_eq!(waits, [1.0, 2.0, 32.0, 64.0, 64.0]);
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn an_entry_is_given_up_after_a_day(pool: PgPool) -> sqlx::Result<()> {
    setup(&pool, &[("all", Some(70))]).await;
    let almost = KEEP_TRYING - SignedDuration::from_mins(2);
    let mut conn = pool.acquire().await?;

    for (age, kept) in [(almost, true), (KEEP_TRYING, false)] {
        let entry = LogPayload {
            guild: GUILD,
            channel: 70,
            message: json!({}),
            written_at: Timestamp::now() - age,
            attempt: 0,
        };
        let queued = retry(&mut conn, Slot::Zayden, "key", &entry).await?;
        assert_eq!(queued, kept, "{age:?}");
    }
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_source_follows_all_until_it_gets_its_own_choice(pool: PgPool) {
    setup(&pool, &[("all", Some(70))]).await;
    let mut conn = pool.acquire().await.unwrap();

    for source in [
        Source::Infractions,
        Source::Honeypot,
        Source::RoleGrants,
        Source::Tickets,
        Source::Settings,
        Source::Marketplace,
        Source::Server,
        Source::Members,
    ] {
        for (choice, to) in [
            (Choice::Channel(71), Some(71)),
            (Choice::Off, None),
            (Choice::Follow, Some(70)),
        ] {
            choose(&mut conn, GUILD, source, choice).await.unwrap();
            let channels = Channels::load(&pool, GUILD).await.unwrap();
            assert_eq!(channels.choice(source), choice);
            assert_eq!(channel(&pool, GUILD, source).await.unwrap(), to);
        }
    }
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn reports_follow_the_marketplace_and_then_all(pool: PgPool) {
    setup(&pool, &[("all", Some(70))]).await;
    let mut conn = pool.acquire().await.unwrap();
    let reports = Source::MarketplaceReports;
    assert_eq!(channel(&pool, GUILD, reports).await.unwrap(), Some(70));

    for (choice, to) in [(Choice::Channel(71), Some(71)), (Choice::Off, None)] {
        choose(&mut conn, GUILD, Source::Marketplace, choice).await.unwrap();
        assert_eq!(channel(&pool, GUILD, reports).await.unwrap(), to);
    }

    choose(&mut conn, GUILD, reports, Choice::Channel(72)).await.unwrap();
    assert_eq!(channel(&pool, GUILD, reports).await.unwrap(), Some(72));
}

#[test]
fn no_log_goes_anywhere_until_a_channel_is_picked() {
    let channels = Channels::default();

    for source in Source::EACH {
        assert_eq!(channels.choice(source), Choice::Follow);
        assert_eq!(channels.channel(source), None);
    }
    assert_eq!(channels.channel(Source::All), None);
}
