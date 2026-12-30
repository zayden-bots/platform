use sqlx::PgConnection;

use crate::config::SettingsRow;
use crate::config::shown::{Field, Shown};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FamilySettingsRow {
    pub guild_id: i64,
    pub max_partners: i32,
}

impl SettingsRow for FamilySettingsRow {
    const LABEL: &'static str = "Family";
    const TABLE: &'static str = "family_settings";

    fn empty(guild_id: i64) -> Self {
        Self { guild_id, max_partners: 1 }
    }

    fn shown(&self) -> Vec<Field> {
        vec![("Max partners", Shown::plain(self.max_partners))]
    }

    async fn select(
        conn: &mut PgConnection,
        guild_id: i64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            SELECT guild_id, max_partners
            FROM family_settings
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
            INSERT INTO family_settings (guild_id, max_partners)
            VALUES ($1, $2)
            ON CONFLICT (guild_id) DO UPDATE SET
                max_partners = EXCLUDED.max_partners,
                updated_at = now()
            RETURNING guild_id, max_partners
            "#,
            self.guild_id,
            self.max_partners
        )
        .fetch_one(conn)
        .await
    }
}
