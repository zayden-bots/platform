use jiff::{SignedDuration, Timestamp};
use moka::future::Cache;
use serde::Serialize;
use sqlx::PgPool;

use super::{NewTask, ScheduledTasks};
use crate::error::TaskError;

#[derive(Debug, Clone, Copy)]
pub struct Debounce {
    pub kind: &'static str,
    pub prefix: &'static str,
    pub delay_secs: i64,
}

#[must_use]
pub fn bucket_key(
    prefix: &str,
    subject: i64,
    now_secs: i64,
    delay_secs: i64,
) -> String {
    let bucket = now_secs.checked_div(delay_secs).unwrap_or(now_secs);
    format!("{prefix}:{subject:016x}:{bucket:x}")
}

#[must_use]
pub fn retry_key(base: &str, attempt: u8) -> String {
    format!("{base}:r{attempt}")
}

pub async fn ensure_debounced<P: Serialize>(
    pending: &Cache<i64, ()>,
    pool: &PgPool,
    application_id: i64,
    debounce: &Debounce,
    subject: i64,
    payload: P,
) -> Result<(), TaskError> {
    if pending.contains_key(&subject) {
        return Ok(());
    }
    pending.insert(subject, ()).await;

    let now = Timestamp::now();
    let key =
        bucket_key(debounce.prefix, subject, now.as_second(), debounce.delay_secs);
    let run_at = now
        .checked_add(SignedDuration::from_secs(debounce.delay_secs))
        .unwrap_or(Timestamp::MAX);

    let queued = async {
        let task = NewTask {
            kind: debounce.kind,
            key,
            run_at,
            payload: serde_json::to_value(payload)?,
        };
        ScheduledTasks::ensure(pool, application_id, &[task]).await?;
        Ok(())
    }
    .await;

    if queued.is_err() {
        pending.invalidate(&subject).await;
    }
    queued
}
