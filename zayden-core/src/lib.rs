use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::BuildHasher;

use serenity::all::{
    GenericInteractionChannel,
    Message,
    MessageCommandInteractionMetadata,
    MessageInteractionMetadata,
    PartialMember,
    ResolvedOption,
    ResolvedValue,
    Role,
    User,
    UserId,
};
use serenity::small_fixed_array::FixedArray;

pub mod cache;
pub use cache::{EmojiCache, EmojiResult};

pub mod state;
pub use state::RuntimeState;

pub mod cdn;
pub use cdn::{is_discord_cdn, refresh_attachment_url};

pub mod cron;
pub use cron::{
    ActionFn,
    CronCtx,
    CronJob,
    CronResult,
    JobRunner,
    PendingJob,
    Scheduled,
    WorkerActionFn,
    WorkerJob,
    WorkerJobResult,
    earliest_pending,
    prune_exhausted,
};

pub mod post;
pub use post::Post;

pub mod delivery;
pub use delivery::{
    DM_TASK,
    Delivered,
    DmPayload,
    Edited,
    POST_TASK,
    PostPayload,
    WebhookPool,
    deliver_post,
    queue_dm,
    queue_post,
};

pub mod dispatch_map;
pub use dispatch_map::{DispatchMap, OverlapError};

pub mod mod_log;

pub mod modals;
pub use modals::{parse_modal_components, parse_text_components};

pub mod retry;
pub use retry::{
    RetryBudget,
    is_transient,
    reqwest_is_transient,
    retry,
    retry_transient,
    status_is_transient,
};

pub mod announce;
pub mod answer;
pub mod feed;

pub mod templates;

pub mod error;
pub use error::{
    CoreError,
    DeliveryError,
    HandlerError,
    ModuleError,
    Respond,
    WebhookFailure,
};

pub mod html;

pub mod limits;

pub mod text;
pub use text::{display_name, escape_markdown, mentions};
pub mod builders;
pub mod paginate;
pub use builders::{button, button_row, guild_command};
pub mod respond;
pub use respond::{edit_if_present, reply, reply_component, update};

pub mod format_num;
pub use format_num::FormatNum;

pub mod cooldown;
pub use cooldown::{Cooldown, CooldownScope, CooldownSubject, Cooldowns};

pub mod fragment;
pub use fragment::{CommandFragment, GroupDef, Umbrella};

pub mod guard;
pub use guard::Guard;

pub mod names;
pub use names::display_safe;

pub mod scope;
pub use scope::{CommandMetadata, CommandScope, IdMatch};

pub mod tier;
pub use tier::{feature_tier, guild_owner, invalidate_guild_owner, server_tier};
pub use zayden_app::entitlement::Feature;

pub mod staff;
pub use staff::{
    ELEVATED_PERMISSIONS,
    StaffLevel,
    can_manage_roles,
    is_grantable,
    is_safe_role,
    is_staff,
    role_below_member,
    staff_level,
};

pub mod roles;
pub use roles::{
    Give,
    Granted,
    RoleError,
    RoleFacts,
    RoleRefusal,
    check_assignable,
    grant_now,
    strip_now,
};

pub mod snowflake;
pub use snowflake::{as_i64, as_u64};

pub mod timestamp;
pub use timestamp::{after_now, jiff_to_serenity, serenity_to_jiff};

pub mod timezone;
pub use timezone::{UserTimezone, locale_to_timezone};

pub mod capability;
pub use capability::{Capabilities, CapabilityBuilder, Gate, Scope};

pub mod ctx;
pub use ctx::{
    AutocompleteCtx,
    ComponentCtx,
    EventCtx,
    InvocationCtx,
    ModalCtx,
    ModuleCtx,
    StartCtx,
    TaskCtx,
    WorkerModuleCtx,
};

pub mod identity;
pub use identity::Identity;

pub mod module;
pub use module::{
    EventKind,
    Module,
    ModuleAutocomplete,
    ModuleCommand,
    ModuleComponent,
    ModuleModal,
    Screen,
    WorkerModule,
    require,
};

pub mod registry;
pub use registry::{RegistryBuilder, RegistryParts};

pub trait FromOption<'a>: Sized {
    fn from_option(value: ResolvedValue<'a>) -> Option<Self>;
}

impl<'a> FromOption<'a> for &'a str {
    fn from_option(value: ResolvedValue<'a>) -> Option<Self> {
        if let ResolvedValue::String(s) = value { Some(s) } else { None }
    }
}

impl<'a> FromOption<'a> for i64 {
    fn from_option(value: ResolvedValue<'a>) -> Option<Self> {
        if let ResolvedValue::Integer(i) = value { Some(i) } else { None }
    }
}

impl<'a> FromOption<'a> for f64 {
    fn from_option(value: ResolvedValue<'a>) -> Option<Self> {
        if let ResolvedValue::Number(n) = value { Some(n) } else { None }
    }
}

impl<'a> FromOption<'a> for bool {
    fn from_option(value: ResolvedValue<'a>) -> Option<Self> {
        if let ResolvedValue::Boolean(b) = value { Some(b) } else { None }
    }
}

impl<'a> FromOption<'a> for &'a Role {
    fn from_option(value: ResolvedValue<'a>) -> Option<Self> {
        if let ResolvedValue::Role(r) = value { Some(r) } else { None }
    }
}

impl<'a> FromOption<'a> for &'a User {
    fn from_option(value: ResolvedValue<'a>) -> Option<Self> {
        if let ResolvedValue::User(u, _) = value { Some(u) } else { None }
    }
}

impl<'a> FromOption<'a> for (&'a User, Option<&'a PartialMember>) {
    fn from_option(value: ResolvedValue<'a>) -> Option<Self> {
        if let ResolvedValue::User(u, m) = value { Some((u, m)) } else { None }
    }
}

impl<'a> FromOption<'a> for &'a GenericInteractionChannel {
    fn from_option(value: ResolvedValue<'a>) -> Option<Self> {
        if let ResolvedValue::Channel(c) = value { Some(c) } else { None }
    }
}

pub type SubCommandOptions<'a> = FixedArray<ResolvedOption<'a>>;
impl<'a> FromOption<'a> for SubCommandOptions<'a> {
    fn from_option(value: ResolvedValue<'a>) -> Option<Self> {
        if let ResolvedValue::SubCommand(o) = value { Some(o) } else { None }
    }
}

pub fn optional_option<'a, T: FromOption<'a>, S: BuildHasher>(
    options: &mut HashMap<&str, ResolvedValue<'a>, S>,
    name: &str,
) -> Option<T> {
    options.remove(name).and_then(T::from_option)
}

pub fn required_option<'a, T: FromOption<'a>, S: BuildHasher>(
    options: &mut HashMap<&str, ResolvedValue<'a>, S>,
    name: &str,
) -> Result<T, HandlerError> {
    optional_option(options, name).ok_or_else(|| {
        HandlerError::from_respond(CoreError::InvalidOption(name.to_string()))
    })
}

pub fn sole_option<'a, T: FromOption<'a>>(
    options: &mut Vec<ResolvedOption<'a>>,
) -> Result<T, HandlerError> {
    options.pop().and_then(|opt| T::from_option(opt.value)).ok_or_else(|| {
        HandlerError::from_respond(CoreError::InvalidOption(format!(
            "empty options: {options:?}"
        )))
    })
}

pub fn parse_options<'a>(
    options: impl IntoIterator<Item = ResolvedOption<'a>>,
) -> HashMap<&'a str, ResolvedValue<'a>> {
    options.into_iter().map(|option| (option.name, option.value)).collect()
}

type SubCommand<'a> = (&'a str, SubCommandOptions<'a>);
pub fn parse_subcommand<'a>(
    options: impl IntoIterator<Item = ResolvedOption<'a>>,
) -> Result<SubCommand<'a>, HandlerError> {
    for option in options {
        if let ResolvedValue::SubCommand(sub_opts)
        | ResolvedValue::SubCommandGroup(sub_opts) = option.value
        {
            return Ok((option.name, sub_opts));
        }
    }
    Err(HandlerError::from_respond(CoreError::InvalidOption(
        "subcommand".to_string(),
    )))
}

pub fn parse_options_ref<'a>(
    options: impl IntoIterator<Item = &'a ResolvedOption<'a>>,
) -> HashMap<&'a str, &'a ResolvedValue<'a>> {
    options.into_iter().map(|option| (option.name, &option.value)).collect()
}

pub fn message_metadata(
    msg: &Message,
) -> Result<&MessageCommandInteractionMetadata, HandlerError> {
    if let Some(MessageInteractionMetadata::Command(metadata)) =
        msg.interaction_metadata.as_deref()
    {
        Ok(metadata)
    } else {
        Err(HandlerError::from_respond(CoreError::invalid_option(
            "component not from a slash command",
        )))
    }
}

#[must_use]
pub fn invoker(msg: &Message) -> Option<UserId> {
    message_metadata(msg).ok().map(|metadata| metadata.user.id)
}

/// The options of a command for the log. Text only shows its length, since it can be
/// a password.
#[must_use]
pub fn get_option_str(options: &[ResolvedOption<'_>]) -> String {
    let mut s = String::new();

    for option in options {
        s.push(' ');
        s.push_str(option.name);

        if !matches!(
            option.value,
            ResolvedValue::SubCommandGroup(_) | ResolvedValue::SubCommand(_)
        ) {
            s.push_str(": ");
        }

        match &option.value {
            ResolvedValue::SubCommandGroup(sub_options)
            | ResolvedValue::SubCommand(sub_options) => {
                s.push_str(&get_option_str(sub_options));
            },
            ResolvedValue::User(user, _) => {
                let _ = write!(s, "User({{id: {}, name: {}}})", user.id, user.name);
            },
            ResolvedValue::String(text)
            | ResolvedValue::Autocomplete { value: text, .. } => {
                let _ = write!(s, "Text({} characters)", text.chars().count());
            },
            ResolvedValue::Boolean(_)
            | ResolvedValue::Integer(_)
            | ResolvedValue::Number(_)
            | ResolvedValue::Attachment(_)
            | ResolvedValue::Channel(_)
            | ResolvedValue::Role(_)
            | ResolvedValue::Unresolved(_) => {
                let _ = write!(s, "{:?}", option.value);
            },
        }
    }

    s
}
