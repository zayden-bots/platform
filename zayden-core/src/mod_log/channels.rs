use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use sqlx::PgConnection;
use zayden_app::applications::Slot;
use zayden_app::logged_messages::forget_server;
use zayden_app::mod_log::{Channels, Choice, Row, Source, choose, lock, send};

use super::{Entry, quiet};
use crate::snowflake::as_u64;

const PAGE: usize = 3_900;

fn describe(row: Row, choice: Choice) -> String {
    match (choice, row.follows()) {
        (Choice::Channel(channel), _) => format!("<#{}>", as_u64(channel)),
        (Choice::Follow, Some(followed)) => {
            format!("same as {}", followed.in_text())
        },
        (Choice::Follow, None) | (Choice::Off, _) => "off".to_owned(),
    }
}

fn pages(lines: &[String]) -> Vec<String> {
    let mut pages: Vec<String> = Vec::new();
    let mut room = 0;
    for line in lines {
        let size = line.chars().count() + 1;
        match pages.last_mut() {
            Some(page) if size <= room => {
                page.push('\n');
                page.push_str(line);
                room -= size;
            },
            _ => {
                pages.push(line.clone());
                room = PAGE.saturating_sub(size);
            },
        }
    }
    pages
}

async fn post(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
    channel: i64,
    key: &str,
    entry: &Entry,
) -> sqlx::Result<bool> {
    send(conn, guild, slot, channel, key, quiet(entry)?).await
}

pub async fn set_channels(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
    by: i64,
    picks: &[(Row, Choice)],
) -> sqlx::Result<()> {
    // Two saves at once would each miss the channel that the other one set.
    lock(&mut *conn, guild).await?;
    let before = Channels::load(&mut *conn, guild).await?;
    for &(row, choice) in picks {
        if before.choice(row) != choice {
            choose(conn, guild, row, choice).await?;
        }
    }
    let after = Channels::load(&mut *conn, guild).await?;
    if before.keeps_texts() && !after.keeps_texts() {
        forget_server(&mut *conn, guild).await?;
    }

    let mut told: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for &(row, _) in picks {
        let (old, new) = (before.choice(row), after.choice(row));
        if old == new {
            continue;
        }
        let line =
            format!("**{row}:** {} → {}", describe(row, old), describe(row, new));
        let channels: BTreeSet<i64> =
            [before.channel_of(row), after.channel_of(row)]
                .into_iter()
                .flatten()
                .collect();
        for channel in channels {
            told.entry(channel).or_default().push(line.clone());
        }
    }

    let at = Timestamp::now().as_microsecond();
    for (channel, lines) in told {
        for (number, page) in pages(&lines).iter().enumerate() {
            let entry =
                Entry::new("Log channels changed").member("By", by).body(page);
            let key = format!("channels:{channel}:{at}:{number}");
            post(conn, guild, slot, channel, &key, &entry).await?;
        }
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
    let mut used: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for source in Source::EACH {
        let usual = channels.channel_of(*source);
        let mut names_source = false;
        for event in source.events() {
            let Some(channel) = channels.channel(*event) else {
                continue;
            };
            let name = if Some(channel) != usual {
                event.to_string()
            } else if std::mem::replace(&mut names_source, true) {
                continue;
            } else {
                source.label().to_owned()
            };
            used.entry(channel).or_default().push(name);
        }
    }

    for (channel, names) in &used {
        let entry = Entry::new("Test entry")
            .member("By", by)
            .line("Logged here", names.join(", "));
        let key = format!("test:{channel}");
        post(conn, guild, slot, *channel, &key, &entry).await?;
    }
    Ok(used.len())
}
