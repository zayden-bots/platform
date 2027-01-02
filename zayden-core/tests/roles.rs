use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use serenity::all::{
    ApplicationId,
    GuildId,
    Http,
    HttpBuilder,
    Member,
    Permissions,
    RoleId,
    Token,
    UserId,
};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use zayden_app::applications::{AppKind, ApplicationStore, NewApplication, Slot};
use zayden_app::mod_log::{self, Choice, LOG_TASK, LogPayload, choose};
use zayden_app::parents::ensure_guild;
use zayden_app::role_grants::{self, Note, Outcome, RuleRef, Source};
use zayden_app::tasks::ScheduledTasks;
use zayden_core::roles::{Progress, below, ceiling, reconcile, refusal};
use zayden_core::{
    Give,
    Granted,
    Identity,
    RoleError,
    RoleFacts,
    RoleRefusal,
    as_i64,
    check_assignable,
    grant_now,
    strip_now,
};

const APP: i64 = 1001;
const BOT: u64 = 9_000;
const OWNER: u64 = 7_000;
const BOT_ROLE: u64 = 900;
const LOW: u64 = 501;
const MID: u64 = 502;
const HIGH: u64 = 503;
const ADMIN: u64 = 504;
const ABOVE_BOT: u64 = 505;
const ME: Identity = Identity {
    application_id: ApplicationId::new(APP.cast_unsigned()),
    user_id: UserId::new(BOT),
    slot: Slot::Zayden,
    kind: AppKind::Default,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Route {
    Guild,
    Roles,
    Member,
    Add,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Guild,
    Roles,
    Member(u64),
    Add(u64, u64),
    Remove(u64, u64),
}

impl Call {
    fn parse(method: &str, path: &str, guild: GuildId) -> Option<Self> {
        let rest = path.strip_prefix(&format!("/api/v10/guilds/{guild}"))?;
        let parts: Vec<&str> =
            rest.split('/').filter(|part| !part.is_empty()).collect();
        match (method, parts.as_slice()) {
            ("GET", []) => Some(Self::Guild),
            ("GET", ["roles"]) => Some(Self::Roles),
            ("GET", ["members", user]) => Some(Self::Member(user.parse().ok()?)),
            ("PUT", ["members", user, "roles", role]) => {
                Some(Self::Add(user.parse().ok()?, role.parse().ok()?))
            },
            ("DELETE", ["members", user, "roles", role]) => {
                Some(Self::Remove(user.parse().ok()?, role.parse().ok()?))
            },
            _ => None,
        }
    }

    const fn route(self) -> Route {
        match self {
            Self::Guild => Route::Guild,
            Self::Roles => Route::Roles,
            Self::Member(_) => Route::Member,
            Self::Add(..) => Route::Add,
            Self::Remove(..) => Route::Remove,
        }
    }
}

/// Tells the test a request arrived, then waits to be allowed to answer it.
type Hold = (oneshot::Sender<()>, oneshot::Receiver<()>);

#[derive(Default)]
struct State {
    members: HashMap<u64, Vec<u64>>,
    failing: HashMap<Route, u16>,
    calls: Vec<Call>,
    hold_add: Option<Hold>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn role_json(id: u64, position: i16, permissions: Permissions) -> Value {
    json!({
        "id": id.to_string(),
        "name": "role",
        "color": 0,
        "colors": {
            "primary_color": 0,
            "secondary_color": null,
            "tertiary_color": null
        },
        "hoist": false,
        "managed": false,
        "mentionable": false,
        "permissions": permissions.bits().to_string(),
        "position": position,
        "icon": null,
        "unicode_emoji": null
    })
}

fn roles_json(guild: GuildId) -> Value {
    let none = Permissions::empty();
    json!([
        role_json(guild.get(), 0, none),
        role_json(BOT_ROLE, 10, Permissions::MANAGE_ROLES),
        role_json(LOW, 1, none),
        role_json(MID, 3, none),
        role_json(HIGH, 5, none),
        role_json(ADMIN, 1, Permissions::ADMINISTRATOR),
        role_json(ABOVE_BOT, 20, none),
    ])
}

fn member_json(user: u64, roles: &[u64]) -> Value {
    json!({
        "user": { "id": user.to_string(), "username": "member", "avatar": null },
        "roles": roles.iter().map(u64::to_string).collect::<Vec<_>>(),
        "joined_at": "2025-01-01T00:00:00Z",
        "deaf": false,
        "mute": false,
        "flags": 0
    })
}

fn guild_json(guild: GuildId) -> Value {
    json!({
        "id": guild.to_string(),
        "name": "guild",
        "icon": null,
        "splash": null,
        "discovery_splash": null,
        "owner_id": OWNER.to_string(),
        "verification_level": 0,
        "default_message_notifications": 0,
        "explicit_content_filter": 0,
        "roles": [],
        "emojis": [],
        "features": [],
        "mfa_level": 0,
        "system_channel_flags": 0,
        "premium_tier": 0,
        "preferred_locale": "en-US",
        "nsfw_level": 0,
        "stickers": [],
        "premium_progress_bar_enabled": false
    })
}

fn answer(state: &mut State, guild: GuildId, call: Call) -> (u16, Option<Value>) {
    let refused = |status| (status, Some(json!({ "code": 0, "message": "no" })));
    if let Some(&status) = state.failing.get(&call.route()) {
        return refused(status);
    }
    match call {
        Call::Guild => (200, Some(guild_json(guild))),
        Call::Roles => (200, Some(roles_json(guild))),
        Call::Member(user) => state.members.get(&user).map_or_else(
            || refused(404),
            |roles| (200, Some(member_json(user, roles))),
        ),
        Call::Add(user, role) => {
            let Some(roles) = state.members.get_mut(&user) else {
                return refused(404);
            };
            roles.push(role);
            (204, None)
        },
        Call::Remove(user, role) => {
            let Some(roles) = state.members.get_mut(&user) else {
                return refused(404);
            };
            roles.retain(|held| *held != role);
            (204, None)
        },
    }
}

/// The request line and headers; role requests carry no body.
async fn read_head(socket: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut chunk = [0u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = socket.read(&mut chunk).await.ok().filter(|read| *read > 0)?;
        head.extend_from_slice(chunk.get(..read)?);
    }
    String::from_utf8(head).ok()
}

async fn serve(
    mut socket: TcpStream,
    guild: GuildId,
    state: Arc<Mutex<State>>,
) -> Option<()> {
    let head = read_head(&mut socket).await?;
    let mut request = head.split_whitespace();
    let call = Call::parse(request.next()?, request.next()?, guild)?;

    let hold = {
        let mut state = lock(&state);
        state.calls.push(call);
        if call.route() == Route::Add { state.hold_add.take() } else { None }
    };
    if let Some((arrived, proceed)) = hold {
        arrived.send(()).ok()?;
        proceed.await.ok()?;
    }

    let (status, body) = answer(&mut lock(&state), guild, call);
    let body = body.map_or_else(String::new, |body| body.to_string());
    let response = format!(
        "HTTP/1.1 {status} Fake\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(response.as_bytes()).await.ok()?;
    socket.shutdown().await.ok()
}

struct Discord {
    guild: GuildId,
    state: Arc<Mutex<State>>,
    http: Http,
}

impl Discord {
    #[expect(
        clippy::expect_used,
        reason = "a free helper sits outside the #[test] items clippy.toml exempts"
    )]
    async fn start(guild: u64) -> Self {
        let guild = GuildId::new(guild);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = listener.local_addr().expect("the port is known");
        let state = Arc::new(Mutex::new(State::default()));
        lock(&state).members.insert(BOT, vec![BOT_ROLE]);

        let served = Arc::clone(&state);
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(serve(socket, guild, Arc::clone(&served)));
            }
        });

        let token: Token = "MTAw.test.token".parse().expect("a well-formed token");
        let http = HttpBuilder::new(token)
            .proxy(format!("http://{address}"))
            .ratelimiter_disabled(true)
            .build();
        Self { guild, state, http }
    }

    fn member(&self, user: u64, roles: &[u64]) {
        lock(&self.state).members.insert(user, roles.to_vec());
    }

    fn roles_of(&self, user: u64) -> Vec<u64> {
        lock(&self.state).members.get(&user).cloned().unwrap_or_default()
    }

    fn fail(&self, route: Route, status: u16) {
        lock(&self.state).failing.insert(route, status);
    }

    fn heal(&self) {
        lock(&self.state).failing.clear();
    }

    /// The requests since the last call.
    fn calls(&self) -> Vec<Call> {
        std::mem::take(&mut lock(&self.state).calls)
    }

    /// The role changes asked for since the last call.
    fn changes(&self) -> Vec<Call> {
        self.calls()
            .into_iter()
            .filter(|call| matches!(call.route(), Route::Add | Route::Remove))
            .collect()
    }

    fn hold_next_add(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (arrived, on_arrival) = oneshot::channel();
        let (proceed, on_proceed) = oneshot::channel();
        lock(&self.state).hold_add = Some((arrived, on_proceed));
        (on_arrival, proceed)
    }

    const fn rule<'a>(&self, source: Source, rule: &'a str) -> RuleRef<'a> {
        RuleRef { guild: as_i64(self.guild.get()), slot: Slot::Zayden, source, rule }
    }

    #[expect(
        clippy::expect_used,
        reason = "a free helper sits outside the #[test] items clippy.toml exempts"
    )]
    async fn run(&self, pool: &PgPool) -> Progress {
        reconcile(&self.http, pool, ME, self.guild).await.expect("the run works")
    }
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn setup(pool: &PgPool, guild: u64) -> Discord {
    ensure_guild(pool, as_i64(guild)).await.expect("the guild is stored");
    let app = NewApplication {
        application_id: APP,
        slot: Slot::Zayden,
        bot_user_id: as_i64(BOT),
        name: Slot::Zayden.name(),
        avatar: None,
    };
    ApplicationStore::register_default(pool, &app)
        .await
        .expect("the application registers");
    Discord::start(guild).await
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn grant(pool: &PgPool, rule: RuleRef<'_>, role: u64, users: &[u64]) {
    let users: Vec<i64> = users.iter().map(|user| as_i64(*user)).collect();
    let mut conn = pool.acquire().await.expect("a connection");
    role_grants::add(&mut conn, rule, as_i64(role), &users)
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

/// A role the bot gave earlier: granted, placed and on the member.
#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn placed(
    discord: &Discord,
    pool: &PgPool,
    rule: RuleRef<'_>,
    role: u64,
    user: u64,
) {
    grant(pool, rule, role, &[user]).await;
    let claim = role_grants::claim_add(
        pool,
        rule.guild,
        rule.slot,
        as_i64(user),
        as_i64(role),
    )
    .await
    .expect("the claim runs")
    .expect("the role is free to claim");
    role_grants::settle(pool, &claim, Outcome::Placed, None)
        .await
        .expect("the claim settles");
    discord.member(user, &[role]);
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn state(pool: &PgPool, user: u64, role: u64) -> Option<String> {
    sqlx::query_scalar!(
        "SELECT state FROM role_placements WHERE user_id = $1 AND role_id = $2",
        as_i64(user),
        as_i64(role)
    )
    .fetch_optional(pool)
    .await
    .expect("the placement lookup runs")
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn grants(pool: &PgPool, user: u64) -> i64 {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "count!" FROM role_grants WHERE user_id = $1"#,
        as_i64(user)
    )
    .fetch_one(pool)
    .await
    .expect("the grant lookup runs")
}

const fn facts(id: u64, position: i16) -> RoleFacts {
    RoleFacts { id, position, managed: false, permissions: 0 }
}

#[test]
fn refusal_table() {
    const GUILD: u64 = 1;
    let safe = facts(2, 5);
    let managed = RoleFacts { managed: true, ..safe };
    let with = |permissions: Permissions| RoleFacts {
        permissions: permissions.bits(),
        ..safe
    };
    let unsafe_role = Some(RoleRefusal::Unsafe);
    let above_bot = Some(RoleRefusal::AboveBot);
    let above_member = Some(RoleRefusal::AboveMember);

    for (role, bot, invoker, expected) in [
        (safe, 10, Some(8), None),
        (safe, 10, None, None),
        (with(Permissions::SEND_MESSAGES), 10, None, None),
        (facts(GUILD, 5), 10, None, unsafe_role),
        (managed, 10, None, unsafe_role),
        (with(Permissions::ADMINISTRATOR), 10, None, unsafe_role),
        (with(Permissions::MANAGE_ROLES), 10, None, unsafe_role),
        (with(Permissions::KICK_MEMBERS), 10, None, unsafe_role),
        (with(Permissions::MENTION_EVERYONE), 10, None, unsafe_role),
        (safe, 5, None, above_bot),
        (safe, 4, None, above_bot),
        (safe, 10, Some(5), above_member),
        (safe, 10, Some(4), above_member),
        (managed, 4, Some(4), unsafe_role),
        (safe, 4, Some(4), above_bot),
    ] {
        assert_eq!(
            refusal(GUILD, &role, bot, invoker),
            expected,
            "{role:?} bot {bot} invoker {invoker:?}"
        );
    }
}

#[test]
fn ceiling_is_the_highest_held_role() {
    let roles = [facts(1, 2), facts(2, 7), facts(3, 9)];

    assert_eq!(ceiling(&[1, 2], &roles), 7);
    assert_eq!(ceiling(&[], &roles), 0);
    assert_eq!(ceiling(&[99], &roles), 0);
    assert_eq!(ceiling(&[99, 1], &roles), 2);
}

#[test]
fn below_is_strict() {
    assert!(below(1, 2));
    assert!(!below(2, 2));
    assert!(!below(3, 2));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn reconcile_gives_and_takes_roles(pool: PgPool) {
    let discord = setup(&pool, 101).await;
    discord.member(1, &[]);
    grant(&pool, discord.rule(Source::Milestone, "add"), LOW, &[1]).await;
    let ended = discord.rule(Source::Podium, "remove");
    placed(&discord, &pool, ended, MID, 2).await;
    release(&pool, ended).await;

    assert_eq!(discord.run(&pool).await, Progress::Done);

    assert_eq!(discord.changes(), [Call::Remove(2, MID), Call::Add(1, LOW)]);
    assert_eq!(discord.roles_of(1), [LOW]);
    assert_eq!(discord.roles_of(2), Vec::<u64>::new());
    assert_eq!(state(&pool, 1, LOW).await.as_deref(), Some("placed"));
    assert_eq!(state(&pool, 2, MID).await, None);

    assert_eq!(discord.run(&pool).await, Progress::Done);
    assert_eq!(discord.calls(), []);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_role_the_member_had_is_never_removed(pool: PgPool) {
    let discord = setup(&pool, 102).await;
    discord.member(1, &[LOW]);
    let rule = discord.rule(Source::Milestone, "1");
    grant(&pool, rule, LOW, &[1]).await;

    assert_eq!(discord.run(&pool).await, Progress::Done);
    assert_eq!(state(&pool, 1, LOW).await.as_deref(), Some("found"));
    assert_eq!(discord.changes(), []);

    release(&pool, rule).await;
    assert_eq!(discord.run(&pool).await, Progress::Done);
    assert_eq!(discord.changes(), []);
    assert_eq!(state(&pool, 1, LOW).await, None);
    assert_eq!(discord.roles_of(1), [LOW]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn refused_roles_are_recorded(pool: PgPool) {
    let discord = setup(&pool, 103).await;

    discord.member(1, &[]);
    grant(&pool, discord.rule(Source::Milestone, "1"), ABOVE_BOT, &[1]).await;
    assert_eq!(discord.run(&pool).await, Progress::Done);
    assert_eq!(discord.changes(), []);
    assert_eq!(state(&pool, 1, ABOVE_BOT).await.as_deref(), Some("add_refused"));

    discord.member(2, &[]);
    grant(&pool, discord.rule(Source::Milestone, "2"), LOW, &[2]).await;
    discord.fail(Route::Add, 403);
    assert_eq!(discord.run(&pool).await, Progress::Done);
    assert_eq!(discord.changes(), [Call::Add(2, LOW)]);
    assert_eq!(state(&pool, 2, LOW).await.as_deref(), Some("add_refused"));
    discord.heal();

    let third = discord.rule(Source::Podium, "3");
    placed(&discord, &pool, third, LOW, 3).await;
    release(&pool, third).await;
    discord.fail(Route::Remove, 403);
    assert_eq!(discord.run(&pool).await, Progress::Done);
    assert_eq!(discord.changes(), [Call::Remove(3, LOW)]);
    assert_eq!(state(&pool, 3, LOW).await.as_deref(), Some("remove_refused"));

    let fourth = discord.rule(Source::Podium, "4");
    placed(&discord, &pool, fourth, LOW, 4).await;
    release(&pool, fourth).await;
    discord.fail(Route::Remove, 404);
    assert_eq!(discord.run(&pool).await, Progress::Done);
    assert_eq!(discord.changes(), [Call::Remove(4, LOW)]);
    assert_eq!(state(&pool, 4, LOW).await, None);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_transient_failure_is_retried_later(pool: PgPool) {
    let discord = setup(&pool, 104).await;
    discord.member(1, &[]);
    grant(&pool, discord.rule(Source::Milestone, "1"), LOW, &[1]).await;
    discord.fail(Route::Add, 500);

    assert_eq!(discord.run(&pool).await, Progress::Waiting);
    assert_eq!(discord.changes(), [Call::Add(1, LOW)]);
    assert_eq!(state(&pool, 1, LOW).await.as_deref(), Some("adding"));

    assert_eq!(discord.run(&pool).await, Progress::Waiting);
    assert_eq!(discord.calls(), []);

    discord.heal();
    sqlx::query!(
        "UPDATE role_placements SET changed_at = changed_at - interval '10 minutes'"
    )
    .execute(&pool)
    .await
    .unwrap();

    assert_eq!(discord.run(&pool).await, Progress::Done);
    assert_eq!(discord.changes(), [Call::Add(1, LOW)]);
    assert_eq!(state(&pool, 1, LOW).await.as_deref(), Some("placed"));
    assert_eq!(discord.roles_of(1), [LOW]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_resumed_add_still_refuses_an_unsafe_role(pool: PgPool) {
    let discord = setup(&pool, 111).await;
    discord.member(1, &[]);
    let rule = discord.rule(Source::Milestone, "1");
    grant(&pool, rule, ADMIN, &[1]).await;
    let _cut_off =
        role_grants::claim_add(&pool, rule.guild, rule.slot, 1, as_i64(ADMIN))
            .await
            .unwrap();
    sqlx::query!(
        "UPDATE role_placements SET changed_at = changed_at - interval '10 minutes'"
    )
    .execute(&pool)
    .await
    .unwrap();

    discord.run(&pool).await;

    assert!(
        !discord.changes().contains(&Call::Add(1, ADMIN)),
        "an unsafe role must not be given"
    );
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn more_than_one_run_worth_of_changes(pool: PgPool) {
    let discord = setup(&pool, 105).await;
    let users: Vec<u64> = (1..=12).collect();
    for user in &users {
        discord.member(*user, &[]);
    }
    grant(&pool, discord.rule(Source::Milestone, "1"), LOW, &users).await;

    assert_eq!(discord.run(&pool).await, Progress::More);
    assert_eq!(discord.changes().len(), 10);

    assert_eq!(discord.run(&pool).await, Progress::Done);
    assert_eq!(discord.changes(), [Call::Add(11, LOW), Call::Add(12, LOW)]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_grant_withdrawn_during_its_add_ends_without_the_role(pool: PgPool) {
    let discord = setup(&pool, 106).await;
    discord.member(1, &[]);
    let rule = discord.rule(Source::Milestone, "1");
    grant(&pool, rule, LOW, &[1]).await;
    let (arrived, proceed) = discord.hold_next_add();

    let (progress, ()) = tokio::join!(discord.run(&pool), async {
        arrived.await.unwrap();
        release(&pool, rule).await;
        proceed.send(()).unwrap();
    });

    assert_eq!(progress, Progress::More);
    assert_eq!(discord.roles_of(1), [LOW]);
    assert_eq!(discord.run(&pool).await, Progress::Done);
    assert_eq!(discord.changes(), [Call::Add(1, LOW), Call::Remove(1, LOW)]);
    assert_eq!(discord.roles_of(1), Vec::<u64>::new());
    assert_eq!(state(&pool, 1, LOW).await, None);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn no_access_to_the_guild_changes_nothing(pool: PgPool) {
    let discord = setup(&pool, 107).await;
    let ended = discord.rule(Source::Podium, "1");
    placed(&discord, &pool, ended, LOW, 1).await;
    release(&pool, ended).await;
    discord.member(2, &[]);
    grant(&pool, discord.rule(Source::Milestone, "2"), LOW, &[2]).await;
    discord.fail(Route::Roles, 403);

    assert_eq!(discord.run(&pool).await, Progress::Done);

    assert_eq!(discord.calls(), [Call::Roles]);
    assert_eq!(state(&pool, 1, LOW).await.as_deref(), Some("placed"));
    assert_eq!(state(&pool, 2, LOW).await, None);
    assert_eq!(grants(&pool, 2).await, 1);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn grant_now_places_or_leaves_nothing(pool: PgPool) {
    let discord = setup(&pool, 108).await;
    for user in [1, 3, 4, 5] {
        discord.member(user, &[]);
    }
    discord.member(2, &[LOW]);
    let rule = discord.rule(Source::Verify, "verify");
    let give = async |user, role| {
        grant_now(&discord.http, &pool, ME, rule, Give {
            user: UserId::new(user),
            role: RoleId::new(role),
            held: None,
            reason: None,
        })
        .await
    };

    assert_eq!(give(1, LOW).await.unwrap(), Granted::Placed);
    assert_eq!(discord.changes(), [Call::Add(1, LOW)]);
    assert_eq!(discord.roles_of(1), [LOW]);
    assert_eq!(state(&pool, 1, LOW).await.as_deref(), Some("placed"));
    assert_eq!(grants(&pool, 1).await, 1);

    assert_eq!(give(2, LOW).await.unwrap(), Granted::AlreadyHeld);
    assert_eq!(discord.changes(), []);
    assert_eq!(state(&pool, 2, LOW).await.as_deref(), Some("found"));
    assert_eq!(grants(&pool, 2).await, 1);

    let unsafe_role = give(3, ADMIN).await;
    assert!(matches!(unsafe_role, Err(RoleError::Refused(RoleRefusal::Unsafe))));
    assert_eq!(discord.changes(), []);
    assert_eq!(state(&pool, 3, ADMIN).await, None);
    assert_eq!(grants(&pool, 3).await, 0);

    discord.fail(Route::Add, 403);
    let forbidden = give(4, LOW).await;
    assert!(matches!(
        forbidden,
        Err(RoleError::Refused(RoleRefusal::BotNeedsManageRoles))
    ));
    assert_eq!(discord.changes(), [Call::Add(4, LOW)]);
    assert_eq!(state(&pool, 4, LOW).await, None);
    assert_eq!(grants(&pool, 4).await, 0);

    discord.fail(Route::Add, 500);
    let failed = give(5, LOW).await;
    assert!(matches!(failed, Err(RoleError::Discord(_))), "{failed:?}");
    assert_eq!(discord.changes(), [Call::Add(5, LOW)]);
    assert_eq!(state(&pool, 5, LOW).await.as_deref(), Some("adding"));
    assert_eq!(grants(&pool, 5).await, 0);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn strip_now_removes_roles_without_a_record(pool: PgPool) {
    let discord = setup(&pool, 109).await;
    for user in [1, 2, 3] {
        discord.member(user, &[LOW]);
    }
    let rule = discord.rule(Source::Verify, "verify");
    let strip = async |user| {
        strip_now(&discord.http, &pool, rule, UserId::new(user), RoleId::new(LOW))
            .await
            .unwrap()
    };

    assert!(strip(1).await);
    assert_eq!(discord.changes(), [Call::Remove(1, LOW)]);
    assert_eq!(discord.roles_of(1), Vec::<u64>::new());
    assert_eq!(state(&pool, 1, LOW).await, None);

    grant(&pool, rule, LOW, &[2]).await;
    grant(&pool, discord.rule(Source::Milestone, "keeps"), LOW, &[2]).await;
    assert!(!strip(2).await);
    assert_eq!(discord.changes(), []);
    assert_eq!(discord.roles_of(2), [LOW]);
    assert_eq!(grants(&pool, 2).await, 1);

    grant(&pool, rule, LOW, &[3]).await;
    role_grants::note(&pool, rule.guild, rule.slot, 3, as_i64(LOW), Note::Found)
        .await
        .unwrap();
    assert!(!strip(3).await);
    assert_eq!(discord.changes(), []);
    assert_eq!(discord.roles_of(3), [LOW]);
    assert_eq!(state(&pool, 3, LOW).await, None);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn check_assignable_checks_the_invoker(pool: PgPool) {
    let discord = setup(&pool, 110).await;
    let invoker = |user, permissions| {
        let mut member: Member =
            serde_json::from_value(member_json(user, &[MID])).unwrap();
        member.permissions = Some(permissions);
        member
    };
    let check = async |member: &Member, role| {
        check_assignable(
            &discord.http,
            discord.guild,
            ME.user_id,
            member,
            RoleId::new(role),
        )
        .await
    };

    let without = check(&invoker(1, Permissions::empty()), LOW).await;
    assert!(matches!(
        without,
        Err(RoleError::Refused(RoleRefusal::NeedManageRoles))
    ));
    assert_eq!(discord.calls(), []);

    let manager = invoker(2, Permissions::MANAGE_ROLES);
    check(&manager, LOW).await.unwrap();
    for role in [MID, HIGH] {
        let refused = check(&manager, role).await;
        assert!(
            matches!(refused, Err(RoleError::Refused(RoleRefusal::AboveMember))),
            "{role}: {refused:?}"
        );
    }

    let owner = invoker(OWNER, Permissions::MANAGE_ROLES);
    check(&owner, HIGH).await.unwrap();
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn log_roles(pool: &PgPool, discord: &Discord, choice: Choice) {
    let mut conn = pool.acquire().await.expect("a connection");
    let guild = as_i64(discord.guild.get());
    choose(&mut conn, guild, mod_log::Source::RoleGrants, choice)
        .await
        .expect("the channel is stored");
}

/// The title and the text of every entry that waits, in the order of the changes.
#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn logged(pool: &PgPool) -> Vec<(String, String)> {
    let mut tasks = ScheduledTasks::claim_due(pool, APP, &[LOG_TASK], 20)
        .await
        .expect("the claim runs");
    tasks.sort_by_key(|task| task.id);
    tasks
        .iter()
        .filter_map(|task| task.payload::<LogPayload>().ok())
        .filter_map(|entry| {
            let embed = entry.message.pointer("/embeds/0")?;
            let part = |name| Some(embed.get(name)?.as_str()?.to_owned());
            Some((part("title")?, part("description")?))
        })
        .collect()
}

fn told(title: &str, user: u64, role: u64, why: &str) -> (String, String) {
    let text = format!(
        "**Member:** <@{user}> (`{user}`)\n**Role:** <@&{role}> (`{role}`)\n**Why:** {why}"
    );
    (title.to_owned(), text)
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_run_logs_the_roles_it_changed_and_no_others(pool: PgPool) {
    let discord = setup(&pool, 120).await;
    log_roles(&pool, &discord, Choice::Channel(70)).await;
    let ended = discord.rule(Source::Podium, "1");
    placed(&discord, &pool, ended, LOW, 1).await;
    // Member 2 left the server with the role.
    placed(&discord, &pool, ended, LOW, 2).await;
    lock(&discord.state).members.remove(&2);
    release(&pool, ended).await;
    discord.member(3, &[]);
    discord.member(4, &[MID]);
    grant(&pool, discord.rule(Source::Milestone, "2"), MID, &[3, 4, 5]).await;

    discord.run(&pool).await;

    assert_eq!(logged(&pool).await, [
        told("Role taken away", 1, LOW, "Role rule no longer applies"),
        told("Role given", 3, MID, "Milestone reached"),
    ]);
    discord.run(&pool).await;
    assert_eq!(logged(&pool).await, []);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_change_settled_by_someone_else_is_not_logged(pool: PgPool) {
    let discord = setup(&pool, 121).await;
    log_roles(&pool, &discord, Choice::Channel(70)).await;
    let rule = discord.rule(Source::Podium, "1");
    grant(&pool, rule, LOW, &[1]).await;
    let (guild, role) = (rule.guild, as_i64(LOW));
    let claim = role_grants::claim_add(&pool, guild, rule.slot, 1, role)
        .await
        .unwrap()
        .unwrap();
    let settle = async || {
        let entry = json!({ "embeds": [{ "title": "t", "description": "d" }] });
        let entry = Some((mod_log::Event::RoleGrantsGiven, entry));
        role_grants::settle(&pool, &claim, Outcome::Placed, entry).await.unwrap();
        logged(&pool).await.len()
    };

    assert_eq!(settle().await, 1);
    assert_eq!(settle().await, 0);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_refused_role_is_logged_once(pool: PgPool) {
    let discord = setup(&pool, 122).await;
    let rule = discord.rule(Source::Reaction, "1");
    let give = async |user, role| {
        grant_now(&discord.http, &pool, ME, rule, Give {
            user: UserId::new(user),
            role: RoleId::new(role),
            held: Some(&[]),
            reason: None,
        })
        .await
    };

    // While the log is off nothing counts as logged.
    assert!(give(1, ABOVE_BOT).await.is_err());
    log_roles(&pool, &discord, Choice::Channel(70)).await;
    for user in [1, 1, 2] {
        assert!(give(user, ABOVE_BOT).await.is_err());
        lock(&discord.state).calls.clear();
    }
    grant(&pool, discord.rule(Source::Milestone, "2"), ABOVE_BOT, &[3]).await;
    discord.run(&pool).await;

    let entries = logged(&pool).await;
    let [(title, text)] = entries.as_slice() else {
        panic!("{entries:?}");
    };
    assert_eq!(title, "Role not given");
    assert!(text.starts_with(&told("", 1, ABOVE_BOT, "Reaction role").1), "{text}");
    assert!(
        text.contains("**Problem:** That role isn't below my highest role."),
        "{text}"
    );
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn only_a_lasting_refusal_from_discord_is_logged(pool: PgPool) {
    let discord = setup(&pool, 123).await;
    log_roles(&pool, &discord, Choice::Channel(70)).await;
    let rule = discord.rule(Source::Verify, "verify");
    discord.member(1, &[LOW]);
    let (user, role) = (UserId::new(1), RoleId::new(LOW));
    let strip = async || strip_now(&discord.http, &pool, rule, user, role).await;

    discord.fail(Route::Remove, 500);
    assert!(strip().await.is_err());
    assert_eq!(logged(&pool).await, []);
    sqlx::query!("DELETE FROM role_placements").execute(&pool).await.unwrap();

    discord.fail(Route::Remove, 404);
    assert!(!strip().await.unwrap());
    assert_eq!(logged(&pool).await, []);

    discord.fail(Route::Remove, 403);
    assert!(strip().await.is_err());
    let entries = logged(&pool).await;
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].0, "Role not taken away");
    assert!(
        entries[0].1.contains("I need the Manage Roles permission"),
        "{}",
        entries[0].1
    );

    discord.heal();
    assert!(strip().await.unwrap());
    let taken = told("Role taken away", 1, LOW, "Verified user");
    assert_eq!(logged(&pool).await, [taken]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_role_the_member_did_not_have_is_not_logged_as_taken(pool: PgPool) {
    let discord = setup(&pool, 124).await;
    log_roles(&pool, &discord, Choice::Channel(70)).await;
    let rule = discord.rule(Source::Reaction, "1");
    let (user, role) = (UserId::new(1), RoleId::new(LOW));

    discord.member(1, &[MID]);
    assert!(strip_now(&discord.http, &pool, rule, user, role).await.unwrap());
    assert_eq!(discord.changes(), [Call::Remove(1, LOW)]);
    assert_eq!(state(&pool, 1, LOW).await, None);

    let ended = discord.rule(Source::Podium, "1");
    placed(&discord, &pool, ended, LOW, 2).await;
    discord.member(2, &[]);
    release(&pool, ended).await;
    discord.calls();
    discord.run(&pool).await;
    assert_eq!(discord.changes(), [Call::Remove(2, LOW)]);
    assert_eq!(state(&pool, 2, LOW).await, None);

    assert_eq!(logged(&pool).await, []);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_removal_that_was_cut_off_is_logged_when_it_resumes(pool: PgPool) {
    let discord = setup(&pool, 125).await;
    log_roles(&pool, &discord, Choice::Channel(70)).await;
    let ended = discord.rule(Source::Podium, "1");
    placed(&discord, &pool, ended, LOW, 1).await;
    release(&pool, ended).await;
    let _cut_off =
        role_grants::claim_remove(&pool, ended.guild, ended.slot, 1, as_i64(LOW))
            .await
            .unwrap();
    // Discord took the role, but the bot stopped before it could write that down.
    discord.member(1, &[]);
    sqlx::query!(
        "UPDATE role_placements SET changed_at = changed_at - interval '10 minutes'"
    )
    .execute(&pool)
    .await
    .unwrap();

    discord.run(&pool).await;

    assert_eq!(state(&pool, 1, LOW).await, None);
    let taken = told("Role taken away", 1, LOW, "Role rule no longer applies");
    assert_eq!(logged(&pool).await, [taken]);
}
