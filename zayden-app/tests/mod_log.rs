use std::collections::HashSet;

use jiff::{SignedDuration, Timestamp};
use serde_json::json;
use sqlx::PgPool;
use zayden_app::applications::{ApplicationStore, NewApplication, Slot};
use zayden_app::mod_log::{
    Channels,
    Choice,
    Event,
    KEEP_TRYING,
    LOG_TASK,
    LogPayload,
    Row,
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
    write(&mut conn, GUILD, slot, Event::MarketplacePosted, key, message).await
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

    assert_eq!(channel(&pool, GUILD, Event::JoinsJoined).await?, None);
    assert_eq!(channel(&pool, GUILD, Event::VoiceStaff).await?, Some(72));
    assert_eq!(channel(&pool, GUILD, Event::MembersKicked).await?, Some(70));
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
    let event = Event::MarketplacePosted;
    assert!(write(&mut tx, GUILD, Slot::Zayden, event, "0", message).await?);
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
async fn a_choice_is_stored_until_the_row_follows_again(pool: PgPool) {
    setup(&pool, &[("all", Some(70))]).await;
    let mut conn = pool.acquire().await.unwrap();
    let event = Event::AutomodDeleted;

    for (choice, to) in [
        (Choice::Channel(71), Some(71)),
        (Choice::Off, None),
        (Choice::Follow, Some(70)),
    ] {
        choose(&mut conn, GUILD, event, choice).await.unwrap();
        let channels = Channels::load(&pool, GUILD).await.unwrap();
        assert_eq!(channels.choice(event), choice);
        assert_eq!(channel(&pool, GUILD, event).await.unwrap(), to);
    }
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn an_entry_an_older_binary_queued_isnt_queued_again(
    pool: PgPool,
) -> sqlx::Result<()> {
    setup(&pool, &[("all", Some(70))]).await;

    assert!(log(&pool, Slot::Zayden, "posted:1").await?);

    let tasks = due(&pool).await?;
    assert_eq!(tasks[0].key, format!("{GUILD}:marketplace:posted:1"));
    Ok(())
}

/// The nearest choice, from the main log to the row itself.
fn nearest(choices: &[Choice]) -> Option<i64> {
    let nearest = choices.iter().rfind(|choice| **choice != Choice::Follow)?;
    match nearest {
        Choice::Channel(channel) => Some(*channel),
        Choice::Follow | Choice::Off => None,
    }
}

fn combinations(levels: i64) -> Vec<Vec<Choice>> {
    (0..levels).fold(vec![Vec::new()], |made, level| {
        made.iter()
            .flat_map(|before| {
                [Choice::Follow, Choice::Off, Choice::Channel(70 + level)]
                    .map(|choice| [before.as_slice(), &[choice]].concat())
            })
            .collect()
    })
}

#[test]
fn the_nearest_choice_wins_on_every_level() {
    let [all, server] = [Source::All, Source::Server].map(Row::from);
    let details = Event::ServerDetailsName;
    let chains = [
        vec![all, server, Source::Automod.into(), Event::AutomodDeleted.into()],
        vec![all, Source::Tickets.into(), Event::TicketsClosed.into()],
        vec![all, Source::Marketplace.into(), Event::MarketplaceReports.into()],
        vec![Source::Voice.into(), Event::VoiceStaff.into()],
    ];
    for chain in chains {
        for choices in combinations(i64::try_from(chain.len()).unwrap()) {
            let picked = chain.iter().copied().zip(choices.iter().copied());
            let channels: Channels = picked.collect();
            for (level, row) in chain.iter().enumerate() {
                let to = nearest(&choices[..=level]);
                assert_eq!(channels.channel_of(*row), to, "{row} {choices:?}");
            }
        }
    }

    let picks = [(all, Choice::Channel(70)), (server, Choice::Off)];
    let channels: Channels = picks.into_iter().collect();
    assert_eq!(channels.channel(Event::ChannelsDeleted), None);
    assert_eq!(channels.channel(details), None);
    assert_eq!(channels.channel(Event::MembersKicked), Some(70));

    let off = (Source::ServerDetails.into(), Choice::Off);
    let channels: Channels = [picks[0], off].into_iter().collect();
    assert_eq!(channels.channel(details), None);
    assert_eq!(channels.channel(Event::ChannelsDeleted), Some(70));
}

#[test]
fn a_flagged_row_only_starts_with_a_channel_of_its_own() {
    let all = (Source::All.into(), Choice::Channel(70));
    let server = (Source::Server.into(), Choice::Channel(71));
    let channels: Channels = [all, server].into_iter().collect();

    let flagged: Vec<_> =
        Row::each().filter(|row| !row.flags().is_empty()).collect();
    assert_eq!(
        flagged,
        [Source::Joins, Source::Voice, Source::Messages].map(Row::from)
    );
    for row in flagged {
        assert_eq!(channels.channel_of(row), None, "{row}");
        let own: Channels =
            [all, server, (row, Choice::Channel(72))].into_iter().collect();
        assert_eq!(own.channel_of(row), Some(72), "{row}");
    }
}

#[test]
fn no_log_goes_anywhere_until_a_channel_is_picked() {
    let channels = Channels::default();

    for row in Row::each() {
        assert_eq!(channels.choice(row), Choice::Follow);
        assert_eq!(channels.channel_of(row), None);
    }
}

/// The rows that a server could have before events had rows of their own.
#[test]
fn without_rows_for_events_everything_goes_where_it_went() {
    let old = [
        ("all", Source::EACH),
        ("server", &[
            Source::ServerDetails,
            Source::Channels,
            Source::Roles,
            Source::Invites,
            Source::Webhooks,
            Source::Emoji,
            Source::Apps,
            Source::Automod,
            Source::Onboarding,
        ]),
    ];
    let main = (Source::All.into(), Choice::Channel(70));
    for (key, sources) in old {
        let row = Row::each().find(|row| row.key() == key).unwrap();
        let channels: Channels =
            [main, (row, Choice::Channel(71))].into_iter().collect();
        for event in Event::EACH {
            let source = event.source();
            let is_flagged = !source.flags().is_empty();
            let to = match sources.contains(&source) {
                _ if is_flagged => None,
                true => Some(71),
                false => Some(70),
            };
            assert_eq!(channels.channel(*event), to, "{event}");
        }
    }
    for source in Source::EACH {
        let picked = (Row::from(*source), Choice::Channel(72));
        let channels: Channels = [main, picked].into_iter().collect();
        for event in source.events() {
            assert_eq!(channels.channel(*event), Some(72), "{event}");
        }
    }
}

#[test]
fn every_row_has_a_key_and_a_name_of_its_own() {
    let rows: Vec<_> = Row::each().collect();
    let keys: HashSet<_> = rows.iter().map(|row| row.key()).collect();
    let names: HashSet<_> = rows.iter().map(ToString::to_string).collect();

    assert_eq!(rows.len(), 2 + Source::EACH.len() + Event::EACH.len());
    assert_eq!((keys.len(), names.len()), (rows.len(), rows.len()));
    for event in Event::EACH {
        let (source, _) = event.key().split_once('.').unwrap();
        assert_eq!(source, event.source().key());
    }
    let reports = Event::MarketplaceReports.key();
    assert_eq!(reports, "marketplace.reports", "servers have rows with it");
}

#[test]
fn texts_are_kept_while_something_shows_them() {
    let [messages, edited, deleted, together, pinned] = [
        Source::Messages.into(),
        Event::MessagesEdited.into(),
        Event::MessagesDeleted.into(),
        Event::MessagesDeletedTogether.into(),
        Event::MessagesPinned.into(),
    ];
    let to = Choice::Channel(70);
    let keeps = |picks: &[(Row, Choice)]| {
        picks.iter().copied().collect::<Channels>().keeps_texts()
    };

    for row in [messages, edited, deleted, together] {
        assert!(keeps(&[(row, to)]), "{row}");
    }
    assert!(keeps(&[(messages, Choice::Off), (deleted, to)]));
    assert!(keeps(&[(messages, to), (edited, Choice::Off), (deleted, Choice::Off)]));

    assert!(!keeps(&[]));
    assert!(!keeps(&[(Source::All.into(), to)]));
    assert!(!keeps(&[(pinned, to)]));
    let off = [edited, deleted, together].map(|row| (row, Choice::Off));
    assert!(!keeps(&[[(messages, to)].as_slice(), &off].concat()));
}
