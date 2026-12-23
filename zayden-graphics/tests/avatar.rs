use zayden_graphics::avatar::url;

const USER: u64 = 80_351_110_224_678_912;

#[test]
fn a_hash_points_at_the_user_picture() {
    assert_eq!(
        url(USER, Some("abc"), 64),
        "https://cdn.discordapp.com/avatars/80351110224678912/abc.png?size=64"
    );
}

#[test]
fn the_size_is_the_next_power_of_two_within_bounds() {
    for (wanted, requested) in [
        (0, 16),
        (1, 16),
        (16, 16),
        (17, 32),
        (48, 64),
        (200, 256),
        (257, 256),
        (u32::MAX, 256),
    ] {
        assert!(
            url(USER, Some("abc"), wanted).ends_with(&format!("?size={requested}")),
            "{wanted} should request {requested}"
        );
    }
}

#[test]
fn no_hash_gives_the_default_picture_of_the_user() {
    assert_eq!(
        url(USER, None, 64),
        format!("https://cdn.discordapp.com/embed/avatars/{}.png", (USER >> 22) % 6)
    );
    assert_eq!(url(7 << 22, None, 64), url(1 << 22, None, 512));
}
