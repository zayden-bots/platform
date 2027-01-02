use sqlx::PgConnection;

use super::settings_store::lock;
use crate::applications::Slot;
use crate::mod_log::{Change, Editor, Event, write_change};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    label: &'static str,
    slot: Option<Slot>,
    channel: Option<i64>,
}

impl Area {
    #[must_use]
    pub const fn new(label: &'static str) -> Self {
        Self { label, slot: None, channel: None }
    }

    #[must_use]
    pub const fn slot(mut self, slot: Slot) -> Self {
        self.slot = Some(slot);
        self
    }

    #[must_use]
    pub const fn channel(mut self, channel: i64) -> Self {
        self.channel = Some(channel);
        self
    }

    pub async fn lock(
        self,
        conn: &mut PgConnection,
        guild: i64,
    ) -> sqlx::Result<()> {
        lock(conn, self.label, guild).await
    }

    pub async fn log(
        self,
        conn: &mut PgConnection,
        guild: i64,
        by: Editor,
        lines: &[String],
    ) -> sqlx::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let channel =
            self.channel.map(|channel| format!("<#{}>", channel.cast_unsigned()));
        let mut head = vec![("Settings", self.label)];
        head.extend(channel.as_deref().map(|channel| ("Channel", channel)));
        let other = self.slot.filter(|slot| *slot != by.slot);
        head.extend(other.map(|slot| ("Bot", slot.name())));

        let change = Change {
            key: self.label,
            title: "Settings changed",
            head: &head,
            lines,
        };
        write_change(conn, guild, by, Event::SettingsChanged, &[], change).await
    }
}
