use std::sync::atomic::{AtomicUsize, Ordering};

use zayden_core::feed::{decode_hex, fan_out};

#[test]
fn decodes_valid_hex() {
    assert_eq!(decode_hex("00ff10"), Some(vec![0, 255, 16]));
    assert_eq!(decode_hex("AbCd"), Some(vec![0xab, 0xcd]));
}

#[test]
fn empty_input_decodes_to_empty() {
    assert_eq!(decode_hex(""), Some(Vec::new()));
}

#[test]
fn rejects_odd_length_and_non_hex() {
    assert_eq!(decode_hex("abc"), None);
    assert_eq!(decode_hex("zz"), None);
}

#[tokio::test]
async fn fan_out_runs_every_item() {
    let seen = AtomicUsize::new(0);

    fan_out(0..25, 4, |_| async {
        seen.fetch_add(1, Ordering::SeqCst);
    })
    .await;

    assert_eq!(seen.load(Ordering::SeqCst), 25);
}
