use serenity::all::{Colour, CreateEmbed, Timestamp};

use crate::limits;
use crate::post::Post;
use crate::snowflake::as_u64;
use crate::text::{escape_markdown, truncate};

#[must_use]
pub fn mention(user: i64) -> String {
    let id = as_u64(user);
    format!("<@{id}> (`{id}`)")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    title: &'static str,
    lines: Vec<String>,
    text: String,
    colour: Colour,
    at: Option<Timestamp>,
}

impl Entry {
    #[must_use]
    pub const fn new(title: &'static str) -> Self {
        Self {
            title,
            lines: Vec::new(),
            text: String::new(),
            colour: Colour::BLURPLE,
            at: None,
        }
    }

    #[must_use]
    pub const fn colour(mut self, colour: Colour) -> Self {
        self.colour = colour;
        self
    }

    #[must_use]
    pub const fn at(mut self, at: Timestamp) -> Self {
        self.at = Some(at);
        self
    }

    #[must_use]
    pub const fn happened(&self) -> Option<Timestamp> {
        self.at
    }

    #[must_use]
    pub fn line(mut self, label: &str, value: impl AsRef<str>) -> Self {
        self.lines.push(format!("**{label}:** {}", value.as_ref()));
        self
    }

    #[must_use]
    pub fn member(self, label: &str, user: i64) -> Self {
        self.line(label, mention(user))
    }

    #[must_use]
    pub fn named(self, label: &str, user: i64, name: &str) -> Self {
        self.line(label, format!("{} {}", escape_markdown(name), mention(user)))
    }

    #[must_use]
    pub fn quote(self, text: &str) -> Self {
        self.body(&escape_markdown(text))
    }

    #[must_use]
    pub fn body(mut self, text: &str) -> Self {
        text.clone_into(&mut self.text);
        self
    }

    fn description(&self) -> String {
        let head = self.lines.join("\n");
        let room = limits::embed::DESCRIPTION
            .saturating_sub(head.chars().count())
            .saturating_sub(2);
        let text = truncate(&self.text, room, "…");
        if text.is_empty() { head } else { format!("{head}\n\n{text}") }
    }

    #[must_use]
    pub fn size(&self) -> usize {
        self.title.chars().count() + self.description().chars().count()
    }

    pub fn embed(&self) -> CreateEmbed<'static> {
        CreateEmbed::new()
            .title(self.title)
            .description(self.description())
            .colour(self.colour)
            .timestamp(self.at.unwrap_or_else(Timestamp::now))
    }

    #[must_use]
    pub fn post(&self) -> Post<'static> {
        Post::default().embed(self.embed())
    }
}
