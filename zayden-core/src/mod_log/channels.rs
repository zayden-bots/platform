use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use serenity::all::CreateAllowedMentions;
use sqlx::PgConnection;
use zayden_app::applications::Slot;
use zayden_app::mod_log::{Channels, Choice, Source, choose, lock, send};

use super::{Entry, encode};
use crate::snowflake::as_u64;

fn describe(source: Source, choice: Choice) -> String {
    match (choice, source.follows()) {
        (Choice::Channel(channel), _) => format!("<#{}>", as_u64(channel)),
        (Choice::Follow, Some(followed)) => {
            format!("same as {}", followed.label().to_lowercase())
        },
        (Choice::Follow, None) | (Choice::Off, _) => "off".to_owned(),
    }
}

async fn post(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
    channel: i64,
    key: &str,
    entry: &Entry,
) -> sqlx::Result<bool> {
    let post = entry.post().allowed_mentions(CreateAllowedMentions::new());
    send(conn, guild, slot, channel, key, encode(&post)?).await
}

pub async fn set_channels(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
    by: i64,
    picks: &[(Source, Choice)],
) -> sqlx::Result<()> {
    // Two saves at once would each miss the channel that the other one set.
    lock(&mut *conn, guild).await?;
    let before = Channels::load(&mut *conn, guild).await?;
    for &(source, choice) in picks {
        if before.choice(source) != choice {
            choose(conn, guild, source, choice).await?;
        }
    }
    let after = Channels::load(&mut *conn, guild).await?;

    let mut told: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for &(source, _) in picks {
        let (old, new) = (before.choice(source), after.choice(source));
        if old == new {
            continue;
        }
        let line = format!(
            "**{}:** {} → {}",
            source.label(),
            describe(source, old),
            describe(source, new)
        );
        let channels: BTreeSet<i64> =
            [before.channel(source), after.channel(source)]
                .into_iter()
                .flatten()
                .collect();
        for channel in channels {
            told.entry(channel).or_default().push(line.clone());
        }
    }

    let at = Timestamp::now().as_microsecond();
    for (channel, lines) in told {
        let entry = Entry::new("Log channels changed")
            .member("By", by)
            .body(&lines.join("\n"));
        let key = format!("channels:{channel}:{at}");
        post(conn, guild, slot, channel, &key, &entry).await?;
    }
    Ok(())
}

pub async fn test(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
    by: i64,
) -> sqlx::Result<usize> {
    let channels = Channels::load(&mut *conn, guild).await?;
    let mut used: BTreeMap<i64, Vec<&str>> = BTreeMap::new();
    for source in Source::EACH {
        if let Some(channel) = channels.channel(source) {
            used.entry(channel).or_default().push(source.label());
        }
    }

    for (channel, sources) in &used {
        let entry = Entry::new("Test entry")
            .member("By", by)
            .line("Logged here", sources.join(", "));
        let key = format!("test:{channel}");
        post(conn, guild, slot, *channel, &key, &entry).await?;
    }
    Ok(used.len())
}
