use async_trait::async_trait;
use bot_runtime::{BotError, ModuleSet, RegistryBuilder};
use serenity::all::GatewayIntents;
use zayden_core::{EventKind, Module, OverlapError};

struct Listener(&'static [EventKind]);

#[async_trait]
impl Module for Listener {
    fn id(&self) -> &'static str {
        "listener"
    }

    fn register(&self, _b: &mut RegistryBuilder) -> Result<(), OverlapError> {
        Ok(())
    }

    fn events(&self) -> &'static [EventKind] {
        self.0
    }
}

fn intents(events: &'static [EventKind]) -> Result<GatewayIntents, BotError> {
    Ok(ModuleSet::new(vec![Box::new(Listener(events))])?.intents())
}

#[test]
fn frequent_events_are_requested_only_by_a_module_that_listens() {
    let without = intents(&[EventKind::Message]).unwrap();
    assert!(without.contains(GatewayIntents::MESSAGE_CONTENT));

    let typing = intents(&[EventKind::Message, EventKind::TypingStart]).unwrap();
    assert!(!without.contains(GatewayIntents::GUILD_MESSAGE_TYPING));
    assert_eq!(typing, without | GatewayIntents::GUILD_MESSAGE_TYPING);

    let audit = intents(&[EventKind::Message, EventKind::AuditLogEntry]).unwrap();
    assert!(!without.contains(GatewayIntents::GUILD_MODERATION));
    assert_eq!(audit, without | GatewayIntents::GUILD_MODERATION);
}
