use secrecy::{ExposeSecret, SecretString};
use zayden_app::applications::{ApplicationError, Keyring, SealedMessage};

const KEY_1: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";
const KEY_2: &str = "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=";
const APPLICATION: i64 = 1_385_991_157_762_359_417;
const TOKEN: &str = "not.a-real.token";

#[expect(
    clippy::unwrap_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
fn keyring(active: &str) -> Keyring {
    Keyring::parse(&format!("1:{KEY_1}, 2:{KEY_2}"), active).unwrap()
}

#[test]
fn a_sealed_token_opens_to_the_original() {
    let keys = keyring("1");
    let sealed =
        keys.seal(APPLICATION, &SecretString::from(TOKEN.to_owned())).unwrap();

    assert_eq!(sealed.key_id, 1);
    assert_eq!(keys.open(APPLICATION, &sealed).unwrap().expose_secret(), TOKEN);
}

#[test]
fn seal_webhook_round_trips() {
    let keys = keyring("1");
    let sealed = keys
        .seal_webhook(APPLICATION, &SecretString::from(TOKEN.to_owned()))
        .unwrap();

    assert_eq!(
        keys.open_webhook(APPLICATION, &sealed).unwrap().expose_secret(),
        TOKEN
    );
}

#[test]
fn a_webhook_seal_does_not_open_as_an_application_token() {
    let keys = keyring("1");
    let sealed = keys
        .seal_webhook(APPLICATION, &SecretString::from(TOKEN.to_owned()))
        .unwrap();

    assert!(keys.open(APPLICATION, &sealed).is_err());
}

#[test]
fn a_message_only_opens_as_itself() {
    let keys = keyring("1");
    let of = SealedMessage { message: APPLICATION, guild: 1, author: 50 };
    let sealed =
        keys.seal_message(of, &SecretString::from("hello".to_owned())).unwrap();

    assert_eq!(keys.open_message(of, &sealed).unwrap().expose_secret(), "hello");
    for other in [
        SealedMessage { message: APPLICATION + 1, ..of },
        SealedMessage { guild: 2, ..of },
        SealedMessage { author: 51, ..of },
    ] {
        assert!(keys.open_message(other, &sealed).is_err(), "{other:?}");
    }
    assert!(keys.open_webhook(APPLICATION, &sealed).is_err());
    assert!(keys.open(APPLICATION, &sealed).is_err());
}

#[test]
fn sealing_twice_uses_fresh_nonces() {
    let keys = keyring("1");
    let token = SecretString::from(TOKEN.to_owned());

    let first = keys.seal(APPLICATION, &token).unwrap();
    let second = keys.seal(APPLICATION, &token).unwrap();

    assert_ne!(first.nonce, second.nonce);
    assert_ne!(first.ciphertext, second.ciphertext);
}

#[test]
fn a_token_moved_to_another_application_fails_to_open() {
    let keys = keyring("1");
    let sealed =
        keys.seal(APPLICATION, &SecretString::from(TOKEN.to_owned())).unwrap();

    assert!(matches!(
        keys.open(APPLICATION + 1, &sealed),
        Err(ApplicationError::Decrypt(_))
    ));
}

#[test]
fn a_tampered_ciphertext_fails_to_open() {
    let keys = keyring("1");
    let mut sealed =
        keys.seal(APPLICATION, &SecretString::from(TOKEN.to_owned())).unwrap();
    if let Some(byte) = sealed.ciphertext.first_mut() {
        *byte ^= 1;
    }

    assert!(matches!(
        keys.open(APPLICATION, &sealed),
        Err(ApplicationError::Decrypt(_))
    ));
}

#[test]
fn a_token_sealed_under_a_retired_key_still_opens_after_rotation() {
    let sealed = keyring("1")
        .seal(APPLICATION, &SecretString::from(TOKEN.to_owned()))
        .unwrap();

    let rotated = keyring("2");

    assert_eq!(rotated.active_key_id(), 2);
    assert_eq!(rotated.open(APPLICATION, &sealed).unwrap().expose_secret(), TOKEN);
}

#[test]
fn a_token_sealed_under_an_unloaded_key_is_refused() {
    let sealed = keyring("2")
        .seal(APPLICATION, &SecretString::from(TOKEN.to_owned()))
        .unwrap();

    let only_first = Keyring::parse(&format!("1:{KEY_1}"), "1").unwrap();

    assert!(matches!(
        only_first.open(APPLICATION, &sealed),
        Err(ApplicationError::UnknownKey(2))
    ));
}

#[test]
fn a_different_key_under_the_same_id_fails_to_open() {
    let sealed = Keyring::parse(&format!("1:{KEY_1}"), "1")
        .unwrap()
        .seal(APPLICATION, &SecretString::from(TOKEN.to_owned()))
        .unwrap();

    let swapped = Keyring::parse(&format!("1:{KEY_2}"), "1").unwrap();

    assert!(matches!(
        swapped.open(APPLICATION, &sealed),
        Err(ApplicationError::Decrypt(_))
    ));
}

#[test]
fn an_active_key_that_is_not_loaded_is_rejected() {
    assert!(matches!(
        Keyring::parse(&format!("1:{KEY_1}"), "3"),
        Err(ApplicationError::UnknownKey(3))
    ));
}

#[test]
fn a_short_key_is_rejected() {
    assert!(matches!(
        Keyring::parse("1:AQID", "1"),
        Err(ApplicationError::KeyLength { id: 1, .. })
    ));
}

#[test]
fn a_duplicated_key_id_is_rejected() {
    assert!(matches!(
        Keyring::parse(&format!("1:{KEY_1},1:{KEY_2}"), "1"),
        Err(ApplicationError::InvalidKeySpec(_))
    ));
}

#[test]
fn debug_output_never_contains_secrets() {
    let token = SecretString::from(TOKEN.to_owned());
    let keys = keyring("1");

    let printed = format!("{token:?} {keys:?}");

    assert!(!printed.contains(TOKEN));
    assert!(!printed.contains(KEY_1));
    assert!(!printed.contains(KEY_2));
}
