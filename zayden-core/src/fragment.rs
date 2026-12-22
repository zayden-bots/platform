use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serenity::all::{
    CommandData,
    CommandDataOption,
    CommandDataOptionValue,
    CommandInteraction,
    CommandOptionType,
    CommandType,
    CreateCommand,
    CreateCommandOption,
    Permissions,
};

use crate::builders::guild_command;
use crate::cooldown::Cooldown;
use crate::ctx::{AutocompleteCtx, InvocationCtx};
use crate::error::HandlerError;
use crate::limits::command as limits;
use crate::scope::CommandMetadata;

#[derive(Debug, PartialEq, Eq)]
pub struct GroupDef {
    pub name: &'static str,
    pub description: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Umbrella {
    pub name: &'static str,
    pub description: &'static str,
    pub default_permissions: Option<Permissions>,
    pub groups: &'static [GroupDef],
}

#[async_trait]
pub trait CommandFragment: Send + Sync {
    fn umbrella(&self) -> &'static Umbrella;

    /// `None` puts the option directly under the umbrella.
    fn group(&self) -> Option<&'static str> {
        None
    }

    /// A subcommand, or a whole subcommand group when `group()` is `None`.
    fn definition(&self) -> CreateCommandOption<'static>;

    fn module(&self) -> Option<&'static str> {
        None
    }

    fn metadata(&self) -> CommandMetadata {
        CommandMetadata::default()
    }

    /// Source of truth for enforcement; defaults to `metadata().cooldown`.
    fn cooldown(&self, _interaction: &CommandInteraction) -> Option<Cooldown> {
        self.metadata().cooldown
    }

    async fn autocomplete(
        &self,
        _cx: &AutocompleteCtx<'_>,
    ) -> Result<(), HandlerError> {
        Ok(())
    }

    async fn run(&self, cx: &InvocationCtx<'_>) -> Result<(), HandlerError>;
}

pub(crate) fn serialized_name(definition: &impl Serialize) -> String {
    serde_json::to_value(definition)
        .map_or_else(|_| String::new(), |value| text(&value, "name").to_owned())
}

/// A subcommand fits anywhere; a subcommand group only directly under an umbrella.
pub(crate) fn nests_legally(fragment: &dyn CommandFragment) -> bool {
    let kind = serde_json::to_value(fragment.definition())
        .ok()
        .and_then(|value| CommandOptionType::deserialize(value.get("type")?).ok());

    kind == Some(CommandOptionType::SubCommand)
        || (kind == Some(CommandOptionType::SubCommandGroup)
            && fragment.group().is_none())
}

/// Space-joined: `"play casino blackjack"`, `"me rank"`, `"moderator rules"`.
#[must_use]
pub fn fragment_path(fragment: &dyn CommandFragment) -> String {
    let umbrella = fragment.umbrella().name;
    let name = serialized_name(&fragment.definition());
    fragment.group().map_or_else(
        || format!("{umbrella} {name}"),
        |group| format!("{umbrella} {group} {name}"),
    )
}

/// The full invoked path: command, then group, then subcommand.
#[must_use]
pub fn command_path(data: &CommandData) -> String {
    let mut path = data.name.to_string();
    let mut options = data.options.as_slice();
    while let Some((name, nested)) = options.iter().find_map(subcommand) {
        path.push(' ');
        path.push_str(name);
        options = nested;
    }
    path
}

fn subcommand(option: &CommandDataOption) -> Option<(&str, &[CommandDataOption])> {
    if let CommandDataOptionValue::SubCommand(nested)
    | CommandDataOptionValue::SubCommandGroup(nested) = &option.value
    {
        Some((option.name.as_str(), nested.as_slice()))
    } else {
        None
    }
}

/// One command per umbrella that has a fragment whose module is enabled.
pub fn assemble(
    fragments: &[Arc<dyn CommandFragment>],
    enabled: impl Fn(&str) -> bool,
) -> Vec<CreateCommand<'static>> {
    let mut umbrellas: Vec<&'static Umbrella> = Vec::new();
    for fragment in fragments {
        let umbrella = fragment.umbrella();
        if !umbrellas.iter().any(|known| known.name == umbrella.name) {
            umbrellas.push(umbrella);
        }
    }

    umbrellas
        .into_iter()
        .filter_map(|umbrella| {
            let options = umbrella_options(
                umbrella,
                fragments.iter().filter(|fragment| {
                    fragment.umbrella().name == umbrella.name
                        && fragment.module().is_none_or(&enabled)
                }),
            );
            if options.is_empty() {
                return None;
            }

            let command = guild_command(umbrella.name, umbrella.description)
                .set_options(options);
            Some(match umbrella.default_permissions {
                Some(permissions) => command.default_member_permissions(permissions),
                None => command,
            })
        })
        .collect()
}

fn umbrella_options<'a>(
    umbrella: &Umbrella,
    fragments: impl Iterator<Item = &'a Arc<dyn CommandFragment>>,
) -> Vec<CreateCommandOption<'static>> {
    let mut slots: Vec<(Option<&'static str>, Vec<CreateCommandOption<'static>>)> =
        Vec::new();
    for fragment in fragments {
        let group = fragment.group();
        let definition = fragment.definition();
        match slots.iter_mut().find(|(slot, _)| group.is_some() && *slot == group) {
            Some((_, members)) => members.push(definition),
            None => slots.push((group, vec![definition])),
        }
    }

    slots
        .into_iter()
        .flat_map(|(group, members)| match group {
            Some(name) => {
                let description = umbrella
                    .groups
                    .iter()
                    .find(|def| def.name == name)
                    .map_or("", |def| def.description);
                vec![
                    CreateCommandOption::new(
                        CommandOptionType::SubCommandGroup,
                        name,
                        description,
                    )
                    .set_sub_options(members),
                ]
            },
            None => members,
        })
        .collect()
}

/// Checks Discord's registration limits; errors name the command path and limit.
pub fn check_limits(commands: &[CreateCommand<'_>]) -> Result<(), String> {
    let mut chat_input = 0_usize;

    for command in commands {
        let command = serde_json::to_value(command)
            .map_err(|e| format!("a command failed to serialize: {e}"))?;
        if !is_chat_input(&command) {
            continue;
        }
        chat_input += 1;

        let path = text(&command, "name");
        let characters = check_node(&command, path)?;
        if characters > limits::CHARACTERS {
            return Err(format!(
                "/{path}: {characters} characters in total, the limit is {}",
                limits::CHARACTERS
            ));
        }
    }

    if chat_input > limits::PER_GUILD {
        return Err(format!(
            "{chat_input} chat-input commands, the limit is {}",
            limits::PER_GUILD
        ));
    }
    Ok(())
}

fn is_chat_input(command: &Value) -> bool {
    command.get("type").is_none_or(|kind| {
        CommandType::deserialize(kind)
            .is_ok_and(|kind| kind == CommandType::ChatInput)
    })
}

/// Returns the characters used by a node and everything below it.
fn check_node(node: &Value, path: &str) -> Result<usize, String> {
    let name = text(node, "name");
    if !name.chars().all(is_name_char) {
        return Err(format!(
            "/{path}: names may only hold lower-case letters, digits, '-', '_' and '\\''"
        ));
    }
    let name = name.chars().count();
    check_length(path, "name", name, limits::NAME)?;
    let description = text(node, "description").chars().count();
    check_length(path, "description", description, limits::DESCRIPTION)?;

    let choices = list(node, "choices");
    check_count(path, "choices", choices.len(), limits::CHOICES)?;
    let options = list(node, "options");
    check_count(path, "options", options.len(), limits::OPTIONS)?;

    let mut characters = name + description;
    for choice in choices {
        characters += check_choice(choice, path)?;
    }
    let mut names = HashSet::new();
    for option in options {
        let name = text(option, "name");
        if !names.insert(name) {
            return Err(format!(
                "/{path}: two options are named '{name}', names must be unique"
            ));
        }
        characters += check_node(option, &format!("{path} {name}"))?;
    }
    Ok(characters)
}

fn check_length(
    path: &str,
    field: &str,
    length: usize,
    max: usize,
) -> Result<(), String> {
    if (1..=max).contains(&length) {
        Ok(())
    } else {
        Err(format!(
            "/{path}: {field} has {length} characters, the limit is 1-{max}"
        ))
    }
}

fn check_count(
    path: &str,
    field: &str,
    count: usize,
    max: usize,
) -> Result<(), String> {
    if count <= max {
        Ok(())
    } else {
        Err(format!("/{path}: {count} {field}, the limit is {max}"))
    }
}

/// Discord's pattern: `^[-_'\p{L}\p{N}\p{sc=Deva}\p{sc=Thai}]{1,32}$`, lower case.
fn is_name_char(c: char) -> bool {
    matches!(c, '-' | '_' | '\'')
        || (c.is_alphanumeric() && c.to_lowercase().eq(std::iter::once(c)))
}

fn check_choice(choice: &Value, path: &str) -> Result<usize, String> {
    let name = text(choice, "name").chars().count();
    check_length(path, "choice name", name, limits::CHOICE_NAME)?;

    let value = match choice.get("value") {
        Some(Value::String(value)) => {
            let length = value.chars().count();
            check_length(path, "choice value", length, limits::CHOICE_VALUE)?;
            length
        },
        Some(value) => value.to_string().len(),
        None => 0,
    };
    Ok(name + value)
}

fn text<'a>(node: &'a Value, key: &str) -> &'a str {
    node.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn list<'a>(node: &'a Value, key: &str) -> &'a [Value] {
    node.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// Bits of `required` neither covered nor held; administrators hold every bit.
#[must_use]
pub fn missing_permissions(
    required: Permissions,
    covered: Option<Permissions>,
    member: Option<Permissions>,
) -> Permissions {
    let held = member.unwrap_or_default();
    if held.contains(Permissions::ADMINISTRATOR) {
        return Permissions::empty();
    }
    required.difference(covered.unwrap_or_default()).difference(held)
}
