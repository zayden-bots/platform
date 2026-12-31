use jiff::Timestamp;
use zayden_app::presence::{Presence, Seat, VoiceMinutes, VoiceMove};

const GUILD: i64 = 1;
const OTHER_GUILD: i64 = 2;
const LOUNGE: i64 = 10;
const STUDY: i64 = 11;
const AFK: i64 = 12;
const ALICE: i64 = 100;
const BOB: i64 = 101;
const CAROL: i64 = 102;
const NOBODY: [i64; 0] = [];

const fn at(secs: i64) -> Timestamp {
    Timestamp::constant(1_800_000_000 + secs, 0)
}

const fn seat(channel: i64) -> Seat {
    Seat { channel, deafened: false, bot: false }
}

const fn deafened(channel: i64) -> Seat {
    Seat { channel, deafened: true, bot: false }
}

const fn bot(channel: i64) -> Seat {
    Seat { channel, deafened: false, bot: true }
}

const fn earned(guild: i64, user: i64, minutes: i64) -> VoiceMinutes {
    VoiceMinutes { guild, user, minutes }
}

fn seated(seats: &[(i64, Seat)]) -> Presence {
    let presence = Presence::new();
    presence.sync_guild(GUILD, Some(AFK), seats.iter().copied(), at(0));
    presence
}

fn pair() -> Presence {
    seated(&[(ALICE, seat(LOUNGE)), (BOB, seat(LOUNGE))])
}

#[test]
fn two_people_earn() {
    let presence = pair();

    assert_eq!(presence.take_minutes(at(180)), [
        earned(GUILD, ALICE, 3),
        earned(GUILD, BOB, 3)
    ]);
    assert_eq!(presence.take_minutes(at(180)), []);
}

#[test]
fn one_person_alone_earns_nothing() {
    let presence = seated(&[(ALICE, seat(LOUNGE)), (BOB, seat(STUDY))]);

    assert_eq!(presence.take_minutes(at(600)), []);
}

#[test]
fn a_deafened_partner_does_not_count() {
    let presence = seated(&[(ALICE, seat(LOUNGE)), (BOB, deafened(LOUNGE))]);
    assert_eq!(presence.take_minutes(at(600)), []);

    presence.update(GUILD, BOB, Some(seat(LOUNGE)), at(600));
    presence.update(GUILD, BOB, Some(deafened(LOUNGE)), at(720));

    assert_eq!(presence.take_minutes(at(1_200)), [
        earned(GUILD, ALICE, 2),
        earned(GUILD, BOB, 2)
    ]);
}

#[test]
fn a_deafened_third_person_earns_nothing() {
    let presence = seated(&[
        (ALICE, seat(LOUNGE)),
        (BOB, seat(LOUNGE)),
        (CAROL, deafened(LOUNGE)),
    ]);

    assert_eq!(presence.take_minutes(at(60)), [
        earned(GUILD, ALICE, 1),
        earned(GUILD, BOB, 1)
    ]);
}

#[test]
fn bots_do_not_count() {
    let presence = seated(&[(ALICE, seat(LOUNGE)), (BOB, bot(LOUNGE))]);

    assert_eq!(presence.take_minutes(at(600)), []);
}

#[test]
fn the_afk_channel_earns_nothing() {
    let presence = seated(&[(ALICE, seat(AFK)), (BOB, seat(AFK))]);

    assert_eq!(presence.take_minutes(at(600)), []);
}

#[test]
fn making_a_channel_the_afk_channel_stops_earning() {
    let presence = pair();

    presence.set_afk(GUILD, Some(LOUNGE), at(120));
    assert_eq!(presence.take_minutes(at(600)), [
        earned(GUILD, ALICE, 2),
        earned(GUILD, BOB, 2)
    ]);

    presence.set_afk(GUILD, None, at(600));
    assert_eq!(presence.take_minutes(at(660)), [
        earned(GUILD, ALICE, 1),
        earned(GUILD, BOB, 1)
    ]);
}

#[test]
fn the_afk_setting_outlives_an_empty_guild() {
    let presence = seated(&[]);
    assert_eq!(presence.take_minutes(at(60)), []);

    presence.update(GUILD, ALICE, Some(seat(AFK)), at(60));
    presence.update(GUILD, BOB, Some(seat(AFK)), at(60));

    assert_eq!(presence.take_minutes(at(600)), []);
}

#[test]
fn update_returns_the_channels_before_and_after() {
    let presence = Presence::new();
    let moved = |from, to, at| VoiceMove { guild: GUILD, user: ALICE, from, to, at };

    assert_eq!(
        presence.update(GUILD, ALICE, Some(seat(LOUNGE)), at(0)),
        moved(None, Some(LOUNGE), at(0))
    );
    assert_eq!(
        presence.update(GUILD, ALICE, Some(deafened(LOUNGE)), at(1)),
        moved(Some(LOUNGE), Some(LOUNGE), at(1))
    );
    assert_eq!(
        presence.update(GUILD, ALICE, Some(seat(STUDY)), at(2)),
        moved(Some(LOUNGE), Some(STUDY), at(2))
    );
    assert_eq!(presence.channel_of(GUILD, ALICE), Some(STUDY));
    assert_eq!(
        presence.update(GUILD, ALICE, None, at(3)),
        moved(Some(STUDY), None, at(3))
    );
    assert_eq!(presence.update(GUILD, ALICE, None, at(4)), moved(None, None, at(4)));
    assert_eq!(presence.channel_of(GUILD, ALICE), None);
}

#[test]
fn moving_away_ends_the_earning_of_both() {
    let presence = pair();

    presence.update(GUILD, BOB, Some(seat(STUDY)), at(60));

    assert_eq!(presence.take_minutes(at(600)), [
        earned(GUILD, ALICE, 1),
        earned(GUILD, BOB, 1)
    ]);
}

#[test]
fn leaving_keeps_earned_minutes_and_drops_the_remainder_after_the_take() {
    let presence = pair();

    presence.update(GUILD, BOB, None, at(90));
    assert_eq!(presence.take_minutes(at(90)), [
        earned(GUILD, ALICE, 1),
        earned(GUILD, BOB, 1)
    ]);

    presence.update(GUILD, BOB, Some(seat(LOUNGE)), at(90));
    assert_eq!(presence.take_minutes(at(120)), [earned(GUILD, ALICE, 1)]);
}

#[test]
fn the_remainder_is_kept_while_seated() {
    let presence = pair();

    assert_eq!(presence.take_minutes(at(50)), []);
    assert_eq!(presence.take_minutes(at(100)), [
        earned(GUILD, ALICE, 1),
        earned(GUILD, BOB, 1)
    ]);
    assert_eq!(presence.take_minutes(at(120)), [
        earned(GUILD, ALICE, 1),
        earned(GUILD, BOB, 1)
    ]);
}

#[test]
fn a_resync_replaces_stale_seats_and_keeps_earned_time() {
    let presence = pair();

    presence.sync_guild(
        GUILD,
        None,
        [(ALICE, seat(STUDY)), (CAROL, seat(STUDY))],
        at(60),
    );

    assert_eq!(presence.occupants(GUILD, LOUNGE), NOBODY);
    assert_eq!(presence.occupants(GUILD, STUDY), [ALICE, CAROL]);
    assert_eq!(presence.take_minutes(at(120)), [
        earned(GUILD, ALICE, 2),
        earned(GUILD, BOB, 1),
        earned(GUILD, CAROL, 1)
    ]);
}

#[test]
fn dropping_a_guild_keeps_earned_minutes() {
    let presence = pair();

    presence.drop_guild(GUILD, at(120));

    assert_eq!(presence.occupants(GUILD, LOUNGE), NOBODY);
    assert_eq!(presence.take_minutes(at(600)), [
        earned(GUILD, ALICE, 2),
        earned(GUILD, BOB, 2)
    ]);
    assert_eq!(presence.take_minutes(at(1_200)), []);
}

#[test]
fn put_back_minutes_are_taken_again() {
    let presence = pair();
    let taken = presence.take_minutes(at(90));

    presence.put_back(&taken);

    assert_eq!(presence.take_minutes(at(90)), taken);
    assert_eq!(presence.take_minutes(at(120)), [
        earned(GUILD, ALICE, 1),
        earned(GUILD, BOB, 1)
    ]);
}

#[test]
fn minutes_can_be_put_back_after_the_guild_is_gone() {
    let presence = pair();
    presence.drop_guild(GUILD, at(60));
    let taken = presence.take_minutes(at(60));

    presence.put_back(&taken);

    assert_eq!(presence.take_minutes(at(600)), taken);
    assert_eq!(presence.take_minutes(at(600)), []);
}

#[test]
fn a_clock_going_backwards_adds_nothing() {
    let presence = pair();

    presence.set_afk(GUILD, None, at(-600));

    assert_eq!(presence.take_minutes(at(-600)), []);
    assert_eq!(presence.take_minutes(at(-540)), [
        earned(GUILD, ALICE, 1),
        earned(GUILD, BOB, 1)
    ]);
}

#[test]
fn guilds_are_independent() {
    let presence = pair();
    presence.sync_guild(
        OTHER_GUILD,
        None,
        [(ALICE, seat(LOUNGE)), (CAROL, seat(LOUNGE))],
        at(60),
    );
    presence.update(GUILD, ALICE, None, at(120));

    assert_eq!(presence.channel_of(GUILD, ALICE), None);
    assert_eq!(presence.channel_of(OTHER_GUILD, ALICE), Some(LOUNGE));
    assert_eq!(presence.take_minutes(at(240)), [
        earned(GUILD, ALICE, 2),
        earned(GUILD, BOB, 2),
        earned(OTHER_GUILD, ALICE, 3),
        earned(OTHER_GUILD, CAROL, 3)
    ]);
}

#[test]
fn occupants_are_sorted_and_humans_leave_out_only_bots() {
    let presence = seated(&[
        (CAROL, seat(LOUNGE)),
        (BOB, bot(LOUNGE)),
        (ALICE, deafened(LOUNGE)),
    ]);

    assert_eq!(presence.occupants(GUILD, LOUNGE), [ALICE, BOB, CAROL]);
    assert_eq!(presence.humans(GUILD, LOUNGE), [ALICE, CAROL]);
    assert_eq!(presence.humans(OTHER_GUILD, LOUNGE), NOBODY);
}
