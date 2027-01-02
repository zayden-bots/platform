use sqlx::PgPool;
use tokio::sync::broadcast;
use tokio::task::JoinSet;
use zayden_app::applications::{ApplicationStore, NewApplication, Slot};
use zayden_app::config::tables::{SupportSettingsRow, TempVoiceSettingsRow};
use zayden_app::config::{
    ARCHIVE_NEVER,
    Area,
    FaqSettingsRow,
    HoneypotSettingsRow,
    LoggingSettingsRow,
    SettingsRow,
    SettingsStore,
    Shown,
    added,
    removed,
};
use zayden_app::mod_log::{
    Choice,
    Editor,
    Event,
    LOG_TASK,
    LogPayload,
    Source,
    choose,
};
use zayden_app::modules::{ModuleStore, find};
use zayden_app::parents::ensure_guild;
use zayden_app::tasks::ScheduledTasks;

const APP: i64 = 1001;
const GUILD: i64 = 10;
const BY: Editor = Editor { user: 5, slot: Slot::Zayden };

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
async fn setup(pool: &PgPool) {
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
    let mut conn = pool.acquire().await.expect("a connection");
    choose(&mut conn, GUILD, Source::Settings, Choice::Channel(70))
        .await
        .expect("the channel is stored");
}

fn store<Row: SettingsRow>(pool: &PgPool) -> SettingsStore<Row> {
    SettingsStore::new(pool.clone(), broadcast::channel(1).0)
}

/// The title and the text of every entry that waits.
async fn queued(pool: &PgPool) -> sqlx::Result<Vec<(String, String)>> {
    let tasks = ScheduledTasks::claim_due(pool, APP, &[LOG_TASK], 10).await?;
    Ok(tasks
        .iter()
        .filter_map(|task| task.payload::<LogPayload>().ok())
        .filter_map(|entry| {
            let embed = entry.message.pointer("/embeds/0")?;
            let part = |name| Some(embed.get(name)?.as_str()?.to_owned());
            Some((part("title")?, part("description")?))
        })
        .collect())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_changed_setting_is_logged_with_its_old_and_new_value(pool: PgPool) {
    setup(&pool).await;
    let honeypot = store::<HoneypotSettingsRow>(&pool);

    honeypot
        .update(GUILD, BY, |row| {
            row.channel_id = Some(71);
            row.exempt_admins = true;
        })
        .await
        .unwrap();

    assert_eq!(queued(&pool).await.unwrap(), [(
        "Settings changed".to_owned(),
        "**By:** <@5> (`5`)\n**Settings:** Honeypot\n\n\
         **Honeypot channel:** none → <#71>\n**Exempt admins:** off → on"
            .to_owned()
    )]);

    honeypot.update(GUILD, BY, |row| row.channel_id = Some(71)).await.unwrap();
    assert_eq!(queued(&pool).await.unwrap(), [], "nothing changed");

    honeypot.update_unlogged(GUILD, |row| row.points = 0).await.unwrap();
    assert_eq!(queued(&pool).await.unwrap(), []);
    assert_eq!(honeypot.get(GUILD).await.unwrap().points, 0);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn leaving_bots_out_is_told_in_the_logs_that_it_changes(pool: PgPool) {
    setup(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    for (source, choice) in
        [(Source::All, Choice::Channel(71)), (Source::Members, Choice::Channel(72))]
    {
        choose(&mut conn, GUILD, source, choice).await.unwrap();
    }
    let logging = store::<LoggingSettingsRow>(&pool);

    logging.update(GUILD, BY, |row| row.skip_bots = true).await.unwrap();

    let tasks =
        ScheduledTasks::claim_due(&pool, APP, &[LOG_TASK], 10).await.unwrap();
    let mut told: Vec<_> = tasks
        .iter()
        .map(|task| task.payload::<LogPayload>().unwrap().channel)
        .collect();
    told.sort_unstable();
    assert_eq!(told, [70, 71, 72]);

    for source in [Source::Settings, Source::Members] {
        choose(&mut conn, GUILD, source, Choice::Follow).await.unwrap();
    }
    logging.update(GUILD, BY, |row| row.skip_bots = false).await.unwrap();
    assert_eq!(queued(&pool).await.unwrap().len(), 1, "one channel, one entry");
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn what_the_voice_log_leaves_out_is_told_in_the_voice_log(pool: PgPool) {
    setup(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    choose(&mut conn, GUILD, Source::Settings, Choice::Off).await.unwrap();
    choose(&mut conn, GUILD, Source::Voice, Choice::Channel(73)).await.unwrap();
    let logging = store::<LoggingSettingsRow>(&pool);
    let days = LoggingSettingsRow::DEFAULT_YOUNG_ACCOUNT_DAYS;
    assert_eq!(logging.get(GUILD).await.unwrap().young_account_days, days);

    logging
        .update(GUILD, BY, |row| {
            row.young_account_days = 0;
            row.ignored_channel_ids = vec![80, 81];
            row.ignored_role_ids = vec![90];
            row.ignored_user_ids = vec![6];
        })
        .await
        .unwrap();

    let expected = "**By:** <@5> (`5`)\n**Settings:** Logs\n\n\
                    **Accounts marked as new:** under 7 days old → never\n\
                    **Channels left out of the voice and messages logs:** none → <#80>, <#81>\n\
                    **Roles left out of the voice and messages logs:** none → <@&90>\n\
                    **Members left out of the voice and messages logs:** none → <@6>";
    let told = ("Settings changed".to_owned(), expected.to_owned());
    assert_eq!(queued(&pool).await.unwrap(), [told]);

    let fresh = store::<LoggingSettingsRow>(&pool);
    let stored = fresh.get(GUILD).await.unwrap();
    assert_eq!(stored.young_account_days, 0);
    assert_eq!(stored.ignored_channel_ids, [80, 81]);
    assert_eq!(stored.ignored_role_ids, [90]);
    assert_eq!(stored.ignored_user_ids, [6]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_secret_never_reaches_the_log(pool: PgPool) {
    setup(&pool).await;
    let faq = store::<FaqSettingsRow>(&pool);
    let steps =
        [(Some("hunter1"), "set"), (Some("hunter2"), "changed"), (None, "removed")];

    for (value, told) in steps {
        faq.update(GUILD, BY, |row| {
            row.wiki_api_key = value.map(ToOwned::to_owned);
            row.wiki_url = value.map(|key| format!("https://me:{key}@wiki.test"));
        })
        .await
        .unwrap();

        let entries = queued(&pool).await.unwrap();
        let [(_, text)] = entries.as_slice() else {
            panic!("{entries:?}");
        };
        assert!(text.contains(&format!("**Wiki URL:** {told}")), "{text}");
        assert!(text.contains(&format!("**Wiki API key:** {told}")), "{text}");
        assert!(!text.contains("hunter"), "{text}");
    }
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn typed_text_stays_inside_its_code_span(pool: PgPool) {
    setup(&pool).await;
    let typed = format!("`<@1>`\n**x**{}", "y".repeat(100));

    store::<FaqSettingsRow>(&pool)
        .update(GUILD, BY, |row| row.wiki_locale = typed)
        .await
        .unwrap();

    let entries = queued(&pool).await.unwrap();
    let shown = format!("**Locale:** `en` → `<@1>**x**{}`", "y".repeat(41));
    assert!(entries[0].1.ends_with(&shown), "{}", entries[0].1);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_change_the_log_cannot_show_is_still_logged(pool: PgPool) {
    setup(&pool).await;
    let faq = store::<FaqSettingsRow>(&pool);

    faq.update(GUILD, BY, |row| "en`".clone_into(&mut row.wiki_locale))
        .await
        .unwrap();

    let entries = queued(&pool).await.unwrap();
    let [(_, text)] = entries.as_slice() else {
        panic!("{entries:?}");
    };
    assert!(text.ends_with("**Locale:** changed"), "{text}");
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn lists_and_special_values_are_readable(pool: PgPool) {
    setup(&pool).await;

    store::<TempVoiceSettingsRow>(&pool)
        .update(GUILD, BY, |row| row.persistent_role_ids = vec![1, 2])
        .await
        .unwrap();
    store::<SupportSettingsRow>(&pool)
        .update(GUILD, BY, |row| {
            row.solved_archive_secs = ARCHIVE_NEVER;
            row.solved_tag_id = Some(77);
        })
        .await
        .unwrap();

    let texts: Vec<_> =
        queued(&pool).await.unwrap().into_iter().map(|(_, text)| text).collect();
    let text = texts.join("\n");
    assert!(text.contains("**Persistent roles:** none → <@&1>, <@&2>"), "{text}");
    assert!(
        text.contains("**Archive solved posts after:** 60 seconds → never"),
        "{text}"
    );
    assert!(text.contains("**Solved tag:** set"), "{text}");
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_stale_cache_does_not_undo_another_process(pool: PgPool) {
    setup(&pool).await;
    let (bot, web) =
        (store::<HoneypotSettingsRow>(&pool), store::<HoneypotSettingsRow>(&pool));
    bot.update(GUILD, BY, |row| row.points = 1).await.unwrap();
    web.update(GUILD, BY, |row| row.channel_id = Some(71)).await.unwrap();
    queued(&pool).await.unwrap();

    let saved = bot.update(GUILD, BY, |row| row.points = 3).await.unwrap();

    assert_eq!((saved.points, saved.channel_id), (3, Some(71)));
    let entries = queued(&pool).await.unwrap();
    assert_eq!(entries.len(), 1);
    assert!(
        entries[0].1.ends_with("\n\n**Infraction points per hit:** 1 → 3"),
        "{}",
        entries[0].1
    );
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn saves_at_the_same_time_all_count(pool: PgPool) {
    setup(&pool).await;
    let mut saves = JoinSet::new();
    for _ in 0..4 {
        let store = store::<HoneypotSettingsRow>(&pool);
        saves.spawn(async move {
            store.update_unlogged(GUILD, |row| row.purge_seconds += 1).await
        });
    }
    while let Some(save) = saves.join_next().await {
        save.unwrap().unwrap();
    }

    let row = HoneypotSettingsRow::select(&mut pool.acquire().await.unwrap(), GUILD)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.purge_seconds, HoneypotSettingsRow::DEFAULT_PURGE_SECONDS + 4);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_change_is_told_where_single_events_of_its_logs_go(pool: PgPool) {
    setup(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let picks = [
        (Event::AutomodDeleted, 71),
        (Event::MessagesPinned, 72),
        (Event::TicketsClosed, 73),
        (Event::SettingsModules, 74),
    ];
    for (event, channel) in picks {
        choose(&mut conn, GUILD, event, Choice::Channel(channel)).await.unwrap();
    }
    let told = async || {
        let tasks = ScheduledTasks::claim_due(&pool, APP, &[LOG_TASK], 10);
        let tasks = tasks.await.unwrap();
        let entries = tasks.iter().map(|task| task.payload::<LogPayload>().unwrap());
        let mut channels: Vec<_> = entries.map(|entry| entry.channel).collect();
        channels.sort_unstable();
        channels
    };

    let logging = store::<LoggingSettingsRow>(&pool);
    logging.update(GUILD, BY, |row| row.skip_bots = true).await.unwrap();
    assert_eq!(told().await, [70, 71, 72]);

    let honeypot = store::<HoneypotSettingsRow>(&pool);
    honeypot.update(GUILD, BY, |row| row.points = 1).await.unwrap();
    assert_eq!(told().await, [70]);

    let modules = ModuleStore::new(pool.clone());
    let music = find("music").unwrap();
    modules.switch(GUILD, Slot::Zayden, music, false, BY).await.unwrap();
    assert_eq!(told().await, [74]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn a_module_switch_is_logged_when_it_changes_something(pool: PgPool) {
    setup(&pool).await;
    let modules = ModuleStore::new(pool.clone());
    let music = find("music").unwrap();
    let switch = async |slot, on| {
        modules.switch(GUILD, slot, music, on, BY).await.unwrap();
        assert_eq!(
            modules.states(GUILD, slot).await.unwrap().get("music"),
            Some(&on)
        );
        queued(&pool).await.unwrap()
    };
    let entry = |title: &str, more: &str| {
        let text = format!("**By:** <@5> (`5`)\n**Module:** Music{more}");
        (title.to_owned(), text)
    };

    // Without a row the module is on.
    assert_eq!(switch(Slot::Zayden, true).await, []);
    let off = entry("Module switched off", "");
    assert_eq!(switch(Slot::Zayden, false).await, [off]);
    assert_eq!(switch(Slot::Zayden, false).await, []);
    let on = entry("Module switched on", "");
    assert_eq!(switch(Slot::Zayden, true).await, [on]);
    let maria = entry("Module switched off", "\n**Bot:** Maria");
    assert_eq!(switch(Slot::Maria, false).await, [maria]);
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn an_area_without_a_store_names_its_channel_and_the_other_bot(pool: PgPool) {
    setup(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let area = Area::new("Counting").slot(Slot::Maria).channel(71);
    let role = Shown::role(Some(72));
    let lines =
        [added(&role), removed(format_args!("filter {}", Shown::code("a`b\n")))];

    area.log(&mut conn, GUILD, BY, &lines).await.unwrap();
    assert_eq!(queued(&pool).await.unwrap(), [(
        "Settings changed".to_owned(),
        "**By:** <@5> (`5`)\n**Settings:** Counting\n**Channel:** <#71>\n\
         **Bot:** Maria\n\n**Added:** <@&72>\n**Removed:** filter `ab`"
            .to_owned()
    )]);

    area.slot(Slot::Zayden).log(&mut conn, GUILD, BY, &[added(role)]).await.unwrap();
    let own = queued(&pool).await.unwrap();
    assert!(!own[0].1.contains("Bot"), "{own:?}");

    area.log(&mut conn, GUILD, BY, &[]).await.unwrap();
    assert_eq!(queued(&pool).await.unwrap(), [], "nothing changed");
}
