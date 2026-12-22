use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use bot_runtime::{
    CommandRegistry,
    ModuleSet,
    OverlapError,
    RegistryBuilder,
    build_registry,
};
use secrecy::SecretString;
use serde_json::{Value, json};
use serenity::all::{
    CommandData,
    CommandOptionType,
    CreateCommand,
    CreateCommandOption,
    GuildId,
};
use sqlx::PgPool;
use zayden_app::config::BotConfig;
use zayden_app::modules::ModuleStates;
use zayden_app::state::AppState;
use zayden_core::scope::CommandScope;
use zayden_core::{
    Capabilities,
    CapabilityBuilder,
    CommandFragment,
    GroupDef,
    HandlerError,
    InvocationCtx,
    Module,
    ModuleCommand,
    Umbrella,
};

const GUILD: GuildId = GuildId::new(1_234_567_890);

static PLAY: Umbrella = Umbrella {
    name: "play",
    description: "Play a game",
    default_permissions: None,
    groups: &[GroupDef { name: "casino", description: "Casino games" }],
};

static MODERATOR: Umbrella = Umbrella {
    name: "moderator",
    description: "Moderation",
    default_permissions: None,
    groups: &[],
};

#[derive(Clone, Copy)]
struct Fake {
    umbrella: &'static Umbrella,
    group: Option<&'static str>,
    name: &'static str,
    kind: CommandOptionType,
    options: usize,
    module: Option<&'static str>,
}

#[async_trait]
impl CommandFragment for Fake {
    fn umbrella(&self) -> &'static Umbrella {
        self.umbrella
    }

    fn group(&self) -> Option<&'static str> {
        self.group
    }

    fn definition(&self) -> CreateCommandOption<'static> {
        let options = (0..self.options)
            .map(|i| {
                CreateCommandOption::new(
                    CommandOptionType::String,
                    format!("o{i}"),
                    "An option",
                )
            })
            .collect::<Vec<_>>();
        CreateCommandOption::new(self.kind, self.name, "Does a thing")
            .set_sub_options(options)
    }

    fn module(&self) -> Option<&'static str> {
        self.module
    }

    async fn run(&self, _cx: &InvocationCtx<'_>) -> Result<(), HandlerError> {
        Ok(())
    }
}

const ROLL: Fake = Fake {
    umbrella: &PLAY,
    group: Some("casino"),
    name: "roll",
    kind: CommandOptionType::SubCommand,
    options: 0,
    module: Some("gambling"),
};

const CHESS: Fake =
    Fake { group: None, name: "chess", module: Some("discover"), ..ROLL };

const RULES: Fake = Fake {
    umbrella: &MODERATOR,
    group: None,
    name: "rules",
    kind: CommandOptionType::SubCommandGroup,
    module: Some("moderation"),
    ..ROLL
};

#[derive(Clone, Copy)]
struct Command {
    name: &'static str,
    description: &'static str,
    guild: Option<GuildId>,
}

const SHOP: Command =
    Command { name: "shop", description: "Open the shop", guild: None };

#[async_trait]
impl ModuleCommand for Command {
    fn definition(&self) -> CreateCommand<'static> {
        CreateCommand::new(self.name).description(self.description)
    }

    fn module(&self) -> Option<&'static str> {
        Some("gambling")
    }

    fn scope(&self) -> CommandScope {
        self.guild.map_or(CommandScope::Global, |guild| {
            CommandScope::Guilds(Cow::Owned(vec![guild]))
        })
    }

    async fn run(&self, _cx: &InvocationCtx<'_>) -> Result<(), HandlerError> {
        Ok(())
    }
}

trait Board: Send + Sync {
    fn name(&self) -> &'static str;
}

struct Coins;

impl Board for Coins {
    fn name(&self) -> &'static str {
        "coins"
    }
}

#[derive(Default)]
struct Dummy {
    id: &'static str,
    commands: Vec<Command>,
    fragments: Vec<Fake>,
    offers_board: bool,
    shares_boards: bool,
}

#[async_trait]
impl Module for Dummy {
    fn id(&self) -> &'static str {
        self.id
    }

    fn register(&self, b: &mut RegistryBuilder) -> Result<(), OverlapError> {
        for command in &self.commands {
            b.add_command(*command);
        }
        for fragment in &self.fragments {
            b.add_fragment(*fragment)?;
        }
        Ok(())
    }

    fn register_shared(
        &self,
        b: &mut RegistryBuilder,
        caps: &Capabilities,
    ) -> Result<(), OverlapError> {
        if self.shares_boards {
            for (module, board) in caps.offered::<dyn Board>() {
                b.add_fragment(Fake {
                    name: board.name(),
                    module: Some(module),
                    ..CHESS
                })?;
            }
        }
        Ok(())
    }

    fn provide(&self, caps: &mut CapabilityBuilder) {
        if self.offers_board {
            caps.offer::<dyn Board>(self.id, Arc::new(Coins));
        }
    }
}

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

fn boot(
    pool: &PgPool,
    modules: Vec<Dummy>,
) -> bot_runtime::Result<Arc<CommandRegistry>> {
    let modules = modules
        .into_iter()
        .map(|module| -> Box<dyn Module> { Box::new(module) })
        .collect();
    let modules = ModuleSet::new(modules)?;
    let caps =
        modules.capabilities(Arc::new(AppState::new(pool.clone(), &config())));
    build_registry(&modules, &caps)
}

fn boot_error(pool: &PgPool, modules: Vec<Dummy>) -> String {
    boot(pool, modules).err().map_or_default(|e| e.to_string())
}

fn registry() -> Result<Arc<CommandRegistry>, OverlapError> {
    let mut builder = RegistryBuilder::new();
    builder.add_command(SHOP);
    for fragment in [ROLL, CHESS, RULES] {
        builder.add_fragment(fragment)?;
    }
    Ok(CommandRegistry::from_builder(builder))
}

fn definitions(registry: &CommandRegistry, disabled: &[&str]) -> Value {
    let states = disabled
        .iter()
        .map(|module| ((*module).to_owned(), false))
        .collect::<ModuleStates>();
    serde_json::to_value(registry.definitions_for(GUILD, &states))
        .unwrap_or_default()
}

fn names(nodes: &Value) -> Vec<&str> {
    nodes
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| node.get("name")?.as_str())
        .collect()
}

#[test]
fn definitions_include_umbrellas_of_enabled_modules() {
    let registry = registry().unwrap();

    let all = definitions(&registry, &[]);
    assert_eq!(names(&all), ["shop", "play", "moderator"]);
    assert_eq!(names(&all[1]["options"]), ["casino", "chess"]);

    let no_gambling = definitions(&registry, &["gambling"]);
    assert_eq!(names(&no_gambling), ["play", "moderator"]);
    assert_eq!(names(&no_gambling[0]["options"]), ["chess"]);

    let gambling_only = definitions(&registry, &["moderation", "discover"]);
    assert_eq!(names(&gambling_only), ["shop", "play"]);
    assert_eq!(names(&gambling_only[1]["options"]), ["casino"]);
}

#[test]
fn commands_by_module_lists_fragment_paths() {
    let by_module = registry().unwrap().commands_by_module();

    assert_eq!(by_module.len(), 3);
    assert_eq!(by_module["gambling"], ["shop", "play casino roll"]);
    assert_eq!(by_module["discover"], ["play chess"]);
    assert_eq!(by_module["moderation"], ["moderator rules"]);
}

#[test]
fn modules_with_fragments_excludes_command_only_modules() {
    let mut builder = RegistryBuilder::new();
    builder.add_command(SHOP);
    builder.add_fragment(CHESS).unwrap();
    builder.add_fragment(Fake { name: "go", module: None, ..CHESS }).unwrap();
    let registry = CommandRegistry::from_builder(builder);

    let modules = registry.modules_with_fragments();

    assert_eq!(modules.into_iter().collect::<Vec<_>>(), ["discover"]);
}

fn data(options: &Value) -> serde_json::Result<CommandData> {
    serde_json::from_value(json!({
        "id": "1",
        "name": "play",
        "type": 1,
        "options": options,
    }))
}

#[test]
fn fragment_for_matches_the_path_then_the_whole_group() {
    let mut builder = RegistryBuilder::new();
    builder.add_fragment(ROLL).unwrap();
    builder.add_fragment(CHESS).unwrap();
    builder.add_fragment(Fake { umbrella: &PLAY, ..RULES }).unwrap();
    let registry = CommandRegistry::from_builder(builder);

    let direct = |name: &str| json!([{ "name": name, "type": 1, "options": [] }]);
    let nested = |group: &str, name: &str| json!([{ "name": group, "type": 2, "options": direct(name) }]);
    let cases = [
        (nested("casino", "roll"), Some(("play casino roll", 2))),
        (direct("chess"), Some(("play chess", 1))),
        (nested("rules", "add"), Some(("play rules", 1))),
        (nested("casino", "slots"), None),
        (direct("go"), None),
        (json!([]), None),
    ];

    for (options, expected) in cases {
        let data = data(&options).unwrap();
        let found = registry.fragment_for(&data);
        assert_eq!(found.map(|found| (found.path, found.depth)), expected);
    }
}

#[test]
fn fragment_for_yields_to_a_command_with_the_same_name() {
    let mut builder = RegistryBuilder::new();
    builder.add_command(Command { name: "play", ..SHOP });
    builder.add_fragment(CHESS).unwrap();
    let registry = CommandRegistry::from_builder(builder);

    let data =
        data(&json!([{ "name": "chess", "type": 1, "options": [] }])).unwrap();

    assert!(registry.fragment_for(&data).is_none());
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn register_shared_sees_capabilities_of_later_modules(pool: PgPool) {
    let registry = boot(&pool, vec![
        Dummy { id: "leaderboard", shares_boards: true, ..Dummy::default() },
        Dummy { id: "gambling", offers_board: true, ..Dummy::default() },
    ])
    .unwrap();

    assert_eq!(registry.commands_by_module()["gambling"], ["play coins"]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn boot_fails_when_two_modules_register_one_path(pool: PgPool) {
    let error = boot_error(&pool, vec![
        Dummy { id: "a", fragments: vec![CHESS], ..Dummy::default() },
        Dummy { id: "b", fragments: vec![CHESS], ..Dummy::default() },
    ]);

    assert_eq!(error, "registry: 'play chess' conflicts with 'play chess'");
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn boot_fails_when_a_command_takes_an_umbrella_name(pool: PgPool) {
    let error = boot_error(&pool, vec![
        Dummy { id: "a", fragments: vec![CHESS], ..Dummy::default() },
        Dummy {
            id: "b",
            commands: vec![Command { name: "play", ..SHOP }],
            ..Dummy::default()
        },
    ]);

    assert_eq!(error, "registry: 'play chess' conflicts with 'command play'");
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn boot_fails_on_an_over_limit_umbrella(pool: PgPool) {
    let module = |options| Dummy {
        id: "gambling",
        fragments: vec![Fake { options, ..ROLL }],
        ..Dummy::default()
    };

    assert!(boot(&pool, vec![module(25)]).is_ok());
    assert_eq!(
        boot_error(&pool, vec![module(26)]),
        "command limits: /play casino roll: 26 options, the limit is 25"
    );
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn boot_checks_commands_scoped_to_one_guild(pool: PgPool) {
    let scoped = Command { description: "", guild: Some(GUILD), ..SHOP };

    let error = boot_error(&pool, vec![Dummy {
        id: "gambling",
        commands: vec![scoped],
        ..Dummy::default()
    }]);

    assert_eq!(
        error,
        "command limits: /shop: description has 0 characters, the limit is 1-100"
    );
}
