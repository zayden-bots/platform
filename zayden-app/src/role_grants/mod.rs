//! `role_grants` holds why a member should have a role, `role_placements` what was
//! done about it on Discord.
//!
//! A claim's timestamp fences it: whoever holds the latest one settles the row, and
//! an older holder changes nothing.

mod placement;
mod rules;

use jiff::{SignedDuration, Timestamp};
pub use placement::{
    backlog,
    begin_add,
    begin_strip,
    claim_add,
    claim_remove,
    claim_resume,
    note,
    pending,
    record_held,
    settle,
    tidy,
    withdraw,
};
pub use rules::{
    add,
    member_joined,
    release,
    release_member,
    retry_refused,
    set_holders,
};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;

use crate::applications::Slot;
use crate::tasks::{NewTask, ScheduledTasks};

pub const ROLE_TASK: &str = "platform.roles";

/// A role change older than this was cut off and may be picked up again.
const CUT_OFF: SignedDuration = SignedDuration::from_mins(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Milestone,
    Podium,
    Counting,
    Verify,
    Reaction,
    Market,
}

impl Source {
    pub const ALL: [Self; 6] = [
        Self::Milestone,
        Self::Podium,
        Self::Counting,
        Self::Verify,
        Self::Reaction,
        Self::Market,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Milestone => "milestone",
            Self::Podium => "podium",
            Self::Counting => "counting",
            Self::Verify => "verify",
            Self::Reaction => "reaction",
            Self::Market => "market",
        }
    }

    #[must_use]
    pub const fn audit_reason(self) -> &'static str {
        match self {
            Self::Milestone => "Milestone reached",
            Self::Podium => "Leaderboard place",
            Self::Counting => "Counting rule",
            Self::Verify => "Verified user",
            Self::Reaction => "Reaction role",
            Self::Market => "Marketplace access",
        }
    }

    /// Whether a member who leaves gets the role back when they return.
    #[must_use]
    pub const fn returns_on_rejoin(self) -> bool {
        matches!(self, Self::Milestone | Self::Podium)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleRef<'a> {
    pub guild: i64,
    pub slot: Slot,
    pub source: Source,
    pub rule: &'a str,
}

/// The right to change one role of one member on Discord.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct Claim {
    pub guild: i64,
    pub slot: Slot,
    pub user: i64,
    pub role: i64,
    pub stamp: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Placed,
    AddRefused,
    Removed,
    RemoveRefused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resumed {
    Add,
    Remove,
    /// Discord may have taken the role the first time.
    RemoveAgain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// The member already had the role, so it is never taken away.
    Found,
    AddRefused,
}

impl Note {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Found => "found",
            Self::AddRefused => "add_refused",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Add,
    Remove,
    /// Started earlier and never finished.
    Resume,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub user: i64,
    pub role: i64,
    pub kind: ChangeKind,
    pub reason: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backlog {
    pub changes: bool,
    pub in_flight: bool,
}

const RELEASE_REASON: &str = "Role rule no longer applies";

fn reason(source: Option<&str>) -> &'static str {
    Source::ALL
        .into_iter()
        .find(|known| Some(known.as_str()) == source)
        .map_or(RELEASE_REASON, Source::audit_reason)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RolePayload {
    pub guild: i64,
    /// Failed runs in a row.
    #[serde(default)]
    pub attempt: u32,
}

/// Queues a run that brings the guild's roles in line with its grants.
pub async fn queue(
    conn: &mut PgConnection,
    slot: Slot,
    payload: RolePayload,
    run_at: Timestamp,
) -> sqlx::Result<bool> {
    let task = NewTask {
        kind: ROLE_TASK,
        key: format!("{}:{}", payload.guild, slot.as_str()),
        run_at,
        payload: serde_json::to_value(payload)
            .map_err(|e| sqlx::Error::Encode(Box::new(e)))?,
    };
    ScheduledTasks::upsert_for_guild(conn, payload.guild, slot, &task).await
}

async fn queue_at(
    conn: &mut PgConnection,
    guild: i64,
    slot: Slot,
    run_at: Timestamp,
) -> sqlx::Result<()> {
    queue(conn, slot, RolePayload { guild, attempt: 0 }, run_at).await?;
    Ok(())
}

async fn queue_slots(
    conn: &mut PgConnection,
    guild: i64,
    slots: &[String],
) -> sqlx::Result<()> {
    for slot in Slot::ALL {
        if slots.iter().any(|found| found == slot.as_str()) {
            queue_at(conn, guild, slot, Timestamp::now()).await?;
        }
    }
    Ok(())
}
