use std::collections::BTreeMap;

use sqlx::PgPool;
use sqlx::types::Json;
use tokio::sync::broadcast;
use zayden_app::config::{MarketSettingsRow, SettingsRow, SettingsStore};

const GUILD: i64 = 7;

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn saved_settings_match_the_defaults_and_keep_tags(
    pool: PgPool,
) -> sqlx::Result<()> {
    let (events, _rx) = broadcast::channel(16);
    let store = SettingsStore::<MarketSettingsRow>::new(pool.clone(), events);
    let tags = BTreeMap::from([
        ("sell".to_owned(), 200),
        ("region:europe".to_owned(), i64::MAX),
    ]);

    store.update_unlogged(GUILD, |row| row.forum_id = Some(100)).await?;
    store.update_unlogged(GUILD, |row| row.report_role_id = Some(300)).await?;
    store.update_unlogged(GUILD, |row| row.tags = Json(tags.clone())).await?;

    let row = MarketSettingsRow::select(&mut pool.acquire().await.unwrap(), GUILD)
        .await?
        .unwrap();
    assert_eq!((row.forum_id, row.report_role_id), (Some(100), Some(300)));
    assert_eq!(row.tags.0, tags);
    assert_eq!((row.min_member_days, row.daily_posts), (30, 3));
    assert!(row.trial_mode, "nothing is removed until staff say so");
    Ok(())
}

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn the_table_defaults_match_an_empty_row(pool: PgPool) -> sqlx::Result<()> {
    sqlx::query!("INSERT INTO guilds (id) VALUES ($1)", GUILD)
        .execute(&pool)
        .await?;
    sqlx::query!("INSERT INTO market_settings (guild_id) VALUES ($1)", GUILD)
        .execute(&pool)
        .await?;

    let stored =
        MarketSettingsRow::select(&mut pool.acquire().await.unwrap(), GUILD)
            .await?
            .unwrap();
    let empty = MarketSettingsRow::empty(GUILD);
    assert_eq!(format!("{stored:?}"), format!("{empty:?}"));
    Ok(())
}

#[test]
fn numbers_stay_in_range() {
    for (input, days, posts) in
        [("7", 7, 7), ("0", 0, 1), ("-3", 0, 1), ("9999", 365, 20), ("many", 30, 3)]
    {
        assert_eq!(MarketSettingsRow::parse_min_member_days(input), days, "{input}");
        assert_eq!(MarketSettingsRow::parse_daily_posts(input), posts, "{input}");
    }
}
