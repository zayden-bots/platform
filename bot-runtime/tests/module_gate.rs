use std::path::PathBuf;
use std::sync::Arc;

use bot_runtime::may_see;
use secrecy::SecretString;
use serenity::all::GuildId;
use sqlx::PgPool;
use zayden_app::applications::Slot;
use zayden_app::config::BotConfig;
use zayden_app::state::AppState;
use zayden_core::{Capabilities, EventKind, Gate, Scope};

const GUILD: u64 = 1_234_567_890;

const GATED: [EventKind; 6] = [
    EventKind::Message,
    EventKind::MessageUpdate,
    EventKind::ReactionAdd,
    EventKind::ReactionRemove,
    EventKind::TypingStart,
    EventKind::PresenceUpdate,
];

const UNGATED: [EventKind; 10] = [
    EventKind::GuildCreate,
    EventKind::GuildMemberAddition,
    EventKind::GuildMemberRemoval,
    EventKind::MessageDelete,
    EventKind::Ready,
    EventKind::VoiceStateUpdate,
    EventKind::ThreadCreate,
    EventKind::ThreadDelete,
    EventKind::ChannelDelete,
    EventKind::AuditLogEntry,
];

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

async fn arcade_off(pool: PgPool, guild: Option<u64>) -> Option<Gate> {
    let app = Arc::new(AppState::new(pool, &config()));
    app.modules
        .set(GUILD.cast_signed(), Slot::Zayden, "arcade", false)
        .await
        .ok()?;

    Capabilities::empty(app)
        .gate(Scope::new(guild.map(GuildId::new), Slot::Zayden))
        .await
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_switched_off_module_misses_only_gated_kinds(pool: PgPool) {
    let gate = arcade_off(pool, Some(GUILD)).await.unwrap();

    for kind in GATED {
        assert!(!may_see("arcade", kind, Some(&gate)), "{kind:?}");
        assert!(may_see("levels", kind, Some(&gate)), "{kind:?}");
    }
    for kind in UNGATED {
        assert!(may_see("arcade", kind, Some(&gate)), "{kind:?}");
    }
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn an_event_without_a_guild_is_not_gated(pool: PgPool) {
    let gate = arcade_off(pool, None).await.unwrap();

    for kind in GATED {
        assert!(may_see("arcade", kind, Some(&gate)), "{kind:?}");
    }
}

#[test]
fn unreadable_switches_hide_gated_kinds_from_everyone() {
    for kind in GATED {
        assert!(!may_see("levels", kind, None), "{kind:?}");
    }
    for kind in UNGATED {
        assert!(may_see("levels", kind, None), "{kind:?}");
    }
}
