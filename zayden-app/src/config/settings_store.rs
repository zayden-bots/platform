use std::future::Future;
use std::sync::Arc;

use moka::future::Cache;
use sqlx::{PgConnection, PgPool};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::{Receiver, Sender};
use tracing::warn;

use super::shown::{Field, changes};
use crate::events::AppEvent;
use crate::mod_log::{Change, Editor, Event, Source, write_change};
use crate::parents::ensure_guild;

pub trait SettingsRow: Sized + Send + Sync + Clone + 'static {
    const TABLE: &'static str;
    const LABEL: &'static str;
    /// The logs that it changes, which are told too.
    const LOGS: &'static [Source] = &[];

    fn empty(guild_id: i64) -> Self;

    fn shown(&self) -> Vec<Field>;

    fn select(
        conn: &mut PgConnection,
        guild_id: i64,
    ) -> impl Future<Output = Result<Option<Self>, sqlx::Error>> + Send;

    fn upsert(
        &self,
        conn: &mut PgConnection,
    ) -> impl Future<Output = Result<Self, sqlx::Error>> + Send;
}

pub(super) async fn lock(
    conn: &mut PgConnection,
    table: &str,
    guild_id: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('settings:' || $1::text || ':' || $2::bigint::text, 0))",
        table,
        guild_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub struct SettingsStore<Row: SettingsRow> {
    db: PgPool,
    cache: Cache<i64, Arc<Row>>,
    events: Sender<AppEvent>,
}

impl<Row: SettingsRow> SettingsStore<Row> {
    #[must_use]
    pub fn new(db: PgPool, events: Sender<AppEvent>) -> Self {
        let cache = Cache::builder().max_capacity(1_024).build();
        Self { db, cache, events }
    }

    pub async fn try_get(
        &self,
        guild_id: i64,
    ) -> Result<Option<Arc<Row>>, sqlx::Error> {
        if let Some(cached) = self.cache.get(&guild_id).await {
            return Ok(Some(cached));
        }

        let mut conn = self.db.acquire().await?;
        match Row::select(&mut conn, guild_id).await? {
            Some(row) => {
                let entry = Arc::new(row);
                self.cache.insert(guild_id, Arc::clone(&entry)).await;
                Ok(Some(entry))
            },
            None => Ok(None),
        }
    }

    pub async fn get(&self, guild_id: i64) -> Result<Arc<Row>, sqlx::Error> {
        Ok(self
            .try_get(guild_id)
            .await?
            .unwrap_or_else(|| Arc::new(Row::empty(guild_id))))
    }

    pub async fn update<F>(
        &self,
        guild_id: i64,
        by: Editor,
        f: F,
    ) -> Result<Arc<Row>, sqlx::Error>
    where
        F: FnOnce(&mut Row),
    {
        self.save(guild_id, Some(by), f).await
    }

    pub async fn update_unlogged<F>(
        &self,
        guild_id: i64,
        f: F,
    ) -> Result<Arc<Row>, sqlx::Error>
    where
        F: FnOnce(&mut Row),
    {
        self.save(guild_id, None, f).await
    }

    async fn save<F>(
        &self,
        guild_id: i64,
        by: Option<Editor>,
        f: F,
    ) -> Result<Arc<Row>, sqlx::Error>
    where
        F: FnOnce(&mut Row),
    {
        let mut tx = self.db.begin().await?;
        lock(&mut tx, Row::TABLE, guild_id).await?;
        // Not the cache, which another process can have made stale.
        let old = Row::select(&mut tx, guild_id)
            .await?
            .unwrap_or_else(|| Row::empty(guild_id));
        let mut row = old.clone();
        f(&mut row);

        ensure_guild(&mut *tx, guild_id).await?;
        let saved = row.upsert(&mut tx).await?;
        if let Some(by) = by {
            let lines = changes(&old.shown(), &saved.shown());
            if !lines.is_empty() {
                let change = Change {
                    key: Row::TABLE,
                    title: "Settings changed",
                    head: &[("Settings", Row::LABEL)],
                    lines: &lines,
                };
                let event = Event::SettingsChanged;
                write_change(&mut tx, guild_id, by, event, Row::LOGS, change)
                    .await?;
            }
        }
        tx.commit().await?;

        let entry = Arc::new(saved);
        self.cache.insert(guild_id, Arc::clone(&entry)).await;
        let _ = self
            .events
            .send(AppEvent::ConfigChanged(u64::try_from(guild_id).unwrap_or(0)));

        Ok(entry)
    }

    pub fn spawn_invalidator(store: &Arc<Self>, mut rx: Receiver<AppEvent>) {
        let weak = Arc::downgrade(store);

        tokio::spawn(async move {
            loop {
                let event = rx.recv().await;
                let Some(store) = weak.upgrade() else { break };
                match event {
                    Ok(AppEvent::ConfigChanged(guild_id)) => {
                        store
                            .cache
                            .invalidate(&i64::try_from(guild_id).unwrap_or(i64::MAX))
                            .await;
                    },
                    Ok(AppEvent::Resync) => store.cache.invalidate_all(),
                    Ok(_) => {},
                    Err(RecvError::Lagged(n)) => {
                        warn!(
                            table = Row::TABLE,
                            n,
                            "SettingsStore invalidator lagged; evicting full cache"
                        );
                        store.cache.invalidate_all();
                    },
                    Err(RecvError::Closed) => break,
                }
            }
        });
    }
}
