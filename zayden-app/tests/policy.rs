use zayden_app::entitlement::{Feature, TierScope, scope};

#[test]
fn scope_table() {
    let table = [
        (Feature::AiChat, TierScope::UserOrServer),
        (Feature::Counting, TierScope::Server),
        (Feature::FamilyTree, TierScope::Server),
        (Feature::Greetings, TierScope::Server),
        (Feature::TicketAi, TierScope::Server),
        (Feature::Music, TierScope::UserInGuild),
        (Feature::Hosting, TierScope::User),
        (Feature::PalworldUpload, TierScope::User),
    ];

    for (feature, expected) in table {
        assert_eq!(scope(feature), expected, "{feature:?}");
    }
}
