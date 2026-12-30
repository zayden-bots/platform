use sqlx::PgConnection;

use crate::config::SettingsRow;
use crate::config::shown::{Field, Shown};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FaqSettingsRow {
    pub guild_id: i64,
    pub enabled: bool,
    pub auto_triage: bool,
    pub auto_generate: bool,
    pub wiki_url: Option<String>,
    pub wiki_api_key: Option<String>,
    pub wiki_locale: String,
    pub max_results: i32,
    pub answer_max_tokens: i32,
    pub answer_temperature: f32,
}

impl SettingsRow for FaqSettingsRow {
    const LABEL: &'static str = "Wiki FAQ";
    const TABLE: &'static str = "faq_settings";

    fn empty(guild_id: i64) -> Self {
        Self {
            guild_id,
            enabled: false,
            auto_triage: false,
            auto_generate: false,
            wiki_url: None,
            wiki_api_key: None,
            wiki_locale: String::from("en"),
            max_results: 5,
            answer_max_tokens: 500,
            answer_temperature: 0.2,
        }
    }

    fn shown(&self) -> Vec<Field> {
        vec![
            ("Wiki FAQ", Shown::switch(self.enabled)),
            ("Triage new tickets", Shown::switch(self.auto_triage)),
            (
                "Write FAQ articles from solved tickets",
                Shown::switch(self.auto_generate),
            ),
            ("Wiki URL", Shown::hidden(self.wiki_url.as_deref())),
            ("Wiki API key", Shown::hidden(self.wiki_api_key.as_deref())),
            ("Locale", Shown::code(&self.wiki_locale)),
            ("Search results to consider", Shown::plain(self.max_results)),
            ("Answer length (max tokens)", Shown::plain(self.answer_max_tokens)),
            ("Answer temperature", Shown::plain(self.answer_temperature)),
        ]
    }

    async fn select(
        conn: &mut PgConnection,
        guild_id: i64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as!(
            Self,
            r#"
            SELECT guild_id, enabled, auto_triage, auto_generate, wiki_url,
                   wiki_api_key, wiki_locale, max_results, answer_max_tokens,
                   answer_temperature
            FROM faq_settings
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
            INSERT INTO faq_settings (guild_id, enabled, auto_triage, auto_generate,
                                      wiki_url, wiki_api_key, wiki_locale,
                                      max_results, answer_max_tokens,
                                      answer_temperature)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            ON CONFLICT (guild_id) DO UPDATE SET
                enabled = EXCLUDED.enabled,
                auto_triage = EXCLUDED.auto_triage,
                auto_generate = EXCLUDED.auto_generate,
                wiki_url = EXCLUDED.wiki_url,
                wiki_api_key = EXCLUDED.wiki_api_key,
                wiki_locale = EXCLUDED.wiki_locale,
                max_results = EXCLUDED.max_results,
                answer_max_tokens = EXCLUDED.answer_max_tokens,
                answer_temperature = EXCLUDED.answer_temperature,
                updated_at = now()
            RETURNING guild_id, enabled, auto_triage, auto_generate, wiki_url,
                      wiki_api_key, wiki_locale, max_results, answer_max_tokens,
                      answer_temperature
            "#,
            self.guild_id,
            self.enabled,
            self.auto_triage,
            self.auto_generate,
            self.wiki_url.as_deref(),
            self.wiki_api_key.as_deref(),
            self.wiki_locale,
            self.max_results,
            self.answer_max_tokens,
            self.answer_temperature
        )
        .fetch_one(conn)
        .await
    }
}
