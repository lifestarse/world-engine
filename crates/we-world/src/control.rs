//! Controller sessions (ARCHITECTURE.md 9.3, 9.4): attach / observe / submit / detach, candidates,
//! scripted controllers, autopilot, and the decision points of the daily mode.
//!
//! A controller never sees a world id: every entity of an observation is a per-session handle.
//! Every decision is logged (`IntentSubmitted`, `Deferred`, `Waited`), and so is an observation that
//! changed the session (`Observed`), so a run with controllers replays from the record without them.
use crate::engine::Engine;
use crate::error::{AttachError, ControlError, EngineError};
use crate::events::WorldEvent;
use crate::scene::Inbox;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::{ActionRequest, TargetRef};
use we_contracts::control::{
    check_intent, normalize_intent, Choice, Controller, Decision, Intent, IntentIssue, MoveId,
    Observation, OutcomeView,
};
use we_contracts::keys::{ControllerId, SpeciesId, VerbKey};
use we_contracts::perception::SpeechText;
use we_contracts::scales::{Feel, RefuseReason, Sex, Volume};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::record::EventStore;
use we_core::time::{Instant, Span};
use we_links::{ActionId, Target};
use we_sim::oracles::RoadTime;
use we_sim::state::ControlKind;

/// Gap code of an exit the menu offers and the road oracle knows no way to: the walk is refused.
pub(crate) const GO_ROAD_GAP: &str = "world.go.road";
/// Subject of `GO_ROAD_GAP`: one for the world, so it is reported once.
pub(crate) const GO_ROAD_ABOUT: &str = "no known road to an offered exit";

/// How a controller is driven (ARCHITECTURE.md 9.3).
pub enum ControlMode {
    /// Decisions arrive through `submit`; the engine stops with `NeedDecision`.
    External,
    /// An in-process controller the engine asks at every decision point.
    Scripted(Box<dyn Controller>),
}

/// The world entity behind a handle.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HKey {
    Actor(ActorId),
    Item(ItemId),
    Place(PlaceId),
}

/// What a menu row does when chosen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuKind {
    /// A world verb of the action catalog (w1 3.9).
    World {
        verb: String,
        target: Option<ActorId>,
    },
    /// A link action of the scene registry (w2 8).
    Link {
        action: ActionId,
        target: Target,
    },
    /// A fight move key.
    Fight {
        key: String,
        target: Option<ActorId>,
    },
    Go {
        to: PlaceId,
    },
    Leave {
        to: PlaceId,
    },
    Wait,
    Continue,
    /// \[NEW\] A free act frame waiting for its scene moment (w3 3.12 step 4 "free act"): it runs
    /// through the family dispatcher when the moment resolves.
    Free {
        frame: we_contracts::control::Frame,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MenuEntry {
    pub id: MoveId,
    pub kind: MenuKind,
}

/// A decision waiting for its scene moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub kind: MenuKind,
    pub say: Option<(SpeechText, Volume, we_contracts::scales::SpeechAct)>,
    /// The addressee of the speech, resolved from the handle the controller named (w3 3.11
    /// `addressed = to == listener`); None = said to whoever hears.
    #[serde(default)]
    pub to: Option<ActorId>,
}

/// One attached controller.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub controller: ControllerId,
    pub person: PersonId,
    /// Driven by an in-process controller (lost on reload: the session falls back to external).
    pub scripted: bool,
    /// The NPC policy drives the person; no decision is awaited.
    pub autopilot: bool,
    /// A one-off `Defer`: autopilot until this instant.
    pub defer_until: Option<Instant>,
    /// Decisions applied so far (`ObsTick.n`).
    pub tick: u64,
    #[serde(with = "we_contracts::validate::pairs")]
    pub handles: BTreeMap<HKey, u32>,
    pub next_handle: u32,
    pub pending: Option<Pending>,
    /// The menu of the current observation; empty once it is answered (`decided`).
    pub menu: Vec<MenuEntry>,
    pub inbox: Inbox,
    /// How much of `inbox` (heard, felt, results) an observation at this decision point has shown.
    #[serde(default, skip_serializing_if = "nothing_shown")]
    pub shown: [usize; 3],
    pub died: bool,
    /// People introduced by name in scenes.
    pub known: Vec<PersonId>,
}

fn nothing_shown(shown: &[usize; 3]) -> bool {
    *shown == [0; 3]
}

impl Session {
    /// The controller has decided: what he was shown at this decision point is not shown again. What he was
    /// not shown yet (words that came after his look, the result of an act before a deferral by `advance`)
    /// stays for his next look.
    pub(crate) fn decided(&mut self) {
        self.menu.clear();
        self.inbox.met.clear();
        let [heard, felt, results] = std::mem::take(&mut self.shown);
        self.inbox.heard.drain(..heard);
        self.inbox.felt.drain(..felt);
        self.inbox.results.drain(..results);
    }

    /// What a moment brought him takes the place of what the moment before it did.
    pub(crate) fn deliver(&mut self, inbox: Inbox) {
        self.inbox = inbox;
        self.shown = [0; 3];
    }

    /// The handle of an entity, assigned on first perception and stable for the session.
    pub fn handle(&mut self, k: HKey) -> u32 {
        if let Some(h) = self.handles.get(&k) {
            return *h;
        }
        self.next_handle += 1;
        self.handles.insert(k, self.next_handle);
        self.next_handle
    }
    pub fn resolve(&self, h: u32) -> Option<HKey> {
        self.handles.iter().find(|(_, v)| **v == h).map(|(k, _)| *k)
    }
}

/// Filter of embodiment candidates (ARCHITECTURE.md 9.3 `candidates`).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct BodyFilter {
    pub site: Option<SiteId>,
    pub min_age: Option<f64>,
    pub max_age: Option<f64>,
    pub sex: Option<Sex>,
    pub species: Option<SpeciesId>,
    /// 0 = no limit.
    pub limit: usize,
}

/// A person a controller can take.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Embodiable {
    pub person: PersonId,
    pub name: Option<String>,
    pub age_years: f64,
    pub sex: Option<Sex>,
    pub species: Option<SpeciesId>,
    pub site: SiteId,
    pub occupation: Option<String>,
    /// Life stage (`child`, `teen`, `adult`, `elder`) on the timing of the person model that gave
    /// the age, see [`life_stage`].
    #[serde(default)]
    pub life_stage: String,
}

/// Names of the four life stages, by `we_cosmos::life::biology::Timing::stage_index`.
pub const LIFE_STAGES: [&str; 4] = ["child", "teen", "adult", "elder"];

/// Life stage of a person at `age_y` standard years, on the timing of the template human
/// (12 / 18 / 55 years) whatever the person's species: every person of a running world gets its
/// age, life span, household and fertile years from the human person model (the gap
/// `world.genesis.species_body`). Read on the timing of a long-lived species, a working parent of
/// 40 would be a child. The species' own timing belongs here once the person model follows the
/// species too (requests/we-sim.md item 41).
pub fn life_stage(age_y: f64) -> &'static str {
    let timing = we_cosmos::life::biology::Timing::of(&we_cosmos::life::species::HUMAN);
    LIFE_STAGES[timing.stage_index(age_y).min(3)]
}

/// Bound of the passes of one `settle`: a world that never comes to rest at an instant must not
/// hang the engine.
const SETTLE_PASSES: u32 = 4096;

impl<S: EventStore> Engine<S> {
    /// Living, embodied, uncontrolled persons matching the filter, in id order.
    pub fn candidates(&self, f: &BodyFilter) -> Vec<Embodiable> {
        let now = self.st.now;
        let mut out = Vec::new();
        for (pid, p) in self.st.people.iter() {
            if !p.core.alive || p.body.is_none() || p.control != ControlKind::Npc {
                continue;
            }
            let age = now.since(p.core.born).as_minutes_floor() as f64
                / we_core::time::MINUTES_PER_YEAR as f64;
            if f.site.is_some_and(|s| s != p.core.site)
                || f.min_age.is_some_and(|a| age < a)
                || f.max_age.is_some_and(|a| age > a)
            {
                continue;
            }
            if f.sex.is_some() && f.sex != p.core.sex
                || f.species.is_some() && f.species != p.core.species
            {
                continue;
            }
            out.push(Embodiable {
                person: pid,
                name: p.core.name.clone(),
                age_years: age,
                sex: p.core.sex,
                species: p.core.species,
                site: p.core.site,
                occupation: p.core.occupation.clone(),
                life_stage: life_stage(age).to_string(),
            });
            if f.limit > 0 && out.len() >= f.limit {
                break;
            }
        }
        out
    }

    /// Gives the body of `who` to a controller. Any living embodied person can be taken (owner
    /// decision: no protagonist); the person's site joins the focus.
    pub fn attach(
        &mut self,
        who: PersonId,
        mode: ControlMode,
    ) -> Result<ControllerId, AttachError> {
        self.refuse_if_degraded().map_err(AttachError::Commit)?;
        let p = self
            .st
            .people
            .get(who)
            .ok_or(AttachError::UnknownPerson(who))?;
        if !p.core.alive {
            return Err(AttachError::Dead(who));
        }
        if p.body.is_none() {
            return Err(AttachError::NoBody(who));
        }
        if let Some(s) = self.sessions.values().find(|s| s.person == who) {
            return Err(AttachError::Taken(who, s.controller));
        }
        self.next_controller += 1;
        let c = ControllerId(self.next_controller);
        let scripted = match mode {
            ControlMode::External => false,
            ControlMode::Scripted(b) => {
                self.scripted.insert(c, b);
                true
            }
        };
        self.sessions.insert(
            c,
            Session {
                controller: c,
                person: who,
                scripted,
                autopilot: false,
                defer_until: None,
                tick: 0,
                handles: BTreeMap::new(),
                next_handle: 0,
                pending: None,
                menu: Vec::new(),
                inbox: Inbox::default(),
                shown: [0; 3],
                died: false,
                known: Vec::new(),
            },
        );
        self.emit(WorldEvent::Attached {
            controller: c,
            person: who,
        });
        // The session brings his site into the focus. The days a dormant site missed are settled then, and he
        // lived them by himself like everybody there: he is the controller's only from here on.
        self.retier();
        let _ = self.st.set_control(who, ControlKind::External(c));
        self.materialise_near_observed();
        self.refresh_places();
        // He may stand at a decision point already, and nothing settles before he looks.
        self.bodies_to_clock();
        Ok(c)
    }

    /// Gives a scripted controller back to a session that lost it on reload.
    pub fn reattach(
        &mut self,
        c: ControllerId,
        controller: Box<dyn Controller>,
    ) -> Result<(), ControlError> {
        self.refuse_if_degraded().map_err(ControlError::Commit)?;
        let s = self
            .sessions
            .get_mut(&c)
            .ok_or(ControlError::NotAttached(c))?;
        s.scripted = true;
        self.scripted.insert(c, controller);
        Ok(())
    }

    /// Ends a session: the NPC policy takes the person back.
    pub fn detach(&mut self, c: ControllerId) -> Result<(), ControlError> {
        self.refuse_if_degraded().map_err(ControlError::Commit)?;
        let s = self
            .sessions
            .remove(&c)
            .ok_or(ControlError::NotAttached(c))?;
        self.scripted.remove(&c);
        self.reported_dead.remove(&c);
        let _ = self.st.set_control(s.person, ControlKind::Npc);
        self.emit(WorldEvent::Detached {
            controller: c,
            person: s.person,
            died: s.died,
        });
        self.reassign_lod();
        Ok(())
    }

    /// The person of a controller.
    pub fn person_of(&self, c: ControllerId) -> Option<PersonId> {
        self.sessions.get(&c).map(|s| s.person)
    }

    /// Does this session stand at a decision point?
    pub(crate) fn needs_decision(&self, s: &Session) -> bool {
        if s.autopilot || s.died || s.pending.is_some() {
            return false;
        }
        let Some(p) = self.st.people.get(s.person) else {
            return false;
        };
        if !p.core.alive {
            return false;
        }
        match p.scene_held {
            Some(id) => self.scenes.get(&id).is_some_and(|run| {
                run.ready
                    && run.next_time() <= self.st.now
                    && run
                        .scene
                        .actors
                        .get(&ActorId::Person(s.person))
                        .is_some_and(|a| a.able())
            }),
            None => p.plan.busy_until <= self.st.now.minute().0,
        }
    }

    /// External controllers the engine waits for (ARCHITECTURE.md 9.3 `waiting`).
    pub fn waiting(&self) -> Vec<ControllerId> {
        self.sessions
            .values()
            .filter(|s| {
                !(s.scripted && self.scripted.contains_key(&s.controller)) && self.needs_decision(s)
            })
            .map(|s| s.controller)
            .collect()
    }

    pub(crate) fn any_waiting_or_scripted(&self) -> bool {
        self.sessions.values().any(|s| !s.autopilot && !s.died)
    }

    /// A controlled person died and it was not reported yet.
    pub(crate) fn next_dead(&mut self) -> Option<ControllerId> {
        let dead = self
            .sessions
            .values()
            .find(|s| {
                !self.reported_dead.contains(&s.controller)
                    && !self.st.people.get(s.person).is_some_and(|p| p.core.alive)
            })
            .map(|s| s.controller)?;
        self.reported_dead.insert(dead);
        if let Some(s) = self.sessions.get_mut(&dead) {
            s.died = true;
            s.pending = None;
        }
        Some(dead)
    }

    /// Runs everything that can run without the clock: due scene moments, expired deferrals and
    /// scripted controllers at their decision points. True when anything ran.
    pub(crate) fn settle(&mut self) -> Result<bool, EngineError> {
        let mut any = self.settle_world()?;
        for _ in 0..SETTLE_PASSES {
            if !self.drive_scripted()? {
                break;
            }
            any = true;
        }
        Ok(any)
    }

    /// Outside scenes a body stands at its last daily step. Before a controller is asked in the daily
    /// mode, his body and those of the people at his place are brought to the clock, so that what he
    /// feels, sees and may do is of this minute. An observation itself never steps a body. An off-screen
    /// night a driven person still lies in is broken off here, also when his body already stands at the
    /// clock. Who sleeps from exhaustion or by his own choice is busy until that sleep ends, and is not
    /// asked before (DECISIONS.md 35). True when anybody was changed: a body moved or woke, or a sleeper
    /// became busy.
    pub(crate) fn bodies_to_clock(&mut self) -> bool {
        let now = self.st.now;
        let mut behind: BTreeSet<PersonId> = BTreeSet::new();
        for s in self.sessions.values() {
            let free = self
                .st
                .people
                .get(s.person)
                .is_some_and(|p| p.scene_held.is_none());
            if !free || !self.needs_decision(s) {
                continue;
            }
            behind.insert(s.person);
            if let Some(here) = self.st.whereabouts.place_of(ActorId::Person(s.person)) {
                let there = self.st.whereabouts.who_at(here);
                behind.extend(there.into_iter().filter_map(|a| a.person()));
            }
        }
        let mut moved = false;
        for pid in behind {
            let stand = |st: &we_sim::WorldState| {
                st.people
                    .get(pid)
                    .filter(|p| p.scene_held.is_none())
                    .map(|p| {
                        let asleep = p.body.as_ref().is_some_and(|b| b.asleep());
                        (p.cursor, p.plan.busy_until, asleep)
                    })
            };
            let Some(before) = stand(&self.st) else {
                continue;
            };
            let evs = we_sim::daily::bring_to_decision(&mut self.st, &self.or, pid, now);
            self.log_sim(evs);
            // A body that cannot be stepped (dead, without a site) stays where it was.
            moved |= stand(&self.st).is_some_and(|after| after != before);
        }
        moved
    }

    /// The part of `settle` that asks nobody: due scene moments, expired deferrals and the bodies of
    /// those who are asked next.
    fn settle_world(&mut self) -> Result<bool, EngineError> {
        let mut any = false;
        for _ in 0..SETTLE_PASSES {
            let mut progress = self.run_scenes()?;
            progress |= self.restore_deferred();
            progress |= self.bodies_to_clock();
            if !progress {
                break;
            }
            any = true;
        }
        Ok(any)
    }

    fn restore_deferred(&mut self) -> bool {
        let now = self.st.now;
        let due: Vec<(ControllerId, PersonId)> = self
            .sessions
            .values()
            .filter(|s| s.defer_until.is_some_and(|t| t <= now))
            .map(|s| (s.controller, s.person))
            .collect();
        for (c, pid) in &due {
            if let Some(s) = self.sessions.get_mut(c) {
                s.defer_until = None;
                s.autopilot = false;
            }
            let _ = self.st.set_control(*pid, ControlKind::External(*c));
        }
        !due.is_empty()
    }
}

#[cfg(test)]
mod walk_tests;

#[cfg(test)]
mod tests;

mod drive_scripted;

mod apply_intent;
