use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::error::Error;

use jiff::{SignedDuration, Timestamp};
use secrecy::SecretString;
use sqlx::PgPool;
use sqlx::postgres::PgListener;
use zayden_app::AppError;
use zayden_app::applications::{
    ApplicationStore,
    Keyring,
    NewApplication,
    NewCustomApplication,
    Slot,
};
use zayden_app::guilds::{GuildPresence, JoinKind};
use zayden_app::modules::{
    Backing,
    MODULES,
    ModuleDef,
    ModuleStore,
    command_modules,
    validate,
};

type TestResult = Result<(), Box<dyn Error>>;

const KEY: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";
const GUILD: i64 = 1_234_567_890;
const ZAYDEN: i64 = 100;
const LLAMA: i64 = 200;
const MARIA: i64 = 400;
const ADMIN: i64 = 1;

const fn joined() -> Timestamp {
    Timestamp::constant(1_750_000_000, 0)
}

fn rejoined() -> Timestamp {
    joined() + SignedDuration::from_hours(24)
}

const fn module(introduced: Option<Timestamp>) -> ModuleDef {
    ModuleDef {
        id: "test",
        label: "Test",
        description: "",
        backing: Backing::Commands,
        introduced,
    }
}

fn tagged_catalogue() -> BTreeMap<&'static str, Vec<Cow<'static, str>>> {
    command_modules().map(|m| (m.id, vec![Cow::Borrowed(m.id)])).collect()
}

fn full_catalogue() -> Vec<&'static str> {
    MODULES.iter().map(|m| m.id).collect()
}

fn none() -> HashSet<&'static str> {
    HashSet::new()
}

async fn register_default(pool: &PgPool, slot: Slot, id: i64) -> TestResult {
    let app = NewApplication {
        application_id: id,
        slot,
        bot_user_id: id,
        name: slot.name(),
        avatar: None,
    };
    ApplicationStore::register_default(pool, &app).await?;
    Ok(())
}

async fn register_llama(pool: &PgPool) -> TestResult {
    let keys = Keyring::parse(&format!("1:{KEY}"), "1")?;
    let sealed = keys.seal(LLAMA, &SecretString::from("t".to_owned()))?;
    let app = NewCustomApplication {
        app: NewApplication {
            application_id: LLAMA,
            slot: Slot::Zayden,
            bot_user_id: LLAMA,
            name: "LlamaBot",
            avatar: None,
        },
        public_key: "public",
        registered_by: ADMIN,
    };
    ApplicationStore::upsert_custom(pool, &app, &sealed).await?;
    Ok(())
}

/// Registers Zayden and Llama in the Zayden slot; Llama is not attached.
async fn zayden_and_llama(pool: &PgPool) -> TestResult {
    register_default(pool, Slot::Zayden, ZAYDEN).await?;
    register_llama(pool).await
}

async fn llama_serves(pool: &PgPool) -> TestResult {
    ApplicationStore::attach(pool, GUILD, LLAMA, ADMIN).await?;
    sqlx::query!(
        "INSERT INTO entitlements
             (provider, external_id, scope_type, scope_id, tier)
         VALUES ('test', 'guild:ultra', 'guild', $1, 'ultra')",
        GUILD,
    )
    .execute(pool)
    .await?;
    Ok(())
}

async fn seeded_at(pool: &PgPool, slot: Slot) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar!(
        r#"SELECT extract(epoch FROM seeded_at)::bigint AS "epoch!"
           FROM guild_slot_seeds WHERE guild_id = $1 AND slot = $2"#,
        GUILD,
        slot.as_str()
    )
    .fetch_optional(pool)
    .await
}

#[test]
fn baseline_module_is_enabled_for_every_guild() {
    assert!(module(None).default_enabled(joined()));
}

#[test]
fn module_introduced_after_the_bot_joined_is_disabled() {
    let introduced = joined() + SignedDuration::from_hours(1);
    assert!(!module(Some(introduced)).default_enabled(joined()));
}

#[test]
fn module_introduced_before_the_bot_joined_is_enabled() {
    let introduced = joined() - SignedDuration::from_hours(1);
    assert!(module(Some(introduced)).default_enabled(joined()));
}

#[test]
fn module_introduced_as_the_bot_joined_is_enabled() {
    assert!(module(Some(joined())).default_enabled(joined()));
}

#[test]
fn validate_accepts_tags_matching_the_catalogue() {
    assert!(validate(&full_catalogue(), &tagged_catalogue()).is_ok());
}

#[test]
fn validate_rejects_an_unknown_tag() {
    let mut tags = tagged_catalogue();
    tags.insert("nonexistent", vec![Cow::Borrowed("cmd")]);

    assert!(matches!(
        validate(&full_catalogue(), &tags),
        Err(AppError::UnknownModule { .. })
    ));
}

#[test]
fn validate_rejects_a_tag_on_a_settings_module() {
    let mut tags = tagged_catalogue();
    tags.insert("ai", vec![Cow::Borrowed("cmd")]);

    assert!(matches!(
        validate(&full_catalogue(), &tags),
        Err(AppError::UnknownModule { .. })
    ));
}

#[test]
fn validate_rejects_a_command_module_without_commands() {
    let mut tags = tagged_catalogue();
    tags.remove("music");

    assert!(matches!(
        validate(&full_catalogue(), &tags),
        Err(AppError::ModuleWithoutCommands("music"))
    ));
}

#[test]
fn a_bot_linking_a_subset_validates() {
    let none = BTreeMap::new();

    assert!(validate(&["ai"], &none).is_ok());
    assert!(matches!(
        validate(&["music"], &none),
        Err(AppError::ModuleWithoutCommands("music"))
    ));
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn first_seed_applies_module_defaults(pool: PgPool) -> TestResult {
    register_default(&pool, Slot::Zayden, ZAYDEN).await?;
    GuildPresence::joined(&pool, GUILD, ZAYDEN, joined()).await?;
    let states = ModuleStore::new(pool.clone())
        .seed(GUILD, ZAYDEN, Slot::Zayden, joined(), JoinKind::First, &none())
        .await?;

    assert_eq!(states.len(), command_modules().count());
    for m in command_modules() {
        assert_eq!(states.get(m.id), Some(&m.default_enabled(joined())), "{}", m.id);
    }
    assert_eq!(seeded_at(&pool, Slot::Zayden).await?, Some(joined().as_second()));

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_module_introduced_after_the_join_seeds_disabled(
    pool: PgPool,
) -> TestResult {
    register_default(&pool, Slot::Zayden, ZAYDEN).await?;
    GuildPresence::joined(&pool, GUILD, ZAYDEN, joined()).await?;
    let states = ModuleStore::new(pool)
        .seed(GUILD, ZAYDEN, Slot::Zayden, joined(), JoinKind::First, &none())
        .await?;

    assert_eq!(states.get("deadlock"), Some(&false));
    assert_eq!(states.get("party"), Some(&false));
    assert_eq!(states.get("music"), Some(&true));

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn the_serving_first_seeder_imports_overrides(pool: PgPool) -> TestResult {
    register_default(&pool, Slot::Zayden, ZAYDEN).await?;
    GuildPresence::joined(&pool, GUILD, ZAYDEN, joined()).await?;
    let states = ModuleStore::new(pool)
        .seed(
            GUILD,
            ZAYDEN,
            Slot::Zayden,
            joined(),
            JoinKind::First,
            &HashSet::from(["music"]),
        )
        .await?;

    assert_eq!(states.get("music"), Some(&false));
    assert_eq!(states.get("gambling"), Some(&true));

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_non_serving_first_seeder_does_not_import(pool: PgPool) -> TestResult {
    zayden_and_llama(&pool).await?;
    llama_serves(&pool).await?;
    for app in [LLAMA, ZAYDEN] {
        GuildPresence::joined(&pool, GUILD, app, joined()).await?;
    }
    let store = ModuleStore::new(pool);

    let states = store
        .seed(
            GUILD,
            ZAYDEN,
            Slot::Zayden,
            joined(),
            JoinKind::First,
            &HashSet::from(["music"]),
        )
        .await?;

    assert_eq!(states.get("music"), Some(&true));
    assert!(!store.needs_import(GUILD, Slot::Zayden).await?);

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn slot_needs_import_until_seeded(pool: PgPool) -> TestResult {
    register_default(&pool, Slot::Zayden, ZAYDEN).await?;
    GuildPresence::joined(&pool, GUILD, ZAYDEN, joined()).await?;
    let store = ModuleStore::new(pool);

    assert!(store.needs_import(GUILD, Slot::Zayden).await?);
    store
        .seed(GUILD, ZAYDEN, Slot::Zayden, joined(), JoinKind::First, &none())
        .await?;
    assert!(!store.needs_import(GUILD, Slot::Zayden).await?);
    assert!(store.needs_import(GUILD, Slot::Maria).await?);

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_custom_bot_in_a_seeded_slot_inherits(pool: PgPool) -> TestResult {
    zayden_and_llama(&pool).await?;
    GuildPresence::joined(&pool, GUILD, ZAYDEN, joined()).await?;
    let store = ModuleStore::new(pool.clone());
    store
        .seed(GUILD, ZAYDEN, Slot::Zayden, joined(), JoinKind::First, &none())
        .await?;
    store.set(GUILD, Slot::Zayden, "music", false).await?;

    llama_serves(&pool).await?;
    let kind = GuildPresence::joined(&pool, GUILD, LLAMA, rejoined()).await?;
    assert_eq!(kind, JoinKind::First);
    let states = store
        .seed(
            GUILD,
            LLAMA,
            Slot::Zayden,
            rejoined(),
            kind,
            &HashSet::from(["gambling"]),
        )
        .await?;

    assert_eq!(states.get("music"), Some(&false));
    assert_eq!(states.get("gambling"), Some(&true));
    assert_eq!(seeded_at(&pool, Slot::Zayden).await?, Some(joined().as_second()));

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn reseed_keeps_toggles_and_ignores_imports(pool: PgPool) -> TestResult {
    register_default(&pool, Slot::Zayden, ZAYDEN).await?;
    GuildPresence::joined(&pool, GUILD, ZAYDEN, joined()).await?;
    let store = ModuleStore::new(pool);

    store
        .seed(GUILD, ZAYDEN, Slot::Zayden, joined(), JoinKind::First, &none())
        .await?;
    store.set(GUILD, Slot::Zayden, "music", false).await?;
    let states = store
        .seed(
            GUILD,
            ZAYDEN,
            Slot::Zayden,
            rejoined(),
            JoinKind::Reconnect,
            &HashSet::from(["gambling"]),
        )
        .await?;

    assert_eq!(states.get("music"), Some(&false));
    assert_eq!(states.get("gambling"), Some(&true));

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_rejoin_with_no_other_slot_app_present_resets(pool: PgPool) -> TestResult {
    zayden_and_llama(&pool).await?;
    GuildPresence::joined(&pool, GUILD, ZAYDEN, joined()).await?;
    GuildPresence::joined(&pool, GUILD, LLAMA, joined()).await?;
    let store = ModuleStore::new(pool.clone());
    for app in [ZAYDEN, LLAMA] {
        store
            .seed(GUILD, app, Slot::Zayden, joined(), JoinKind::First, &none())
            .await?;
    }
    store.set(GUILD, Slot::Zayden, "music", false).await?;
    GuildPresence::left(&pool, GUILD, LLAMA).await?;
    GuildPresence::left(&pool, GUILD, ZAYDEN).await?;

    let kind = GuildPresence::joined(&pool, GUILD, ZAYDEN, rejoined()).await?;
    assert_eq!(kind, JoinKind::Rejoin);
    let states = store
        .seed(
            GUILD,
            ZAYDEN,
            Slot::Zayden,
            rejoined(),
            kind,
            &HashSet::from(["gambling"]),
        )
        .await?;

    assert_eq!(states.get("music"), Some(&true));
    assert_eq!(states.get("gambling"), Some(&true));
    assert_eq!(seeded_at(&pool, Slot::Zayden).await?, Some(rejoined().as_second()));

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_rejoin_while_another_slot_app_is_present_keeps_toggles(
    pool: PgPool,
) -> TestResult {
    zayden_and_llama(&pool).await?;
    GuildPresence::joined(&pool, GUILD, ZAYDEN, joined()).await?;
    GuildPresence::joined(&pool, GUILD, LLAMA, joined()).await?;
    let store = ModuleStore::new(pool.clone());
    for app in [ZAYDEN, LLAMA] {
        store
            .seed(GUILD, app, Slot::Zayden, joined(), JoinKind::First, &none())
            .await?;
    }
    store.set(GUILD, Slot::Zayden, "music", false).await?;
    GuildPresence::left(&pool, GUILD, LLAMA).await?;

    let kind = GuildPresence::joined(&pool, GUILD, LLAMA, rejoined()).await?;
    assert_eq!(kind, JoinKind::Rejoin);
    let states =
        store.seed(GUILD, LLAMA, Slot::Zayden, rejoined(), kind, &none()).await?;

    assert_eq!(states.get("music"), Some(&false));
    assert_eq!(seeded_at(&pool, Slot::Zayden).await?, Some(joined().as_second()));

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_rejoin_leaves_the_other_slot_alone(pool: PgPool) -> TestResult {
    register_default(&pool, Slot::Zayden, ZAYDEN).await?;
    register_default(&pool, Slot::Maria, MARIA).await?;
    let store = ModuleStore::new(pool.clone());
    for (app, slot) in [(ZAYDEN, Slot::Zayden), (MARIA, Slot::Maria)] {
        GuildPresence::joined(&pool, GUILD, app, joined()).await?;
        store.seed(GUILD, app, slot, joined(), JoinKind::First, &none()).await?;
        store.set(GUILD, slot, "music", false).await?;
    }

    GuildPresence::left(&pool, GUILD, ZAYDEN).await?;
    let kind = GuildPresence::joined(&pool, GUILD, ZAYDEN, rejoined()).await?;
    let states =
        store.seed(GUILD, ZAYDEN, Slot::Zayden, rejoined(), kind, &none()).await?;

    assert_eq!(states.get("music"), Some(&true));
    assert_eq!(store.refresh(GUILD, Slot::Maria).await?.get("music"), Some(&false));

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn set_is_visible_through_the_cache(pool: PgPool) -> TestResult {
    register_default(&pool, Slot::Zayden, ZAYDEN).await?;
    GuildPresence::joined(&pool, GUILD, ZAYDEN, joined()).await?;
    let store = ModuleStore::new(pool);

    store
        .seed(GUILD, ZAYDEN, Slot::Zayden, joined(), JoinKind::First, &none())
        .await?;
    store.set(GUILD, Slot::Zayden, "music", false).await?;
    assert_eq!(store.states(GUILD, Slot::Zayden).await?.get("music"), Some(&false));

    store.set(GUILD, Slot::Zayden, "music", true).await?;
    assert_eq!(store.states(GUILD, Slot::Zayden).await?.get("music"), Some(&true));

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn invalidate_all_reloads_every_slot(pool: PgPool) -> TestResult {
    let store = ModuleStore::new(pool.clone());
    let writer = ModuleStore::new(pool);
    for slot in Slot::ALL {
        store.set(GUILD, slot, "music", true).await?;
        store.states(GUILD, slot).await?;
        writer.set(GUILD, slot, "music", false).await?;
    }

    assert_eq!(store.states(GUILD, Slot::Zayden).await?.get("music"), Some(&true));
    store.invalidate_all();

    for slot in Slot::ALL {
        assert_eq!(store.states(GUILD, slot).await?.get("music"), Some(&false));
    }

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn set_for_one_slot_leaves_the_other_alone(pool: PgPool) -> TestResult {
    let store = ModuleStore::new(pool);
    store.set(GUILD, Slot::Maria, "music", true).await?;
    let before = store.states(GUILD, Slot::Maria).await?;

    store.set(GUILD, Slot::Zayden, "music", false).await?;

    assert_eq!(store.states(GUILD, Slot::Maria).await?, before);
    assert_eq!(store.refresh(GUILD, Slot::Maria).await?, before);
    assert_eq!(store.states(GUILD, Slot::Zayden).await?.get("music"), Some(&false));

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn set_notifies_guild_and_slot(pool: PgPool) -> TestResult {
    let mut listener = PgListener::connect_with(&pool).await?;
    listener.listen("modules_changed").await?;

    ModuleStore::new(pool).set(GUILD, Slot::Maria, "music", false).await?;

    let notification = listener.recv().await?;
    assert_eq!(notification.payload(), format!("{GUILD}:maria"));

    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn two_concurrent_first_seeds_both_succeed(pool: PgPool) -> TestResult {
    zayden_and_llama(&pool).await?;
    for app in [ZAYDEN, LLAMA] {
        GuildPresence::joined(&pool, GUILD, app, joined()).await?;
    }
    let store = ModuleStore::new(pool.clone());
    let imported = none();

    let (zayden, llama) = tokio::join!(
        store.seed(
            GUILD,
            ZAYDEN,
            Slot::Zayden,
            joined(),
            JoinKind::First,
            &imported
        ),
        store.seed(GUILD, LLAMA, Slot::Zayden, joined(), JoinKind::First, &imported),
    );
    let (zayden, llama) = (zayden?, llama?);

    assert_eq!(zayden.len(), command_modules().count());
    assert_eq!(zayden, llama);
    assert_eq!(seeded_at(&pool, Slot::Zayden).await?, Some(joined().as_second()));

    Ok(())
}
