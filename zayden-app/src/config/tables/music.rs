use sqlx::PgConnection;

use crate::config::SettingsRow;
use crate::config::shown::{Field, Shown};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MusicSettingsRow {
    pub guild_id: i64,
    pub dj_role_id: Option<i64>,
    pub default_volume: i16,
    pub auto_disconnect_secs: i32,
    pub stay_connected: bool,
    pub autoplay: bool,
    pub announce_now_playing: bool,
    pub announce_channel_id: Option<i64>,
}

impl MusicSettingsRow {
    pub const DEFAULT_AUTO_DISCONNECT_SECS: i32 = 120;
    pub const MAX_AUTO_DISCONNECT_SECS: i32 = 600;

    #[must_use]
    pub fn parse_auto_disconnect_secs(input: &str) -> i32 {
        input
            .trim()
            .parse::<i32>()
            .unwrap_or(Self::DEFAULT_AUTO_DISCONNECT_SECS)
            .clamp(0, Self::MAX_AUTO_DISCONNECT_SECS)
    }
}

impl SettingsRow for MusicSettingsRow {
    const LABEL: &'static str = "Music";
    const TABLE: &'static str = "music_settings";

    fn empty(guild_id: i64) -> Self {
        Self {
            guild_id,
            dj_role_id: None,
            default_volume: 100,
            auto_disconnect_secs: Self::DEFAULT_AUTO_DISCONNECT_SECS,
            stay_connected: false,
            autoplay: false,
            announce_now_playing: true,
            announce_channel_id: None,
        }
    }

    fn shown(&self) -> Vec<Field> {
        vec![
            ("DJ role", Shown::role(self.dj_role_id)),
            (
                "Default volume",
                Shown::plain(format_args!("{}%", self.default_volume)),
            ),
            ("Auto-disconnect", Shown::seconds(self.auto_disconnect_secs)),
            ("24/7", Shown::switch(self.stay_connected)),
            ("Autoplay", Shown::switch(self.autoplay)),
            ("Announce now playing", Shown::switch(self.announce_now_playing)),
            ("Announce channel", Shown::channel(self.announce_channel_id)),
        ]
    }

    async fn select(
        conn: &mut PgConnection,
        guild_id: i64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            SELECT
                guild_id,
                dj_role_id,
                default_volume,
                auto_disconnect_secs,
                stay_connected,
                autoplay,
                announce_now_playing,
                announce_channel_id
            FROM music_settings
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
            INSERT INTO music_settings (
                guild_id, dj_role_id, default_volume, auto_disconnect_secs,
                stay_connected, autoplay, announce_now_playing, announce_channel_id
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            ON CONFLICT (guild_id) DO UPDATE SET
                dj_role_id = EXCLUDED.dj_role_id,
                default_volume = EXCLUDED.default_volume,
                auto_disconnect_secs = EXCLUDED.auto_disconnect_secs,
                stay_connected = EXCLUDED.stay_connected,
                autoplay = EXCLUDED.autoplay,
                announce_now_playing = EXCLUDED.announce_now_playing,
                announce_channel_id = EXCLUDED.announce_channel_id,
                updated_at = now()
            RETURNING
                guild_id,
                dj_role_id,
                default_volume,
                auto_disconnect_secs,
                stay_connected,
                autoplay,
                announce_now_playing,
                announce_channel_id
            "#,
            self.guild_id,
            self.dj_role_id,
            self.default_volume,
            self.auto_disconnect_secs,
            self.stay_connected,
            self.autoplay,
            self.announce_now_playing,
            self.announce_channel_id
        )
        .fetch_one(conn)
        .await
    }
}
