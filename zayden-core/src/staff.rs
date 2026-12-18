use serenity::all::{GuildId, Member, Permissions, Role};
use serenity::http::Http;

use crate::tier::guild_owner;

/// Ordered lowest to highest; Administrator implies every level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StaffLevel {
    Moderator,
    Manager,
    Admin,
}

impl StaffLevel {
    #[must_use]
    pub const fn permission(self) -> Permissions {
        match self {
            Self::Moderator => Permissions::MANAGE_MESSAGES,
            Self::Manager => Permissions::MANAGE_GUILD,
            Self::Admin => Permissions::ADMINISTRATOR,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Moderator => "Manage Messages",
            Self::Manager => "Manage Server",
            Self::Admin => "Administrator",
        }
    }
}

pub const ELEVATED_PERMISSIONS: Permissions = Permissions::ADMINISTRATOR
    .union(Permissions::MANAGE_GUILD)
    .union(Permissions::MANAGE_ROLES)
    .union(Permissions::MANAGE_CHANNELS)
    .union(Permissions::MANAGE_MESSAGES)
    .union(Permissions::MANAGE_WEBHOOKS)
    .union(Permissions::MANAGE_NICKNAMES)
    .union(Permissions::MANAGE_THREADS)
    .union(Permissions::MANAGE_EVENTS)
    .union(Permissions::KICK_MEMBERS)
    .union(Permissions::BAN_MEMBERS)
    .union(Permissions::MODERATE_MEMBERS)
    .union(Permissions::MENTION_EVERYONE)
    .union(Permissions::VIEW_AUDIT_LOG)
    .union(Permissions::MOVE_MEMBERS)
    .union(Permissions::MUTE_MEMBERS)
    .union(Permissions::DEAFEN_MEMBERS);

#[must_use]
pub const fn staff_level(permissions: Permissions) -> Option<StaffLevel> {
    if permissions.contains(Permissions::ADMINISTRATOR) {
        Some(StaffLevel::Admin)
    } else if permissions.contains(Permissions::MANAGE_GUILD) {
        Some(StaffLevel::Manager)
    } else if permissions.contains(Permissions::MANAGE_MESSAGES) {
        Some(StaffLevel::Moderator)
    } else {
        None
    }
}

#[must_use]
pub fn is_staff(permissions: Option<Permissions>, required: StaffLevel) -> bool {
    permissions.and_then(staff_level).is_some_and(|level| level >= required)
}

#[must_use]
pub fn can_manage_roles(permissions: Option<Permissions>) -> bool {
    permissions.is_some_and(|permissions| {
        permissions
            .intersects(Permissions::MANAGE_ROLES.union(Permissions::ADMINISTRATOR))
    })
}

#[must_use]
pub const fn is_safe_role(
    guild_id: u64,
    role_id: u64,
    managed: bool,
    permissions: Permissions,
) -> bool {
    role_id != guild_id && !managed && !permissions.intersects(ELEVATED_PERMISSIONS)
}

#[must_use]
pub fn is_grantable(role: &Role) -> bool {
    is_safe_role(
        role.guild_id.get(),
        role.id.get(),
        role.managed(),
        role.permissions,
    )
}

pub async fn role_below_member(
    http: &Http,
    guild_id: GuildId,
    member: &Member,
    role: &Role,
) -> serenity::Result<bool> {
    if guild_owner(http, guild_id).await? == member.user.id {
        return Ok(true);
    }

    let guild_roles = http.get_guild_roles(guild_id).await?;
    let highest = member
        .roles
        .iter()
        .filter_map(|id| guild_roles.iter().find(|candidate| candidate.id == *id))
        .map(|candidate| candidate.position)
        .max();
    Ok(highest.is_some_and(|highest| role.position < highest))
}
