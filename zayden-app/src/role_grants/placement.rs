use jiff::{SignedDuration, Timestamp};
use jiff_sqlx::ToSqlx;
use sqlx::{PgConnection, PgPool};

use super::rules::insert_grants;
use super::{
    Backlog,
    CUT_OFF,
    Change,
    ChangeKind,
    Claim,
    Note,
    Outcome,
    RuleRef,
    queue_at,
    queue_slots,
    reason,
};
use crate::applications::Slot;

/// Drops rows that no longer describe anything; run before `pending`.
pub async fn tidy(pool: &PgPool, guild: i64, slot: Slot) -> sqlx::Result<()> {
    sqlx::query!(
        "DELETE FROM role_placements p
         WHERE p.guild_id = $1 AND p.slot = $2 AND p.state IN ('found', 'add_refused')
           AND NOT EXISTS (
               SELECT 1 FROM role_grants g
               WHERE g.guild_id = p.guild_id AND g.user_id = p.user_id
                 AND g.role_id = p.role_id)",
        guild,
        slot.as_str()
    )
    .execute(pool)
    .await?;
    sqlx::query!(
        "UPDATE role_placements p SET state = 'placed', changed_at = now()
         WHERE p.guild_id = $1 AND p.slot = $2 AND p.state = 'remove_refused'
           AND EXISTS (
               SELECT 1 FROM role_grants g
               WHERE g.guild_id = p.guild_id AND g.user_id = p.user_id
                 AND g.role_id = p.role_id)",
        guild,
        slot.as_str()
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// What still differs between the grants and Discord; removals come first.
pub async fn pending(
    pool: &PgPool,
    guild: i64,
    slot: Slot,
    limit: i64,
) -> sqlx::Result<Vec<Change>> {
    let rows = sqlx::query!(
        r#"SELECT user_id AS "user_id!", role_id AS "role_id!", kind AS "kind!", source
           FROM (
               SELECT p.user_id, p.role_id, 'resume' AS kind, NULL AS source, 0 AS turn
               FROM role_placements p
               WHERE p.guild_id = $1 AND p.slot = $2
                 AND p.state IN ('adding', 'removing')
                 AND p.changed_at < now() - make_interval(secs => $4)
               UNION ALL
               SELECT p.user_id, p.role_id, 'remove', NULL, 1
               FROM role_placements p
               WHERE p.guild_id = $1 AND p.slot = $2 AND p.state = 'placed'
                 AND NOT EXISTS (
                     SELECT 1 FROM role_grants g
                     WHERE g.guild_id = p.guild_id AND g.user_id = p.user_id
                       AND g.role_id = p.role_id)
               UNION ALL
               SELECT g.user_id, g.role_id, 'add', min(g.source), 2
               FROM role_grants g
               WHERE g.guild_id = $1 AND g.slot = $2
                 AND NOT EXISTS (
                     SELECT 1 FROM role_placements p
                     WHERE p.guild_id = g.guild_id AND p.user_id = g.user_id
                       AND p.role_id = g.role_id)
               GROUP BY g.user_id, g.role_id
           ) c
           ORDER BY turn, user_id, role_id
           LIMIT $3"#,
        guild,
        slot.as_str(),
        limit,
        CUT_OFF.as_secs_f64()
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| Change {
            user: row.user_id,
            role: row.role_id,
            kind: match row.kind.as_str() {
                "resume" => ChangeKind::Resume,
                "remove" => ChangeKind::Remove,
                _ => ChangeKind::Add,
            },
            reason: reason(row.source.as_deref()),
        })
        .collect())
}

pub async fn backlog(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
) -> sqlx::Result<Backlog> {
    sqlx::query_as!(
        Backlog,
        r#"SELECT (EXISTS (
                      SELECT 1 FROM role_placements p
                      WHERE p.guild_id = $1 AND p.slot = $2 AND p.state = 'placed'
                        AND NOT EXISTS (
                            SELECT 1 FROM role_grants g
                            WHERE g.guild_id = p.guild_id AND g.user_id = p.user_id
                              AND g.role_id = p.role_id))
                  OR EXISTS (
                      SELECT 1 FROM role_grants g
                      WHERE g.guild_id = $1 AND g.slot = $2
                        AND NOT EXISTS (
                            SELECT 1 FROM role_placements p
                            WHERE p.guild_id = g.guild_id AND p.user_id = g.user_id
                              AND p.role_id = g.role_id))) AS "changes!",
                  EXISTS (
                      SELECT 1 FROM role_placements
                      WHERE guild_id = $1 AND slot = $2
                        AND state IN ('adding', 'removing')) AS "in_flight!""#,
        guild,
        slot.as_str()
    )
    .fetch_one(conn)
    .await
}

/// Records why a granted role needed no change on Discord.
pub async fn note(
    pool: &PgPool,
    guild: i64,
    slot: Slot,
    user: i64,
    role: i64,
    note: Note,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO role_placements (guild_id, user_id, role_id, slot, state)
         SELECT $1, $2, $3, $4, $5
         WHERE EXISTS (
             SELECT 1 FROM role_grants
             WHERE guild_id = $1 AND user_id = $2 AND role_id = $3)
         ON CONFLICT DO NOTHING",
        guild,
        user,
        role,
        slot.as_str(),
        note.as_str()
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The caller has checked that the member does not have the role.
pub async fn claim_add(
    pool: &PgPool,
    guild: i64,
    slot: Slot,
    user: i64,
    role: i64,
) -> sqlx::Result<Option<Claim>> {
    let stamp = sqlx::query_scalar!(
        r#"INSERT INTO role_placements (guild_id, user_id, role_id, slot, state)
           SELECT $1, $2, $3, $4, 'adding'
           WHERE EXISTS (
               SELECT 1 FROM role_grants
               WHERE guild_id = $1 AND user_id = $2 AND role_id = $3)
           ON CONFLICT DO NOTHING
           RETURNING changed_at AS "changed_at: jiff_sqlx::Timestamp""#,
        guild,
        user,
        role,
        slot.as_str()
    )
    .fetch_optional(pool)
    .await?;
    Ok(stamp.map(|stamp| Claim { guild, slot, user, role, stamp: stamp.to_jiff() }))
}

pub async fn claim_remove(
    pool: &PgPool,
    guild: i64,
    slot: Slot,
    user: i64,
    role: i64,
) -> sqlx::Result<Option<Claim>> {
    let stamp = sqlx::query_scalar!(
        r#"UPDATE role_placements SET state = 'removing', changed_at = now()
           WHERE guild_id = $1 AND user_id = $2 AND role_id = $3 AND slot = $4
             AND state = 'placed'
             AND NOT EXISTS (
                 SELECT 1 FROM role_grants
                 WHERE guild_id = $1 AND user_id = $2 AND role_id = $3)
           RETURNING changed_at AS "changed_at: jiff_sqlx::Timestamp""#,
        guild,
        user,
        role,
        slot.as_str()
    )
    .fetch_optional(pool)
    .await?;
    Ok(stamp.map(|stamp| Claim { guild, slot, user, role, stamp: stamp.to_jiff() }))
}

/// Takes over a change that was cut off; the flag is whether the role is wanted.
pub async fn claim_resume(
    pool: &PgPool,
    guild: i64,
    slot: Slot,
    user: i64,
    role: i64,
) -> sqlx::Result<Option<(Claim, bool)>> {
    let row = sqlx::query!(
        r#"UPDATE role_placements
           SET changed_at = now(),
               state = CASE WHEN EXISTS (
                   SELECT 1 FROM role_grants
                   WHERE guild_id = $1 AND user_id = $2 AND role_id = $3)
                   THEN 'adding' ELSE 'removing' END
           WHERE guild_id = $1 AND user_id = $2 AND role_id = $3 AND slot = $4
             AND state IN ('adding', 'removing')
             AND changed_at < now() - make_interval(secs => $5)
           RETURNING changed_at AS "changed_at: jiff_sqlx::Timestamp",
                     state = 'adding' AS "wanted!""#,
        guild,
        user,
        role,
        slot.as_str(),
        CUT_OFF.as_secs_f64()
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| {
        let stamp = row.changed_at.to_jiff();
        (Claim { guild, slot, user, role, stamp }, row.wanted)
    }))
}

/// Records what Discord answered. Queues a run when the grants changed meanwhile.
#[expect(
    trivial_casts,
    reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because TIMESTAMPTZ has no built-in jiff mapping"
)]
pub async fn settle(
    pool: &PgPool,
    claim: &Claim,
    outcome: Outcome,
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;

    let state = match outcome {
        Outcome::Placed => Some("placed"),
        Outcome::AddRefused => Some("add_refused"),
        Outcome::RemoveRefused => Some("remove_refused"),
        Outcome::Removed => None,
    };
    let settled = if let Some(state) = state {
        sqlx::query!(
            "UPDATE role_placements SET state = $5
             WHERE guild_id = $1 AND user_id = $2 AND role_id = $3 AND changed_at = $4
               AND state IN ('adding', 'removing')",
            claim.guild,
            claim.user,
            claim.role,
            claim.stamp.to_sqlx() as jiff_sqlx::Timestamp,
            state
        )
        .execute(&mut *tx)
        .await?
    } else {
        sqlx::query!(
            "DELETE FROM role_placements
             WHERE guild_id = $1 AND user_id = $2 AND role_id = $3 AND changed_at = $4
               AND state IN ('adding', 'removing')",
            claim.guild,
            claim.user,
            claim.role,
            claim.stamp.to_sqlx() as jiff_sqlx::Timestamp
        )
        .execute(&mut *tx)
        .await?
    };

    if settled.rows_affected() > 0 {
        let wanted_by = sqlx::query_scalar!(
            "SELECT DISTINCT slot FROM role_grants
             WHERE guild_id = $1 AND user_id = $2 AND role_id = $3",
            claim.guild,
            claim.user,
            claim.role
        )
        .fetch_all(&mut *tx)
        .await?;
        match outcome {
            Outcome::Placed if wanted_by.is_empty() => {
                queue_at(&mut tx, claim.guild, claim.slot, Timestamp::now()).await?;
            },
            Outcome::Removed => {
                queue_slots(&mut tx, claim.guild, &wanted_by).await?;
            },
            Outcome::Placed | Outcome::AddRefused | Outcome::RemoveRefused => {},
        }
    }
    tx.commit().await
}

fn after_cut_off() -> Timestamp {
    Timestamp::now()
        .checked_add(CUT_OFF + SignedDuration::from_secs(5))
        .unwrap_or(Timestamp::MAX)
}

/// Records the grant and claims the role for a caller that changes Discord itself
/// and has checked that the member does not have it.
///
/// `None` when another change is under way; a queued run finishes the job.
pub async fn begin_add(
    pool: &PgPool,
    rule: RuleRef<'_>,
    role: i64,
    user: i64,
) -> sqlx::Result<Option<Claim>> {
    let mut tx = pool.begin().await?;
    insert_grants(&mut tx, rule, role, &[user]).await?;

    let stamp = sqlx::query_scalar!(
        r#"INSERT INTO role_placements AS p (guild_id, user_id, role_id, slot, state)
           VALUES ($1, $2, $3, $4, 'adding')
           ON CONFLICT (guild_id, user_id, role_id) DO UPDATE
           SET state = 'adding', slot = EXCLUDED.slot, changed_at = now()
           WHERE p.state NOT IN ('adding', 'removing')
              OR p.changed_at < now() - make_interval(secs => $5)
           RETURNING changed_at AS "changed_at: jiff_sqlx::Timestamp""#,
        rule.guild,
        user,
        role,
        rule.slot.as_str(),
        CUT_OFF.as_secs_f64()
    )
    .fetch_optional(&mut *tx)
    .await?;

    let run_at = if stamp.is_some() { after_cut_off() } else { Timestamp::now() };
    queue_at(&mut tx, rule.guild, rule.slot, run_at).await?;
    tx.commit().await?;

    Ok(stamp.map(|stamp| Claim {
        guild: rule.guild,
        slot: rule.slot,
        user,
        role,
        stamp: stamp.to_jiff(),
    }))
}

/// Records a grant for a member who has the role already.
pub async fn record_held(
    pool: &PgPool,
    rule: RuleRef<'_>,
    role: i64,
    user: i64,
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    insert_grants(&mut tx, rule, role, &[user]).await?;
    sqlx::query!(
        "INSERT INTO role_placements AS p (guild_id, user_id, role_id, slot, state)
         VALUES ($1, $2, $3, $4, 'found')
         ON CONFLICT (guild_id, user_id, role_id) DO UPDATE
         SET state = 'found', changed_at = now()
         WHERE p.state = 'add_refused'",
        rule.guild,
        user,
        role,
        rule.slot.as_str()
    )
    .execute(&mut *tx)
    .await?;
    queue_at(&mut tx, rule.guild, rule.slot, after_cut_off()).await?;
    tx.commit().await
}

/// Takes back a grant whose role could not be given.
pub async fn withdraw(
    pool: &PgPool,
    rule: RuleRef<'_>,
    role: i64,
    user: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "DELETE FROM role_grants
         WHERE guild_id = $1 AND user_id = $2 AND role_id = $3
           AND slot = $4 AND source = $5 AND rule = $6",
        rule.guild,
        user,
        role,
        rule.slot.as_str(),
        rule.source.as_str(),
        rule.rule
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Ends one grant and claims the role's removal for a caller that changes Discord
/// itself.
///
/// `None` when there is nothing to remove: another rule wants the role, the member
/// had it before Zayden did, or a queued run will do it.
pub async fn begin_strip(
    pool: &PgPool,
    rule: RuleRef<'_>,
    role: i64,
    user: i64,
) -> sqlx::Result<Option<Claim>> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "DELETE FROM role_grants
         WHERE guild_id = $1 AND user_id = $2 AND role_id = $3
           AND slot = $4 AND source = $5 AND rule = $6",
        rule.guild,
        user,
        role,
        rule.slot.as_str(),
        rule.source.as_str(),
        rule.rule
    )
    .execute(&mut *tx)
    .await?;

    let wanted = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM role_grants
               WHERE guild_id = $1 AND user_id = $2 AND role_id = $3) AS "wanted!""#,
        rule.guild,
        user,
        role
    )
    .fetch_one(&mut *tx)
    .await?;
    if wanted {
        tx.commit().await?;
        return Ok(None);
    }

    let found = sqlx::query!(
        "DELETE FROM role_placements
         WHERE guild_id = $1 AND user_id = $2 AND role_id = $3 AND state = 'found'",
        rule.guild,
        user,
        role
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if found > 0 {
        tx.commit().await?;
        return Ok(None);
    }

    let stamp = sqlx::query_scalar!(
        r#"INSERT INTO role_placements AS p (guild_id, user_id, role_id, slot, state)
           VALUES ($1, $2, $3, $4, 'removing')
           ON CONFLICT (guild_id, user_id, role_id) DO UPDATE
           SET state = 'removing', slot = EXCLUDED.slot, changed_at = now()
           WHERE p.state NOT IN ('adding', 'removing')
              OR p.changed_at < now() - make_interval(secs => $5)
           RETURNING changed_at AS "changed_at: jiff_sqlx::Timestamp""#,
        rule.guild,
        user,
        role,
        rule.slot.as_str(),
        CUT_OFF.as_secs_f64()
    )
    .fetch_optional(&mut *tx)
    .await?;

    let run_at = if stamp.is_some() { after_cut_off() } else { Timestamp::now() };
    queue_at(&mut tx, rule.guild, rule.slot, run_at).await?;
    tx.commit().await?;

    Ok(stamp.map(|stamp| Claim {
        guild: rule.guild,
        slot: rule.slot,
        user,
        role,
        stamp: stamp.to_jiff(),
    }))
}
