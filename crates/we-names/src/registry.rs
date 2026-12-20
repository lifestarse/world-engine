//! `NameRegistry` world component (s05 4 \[NEW\], replaces Python `api.Names`): only deviations from derived
//! names are stored, plus the language splits made by history. Reading never mutates.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use we_core::canon::CanonError;
use we_core::event::{Event, EventPayload, Scope};
use we_core::id::{ActorId, PolityId};
use we_core::time::Instant;

use crate::error::NameError;
use crate::key::{LanguageId, NameKey, Sex};
use crate::language::LanguageTree;
use crate::record::NameRecord;
use crate::rule::FeatureRule;
use crate::service::{NameRequest, NameService};

/// Why a name changed.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenameCause {
    AgentGiven { by: ActorId },
    PolityDecree { polity: PolityId },
    Marriage,
    Adoption,
    Conquest,
    Founding,
}

/// A name an entity had before (fixes B8: history is kept).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviousName {
    pub display: String,
    /// When it stopped being the name.
    pub until: Instant,
    /// What had given it (None for the derived name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<RenameCause>,
}

/// One override.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameOverride {
    pub record: NameRecord,
    pub since: Instant,
    pub cause: RenameCause,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous: Vec<PreviousName>,
}

/// Event: a name was given (founding, an agent naming something with a generated or chosen record).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameAssigned {
    pub key: NameKey,
    pub display: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<LanguageId>,
    pub cause: RenameCause,
    pub at: Instant,
}
impl EventPayload for NameAssigned {
    const KIND: &'static str = "names.assigned";
}

/// Event: a name changed to outside text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameRenamed {
    pub key: NameKey,
    pub old: String,
    pub new: String,
    pub cause: RenameCause,
    pub at: Instant,
}
impl EventPayload for NameRenamed {
    const KIND: &'static str = "names.renamed";
}

/// \[NEW\] Event: an override was dropped; the derived name applies again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameReverted {
    pub key: NameKey,
    pub old: String,
    pub new: String,
    pub at: Instant,
}
impl EventPayload for NameReverted {
    const KIND: &'static str = "names.reverted";
}

/// \[NEW\] Event: history split a daughter language off a parent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageSplit {
    pub parent: LanguageId,
    pub child: LanguageId,
    pub centuries: u16,
    pub at: Instant,
    /// \[NEW\] Data-given feature rules of the split (s05 8.2), in notation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<FeatureRule>,
}
impl EventPayload for LanguageSplit {
    const KIND: &'static str = "names.language_split";
}

/// Events of the registry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NameEvent {
    Assigned(NameAssigned),
    Renamed(NameRenamed),
    Reverted(NameReverted),
    LanguageSplit(LanguageSplit),
}

impl NameEvent {
    pub fn at(&self) -> Instant {
        match self {
            NameEvent::Assigned(e) => e.at,
            NameEvent::Renamed(e) => e.at,
            NameEvent::Reverted(e) => e.at,
            NameEvent::LanguageSplit(e) => e.at,
        }
    }
    /// The event envelope for the record.
    pub fn to_event(&self, scope: Scope) -> Result<Event, CanonError> {
        match self {
            NameEvent::Assigned(e) => Event::new(e.at, scope, e),
            NameEvent::Renamed(e) => Event::new(e.at, scope, e),
            NameEvent::Reverted(e) => Event::new(e.at, scope, e),
            NameEvent::LanguageSplit(e) => Event::new(e.at, scope, e),
        }
    }
}

/// The world's name overrides and language splits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameRegistry {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    overrides: BTreeMap<NameKey, NameOverride>,
    #[serde(default, skip_serializing_if = "LanguageTree::is_empty")]
    languages: LanguageTree,
}

impl NameRegistry {
    pub fn new() -> NameRegistry {
        NameRegistry::default()
    }
    pub fn languages(&self) -> &LanguageTree {
        &self.languages
    }
    pub fn override_of(&self, key: &NameKey) -> Option<&NameOverride> {
        self.overrides.get(&key.normalized())
    }
    pub fn overrides(&self) -> impl Iterator<Item = (&NameKey, &NameOverride)> {
        self.overrides.iter()
    }
    pub fn len(&self) -> usize {
        self.overrides.len()
    }
    pub fn is_empty(&self) -> bool {
        self.overrides.is_empty() && self.languages.is_empty()
    }
    /// Earlier names of an entity, oldest first.
    pub fn history(&self, key: &NameKey) -> &[PreviousName] {
        self.overrides
            .get(&key.normalized())
            .map(|o| o.previous.as_slice())
            .unwrap_or(&[])
    }

    /// The current name: the override, else the derived name.
    pub fn name_of(
        &self,
        svc: &NameService,
        req: &NameRequest,
    ) -> Result<Arc<NameRecord>, NameError> {
        match self.overrides.get(&req.key.normalized()) {
            Some(o) => Ok(Arc::new(o.record.clone())),
            None => svc.make_in(&self.languages, req),
        }
    }

    /// Current display form.
    pub fn display_of(&self, svc: &NameService, req: &NameRequest) -> Result<String, NameError> {
        Ok(self.name_of(svc, req)?.draft.display.clone())
    }

    fn push_previous(&mut self, key: &NameKey, old: String, at: Instant) -> Vec<PreviousName> {
        match self.overrides.get(key) {
            Some(o) => {
                let mut p = o.previous.clone();
                p.push(PreviousName {
                    display: old,
                    until: at,
                    cause: Some(o.cause),
                });
                p
            }
            None => vec![PreviousName {
                display: old,
                until: at,
                cause: None,
            }],
        }
    }

    /// Give an entity a name record (founding, agent naming with a generated word).
    pub fn assign(
        &mut self,
        svc: &NameService,
        current: &NameRequest,
        mut record: NameRecord,
        cause: RenameCause,
        at: Instant,
    ) -> Result<NameEvent, NameError> {
        let current = &NameRequest {
            key: current.key.normalized(),
            ..current.clone()
        };
        let old = self.display_of(svc, current).ok();
        // The whole record moves to this entity: part records too (s05 3.7 "<key>#<i>").
        record.rekey(current.key.clone());
        let previous = match old {
            Some(o) if o != record.draft.display => self.push_previous(&current.key, o, at),
            _ => self
                .overrides
                .get(&current.key)
                .map(|o| o.previous.clone())
                .unwrap_or_default(),
        };
        let ev = NameAssigned {
            key: current.key.clone(),
            display: record.draft.display.clone(),
            lang: record.lang,
            cause,
            at,
        };
        self.overrides.insert(
            current.key.clone(),
            NameOverride {
                record,
                since: at,
                cause,
                previous,
            },
        );
        Ok(NameEvent::Assigned(ev))
    }

    /// Rename to outside text (agent-given, decree, marriage ...). The record is a guess (lang None).
    pub fn rename(
        &mut self,
        svc: &NameService,
        current: &NameRequest,
        text: &str,
        sex: Option<Sex>,
        cause: RenameCause,
        at: Instant,
    ) -> Result<NameEvent, NameError> {
        let current = &NameRequest {
            key: current.key.normalized(),
            ..current.clone()
        };
        let old = self.display_of(svc, current)?;
        let rec = svc.guess(
            text,
            sex.or(current.sex),
            current.kind,
            Some(current.key.clone()),
        )?;
        let new = rec.draft.display.clone();
        let previous = self.push_previous(&current.key, old.clone(), at);
        self.overrides.insert(
            current.key.clone(),
            NameOverride {
                record: rec,
                since: at,
                cause,
                previous,
            },
        );
        Ok(NameEvent::Renamed(NameRenamed {
            key: current.key.clone(),
            old,
            new,
            cause,
            at,
        }))
    }

    /// Drop the override of an entity.
    pub fn revert(
        &mut self,
        svc: &NameService,
        current: &NameRequest,
        at: Instant,
    ) -> Result<NameEvent, NameError> {
        let current = &NameRequest {
            key: current.key.normalized(),
            ..current.clone()
        };
        let o = self
            .overrides
            .remove(&current.key)
            .ok_or_else(|| NameError::NoOverride(current.key.canonical()))?;
        let new = match svc.make_in(&self.languages, current) {
            Ok(r) => r.draft.display.clone(),
            Err(e) => {
                self.overrides.insert(current.key.clone(), o);
                return Err(e);
            }
        };
        Ok(NameEvent::Reverted(NameReverted {
            key: current.key.clone(),
            old: o.record.draft.display,
            new,
            at,
        }))
    }

    /// Split a daughter language off `parent` (s05 8.3).
    pub fn split_language(
        &mut self,
        parent: LanguageId,
        at: Instant,
        centuries: u16,
    ) -> Result<(LanguageId, NameEvent), NameError> {
        self.split_language_with(parent, at, centuries, Vec::new())
    }

    /// \[NEW\] Split with extra feature rules given by data or history (for example a polity that
    /// standardises a sound change); see `LanguageTree::split_with`.
    pub fn split_language_with(
        &mut self,
        parent: LanguageId,
        at: Instant,
        centuries: u16,
        rules: Vec<FeatureRule>,
    ) -> Result<(LanguageId, NameEvent), NameError> {
        let child = self
            .languages
            .split_with(parent, at, centuries, rules.clone())?;
        Ok((
            child,
            NameEvent::LanguageSplit(LanguageSplit {
                parent,
                child,
                centuries,
                at,
                rules,
            }),
        ))
    }
}
