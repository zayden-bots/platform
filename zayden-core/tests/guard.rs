use serde_json::json;
use serenity::all::{Message, Permissions, UserId};
use zayden_core::{Guard, StaffLevel, invoker};

const USER: UserId = UserId::new(1);
const OTHER: UserId = UserId::new(2);

fn user(id: UserId) -> serde_json::Value {
    json!({
        "id": id.to_string(),
        "username": "someone",
        "discriminator": "0",
        "avatar": null,
    })
}

fn message(
    interaction: Option<&serde_json::Value>,
) -> Result<Message, serde_json::Error> {
    let message = json!({
        "id": "10",
        "channel_id": "11",
        "author": user(OTHER),
        "content": "",
        "timestamp": "2026-01-01T00:00:00Z",
        "edited_timestamp": null,
        "tts": false,
        "mention_everyone": false,
        "mentions": [],
        "mention_roles": [],
        "attachments": [],
        "embeds": [],
        "pinned": false,
        "type": 0,
        "interaction_metadata": interaction,
    });
    // Serenity reads the metadata as raw JSON, which needs text to parse.
    serde_json::from_str(&message.to_string())
}

#[test]
fn anyone_and_in_handler_let_everybody_through() {
    for guard in [Guard::Anyone, Guard::InHandler] {
        assert_eq!(guard.refusal(USER, None, None), None);
    }
}

#[test]
fn invoker_lets_only_the_invoker_through() {
    let admin = Some(Permissions::ADMINISTRATOR);
    assert_eq!(Guard::Invoker.refusal(USER, None, Some(USER)), None);
    assert!(Guard::Invoker.refusal(USER, admin, Some(OTHER)).is_some());
    assert!(Guard::Invoker.refusal(USER, admin, None).is_some());
}

#[test]
fn staff_needs_the_level_and_names_it() {
    let guard = Guard::Staff(StaffLevel::Manager);
    for allowed in [Permissions::MANAGE_GUILD, Permissions::ADMINISTRATOR] {
        assert_eq!(guard.refusal(USER, Some(allowed), None), None);
    }

    let refused = "You need the Manage Server permission to use this.";
    for permissions in [None, Some(Permissions::MANAGE_MESSAGES)] {
        assert_eq!(
            guard.refusal(USER, permissions, Some(USER)).as_deref(),
            Some(refused)
        );
    }
}

#[test]
fn invoker_is_whoever_ran_the_command() {
    let metadata = json!({
        "id": "20",
        "type": 2,
        "user": user(USER),
        "authorizing_integration_owners": {},
    });

    assert_eq!(invoker(&message(Some(&metadata)).unwrap()), Some(USER));
    assert_eq!(invoker(&message(None).unwrap()), None);
}
