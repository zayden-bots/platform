use sqlx::PgConnection;

use crate::config::SettingsRow;
use crate::config::shown::{Field, Shown};
use crate::mod_log::Source;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct LoggingSettingsRow {
    pub guild_id: i64,
    pub skip_bots: bool,
}

impl SettingsRow for LoggingSettingsRow {
    const LABEL: &'static str = "Logs";
    // So nobody can hide what a bot does by leaving bots out for a moment.
    const LOGS: &'static [Source] =
        &[Source::Settings, Source::Server, Source::Members];
    const TABLE: &'static str = "logging_settings";

    fn empty(guild_id: i64) -> Self {
        Self { guild_id, skip_bots: false }
    }

    fn shown(&self) -> Vec<Field> {
        let bots = if self.skip_bots { "left out" } else { "logged" };
        vec![("Actions by other bots", Shown::plain(bots))]
    }

    async fn select(
        conn: &mut PgConnection,
        guild_id: i64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            SELECT guild_id, skip_bots
            FROM logging_settings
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
            INSERT INTO logging_settings (guild_id, skip_bots)
            VALUES ($1, $2)
            ON CONFLICT (guild_id) DO UPDATE SET
                skip_bots = EXCLUDED.skip_bots,
                updated_at = now()
            RETURNING guild_id, skip_bots
            "#,
            self.guild_id,
            self.skip_bots
        )
        .fetch_one(conn)
        .await
    }
}
