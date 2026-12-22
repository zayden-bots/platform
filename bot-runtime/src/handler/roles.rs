use serenity::all::{GuildId, Member};
use sqlx::PgPool;
use zayden_app::role_grants;
use zayden_core::roles::forget_guild_roles;
use zayden_core::{as_i64, serenity_to_jiff};

use super::Handler;
use crate::Result;

impl Handler {
    pub(super) async fn member_joined(
        &self,
        member: &Member,
        pool: &PgPool,
    ) -> Result<()> {
        let Some(joined_at) = member.joined_at else {
            return Ok(());
        };
        let mut conn = pool.acquire().await?;
        role_grants::member_joined(
            &mut conn,
            as_i64(member.guild_id.get()),
            self.me.slot,
            as_i64(member.user.id.get()),
            serenity_to_jiff(&joined_at)?,
        )
        .await?;
        Ok(())
    }

    /// A moved or edited role may make a refused change possible.
    pub(super) async fn roles_changed(
        &self,
        guild: GuildId,
        pool: &PgPool,
    ) -> Result<()> {
        forget_guild_roles(guild, self.me.user_id).await;
        let mut conn = pool.acquire().await?;
        role_grants::retry_refused(&mut conn, as_i64(guild.get()), self.me.slot)
            .await?;
        Ok(())
    }
}
