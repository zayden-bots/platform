use sqlx::PgConnection;

use crate::config::SettingsRow;
use crate::config::shown::Field;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TicketSettingsRow {
    pub guild_id: i64,
    pub thread_id: i32,
}

impl SettingsRow for TicketSettingsRow {
    const LABEL: &'static str = "Tickets";
    const TABLE: &'static str = "ticket_settings";

    fn empty(guild_id: i64) -> Self {
        Self { guild_id, thread_id: 0 }
    }

    /// Its only column is a counter.
    fn shown(&self) -> Vec<Field> {
        Vec::new()
    }

    async fn select(
        conn: &mut PgConnection,
        guild_id: i64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            SELECT guild_id, thread_id
            FROM ticket_settings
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
            INSERT INTO ticket_settings (guild_id, thread_id)
            VALUES ($1, $2)
            ON CONFLICT (guild_id) DO UPDATE SET
                thread_id = EXCLUDED.thread_id,
                updated_at = now()
            RETURNING guild_id, thread_id
            "#,
            self.guild_id,
            self.thread_id
        )
        .fetch_one(conn)
        .await
    }
}
