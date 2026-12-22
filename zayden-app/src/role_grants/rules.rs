use jiff::Timestamp;
use jiff_sqlx::ToSqlx;
use sqlx::{Connection, PgConnection};

use super::{RuleRef, Source, backlog, queue_at, queue_slots};
use crate::applications::Slot;

pub(super) async fn insert_grants(
    conn: &mut PgConnection,
    rule: RuleRef<'_>,
    role: i64,
    users: &[i64],
) -> sqlx::Result<u64> {
    let result = sqlx::query!(
        "INSERT INTO role_grants (guild_id, user_id, role_id, slot, source, rule)
         SELECT $1, u.user_id, $2, $3, $4, $5
         FROM UNNEST($6::bigint[]) AS u (user_id)
         ORDER BY u.user_id
         ON CONFLICT DO NOTHING",
        rule.guild,
        role,
        rule.slot.as_str(),
        rule.source.as_str(),
        rule.rule,
        users
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// Gives `role` to `users` for this rule and leaves its other holders alone.
pub async fn add(
    conn: &mut PgConnection,
    rule: RuleRef<'_>,
    role: i64,
    users: &[i64],
) -> sqlx::Result<u64> {
    let added = insert_grants(conn, rule, role, users).await?;
    if added > 0 {
        queue_at(conn, rule.guild, rule.slot, Timestamp::now()).await?;
    }
    Ok(added)
}

/// Makes `users` the only holders of this rule, all with `role`.
pub async fn set_holders(
    conn: &mut PgConnection,
    rule: RuleRef<'_>,
    role: i64,
    users: &[i64],
) -> sqlx::Result<u64> {
    sqlx::query_scalar!(
        r#"SELECT 1 AS "locked!" FROM pg_advisory_xact_lock(
            hashtextextended(concat_ws(':', 'role_rule', $1::bigint, $2::text, $3::text, $4::text), 0))"#,
        rule.guild,
        rule.slot.as_str(),
        rule.source.as_str(),
        rule.rule
    )
    .fetch_one(&mut *conn)
    .await?;

    let gone = sqlx::query!(
        r#"WITH gone AS (
               DELETE FROM role_grants
               WHERE guild_id = $1 AND slot = $2 AND source = $3 AND rule = $4
                 AND NOT (role_id = $5 AND user_id = ANY($6))
               RETURNING user_id, role_id
           )
           SELECT (SELECT count(*) FROM gone) AS "count!",
                  ARRAY(SELECT DISTINCT p.slot FROM role_placements p
                        JOIN gone g USING (user_id, role_id)
                        WHERE p.guild_id = $1) AS "slots!: Vec<String>""#,
        rule.guild,
        rule.slot.as_str(),
        rule.source.as_str(),
        rule.rule,
        role,
        users
    )
    .fetch_one(&mut *conn)
    .await?;

    let added = insert_grants(conn, rule, role, users).await?;
    let mut slots = gone.slots;
    if added > 0 {
        slots.push(rule.slot.as_str().to_owned());
    }
    queue_slots(conn, rule.guild, &slots).await?;
    Ok(added + gone.count.unsigned_abs())
}

/// Ends the rule for every holder.
pub async fn release(
    conn: &mut PgConnection,
    rule: RuleRef<'_>,
) -> sqlx::Result<u64> {
    let gone = sqlx::query!(
        r#"WITH gone AS (
               DELETE FROM role_grants
               WHERE guild_id = $1 AND slot = $2 AND source = $3 AND rule = $4
               RETURNING user_id, role_id
           )
           SELECT (SELECT count(*) FROM gone) AS "count!",
                  ARRAY(SELECT DISTINCT p.slot FROM role_placements p
                        JOIN gone g USING (user_id, role_id)
                        WHERE p.guild_id = $1) AS "slots!: Vec<String>""#,
        rule.guild,
        rule.slot.as_str(),
        rule.source.as_str(),
        rule.rule
    )
    .fetch_one(&mut *conn)
    .await?;
    queue_slots(conn, rule.guild, &gone.slots).await?;
    Ok(gone.count.unsigned_abs())
}

/// Ends several rules of one source for one member.
pub async fn release_member(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
    source: Source,
    rules: &[String],
    user: i64,
) -> sqlx::Result<u64> {
    if rules.is_empty() {
        return Ok(0);
    }
    let gone = sqlx::query!(
        r#"WITH gone AS (
               DELETE FROM role_grants
               WHERE guild_id = $1 AND user_id = $2 AND slot = $3 AND source = $4
                 AND rule = ANY($5)
               RETURNING user_id, role_id
           )
           SELECT (SELECT count(*) FROM gone) AS "count!",
                  ARRAY(SELECT DISTINCT p.slot FROM role_placements p
                        JOIN gone g USING (user_id, role_id)
                        WHERE p.guild_id = $1) AS "slots!: Vec<String>""#,
        guild,
        user,
        slot.as_str(),
        source.as_str(),
        rules
    )
    .fetch_one(&mut *conn)
    .await?;
    queue_slots(conn, guild, &gone.slots).await?;
    Ok(gone.count.unsigned_abs())
}

/// Forgets what was done for a member before `joined_at`: Discord drops every role
/// of a member who leaves.
#[expect(
    trivial_casts,
    reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because TIMESTAMPTZ has no built-in jiff mapping"
)]
pub async fn member_joined(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
    user: i64,
    joined_at: Timestamp,
) -> sqlx::Result<()> {
    let mut tx = conn.begin().await?;

    let ended: Vec<String> = Source::ALL
        .into_iter()
        .filter(|source| !source.returns_on_rejoin())
        .map(|source| source.as_str().to_owned())
        .collect();
    sqlx::query!(
        "DELETE FROM role_grants
         WHERE guild_id = $1 AND user_id = $2 AND slot = $3 AND source = ANY($4)
           AND granted_at < $5",
        guild,
        user,
        slot.as_str(),
        &ended,
        joined_at.to_sqlx() as jiff_sqlx::Timestamp
    )
    .execute(&mut *tx)
    .await?;

    let forgotten = sqlx::query!(
        "DELETE FROM role_placements
         WHERE guild_id = $1 AND user_id = $2 AND slot = $3 AND changed_at < $4",
        guild,
        user,
        slot.as_str(),
        joined_at.to_sqlx() as jiff_sqlx::Timestamp
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();

    if forgotten > 0 {
        let slots = sqlx::query_scalar!(
            "SELECT DISTINCT slot FROM role_grants
             WHERE guild_id = $1 AND user_id = $2",
            guild,
            user
        )
        .fetch_all(&mut *tx)
        .await?;
        queue_slots(&mut tx, guild, &slots).await?;
    }
    tx.commit().await
}

/// Gives refused changes another chance, and queues a run when anything is due.
pub async fn retry_refused(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
) -> sqlx::Result<()> {
    let mut tx = conn.begin().await?;

    sqlx::query!(
        "DELETE FROM role_placements
         WHERE guild_id = $1 AND slot = $2 AND state = 'add_refused'",
        guild,
        slot.as_str()
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE role_placements SET state = 'placed', changed_at = now()
         WHERE guild_id = $1 AND slot = $2 AND state = 'remove_refused'",
        guild,
        slot.as_str()
    )
    .execute(&mut *tx)
    .await?;

    let backlog = backlog(&mut tx, guild, slot).await?;
    if backlog.changes || backlog.in_flight {
        queue_at(&mut tx, guild, slot, Timestamp::now()).await?;
    }
    tx.commit().await
}
