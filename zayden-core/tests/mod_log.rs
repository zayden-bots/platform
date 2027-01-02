use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::json;
use serenity::all::{CreateAllowedMentions, Http, HttpBuilder, RoleId, Token};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use zayden_app::applications::{ApplicationStore, NewApplication, Slot};
use zayden_app::mod_log::{
    Change,
    Channels,
    Choice,
    Editor,
    Event,
    LOG_TASK,
    LogPayload,
    Row,
    Source,
    write_change,
};
use zayden_app::parents::ensure_guild;
use zayden_app::tasks::{ScheduledTasks, Task};
use zayden_core::mod_log::{Entry, set_channels, test};
use zayden_core::{HandlerError, Post, mod_log};

const APP: i64 = 1001;
const GUILD: i64 = 10;

struct Discord {
    status: Arc<AtomicU16>,
    requests: Arc<AtomicUsize>,
    http: Http,
}

/// Reads the whole request, or closing the socket could reset the connection.
async fn read_request(socket: &mut TcpStream) -> Option<()> {
    let mut request = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let read = socket.read(&mut chunk).await.ok().filter(|read| *read > 0)?;
        request.extend_from_slice(chunk.get(..read)?);
        let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let length = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .and_then(|length| length.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if body.len() >= length {
            return Some(());
        }
    }
}

/// Stands for a Discord that takes the request and never answers.
const SILENT: u16 = 0;

async fn serve(mut socket: TcpStream, status: u16) -> Option<()> {
    read_request(&mut socket).await?;
    if status == SILENT {
        std::future::pending::<()>().await;
    }
    let body = json!({ "code": 0, "message": "no" }).to_string();
    let response = format!(
        "HTTP/1.1 {status} Fake\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(response.as_bytes()).await.ok()?;
    socket.shutdown().await.ok()
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn discord() -> Discord {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = listener.local_addr().expect("the port is known");
    let status = Arc::new(AtomicU16::new(500));
    let requests = Arc::new(AtomicUsize::new(0));

    let (answer, seen) = (Arc::clone(&status), Arc::clone(&requests));
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            seen.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(serve(socket, answer.load(Ordering::SeqCst)));
        }
    });

    let token: Token = "MTAw.test.token".parse().expect("a well-formed token");
    let http = HttpBuilder::new(token)
        .proxy(format!("http://{address}"))
        .ratelimiter_disabled(true)
        .build();
    Discord { status, requests, http }
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn register(pool: &PgPool) {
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
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn queued_entry(pool: &PgPool) -> Task {
    register(pool).await;
    sqlx::query!(
        "INSERT INTO mod_log_channels (guild_id, source, channel_id)
         VALUES ($1, 'all', 70)",
        GUILD
    )
    .execute(pool)
    .await
    .expect("the channel is stored");

    let mut conn = pool.acquire().await.expect("a connection");
    let post = Post::content("<@1> @everyone")
        .allowed_mentions(CreateAllowedMentions::new().everyone(true));
    let event = Event::MarketplacePosted;
    mod_log::write(&mut conn, GUILD, Slot::Zayden, event, "1", post)
        .await
        .expect("the entry is queued");
    ScheduledTasks::claim_due(pool, APP, &[LOG_TASK], 1)
        .await
        .expect("the claim runs")
        .pop()
        .expect("the entry is due")
}

/// Delivers the entry and finishes its task, as the runner does.
async fn run(
    discord: &Discord,
    pool: &PgPool,
    task: &Task,
) -> Result<(), HandlerError> {
    let delivered = mod_log::deliver(&discord.http, pool, Slot::Zayden, task).await;
    ScheduledTasks::complete(pool, task).await?;
    delivered
}

async fn waiting(pool: &PgPool) -> sqlx::Result<i64> {
    sqlx::query_scalar!(r#"SELECT count(*) AS "waiting!" FROM scheduled_tasks"#)
        .fetch_one(pool)
        .await
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn an_entry_pings_nobody(pool: PgPool) {
    let entry: LogPayload = queued_entry(&pool).await.payload().unwrap();

    assert_eq!(entry.message["content"], "<@1> @everyone");
    assert_eq!(
        entry.message["allowed_mentions"],
        json!({ "parse": [], "users": [], "roles": [] })
    );
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn an_entry_for_a_role_pings_only_that_role(pool: PgPool) {
    let _ = queued_entry(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let post = Post::content("<@&5> <@1> @everyone")
        .allowed_mentions(CreateAllowedMentions::new().everyone(true));
    let (event, role) = (Event::MarketplaceReports, RoleId::new(5));

    mod_log::write_to(&mut conn, GUILD, Slot::Zayden, event, "2", post, role)
        .await
        .unwrap();

    let task = ScheduledTasks::claim_due(&pool, APP, &[LOG_TASK], 1).await.unwrap();
    let entry: LogPayload = task[0].payload().unwrap();
    assert_eq!(
        entry.message["allowed_mentions"],
        json!({ "parse": [], "users": [], "roles": ["5"] })
    );
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn an_entry_is_tried_again_after_a_passing_error(pool: PgPool) {
    let discord = discord().await;
    let task = queued_entry(&pool).await;

    run(&discord, &pool, &task).await.unwrap();

    assert!(discord.requests.load(Ordering::SeqCst) > 0);
    assert_eq!(waiting(&pool).await.unwrap(), 1);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_refused_entry_is_dropped(pool: PgPool) {
    let discord = discord().await;
    let task = queued_entry(&pool).await;

    for status in [403, 404] {
        discord.status.store(status, Ordering::SeqCst);
        assert!(run(&discord, &pool, &task).await.is_err(), "{status}");
        assert_eq!(waiting(&pool).await.unwrap(), 0, "{status}");
    }
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn an_entry_with_an_unreadable_answer_is_not_sent_again(pool: PgPool) {
    let discord = discord().await;
    let task = queued_entry(&pool).await;

    discord.status.store(200, Ordering::SeqCst);
    run(&discord, &pool, &task).await.unwrap();

    assert_eq!(discord.requests.load(Ordering::SeqCst), 1);
    assert_eq!(waiting(&pool).await.unwrap(), 0);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn an_entry_without_an_answer_is_tried_again(pool: PgPool) {
    let Discord { status, requests, http } = discord().await;
    let task = queued_entry(&pool).await;
    status.store(SILENT, Ordering::SeqCst);

    let sending = {
        let (pool, task) = (pool.clone(), task.clone());
        tokio::spawn(async move {
            mod_log::deliver(&http, &pool, Slot::Zayden, &task).await
        })
    };
    while requests.load(Ordering::SeqCst) == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(61)).await;
    tokio::time::resume();

    sending.await.unwrap().unwrap();
    ScheduledTasks::complete(&pool, &task).await.unwrap();
    assert_eq!(waiting(&pool).await.unwrap(), 1);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_post_only_joins_the_queue_when_discord_is_down(pool: PgPool) {
    let discord = discord().await;
    register(&pool).await;
    let post = async || {
        let entry = Entry::new("Role changed").post();
        let slot = Slot::Zayden;
        mod_log::post_now(&discord.http, &pool, GUILD, slot, 70, entry).await
    };

    discord.status.store(200, Ordering::SeqCst);
    post().await.unwrap();
    assert_eq!(waiting(&pool).await.unwrap(), 0);

    for status in [400, 403, 404] {
        discord.status.store(status, Ordering::SeqCst);
        let refused = post().await.unwrap_err();
        assert!(matches!(refused, HandlerError::Discord(_)), "{refused:?}");
        assert_eq!(waiting(&pool).await.unwrap(), 0, "{status}");
    }

    discord.status.store(500, Ordering::SeqCst);
    post().await.unwrap();
    let task = ScheduledTasks::claim_due(&pool, APP, &[LOG_TASK], 2).await.unwrap();
    let [task] = task.as_slice() else {
        panic!("{task:?}");
    };
    let entry: LogPayload = task.payload().unwrap();
    assert_eq!((entry.guild, entry.channel), (GUILD, 70));
    assert_eq!(entry.message["embeds"][0]["title"], "Role changed");
    assert_eq!(
        entry.message["allowed_mentions"],
        json!({ "parse": [], "users": [], "roles": [] })
    );
    // The first try can have arrived, so the next one has to carry its nonce.
    let nonce = entry.message["nonce"].as_str().unwrap();
    assert!(task.key.ends_with(nonce) && nonce.len() <= 25, "{nonce}");
}

/// The channel and the text of every entry that waits, by channel.
async fn entries(pool: &PgPool) -> Vec<(i64, String)> {
    let mut entries: Vec<_> = ScheduledTasks::claim_due(pool, APP, &[LOG_TASK], 10)
        .await
        .unwrap_or_default()
        .iter()
        .filter_map(|task| task.payload::<LogPayload>().ok())
        .filter_map(|entry| {
            let text = entry.message.pointer("/embeds/0/description")?;
            Some((entry.channel, text.as_str()?.to_owned()))
        })
        .collect();
    entries.sort_unstable();
    entries
}

async fn pick<R: Into<Row> + Copy + Sync>(
    pool: &PgPool,
    picks: &[(R, Choice)],
) -> sqlx::Result<()> {
    let picks: Vec<(Row, Choice)> =
        picks.iter().map(|&(row, choice)| (row.into(), choice)).collect();
    let mut tx = pool.begin().await?;
    set_channels(&mut tx, GUILD, Slot::Zayden, 5, &picks).await?;
    tx.commit().await
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn moving_a_log_is_logged_in_both_channels(pool: PgPool) {
    register(&pool).await;

    pick(&pool, &[(Source::All, Choice::Channel(70))]).await.unwrap();
    let first = entries(&pool).await;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].0, 70);
    assert!(first[0].1.contains("**By:** <@5>"), "{}", first[0].1);
    assert!(first[0].1.contains("**Main log:** off → <#70>"), "{}", first[0].1);

    pick(&pool, &[
        (Source::All, Choice::Channel(70)),
        (Source::Infractions, Choice::Channel(71)),
    ])
    .await
    .unwrap();
    let moved = entries(&pool).await;
    let channels: Vec<_> = moved.iter().map(|(channel, _)| *channel).collect();
    assert_eq!(channels, [70, 71]);
    for (_, text) in moved {
        assert!(
            text.contains("**Infractions:** same as main log → <#71>"),
            "{text}"
        );
        assert!(!text.contains("**Main log:**"), "{text}");
    }
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_log_cannot_be_switched_off_unseen(pool: PgPool) {
    register(&pool).await;
    pick(&pool, &[(Source::All, Choice::Channel(70))]).await.unwrap();
    entries(&pool).await;

    pick(&pool, &[(Source::Infractions, Choice::Off)]).await.unwrap();
    let off = entries(&pool).await;
    assert_eq!(off.len(), 1);
    assert_eq!(off[0].0, 70);
    assert!(off[0].1.contains("same as main log → off"), "{}", off[0].1);

    pick(&pool, &[(Source::All, Choice::Follow)]).await.unwrap();
    let off = entries(&pool).await;
    assert_eq!(off.len(), 1);
    assert!(off[0].1.contains("**Main log:** <#70> → off"), "{}", off[0].1);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_save_during_another_one_tells_the_channel_it_replaces(pool: PgPool) {
    register(&pool).await;
    pick(&pool, &[(Source::All, Choice::Channel(70))]).await.unwrap();
    entries(&pool).await;

    let mut first = pool.begin().await.unwrap();
    let moved = [(Source::Infractions.into(), Choice::Channel(71))];
    set_channels(&mut first, GUILD, Slot::Zayden, 5, &moved).await.unwrap();
    let second = tokio::spawn({
        let pool = pool.clone();
        async move { pick(&pool, &[(Source::Infractions, Choice::Off)]).await }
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
    first.commit().await.unwrap();
    second.await.unwrap().unwrap();

    let texts = entries(&pool).await;
    assert!(
        texts.iter().any(|(channel, text)| {
            *channel == 71 && text.contains("**Infractions:** <#71> → off")
        }),
        "{texts:?}"
    );
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn saving_the_same_channels_logs_nothing(pool: PgPool) {
    register(&pool).await;
    let picks = [
        (Source::All, Choice::Channel(70)),
        (Source::Honeypot, Choice::Off),
        (Source::Marketplace, Choice::Follow),
    ];
    pick(&pool, &picks).await.unwrap();
    entries(&pool).await;

    pick(&pool, &picks).await.unwrap();

    assert_eq!(entries(&pool).await, []);
    let channels = Channels::load(&pool, GUILD).await.unwrap();
    for (source, choice) in picks {
        assert_eq!(channels.choice(source), choice);
    }
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_test_goes_once_to_every_channel_in_use(pool: PgPool) {
    register(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(test(&mut conn, GUILD, Slot::Zayden, 5).await.unwrap(), 0);

    pick(&pool, &[
        (Source::All, Choice::Channel(70)),
        (Source::Infractions, Choice::Channel(71)),
        (Source::Honeypot, Choice::Off),
    ])
    .await
    .unwrap();
    entries(&pool).await;

    for _ in 0..2 {
        assert_eq!(test(&mut conn, GUILD, Slot::Zayden, 5).await.unwrap(), 2);
    }

    let tests = entries(&pool).await;
    assert_eq!(tests.len(), 2, "{tests:?}");
    assert!(tests[0].1.contains("Settings, Marketplace, Server details, Channels"));
    assert!(!tests[0].1.contains("Honeypot"), "{}", tests[0].1);
    assert!(tests[1].1.contains("Infractions"), "{}", tests[1].1);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_test_names_an_event_only_where_it_differs(pool: PgPool) {
    register(&pool).await;
    pick(&pool, &[
        (Row::from(Source::Automod), Choice::Channel(70)),
        (Event::AutomodDeleted.into(), Choice::Channel(71)),
        (Event::AutomodName.into(), Choice::Channel(70)),
        (Event::AutomodFilter.into(), Choice::Off),
        (Event::MessagesPinned.into(), Choice::Channel(71)),
    ])
    .await
    .unwrap();
    entries(&pool).await;
    let mut conn = pool.acquire().await.unwrap();

    assert_eq!(test(&mut conn, GUILD, Slot::Zayden, 5).await.unwrap(), 2);

    let here = |names| format!("**By:** <@5> (`5`)\n**Logged here:** {names}");
    assert_eq!(entries(&pool).await, [
        (70, here("AutoMod")),
        (71, here("Rule deleted (AutoMod), Pinned or unpinned (Messages)")),
    ]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_moved_event_is_told_with_the_log_it_followed(pool: PgPool) {
    register(&pool).await;
    pick(&pool, &[(Source::Server, Choice::Channel(70))]).await.unwrap();
    entries(&pool).await;

    pick(&pool, &[
        (Row::from(Source::Roles), Choice::Channel(71)),
        (Event::RolesLook.into(), Choice::Off),
        (Event::JoinsLeft.into(), Choice::Channel(72)),
    ])
    .await
    .unwrap();

    let by = |lines| format!("**By:** <@5> (`5`)\n\n{lines}");
    let roles = "**Roles:** same as server changes → <#71>";
    let look = "**Color, icon or display changed (Roles):** same as Roles → off";
    assert_eq!(entries(&pool).await, [
        (70, by([roles, look].join("\n"))),
        (71, by(roles.to_owned())),
        (72, by("**Left (Joins):** same as Joins → <#72>".to_owned())),
    ]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn many_changes_are_told_over_several_entries(pool: PgPool) {
    register(&pool).await;
    let sources = Source::EACH.iter().map(|source| (*source, Choice::Channel(70)));
    pick(&pool, &sources.collect::<Vec<_>>()).await.unwrap();
    entries(&pool).await;

    let off = Event::EACH.iter().map(|event| (*event, Choice::Off));
    pick(&pool, &off.collect::<Vec<_>>()).await.unwrap();

    let told = entries(&pool).await;
    assert!(told.len() > 1, "{}", told.len());
    for event in Event::EACH {
        let source = event.source().label();
        let line = format!("**{event}:** same as {source} → off");
        let times = told.iter().filter(|(channel, text)| {
            *channel == 70 && text.lines().any(|it| it == line)
        });
        assert_eq!(times.count(), 1, "{line}");
    }
}

async fn keep_text(pool: &PgPool) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO logged_messages (message_id, guild_id, expires_at)
         VALUES (1, $1, now() + interval '1 day')",
        GUILD
    )
    .execute(pool)
    .await?;
    Ok(())
}

async fn texts(pool: &PgPool) -> sqlx::Result<i64> {
    sqlx::query_scalar!(r#"SELECT count(*) AS "kept!" FROM logged_messages"#)
        .fetch_one(pool)
        .await
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn texts_go_once_nothing_needs_them(pool: PgPool) {
    register(&pool).await;
    let messages = Row::from(Source::Messages);
    let edited = Row::from(Event::MessagesEdited);
    pick(&pool, &[(messages, Choice::Channel(70))]).await.unwrap();
    keep_text(&pool).await.unwrap();

    let moved = [(messages, Choice::Follow), (edited, Choice::Channel(71))];
    pick(&pool, &moved).await.unwrap();
    assert_eq!(texts(&pool).await.unwrap(), 1, "the edits still need them");

    let pins = Row::from(Event::MessagesPinned);
    pick(&pool, &[(edited, Choice::Follow), (pins, Choice::Channel(71))])
        .await
        .unwrap();
    assert_eq!(texts(&pool).await.unwrap(), 0, "gone at once");
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_changed_setting_is_laid_out_like_every_other_entry(pool: PgPool) {
    register(&pool).await;
    pick(&pool, &[(Source::All, Choice::Channel(70))]).await.unwrap();
    entries(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let by = Editor { user: 5, slot: Slot::Zayden };
    let lines = ["**One:** a → b".to_owned(), "**Two:** c → d".to_owned()];
    let change = Change {
        key: "key",
        title: "Settings changed",
        head: &[("Settings", "Family")],
        lines: &lines,
    };

    let event = Event::SettingsChanged;
    write_change(&mut conn, GUILD, by, event, &[], change).await.unwrap();

    let task = ScheduledTasks::claim_due(&pool, APP, &[LOG_TASK], 1).await.unwrap();
    let written = task[0].payload::<LogPayload>().unwrap().message;
    let entry = Entry::new("Settings changed")
        .member("By", 5)
        .line("Settings", "Family")
        .body(&lines.join("\n"));
    let expected = serde_json::to_value(entry.post().to_message()).unwrap();
    for part in ["title", "description", "color"] {
        assert_eq!(written["embeds"][0][part], expected["embeds"][0][part]);
        assert!(!written["embeds"][0][part].is_null(), "{written}");
    }
    let at = written["embeds"][0]["timestamp"].as_str().unwrap();
    assert!(at.parse::<jiff::Timestamp>().is_ok(), "{at}");
    assert_eq!(written["allowed_mentions"], json!({ "parse": [] }));
}

#[test]
fn an_entry_carries_its_time_and_escapes_what_members_wrote() {
    let entry = Entry::new("Member warned")
        .named("Member", 7, "some_name_")
        .quote("*stop* [here](https://example.com)");

    let post = serde_json::to_value(entry.post().to_message()).unwrap();
    let embed = &post["embeds"][0];
    let text = embed["description"].as_str().unwrap();

    assert!(embed["timestamp"].is_string(), "{embed}");
    assert!(text.contains("some\\_name\\_ <@7> (`7`)"), "{text}");
    assert!(text.contains("\\*stop\\* \\[here\\]"), "{text}");
}

#[test]
fn an_entry_can_be_older_than_its_post() {
    let at = "2026-12-31T10:00:00Z".parse().unwrap();
    let entry = Entry::new("Title").line("Name", "älter").at(at);

    let embed = serde_json::to_value(entry.embed()).unwrap();

    assert_eq!(embed["timestamp"], "2026-12-31T10:00:00Z");
    assert_eq!(entry.size(), "Title**Name:** älter".chars().count());
}

#[test]
fn a_long_entry_fits_in_an_embed() {
    let entry = Entry::new("Report").member("From", 8).quote(&"*".repeat(5000));

    let post = serde_json::to_value(entry.post().to_message()).unwrap();
    let text = post["embeds"][0]["description"].as_str().unwrap();

    assert!(text.chars().count() <= 4096);
    assert!(text.contains("<@8>"));
}
