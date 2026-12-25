use jiff::SignedDuration;
use jiff::civil::Date;
use sqlx::{PgConnection, PgPool};

use crate::applications::Slot;
use crate::stats::{Bump, Merged};

/// How long a raw row is kept.
pub const KEEP: SignedDuration = SignedDuration::from_hours(90 * 24);

/// Adds to today's sums without a log row, for stats a module keeps in its own
/// table.
pub async fn add(
    conn: &mut PgConnection,
    slot: Slot,
    guild: Option<i64>,
    channel: Option<i64>,
    bumps: &[Bump],
) -> sqlx::Result<()> {
    let Some(merged) = Merged::of(bumps) else {
        return Ok(());
    };

    sqlx::query!(
        "INSERT INTO activity_days AS d (guild_id, slot, stat, day, user_id, channel_id, kind, value)
         SELECT $1, $2, b.stat, (now() AT TIME ZONE 'UTC')::date, b.user_id, $3,
                CASE WHEN b.stat = ANY($7) THEN 'max' ELSE 'counter' END, b.amount
         FROM UNNEST($4::text[], $5::bigint[], $6::bigint[]) AS b (stat, user_id, amount)
         ORDER BY b.stat, b.user_id
         ON CONFLICT (guild_id, slot, stat, day, user_id, channel_id) DO UPDATE
         SET value = CASE d.kind WHEN 'max' THEN GREATEST(d.value, EXCLUDED.value) ELSE d.value + EXCLUDED.value END,
             reached_at = CASE WHEN d.kind = 'max' AND EXCLUDED.value <= d.value THEN d.reached_at ELSE EXCLUDED.reached_at END",
        guild.unwrap_or(0),
        slot.as_str(),
        channel.unwrap_or(0),
        &merged.stats,
        &merged.users,
        &merged.amounts,
        &merged.highest
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Deletes raw rows; the daily sums stay.
pub async fn purge(pool: &PgPool, older_than: SignedDuration) -> sqlx::Result<u64> {
    let result = sqlx::query!(
        "DELETE FROM activity_log WHERE at < now() - make_interval(secs => $1)",
        older_than.as_secs_f64()
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// The first day the ledger covers in full; `None` while it holds opening balances
/// only.
pub async fn first_full_day(conn: &mut PgConnection) -> sqlx::Result<Option<Date>> {
    let day = sqlx::query_scalar!(
        r#"SELECT min(day) + 1 AS "day: jiff_sqlx::Date"
           FROM activity_days WHERE day > '-infinity'"#
    )
    .fetch_one(conn)
    .await?;
    Ok(day.map(jiff_sqlx::Date::to_jiff))
}

/// Makes `stat_values` match the ledger, leaving out the stats in `except`; returns
/// the rows changed.
///
/// Call it in a transaction: the lock lasts until that ends.
pub async fn rebuild_stat_values(
    conn: &mut PgConnection,
    except: &[&str],
) -> sqlx::Result<u64> {
    let except: Vec<String> = except.iter().map(|stat| (*stat).to_owned()).collect();

    // Logged writers hold this table until their ledger rows commit: it covers both.
    sqlx::query!("LOCK TABLE stat_values IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *conn)
        .await?;

    let changed = sqlx::query!(
        "WITH first AS (
             SELECT min(day) + 1 AS day FROM activity_days WHERE day > '-infinity'
         ), expected AS (
             SELECT d.stat, d.slot, d.guild_id, d.user_id, p.period, p.bucket,
                    CASE d.kind WHEN 'max' THEN max(d.value) ELSE sum(d.value)::bigint END AS value,
                    CASE d.kind WHEN 'max' THEN (array_agg(d.reached_at ORDER BY d.value DESC, d.reached_at))[1]
                        ELSE max(d.reached_at) END AS reached_at
             FROM activity_days d
             CROSS JOIN LATERAL (
                 VALUES ('all', '-infinity'::date),
                        ('month', CASE WHEN isfinite(d.day) THEN date_trunc('month', d.day)::date END),
                        ('week', CASE WHEN isfinite(d.day) THEN date_trunc('week', d.day)::date END)
             ) AS p (period, bucket)
             WHERE d.stat <> ALL($1)
               AND (p.period = 'all' OR p.bucket >= (SELECT day FROM first))
             GROUP BY d.stat, d.slot, d.guild_id, d.user_id, d.kind, p.period, p.bucket
         ), extra AS (
             DELETE FROM stat_values v
             WHERE (v.period = 'all' OR v.bucket >= (SELECT day FROM first))
               AND NOT EXISTS (
                   SELECT FROM expected e
                   WHERE (e.stat, e.slot, e.period, e.bucket, e.guild_id, e.user_id)
                       = (v.stat, v.slot, v.period, v.bucket, v.guild_id, v.user_id)
               )
             RETURNING 1
         ), fixed AS (
             INSERT INTO stat_values AS v (stat, slot, guild_id, user_id, period, bucket, value, reached_at)
             SELECT stat, slot, guild_id, user_id, period, bucket, value, reached_at FROM expected
             ON CONFLICT (stat, slot, period, bucket, guild_id, user_id) DO UPDATE
             SET value = EXCLUDED.value, reached_at = EXCLUDED.reached_at
             WHERE v.value <> EXCLUDED.value
             RETURNING 1
         )
         SELECT (SELECT count(*) FROM extra) AS extra, (SELECT count(*) FROM fixed) AS fixed",
        &except
    )
    .fetch_one(conn)
    .await?;
    Ok((changed.extra.unwrap_or(0) + changed.fixed.unwrap_or(0)).unsigned_abs())
}
