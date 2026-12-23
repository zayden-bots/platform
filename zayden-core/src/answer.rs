use std::fmt::Write as _;

const ARTICLES: &[&str] = &["the", "a", "an"];

const LETTERS_PER_TYPO: usize = 8;

#[must_use]
pub fn matches(answer: &str, guess: &str) -> bool {
    let expected = normalize(answer);
    let given = normalize(guess);

    if expected.is_empty() || given.is_empty() {
        return fold(answer.trim()) == fold(guess.trim());
    }

    if expected.numbers != given.numbers {
        return false;
    }

    if expected.letters == given.letters {
        return true;
    }

    let tolerance = expected.letters.len() / LETTERS_PER_TYPO;
    let length_gap = expected.letters.len().abs_diff(given.letters.len());

    if tolerance == 0 || length_gap > tolerance {
        return false;
    }

    distance(&expected.letters, &given.letters) <= tolerance
}

/// Equal keys mean the two texts are the same answer.
#[must_use]
pub fn key(text: &str) -> String {
    let normalized = normalize(text);

    if normalized.is_empty() {
        let folded = fold(text.trim());
        // A bare article must not share a key with a title spelling those letters.
        return if folded.chars().all(char::is_alphanumeric) {
            format!("={folded}")
        } else {
            folded
        };
    }

    let mut key: String = normalized.letters.into_iter().collect();
    for number in normalized.numbers {
        let _ = write!(key, "|{number}");
    }

    key
}

/// Lowercase, without Latin diacritics.
#[must_use]
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());

    for c in text.chars().flat_map(char::to_lowercase) {
        match c {
            'à'..='å' => out.push('a'),
            'ç' => out.push('c'),
            'è'..='ë' => out.push('e'),
            'ì'..='ï' => out.push('i'),
            'ñ' => out.push('n'),
            'ò'..='ö' | 'ø' => out.push('o'),
            'ù'..='ü' => out.push('u'),
            'ý' | 'ÿ' => out.push('y'),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'ß' => out.push_str("ss"),
            '&' => out.push_str(" and "),
            // Combining marks, as in a decomposed "é".
            '\u{300}'..='\u{36f}' => {},
            _ => out.push(c),
        }
    }

    out
}

#[derive(Debug, PartialEq, Eq)]
struct Normalized {
    letters: Vec<char>,
    numbers: Vec<u32>,
}

impl Normalized {
    const fn is_empty(&self) -> bool {
        self.letters.is_empty() && self.numbers.is_empty()
    }
}

fn normalize(raw: &str) -> Normalized {
    let folded = fold(strip_year(raw.trim()));

    let mut letters = Vec::with_capacity(folded.len());
    let mut numbers = Vec::new();
    let mut first = true;

    let mut tokens = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .peekable();

    while let Some(token) = tokens.next() {
        // A lone "I", "V" or "X" is a word unless it trails, like a sequel number.
        let trailing = !first && tokens.peek().is_none();
        let numeral = roman(token).filter(|_| token.len() > 1 || trailing);

        if let Some(value) = token.parse::<u32>().ok().or(numeral) {
            numbers.push(value);
        } else if !(first && ARTICLES.contains(&token)) {
            letters.extend(token.chars());
        }

        first = false;
    }

    Normalized { letters, numbers }
}

/// Canonical Roman numerals from 1 to 39.
fn roman(token: &str) -> Option<u32> {
    let rest = token.trim_start_matches('x');
    let tens =
        u32::try_from(token.len() - rest.len()).ok().filter(|tens| *tens <= 3)?;
    let units = match rest {
        "" => 0,
        "i" => 1,
        "ii" => 2,
        "iii" => 3,
        "iv" => 4,
        "v" => 5,
        "vi" => 6,
        "vii" => 7,
        "viii" => 8,
        "ix" => 9,
        _ => return None,
    };

    Some(tens * 10 + units).filter(|value| *value > 0)
}

fn strip_year(raw: &str) -> &str {
    let Some(head) = raw.strip_suffix(')') else {
        return raw;
    };

    let Some(open) = head.rfind('(') else {
        return raw;
    };

    let Some(year) = head.get(open + 1..) else {
        return raw;
    };

    if year.len() == 4 && year.chars().all(|c| c.is_ascii_digit()) {
        head.get(..open).unwrap_or(raw).trim_end()
    } else {
        raw
    }
}

fn distance(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr: Vec<usize> = Vec::with_capacity(b.len() + 1);

    for (row, left_char) in a.iter().enumerate() {
        curr.clear();

        let mut left = row + 1;
        curr.push(left);

        for (column, right_char) in b.iter().enumerate() {
            let diagonal = prev.get(column).copied().unwrap_or(0);
            let above = prev.get(column + 1).copied().unwrap_or(0);
            let substitution = diagonal + usize::from(left_char != right_char);

            left = (above + 1).min(left + 1).min(substitution);
            curr.push(left);
        }

        std::mem::swap(&mut prev, &mut curr);
    }

    prev.last().copied().unwrap_or(0)
}
