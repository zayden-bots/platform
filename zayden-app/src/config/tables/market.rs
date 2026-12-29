use std::collections::BTreeMap;

use sqlx::PgPool;
use sqlx::types::Json;

use crate::config::SettingsRow;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MarketSettingsRow {
    pub guild_id: i64,
    pub forum_id: Option<i64>,
    pub trader_role_id: Option<i64>,
    pub panel_thread_id: Option<i64>,
    pub report_role_id: Option<i64>,
    /// Days in the server before a member may post or show interest.
    pub min_member_days: i16,
    pub daily_posts: i16,
    pub trial_mode: bool,
    pub tags: Json<BTreeMap<String, i64>>,
}

impl MarketSettingsRow {
    pub const DEFAULT_DAILY_POSTS: i16 = 3;
    pub const DEFAULT_MIN_MEMBER_DAYS: i16 = 30;
    pub const MAX_DAILY_POSTS: i16 = 20;
    pub const MAX_MIN_MEMBER_DAYS: i16 = 365;

    #[must_use]
    pub fn parse_min_member_days(input: &str) -> i16 {
        input
            .trim()
            .parse::<i16>()
            .unwrap_or(Self::DEFAULT_MIN_MEMBER_DAYS)
            .clamp(0, Self::MAX_MIN_MEMBER_DAYS)
    }

    #[must_use]
    pub fn parse_daily_posts(input: &str) -> i16 {
        input
            .trim()
            .parse::<i16>()
            .unwrap_or(Self::DEFAULT_DAILY_POSTS)
            .clamp(1, Self::MAX_DAILY_POSTS)
    }
}

impl SettingsRow for MarketSettingsRow {
    const TABLE: &'static str = "market_settings";

    fn empty(guild_id: i64) -> Self {
        Self {
            guild_id,
            forum_id: None,
            trader_role_id: None,
            panel_thread_id: None,
            report_role_id: None,
            min_member_days: Self::DEFAULT_MIN_MEMBER_DAYS,
            daily_posts: Self::DEFAULT_DAILY_POSTS,
            trial_mode: true,
            tags: Json(BTreeMap::new()),
        }
    }

    async fn select(
        pool: &PgPool,
        guild_id: i64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            SELECT guild_id, forum_id, trader_role_id, panel_thread_id,
                   report_role_id, min_member_days, daily_posts, trial_mode,
                   tags AS "tags: _"
            FROM market_settings
            WHERE guild_id = $1
            "#,
            guild_id
        )
        .fetch_optional(pool)
        .await
    }

    async fn upsert(&self, pool: &PgPool) -> Result<Self, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            INSERT INTO market_settings
                (guild_id, forum_id, trader_role_id, panel_thread_id,
                 report_role_id, min_member_days, daily_posts, trial_mode, tags)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            ON CONFLICT (guild_id) DO UPDATE SET
                forum_id = EXCLUDED.forum_id,
                trader_role_id = EXCLUDED.trader_role_id,
                panel_thread_id = EXCLUDED.panel_thread_id,
                report_role_id = EXCLUDED.report_role_id,
                min_member_days = EXCLUDED.min_member_days,
                daily_posts = EXCLUDED.daily_posts,
                trial_mode = EXCLUDED.trial_mode,
                tags = EXCLUDED.tags,
                updated_at = now()
            RETURNING guild_id, forum_id, trader_role_id, panel_thread_id,
                      report_role_id, min_member_days, daily_posts, trial_mode,
                      tags AS "tags: _"
            "#,
            self.guild_id,
            self.forum_id,
            self.trader_role_id,
            self.panel_thread_id,
            self.report_role_id,
            self.min_member_days,
            self.daily_posts,
            self.trial_mode,
            Json(&self.tags.0) as _
        )
        .fetch_one(pool)
        .await
    }
}
