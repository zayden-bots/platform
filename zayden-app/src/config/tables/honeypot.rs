use sqlx::PgConnection;

use crate::config::SettingsRow;
use crate::config::shown::{Field, Shown};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct HoneypotSettingsRow {
    pub guild_id: i64,
    pub channel_id: Option<i64>,
    pub exempt_admins: bool,
    pub exempt_role_id: Option<i64>,
    pub purge_seconds: i32,
    /// Infraction points per hit.
    pub points: i32,
}

impl HoneypotSettingsRow {
    pub const DEFAULT_POINTS: i32 = 2;
    pub const DEFAULT_PURGE_SECONDS: i32 = 24 * 60 * 60;
    pub const MAX_POINTS: i32 = 5;
    pub const MAX_PURGE_SECONDS: i32 = 7 * 24 * 60 * 60;

    #[must_use]
    pub fn parse_purge_seconds(input: &str) -> i32 {
        input
            .trim()
            .parse::<i32>()
            .unwrap_or(Self::DEFAULT_PURGE_SECONDS)
            .clamp(0, Self::MAX_PURGE_SECONDS)
    }

    #[must_use]
    pub fn parse_points(input: &str) -> i32 {
        input
            .trim()
            .parse::<i32>()
            .unwrap_or(Self::DEFAULT_POINTS)
            .clamp(0, Self::MAX_POINTS)
    }

    #[must_use]
    pub fn purge_seconds_u32(&self) -> u32 {
        u32::try_from(self.purge_seconds.clamp(0, Self::MAX_PURGE_SECONDS))
            .unwrap_or(0)
    }
}

impl SettingsRow for HoneypotSettingsRow {
    const LABEL: &'static str = "Honeypot";
    const TABLE: &'static str = "honeypot_settings";

    fn empty(guild_id: i64) -> Self {
        Self {
            guild_id,
            channel_id: None,
            exempt_admins: false,
            exempt_role_id: None,
            purge_seconds: Self::DEFAULT_PURGE_SECONDS,
            points: Self::DEFAULT_POINTS,
        }
    }

    fn shown(&self) -> Vec<Field> {
        vec![
            ("Honeypot channel", Shown::channel(self.channel_id)),
            ("Purge window", Shown::seconds(self.purge_seconds)),
            ("Infraction points per hit", Shown::plain(self.points)),
            ("Exempt admins", Shown::switch(self.exempt_admins)),
            ("Exempt role", Shown::role(self.exempt_role_id)),
        ]
    }

    async fn select(
        conn: &mut PgConnection,
        guild_id: i64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            SELECT guild_id, channel_id, exempt_admins, exempt_role_id,
                   purge_seconds, points
            FROM honeypot_settings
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
            INSERT INTO honeypot_settings
                (guild_id, channel_id, exempt_admins, exempt_role_id,
                 purge_seconds, points)
            VALUES ($1, $2, $3, $4, $5, $6)
            ON CONFLICT (guild_id) DO UPDATE SET
                channel_id = EXCLUDED.channel_id,
                exempt_admins = EXCLUDED.exempt_admins,
                exempt_role_id = EXCLUDED.exempt_role_id,
                purge_seconds = EXCLUDED.purge_seconds,
                points = EXCLUDED.points,
                updated_at = now()
            RETURNING guild_id, channel_id, exempt_admins, exempt_role_id,
                      purge_seconds, points
            "#,
            self.guild_id,
            self.channel_id,
            self.exempt_admins,
            self.exempt_role_id,
            self.purge_seconds,
            self.points
        )
        .fetch_one(conn)
        .await
    }
}
