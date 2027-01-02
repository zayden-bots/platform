use sqlx::PgConnection;

use crate::config::SettingsRow;
use crate::config::shown::{Field, Shown};
use crate::mod_log::Source;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct LoggingSettingsRow {
    pub guild_id: i64,
    pub skip_bots: bool,
    pub young_account_days: i32,
    pub ignored_channel_ids: Vec<i64>,
    pub ignored_role_ids: Vec<i64>,
    pub ignored_user_ids: Vec<i64>,
}

impl LoggingSettingsRow {
    pub const DEFAULT_YOUNG_ACCOUNT_DAYS: i32 = 7;
    pub const MAX_IGNORED: usize = 25;
    pub const MAX_YOUNG_ACCOUNT_DAYS: i32 = 365;
}

impl SettingsRow for LoggingSettingsRow {
    const LABEL: &'static str = "Logs";
    const LOGS: &'static [Source] = &[
        Source::ServerDetails,
        Source::Channels,
        Source::Roles,
        Source::Invites,
        Source::Webhooks,
        Source::Emoji,
        Source::Apps,
        Source::Automod,
        Source::Onboarding,
        Source::Members,
        Source::Joins,
        Source::Voice,
        Source::Messages,
    ];
    const TABLE: &'static str = "logging_settings";

    fn empty(guild_id: i64) -> Self {
        Self {
            guild_id,
            skip_bots: false,
            young_account_days: Self::DEFAULT_YOUNG_ACCOUNT_DAYS,
            ignored_channel_ids: Vec::new(),
            ignored_role_ids: Vec::new(),
            ignored_user_ids: Vec::new(),
        }
    }

    fn shown(&self) -> Vec<Field> {
        let bots = if self.skip_bots { "left out" } else { "logged" };
        let young = match self.young_account_days {
            0 => "never".to_owned(),
            1 => "under 1 day old".to_owned(),
            days => format!("under {days} days old"),
        };
        vec![
            ("Actions by other bots", Shown::plain(bots)),
            ("Accounts marked as new", Shown::plain(young)),
            (
                "Channels left out of the voice and messages logs",
                Shown::channels(&self.ignored_channel_ids),
            ),
            (
                "Roles left out of the voice and messages logs",
                Shown::roles(&self.ignored_role_ids),
            ),
            (
                "Members left out of the voice and messages logs",
                Shown::members(&self.ignored_user_ids),
            ),
        ]
    }

    async fn select(
        conn: &mut PgConnection,
        guild_id: i64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            SELECT guild_id, skip_bots, young_account_days, ignored_channel_ids, ignored_role_ids, ignored_user_ids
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
            INSERT INTO logging_settings (guild_id, skip_bots, young_account_days, ignored_channel_ids, ignored_role_ids, ignored_user_ids)
            VALUES ($1, $2, $3, $4, $5, $6)
            ON CONFLICT (guild_id) DO UPDATE SET
                skip_bots = EXCLUDED.skip_bots,
                young_account_days = EXCLUDED.young_account_days,
                ignored_channel_ids = EXCLUDED.ignored_channel_ids,
                ignored_role_ids = EXCLUDED.ignored_role_ids,
                ignored_user_ids = EXCLUDED.ignored_user_ids,
                updated_at = now()
            RETURNING guild_id, skip_bots, young_account_days, ignored_channel_ids, ignored_role_ids, ignored_user_ids
            "#,
            self.guild_id,
            self.skip_bots,
            self.young_account_days,
            &self.ignored_channel_ids,
            &self.ignored_role_ids,
            &self.ignored_user_ids
        )
        .fetch_one(conn)
        .await
    }
}
