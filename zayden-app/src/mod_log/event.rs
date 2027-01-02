use std::fmt::{self, Display, Formatter};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    Busy,
    Personal,
}

macro_rules! logs {
    ($(
        $source:ident $source_key:literal $source_label:literal
        in $parent:ident [$($source_flag:ident)*]
        {
            $($event:ident $key:literal $label:literal $([$($flag:ident)+])?,)+
        }
    )+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Source {
            All,
            Server,
            $($source,)+
        }

        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Event {
            $($($event,)+)+
        }

        impl Source {
            pub const EACH: &'static [Self] = &[$(Self::$source,)+];

            #[must_use]
            pub const fn key(self) -> &'static str {
                match self {
                    Self::All => "all",
                    Self::Server => "server",
                    $(Self::$source => $source_key,)+
                }
            }

            #[must_use]
            pub const fn label(self) -> &'static str {
                match self {
                    Self::All => "Main log",
                    Self::Server => "Server changes",
                    $(Self::$source => $source_label,)+
                }
            }

            #[must_use]
            pub const fn flags(self) -> &'static [Flag] {
                match self {
                    Self::All | Self::Server => &[],
                    $(Self::$source => &[$(Flag::$source_flag,)*],)+
                }
            }

            #[must_use]
            pub const fn events(self) -> &'static [Event] {
                match self {
                    Self::All | Self::Server => &[],
                    $(Self::$source => &[$(Event::$event,)+],)+
                }
            }

            const fn parent(self) -> Option<Self> {
                match self {
                    Self::All => None,
                    Self::Server => Some(Self::All),
                    $(Self::$source => Some(Self::$parent),)+
                }
            }
        }

        impl Event {
            pub const EACH: &'static [Self] = &[$($(Self::$event,)+)+];

            #[must_use]
            pub const fn source(self) -> Source {
                match self {
                    $($(Self::$event)|+ => Source::$source,)+
                }
            }

            #[must_use]
            pub const fn key(self) -> &'static str {
                match self {
                    $($(Self::$event => concat!($source_key, ".", $key),)+)+
                }
            }

            #[must_use]
            pub const fn label(self) -> &'static str {
                match self {
                    $($(Self::$event => $label,)+)+
                }
            }

            #[must_use]
            pub const fn flags(self) -> &'static [Flag] {
                match self {
                    $($(Self::$event => &[$($(Flag::$flag,)+)?],)+)+
                }
            }
        }
    };
}

logs! {
    Infractions "infractions" "Infractions" in All [] {
        InfractionsWarned "warned" "Warned",
        InfractionsMuted "muted" "Muted",
        InfractionsBanned "banned" "Banned",
        InfractionsRestricted "restricted" "Restricted",
        InfractionsUnrestricted "unrestricted" "Restriction lifted",
    }
    Honeypot "honeypot" "Honeypot" in All [] {
        HoneypotSoftbanned "softbanned" "Softbanned",
        HoneypotBanned "banned" "Banned",
    }
    RoleGrants "role_grants" "Automatic roles" in All [] {
        RoleGrantsGiven "given" "Role given",
        RoleGrantsTaken "taken" "Role taken",
        RoleGrantsRefused "refused" "Role refused",
    }
    Tickets "tickets" "Tickets" in All [] {
        TicketsSolved "solved" "Solved",
        TicketsClosed "closed" "Closed",
        TicketsIdle "idle" "Closed for being idle",
    }
    Settings "settings" "Settings" in All [] {
        SettingsChanged "changed" "Setting changed",
        SettingsModules "modules" "Module switched on or off",
    }
    Marketplace "marketplace" "Marketplace" in All [] {
        MarketplacePosted "posted" "Posted or renewed",
        MarketplaceEdited "edited" "Edited",
        MarketplaceClosed "closed" "Closed",
        MarketplaceInterest "interest" "Someone is interested",
        MarketplaceTrades "trades" "Trade",
        MarketplaceFlagged "flagged" "Flagged or removed",
        MarketplaceBlocked "blocked" "Member blocked or unblocked",
        MarketplaceReports "reports" "Report",
    }
    ServerDetails "server_details" "Server details" in Server [] {
        ServerDetailsName "name" "Name or description changed",
        ServerDetailsImages "images" "Icon, banner or splash changed",
        ServerDetailsOwner "owner" "New owner",
        ServerDetailsInviteLink "invite_link" "Custom invite link changed",
        ServerDetailsSecurity "security" "Security settings changed",
        ServerDetailsChannels "channels" "System or AFK channel changed",
        ServerDetailsOther "other" "Other server settings",
    }
    Channels "channels" "Channels" in Server [] {
        ChannelsCreated "created" "Channel created",
        ChannelsDeleted "deleted" "Channel deleted",
        ChannelsName "name" "Name changed",
        ChannelsTopic "topic" "Topic changed",
        ChannelsCategory "category" "Moved to another category",
        ChannelsPermissions "permissions" "Permissions changed",
        ChannelsSlowmode "slowmode" "Slowmode changed",
        ChannelsAgeLimit "age_limit" "Age limit changed",
        ChannelsVoice "voice" "Voice settings changed",
        ChannelsThreads "threads" "Thread settings changed",
        ChannelsMoved "moved" "Order changed",
        ChannelsOther "other" "Other channel settings",
    }
    Roles "roles" "Roles" in Server [] {
        RolesCreated "created" "Role created",
        RolesDeleted "deleted" "Role deleted",
        RolesName "name" "Name changed",
        RolesPermissions "permissions" "Permissions changed",
        RolesLook "look" "Color, icon or display changed",
        RolesMentionable "mentionable" "Who can mention it changed",
        RolesMoved "moved" "Order changed",
        RolesOther "other" "Other role settings",
    }
    Invites "invites" "Invites" in Server [] {
        InvitesCreated "created" "Created",
        InvitesChanged "changed" "Changed",
        InvitesDeleted "deleted" "Deleted",
    }
    Webhooks "webhooks" "Webhooks" in Server [] {
        WebhooksCreated "created" "Created",
        WebhooksChanged "changed" "Changed",
        WebhooksDeleted "deleted" "Deleted",
    }
    Emoji "emoji" "Emoji and sounds" in Server [] {
        EmojiAdded "emoji_added" "Emoji added",
        EmojiChanged "emoji_changed" "Emoji changed",
        EmojiDeleted "emoji_deleted" "Emoji deleted",
        StickerAdded "sticker_added" "Sticker added",
        StickerChanged "sticker_changed" "Sticker changed",
        StickerDeleted "sticker_deleted" "Sticker deleted",
        SoundAdded "sound_added" "Sound added",
        SoundChanged "sound_changed" "Sound changed",
        SoundDeleted "sound_deleted" "Sound deleted",
    }
    Apps "apps" "Apps" in Server [] {
        AppsAdded "added" "App added",
        AppsChanged "changed" "App changed",
        AppsRemoved "removed" "App removed",
        AppsBotAdded "bot_added" "Bot added",
        AppsCommands "commands" "Command permissions",
    }
    Automod "automod" "AutoMod" in Server [] {
        AutomodCreated "created" "Rule created",
        AutomodDeleted "deleted" "Rule deleted",
        AutomodToggled "toggled" "Rule switched on or off",
        AutomodName "name" "Rule renamed",
        AutomodActions "actions" "Rule actions changed",
        AutomodFilter "filter" "Rule filter changed",
        AutomodRoles "roles" "Exempt roles changed",
        AutomodChannels "channels" "Exempt channels changed",
        AutomodAllowedWords "allowed_words" "Allowed words changed",
        AutomodOther "other" "Other rule settings",
    }
    Onboarding "onboarding" "Onboarding" in Server [] {
        OnboardingQuestionAdded "question_added" "Question added",
        OnboardingQuestionChanged "question_changed" "Question changed",
        OnboardingQuestionRemoved "question_removed" "Question removed",
        OnboardingChanged "changed" "Onboarding changed",
        OnboardingGuide "guide" "Server guide",
    }
    Members "members" "Members" in All [] {
        MembersKicked "kicked" "Kicked",
        MembersBanned "banned" "Banned",
        MembersUnbanned "unbanned" "Unbanned",
        MembersPruned "pruned" "Pruned",
        MembersTimedOut "timed_out" "Timed out",
        MembersTimeoutLifted "timeout_lifted" "Timeout lifted",
        MembersNickname "nickname" "Nickname changed by staff",
        MembersRoles "roles" "Roles changed by staff",
        MembersVoiceMute "voice_mute" "Muted or deafened in voice",
        MembersOther "other" "Other member changes",
    }
    Joins "joins" "Joins" in All [Busy] {
        JoinsJoined "joined" "Joined",
        JoinsYoung "young" "Joined with a new account",
        JoinsLeft "left" "Left",
        JoinsBots "bots" "Bot joined",
    }
    Voice "voice" "Voice" in All [Busy Personal] {
        VoiceJoined "joined" "Joined",
        VoiceLeft "left" "Left",
        VoiceSwitched "switched" "Switched channel",
        VoiceStaff "staff" "Moved or disconnected by staff",
    }
    Messages "messages" "Messages" in All [Busy Personal] {
        MessagesEdited "edited" "Edited",
        MessagesDeleted "deleted" "Deleted",
        MessagesDeletedTogether "deleted_together" "Many deleted at once",
        MessagesStaffDeleted "staff_deleted" "Deleted by staff",
        MessagesPinned "pinned" "Pinned or unpinned",
    }
}

impl Source {
    #[must_use]
    pub const fn in_text(self) -> &'static str {
        if matches!(self, Self::All) {
            "main log"
        } else if matches!(self, Self::Server) {
            "server changes"
        } else {
            self.label()
        }
    }
}

impl Event {
    #[must_use]
    pub const fn is_audited(self) -> bool {
        let source = self.source();
        matches!(source, Source::Members)
            || matches!(source.parent(), Some(Source::Server))
            || matches!(
                self,
                Self::VoiceStaff | Self::MessagesStaffDeleted | Self::MessagesPinned
            )
    }
}

impl Display for Event {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.label(), self.source().label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Row {
    Source(Source),
    Event(Event),
}

impl Row {
    pub fn each() -> impl Iterator<Item = Self> {
        [Source::All, Source::Server].into_iter().map(Self::Source).chain(
            Source::EACH.iter().flat_map(|source| {
                let events = source.events().iter().copied().map(Self::Event);
                std::iter::once(Self::Source(*source)).chain(events)
            }),
        )
    }

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Source(source) => source.key(),
            Self::Event(event) => event.key(),
        }
    }

    #[must_use]
    pub const fn flags(self) -> &'static [Flag] {
        match self {
            Self::Source(source) => source.flags(),
            Self::Event(event) => event.flags(),
        }
    }

    #[must_use]
    pub const fn follows(self) -> Option<Source> {
        if !self.flags().is_empty() {
            return None;
        }
        match self {
            Self::Source(source) => source.parent(),
            Self::Event(event) => Some(event.source()),
        }
    }
}

impl From<Source> for Row {
    fn from(source: Source) -> Self {
        Self::Source(source)
    }
}

impl From<Event> for Row {
    fn from(event: Event) -> Self {
        Self::Event(event)
    }
}

impl Display for Row {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(source) => f.write_str(source.label()),
            Self::Event(event) => event.fmt(f),
        }
    }
}
