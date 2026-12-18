use serenity::all::{Permissions, Role};
use zayden_core::{
    ELEVATED_PERMISSIONS,
    StaffLevel,
    can_manage_roles,
    is_grantable,
    is_safe_role,
    is_staff,
};

const LEVELS: [StaffLevel; 3] =
    [StaffLevel::Moderator, StaffLevel::Manager, StaffLevel::Admin];

#[test]
fn levels_are_ordered() {
    assert!(StaffLevel::Moderator < StaffLevel::Manager);
    assert!(StaffLevel::Manager < StaffLevel::Admin);
}

#[test]
fn administrator_satisfies_every_level() {
    for level in LEVELS {
        assert!(is_staff(Some(Permissions::ADMINISTRATOR), level));
    }
}

#[test]
fn manage_guild_stops_below_admin() {
    let perms = Some(Permissions::MANAGE_GUILD);
    assert!(is_staff(perms, StaffLevel::Moderator));
    assert!(is_staff(perms, StaffLevel::Manager));
    assert!(!is_staff(perms, StaffLevel::Admin));
}

#[test]
fn manage_messages_is_moderator_only() {
    let perms = Some(Permissions::MANAGE_MESSAGES);
    assert!(is_staff(perms, StaffLevel::Moderator));
    assert!(!is_staff(perms, StaffLevel::Manager));
    assert!(!is_staff(perms, StaffLevel::Admin));
}

#[test]
fn missing_or_empty_permissions_fail() {
    for level in LEVELS {
        assert!(!is_staff(None, level));
        assert!(!is_staff(Some(Permissions::empty()), level));
    }
}

#[test]
fn manage_roles_check() {
    assert!(can_manage_roles(Some(Permissions::MANAGE_ROLES)));
    assert!(can_manage_roles(Some(Permissions::ADMINISTRATOR)));
    assert!(!can_manage_roles(Some(Permissions::MANAGE_GUILD)));
    assert!(!can_manage_roles(None));
}

#[test]
fn safe_role_rules() {
    let plain = Permissions::SEND_MESSAGES;
    assert!(is_safe_role(1, 2, false, plain));
    assert!(!is_safe_role(1, 1, false, plain));
    assert!(!is_safe_role(1, 2, true, plain));
    assert!(!is_safe_role(1, 2, false, ELEVATED_PERMISSIONS));
    assert!(!is_safe_role(1, 2, false, Permissions::KICK_MEMBERS));
}

#[expect(
    clippy::expect_used,
    reason = "a free helper sits outside the #[test] items clippy.toml exempts"
)]
fn role(id: u64, managed: bool, permissions: Permissions) -> Role {
    serde_json::from_value(serde_json::json!({
        "id": id.to_string(),
        "guild_id": "100",
        "name": "role",
        "color": 0,
        "colors": { "primary_color": 0 },
        "hoist": false,
        "position": 1,
        "permissions": permissions.bits().to_string(),
        "managed": managed,
        "mentionable": false,
        "flags": 0,
    }))
    .expect("the role JSON is valid")
}

#[test]
fn grantable_follows_safe_role_rules() {
    let plain = Permissions::SEND_MESSAGES;

    assert!(is_grantable(&role(200, false, plain)));
    assert!(!is_grantable(&role(100, false, plain)));
    assert!(!is_grantable(&role(200, true, plain)));
    assert!(!is_grantable(&role(200, false, Permissions::ADMINISTRATOR)));
    assert!(!is_grantable(&role(200, false, Permissions::MANAGE_ROLES)));
}
