use zayden_core::display_safe;

#[test]
fn display_safe_escapes_markdown() {
    assert_eq!(
        display_safe(r"a*b_c~d`e|f>g<h#i[j]k(l)m-n\o"),
        r"a\*b\_c\~d\`e\|f\>g\<h\#i\[j\]k\(l\)m\-n\\o"
    );
}

#[test]
fn display_safe_defuses_mentions() {
    assert_eq!(display_safe("@everyone"), "@\u{200B}everyone");
}

#[test]
fn display_safe_drops_control_characters_and_trims() {
    assert_eq!(display_safe("  a\nb\u{0}c\t "), "abc");
}

#[test]
fn display_safe_truncates_on_a_character_boundary() {
    let long = "a".repeat(40);
    assert_eq!(display_safe(&long), format!("{}…", "a".repeat(32)));
    assert_eq!(display_safe(&"a".repeat(32)), "a".repeat(32));
    let wide = "é".repeat(40);
    assert_eq!(display_safe(&wide), format!("{}…", "é".repeat(32)));
    let emoji = "😀".repeat(33);
    assert_eq!(display_safe(&emoji), format!("{}…", "😀".repeat(32)));
}

#[test]
fn display_safe_falls_back_when_empty() {
    assert_eq!(display_safe(""), "Unknown");
    assert_eq!(display_safe(" \n\u{7} "), "Unknown");
}
