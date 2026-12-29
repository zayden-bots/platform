use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::json;
use serenity::all::{CreateAllowedMentions, Http, HttpBuilder, RoleId, Token};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use zayden_app::applications::{ApplicationStore, NewApplication, Slot};
use zayden_app::mod_log::{LOG_TASK, LogPayload, Source};
use zayden_app::parents::ensure_guild;
use zayden_app::tasks::{ScheduledTasks, Task};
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
async fn queued_entry(pool: &PgPool) -> Task {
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
    let source = Source::Marketplace;
    mod_log::write(&mut conn, GUILD, Slot::Zayden, source, "1", post)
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
    let (source, role) = (Source::MarketplaceReports, RoleId::new(5));

    mod_log::write_to(&mut conn, GUILD, Slot::Zayden, source, "2", post, role)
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
