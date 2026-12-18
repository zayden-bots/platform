use std::fmt::Debug;

use futures::StreamExt;
use tracing::{error, warn};

pub const FAILURE_ALERT: i32 = 5;

pub fn log_failure(
    feed: &'static str,
    subject: &'static str,
    source: &str,
    failures: i32,
    error: &dyn Debug,
) {
    if failures >= FAILURE_ALERT {
        error!(
            error = ?error,
            source,
            failures,
            "{feed}: {subject} has failed to poll repeatedly"
        );
    } else {
        warn!(error = ?error, source, failures, "{feed}: {subject} poll failed");
    }
}

#[must_use]
pub fn decode_hex(input: &str) -> Option<Vec<u8>> {
    if !input.len().is_multiple_of(2) {
        return None;
    }

    input
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let hex = std::str::from_utf8(pair).ok()?;
            u8::from_str_radix(hex, 16).ok()
        })
        .collect()
}

pub async fn fan_out<T, F, Fut>(
    items: impl IntoIterator<Item = T>,
    concurrency: usize,
    send: F,
) where
    F: FnMut(T) -> Fut,
    Fut: Future<Output = ()>,
{
    futures::stream::iter(items)
        .map(send)
        .buffer_unordered(concurrency)
        .collect::<()>()
        .await;
}
