use serenity::all::{GuildId, Http, UserId};

const NAME_CHARS: usize = 32;

#[must_use]
pub fn display_safe(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return "Unknown".to_owned();
    }
    let mut chars = trimmed.chars();
    let mut text: String = chars.by_ref().take(NAME_CHARS).collect();
    if chars.next().is_some() {
        text.push('…');
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' | '*' | '_' | '~' | '`' | '|' | '>' | '<' | '#' | '[' | ']'
            | '(' | ')' | '-' => {
                out.push('\\');
                out.push(c);
            },
            '@' => out.push_str("@\u{200B}"),
            c => out.push(c),
        }
    }
    out
}

/// The raw name; pass it through `display_safe` before showing it.
pub async fn user_name(http: &Http, id: UserId) -> Option<String> {
    match http.get_user(id).await {
        Ok(user) => Some(
            user.global_name
                .as_ref()
                .map_or_else(|| user.name.to_string(), ToString::to_string),
        ),
        Err(error) => {
            tracing::debug!(?error, %id, "user name lookup failed");
            None
        },
    }
}

/// The raw name; pass it through `display_safe` before showing it.
pub async fn guild_name(http: &Http, id: GuildId) -> Option<String> {
    match http.get_guild(id).await {
        Ok(guild) => Some(guild.name.to_string()),
        Err(error) => {
            tracing::debug!(?error, %id, "guild name lookup failed");
            None
        },
    }
}
