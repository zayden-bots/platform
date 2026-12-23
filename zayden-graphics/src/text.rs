const ELLIPSIS: char = '\u{2026}';

#[must_use]
pub fn escape_xml(value: &str) -> String {
    let mut out = String::with_capacity(value.len());

    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }

    out
}

/// Drops control, bidi and pictographic characters, which the fonts can't draw, and
/// shortens. `None` when nothing is left.
#[must_use]
pub fn clean(text: &str, max_chars: usize) -> Option<String> {
    let cleaned: String = text
        .chars()
        .filter(|c| !is_control_or_bidi(*c) && !is_pictographic(*c))
        .collect();

    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");

    if collapsed.is_empty() || max_chars == 0 {
        return None;
    }

    if collapsed.chars().count() > max_chars {
        let mut kept: String = collapsed.chars().take(max_chars - 1).collect();
        kept.push(ELLIPSIS);
        Some(kept)
    } else {
        Some(collapsed)
    }
}

/// An estimate in the units of `font_size`, made without loading a font.
#[must_use]
pub fn width(text: &str, font_size: f32) -> f32 {
    text.chars().map(advance_ems).sum::<f32>() * font_size
}

/// Cuts `text` and adds an ellipsis when it is wider than `max_width`.
#[must_use]
pub fn fit(text: &str, font_size: f32, max_width: f32) -> String {
    if width(text, font_size) <= max_width {
        return text.to_string();
    }

    let mut kept = String::new();
    let budget = max_width - width("\u{2026}", font_size);

    for c in text.chars() {
        kept.push(c);

        if width(&kept, font_size) > budget {
            kept.pop();
            break;
        }
    }

    format!("{}{ELLIPSIS}", kept.trim_end())
}

fn is_control_or_bidi(c: char) -> bool {
    let code = u32::from(c);

    c.is_control()
        || (0x007F..=0x009F).contains(&code)
        // LRM/RLM, the LRE..RLO overrides, PDF, and the isolate controls.
        || matches!(code, 0x200B..=0x200F | 0x202A..=0x202E | 0x2066..=0x2069)
}

fn is_pictographic(c: char) -> bool {
    let code = u32::from(c);

    matches!(
        code,
        0x2600..=0x27BF        // Misc Symbols, Dingbats
            | 0x2B00..=0x2BFF  // Misc Symbols and Arrows
            | 0x20E3           // Combining enclosing keycap
            | 0xFE00..=0xFE0F  // Variation selectors
            | 0x1F000..=0x1FAFF // Emoji planes, incl. regional indicators
    )
}

const fn advance_ems(c: char) -> f32 {
    match c {
        'i' | 'l' | 'I' | 'j' | 't' | 'f' | 'r' | '.' | ',' | ':' | ';' | '\''
        | '|' | '!' | '[' | ']' | '(' | ')' => 0.30,
        'm' | 'w' | 'M' | 'W' | '@' => 0.88,
        ' ' => 0.28,
        c if c.is_ascii_uppercase() || c.is_ascii_digit() => 0.60,
        c if c.is_ascii() => 0.52,
        // Non-Latin scripts are typically much wider per glyph.
        _ => 0.95,
    }
}
