use sqlx::PgConnection;

use crate::config::SettingsRow;
use crate::config::shown::{Field, Shown};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ChannelsSettingsRow {
    pub guild_id: i64,
    pub rules_channel_id: Option<i64>,
    pub general_channel_id: Option<i64>,
    pub spoiler_channel_id: Option<i64>,
}

impl SettingsRow for ChannelsSettingsRow {
    const LABEL: &'static str = "Server channels";
    const TABLE: &'static str = "channels_settings";

    fn empty(guild_id: i64) -> Self {
        Self {
            guild_id,
            rules_channel_id: None,
            general_channel_id: None,
            spoiler_channel_id: None,
        }
    }

    fn shown(&self) -> Vec<Field> {
        vec![
            ("Rules channel", Shown::channel(self.rules_channel_id)),
            ("General channel", Shown::channel(self.general_channel_id)),
            ("Spoiler channel", Shown::channel(self.spoiler_channel_id)),
        ]
    }

    async fn select(
        conn: &mut PgConnection,
        guild_id: i64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            SELECT guild_id, rules_channel_id, general_channel_id, spoiler_channel_id
            FROM channels_settings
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
            INSERT INTO channels_settings (guild_id, rules_channel_id, general_channel_id, spoiler_channel_id)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (guild_id) DO UPDATE SET
                rules_channel_id = EXCLUDED.rules_channel_id,
                general_channel_id = EXCLUDED.general_channel_id,
                spoiler_channel_id = EXCLUDED.spoiler_channel_id,
                updated_at = now()
            RETURNING guild_id, rules_channel_id, general_channel_id, spoiler_channel_id
            "#,
            self.guild_id,
            self.rules_channel_id,
            self.general_channel_id,
            self.spoiler_channel_id
        )
        .fetch_one(conn)
        .await
    }
}
