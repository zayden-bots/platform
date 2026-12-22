use std::borrow::Cow;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use moka::future::Cache;
use serenity::all::{GuildId, Http, Member, Permissions, Role, RoleId, UserId};
use sqlx::PgPool;
use tracing::{debug, warn};
use zayden_app::role_grants::{
    self,
    Change,
    ChangeKind,
    Claim,
    Note,
    Outcome,
    RuleRef,
};

use crate::error::Respond;
use crate::identity::Identity;
use crate::retry::is_transient;
use crate::snowflake::{as_i64, as_u64};
use crate::staff::{can_manage_roles, is_safe_role};
use crate::tier::guild_owner;

/// Discord allows about ten role changes per ten seconds in one guild.
const CHANGES_PER_RUN: i64 = 10;
const ROLES_TTL: Duration = Duration::from_secs(30);
const ROLES_CAPACITY: u64 = 1_024;
const REMOVAL_REASON: &str = "Role rule no longer applies";

static ROLES: LazyLock<Cache<(GuildId, UserId), Arc<GuildRoles>>> =
    LazyLock::new(|| {
        Cache::builder().time_to_live(ROLES_TTL).max_capacity(ROLES_CAPACITY).build()
    });

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoleFacts {
    pub id: u64,
    pub position: i16,
    pub managed: bool,
    /// Discord's permission bits.
    pub permissions: u64,
}

impl From<&Role> for RoleFacts {
    fn from(role: &Role) -> Self {
        Self {
            id: role.id.get(),
            position: role.position,
            managed: role.managed(),
            permissions: role.permissions.bits(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RoleRefusal {
    #[error("That role isn't on this server.")]
    Unknown,
    #[error(
        "That role can't be handed out: it's managed by an integration, is @everyone, or has moderator permissions."
    )]
    Unsafe,
    #[error("That role isn't below my highest role.")]
    AboveBot,
    #[error("That role isn't below your highest role.")]
    AboveMember,
    #[error("You need the Manage Roles permission to do that.")]
    NeedManageRoles,
    #[error("I need the Manage Roles permission to do that.")]
    BotNeedsManageRoles,
}

#[derive(Debug, thiserror::Error)]
pub enum RoleError {
    #[error(transparent)]
    Refused(#[from] RoleRefusal),
    #[error(transparent)]
    Discord(#[from] serenity::Error),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

impl Respond for RoleError {
    fn user_message(&self) -> Option<Cow<'_, str>> {
        match self {
            Self::Refused(refusal) => Some(Cow::Owned(refusal.to_string())),
            Self::Discord(_) | Self::Db(_) => None,
        }
    }
}

#[must_use]
pub const fn below(position: i16, ceiling: i16) -> bool {
    position < ceiling
}

/// The highest position among the `held` roles; 0 without any.
#[must_use]
pub fn ceiling(held: &[u64], roles: &[RoleFacts]) -> i16 {
    roles
        .iter()
        .filter(|role| held.contains(&role.id))
        .map(|role| role.position)
        .max()
        .unwrap_or(0)
}

/// Why the bot may not hand out `role`. `invoker_ceiling` is the highest role of the
/// person setting it up; `None` when no such limit applies.
#[must_use]
pub const fn refusal(
    guild: u64,
    role: &RoleFacts,
    bot_ceiling: i16,
    invoker_ceiling: Option<i16>,
) -> Option<RoleRefusal> {
    let permissions = Permissions::from_bits_retain(role.permissions);
    if !is_safe_role(guild, role.id, role.managed, permissions) {
        return Some(RoleRefusal::Unsafe);
    }
    if !below(role.position, bot_ceiling) {
        return Some(RoleRefusal::AboveBot);
    }
    if let Some(ceiling) = invoker_ceiling
        && !below(role.position, ceiling)
    {
        return Some(RoleRefusal::AboveMember);
    }
    None
}

struct GuildRoles {
    guild: GuildId,
    roles: Vec<RoleFacts>,
    bot_ceiling: i16,
}

impl GuildRoles {
    async fn load(
        http: &Http,
        guild: GuildId,
        bot: UserId,
    ) -> serenity::Result<Arc<Self>> {
        let roles: Vec<_> =
            http.get_guild_roles(guild).await?.iter().map(RoleFacts::from).collect();
        let member = http.get_member(guild, bot).await?;
        let bot_ceiling = ceiling(&ids(&member.roles), &roles);
        let loaded = Arc::new(Self { guild, roles, bot_ceiling });
        ROLES.insert((guild, bot), Arc::clone(&loaded)).await;
        Ok(loaded)
    }

    async fn cached(
        http: &Http,
        guild: GuildId,
        bot: UserId,
    ) -> serenity::Result<Arc<Self>> {
        match ROLES.get(&(guild, bot)).await {
            Some(roles) => Ok(roles),
            None => Self::load(http, guild, bot).await,
        }
    }

    fn refusal(
        &self,
        role: RoleId,
        invoker_ceiling: Option<i16>,
    ) -> Option<RoleRefusal> {
        let Some(role) = self.roles.iter().find(|known| known.id == role.get())
        else {
            return Some(RoleRefusal::Unknown);
        };
        refusal(self.guild.get(), role, self.bot_ceiling, invoker_ceiling)
    }
}

fn ids(roles: &[RoleId]) -> Vec<u64> {
    roles.iter().map(|role| role.get()).collect()
}

/// Call when the guild's roles changed.
pub async fn forget_guild_roles(guild: GuildId, bot: UserId) {
    ROLES.invalidate(&(guild, bot)).await;
}

/// Checks a role that `invoker` wants the bot to hand out.
pub async fn check_assignable(
    http: &Http,
    guild: GuildId,
    bot: UserId,
    invoker: &Member,
    role: RoleId,
) -> Result<(), RoleError> {
    if !can_manage_roles(invoker.permissions) {
        return Err(RoleRefusal::NeedManageRoles.into());
    }

    let roles = GuildRoles::load(http, guild, bot).await?;
    let invoker_ceiling = if guild_owner(http, guild).await? == invoker.user.id {
        None
    } else {
        Some(ceiling(&ids(&invoker.roles), &roles.roles))
    };
    roles
        .refusal(role, invoker_ceiling)
        .map_or(Ok(()), |refusal| Err(refusal.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granted {
    Placed,
    AlreadyHeld,
    /// Another change to the same role is under way; it follows within a minute.
    Queued,
}

fn status(error: &serenity::Error) -> Option<u16> {
    let serenity::Error::Http(http) = error else {
        return None;
    };
    http.status_code().map(|status| status.as_u16())
}

fn denied(error: serenity::Error) -> RoleError {
    if status(&error) == Some(403) {
        RoleRefusal::BotNeedsManageRoles.into()
    } else {
        error.into()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Give<'a> {
    pub user: UserId,
    pub role: RoleId,
    /// The member's current roles; fetched when `None`.
    pub held: Option<&'a [RoleId]>,
    /// For the server's audit log, when the rule's source says too little.
    pub reason: Option<&'a str>,
}

/// Gives the role at once and records why. On an error nothing is recorded.
pub async fn grant_now(
    http: &Http,
    pool: &PgPool,
    me: Identity,
    rule: RuleRef<'_>,
    give: Give<'_>,
) -> Result<Granted, RoleError> {
    let Give { user, role, held, reason } = give;
    let guild = GuildId::new(as_u64(rule.guild));
    let roles = GuildRoles::cached(http, guild, me.user_id).await?;
    if let Some(refusal) = roles.refusal(role, None) {
        return Err(refusal.into());
    }

    let (user_id, role_id) = (as_i64(user.get()), as_i64(role.get()));
    let has_role = match held {
        Some(held) => held.contains(&role),
        None => http.get_member(guild, user).await?.roles.contains(&role),
    };
    if has_role {
        role_grants::record_held(pool, rule, role_id, user_id).await?;
        return Ok(Granted::AlreadyHeld);
    }

    let Some(claim) = role_grants::begin_add(pool, rule, role_id, user_id).await?
    else {
        return Ok(Granted::Queued);
    };
    let reason = reason.or_else(|| Some(rule.source.audit_reason()));
    match http.add_member_role(guild, user, role, reason).await {
        Ok(()) => {
            role_grants::settle(pool, &claim, Outcome::Placed).await?;
            Ok(Granted::Placed)
        },
        Err(error) => {
            role_grants::withdraw(pool, rule, role_id, user_id).await?;
            // After a transient error the role may be on the member: the row stays
            // `adding`, and a later run removes the role.
            if !is_transient(&error) {
                role_grants::settle(pool, &claim, Outcome::Removed).await?;
            }
            Err(denied(error))
        },
    }
}

/// Ends the grant and takes the role away, unless another rule wants it or the
/// member had it before Zayden gave it. Works for roles given before grants were
/// recorded.
pub async fn strip_now(
    http: &Http,
    pool: &PgPool,
    rule: RuleRef<'_>,
    user: UserId,
    role: RoleId,
) -> Result<bool, RoleError> {
    let (user_id, role_id) = (as_i64(user.get()), as_i64(role.get()));
    let Some(claim) = role_grants::begin_strip(pool, rule, role_id, user_id).await?
    else {
        return Ok(false);
    };

    let guild = GuildId::new(as_u64(rule.guild));
    let reason = Some(rule.source.audit_reason());
    let Err(error) = http.remove_member_role(guild, user, role, reason).await else {
        role_grants::settle(pool, &claim, Outcome::Removed).await?;
        return Ok(true);
    };
    if status(&error) == Some(404) {
        role_grants::settle(pool, &claim, Outcome::Removed).await?;
        return Ok(false);
    }
    if !is_transient(&error) {
        role_grants::settle(pool, &claim, Outcome::RemoveRefused).await?;
    }
    Err(denied(error))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Done,
    /// More changes are due.
    More,
    /// Discord failed, or another change is still under way.
    Waiting,
}

struct Run<'a> {
    http: &'a Http,
    pool: &'a PgPool,
    me: Identity,
    roles: &'a GuildRoles,
}

impl Run<'_> {
    const fn guild(&self) -> GuildId {
        self.roles.guild
    }

    /// `false` when Discord should be tried again later.
    async fn apply(&self, change: &Change) -> sqlx::Result<bool> {
        let (guild, slot) = (as_i64(self.guild().get()), self.me.slot);
        let (user, role) = (change.user, change.role);
        match change.kind {
            ChangeKind::Add => self.add(change).await,
            ChangeKind::Remove => {
                let claim =
                    role_grants::claim_remove(self.pool, guild, slot, user, role)
                        .await?;
                match claim {
                    Some(claim) => self.take(&claim).await,
                    None => Ok(true),
                }
            },
            ChangeKind::Resume => {
                let claim =
                    role_grants::claim_resume(self.pool, guild, slot, user, role)
                        .await?;
                match claim {
                    Some((claim, true)) => self.resume(&claim, change.reason).await,
                    Some((claim, false)) => self.take(&claim).await,
                    None => Ok(true),
                }
            },
        }
    }

    async fn add(&self, change: &Change) -> sqlx::Result<bool> {
        let (guild, slot) = (as_i64(self.guild().get()), self.me.slot);
        let (user, role) = (change.user, change.role);
        let role_id = RoleId::new(as_u64(role));
        let note =
            |note| role_grants::note(self.pool, guild, slot, user, role, note);

        if let Some(refusal) = self.roles.refusal(role_id, None) {
            debug!(%refusal, guild, user, role, "role not given");
            note(Note::AddRefused).await?;
            return Ok(true);
        }
        let member =
            self.http.get_member(self.guild(), UserId::new(as_u64(user))).await;
        match member {
            Ok(member) if member.roles.contains(&role_id) => {
                note(Note::Found).await?;
                Ok(true)
            },
            Ok(_) => {
                let claim =
                    role_grants::claim_add(self.pool, guild, slot, user, role)
                        .await?;
                match claim {
                    Some(claim) => self.give(&claim, change.reason).await,
                    None => Ok(true),
                }
            },
            Err(error) if is_transient(&error) => {
                warn!(?error, guild, user, "member lookup failed");
                Ok(false)
            },
            Err(error) => {
                debug!(?error, guild, user, role, "role not given");
                note(Note::AddRefused).await?;
                Ok(true)
            },
        }
    }

    /// Finishes an add that was cut off. The role may have become off limits since,
    /// so then nothing is given and what the member has is recorded.
    async fn resume(&self, claim: &Claim, reason: &str) -> sqlx::Result<bool> {
        let role = RoleId::new(as_u64(claim.role));
        let Some(refusal) = self.roles.refusal(role, None) else {
            return self.give(claim, reason).await;
        };
        debug!(%refusal, ?claim, "role not given");

        let user = UserId::new(as_u64(claim.user));
        let outcome = match self.http.get_member(self.guild(), user).await {
            Ok(member) if member.roles.contains(&role) => Outcome::Placed,
            Err(error) if is_transient(&error) => {
                warn!(?error, ?claim, "member lookup failed");
                return Ok(false);
            },
            Ok(_) | Err(_) => Outcome::AddRefused,
        };
        role_grants::settle(self.pool, claim, outcome).await?;
        Ok(true)
    }

    async fn give(&self, claim: &Claim, reason: &str) -> sqlx::Result<bool> {
        let added = self
            .http
            .add_member_role(
                self.guild(),
                UserId::new(as_u64(claim.user)),
                RoleId::new(as_u64(claim.role)),
                Some(reason),
            )
            .await;
        self.finish(claim, added, Outcome::Placed, Outcome::AddRefused).await
    }

    async fn take(&self, claim: &Claim) -> sqlx::Result<bool> {
        let removed = self
            .http
            .remove_member_role(
                self.guild(),
                UserId::new(as_u64(claim.user)),
                RoleId::new(as_u64(claim.role)),
                Some(REMOVAL_REASON),
            )
            .await;
        let refused = match &removed {
            Err(error) if status(error) == Some(404) => Outcome::Removed,
            _ => Outcome::RemoveRefused,
        };
        self.finish(claim, removed, Outcome::Removed, refused).await
    }

    async fn finish(
        &self,
        claim: &Claim,
        result: serenity::Result<()>,
        done: Outcome,
        refused: Outcome,
    ) -> sqlx::Result<bool> {
        let outcome = match result {
            Ok(()) => done,
            Err(error) if is_transient(&error) => {
                warn!(?error, ?claim, "role change failed");
                return Ok(false);
            },
            Err(error) => {
                debug!(?error, ?claim, "role change refused");
                refused
            },
        };
        role_grants::settle(self.pool, claim, outcome).await?;
        Ok(true)
    }
}

/// Brings a guild's roles in line with its grants, a few changes at a time.
pub async fn reconcile(
    http: &Http,
    pool: &PgPool,
    me: Identity,
    guild: GuildId,
) -> Result<Progress, RoleError> {
    let guild_id = as_i64(guild.get());
    role_grants::tidy(pool, guild_id, me.slot).await?;
    let changes =
        role_grants::pending(pool, guild_id, me.slot, CHANGES_PER_RUN).await?;

    let mut failed = false;
    if !changes.is_empty() {
        let roles = match GuildRoles::load(http, guild, me.user_id).await {
            Ok(roles) => roles,
            Err(error) if is_transient(&error) => return Err(error.into()),
            Err(error) => {
                debug!(?error, %guild, "roles left alone: no access to the server");
                return Ok(Progress::Done);
            },
        };
        let run = Run { http, pool, me, roles: &roles };
        for change in &changes {
            failed |= !run.apply(change).await?;
        }
    }

    let mut conn = pool.acquire().await?;
    let left = role_grants::backlog(&mut conn, guild_id, me.slot).await?;
    Ok(if left.changes && !failed {
        Progress::More
    } else if left.changes || left.in_flight {
        Progress::Waiting
    } else {
        Progress::Done
    })
}
