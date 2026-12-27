use std::collections::{BTreeMap, BTreeSet};

use sqlx::{PgConnection, PgExecutor};

use crate::applications::Slot;
use crate::parents::ensure_guild;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Record<'a> {
    pub guild: i64,
    pub slot: Slot,
    pub topic: &'static str,
    /// Names what happened, the same for everyone who took part.
    pub key: &'a str,
    pub user: i64,
    /// Who confirmed it; the table refuses the member's own word.
    pub witness: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Happened<'a> {
    pub guild: i64,
    pub slot: Slot,
    pub key: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Member {
    pub guild: i64,
    pub slot: Slot,
    pub user: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub topics: BTreeMap<String, i64>,
    pub total: i64,
    pub people: i64,
}

pub async fn add(
    conn: &mut PgConnection,
    records: &[Record<'_>],
) -> sqlx::Result<u64> {
    let ids: BTreeSet<i64> = records.iter().map(|record| record.guild).collect();
    for guild in ids {
        ensure_guild(&mut *conn, guild).await?;
    }

    let guilds: Vec<i64> = records.iter().map(|record| record.guild).collect();
    let slots: Vec<String> =
        records.iter().map(|record| record.slot.as_str().to_owned()).collect();
    let users: Vec<i64> = records.iter().map(|record| record.user).collect();
    let topics: Vec<String> =
        records.iter().map(|record| record.topic.to_owned()).collect();
    let keys: Vec<String> =
        records.iter().map(|record| record.key.to_owned()).collect();
    let witnesses: Vec<i64> = records.iter().map(|record| record.witness).collect();

    let result = sqlx::query!(
        "INSERT INTO reputation_records
             (guild_id, slot, user_id, topic, key, witness_id)
         SELECT * FROM UNNEST($1::bigint[], $2::text[], $3::bigint[], $4::text[],
             $5::text[], $6::bigint[])
         ON CONFLICT DO NOTHING",
        &guilds,
        &slots,
        &users,
        &topics,
        &keys,
        &witnesses
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

pub async fn void(
    conn: &mut PgConnection,
    of: Happened<'_>,
    by: i64,
    reason: &str,
) -> sqlx::Result<u64> {
    let result = sqlx::query!(
        "UPDATE reputation_records
         SET voided_at = now(), voided_by = $4, void_reason = $5
         WHERE guild_id = $1 AND slot = $2 AND key = $3 AND voided_at IS NULL",
        of.guild,
        of.slot.as_str(),
        of.key,
        by,
        reason
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

pub async fn summary(
    executor: impl PgExecutor<'_>,
    of: Member,
    topics: &[&str],
) -> sqlx::Result<Summary> {
    let topics: Vec<String> =
        topics.iter().map(|topic| (*topic).to_owned()).collect();
    // The row without a topic is the total.
    let rows = sqlx::query!(
        r#"SELECT topic AS "topic?", count(DISTINCT key) AS "things!",
                  count(DISTINCT witness_id) AS "people!"
           FROM reputation_records
           WHERE guild_id = $1 AND slot = $2 AND user_id = $3
               AND topic = ANY($4) AND voided_at IS NULL
           GROUP BY GROUPING SETS ((topic), ())"#,
        of.guild,
        of.slot.as_str(),
        of.user,
        &topics
    )
    .fetch_all(executor)
    .await?;

    let mut summary = Summary::default();
    for row in rows {
        match row.topic {
            Some(topic) => {
                summary.topics.insert(topic, row.things);
            },
            None => {
                summary.total = row.things;
                summary.people = row.people;
            },
        }
    }
    Ok(summary)
}

pub async fn between(
    executor: impl PgExecutor<'_>,
    of: Member,
    other: i64,
) -> sqlx::Result<i64> {
    sqlx::query_scalar!(
        r#"SELECT count(DISTINCT key) AS "times!"
           FROM reputation_records
           WHERE guild_id = $1 AND slot = $2 AND voided_at IS NULL
               AND ((user_id = $3 AND witness_id = $4)
                    OR (user_id = $4 AND witness_id = $3))"#,
        of.guild,
        of.slot.as_str(),
        of.user,
        other
    )
    .fetch_one(executor)
    .await
}
