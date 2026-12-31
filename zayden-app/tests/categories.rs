use zayden_app::categories::Categories;

const GUILD: i64 = 1;
const OTHER: i64 = 2;
const CATEGORY: i64 = 50;

#[test]
fn a_channel_has_the_category_it_was_last_seen_in() {
    let categories = Categories::new();
    categories.sync_guild(GUILD, [(10, Some(CATEGORY)), (11, None)]);
    assert_eq!(categories.around(GUILD, 10), [10, CATEGORY]);
    assert_eq!(categories.around(GUILD, 11), [11]);
    assert_eq!(categories.around(OTHER, 10), [10]);

    categories.set(GUILD, 11, Some(51));
    categories.set(GUILD, 10, None);
    assert_eq!(categories.around(GUILD, 11), [11, 51]);
    assert_eq!(categories.around(GUILD, 10), [10]);

    categories.sync_guild(GUILD, [(12, Some(CATEGORY))]);
    assert_eq!(categories.around(GUILD, 11), [11], "a sync replaces what was known");
    assert_eq!(categories.around(GUILD, 12), [12, CATEGORY]);

    categories.drop_guild(GUILD);
    assert_eq!(categories.around(GUILD, 12), [12]);
}

#[test]
fn a_thread_is_in_its_channel_and_its_category() {
    let categories = Categories::new();
    categories.sync_guild(GUILD, [(10, Some(CATEGORY)), (90, Some(10))]);
    assert_eq!(categories.around(GUILD, 90), [90, 10, CATEGORY]);

    categories.set(GUILD, 10, None);
    assert_eq!(categories.around(GUILD, 90), [90, 10]);
}
