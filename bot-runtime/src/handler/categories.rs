use std::sync::Arc;
use std::time::Duration;

use serenity::all::{
    ChannelId,
    Event,
    GuildCreateGuild,
    GuildId,
    GuildThread,
    MaybeObfuscated,
};
use tokio::time::sleep;
use zayden_core::as_i64;

use super::Handler;

/// Whoever was in a deleted channel leaves it at the same moment.
const KEPT_AFTER_DELETION: Duration = Duration::from_mins(1);

impl Handler {
    pub(super) fn sync_categories(&self, event: &Event) {
        let categories = &self.app.categories;

        if let Event::GuildCreate(created) = event {
            if let GuildCreateGuild::Available(guild) = &created.guild {
                let viewable = guild
                    .viewable_channels
                    .iter()
                    .map(|channel| pair(channel.id, channel.parent_id));
                let hidden = guild
                    .obfuscated_channels
                    .iter()
                    .map(|channel| pair(channel.id, channel.parent_id));
                let threads = guild.threads.iter().map(in_channel);
                categories.sync_guild(
                    as_i64(guild.id.get()),
                    viewable.chain(hidden).chain(threads),
                );
            }
        } else if let Event::GuildDelete(deleted) = event {
            categories.drop_guild(as_i64(deleted.guild.id.get()));
        } else if let Event::ChannelCreate(created) = event {
            self.set_category(&created.channel, created.channel.parent_id());
        } else if let Event::ChannelUpdate(updated) = event {
            self.set_category(&updated.channel, updated.channel.parent_id());
        } else if let Event::ChannelDelete(deleted) = event {
            let guild = as_i64(guild_of(&deleted.channel).get());
            let channel = as_i64(deleted.channel.id().get());
            let categories = Arc::clone(categories);
            tokio::spawn(async move {
                sleep(KEPT_AFTER_DELETION).await;
                categories.set(guild, channel, None);
            });
        } else if let Event::ThreadCreate(created) = event {
            self.set_thread(&created.thread);
        } else if let Event::ThreadUpdate(updated) = event {
            self.set_thread(&updated.thread);
        } else if let Event::ThreadListSync(synced) = event {
            for thread in &synced.threads {
                self.set_thread(thread);
            }
        } else if let Event::ThreadDelete(deleted) = event {
            let thread = &deleted.thread;
            let guild = as_i64(thread.guild_id.get());
            categories.set(guild, as_i64(thread.id.get()), None);
        }
    }

    fn set_thread(&self, thread: &GuildThread) {
        let (id, channel) = in_channel(thread);
        let guild = as_i64(thread.base.guild_id.get());
        self.app.categories.set(guild, id, channel);
    }

    fn set_category(&self, channel: &MaybeObfuscated, category: Option<ChannelId>) {
        let (id, category) = pair(channel.id(), category);
        let guild = as_i64(guild_of(channel).get());
        self.app.categories.set(guild, id, category);
    }
}

const fn guild_of(channel: &MaybeObfuscated) -> GuildId {
    match channel {
        MaybeObfuscated::Viewable(channel) => channel.base.guild_id,
        MaybeObfuscated::Obfuscated(channel) => channel.guild_id,
    }
}

const fn in_channel(thread: &GuildThread) -> (i64, Option<i64>) {
    (as_i64(thread.id.get()), Some(as_i64(thread.parent_id.get())))
}

fn pair(channel: ChannelId, category: Option<ChannelId>) -> (i64, Option<i64>) {
    (as_i64(channel.get()), category.map(|category| as_i64(category.get())))
}
