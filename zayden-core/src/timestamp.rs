use jiff::{SignedDuration, Timestamp};
use serenity::all::Timestamp as SerenityTimestamp;
use serenity::model::timestamp::InvalidTimestamp;

pub fn serenity_to_jiff(ts: &SerenityTimestamp) -> Result<Timestamp, jiff::Error> {
    Timestamp::from_nanosecond(ts.as_nanosecond())
}

// Discord timestamps carry millisecond precision.
pub fn jiff_to_serenity(
    ts: Timestamp,
) -> Result<SerenityTimestamp, InvalidTimestamp> {
    SerenityTimestamp::from_millis(ts.as_millisecond())
}

#[must_use]
pub fn after_now(duration: SignedDuration) -> Timestamp {
    Timestamp::now().checked_add(duration).unwrap_or(Timestamp::MAX)
}
