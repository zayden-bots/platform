use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use serenity::all::{
    CommandData,
    CommandOptionType,
    CommandType,
    CreateCommand,
    CreateCommandOption,
    Permissions,
    ResolvedValue,
};
use zayden_core::ctx::strip_levels;
use zayden_core::fragment::{
    assemble,
    check_limits,
    command_path,
    fragment_path,
    missing_permissions,
};
use zayden_core::{
    CommandFragment,
    GroupDef,
    HandlerError,
    InvocationCtx,
    ModuleCommand,
    RegistryBuilder,
    Umbrella,
};

static PLAY: Umbrella = Umbrella {
    name: "play",
    description: "Play a game",
    default_permissions: None,
    groups: &[GroupDef { name: "casino", description: "Casino games" }, GroupDef {
        name: "arcade",
        description: "Arcade games",
    }],
};

static OTHER_PLAY: Umbrella = Umbrella {
    name: "play",
    description: "Something else",
    default_permissions: None,
    groups: &[],
};

static ADMIN: Umbrella = Umbrella {
    name: "admin",
    description: "Server settings",
    default_permissions: Some(Permissions::MANAGE_GUILD),
    groups: &[],
};

#[derive(Clone, Copy)]
struct Fake {
    umbrella: &'static Umbrella,
    group: Option<&'static str>,
    name: &'static str,
    kind: CommandOptionType,
    module: Option<&'static str>,
}

#[async_trait]
impl CommandFragment for Fake {
    fn umbrella(&self) -> &'static Umbrella {
        self.umbrella
    }

    fn group(&self) -> Option<&'static str> {
        self.group
    }

    fn definition(&self) -> CreateCommandOption<'static> {
        CreateCommandOption::new(self.kind, self.name, "Does a thing")
    }

    fn module(&self) -> Option<&'static str> {
        self.module
    }

    async fn run(&self, _cx: &InvocationCtx<'_>) -> Result<(), HandlerError> {
        Ok(())
    }
}

impl Fake {
    const fn of(self, module: &'static str) -> Self {
        Self { module: Some(module), ..self }
    }
}

const fn direct(umbrella: &'static Umbrella, name: &'static str) -> Fake {
    Fake {
        umbrella,
        group: None,
        name,
        kind: CommandOptionType::SubCommand,
        module: None,
    }
}

const fn whole_group(umbrella: &'static Umbrella, name: &'static str) -> Fake {
    Fake { kind: CommandOptionType::SubCommandGroup, ..direct(umbrella, name) }
}

const fn grouped(group: &'static str, name: &'static str) -> Fake {
    Fake { group: Some(group), ..direct(&PLAY, name) }
}

struct Command(&'static str);

#[async_trait]
impl ModuleCommand for Command {
    fn definition(&self) -> CreateCommand<'static> {
        CreateCommand::new(self.0).description("A command")
    }

    async fn run(&self, _cx: &InvocationCtx<'_>) -> Result<(), HandlerError> {
        Ok(())
    }
}

fn conflict(first: Fake, second: Fake) -> Option<(String, String)> {
    let mut builder = RegistryBuilder::new();
    builder.add_fragment(first).ok()?;
    let e = builder.add_fragment(second).err()?;
    Some((e.incoming.into_owned(), e.existing.into_owned()))
}

fn data(options: &Value) -> serde_json::Result<CommandData> {
    serde_json::from_value(json!({
        "id": "1",
        "name": "play",
        "type": 1,
        "options": options,
    }))
}

fn grouped_data() -> serde_json::Result<CommandData> {
    data(&json!([{
        "name": "casino",
        "type": 2,
        "options": [{
            "name": "roll",
            "type": 1,
            "options": [{ "name": "bet", "type": 4, "value": 5 }],
        }],
    }]))
}

fn stripped(data: &CommandData, depth: u8) -> Vec<String> {
    strip_levels(data.options(), depth)
        .iter()
        .map(|option| option.name.to_owned())
        .collect()
}

fn assembled(fragments: &[Fake], disabled: &str) -> Vec<Value> {
    let fragments = fragments
        .iter()
        .map(|fragment| -> Arc<dyn CommandFragment> { Arc::new(*fragment) })
        .collect::<Vec<_>>();
    assemble(&fragments, |module| module != disabled)
        .iter()
        .map(|command| serde_json::to_value(command).unwrap_or_default())
        .collect()
}

fn names(nodes: &Value) -> Vec<&str> {
    nodes
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| node.get("name")?.as_str())
        .collect()
}

fn command() -> CreateCommand<'static> {
    CreateCommand::new("c").description("d")
}

fn option(kind: CommandOptionType, name: String) -> CreateCommandOption<'static> {
    CreateCommandOption::new(kind, name, "d")
}

fn strings(count: usize) -> Vec<CreateCommandOption<'static>> {
    (0..count).map(|i| option(CommandOptionType::String, format!("o{i}"))).collect()
}

fn limit_error(command: CreateCommand<'static>) -> String {
    check_limits(&[command]).err().unwrap_or_default()
}

#[test]
fn paths_join_umbrella_group_and_name() {
    assert_eq!(fragment_path(&direct(&PLAY, "chess")), "play chess");
    assert_eq!(fragment_path(&whole_group(&ADMIN, "rules")), "admin rules");
    assert_eq!(fragment_path(&grouped("casino", "roll")), "play casino roll");
}

#[test]
fn add_fragment_accepts_distinct_shapes_in_order() {
    let mut builder = RegistryBuilder::new();
    builder
        .add_fragment(grouped("casino", "roll"))
        .unwrap()
        .add_fragment(direct(&PLAY, "roll"))
        .unwrap()
        .add_fragment(grouped("arcade", "roll"))
        .unwrap()
        .add_fragment(whole_group(&ADMIN, "casino"))
        .unwrap()
        .add_fragment(grouped("casino", "slots"))
        .unwrap();
    builder.add_command(Command("roll"));
    builder.check().unwrap();

    let paths = builder
        .into_parts()
        .fragments
        .iter()
        .map(|fragment| fragment_path(&**fragment))
        .collect::<Vec<_>>();

    assert_eq!(paths, [
        "play casino roll",
        "play roll",
        "play arcade roll",
        "admin casino",
        "play casino slots",
    ]);
}

#[test]
fn add_fragment_rejects_illegal_nesting() {
    let nested_group = Fake {
        kind: CommandOptionType::SubCommandGroup,
        ..grouped("casino", "roll")
    };
    let plain_option =
        Fake { kind: CommandOptionType::String, ..direct(&PLAY, "roll") };

    for fragment in [nested_group, plain_option] {
        let mut builder = RegistryBuilder::new();
        assert!(builder.add_fragment(fragment).is_err());
    }
}

#[test]
fn add_fragment_rejects_a_duplicate_path() {
    let path = || "play casino roll".to_owned();
    assert_eq!(
        conflict(grouped("casino", "roll"), grouped("casino", "roll")),
        Some((path(), path()))
    );
    assert_eq!(
        conflict(direct(&PLAY, "chess"), whole_group(&PLAY, "chess")),
        Some(("play chess".to_owned(), "play chess".to_owned()))
    );
}

#[test]
fn add_fragment_rejects_a_shared_group_clash_in_either_order() {
    let group = || "play casino".to_owned();
    let member = || "play casino roll".to_owned();
    for clash in [direct(&PLAY, "casino"), whole_group(&PLAY, "casino")] {
        assert_eq!(
            conflict(grouped("casino", "roll"), clash),
            Some((group(), member()))
        );
        assert_eq!(
            conflict(clash, grouped("casino", "roll")),
            Some((member(), group()))
        );
    }
}

#[test]
fn add_fragment_rejects_an_undeclared_group() {
    let (incoming, existing) =
        conflict(direct(&PLAY, "chess"), grouped("party", "trivia")).unwrap();

    assert_eq!(incoming, "play party trivia");
    assert_eq!(existing, "umbrella play, which declares no group party");
}

#[test]
fn add_fragment_rejects_an_unequal_umbrella_with_the_same_name() {
    let (incoming, existing) =
        conflict(direct(&PLAY, "chess"), direct(&OTHER_PLAY, "go")).unwrap();

    assert_eq!(incoming, "play go");
    assert_eq!(existing, "play chess, which defines umbrella play differently");
}

#[test]
fn a_rejected_fragment_is_not_registered() {
    let mut builder = RegistryBuilder::new();
    builder.add_fragment(direct(&PLAY, "chess")).unwrap();
    assert!(builder.add_fragment(direct(&PLAY, "chess")).is_err());

    assert_eq!(builder.into_parts().fragments.len(), 1);
}

#[test]
fn check_rejects_an_umbrella_named_like_a_command() {
    let mut command_first = RegistryBuilder::new();
    command_first.add_command(Command("play"));
    command_first.add_fragment(direct(&PLAY, "chess")).unwrap();

    let mut fragment_first = RegistryBuilder::new();
    fragment_first.add_fragment(direct(&PLAY, "chess")).unwrap();
    fragment_first.add_command(Command("play"));

    for builder in [command_first, fragment_first] {
        let e = builder.check().unwrap_err();
        assert_eq!(e.incoming, "play chess");
        assert_eq!(e.existing, "command play");
    }
}

#[test]
fn command_path_follows_groups_and_subcommands() {
    let flat = json!([{ "name": "bet", "type": 4, "value": 5 }]);
    let sub = json!([{ "name": "chess", "type": 1, "options": [] }]);

    assert_eq!(command_path(&data(&json!([])).unwrap()), "play");
    assert_eq!(command_path(&data(&flat).unwrap()), "play");
    assert_eq!(command_path(&data(&sub).unwrap()), "play chess");
    assert_eq!(command_path(&grouped_data().unwrap()), "play casino roll");
}

#[test]
fn strip_levels_unwraps_one_level_per_depth() {
    let data = grouped_data().unwrap();

    assert_eq!(stripped(&data, 0), ["casino"]);
    assert_eq!(stripped(&data, 1), ["roll"]);
    assert_eq!(stripped(&data, 2), ["bet"]);
    assert!(matches!(
        strip_levels(data.options(), 2).first().map(|option| &option.value),
        Some(ResolvedValue::Integer(5))
    ));
}

#[test]
fn strip_levels_is_empty_when_a_level_is_missing() {
    let none: [&str; 0] = [];
    let flat = data(&json!([{ "name": "bet", "type": 4, "value": 5 }])).unwrap();

    assert_eq!(stripped(&flat, 0), ["bet"]);
    assert_eq!(stripped(&flat, 1), none);
    assert_eq!(stripped(&grouped_data().unwrap(), 3), none);
    assert_eq!(stripped(&data(&json!([])).unwrap(), 2), none);
}

#[test]
fn assemble_keeps_registration_order_and_merges_groups() {
    let commands = assembled(
        &[
            direct(&PLAY, "chess"),
            grouped("casino", "roll"),
            whole_group(&ADMIN, "rules"),
            grouped("arcade", "hangman"),
            grouped("casino", "slots"),
            direct(&PLAY, "go"),
        ],
        "",
    );

    assert_eq!(names(&json!(commands)), ["play", "admin"]);
    let play = &commands[0]["options"];
    assert_eq!(names(play), ["chess", "casino", "arcade", "go"]);
    assert_eq!(play[1]["type"], 2);
    assert_eq!(play[1]["description"], "Casino games");
    assert_eq!(names(&play[1]["options"]), ["roll", "slots"]);
    assert_eq!(names(&play[2]["options"]), ["hangman"]);
    assert_eq!(commands[1]["options"][0]["type"], 2);
}

#[test]
fn assemble_omits_disabled_fragments_and_empty_levels() {
    let commands = assembled(
        &[
            direct(&ADMIN, "party").of("party"),
            grouped("arcade", "hangman").of("party"),
            grouped("casino", "roll").of("party"),
            direct(&PLAY, "chess"),
            grouped("casino", "slots").of("gambling"),
        ],
        "party",
    );

    assert_eq!(names(&json!(commands)), ["play"]);
    let play = &commands[0]["options"];
    assert_eq!(names(play), ["chess", "casino"]);
    assert_eq!(names(&play[1]["options"]), ["slots"]);
}

#[test]
fn assemble_orders_umbrellas_by_first_registration_even_when_disabled() {
    let commands = assembled(
        &[
            direct(&PLAY, "chess").of("party"),
            direct(&ADMIN, "rules"),
            direct(&PLAY, "go"),
        ],
        "party",
    );

    assert_eq!(names(&json!(commands)), ["play", "admin"]);
}

#[test]
fn assemble_sets_guild_context_and_only_declared_permissions() {
    let commands = assembled(&[direct(&PLAY, "chess"), direct(&ADMIN, "rules")], "");

    assert_eq!(commands[0]["contexts"], json!([0]));
    assert_eq!(commands[0]["description"], "Play a game");
    assert_eq!(commands[0].get("default_member_permissions"), None);
    assert_eq!(commands[1]["contexts"], json!([0]));
    assert_eq!(
        commands[1]["default_member_permissions"],
        json!(Permissions::MANAGE_GUILD)
    );
}

#[test]
fn limits_allow_100_chat_input_commands_and_skip_other_kinds() {
    let mut commands = vec![command(); 100];
    commands.push(CreateCommand::new("Report GIF").kind(CommandType::Message));
    commands.push(CreateCommand::new("x".repeat(40)).kind(CommandType::User));
    assert_eq!(check_limits(&commands), Ok(()));

    commands.push(command().kind(CommandType::ChatInput));
    assert_eq!(
        check_limits(&commands),
        Err("101 chat-input commands, the limit is 100".to_owned())
    );
}

#[test]
fn limits_cap_options_at_every_level() {
    let sub = |options| {
        option(CommandOptionType::SubCommand, "sub".to_owned())
            .set_sub_options(options)
    };
    let group = |options| {
        option(CommandOptionType::SubCommandGroup, "group".to_owned())
            .set_sub_options(options)
    };
    let subs = |count: usize| {
        (0..count)
            .map(|i| option(CommandOptionType::SubCommand, format!("s{i}")))
            .collect::<Vec<_>>()
    };

    let at_limit = [
        command().set_options(strings(25)),
        command().add_option(group(subs(25))),
        command().add_option(group(vec![sub(strings(25))])),
    ];
    assert_eq!(check_limits(&at_limit), Ok(()));

    let over = "26 options, the limit is 25";
    assert_eq!(
        limit_error(command().set_options(strings(26))),
        format!("/c: {over}")
    );
    assert_eq!(
        limit_error(command().add_option(group(subs(26)))),
        format!("/c group: {over}")
    );
    assert_eq!(
        limit_error(command().add_option(group(vec![sub(strings(26))]))),
        format!("/c group sub: {over}")
    );
}

#[test]
fn limits_cap_choices() {
    let with_choices = |count: i64| {
        let choices = (0..count).fold(
            option(CommandOptionType::Integer, "pick".to_owned()),
            |option, i| option.add_int_choice(format!("n{i}"), i),
        );
        command().add_option(choices)
    };

    assert_eq!(check_limits(&[with_choices(25)]), Ok(()));
    assert_eq!(
        limit_error(with_choices(26)),
        "/c pick: 26 choices, the limit is 25"
    );
}

#[test]
fn limits_require_unique_names_within_a_level() {
    let string = |name: &str| option(CommandOptionType::String, name.to_owned());
    let sub = |name: &str| {
        option(CommandOptionType::SubCommand, name.to_owned())
            .add_sub_option(string("user"))
    };

    let separate = command().add_option(sub("a")).add_option(sub("b"));
    assert_eq!(check_limits(&[separate]), Ok(()));

    let repeated = command().add_option(sub("a").add_sub_option(string("user")));
    assert_eq!(
        limit_error(repeated),
        "/c a: two options are named 'user', names must be unique"
    );
}

#[test]
fn limits_count_every_character_of_a_command() {
    let full = |name: &str, choices: usize| {
        (0..choices)
            .fold(option(CommandOptionType::String, name.to_owned()), |option, _| {
                option.add_string_choice("n", "é".repeat(100))
            })
    };
    // "c" + "d", 3 * (2 + 25 * 101), 2 + 4 * 101, "m" + "-12", "n" + "é…"
    let sized = |filler: usize| {
        command()
            .set_options(vec![full("a", 25), full("b", 25), full("c", 25)])
            .add_option(
                full("z", 4)
                    .add_int_choice("m", -12)
                    .add_string_choice("n", "é".repeat(filler)),
            )
    };

    assert_eq!(check_limits(&[sized(6), sized(6)]), Ok(()));
    assert_eq!(
        limit_error(sized(7)),
        "/c: 8001 characters in total, the limit is 8000"
    );
}

#[test]
fn limits_bound_names_in_characters() {
    let named =
        |length: usize| CreateCommand::new("é".repeat(length)).description("d");
    let nested = |length: usize| {
        command().add_option(option(CommandOptionType::String, "é".repeat(length)))
    };

    assert_eq!(check_limits(&[named(1), named(32), nested(1), nested(32)]), Ok(()));
    assert_eq!(limit_error(named(0)), "/: name has 0 characters, the limit is 1-32");
    assert!(
        limit_error(named(33))
            .ends_with("name has 33 characters, the limit is 1-32")
    );
    assert!(limit_error(nested(0)).starts_with("/c : name has 0 characters"));
    assert!(limit_error(nested(33)).contains("name has 33 characters"));
}

#[test]
fn limits_reject_names_discord_does_not_accept() {
    let named = |name: &str| CreateCommand::new(name.to_owned()).description("d");

    for name in ["8ball", "pie-add", "reaction_role", "l'été", "日本"] {
        assert_eq!(check_limits(&[named(name)]), Ok(()), "{name}");
    }
    for name in ["bad name", "Rank", "É", "a.b", "🥧"] {
        assert!(limit_error(named(name)).contains("names may only hold"), "{name}");
        let nested =
            command().add_option(option(CommandOptionType::String, name.to_owned()));
        assert!(limit_error(nested).starts_with("/c "), "{name}");
    }

    let message = named("Report GIF").kind(CommandType::Message);
    assert_eq!(check_limits(&[message]), Ok(()));
}

#[test]
fn limits_bound_choices_in_characters() {
    let choice = |name: usize, value: usize| {
        command().add_option(
            option(CommandOptionType::String, "o".to_owned())
                .add_string_choice("é".repeat(name), "é".repeat(value)),
        )
    };

    assert_eq!(check_limits(&[choice(1, 1), choice(100, 100)]), Ok(()));
    for (name, value, field, length) in [
        (0, 1, "choice name", 0),
        (101, 1, "choice name", 101),
        (1, 0, "choice value", 0),
        (1, 101, "choice value", 101),
    ] {
        assert_eq!(
            limit_error(choice(name, value)),
            format!("/c o: {field} has {length} characters, the limit is 1-100")
        );
    }
}

#[test]
fn limits_bound_descriptions_in_characters() {
    let described =
        |length: usize| CreateCommand::new("c").description("é".repeat(length));
    let nested = |length: usize| {
        command().add_option(CreateCommandOption::new(
            CommandOptionType::String,
            "o",
            "é".repeat(length),
        ))
    };

    assert_eq!(
        check_limits(&[described(1), described(100), nested(1), nested(100)]),
        Ok(())
    );
    let error = |path: &str, length: usize| {
        format!("/{path}: description has {length} characters, the limit is 1-100")
    };
    assert_eq!(limit_error(described(0)), error("c", 0));
    assert_eq!(limit_error(CreateCommand::new("c")), error("c", 0));
    assert_eq!(limit_error(described(101)), error("c", 101));
    assert_eq!(limit_error(nested(0)), error("c o", 0));
    assert_eq!(limit_error(nested(101)), error("c o", 101));
}

#[test]
fn missing_permissions_ignores_covered_and_held_bits() {
    let required = Permissions::MANAGE_GUILD | Permissions::MANAGE_ROLES;
    let none = Permissions::empty();

    assert_eq!(missing_permissions(none, None, None), none);
    assert_eq!(missing_permissions(required, Some(required), Some(none)), none);
    assert_eq!(missing_permissions(required, None, Some(required)), none);
    assert_eq!(
        missing_permissions(required, None, Some(Permissions::MANAGE_ROLES)),
        Permissions::MANAGE_GUILD
    );
    assert_eq!(
        missing_permissions(required, Some(Permissions::MANAGE_GUILD), Some(none)),
        Permissions::MANAGE_ROLES
    );
}

#[test]
fn missing_permissions_lets_administrators_through() {
    let required = Permissions::MANAGE_GUILD | Permissions::MANAGE_ROLES;

    assert_eq!(
        missing_permissions(required, None, Some(Permissions::ADMINISTRATOR)),
        Permissions::empty()
    );
    assert_eq!(
        missing_permissions(
            Permissions::ADMINISTRATOR,
            Some(Permissions::MANAGE_GUILD),
            Some(Permissions::MANAGE_GUILD)
        ),
        Permissions::ADMINISTRATOR
    );
}

#[test]
fn missing_permissions_holds_nothing_without_a_member() {
    let required = Permissions::MANAGE_GUILD | Permissions::MANAGE_ROLES;

    assert_eq!(missing_permissions(required, None, None), required);
    assert_eq!(
        missing_permissions(required, Some(Permissions::MANAGE_GUILD), None),
        Permissions::MANAGE_ROLES
    );
}
