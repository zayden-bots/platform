use std::time::Duration;

use serenity::all::{GenericChannelId, GuildId, UserId};
use zayden_app::entitlement::Tier;
use zayden_core::cooldown::{CooldownPeriod, message, whole_secs};
use zayden_core::{Cooldown, CooldownScope, CooldownSubject, Cooldowns};

#[test]
fn first_acquire_starts_then_blocks() {
    let cooldowns = Cooldowns::<u64>::new();
    let period = Duration::from_secs(5);

    assert!(cooldowns.try_acquire(1, period).is_ok());
    let Err(remaining) = cooldowns.try_acquire(1, period) else {
        panic!("second acquire should be blocked");
    };
    assert!(remaining > Duration::ZERO && remaining <= period);
}

#[test]
fn keys_are_independent() {
    let cooldowns = Cooldowns::<u64>::new();
    let period = Duration::from_secs(5);

    assert!(cooldowns.try_acquire(1, period).is_ok());
    assert!(cooldowns.try_acquire(2, period).is_ok());
}

#[test]
fn expires_after_period() {
    let cooldowns = Cooldowns::<u64>::new();
    let period = Duration::from_millis(50);

    assert!(cooldowns.try_acquire(1, period).is_ok());
    assert!(cooldowns.try_acquire(1, period).is_err());
    std::thread::sleep(Duration::from_millis(80));
    assert!(cooldowns.try_acquire(1, period).is_ok());
}

#[test]
fn per_entry_periods() {
    let cooldowns = Cooldowns::<u64>::new();

    assert!(cooldowns.try_acquire(1, Duration::from_millis(50)).is_ok());
    assert!(cooldowns.try_acquire(2, Duration::from_secs(10)).is_ok());
    std::thread::sleep(Duration::from_millis(80));
    assert!(cooldowns.try_acquire(1, Duration::from_millis(50)).is_ok());
    assert!(cooldowns.try_acquire(2, Duration::from_secs(10)).is_err());
}

#[test]
fn release_ends_early() {
    let cooldowns = Cooldowns::<u64>::new();
    let period = Duration::from_secs(5);

    let lease = cooldowns.try_acquire(1, period).unwrap();
    cooldowns.release(1, lease);
    assert!(cooldowns.try_acquire(1, period).is_ok());
}

#[test]
fn stale_lease_does_not_release_newer_window() {
    let cooldowns = Cooldowns::<u64>::new();
    let period = Duration::from_millis(50);

    let lease1 = cooldowns.try_acquire(1, period).unwrap();
    std::thread::sleep(Duration::from_millis(80));
    assert!(cooldowns.try_acquire(1, period).is_ok());
    cooldowns.release(1, lease1);
    assert!(cooldowns.try_acquire(1, period).is_err());
}

#[test]
fn shortened_period_applies_immediately() {
    let cooldowns = Cooldowns::<u64>::new();

    assert!(cooldowns.try_acquire(1, Duration::from_secs(10)).is_ok());
    std::thread::sleep(Duration::from_millis(60));
    assert!(cooldowns.try_acquire(1, Duration::from_millis(50)).is_ok());
}

#[test]
fn whole_secs_rounds_up_with_a_minimum_of_one() {
    assert_eq!(whole_secs(Duration::from_millis(1500)), 2);
    assert_eq!(whole_secs(Duration::from_millis(1)), 1);
    assert_eq!(whole_secs(Duration::ZERO), 1);
    assert_eq!(whole_secs(Duration::from_secs(3)), 3);
}

#[test]
fn release_on_error_is_opt_in() {
    let base = Cooldown::new(Duration::from_secs(1), CooldownScope::User);
    assert!(!base.release_on_error);
    assert!(
        !Cooldown::tiered(None, None, None, CooldownScope::User).release_on_error
    );

    let opted = base.release_on_error();
    assert!(opted.release_on_error);
    assert!(opted.shared("bucket").with_message("Slow down.").release_on_error);
}

#[test]
fn subject_resolution() {
    let (g, c, u) = (GuildId::new(1), GenericChannelId::new(2), UserId::new(3));
    let period = Duration::from_secs(1);
    let subject = |scope, guild| Cooldown::new(period, scope).subject(guild, c, u);

    assert_eq!(
        subject(CooldownScope::GuildUser, Some(g)),
        CooldownSubject::GuildUser(g, u)
    );
    assert_eq!(subject(CooldownScope::GuildUser, None), CooldownSubject::User(u));
    assert_eq!(subject(CooldownScope::Guild, None), CooldownSubject::User(u));
    assert_eq!(subject(CooldownScope::Guild, Some(g)), CooldownSubject::Guild(g));
    assert_eq!(subject(CooldownScope::User, Some(g)), CooldownSubject::User(u));
    assert_eq!(
        subject(CooldownScope::Channel, Some(g)),
        CooldownSubject::Channel(c)
    );
}

#[test]
fn message_rounds_up() {
    assert_eq!(
        message(None, Duration::from_millis(1500), 1000),
        "You're on cooldown. Try again <t:1002:R>."
    );
    assert!(message(None, Duration::from_millis(1), 1000).ends_with("<t:1001:R>."));
    assert!(message(None, Duration::ZERO, 1000).ends_with("<t:1001:R>."));
}

#[test]
fn message_uses_custom_lead() {
    assert_eq!(
        message(
            Some("You've drawn a tree recently."),
            Duration::from_millis(1500),
            1000
        ),
        "You've drawn a tree recently. Try again <t:1002:R>."
    );
}

#[test]
fn fixed_period_applies_to_every_tier() {
    let cooldown = Cooldown::new(Duration::from_secs(5), CooldownScope::User);
    for tier in [Tier::Free, Tier::Pro, Tier::Ultra] {
        assert_eq!(cooldown.period_for(tier), Some(Duration::from_secs(5)));
    }
}

#[test]
fn tiered_period_per_tier() {
    let cooldown = Cooldown::tiered(
        Some(Duration::from_secs(60)),
        Some(Duration::from_secs(20)),
        None,
        CooldownScope::GuildUser,
    );
    assert_eq!(cooldown.period_for(Tier::Free), Some(Duration::from_secs(60)));
    assert_eq!(cooldown.period_for(Tier::Pro), Some(Duration::from_secs(20)));
    assert_eq!(cooldown.period_for(Tier::Ultra), None);
}

#[test]
fn shared_bucket_overrides_command_name() {
    let base = Cooldown::new(Duration::from_secs(1), CooldownScope::User);
    assert_eq!(base.bucket_or("coinflip"), "coinflip");
    assert_eq!(
        base.shared("gambling:games").bucket_or("coinflip"),
        "gambling:games"
    );
}

#[test]
fn builders_keep_other_fields() {
    let period = Duration::from_secs(3);
    let cooldown = Cooldown::new(period, CooldownScope::Guild)
        .shared("bucket")
        .with_message("Slow down.");
    assert_eq!(cooldown.period, CooldownPeriod::Fixed(period));
    assert_eq!(cooldown.scope, CooldownScope::Guild);
    assert_eq!(cooldown.bucket, Some("bucket"));
    assert_eq!(cooldown.message, Some("Slow down."));
}
