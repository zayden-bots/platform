use zayden_core::paginate::{PAGE_SIZE, Window, page_of_rank, parse_page};

#[test]
fn rank_maps_to_one_based_page() {
    assert_eq!(page_of_rank(0, 10), 1);
    assert_eq!(page_of_rank(1, 10), 1);
    assert_eq!(page_of_rank(10, 10), 1);
    assert_eq!(page_of_rank(11, 10), 2);
    assert_eq!(page_of_rank(20, 10), 2);
    assert_eq!(page_of_rank(21, 10), 3);
}

#[test]
fn rank_page_saturates_and_tolerates_zero_size() {
    assert_eq!(page_of_rank(u64::MAX, 1), u32::MAX);
    assert_eq!(page_of_rank(5, 0), 5);
}

#[test]
fn window_clamps_page_and_size() {
    assert_eq!(Window::new(0, 10).page, 1);
    assert_eq!(Window::new(1, 0).size, 1);
}

#[test]
fn window_offset_and_limit() {
    let window = Window::new(3, PAGE_SIZE);
    assert_eq!(window.offset(), 20);
    assert_eq!(window.fetch_limit(), 11);
    assert_eq!(Window::new(1, 10).offset(), 0);
}

#[test]
fn split_reports_next_page() {
    let window = Window::new(1, 10);

    let (rows, has_next) = window.split((0..11).collect());
    assert_eq!(rows.len(), 10);
    assert!(has_next);

    let (rows, has_next) = window.split((0..10).collect());
    assert_eq!(rows.len(), 10);
    assert!(!has_next);
}

#[test]
fn parse_page_accepts_canonical_numbers_in_range() {
    assert_eq!(parse_page("1", 1000), Some(1));
    assert_eq!(parse_page("1000", 1000), Some(1000));
}

#[test]
fn parse_page_rejects_everything_else() {
    for input in ["", "01", "0", "x", "1x", "-1", "+1", "1001", "99999999999"] {
        assert_eq!(parse_page(input, 1000), None, "{input:?}");
    }
}
