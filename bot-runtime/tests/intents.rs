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
fn typing_is_requested_only_by_a_module_that_listens() {
    let without = intents(&[EventKind::Message]).unwrap();
    let with = intents(&[EventKind::Message, EventKind::TypingStart]).unwrap();

    assert!(!without.contains(GatewayIntents::GUILD_MESSAGE_TYPING));
    assert_eq!(with, without | GatewayIntents::GUILD_MESSAGE_TYPING);
    assert!(without.contains(GatewayIntents::MESSAGE_CONTENT));
}
