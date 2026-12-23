use zayden_core::answer::{fold, key, matches};

#[test]
fn an_exact_title_matches() {
    assert!(matches("WarGames: The Dead Code", "WarGames: The Dead Code"));
}

#[test]
fn punctuation_and_case_are_ignored() {
    assert!(matches("WarGames: The Dead Code", "war games the dead code"));
    assert!(matches("Spider-Man: No Way Home", "spider man no way home"));
}

#[test]
fn a_single_typo_in_a_long_title_is_forgiven() {
    assert!(matches("WarGames: The Dead Code", "WarGames: The Dead Cod"));
    assert!(matches("The Shawshank Redemption", "the shawshank redemtion"));
}

#[test]
fn a_leading_article_is_optional() {
    assert!(matches("The Matrix", "Matrix"));
    assert!(matches("Matrix", "The Matrix"));
}

#[test]
fn an_ampersand_matches_the_word() {
    assert!(matches("Fast & Furious", "Fast and Furious"));
}

#[test]
fn accents_are_folded() {
    assert!(matches("Amélie", "amelie"));
    assert!(matches("Léon: The Professional", "leon the professional"));
}

#[test]
fn a_trailing_year_is_ignored() {
    assert!(matches("The Thing", "The Thing (1982)"));
}

#[test]
fn sequel_numbers_must_match() {
    assert!(!matches("Fast and Furious 5", "Fast and Furious 6"));
    assert!(!matches("Fast and Furious 5", "Fast and Furious"));
    assert!(!matches("Fast and Furious", "Fast and Furious 5"));
}

#[test]
fn roman_numerals_are_read_as_numbers() {
    assert!(matches("Rocky II", "Rocky 2"));
    assert!(!matches("Rocky II", "Rocky III"));
    assert!(!matches("Rocky II", "Rocky 3"));
}

#[test]
fn a_year_shaped_title_is_still_a_number() {
    assert!(matches("1917", "1917"));
    assert!(!matches("1917", "2012"));
}

#[test]
fn short_titles_must_be_exact() {
    assert!(!matches("Alien", "Aliens"));
    assert!(!matches("Up", "Us"));
}

#[test]
fn a_different_film_does_not_match() {
    assert!(!matches("WarGames: The Dead Code", "WarGames"));
    assert!(!matches("The Shawshank Redemption", "The Green Mile"));
    assert!(!matches("The Matrix", ""));
}

#[test]
fn canonical_numerals_up_to_39_are_numbers() {
    assert!(matches("Henry VIII", "Henry 8"));
    assert!(matches("Rocky XIV", "Rocky 14"));
    assert!(matches("Part XX: Again", "part 20 again"));
    assert!(matches("Final Fantasy XXXIX", "Final Fantasy 39"));
}

#[test]
fn other_runs_of_numeral_letters_stay_words() {
    for (word, number) in
        [("IIII", 4), ("VX", 5), ("IIX", 8), ("XXXX", 40), ("XL", 40)]
    {
        assert!(!matches(&format!("Rocky {word}"), &format!("Rocky {number}")));
        assert_eq!(key(&format!("Rocky {word}")), format!("rocky{}", fold(word)));
    }
}

#[test]
fn a_single_letter_numeral_counts_only_as_the_last_of_several_words() {
    assert!(matches("World War I", "World War 1"));
    assert!(matches("Rocky V", "Rocky 5"));
    assert!(matches("Final Fantasy X", "Final Fantasy 10"));
    assert!(matches("Rocky V (1990)", "Rocky 5"));
    assert!(matches("I, Robot", "I Robot"));
    assert!(!matches("I, Robot", "1 Robot"));
    assert!(!matches("V for Vendetta", "5 for Vendetta"));
    assert!(!matches("X", "10"));
}

#[test]
fn text_with_nothing_to_compare_must_be_the_same() {
    assert!(matches("The", "the"));
    assert!(matches("!!!", " !!! "));
    assert!(!matches("!!!", "???"));
    assert!(!matches("!!!", ""));
    assert!(!matches("The", "A"));
    assert!(!matches("The", "th e"));
}

#[test]
fn folding_lowercases_and_drops_diacritics() {
    assert_eq!(fold("Amélie ÆSIR Straße"), "amelie aesir strasse");
}

#[test]
fn a_key_is_the_letters_then_the_numbers() {
    assert_eq!(key("Blade Runner 2049"), "bladerunner|2049");
    assert_eq!(key("The Matrix"), "matrix");
    assert_eq!(key("Rocky II"), key("rocky 2"));
    assert_eq!(key(" !!! "), "!!!");
    assert_ne!(key("1 2"), key("12"));
    assert_ne!(key("The"), key("th e"));
    assert_ne!(key("The"), key("The The"));
}

#[test]
fn equal_keys_mean_the_texts_match() {
    let texts = [
        "",
        "!!!",
        "???",
        "The",
        "the",
        "th e",
        "The The",
        "A",
        "A A",
        "The |",
        "(1984)",
        "1984",
        "1 2",
        "12",
        "bladerunner|2049",
        "Blade Runner 2049",
        "World War I",
        "World War 1",
        "I, Robot",
        "X",
        "The X",
        "10",
    ];

    for a in texts {
        for b in texts {
            if key(a) == key(b) {
                assert!(matches(a, b), "{a:?} and {b:?} share a key");
            }
        }
    }
}

#[test]
fn fold_drops_combining_marks() {
    assert_eq!(fold("Cafe\u{301}"), "cafe");
    assert_eq!(fold("Café"), "cafe");
}
