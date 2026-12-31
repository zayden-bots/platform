use sqlx::{PgConnection, PgExecutor, PgPool};

use super::DeliveryStore;
use crate::config::{Area, Shown, changes};
use crate::mod_log::Editor;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryKind {
    Youtube,
    Patreon,
    DeadlockPatch,
    DeadlockSummary,
    DeadlockSquad,
}

impl DeliveryKind {
    const fn area(self) -> Area {
        Area::new(match self {
            Self::Youtube => "YouTube",
            Self::Patreon => "Patreon",
            Self::DeadlockPatch | Self::DeadlockSummary | Self::DeadlockSquad => {
                "Deadlock"
            },
        })
    }

    const fn poster_label(self) -> &'static str {
        match self {
            Self::Youtube | Self::Patreon => "Posted by",
            Self::DeadlockPatch => "Patch notes posted by",
            Self::DeadlockSummary => "Match summaries posted by",
            Self::DeadlockSquad => "Squad posts posted by",
        }
    }
}

async fn poster(
    conn: &mut PgConnection,
    application_id: Option<i64>,
) -> sqlx::Result<Shown> {
    let Some(id) = application_id else {
        return Ok(Shown::plain("this server's bot"));
    };
    let bot = sqlx::query_scalar!(
        "SELECT bot_user_id FROM applications WHERE application_id = $1",
        id
    )
    .fetch_optional(conn)
    .await?;
    Ok(Shown::members(bot.as_slice()))
}

impl DeliveryStore {
    pub async fn bound_application(
        executor: impl PgExecutor<'_>,
        kind: DeliveryKind,
        guild_id: i64,
    ) -> sqlx::Result<Option<i64>> {
        let bound = match kind {
            DeliveryKind::Youtube => {
                sqlx::query_scalar!(
                    "SELECT delivery_application_id FROM youtube_announce
                     WHERE guild_id = $1",
                    guild_id,
                )
                .fetch_optional(executor)
                .await?
            },
            DeliveryKind::Patreon => {
                sqlx::query_scalar!(
                    "SELECT delivery_application_id FROM patreon_announce
                     WHERE guild_id = $1",
                    guild_id,
                )
                .fetch_optional(executor)
                .await?
            },
            DeliveryKind::DeadlockPatch => {
                sqlx::query_scalar!(
                    "SELECT delivery_application_id FROM deadlock_patch_announce
                     WHERE guild_id = $1",
                    guild_id,
                )
                .fetch_optional(executor)
                .await?
            },
            DeliveryKind::DeadlockSummary => {
                sqlx::query_scalar!(
                    "SELECT delivery_application_id FROM deadlock_summary_channel
                     WHERE guild_id = $1",
                    guild_id,
                )
                .fetch_optional(executor)
                .await?
            },
            DeliveryKind::DeadlockSquad => {
                sqlx::query_scalar!(
                    "SELECT delivery_application_id FROM deadlock_squad_channel
                     WHERE guild_id = $1",
                    guild_id,
                )
                .fetch_optional(executor)
                .await?
            },
        };

        Ok(bound.flatten())
    }

    pub async fn bind_application(
        pool: &PgPool,
        kind: DeliveryKind,
        guild_id: i64,
        application_id: Option<i64>,
        by: Editor,
    ) -> sqlx::Result<bool> {
        let area = kind.area();
        let mut tx = pool.begin().await?;
        area.lock(&mut tx, guild_id).await?;
        let old = Self::bound_application(&mut *tx, kind, guild_id).await?;
        let result = match kind {
            DeliveryKind::Youtube => {
                sqlx::query!(
                    "UPDATE youtube_announce SET delivery_application_id = $2
                     WHERE guild_id = $1
                       AND delivery_application_id IS DISTINCT FROM $2",
                    guild_id,
                    application_id,
                )
                .execute(&mut *tx)
                .await?
            },
            DeliveryKind::Patreon => {
                sqlx::query!(
                    "UPDATE patreon_announce SET delivery_application_id = $2
                     WHERE guild_id = $1
                       AND delivery_application_id IS DISTINCT FROM $2",
                    guild_id,
                    application_id,
                )
                .execute(&mut *tx)
                .await?
            },
            DeliveryKind::DeadlockPatch => {
                sqlx::query!(
                    "UPDATE deadlock_patch_announce SET delivery_application_id = $2
                     WHERE guild_id = $1
                       AND delivery_application_id IS DISTINCT FROM $2",
                    guild_id,
                    application_id,
                )
                .execute(&mut *tx)
                .await?
            },
            DeliveryKind::DeadlockSummary => {
                sqlx::query!(
                    "UPDATE deadlock_summary_channel SET delivery_application_id = $2
                     WHERE guild_id = $1
                       AND delivery_application_id IS DISTINCT FROM $2",
                    guild_id,
                    application_id,
                )
                .execute(&mut *tx)
                .await?
            },
            DeliveryKind::DeadlockSquad => {
                sqlx::query!(
                    "UPDATE deadlock_squad_channel SET delivery_application_id = $2
                     WHERE guild_id = $1
                       AND delivery_application_id IS DISTINCT FROM $2",
                    guild_id,
                    application_id,
                )
                .execute(&mut *tx)
                .await?
            },
        };

        let changed = result.rows_affected() > 0;
        if changed {
            let label = kind.poster_label();
            let old = poster(&mut tx, old).await?;
            let new = poster(&mut tx, application_id).await?;
            let lines = changes(&[(label, old)], &[(label, new)]);
            area.log(&mut tx, guild_id, by, &lines).await?;
        }
        tx.commit().await?;

        Ok(changed)
    }

    pub async fn effective_application(
        pool: &PgPool,
        guild_id: i64,
        bound: Option<i64>,
    ) -> sqlx::Result<Option<i64>> {
        sqlx::query_scalar!(
            "SELECT delivery_application($1, $2) AS application_id",
            guild_id,
            bound,
        )
        .fetch_one(pool)
        .await
    }
}
