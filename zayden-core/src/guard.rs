use serenity::all::{Permissions, UserId};

use crate::staff::{StaffLevel, is_staff};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    Anyone,
    Invoker,
    Staff(StaffLevel),
    /// The runtime checks nothing: `run` has to, from data only the module has.
    InHandler,
}

impl Guard {
    /// What to tell someone the guard turns away.
    #[must_use]
    pub fn refusal(
        self,
        user: UserId,
        permissions: Option<Permissions>,
        invoker: Option<UserId>,
    ) -> Option<String> {
        match self {
            Self::Anyone | Self::InHandler => None,
            Self::Invoker => (invoker != Some(user))
                .then(|| "Only whoever ran the command can use this.".to_owned()),
            Self::Staff(level) => (!is_staff(permissions, level)).then(|| {
                format!("You need the {} permission to use this.", level.label())
            }),
        }
    }
}
