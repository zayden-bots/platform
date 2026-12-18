use zayden_app::tasks::debounce::{bucket_key, retry_key};

#[test]
fn bucket_key_matches_counting_format() {
    assert_eq!(
        bucket_key("counting:sync", 0x1234, 1_000, 120),
        "counting:sync:0000000000001234:8"
    );
}

#[test]
fn zero_delay_uses_now_as_bucket() {
    assert_eq!(bucket_key("p", 1, 255, 0), "p:0000000000000001:ff");
}

#[test]
fn retry_key_appends_attempt() {
    assert_eq!(retry_key("base", 2), "base:r2");
}
