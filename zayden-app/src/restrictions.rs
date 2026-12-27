use std::collections::HashSet;

use jiff::Timestamp;
use jiff_sqlx::ToSqlx;
use sqlx::{Connection, PgConnection, PgExecutor, PgPool};

use crate::parents::ensure_guild;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// Coins from or to another member.
    Transfer,
    Xp,
    /// Being named on a board or winning one.
    Leaderboard,
    Suggestion,
    /// Posting in the marketplace, showing interest and confirming a trade.
    Trade,
}

impl Action {
    pub const ALL: [Self; 5] =
        [Self::Transfer, Self::Xp, Self::Leaderboard, Self::Suggestion, Self::Trade];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Transfer => "transfer",
            Self::Xp => "xp",
            Self::Leaderboard => "leaderboard",
            Self::Suggestion => "suggestion",
            Self::Trade => "trade",
        }
    }

    #[must_use]
    pub fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.as_str() == key)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct NewRestriction<'a> {
    pub guild: i64,
    pub user: i64,
    pub action: Action,
    pub by: i64,
    pub reason: Option<&'a str>,
    /// `None` lasts until a moderator lifts it.
    pub until: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restriction {
    pub action: Action,
    pub by: i64,
    pub reason: Option<String>,
    pub until: Option<Timestamp>,
}

/// Replaces an earlier restriction of the same action.
#[expect(
    trivial_casts,
    reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because TIMESTAMPTZ has no built-in jiff mapping"
)]
pub async fn restrict(
    conn: &mut PgConnection,
    new: &NewRestriction<'_>,
) -> sqlx::Result<()> {
    let mut tx = conn.begin().await?;
    ensure_guild(&mut *tx, new.guild).await?;
    sqlx::query!(
        "INSERT INTO member_restrictions
             (guild_id, user_id, action, restricted_by, reason, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (guild_id, user_id, action) DO UPDATE
         SET restricted_by = EXCLUDED.restricted_by, reason = EXCLUDED.reason,
             created_at = now(), expires_at = EXCLUDED.expires_at",
        new.guild,
        new.user,
        new.action.as_str(),
        new.by,
        new.reason,
        new.until.map(ToSqlx::to_sqlx) as Option<jiff_sqlx::Timestamp>
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// `false` when the member wasn't restricted.
pub async fn lift(
    executor: impl PgExecutor<'_>,
    guild: i64,
    user: i64,
    action: Action,
) -> sqlx::Result<bool> {
    let active = sqlx::query_scalar!(
        r#"DELETE FROM member_restrictions
           WHERE guild_id = $1 AND user_id = $2 AND action = $3
           RETURNING expires_at IS NULL OR expires_at > now() AS "active!""#,
        guild,
        user,
        action.as_str()
    )
    .fetch_optional(executor)
    .await?;
    Ok(active.unwrap_or(false))
}

/// Callers refuse the action on an error, so a failing database lifts nothing.
pub async fn is_restricted(
    executor: impl PgExecutor<'_>,
    guild: i64,
    user: i64,
    action: Action,
) -> sqlx::Result<bool> {
    Ok(!among(executor, guild, &[user], action).await?.is_empty())
}

/// Which of `users` are restricted.
pub async fn among(
    executor: impl PgExecutor<'_>,
    guild: i64,
    users: &[i64],
    action: Action,
) -> sqlx::Result<HashSet<i64>> {
    let found = sqlx::query_scalar!(
        "SELECT user_id FROM member_restrictions
         WHERE guild_id = $1 AND user_id = ANY($2) AND action = $3
             AND (expires_at IS NULL OR expires_at > now())",
        guild,
        users,
        action.as_str()
    )
    .fetch_all(executor)
    .await?;
    Ok(found.into_iter().collect())
}

/// Everything the member is restricted from, oldest first.
pub async fn of_member(
    executor: impl PgExecutor<'_>,
    guild: i64,
    user: i64,
) -> sqlx::Result<Vec<Restriction>> {
    let rows = sqlx::query!(
        r#"SELECT action, restricted_by, reason,
                  expires_at AS "expires_at: jiff_sqlx::Timestamp"
           FROM member_restrictions
           WHERE guild_id = $1 AND user_id = $2
               AND (expires_at IS NULL OR expires_at > now())
           ORDER BY created_at, action"#,
        guild,
        user
    )
    .fetch_all(executor)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            Some(Restriction {
                action: Action::parse(&row.action)?,
                by: row.restricted_by,
                reason: row.reason,
                until: row.expires_at.map(jiff_sqlx::Timestamp::to_jiff),
            })
        })
        .collect())
}

/// Deletes the ones that have ended.
pub async fn purge(pool: &PgPool) -> sqlx::Result<u64> {
    let result =
        sqlx::query!("DELETE FROM member_restrictions WHERE expires_at <= now()")
            .execute(pool)
            .await?;
    Ok(result.rows_affected())
}
