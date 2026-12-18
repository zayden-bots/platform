#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Feature {
    AiChat,
    Counting,
    FamilyTree,
    Greetings,
    Hosting,
    Music,
    PalworldUpload,
    TicketAi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TierScope {
    User,
    Server,
    UserInGuild,
    UserOrServer,
}

#[must_use]
pub const fn scope(feature: Feature) -> TierScope {
    match feature {
        Feature::AiChat => TierScope::UserOrServer,
        Feature::Counting
        | Feature::FamilyTree
        | Feature::Greetings
        | Feature::TicketAi => TierScope::Server,
        Feature::Music => TierScope::UserInGuild,
        Feature::Hosting | Feature::PalworldUpload => TierScope::User,
    }
}
