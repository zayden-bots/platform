use resvg::tiny_skia::Pixmap;
use tracing::warn;

use crate::image::{AVATAR_MAX_BYTES, decode_avatar};

/// The CDN picture of a user, or their default one without a `hash`.
#[must_use]
pub fn url(user_id: u64, hash: Option<&str>, size: u32) -> String {
    hash.map_or_else(
        || {
            let index = (user_id >> 22) % 6;
            format!("https://cdn.discordapp.com/embed/avatars/{index}.png")
        },
        |hash| {
            // The CDN serves powers of two; capping first avoids overflow.
            let size = size.min(256).next_power_of_two().max(16);
            format!(
                "https://cdn.discordapp.com/avatars/{user_id}/{hash}.png?size={size}"
            )
        },
    )
}

/// `None` on any failure; a picture is never worth an error.
pub async fn fetch(
    http: &reqwest::Client,
    user_id: u64,
    hash: Option<&str>,
    size: u32,
) -> Option<Pixmap> {
    // The resize step panics on an empty target.
    if size == 0 {
        return None;
    }

    let url = url(user_id, hash, size);
    let response = http.get(&url).send().await.ok()?;
    if !response.status().is_success() {
        warn!(status = %response.status(), url, "avatar fetch failed");
        return None;
    }

    if response.content_length().is_some_and(|len| len > AVATAR_MAX_BYTES as u64) {
        warn!(url, "avatar exceeds the byte cap");
        return None;
    }

    let bytes = response.bytes().await.ok()?;

    match decode_avatar(&bytes, size) {
        Ok(pixmap) => Some(pixmap),
        Err(e) => {
            warn!(error = %e, url, "avatar decode failed");
            None
        },
    }
}
