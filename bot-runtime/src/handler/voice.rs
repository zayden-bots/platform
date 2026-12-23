use std::sync::Arc;

use jiff::Timestamp;
use serenity::all::{
    AfkMetadata,
    Context,
    Event,
    Guild,
    GuildCreateGuild,
    VoiceState,
};
use tracing::{Instrument, info_span};
use zayden_app::presence::Seat;
use zayden_core::as_i64;
use zayden_core::ctx::EventCtx;

use super::Handler;

impl Handler {
    pub(super) fn voice_changed(&self, ctx: &Context, state: VoiceState) {
        let Some(guild) = state.guild_id else {
            return;
        };

        let bot = state.member.as_ref().is_some_and(|member| member.user.bot());
        let moved = self.app.presence.update(
            as_i64(guild.get()),
            as_i64(state.user_id.get()),
            seat(&state, bot),
            Timestamp::now(),
        );

        let ctx = ctx.clone();
        let app = Arc::clone(&self.app);
        let caps = Arc::clone(&self.caps);
        let modules = Arc::clone(&self.modules);
        let me = self.me;
        let span = info_span!(
            "voice_state",
            guild_id = %guild,
            user_id = %state.user_id,
        );

        tokio::spawn(
            async move {
                let cx = EventCtx { ctx: &ctx, app, caps, me };
                modules.voice(&cx, &moved, &state).await;
            }
            .instrument(span),
        );
    }

    pub(super) fn sync_voice(&self, event: &Event) {
        let presence = &self.app.presence;

        if let Event::GuildCreate(created) = event {
            if let GuildCreateGuild::Available(guild) = &created.guild {
                presence.sync_guild(
                    as_i64(guild.id.get()),
                    guild.afk_metadata.as_ref().map(afk_channel),
                    seats(guild),
                    Timestamp::now(),
                );
            }
        } else if let Event::GuildDelete(deleted) = event {
            presence.drop_guild(as_i64(deleted.guild.id.get()), Timestamp::now());
        } else if let Event::GuildUpdate(updated) = event {
            presence.set_afk(
                as_i64(updated.guild.id.get()),
                updated.guild.afk_metadata.as_ref().map(afk_channel),
                Timestamp::now(),
            );
        }
    }
}

fn seat(state: &VoiceState, bot: bool) -> Option<Seat> {
    state.channel_id.map(|channel| Seat {
        channel: as_i64(channel.get()),
        deafened: state.self_deaf() || state.deaf(),
        bot,
    })
}

fn seats(guild: &Guild) -> impl Iterator<Item = (i64, Seat)> {
    guild.voice_states.iter().filter_map(|state| {
        let bot = guild
            .members
            .get(&state.user_id)
            .is_some_and(|member| member.user.bot());
        Some((as_i64(state.user_id.get()), seat(state, bot)?))
    })
}

const fn afk_channel(afk: &AfkMetadata) -> i64 {
    as_i64(afk.afk_channel_id.get())
}
