use std::path::PathBuf;
use std::sync::Arc;

use secrecy::SecretString;
use serenity::all::GuildId;
use sqlx::PgPool;
use zayden_app::applications::Slot;
use zayden_app::config::BotConfig;
use zayden_app::state::AppState;
use zayden_core::{Capabilities, CapabilityBuilder, Scope};

const GUILD: u64 = 1_234_567_890;

trait Wallet: Send + Sync {
    fn name(&self) -> &'static str;
}

struct Coins;

impl Wallet for Coins {
    fn name(&self) -> &'static str {
        "coins"
    }
}

struct Gems;

impl Wallet for Gems {
    fn name(&self) -> &'static str {
        "gems"
    }
}

trait Unoffered: Send + Sync {}

fn config() -> BotConfig {
    BotConfig {
        discord_token: SecretString::from("test-bot-token"),
        bungie_api_key: None,
        ai_provider_key: None,
        google_api_key: None,
        discord_client_secret: None,
        spotify: None,
        ai_api_endpoint: String::new(),
        ai_model: String::new(),
        ai_model_structured: String::new(),
        ai_model_pro: String::new(),
        bot_owner: 0,
        zayden_guild: 0,
        llamad2_guild: 0,
        zayden_id: 0,
        maria_id: None,
        auto_leave: false,
        error_log_webhook: None,
        normal_log_webhook: None,
        cf_proxy_url: None,
        deadlock_api_key: None,
        youtube_cookies: None,
        palworld_paldex_url: None,
        palworld_palcalc_url: None,
        palworld_save_dir: None,
        palworld_uploads_dir: PathBuf::new(),
        pelican: None,
        jellyfin: None,
        hosting: None,
        redirect_uri: String::new(),
        dashboard_url: String::new(),
        bind_addr: String::new(),
        invite_url: None,
        upgrade_url: None,
        kofi_verification_token: None,
        patreon: None,
        youtube: None,
        discord_sku_pro: None,
        discord_sku_ultra: None,
        radio_stations: Arc::from(Vec::new()),
    }
}

fn app(pool: &PgPool) -> Arc<AppState> {
    Arc::new(AppState::new(pool.clone(), &config()))
}

fn wallets(app: &Arc<AppState>) -> Capabilities {
    let mut builder = CapabilityBuilder::new();
    builder.offer::<dyn Wallet>("gambling", Arc::new(Coins));
    builder.offer::<dyn Wallet>("arcade", Arc::new(Gems));
    builder.build(Arc::clone(app))
}

const fn guild(slot: Slot) -> Scope {
    Scope::new(Some(GuildId::new(GUILD)), slot)
}

fn names(
    found: &[(&'static str, Arc<dyn Wallet>)],
) -> Vec<(&'static str, &'static str)> {
    found.iter().map(|(module, wallet)| (*module, wallet.name())).collect()
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn get_returns_the_first_provider(pool: PgPool) {
    let caps = wallets(&app(&pool));

    let wallet = caps.get::<dyn Wallet>(guild(Slot::Zayden)).await;

    assert_eq!(wallet.map(|w| w.name()), Some("coins"));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn get_is_none_when_nothing_is_offered(pool: PgPool) {
    let app = app(&pool);
    let caps = wallets(&app);

    assert!(caps.get::<dyn Unoffered>(guild(Slot::Zayden)).await.is_none());
    assert!(
        Capabilities::empty(app)
            .get::<dyn Wallet>(guild(Slot::Zayden))
            .await
            .is_none()
    );
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn get_is_none_when_every_provider_is_disabled(pool: PgPool) {
    let app = app(&pool);
    let caps = wallets(&app);
    let guild_id = GUILD.cast_signed();
    app.modules.set(guild_id, Slot::Zayden, "gambling", false).await.unwrap();
    app.modules.set(guild_id, Slot::Zayden, "arcade", false).await.unwrap();

    assert!(caps.get::<dyn Wallet>(guild(Slot::Zayden)).await.is_none());
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn get_skips_a_disabled_provider(pool: PgPool) {
    let app = app(&pool);
    let caps = wallets(&app);
    app.modules
        .set(GUILD.cast_signed(), Slot::Zayden, "gambling", false)
        .await
        .unwrap();

    let wallet = caps.get::<dyn Wallet>(guild(Slot::Zayden)).await;

    assert_eq!(wallet.map(|w| w.name()), Some("gems"));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn another_slots_state_does_not_leak(pool: PgPool) {
    let app = app(&pool);
    let caps = wallets(&app);
    app.modules
        .set(GUILD.cast_signed(), Slot::Maria, "gambling", false)
        .await
        .unwrap();

    let zayden = caps.get::<dyn Wallet>(guild(Slot::Zayden)).await;
    let maria = caps.get::<dyn Wallet>(guild(Slot::Maria)).await;

    assert_eq!(zayden.map(|w| w.name()), Some("coins"));
    assert_eq!(maria.map(|w| w.name()), Some("gems"));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn no_guild_ignores_module_states(pool: PgPool) {
    let app = app(&pool);
    let caps = wallets(&app);
    let guild_id = GUILD.cast_signed();
    app.modules.set(guild_id, Slot::Zayden, "gambling", false).await.unwrap();
    app.modules.set(guild_id, Slot::Zayden, "arcade", false).await.unwrap();

    let all = caps.all::<dyn Wallet>(Scope::new(None, Slot::Zayden)).await;

    assert_eq!(names(&all), [("gambling", "coins"), ("arcade", "gems")]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn all_keeps_registration_order_and_filters(pool: PgPool) {
    let app = app(&pool);
    let caps = wallets(&app);

    let all = caps.all::<dyn Wallet>(guild(Slot::Zayden)).await;
    assert_eq!(names(&all), [("gambling", "coins"), ("arcade", "gems")]);

    app.modules
        .set(GUILD.cast_signed(), Slot::Zayden, "gambling", false)
        .await
        .unwrap();

    let all = caps.all::<dyn Wallet>(guild(Slot::Zayden)).await;
    assert_eq!(names(&all), [("arcade", "gems")]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_state_read_error_provides_nothing(pool: PgPool) {
    let caps = wallets(&app(&pool));
    pool.close().await;

    assert!(caps.get::<dyn Wallet>(guild(Slot::Zayden)).await.is_none());
    assert!(caps.all::<dyn Wallet>(guild(Slot::Zayden)).await.is_empty());
    assert_eq!(
        caps.all::<dyn Wallet>(Scope::new(None, Slot::Zayden)).await.len(),
        2
    );
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn offered_ignores_disabled_modules(pool: PgPool) {
    let app = app(&pool);
    let caps = wallets(&app);
    app.modules
        .set(GUILD.cast_signed(), Slot::Zayden, "gambling", false)
        .await
        .unwrap();

    assert_eq!(names(&caps.offered::<dyn Wallet>()), [
        ("gambling", "coins"),
        ("arcade", "gems")
    ]);
    assert!(caps.offered::<dyn Unoffered>().is_empty());
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn gate_blocks_only_modules_switched_off(pool: PgPool) {
    let app = app(&pool);
    let caps = Capabilities::empty(Arc::clone(&app));
    let guild_id = GUILD.cast_signed();
    app.modules.set(guild_id, Slot::Zayden, "gambling", false).await.unwrap();
    app.modules.set(guild_id, Slot::Zayden, "arcade", true).await.unwrap();

    let gate = caps.gate(guild(Slot::Zayden)).await.unwrap();

    assert!(!gate.allows("gambling"));
    assert!(gate.allows("arcade"));
    assert!(gate.allows("levels"));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn gate_without_a_guild_allows_all(pool: PgPool) {
    let app = app(&pool);
    let caps = Capabilities::empty(Arc::clone(&app));
    app.modules
        .set(GUILD.cast_signed(), Slot::Zayden, "gambling", false)
        .await
        .unwrap();
    pool.close().await;

    let gate = caps.gate(Scope::new(None, Slot::Zayden)).await.unwrap();

    assert!(gate.allows("gambling"));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn gate_is_none_when_the_switches_cannot_be_read(pool: PgPool) {
    let caps = Capabilities::empty(app(&pool));
    pool.close().await;

    assert!(caps.gate(guild(Slot::Zayden)).await.is_none());
}
