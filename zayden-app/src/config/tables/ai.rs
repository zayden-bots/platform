use sqlx::PgConnection;

use crate::config::SettingsRow;
use crate::config::shown::{Field, Shown};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AiSettingsRow {
    pub guild_id: i64,
    pub enabled: bool,
    pub channel_id: Option<i64>,
}

impl AiSettingsRow {
    #[must_use]
    pub fn responds_in(&self, channel_id: i64) -> bool {
        self.enabled && self.channel_id.is_none_or(|only| only == channel_id)
    }
}

impl SettingsRow for AiSettingsRow {
    const LABEL: &'static str = "AI chat";
    const TABLE: &'static str = "ai_settings";

    fn empty(guild_id: i64) -> Self {
        Self { guild_id, enabled: false, channel_id: None }
    }

    fn shown(&self) -> Vec<Field> {
        vec![
            ("AI responses", Shown::switch(self.enabled)),
            ("Reply only in", Shown::channel(self.channel_id)),
        ]
    }

    async fn select(
        conn: &mut PgConnection,
        guild_id: i64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            SELECT guild_id, enabled, channel_id
            FROM ai_settings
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
            INSERT INTO ai_settings (guild_id, enabled, channel_id)
            VALUES ($1, $2, $3)
            ON CONFLICT (guild_id) DO UPDATE SET
                enabled = EXCLUDED.enabled,
                channel_id = EXCLUDED.channel_id,
                updated_at = now()
            RETURNING guild_id, enabled, channel_id
            "#,
            self.guild_id,
            self.enabled,
            self.channel_id
        )
        .fetch_one(conn)
        .await
    }
}
