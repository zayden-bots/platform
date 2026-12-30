use sqlx::PgConnection;

use crate::config::SettingsRow;
use crate::config::shown::{Field, Shown};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RolesSettingsRow {
    pub guild_id: i64,
    pub artist_role_id: Option<i64>,
    pub sleep_role_id: Option<i64>,
    pub verified_role_id: Option<i64>,
}

impl SettingsRow for RolesSettingsRow {
    const LABEL: &'static str = "Server roles";
    const TABLE: &'static str = "roles_settings";

    fn empty(guild_id: i64) -> Self {
        Self {
            guild_id,
            artist_role_id: None,
            sleep_role_id: None,
            verified_role_id: None,
        }
    }

    fn shown(&self) -> Vec<Field> {
        vec![
            ("Artist role", Shown::role(self.artist_role_id)),
            ("Sleep role", Shown::role(self.sleep_role_id)),
            ("Verified role", Shown::role(self.verified_role_id)),
        ]
    }

    async fn select(
        conn: &mut PgConnection,
        guild_id: i64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            SELECT guild_id, artist_role_id, sleep_role_id, verified_role_id
            FROM roles_settings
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
            INSERT INTO roles_settings (guild_id, artist_role_id, sleep_role_id, verified_role_id)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (guild_id) DO UPDATE SET
                artist_role_id = EXCLUDED.artist_role_id,
                sleep_role_id = EXCLUDED.sleep_role_id,
                verified_role_id = EXCLUDED.verified_role_id,
                updated_at = now()
            RETURNING guild_id, artist_role_id, sleep_role_id, verified_role_id
            "#,
            self.guild_id,
            self.artist_role_id,
            self.sleep_role_id,
            self.verified_role_id
        )
        .fetch_one(conn)
        .await
    }
}
