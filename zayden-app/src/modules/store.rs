use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use jiff_sqlx::ToSqlx;
use moka::future::Cache;
use sqlx::{PgConnection, PgPool};

use super::{ModuleDef, command_modules};
use crate::applications::Slot;
use crate::events::Channel;
use crate::guilds::JoinKind;
use crate::mod_log::{Change, Editor, Event, write_change};
use crate::parents::ensure_guild;

pub type ModuleStates = HashMap<String, bool>;

const CACHE_TTL: Duration = Duration::from_secs(60);

pub struct ModuleStore {
    db: PgPool,
    cache: Cache<(i64, Slot), Arc<ModuleStates>>,
}

impl ModuleStore {
    #[must_use]
    pub fn new(db: PgPool) -> Self {
        let cache =
            Cache::builder().max_capacity(1_024).time_to_live(CACHE_TTL).build();
        Self { db, cache }
    }

    pub async fn states(
        &self,
        guild_id: i64,
        slot: Slot,
    ) -> Result<Arc<ModuleStates>, sqlx::Error> {
        let key = (guild_id, slot);
        if let Some(cached) = self.cache.get(&key).await {
            return Ok(cached);
        }

        let states = sqlx::query!(
            "SELECT module, enabled FROM guild_slot_modules
             WHERE guild_id = $1 AND slot = $2",
            guild_id,
            slot.as_str()
        )
        .fetch_all(&self.db)
        .await?
        .into_iter()
        .map(|row| (row.module, row.enabled))
        .collect::<ModuleStates>();

        let states = Arc::new(states);
        self.cache.insert(key, Arc::clone(&states)).await;
        Ok(states)
    }

    pub async fn refresh(
        &self,
        guild_id: i64,
        slot: Slot,
    ) -> Result<Arc<ModuleStates>, sqlx::Error> {
        self.cache.invalidate(&(guild_id, slot)).await;
        self.states(guild_id, slot).await
    }

    pub fn invalidate_all(&self) {
        self.cache.invalidate_all();
    }

    pub async fn needs_import(
        &self,
        guild_id: i64,
        slot: Slot,
    ) -> Result<bool, sqlx::Error> {
        let seeded = sqlx::query_scalar!(
            r#"SELECT EXISTS (
                   SELECT 1 FROM guild_slot_seeds WHERE guild_id = $1 AND slot = $2
               ) AS "seeded!""#,
            guild_id,
            slot.as_str()
        )
        .fetch_one(&self.db)
        .await?;

        Ok(!seeded)
    }

    pub async fn seed(
        &self,
        guild_id: i64,
        application_id: i64,
        slot: Slot,
        joined_at: Timestamp,
        join: JoinKind,
        imported_disabled: &HashSet<&str>,
    ) -> Result<Arc<ModuleStates>, sqlx::Error> {
        let mut tx = self.db.begin().await?;
        lock(&mut tx, guild_id, slot).await?;

        ensure_guild(&mut *tx, guild_id).await?;

        #[expect(
            trivial_casts,
            reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because TIMESTAMPTZ has no built-in jiff mapping"
        )]
        let joined = sqlx::query!(
            r#"
            WITH previous AS (
                SELECT modules_seeded_at FROM guild_presence
                WHERE guild_id = $1 AND application_id = $2 FOR UPDATE
            )
            UPDATE guild_presence
            SET modules_seeded_at = $3
            FROM previous
            WHERE guild_presence.guild_id = $1 AND guild_presence.application_id = $2
              AND (previous.modules_seeded_at IS NULL
                   OR ($4 AND previous.modules_seeded_at IS DISTINCT FROM $3))
            RETURNING previous.modules_seeded_at AS "previous?: jiff_sqlx::Timestamp"
            "#,
            guild_id,
            application_id,
            joined_at.to_sqlx() as jiff_sqlx::Timestamp,
            join.resets_modules(),
        )
        .fetch_optional(&mut *tx)
        .await?;

        let rejoined = matches!(joined, Some(ref row) if row.previous.is_some());

        let slot_seeded = sqlx::query_scalar!(
            r#"SELECT EXISTS (
                   SELECT 1 FROM guild_slot_seeds WHERE guild_id = $1 AND slot = $2
               ) AS "seeded!""#,
            guild_id,
            slot.as_str()
        )
        .fetch_one(&mut *tx)
        .await?;

        if !slot_seeded {
            let serves = sqlx::query_scalar!(
                r#"SELECT serving_application($1, $2) IS NOT DISTINCT FROM $3 AS "serves!""#,
                guild_id,
                slot.as_str(),
                application_id
            )
            .fetch_one(&mut *tx)
            .await?;

            let imported = if serves { imported_disabled } else { &HashSet::new() };
            insert_defaults(&mut tx, guild_id, slot, joined_at, imported).await?;
            record_seed(&mut tx, guild_id, slot, joined_at).await?;
        } else if rejoined
            && !other_present(&mut tx, guild_id, application_id, slot).await?
        {
            sqlx::query!(
                "DELETE FROM guild_slot_modules WHERE guild_id = $1 AND slot = $2",
                guild_id,
                slot.as_str()
            )
            .execute(&mut *tx)
            .await?;

            insert_defaults(&mut tx, guild_id, slot, joined_at, &HashSet::new())
                .await?;
            record_seed(&mut tx, guild_id, slot, joined_at).await?;
        } else {
            insert_defaults(&mut tx, guild_id, slot, joined_at, &HashSet::new())
                .await?;
        }

        tx.commit().await?;

        self.refresh(guild_id, slot).await
    }

    pub async fn set(
        &self,
        guild_id: i64,
        slot: Slot,
        module: &str,
        enabled: bool,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.db.begin().await?;
        put(&mut tx, guild_id, slot, module, enabled).await?;
        tx.commit().await?;

        self.cache.invalidate(&(guild_id, slot)).await;
        Ok(())
    }

    pub async fn switch(
        &self,
        guild_id: i64,
        slot: Slot,
        module: &ModuleDef,
        enabled: bool,
        by: Editor,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.db.begin().await?;
        lock(&mut tx, guild_id, slot).await?;
        let was_on = sqlx::query_scalar!(
            "SELECT enabled FROM guild_slot_modules
             WHERE guild_id = $1 AND slot = $2 AND module = $3",
            guild_id,
            slot.as_str(),
            module.id
        )
        .fetch_optional(&mut *tx)
        .await?
        .unwrap_or(true);

        put(&mut tx, guild_id, slot, module.id, enabled).await?;
        if was_on != enabled {
            let title =
                if enabled { "Module switched on" } else { "Module switched off" };
            let mut head = vec![("Module", module.label)];
            if slot != by.slot {
                head.push(("Bot", slot.name()));
            }
            let key = format!("module:{}:{}", slot.as_str(), module.id);
            let change = Change { key: &key, title, head: &head, lines: &[] };
            let event = Event::SettingsModules;
            write_change(&mut tx, guild_id, by, event, &[], change).await?;
        }
        tx.commit().await?;

        self.cache.invalidate(&(guild_id, slot)).await;
        Ok(())
    }
}

async fn lock(
    conn: &mut PgConnection,
    guild_id: i64,
    slot: Slot,
) -> sqlx::Result<()> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('modules:' || $1::bigint::text || ':' || $2::text, 0))",
        guild_id,
        slot.as_str()
    )
    .execute(conn)
    .await?;
    Ok(())
}

async fn put(
    conn: &mut PgConnection,
    guild_id: i64,
    slot: Slot,
    module: &str,
    enabled: bool,
) -> sqlx::Result<()> {
    ensure_guild(&mut *conn, guild_id).await?;

    sqlx::query!(
        "INSERT INTO guild_slot_modules (guild_id, slot, module, enabled)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (guild_id, slot, module)
             DO UPDATE SET enabled = EXCLUDED.enabled",
        guild_id,
        slot.as_str(),
        module,
        enabled,
    )
    .execute(&mut *conn)
    .await?;

    Channel::ModulesChanged
        .notify(conn, &format!("{guild_id}:{}", slot.as_str()))
        .await
}

async fn insert_defaults(
    conn: &mut PgConnection,
    guild_id: i64,
    slot: Slot,
    joined_at: Timestamp,
    imported_disabled: &HashSet<&str>,
) -> sqlx::Result<()> {
    let (modules, enabled): (Vec<String>, Vec<bool>) = command_modules()
        .map(|m| {
            let enabled =
                m.default_enabled(joined_at) && !imported_disabled.contains(m.id);
            (m.id.to_owned(), enabled)
        })
        .unzip();

    sqlx::query!(
        "INSERT INTO guild_slot_modules (guild_id, slot, module, enabled)
         SELECT $1, $2, module, enabled
         FROM UNNEST($3::text[], $4::bool[]) AS t (module, enabled)
         ON CONFLICT (guild_id, slot, module) DO NOTHING",
        guild_id,
        slot.as_str(),
        &modules,
        &enabled,
    )
    .execute(conn)
    .await?;

    Ok(())
}

async fn record_seed(
    conn: &mut PgConnection,
    guild_id: i64,
    slot: Slot,
    joined_at: Timestamp,
) -> sqlx::Result<()> {
    #[expect(
        trivial_casts,
        reason = "not a cast: `as T` is sqlx's bind-param type-override syntax, required because TIMESTAMPTZ has no built-in jiff mapping"
    )]
    sqlx::query!(
        "INSERT INTO guild_slot_seeds (guild_id, slot, seeded_at)
         VALUES ($1, $2, $3)
         ON CONFLICT (guild_id, slot) DO UPDATE SET seeded_at = EXCLUDED.seeded_at",
        guild_id,
        slot.as_str(),
        joined_at.to_sqlx() as jiff_sqlx::Timestamp,
    )
    .execute(conn)
    .await?;

    Ok(())
}

async fn other_present(
    conn: &mut PgConnection,
    guild_id: i64,
    application_id: i64,
    slot: Slot,
) -> sqlx::Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM guild_presence p
               JOIN applications a ON a.application_id = p.application_id
               WHERE p.guild_id = $1 AND a.slot = $2
                 AND p.application_id <> $3 AND p.left_at IS NULL
           ) AS "present!""#,
        guild_id,
        slot.as_str(),
        application_id
    )
    .fetch_one(conn)
    .await
}
