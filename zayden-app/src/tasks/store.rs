use jiff::{SignedDuration, Timestamp};
use jiff_sqlx::ToSqlx;
use sqlx::{PgConnection, PgPool};

use super::{CLAIM_TIMEOUT, MAX_ATTEMPTS, NewTask, Task};
use crate::applications::Slot;

pub struct ScheduledTasks;

impl ScheduledTasks {
    pub async fn replace(
        pool: &PgPool,
        application_id: i64,
        key_prefix: &str,
        tasks: &[NewTask],
    ) -> sqlx::Result<()> {
        let mut tx = pool.begin().await?;

        sqlx::query!(
            "DELETE FROM scheduled_tasks
             WHERE application_id = $1 AND starts_with(key, $2)",
            application_id,
            key_prefix
        )
        .execute(&mut *tx)
        .await?;

        for task in tasks {
            #[expect(
                trivial_casts,
                reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because TIMESTAMPTZ has no built-in jiff mapping"
            )]
            sqlx::query!(
                "INSERT INTO scheduled_tasks (application_id, kind, key, run_at, payload)
                 VALUES ($1, $2, $3, $4, $5)
                 ON CONFLICT (application_id, kind, key) DO UPDATE
                 SET run_at = EXCLUDED.run_at,
                     payload = EXCLUDED.payload,
                     claimed_at = NULL,
                     attempts = 0",
                application_id,
                task.kind,
                task.key,
                task.run_at.to_sqlx() as jiff_sqlx::Timestamp,
                task.payload
            )
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await
    }

    pub async fn ensure(
        pool: &PgPool,
        application_id: i64,
        tasks: &[NewTask],
    ) -> sqlx::Result<()> {
        let mut tx = pool.begin().await?;

        for task in tasks {
            #[expect(
                trivial_casts,
                reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because TIMESTAMPTZ has no built-in jiff mapping"
            )]
            sqlx::query!(
                "INSERT INTO scheduled_tasks (application_id, kind, key, run_at, payload)
                 VALUES ($1, $2, $3, $4, $5)
                 ON CONFLICT (application_id, kind, key) DO NOTHING",
                application_id,
                task.kind,
                task.key,
                task.run_at.to_sqlx() as jiff_sqlx::Timestamp,
                task.payload
            )
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await
    }

    /// Queues a task for the bot that serves the guild; `false` when none does. A
    /// waiting task keeps the earlier time, and one that is running runs again.
    #[expect(
        trivial_casts,
        reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because TIMESTAMPTZ has no built-in jiff mapping"
    )]
    pub async fn upsert_for_guild(
        conn: &mut PgConnection,
        guild_id: i64,
        slot: Slot,
        task: &NewTask,
    ) -> sqlx::Result<bool> {
        let result = sqlx::query!(
            "INSERT INTO scheduled_tasks AS t (application_id, kind, key, run_at, payload)
             SELECT s.application_id, $3, $4, $5, $6
             FROM (SELECT serving_application($1, $2) AS application_id) s
             WHERE s.application_id IS NOT NULL
             ON CONFLICT (application_id, kind, key) DO UPDATE
             SET run_at = CASE WHEN t.claimed_at IS NULL
                     THEN LEAST(t.run_at, EXCLUDED.run_at)
                     ELSE EXCLUDED.run_at END,
                 payload = EXCLUDED.payload,
                 claimed_at = NULL,
                 attempts = 0",
            guild_id,
            slot.as_str(),
            task.kind,
            task.key,
            task.run_at.to_sqlx() as jiff_sqlx::Timestamp,
            task.payload
        )
        .execute(conn)
        .await?;

        Ok(result.rows_affected() == 1)
    }

    /// Queues tasks for the bot that serves the guild; a task already queued stays
    /// as it is.
    #[expect(
        trivial_casts,
        reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because TIMESTAMPTZ has no built-in jiff mapping"
    )]
    pub async fn ensure_for_guild(
        conn: &mut PgConnection,
        guild_id: i64,
        slot: Slot,
        tasks: &[NewTask],
    ) -> sqlx::Result<u64> {
        if tasks.is_empty() {
            return Ok(0);
        }

        let kinds: Vec<String> =
            tasks.iter().map(|task| task.kind.to_owned()).collect();
        let keys: Vec<String> = tasks.iter().map(|task| task.key.clone()).collect();
        let run_ats: Vec<jiff_sqlx::Timestamp> =
            tasks.iter().map(|task| task.run_at.to_sqlx()).collect();
        let payloads: Vec<serde_json::Value> =
            tasks.iter().map(|task| task.payload.clone()).collect();

        // MATERIALIZED, or the planner copies the call into each reference.
        let result = sqlx::query!(
            "WITH s AS MATERIALIZED (SELECT serving_application($1, $2) AS application_id)
             INSERT INTO scheduled_tasks (application_id, kind, key, run_at, payload)
             SELECT s.application_id, t.kind, t.key, t.run_at, t.payload
             FROM s
             CROSS JOIN UNNEST($3::text[], $4::text[], $5::timestamptz[], $6::jsonb[])
                 AS t (kind, key, run_at, payload)
             WHERE s.application_id IS NOT NULL
             ON CONFLICT (application_id, kind, key) DO NOTHING",
            guild_id,
            slot.as_str(),
            &kinds,
            &keys,
            &run_ats as &[jiff_sqlx::Timestamp],
            &payloads
        )
        .execute(conn)
        .await?;

        Ok(result.rows_affected())
    }

    pub async fn cancel(
        pool: &PgPool,
        application_id: i64,
        key_prefix: &str,
    ) -> sqlx::Result<u64> {
        let result = sqlx::query!(
            "DELETE FROM scheduled_tasks
             WHERE application_id = $1 AND starts_with(key, $2)",
            application_id,
            key_prefix
        )
        .execute(pool)
        .await?;

        Ok(result.rows_affected())
    }

    /// Drops overdue tasks that are unclaimed, or claimed too long ago to still run.
    pub async fn purge_abandoned(
        pool: &PgPool,
        kinds: &[&str],
        older_than: SignedDuration,
    ) -> sqlx::Result<u64> {
        let kinds: Vec<String> =
            kinds.iter().map(|kind| (*kind).to_owned()).collect();

        let result = sqlx::query!(
            "DELETE FROM scheduled_tasks
             WHERE kind = ANY($1)
               AND run_at < now() - make_interval(secs => $2)
               AND (claimed_at IS NULL
                    OR claimed_at < now() - make_interval(secs => $2))",
            &kinds,
            older_than.as_secs_f64()
        )
        .execute(pool)
        .await?;

        Ok(result.rows_affected())
    }

    pub async fn claim_due(
        pool: &PgPool,
        application_id: i64,
        kinds: &[&str],
        limit: i64,
    ) -> sqlx::Result<Vec<Task>> {
        let kinds: Vec<String> =
            kinds.iter().map(|kind| (*kind).to_owned()).collect();

        let rows = sqlx::query!(
            r#"UPDATE scheduled_tasks t
               SET claimed_at = now(), attempts = t.attempts + 1
               FROM (
                   SELECT id FROM scheduled_tasks
                   WHERE application_id = $1 AND kind = ANY($2)
                     AND claimed_at IS NULL
                     AND run_at <= now() AND attempts < $4
                   ORDER BY run_at
                   LIMIT $3
                   FOR UPDATE SKIP LOCKED
               ) due
               WHERE t.id = due.id
               RETURNING t.id AS "id!",
                         t.application_id AS "application_id!",
                         t.kind AS "kind!",
                         t.key AS "key!",
                         t.run_at AS "run_at!: jiff_sqlx::Timestamp",
                         t.payload AS "payload!",
                         t.claimed_at AS "claimed_at!: jiff_sqlx::Timestamp",
                         t.attempts AS "attempts!""#,
            application_id,
            &kinds,
            limit,
            MAX_ATTEMPTS
        )
        .fetch_all(pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|row| Task {
                id: row.id,
                application_id: row.application_id,
                kind: row.kind,
                key: row.key,
                run_at: row.run_at.to_jiff(),
                payload: row.payload,
                claimed_at: row.claimed_at.to_jiff(),
                attempts: row.attempts,
            })
            .collect())
    }

    pub async fn complete(pool: &PgPool, task: &Task) -> sqlx::Result<bool> {
        #[expect(
            trivial_casts,
            reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because TIMESTAMPTZ has no built-in jiff mapping"
        )]
        let result = sqlx::query!(
            "DELETE FROM scheduled_tasks WHERE id = $1 AND claimed_at = $2",
            task.id,
            task.claimed_at.to_sqlx() as jiff_sqlx::Timestamp
        )
        .execute(pool)
        .await?;

        Ok(result.rows_affected() == 1)
    }

    pub async fn release_stale(
        pool: &PgPool,
        application_id: i64,
    ) -> sqlx::Result<Vec<Task>> {
        let mut tx = pool.begin().await?;
        let timeout = CLAIM_TIMEOUT.as_secs_f64();

        let rows = sqlx::query!(
            r#"DELETE FROM scheduled_tasks
               WHERE application_id = $1
                 AND claimed_at < now() - make_interval(secs => $2)
                 AND attempts >= $3
               RETURNING id AS "id!",
                         application_id AS "application_id!",
                         kind AS "kind!",
                         key AS "key!",
                         run_at AS "run_at!: jiff_sqlx::Timestamp",
                         payload AS "payload!",
                         claimed_at AS "claimed_at!: jiff_sqlx::Timestamp",
                         attempts AS "attempts!""#,
            application_id,
            timeout,
            MAX_ATTEMPTS
        )
        .fetch_all(&mut *tx)
        .await?;

        sqlx::query!(
            "UPDATE scheduled_tasks SET claimed_at = NULL
             WHERE application_id = $1
               AND claimed_at < now() - make_interval(secs => $2)",
            application_id,
            timeout
        )
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;

        Ok(rows
            .into_iter()
            .map(|row| Task {
                id: row.id,
                application_id: row.application_id,
                kind: row.kind,
                key: row.key,
                run_at: row.run_at.to_jiff(),
                payload: row.payload,
                claimed_at: row.claimed_at.to_jiff(),
                attempts: row.attempts,
            })
            .collect())
    }

    pub async fn next_due(
        pool: &PgPool,
        application_id: i64,
        kinds: &[&str],
    ) -> sqlx::Result<Option<Timestamp>> {
        let kinds: Vec<String> =
            kinds.iter().map(|kind| (*kind).to_owned()).collect();

        let row = sqlx::query!(
            r#"SELECT min(run_at) AS "next: jiff_sqlx::Timestamp"
               FROM scheduled_tasks
               WHERE application_id = $1 AND kind = ANY($2)
                 AND claimed_at IS NULL AND attempts < $3"#,
            application_id,
            &kinds,
            MAX_ATTEMPTS
        )
        .fetch_one(pool)
        .await?;

        Ok(row.next.map(jiff_sqlx::Timestamp::to_jiff))
    }
}
