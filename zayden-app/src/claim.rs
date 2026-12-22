use jiff::Timestamp;
use jiff::civil::Date;
use jiff_sqlx::ToSqlx;
use sqlx::PgConnection;

use crate::stats::StatPeriod;

/// Records that a rule settled a period; `false` when it already had. Call it in the
/// payout's transaction, so a rollback gives the period back.
#[expect(
    trivial_casts,
    reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because DATE has no built-in jiff mapping"
)]
pub async fn claim(
    conn: &mut PgConnection,
    rule: &str,
    period_start: Date,
) -> sqlx::Result<bool> {
    let result = sqlx::query!(
        "INSERT INTO period_claims (rule, period_start) VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
        rule,
        period_start.to_sqlx() as jiff_sqlx::Date
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// Closed periods the rule has not settled, oldest first. A rule that never settled
/// one starts with the last closed period.
pub async fn unclaimed(
    conn: &mut PgConnection,
    rule: &str,
    period: StatPeriod,
    now: Timestamp,
) -> sqlx::Result<Vec<Date>> {
    let last = sqlx::query_scalar!(
        r#"SELECT max(period_start) AS "last: jiff_sqlx::Date"
           FROM period_claims WHERE rule = $1"#,
        rule
    )
    .fetch_one(conn)
    .await?;
    Ok(period.closed_since(last.map(jiff_sqlx::Date::to_jiff), now))
}
