use serenity::all::User;

const FENCE: &str = "```";
const CLOSING_FENCE: &str = "\n```";

#[must_use]
pub fn truncate(content: &str, limit: usize, ellipsis: &str) -> String {
    if content.chars().count() <= limit {
        return content.to_owned();
    }

    let budget = limit.saturating_sub(ellipsis.chars().count());

    let mut out = cut(content, budget);
    close_fence(&mut out);
    if out.chars().count() > budget {
        out = cut(content, budget.saturating_sub(CLOSING_FENCE.len()));
        close_fence(&mut out);
    }
    out.push_str(ellipsis);
    out
}

fn cut(content: &str, budget: usize) -> String {
    let end = content
        .char_indices()
        .nth(budget)
        .map_or(content.len(), |(index, _c)| index);
    let head = content.get(..end).unwrap_or(content);

    let boundary = head
        .rfind("\n\n")
        .or_else(|| head.rfind('\n'))
        .filter(|index| *index * 2 > head.len())
        .unwrap_or(head.len());

    head.get(..boundary).unwrap_or(head).trim_end().to_owned()
}

pub fn close_fence(out: &mut String) {
    if out.matches(FENCE).count() % 2 == 1 {
        out.push_str(CLOSING_FENCE);
    }
}

#[must_use]
pub fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(
            c,
            '\\' | '*' | '_' | '~' | '|' | '`' | '>' | '[' | ']' | '(' | ')' | '#'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Lists the first `shown` ids as mentions, then `+N more`; `-` when empty.
#[must_use]
pub fn mentions(ids: &[u64], shown: usize) -> String {
    if ids.is_empty() {
        return "-".to_owned();
    }
    let listed = ids
        .iter()
        .take(shown)
        .map(|id| format!("<@{id}>"))
        .collect::<Vec<_>>()
        .join(" ");
    match ids.len().checked_sub(shown) {
        Some(extra) if extra > 0 => format!("{listed} +{extra} more"),
        _ => listed,
    }
}

#[must_use]
pub fn display_name<'a>(user: &'a User, nick: Option<&'a str>) -> &'a str {
    nick.unwrap_or_else(|| user.display_name())
}
