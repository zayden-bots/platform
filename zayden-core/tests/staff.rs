use serenity::all::Permissions;
use zayden_core::{
    ELEVATED_PERMISSIONS,
    StaffLevel,
    can_manage_roles,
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
