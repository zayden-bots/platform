use std::fmt::{self, Display, Formatter};

const MAX_CODE: usize = 50;

pub type Field = (&'static str, Shown);

#[derive(Clone, PartialEq, Eq)]
pub enum Shown {
    Plain(String),
    Code(String),
    Hidden(Option<String>),
}

fn mention(prefix: &str, id: i64) -> String {
    format!("<{prefix}{}>", id.cast_unsigned())
}

fn optional(prefix: &str, id: Option<i64>) -> Shown {
    Shown::Plain(id.map_or_else(|| "none".to_owned(), |id| mention(prefix, id)))
}

fn list(prefix: &str, ids: &[i64]) -> Shown {
    if ids.is_empty() {
        return optional(prefix, None);
    }
    let ids: Vec<_> = ids.iter().map(|id| mention(prefix, *id)).collect();
    Shown::Plain(ids.join(", "))
}

fn code_span(text: &str) -> String {
    let text: String = text
        .chars()
        .filter(|c| *c != '`' && !c.is_control())
        .take(MAX_CODE)
        .collect();
    format!("`{text}`")
}

impl Shown {
    #[must_use]
    pub fn channel(id: Option<i64>) -> Self {
        optional("#", id)
    }

    #[must_use]
    pub fn role(id: Option<i64>) -> Self {
        optional("@&", id)
    }

    #[must_use]
    pub fn channels(ids: &[i64]) -> Self {
        list("#", ids)
    }

    #[must_use]
    pub fn roles(ids: &[i64]) -> Self {
        list("@&", ids)
    }

    #[must_use]
    pub fn members(ids: &[i64]) -> Self {
        list("@", ids)
    }

    #[must_use]
    pub fn switch(on: bool) -> Self {
        Self::plain(if on { "on" } else { "off" })
    }

    /// Printed as it is, so never for text that someone typed.
    #[must_use]
    pub fn plain(value: impl Display) -> Self {
        Self::Plain(value.to_string())
    }

    #[must_use]
    pub fn seconds(seconds: i32) -> Self {
        Self::Plain(format!("{seconds} seconds"))
    }

    #[must_use]
    pub fn code(text: &str) -> Self {
        Self::Code(text.to_owned())
    }

    #[must_use]
    pub fn hidden(value: Option<impl Display>) -> Self {
        Self::Hidden(value.map(|value| value.to_string()))
    }

    fn printed(&self) -> Option<String> {
        match self {
            Self::Plain(text) => Some(text.clone()),
            Self::Code(text) => Some(code_span(text)),
            Self::Hidden(_) => None,
        }
    }

    fn change(&self, new: &Self) -> String {
        match (self, new) {
            (Self::Hidden(None), Self::Hidden(Some(_))) => "set".to_owned(),
            (Self::Hidden(Some(_)), Self::Hidden(None)) => "removed".to_owned(),
            _ => match (self.printed(), new.printed()) {
                (Some(old), Some(new)) if old != new => format!("{old} → {new}"),
                _ => "changed".to_owned(),
            },
        }
    }
}

impl Display for Shown {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(self.printed().as_deref().unwrap_or("hidden"))
    }
}

#[must_use]
pub fn added(what: impl Display) -> String {
    format!("**Added:** {what}")
}

#[must_use]
pub fn edited(what: impl Display) -> String {
    format!("**Edited:** {what}")
}

#[must_use]
pub fn removed(what: impl Display) -> String {
    format!("**Removed:** {what}")
}

#[must_use]
pub fn changes(old: &[Field], new: &[Field]) -> Vec<String> {
    old.iter()
        .zip(new)
        .filter(|((_, old), (_, new))| old != new)
        .map(|((label, old), (_, new))| format!("**{label}:** {}", old.change(new)))
        .collect()
}
