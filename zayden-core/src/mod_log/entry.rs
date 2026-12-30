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
}

impl Entry {
    #[must_use]
    pub const fn new(title: &'static str) -> Self {
        Self {
            title,
            lines: Vec::new(),
            text: String::new(),
            colour: Colour::BLURPLE,
        }
    }

    #[must_use]
    pub const fn colour(mut self, colour: Colour) -> Self {
        self.colour = colour;
        self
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

    #[must_use]
    pub fn post(&self) -> Post<'static> {
        let head = self.lines.join("\n");
        let room = limits::embed::DESCRIPTION
            .saturating_sub(head.chars().count())
            .saturating_sub(2);
        let text = truncate(&self.text, room, "…");
        let description =
            if text.is_empty() { head } else { format!("{head}\n\n{text}") };
        Post::default().embed(
            CreateEmbed::new()
                .title(self.title)
                .description(description)
                .colour(self.colour)
                .timestamp(Timestamp::now()),
        )
    }
}
