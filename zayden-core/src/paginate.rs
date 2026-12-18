use serenity::all::{ButtonStyle, CreateActionRow};

use crate::builders::button;

pub const PAGE_SIZE: u32 = 10;

#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "clamped to u32::MAX before the cast"
)]
pub const fn page_of_rank(rank: u64, size: u32) -> u32 {
    let size = if size == 0 { 1 } else { size as u64 };
    let rank = if rank == 0 { 1 } else { rank };
    let page = (rank - 1) / size + 1;
    if page > u32::MAX as u64 { u32::MAX } else { page as u32 }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub page: u32,
    pub size: u32,
}

impl Window {
    #[must_use]
    pub const fn new(page: u32, size: u32) -> Self {
        Self {
            page: if page == 0 { 1 } else { page },
            size: if size == 0 { 1 } else { size },
        }
    }

    #[must_use]
    pub const fn offset(&self) -> i64 {
        (self.page as i64 - 1).saturating_mul(self.size as i64)
    }

    #[must_use]
    pub const fn fetch_limit(&self) -> i64 {
        self.size as i64 + 1
    }

    #[must_use]
    pub fn split<T>(&self, mut rows: Vec<T>) -> (Vec<T>, bool) {
        let size = self.size as usize;
        let has_next = rows.len() > size;
        rows.truncate(size);
        (rows, has_next)
    }
}

#[must_use]
pub fn parse_page(s: &str, max: u32) -> Option<u32> {
    if s.is_empty()
        || s.starts_with('0')
        || !s.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    s.parse::<u32>().ok().filter(|page| (1..=max).contains(page))
}

pub struct Nav {
    pub prev: String,
    pub me: Option<String>,
    pub next: String,
    pub page: u32,
    pub has_next: bool,
}

pub fn nav_row(nav: Nav) -> CreateActionRow<'static> {
    let mut buttons =
        vec![button(nav.prev, "◀", ButtonStyle::Secondary).disabled(nav.page <= 1)];
    if let Some(me) = nav.me {
        buttons.push(button(me, "🎯", ButtonStyle::Primary));
    }
    buttons
        .push(button(nav.next, "▶", ButtonStyle::Secondary).disabled(!nav.has_next));
    CreateActionRow::buttons(buttons)
}
