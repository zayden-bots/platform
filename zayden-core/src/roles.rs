use std::borrow::Cow;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use moka::future::Cache;
use serde_json::Value;
use serenity::all::{
    Colour,
    GuildId,
    Http,
    Member,
    Permissions,
    Role,
    RoleId,
    UserId,
};
use sqlx::PgPool;
use tracing::{debug, warn};
use zayden_app::applications::Slot;
use zayden_app::mod_log::Event;
use zayden_app::role_grants::{
    self,
    Change,
    ChangeKind,
    Claim,
    Note,
    Outcome,
    Resumed,
    RuleRef,
};

use crate::error::Respond;
use crate::identity::Identity;
use crate::mod_log::{self, Entry};
use crate::retry::is_transient;
use crate::snowflake::{as_i64, as_u64};
use crate::staff::{can_manage_roles, is_safe_role};
use crate::text::escape_markdown;
use crate::tier::guild_owner;

/// Discord allows about ten role changes per ten seconds in one guild.
const CHANGES_PER_RUN: i64 = 10;
const ROLES_TTL: Duration = Duration::from_secs(30);
const ROLES_CAPACITY: u64 = 1_024;
const REMOVAL_REASON: &str = "Role rule no longer applies";
const REFUSAL_TTL: Duration = Duration::from_hours(1);
const REFUSAL_CAPACITY: u64 = 4_096;

static ROLES: LazyLock<Cache<(GuildId, UserId), Arc<GuildRoles>>> =
    LazyLock::new(|| {
        Cache::builder().time_to_live(ROLES_TTL).max_capacity(ROLES_CAPACITY).build()
    });

static REFUSALS: LazyLock<Cache<(i64, Slot, i64, Step), ()>> = LazyLock::new(|| {
    Cache::builder().time_to_live(REFUSAL_TTL).max_capacity(REFUSAL_CAPACITY).build()
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Step {
    Give,
    Take,
}

#[derive(Debug, Clone, Copy)]
struct Logged<'a> {
    guild: i64,
    slot: Slot,
    user: i64,
    role: i64,
    step: Step,
    reason: &'a str,
}

impl Logged<'_> {
    fn entry(&self, title: &'static str) -> Entry {
        let role = as_u64(self.role);
        Entry::new(title)
            .member("Member", self.user)
            .line("Role", format!("<@&{role}> (`{role}`)"))
            .line("Why", escape_markdown(self.reason))
    }

    fn done(&self) -> sqlx::Result<(Event, Value)> {
        let (event, title) = match self.step {
            Step::Give => (Event::RoleGrantsGiven, "Role given"),
            Step::Take => (Event::RoleGrantsTaken, "Role taken away"),
        };
        Ok((event, mod_log::quiet(&self.entry(title))?))
    }

    async fn refused(&self, pool: &PgPool, error: &RoleError) {
        let key = (self.guild, self.slot, self.role, self.step);
        if REFUSALS.contains_key(&key) {
            return;
        }
        let problem = error.user_message();
        let entry = self
            .entry(match self.step {
                Step::Give => "Role not given",
                Step::Take => "Role not taken away",
            })
            .colour(Colour::ORANGE)
            .line("Problem", problem.as_deref().unwrap_or("Discord refused it."))
            .body("-# Logged once an hour at most for each role.");
        match self.write(pool, &entry).await {
            Ok(true) => REFUSALS.insert(key, ()).await,
            Ok(false) => {},
            Err(error) => warn!(?error, ?self, "refused role not logged"),
        }
    }

    async fn write(&self, pool: &PgPool, entry: &Entry) -> sqlx::Result<bool> {
        let mut conn = pool.acquire().await?;
        let step = self.step;
        let key = format!("refused:{step:?}:{}:{}", self.role, self.slot.as_str());
        let (guild, slot, event) = (self.guild, self.slot, Event::RoleGrantsRefused);
        mod_log::write(&mut conn, guild, slot, event, &key, entry.post()).await
    }
}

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

#[must_use]
pub fn ceiling(held: &[u64], roles: &[RoleFacts]) -> i16 {
    roles
        .iter()
        .filter(|role| held.contains(&role.id))
        .map(|role| role.position)
        .max()
        .unwrap_or(0)
}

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

pub async fn forget_guild_roles(guild: GuildId, bot: UserId) {
    ROLES.invalidate(&(guild, bot)).await;
}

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
    pub held: Option<&'a [RoleId]>,
    pub reason: Option<&'a str>,
}

pub async fn grant_now(
    http: &Http,
    pool: &PgPool,
    me: Identity,
    rule: RuleRef<'_>,
    give: Give<'_>,
) -> Result<Granted, RoleError> {
    let Give { user, role, held, reason } = give;
    let guild = GuildId::new(as_u64(rule.guild));
    let (user_id, role_id) = (as_i64(user.get()), as_i64(role.get()));
    let reason = reason.unwrap_or_else(|| rule.source.audit_reason());
    let logged = Logged {
        guild: rule.guild,
        slot: rule.slot,
        user: user_id,
        role: role_id,
        step: Step::Give,
        reason,
    };
    let roles = GuildRoles::cached(http, guild, me.user_id).await?;
    if let Some(refusal) = roles.refusal(role, None) {
        let error = refusal.into();
        logged.refused(pool, &error).await;
        return Err(error);
    }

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
    match http.add_member_role(guild, user, role, Some(reason)).await {
        Ok(()) => {
            let entry = Some(logged.done()?);
            role_grants::settle(pool, &claim, Outcome::Placed, entry).await?;
            Ok(Granted::Placed)
        },
        Err(error) => {
            role_grants::withdraw(pool, rule, role_id, user_id).await?;
            // After a transient error the role may be on the member: the row stays
            // `adding`, and a later run removes the role.
            let lasting = !is_transient(&error);
            if lasting {
                role_grants::settle(pool, &claim, Outcome::Removed, None).await?;
            }
            let gone = status(&error) == Some(404);
            let error = denied(error);
            if lasting && !gone {
                logged.refused(pool, &error).await;
            }
            Err(error)
        },
    }
}

async fn may_have(http: &Http, guild: GuildId, user: UserId, role: RoleId) -> bool {
    http.get_member(guild, user)
        .await
        .map_or(true, |member| member.roles.contains(&role))
}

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
    let reason = rule.source.audit_reason();
    let logged = Logged {
        guild: rule.guild,
        slot: rule.slot,
        user: user_id,
        role: role_id,
        step: Step::Take,
        reason,
    };
    let had_role = may_have(http, guild, user, role).await;
    let removed = http.remove_member_role(guild, user, role, Some(reason)).await;
    let Err(error) = removed else {
        let entry = had_role.then(|| logged.done()).transpose()?;
        role_grants::settle(pool, &claim, Outcome::Removed, entry).await?;
        return Ok(true);
    };
    if status(&error) == Some(404) {
        role_grants::settle(pool, &claim, Outcome::Removed, None).await?;
        return Ok(false);
    }
    let lasting = !is_transient(&error);
    if lasting {
        role_grants::settle(pool, &claim, Outcome::RemoveRefused, None).await?;
    }
    let error = denied(error);
    if lasting {
        logged.refused(pool, &error).await;
    }
    Err(error)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Done,
    More,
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

    const fn logged<'r>(
        &self,
        (user, role): (i64, i64),
        step: Step,
        reason: &'r str,
    ) -> Logged<'r> {
        let guild = as_i64(self.guild().get());
        Logged { guild, slot: self.me.slot, user, role, step, reason }
    }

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
                    Some(claim) => self.take(&claim, false).await,
                    None => Ok(true),
                }
            },
            ChangeKind::Resume => {
                let claim =
                    role_grants::claim_resume(self.pool, guild, slot, user, role)
                        .await?;
                match claim {
                    Some((claim, Resumed::Add)) => {
                        self.resume(&claim, change.reason).await
                    },
                    Some((claim, resumed)) => {
                        self.take(&claim, resumed == Resumed::RemoveAgain).await
                    },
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
            self.logged((user, role), Step::Give, change.reason)
                .refused(self.pool, &refusal.into())
                .await;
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

    async fn resume(&self, claim: &Claim, reason: &str) -> sqlx::Result<bool> {
        let role = RoleId::new(as_u64(claim.role));
        let Some(refusal) = self.roles.refusal(role, None) else {
            return self.give(claim, reason).await;
        };
        debug!(%refusal, ?claim, "role not given");

        let logged = self.logged((claim.user, claim.role), Step::Give, reason);
        let user = UserId::new(as_u64(claim.user));
        match self.http.get_member(self.guild(), user).await {
            Ok(member) if member.roles.contains(&role) => {
                let entry = Some(logged.done()?);
                role_grants::settle(self.pool, claim, Outcome::Placed, entry)
                    .await?;
            },
            Err(error) if is_transient(&error) => {
                warn!(?error, ?claim, "member lookup failed");
                return Ok(false);
            },
            Ok(_) | Err(_) => {
                role_grants::settle(self.pool, claim, Outcome::AddRefused, None)
                    .await?;
                logged.refused(self.pool, &refusal.into()).await;
            },
        }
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
        let logged = self.logged((claim.user, claim.role), Step::Give, reason);
        self.finish(claim, added, logged).await
    }

    async fn take(&self, claim: &Claim, again: bool) -> sqlx::Result<bool> {
        let user = UserId::new(as_u64(claim.user));
        let role = RoleId::new(as_u64(claim.role));
        let had_role = again || may_have(self.http, self.guild(), user, role).await;
        let removed = self
            .http
            .remove_member_role(self.guild(), user, role, Some(REMOVAL_REASON))
            .await;
        if removed.is_ok() && !had_role {
            role_grants::settle(self.pool, claim, Outcome::Removed, None).await?;
            return Ok(true);
        }
        let logged =
            self.logged((claim.user, claim.role), Step::Take, REMOVAL_REASON);
        self.finish(claim, removed, logged).await
    }

    async fn finish(
        &self,
        claim: &Claim,
        result: serenity::Result<()>,
        logged: Logged<'_>,
    ) -> sqlx::Result<bool> {
        let (done, refused) = match logged.step {
            Step::Give => (Outcome::Placed, Outcome::AddRefused),
            Step::Take => (Outcome::Removed, Outcome::RemoveRefused),
        };
        let error = match result {
            Ok(()) => {
                let entry = Some(logged.done()?);
                role_grants::settle(self.pool, claim, done, entry).await?;
                return Ok(true);
            },
            Err(error) if is_transient(&error) => {
                warn!(?error, ?claim, "role change failed");
                return Ok(false);
            },
            Err(error) => error,
        };

        debug!(?error, ?claim, "role change refused");
        // The member left, so there is no role to take and nobody to give it to.
        let gone = status(&error) == Some(404);
        let outcome = if gone && logged.step == Step::Take { done } else { refused };
        role_grants::settle(self.pool, claim, outcome, None).await?;
        if !gone {
            logged.refused(self.pool, &denied(error)).await;
        }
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
