use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use crate::dispatch_map::{DispatchMap, OverlapError};
use crate::fragment::{CommandFragment, fragment_path, nests_legally};
use crate::module::{
    ModuleAutocomplete,
    ModuleCommand,
    ModuleComponent,
    ModuleModal,
};

pub struct RegistryBuilder {
    commands: HashMap<Cow<'static, str>, Arc<dyn ModuleCommand>>,
    components: DispatchMap<dyn ModuleComponent>,
    modals: DispatchMap<dyn ModuleModal>,
    autocompletes: HashMap<Cow<'static, str>, Arc<dyn ModuleAutocomplete>>,
    fragments: Vec<(String, Arc<dyn CommandFragment>)>,
}

pub struct RegistryParts {
    pub commands: HashMap<Cow<'static, str>, Arc<dyn ModuleCommand>>,
    pub components: DispatchMap<dyn ModuleComponent>,
    pub modals: DispatchMap<dyn ModuleModal>,
    pub autocompletes: HashMap<Cow<'static, str>, Arc<dyn ModuleAutocomplete>>,
    pub fragments: Vec<Arc<dyn CommandFragment>>,
}

impl Default for RegistryBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl RegistryBuilder {
    #[must_use]
    pub fn new() -> Self {
        Self {
            commands: HashMap::new(),
            components: DispatchMap::new(),
            modals: DispatchMap::new(),
            autocompletes: HashMap::new(),
            fragments: Vec::new(),
        }
    }

    pub fn add_command(&mut self, cmd: impl ModuleCommand + 'static) -> &mut Self {
        let name = cmd.name();
        self.commands.insert(name, Arc::new(cmd));
        self
    }

    pub fn add_component(
        &mut self,
        comp: impl ModuleComponent + 'static,
    ) -> Result<&mut Self, OverlapError> {
        let id_match = comp.id_match();
        self.components.insert(id_match, Arc::new(comp))?;
        Ok(self)
    }

    pub fn add_modal(
        &mut self,
        modal: impl ModuleModal + 'static,
    ) -> Result<&mut Self, OverlapError> {
        let id_match = modal.id_match();
        self.modals.insert(id_match, Arc::new(modal))?;
        Ok(self)
    }

    pub fn add_autocomplete(
        &mut self,
        auto: impl ModuleAutocomplete + 'static,
    ) -> &mut Self {
        let cmd = auto.command();
        self.autocompletes.insert(cmd, Arc::new(auto));
        self
    }

    pub fn add_fragment(
        &mut self,
        fragment: impl CommandFragment + 'static,
    ) -> Result<&mut Self, OverlapError> {
        let path = fragment_path(&fragment);
        let umbrella = fragment.umbrella();
        let group = group_path(&fragment);

        if let Some(name) = fragment.group()
            && !umbrella.groups.iter().any(|def| def.name == name)
        {
            return Err(conflict(
                path,
                format!(
                    "umbrella {}, which declares no group {name}",
                    umbrella.name
                ),
            ));
        }

        if !nests_legally(&fragment) {
            return Err(conflict(
                path,
                "Discord's nesting rules for subcommands".to_owned(),
            ));
        }

        for (existing, other) in &self.fragments {
            let other_umbrella = other.umbrella();
            if other_umbrella.name != umbrella.name {
                continue;
            }
            if other_umbrella != umbrella {
                return Err(conflict(
                    path,
                    format!(
                        "{existing}, which defines umbrella {} differently",
                        umbrella.name
                    ),
                ));
            }
            if *existing == path
                || group.as_ref() == Some(existing)
                || group_path(&**other).as_ref() == Some(&path)
            {
                return Err(conflict(path, existing.clone()));
            }
        }

        self.fragments.push((path, Arc::new(fragment)));
        Ok(self)
    }

    /// Rejects an umbrella named like a command; call it after all registration.
    pub fn check(&self) -> Result<(), OverlapError> {
        for (path, fragment) in &self.fragments {
            let name = fragment.umbrella().name;
            if self.commands.contains_key(name) {
                return Err(conflict(path.clone(), format!("command {name}")));
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn into_parts(self) -> RegistryParts {
        RegistryParts {
            commands: self.commands,
            components: self.components,
            modals: self.modals,
            autocompletes: self.autocompletes,
            fragments: self
                .fragments
                .into_iter()
                .map(|(_, fragment)| fragment)
                .collect(),
        }
    }
}

fn group_path(fragment: &dyn CommandFragment) -> Option<String> {
    fragment.group().map(|group| format!("{} {group}", fragment.umbrella().name))
}

const fn conflict(incoming: String, existing: String) -> OverlapError {
    OverlapError { incoming: Cow::Owned(incoming), existing: Cow::Owned(existing) }
}
