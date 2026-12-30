use sqlx::PgConnection;

use crate::config::SettingsRow;
use crate::config::shown::{Field, Shown};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ModerationSettingsRow {
    pub guild_id: i64,
    /// Lifting a ban clears the member's points at once instead of 1 a day.
    pub reset_lifted_bans: bool,
}

impl SettingsRow for ModerationSettingsRow {
    const LABEL: &'static str = "Moderation";
    const TABLE: &'static str = "moderation_settings";

    fn empty(guild_id: i64) -> Self {
        Self { guild_id, reset_lifted_bans: false }
    }

    fn shown(&self) -> Vec<Field> {
        let points = if self.reset_lifted_bans {
            "go to 0 at once"
        } else {
            "drop by 1 a day"
        };
        vec![("Points after a lifted ban", Shown::plain(points))]
    }

    async fn select(
        conn: &mut PgConnection,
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
        .fetch_optional(conn)
        .await
    }

    async fn upsert(&self, conn: &mut PgConnection) -> Result<Self, sqlx::Error> {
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
        .fetch_one(conn)
        .await
    }
}
