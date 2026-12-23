use zayden_graphics::text::{clean, escape_xml, fit, width};

#[test]
fn markup_characters_are_escaped() {
    assert_eq!(
        escape_xml(r#"<a href="x">Tom & 'Jerry'</a>"#),
        "&lt;a href=&quot;x&quot;&gt;Tom &amp; &apos;Jerry&apos;&lt;/a&gt;"
    );
}

#[test]
fn undrawable_characters_are_dropped_and_spaces_collapsed() {
    assert_eq!(
        clean("  \u{202E}Ada\u{200B}  \u{1F600} Love\u{2764}\u{FE0F}lace\u{7} ", 32)
            .as_deref(),
        Some("Ada Lovelace")
    );
}

#[test]
fn nothing_left_is_none() {
    assert_eq!(clean("", 32), None);
    assert_eq!(clean(" \u{1F600}\u{2066} ", 32), None);
    assert_eq!(clean("Ada", 0), None);
}

#[test]
fn a_long_text_is_shortened_to_the_limit() {
    assert_eq!(clean("abcde", 5).as_deref(), Some("abcde"));
    assert_eq!(clean("abcdef", 5).as_deref(), Some("abcd\u{2026}"));
    assert_eq!(clean("éééééé", 3).as_deref(), Some("éé\u{2026}"));
}

#[test]
fn width_grows_with_the_font_and_the_glyphs() {
    assert!(width("mmm", 14.0) > width("iii", 14.0));
    assert!(width("name", 28.0) > width("name", 14.0));
    assert!(width("", 14.0).abs() < f32::EPSILON);
}

#[test]
fn a_text_that_fits_is_unchanged() {
    assert_eq!(fit("Ada", 14.0, 200.0), "Ada");
}

#[test]
fn a_wide_text_is_cut_to_the_room() {
    let fitted = fit("Ada Lovelace of Somewhere Far Away", 14.0, 80.0);

    assert!(fitted.ends_with('\u{2026}'));
    assert!(!fitted.ends_with(" \u{2026}"));
    assert!(fitted.starts_with("Ada"));
    assert!(width(&fitted, 14.0) <= 80.0);
}

#[test]
fn no_room_leaves_only_the_ellipsis() {
    assert_eq!(fit("Ada", 14.0, 1.0), "\u{2026}");
}
