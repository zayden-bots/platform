use sqlx::PgPool;

use crate::config::SettingsRow;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ModerationSettingsRow {
    pub guild_id: i64,
    /// Lifting a ban clears the member's points at once instead of 1 a day.
    pub reset_lifted_bans: bool,
}

impl SettingsRow for ModerationSettingsRow {
    const TABLE: &'static str = "moderation_settings";

    fn empty(guild_id: i64) -> Self {
        Self { guild_id, reset_lifted_bans: false }
    }

    async fn select(
        pool: &PgPool,
        guild_id: i64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            SELECT guild_id, reset_lifted_bans
            FROM moderation_settings
            WHERE guild_id = $1
            "#,
            guild_id
        )
        .fetch_optional(pool)
        .await
    }

    async fn upsert(&self, pool: &PgPool) -> Result<Self, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            INSERT INTO moderation_settings (guild_id, reset_lifted_bans)
            VALUES ($1, $2)
            ON CONFLICT (guild_id) DO UPDATE SET
                reset_lifted_bans = EXCLUDED.reset_lifted_bans,
                updated_at = now()
            RETURNING guild_id, reset_lifted_bans
            "#,
            self.guild_id,
            self.reset_lifted_bans
        )
        .fetch_one(pool)
        .await
    }
}
