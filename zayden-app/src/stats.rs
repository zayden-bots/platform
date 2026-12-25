use std::collections::BTreeMap;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ToSpan};
use jiff_sqlx::ToSqlx;
use sqlx::{PgConnection, PgPool};

use crate::applications::Slot;

/// Writes that began just before a period ended may still be committing.
const CLOSE_GRACE: SignedDuration = SignedDuration::from_secs(30);
const MAX_CATCH_UP: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatKind {
    /// Amounts add up.
    Counter,
    /// The highest amount stays.
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatDef {
    pub key: &'static str,
    pub kind: StatKind,
}

impl StatDef {
    #[must_use]
    pub const fn counter(key: &'static str) -> Self {
        Self { key, kind: StatKind::Counter }
    }

    #[must_use]
    pub const fn max(key: &'static str) -> Self {
        Self { key, kind: StatKind::Max }
    }
}

/// ISO weeks and calendar months, in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatPeriod {
    All,
    Week,
    Month,
}

impl StatPeriod {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Week => "week",
            Self::Month => "month",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        [Self::All, Self::Week, Self::Month]
            .into_iter()
            .find(|period| period.as_str() == value)
    }

    /// The first day of the period that contains `now`; `None` for all time.
    #[must_use]
    pub fn start(self, now: Timestamp) -> Option<Date> {
        let today = now.to_zoned_datetime(TimeZone::UTC).date();
        match self {
            Self::All => None,
            Self::Week => {
                let days = i64::from(today.weekday().to_monday_zero_offset());
                today.checked_sub(days.days()).ok()
            },
            Self::Month => Some(today.first_of_month()),
        }
    }

    fn previous(self, start: Date) -> Option<Date> {
        match self {
            Self::All => None,
            Self::Week => start.checked_sub(1.week()).ok(),
            Self::Month => start.checked_sub(1.month()).ok(),
        }
    }

    /// Closed periods after `last`, oldest first, at most four; only the latest when
    /// `last` is `None`.
    #[must_use]
    pub fn closed_since(self, last: Option<Date>, now: Timestamp) -> Vec<Date> {
        let settled = now.checked_sub(CLOSE_GRACE).unwrap_or(now);
        let latest = self.start(settled).and_then(|start| self.previous(start));
        let most = if last.is_some() { MAX_CATCH_UP } else { 1 };

        let mut closed: Vec<Date> =
            std::iter::successors(latest, |start| self.previous(*start))
                .take_while(|start| last.is_none_or(|last| *start > last))
                .take(most)
                .collect();
        closed.reverse();
        closed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bump {
    pub user: i64,
    pub stat: StatDef,
    pub amount: i64,
}

/// A member's all-time value after a bump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatTotal {
    pub user: i64,
    pub stat: String,
    pub value: i64,
}

/// One entry per stat and user, as columns for `UNNEST`.
pub(crate) struct Merged {
    pub(crate) stats: Vec<String>,
    pub(crate) users: Vec<i64>,
    pub(crate) amounts: Vec<i64>,
    /// The stats that keep the highest amount.
    pub(crate) highest: Vec<String>,
}

impl Merged {
    /// Amounts of 0 or less are left out; `None` when nothing remains.
    pub(crate) fn of(bumps: &[Bump]) -> Option<Self> {
        let mut merged: BTreeMap<(&'static str, i64), (StatKind, i64)> =
            BTreeMap::new();
        for bump in bumps.iter().filter(|bump| bump.amount > 0) {
            merged
                .entry((bump.stat.key, bump.user))
                .and_modify(|(kind, amount)| {
                    *amount = match kind {
                        StatKind::Counter => amount.saturating_add(bump.amount),
                        StatKind::Max => (*amount).max(bump.amount),
                    };
                })
                .or_insert((bump.stat.kind, bump.amount));
        }
        if merged.is_empty() {
            return None;
        }

        let mut stats = Vec::with_capacity(merged.len());
        let mut users = Vec::with_capacity(merged.len());
        let mut amounts = Vec::with_capacity(merged.len());
        let mut highest = Vec::new();
        for ((stat, user), (kind, amount)) in merged {
            stats.push(stat.to_owned());
            users.push(user);
            amounts.push(amount);
            if kind == StatKind::Max {
                highest.push(stat.to_owned());
            }
        }
        Some(Self { stats, users, amounts, highest })
    }
}

/// Adds to the ledger and to the all-time, week and month values at once.
pub async fn bump(
    conn: &mut PgConnection,
    slot: Slot,
    guild: Option<i64>,
    key: &str,
    bumps: &[Bump],
) -> sqlx::Result<Vec<StatTotal>> {
    bump_at(conn, slot, guild, key, bumps, Timestamp::now()).await
}

#[expect(
    trivial_casts,
    reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because DATE and TIMESTAMPTZ have no built-in jiff mapping"
)]
pub async fn bump_at(
    conn: &mut PgConnection,
    slot: Slot,
    guild: Option<i64>,
    key: &str,
    bumps: &[Bump],
    at: Timestamp,
) -> sqlx::Result<Vec<StatTotal>> {
    let Some(merged) = Merged::of(bumps) else {
        return Ok(Vec::new());
    };
    let day = at.to_zoned_datetime(TimeZone::UTC).date();
    let week = StatPeriod::Week.start(at).unwrap_or(Date::MIN);
    let month = StatPeriod::Month.start(at).unwrap_or(Date::MIN);

    let rows = sqlx::query!(
        r#"WITH logged AS (
               INSERT INTO activity_log (guild_id, slot, user_id, stat, key, kind, amount, at)
               SELECT $2, $1, b.user_id, b.stat, $3,
                      CASE WHEN b.stat = ANY($8) THEN 'max' ELSE 'counter' END, b.amount, $4
               FROM UNNEST($5::text[], $6::bigint[], $7::bigint[]) AS b (stat, user_id, amount)
               ORDER BY b.stat, b.user_id
               ON CONFLICT DO NOTHING
               RETURNING stat, user_id, kind, amount
           ), summed AS (
               INSERT INTO activity_days AS d (guild_id, slot, stat, day, user_id, kind, value, reached_at)
               SELECT $2, $1, stat, $9::date, user_id, kind, amount, $4 FROM logged ORDER BY stat, user_id
               ON CONFLICT (guild_id, slot, stat, day, user_id, channel_id) DO UPDATE
               SET value = CASE d.kind WHEN 'max' THEN GREATEST(d.value, EXCLUDED.value) ELSE d.value + EXCLUDED.value END,
                   reached_at = CASE WHEN d.kind = 'max' AND EXCLUDED.value <= d.value THEN d.reached_at ELSE EXCLUDED.reached_at END
           ), bumped AS (
               INSERT INTO stat_values AS v (stat, slot, guild_id, user_id, period, bucket, value, reached_at)
               SELECT l.stat, $1, $2, l.user_id, p.period, p.bucket, l.amount, $4
               FROM logged l
               CROSS JOIN (VALUES ('all', '-infinity'::date), ('month', $10::date), ('week', $11::date)) AS p (period, bucket)
               ORDER BY l.stat, l.user_id, p.period
               ON CONFLICT (stat, slot, period, bucket, guild_id, user_id) DO UPDATE
               SET value = CASE WHEN v.stat = ANY($8) THEN GREATEST(v.value, EXCLUDED.value) ELSE v.value + EXCLUDED.value END,
                   reached_at = CASE WHEN v.stat = ANY($8) AND EXCLUDED.value <= v.value THEN v.reached_at ELSE EXCLUDED.reached_at END
               RETURNING v.stat, v.user_id, v.period, v.value
           )
           SELECT stat AS "stat!", user_id AS "user_id!", value AS "value!" FROM bumped WHERE period = 'all' ORDER BY stat, user_id"#,
        slot.as_str(),
        guild.unwrap_or(0),
        key,
        at.to_sqlx() as jiff_sqlx::Timestamp,
        &merged.stats,
        &merged.users,
        &merged.amounts,
        &merged.highest,
        day.to_sqlx() as jiff_sqlx::Date,
        month.to_sqlx() as jiff_sqlx::Date,
        week.to_sqlx() as jiff_sqlx::Date
    )
    .fetch_all(conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| StatTotal { user: row.user_id, stat: row.stat, value: row.value })
        .collect())
}

/// Several stats of one kind read as one value: counters add up, and the highest of
/// the maxima counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatQuery<'a> {
    pub slot: Slot,
    /// `None` reads every guild.
    pub guild: Option<i64>,
    pub stats: &'a [StatDef],
    pub period: StatPeriod,
    /// The first day of a period; `None` for the running one.
    pub start: Option<Date>,
}

impl StatQuery<'_> {
    fn keys(&self) -> Vec<String> {
        self.stats.iter().map(|stat| stat.key.to_owned()).collect()
    }

    fn is_max(&self) -> bool {
        self.stats.iter().any(|stat| stat.kind == StatKind::Max)
    }

    /// `None` for all time.
    fn bucket(&self) -> Option<Date> {
        match self.period {
            StatPeriod::All => None,
            StatPeriod::Week | StatPeriod::Month => {
                self.start.or_else(|| self.period.start(Timestamp::now()))
            },
        }
    }
}

/// Highest first; whoever reached a value first ranks first among equals.
#[expect(
    trivial_casts,
    reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because DATE has no built-in jiff mapping"
)]
pub async fn page(
    pool: &PgPool,
    q: &StatQuery<'_>,
    limit: i64,
    offset: i64,
) -> sqlx::Result<Vec<(i64, i64)>> {
    let rows = sqlx::query!(
        r#"SELECT user_id AS "user_id!", value AS "value!" FROM (
               SELECT user_id,
                      CASE WHEN $6 THEN max(value) ELSE sum(value)::bigint END AS value,
                      max(reached_at) AS reached_at
               FROM stat_values
               WHERE stat = ANY($1) AND slot = $2 AND period = $3
                 AND bucket = COALESCE($4::date, '-infinity'::date)
                 AND ($5::bigint IS NULL OR guild_id = $5)
               GROUP BY user_id
           ) ranked
           ORDER BY value DESC, reached_at, user_id
           LIMIT $7 OFFSET $8"#,
        &q.keys(),
        q.slot.as_str(),
        q.period.as_str(),
        q.bucket().map(Date::to_sqlx) as Option<jiff_sqlx::Date>,
        q.guild,
        q.is_max(),
        limit,
        offset
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|row| (row.user_id, row.value)).collect())
}

/// 1-based position in the order of `page`.
#[expect(
    trivial_casts,
    reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because DATE has no built-in jiff mapping"
)]
pub async fn rank(
    pool: &PgPool,
    q: &StatQuery<'_>,
    user: i64,
) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar!(
        r#"SELECT position AS "position!" FROM (
               SELECT user_id,
                      ROW_NUMBER() OVER (ORDER BY value DESC, reached_at, user_id) AS position
               FROM (
                   SELECT user_id,
                          CASE WHEN $6 THEN max(value) ELSE sum(value)::bigint END AS value,
                          max(reached_at) AS reached_at
                   FROM stat_values
                   WHERE stat = ANY($1) AND slot = $2 AND period = $3
                     AND bucket = COALESCE($4::date, '-infinity'::date)
                     AND ($5::bigint IS NULL OR guild_id = $5)
                   GROUP BY user_id
               ) totals
           ) ranked WHERE user_id = $7"#,
        &q.keys(),
        q.slot.as_str(),
        q.period.as_str(),
        q.bucket().map(Date::to_sqlx) as Option<jiff_sqlx::Date>,
        q.guild,
        q.is_max(),
        user
    )
    .fetch_optional(pool)
    .await
}

/// The values of `users`; those without one are missing from the result.
#[expect(
    trivial_casts,
    reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because DATE has no built-in jiff mapping"
)]
pub async fn values(
    pool: &PgPool,
    q: &StatQuery<'_>,
    users: &[i64],
) -> sqlx::Result<Vec<(i64, i64)>> {
    let rows = sqlx::query!(
        r#"SELECT user_id,
                  CASE WHEN $6 THEN max(value) ELSE sum(value)::bigint END AS "value!"
           FROM stat_values
           WHERE stat = ANY($1) AND slot = $2 AND period = $3
             AND bucket = COALESCE($4::date, '-infinity'::date)
             AND ($5::bigint IS NULL OR guild_id = $5)
             AND user_id = ANY($7)
           GROUP BY user_id"#,
        &q.keys(),
        q.slot.as_str(),
        q.period.as_str(),
        q.bucket().map(Date::to_sqlx) as Option<jiff_sqlx::Date>,
        q.guild,
        q.is_max(),
        users
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|row| (row.user_id, row.value)).collect())
}

/// A member's all-time value in one guild; 0 without one.
pub async fn total(
    conn: &mut PgConnection,
    slot: Slot,
    guild: i64,
    stat: &str,
    user: i64,
) -> sqlx::Result<i64> {
    let value = sqlx::query_scalar!(
        "SELECT value FROM stat_values
         WHERE stat = $1 AND slot = $2 AND period = 'all'
           AND bucket = '-infinity'::date AND guild_id = $3 AND user_id = $4",
        stat,
        slot.as_str(),
        guild,
        user
    )
    .fetch_optional(conn)
    .await?;
    Ok(value.unwrap_or(0))
}

/// Members whose all-time value is at least `min`, by user id, after `after`.
pub async fn at_least(
    conn: &mut PgConnection,
    slot: Slot,
    guild: i64,
    stat: &str,
    min: i64,
    after: i64,
    limit: i64,
) -> sqlx::Result<Vec<(i64, i64)>> {
    let rows = sqlx::query!(
        "SELECT user_id, value FROM stat_values
         WHERE stat = $1 AND slot = $2 AND period = 'all'
           AND bucket = '-infinity'::date AND guild_id = $3
           AND value >= $4 AND user_id > $5
         ORDER BY user_id
         LIMIT $6",
        stat,
        slot.as_str(),
        guild,
        min,
        after,
        limit
    )
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().map(|row| (row.user_id, row.value)).collect())
}
