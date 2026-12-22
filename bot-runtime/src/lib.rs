#![recursion_limit = "256"]

use std::fs::File;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use secrecy::ExposeSecret;
use serenity::all::{ClientBuilder, GatewayIntents, Http, Token};
use songbird::Songbird;
use tokio::sync::RwLock;
use tracing::info;

pub mod cron;
mod delivery;
mod error;
mod handler;
mod metrics_layer;
pub mod module_sync;
mod modules;
mod parent_token;
pub mod registry;
mod serving_guard;
pub mod sqlx_lib;
pub mod state;
mod status;
mod tasks;
pub mod webhook_logger;
pub mod worker;

pub use error::{BotError, Result};
pub use handler::Handler;
pub use modules::{Assembly, ModuleList, ModuleSet};
pub use parent_token::parent_token;
pub use registry::{CommandRegistry, OverlapError, RegistryBuilder};
use tracing::warn;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{Layer, Registry, filter, fmt};
use zayden_app::applications::{AppKind, ApplicationStore, NewApplication, Slot};
use zayden_app::config::BotConfig;
use zayden_app::events::listener::EventListener;
use zayden_app::state::AppState;
use zayden_app::telemetry::{LogFormat, install_metrics};
use zayden_core::fragment::check_limits;
use zayden_core::{Capabilities, Identity, ModuleCtx, RuntimeState, as_i64};

use crate::sqlx_lib::new_pool_with_retry;
use crate::webhook_logger::WebhookLogger;

pub fn build_registry(
    modules: &ModuleSet,
    caps: &Capabilities,
) -> Result<Arc<CommandRegistry>> {
    let conflict = |e: OverlapError| BotError::Other(e.to_string());

    let mut builder = RegistryBuilder::new();
    modules.register_all(&mut builder).map_err(conflict)?;
    modules.register_shared(&mut builder, caps).map_err(conflict)?;
    builder.check().map_err(conflict)?;

    let registry = CommandRegistry::from_builder(builder);
    check_limits(&registry.all_definitions())
        .map_err(|e| BotError::Other(format!("command limits: {e}")))?;

    let by_module = registry.commands_by_module();
    if !by_module.is_empty() {
        tracing::info!(modules = ?by_module, "registered command modules");
    }

    Ok(registry)
}

pub struct Boot {
    pub app: Arc<AppState>,
    pub config: BotConfig,
    pub me: Identity,
    name: &'static str,
}

pub async fn boot(name: &'static str, slot: Slot) -> Result<Boot> {
    if rustls::crypto::aws_lc_rs::default_provider().install_default().is_err() {
        warn!("Rustls CryptoProvider was already installed");
    }

    let _ = dotenvy::dotenv();
    let _ = dotenvy::from_path(PathBuf::from("bots").join(name).join(".env"));

    let pool = new_pool_with_retry().await?;

    schema::migrator()
        .run(&pool)
        .await
        .map_err(|e| BotError::Other(format!("failed to run migrations: {e}")))?;
    info!("Database migrations applied");

    let bot_config = BotConfig::load(&pool).await?;
    info!("BotConfig loaded successfully");

    let http = Http::new(
        bot_config
            .discord_token
            .expose_secret()
            .parse::<Token>()
            .map_err(serenity::Error::Token)?,
    );
    let (user, application) = tokio::try_join!(
        http.get_current_user(),
        http.get_current_application_info(),
    )?;

    let default_id = bot_config.default_application_id(slot).ok_or_else(|| {
        BotError::Other(format!(
            "no default application id configured for slot {}",
            slot.as_str()
        ))
    })?;
    let kind = if application.id.get() == default_id {
        AppKind::Default
    } else {
        AppKind::Custom
    };
    let me =
        Identity { application_id: application.id, user_id: user.id, slot, kind };

    if kind == AppKind::Default {
        let avatar = user.avatar.map(|hash| hash.to_string());
        ApplicationStore::register_default(&pool, &NewApplication {
            application_id: me.application_i64(),
            slot,
            bot_user_id: as_i64(user.id.get()),
            name: &user.name,
            avatar: avatar.as_deref(),
        })
        .await?;
    }

    let app_state = Arc::new(AppState::new(pool.clone(), &bot_config));
    info!("AppState constructed successfully");

    EventListener::spawn(pool.clone(), app_state.events.clone());

    Ok(Boot { app: app_state, config: bot_config, me, name })
}

impl Boot {
    #[must_use]
    pub const fn module_ctx(&self) -> ModuleCtx<'_> {
        ModuleCtx { app: &self.app, config: &self.config, me: self.me }
    }

    pub async fn run(
        self,
        assembly: Assembly,
        voice_manager: Option<Arc<Songbird>>,
    ) -> Result<()> {
        let Self { app: app_state, config: bot_config, me, name } = self;

        let bot_state_inner = RuntimeState::new();
        let modules = Arc::new(ModuleSet::new(assembly.modules)?);
        let caps = modules.capabilities(Arc::clone(&app_state));
        let bot_state = Arc::new(RwLock::new(bot_state_inner));

        let registry = build_registry(&modules, &caps)?;
        let linked_ids = modules.ids();
        let linked = linked_ids.iter().map(String::as_str).collect::<Vec<_>>();
        zayden_app::modules::validate(&linked, &registry.commands_by_module())?;
        let status_modules = Arc::clone(&modules);
        let status_db = app_state.db.clone();

        let mut builder = ClientBuilder::new(
            bot_config
                .discord_token
                .expose_secret()
                .parse::<Token>()
                .map_err(serenity::Error::Token)?,
            GatewayIntents::GUILDS
                | GatewayIntents::GUILD_MEMBERS
                | GatewayIntents::GUILD_MESSAGES
                | GatewayIntents::GUILD_MESSAGE_REACTIONS
                | GatewayIntents::GUILD_VOICE_STATES
                | GatewayIntents::MESSAGE_CONTENT
                | GatewayIntents::GUILD_PRESENCES
                | GatewayIntents::GUILD_WEBHOOKS,
        );
        if let Some(voice_manager) = voice_manager {
            builder = builder.voice_manager(voice_manager);
        }
        let mut client = builder
            .data(Arc::clone(&bot_state))
            .event_handler(Arc::new(Handler {
                app: Arc::clone(&app_state),
                modules,
                bot_state,
                registry,
                caps,
                cron_started: OnceLock::new(),
                delivery: OnceLock::new(),
                me,
            }))
            .await?;

        logging(
            Arc::clone(&client.http),
            bot_config.error_log_webhook.as_ref().map(ExposeSecret::expose_secret),
            bot_config.normal_log_webhook.as_ref().map(ExposeSecret::expose_secret),
        )
        .await;
        parent_token::publish(&app_state, me).await;
        status::record_start(&status_db, me, &status_modules).await;
        status::spawn_heartbeat(status_db, me);
        install_metrics(name, SocketAddr::from(([0, 0, 0, 0], 9100)));

        let runners = Arc::clone(&client.shard_manager.runners);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(30));
            loop {
                interval.tick().await;
                for entry in runners.iter() {
                    let latency = entry.value().info.read().latency;
                    if let Some(latency) = latency {
                        metrics::gauge!(
                            "bot_gateway_latency_seconds",
                            "shard" => entry.key().0.to_string(),
                        )
                        .set(latency.as_secs_f64());
                    }
                }
            }
        });

        client.start_autosharded().await?;

        Ok(())
    }
}

async fn logging(
    http: Arc<Http>,
    error_log_url: Option<&str>,
    normal_log_url: Option<&str>,
) {
    let debug_log = match File::create("log.txt") {
        Ok(log_file) => Some(
            fmt::layer()
                .with_writer(log_file)
                .with_filter(filter::LevelFilter::INFO),
        ),
        Err(e) => {
            eprintln!(
                "warning: failed to create log.txt, file logging disabled: {e}"
            );
            None
        },
    };

    let json = LogFormat::from_env() == LogFormat::Json;
    let text_log = (!json).then(|| {
        fmt::layer()
            .with_writer(std::io::stdout)
            .with_filter(filter::LevelFilter::INFO)
    });
    let json_log = json.then(|| {
        fmt::layer()
            .json()
            .with_writer(std::io::stdout)
            .with_filter(filter::LevelFilter::INFO)
    });

    let webhook_log = WebhookLogger::new(http, error_log_url, normal_log_url).await;

    Registry::default()
        .with(debug_log)
        .with(text_log)
        .with(json_log)
        .with(webhook_log)
        .with(metrics_layer::layer())
        .init();
}
