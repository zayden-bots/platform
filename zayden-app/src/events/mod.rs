mod channel;
mod deadlock_app;
pub mod listener;

pub use channel::Channel;
pub use deadlock_app::DeadlockAppEvent;
use serde::{Deserialize, Serialize};

use crate::applications::Slot;
use crate::entitlement::EntitlementScope;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AppEvent {
    ConfigChanged(u64),
    ModulesChanged { guild_id: u64, slot: Slot },
    EntitlementChanged(EntitlementScope),
    PatreonPost(String),
    YoutubeUpload(String),
    HostingPaid(i64),
    ServingChanged(u64),
    CustomBotsChanged(u64),
    LoadoutsChanged,
    TaskScheduled(u64),
    DeliveryChanged(u64),
    WebhookBroken { guild_id: u64, channel_id: u64, application_id: u64 },
    DeadlockApp(DeadlockAppEvent),
    Resync,
}
