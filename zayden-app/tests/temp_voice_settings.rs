use sqlx::PgPool;
use tokio::sync::broadcast;
use zayden_app::config::tables::TempVoiceSettingsRow;
use zayden_app::config::{SettingsRow, SettingsStore};

const GUILD: i64 = 7;

#[sqlx::test(migrator = "schema::MIGRATOR")]
async fn persistent_roles_survive_saving_the_channels(
    pool: PgPool,
) -> sqlx::Result<()> {
    let (events, _rx) = broadcast::channel(16);
    let store = SettingsStore::<TempVoiceSettingsRow>::new(pool.clone(), events);

    let untouched = store.get(GUILD).await?;
    assert_eq!(untouched.persistent_role_ids, Vec::<i64>::new());

    store
        .update_unlogged(GUILD, |row| row.persistent_role_ids = vec![200, 201])
        .await?;
    store.update_unlogged(GUILD, |row| row.temp_voice_category = Some(102)).await?;

    let row =
        TempVoiceSettingsRow::select(&mut pool.acquire().await.unwrap(), GUILD)
            .await?
            .unwrap();
    assert_eq!(row.persistent_role_ids, [200, 201]);
    assert_eq!(row.temp_voice_category, Some(102));

    Ok(())
}
