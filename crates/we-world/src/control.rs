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
            let free = self.st.people.get(s.person).is_some_and(|p| p.scene_held.is_none());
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
                st.people.get(pid).filter(|p| p.scene_held.is_none()).map(|p| {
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

    /// Asks each scripted controller at a decision point once, in id order. The world settles
    /// after every decision, before the next controller looks: replay settles after each logged
    /// decision too, so both see the same world.
    fn drive_scripted(&mut self) -> Result<bool, EngineError> {
        if self.replaying {
            return Ok(false);
        }
        let due: Vec<ControllerId> = self
            .sessions
            .values()
            .filter(|s| {
                s.scripted && self.scripted.contains_key(&s.controller) && self.needs_decision(s)
            })
            .map(|s| s.controller)
            .collect();
        let mut progress = false;
        for c in due {
            // The decision of an earlier controller may have changed this one's situation.
            if !self.sessions.get(&c).is_some_and(|s| self.needs_decision(s)) {
                continue;
            }
            let Ok((obs, changed)) = self.observe_session(c, true) else {
                continue;
            };
            let Some(mut ctl) = self.scripted.remove(&c) else {
                continue;
            };
            let decision = ctl.decide(&obs);
            self.scripted.insert(c, ctl);
            // The `IntentSubmitted` row replays the observation by itself, but not that it was shown to
            // the controller; the others replay neither.
            let shown = self.sessions.get(&c).is_some_and(|s| !nothing_shown(&s.shown));
            if changed && (shown || !matches!(decision, Decision::Act(_))) {
                self.emit(WorldEvent::Observed { controller: c });
            }
            match decision {
                Decision::Act(intent) => {
                    let _ = self.submit_with(c, intent, &obs);
                }
                Decision::Defer => self.defer_inner(c),
                Decision::Wait(span) => self.wait_inner(c, span),
            }
            self.settle_world()?;
            progress = true;
        }
        Ok(progress)
    }

    /// The observation of a controller at the current instant (ARCHITECTURE.md 9.4). Outside a
    /// decision point the observation is built on a copy of the session, so that looking never
    /// changes the world's fingerprint; at a decision point a change of the session (new handles,
    /// a new menu) is logged as `Observed`.
    pub fn observe(&mut self, c: ControllerId) -> Result<Observation, ControlError> {
        let (obs, changed) = self.observe_session(c, true)?;
        if changed {
            self.emit(WorldEvent::Observed { controller: c });
        }
        Ok(obs)
    }

    /// Builds the observation; at a decision point the session keeps its handles and menu. The
    /// flag says whether that changed the session: the caller logs it. `shown`: the controller gets to
    /// see it; the observation his answer is checked against is not shown to him.
    pub(crate) fn observe_session(
        &mut self,
        c: ControllerId,
        shown: bool,
    ) -> Result<(Observation, bool), ControlError> {
        let mut s = self
            .sessions
            .get(&c)
            .cloned()
            .ok_or(ControlError::NotAttached(c))?;
        if s.died || !self.st.people.get(s.person).is_some_and(|p| p.core.alive) {
            return Err(ControlError::Died(c));
        }
        let at_point = self.needs_decision(&s);
        let obs = self.build_observation(&mut s)?;
        if shown {
            s.shown = [s.inbox.heard.len(), s.inbox.felt.len(), s.inbox.results.len()];
        }
        let changed = at_point && self.sessions.get(&c) != Some(&s);
        if changed {
            self.sessions.insert(c, s);
        }
        Ok((obs, changed))
    }

    /// Submits the decision of an external controller. Returns what the normalizer changed
    /// (w3 3.9); an intent outside a decision point is `Stale` and not applied. Refused while
    /// the engine is degraded; when the journal commit after the intent fails the intent is
    /// applied in memory but not durable: `ControlError::Commit`, and the engine is degraded.
    pub fn submit(
        &mut self,
        c: ControllerId,
        intent: Intent,
    ) -> Result<Vec<IntentIssue>, ControlError> {
        self.refuse_if_degraded().map_err(ControlError::Commit)?;
        let s = self.sessions.get(&c).ok_or(ControlError::NotAttached(c))?;
        if s.died {
            return Err(ControlError::Died(c));
        }
        if !self.needs_decision(s) {
            return Ok(vec![IntentIssue::Stale]);
        }
        // The `IntentSubmitted` row replays this observation.
        let (obs, _) = self.observe_session(c, false)?;
        let issues = self.submit_with(c, intent, &obs)?;
        self.settle().map_err(ControlError::Engine)?;
        self.commit_input().map_err(ControlError::Commit)?;
        Ok(issues)
    }

    fn submit_with(
        &mut self,
        c: ControllerId,
        intent: Intent,
        obs: &Observation,
    ) -> Result<Vec<IntentIssue>, ControlError> {
        let person = self
            .sessions
            .get(&c)
            .map(|s| s.person)
            .ok_or(ControlError::NotAttached(c))?;
        let mut issues = check_intent(&intent, obs);
        let (normalized, changed) = normalize_intent(&intent, obs);
        for i in changed {
            if !issues.contains(&i) {
                issues.push(i);
            }
        }
        let tick = obs.tick.n;
        self.emit(WorldEvent::IntentSubmitted {
            controller: c,
            person,
            tick,
            intent,
            normalized: normalized.clone(),
            issues: issues.clone(),
        });
        self.apply_intent(c, &normalized, &issues);
        Ok(issues)
    }

    /// One-off deferral: the NPC policy drives the person for a standard hour (\[NEW\]) or, in a
    /// scene, for this moment.
    pub fn defer(&mut self, c: ControllerId) -> Result<(), ControlError> {
        self.refuse_if_degraded().map_err(ControlError::Commit)?;
        if !self.sessions.contains_key(&c) {
            return Err(ControlError::NotAttached(c));
        }
        self.defer_inner(c);
        self.settle().map(|_| ()).map_err(ControlError::Engine)
    }

    pub(crate) fn defer_inner(&mut self, c: ControllerId) {
        self.note_unknown_light(c);
        let now = self.st.now;
        let Some(s) = self.sessions.get_mut(&c) else {
            return;
        };
        let person = s.person;
        s.tick += 1;
        s.decided();
        s.autopilot = true;
        let in_scene = self
            .st
            .people
            .get(person)
            .and_then(|p| p.scene_held)
            .and_then(|id| self.scenes.get(&id))
            .map(|run| run.time_of(run.scene.moment + 1));
        s.defer_until = Some(in_scene.unwrap_or(now.saturating_add(Span::hours(1))));
        let _ = self.st.set_control(person, ControlKind::Npc);
        self.emit(WorldEvent::Deferred {
            controller: c,
            person,
        });
    }

    /// The person waits for `span` (at least a minute) or, in a scene, for this moment.
    pub fn wait(&mut self, c: ControllerId, span: Span) -> Result<(), ControlError> {
        self.refuse_if_degraded().map_err(ControlError::Commit)?;
        if !self.sessions.contains_key(&c) {
            return Err(ControlError::NotAttached(c));
        }
        self.wait_inner(c, span);
        self.settle().map(|_| ()).map_err(ControlError::Engine)
    }

    pub(crate) fn wait_inner(&mut self, c: ControllerId, span: Span) {
        self.note_unknown_light(c);
        let Some(s) = self.sessions.get_mut(&c) else {
            return;
        };
        let person = s.person;
        s.tick += 1;
        s.decided();
        let minutes = span.as_minutes_ceil().max(1);
        self.emit(WorldEvent::Waited {
            controller: c,
            person,
            minutes,
        });
        if self
            .st
            .people
            .get(person)
            .is_some_and(|p| p.scene_held.is_some())
        {
            if let Some(s) = self.sessions.get_mut(&c) {
                s.pending = Some(Pending {
                    kind: MenuKind::Wait,
                    say: None,
                    to: None,
                });
            }
        } else {
            self.busy(person, minutes);
        }
    }

    /// Switches the autopilot of a session: while on, the NPC policy decides for the person.
    pub fn set_autopilot(&mut self, c: ControllerId, on: bool) -> Result<(), ControlError> {
        self.refuse_if_degraded().map_err(ControlError::Commit)?;
        let s = self
            .sessions
            .get_mut(&c)
            .ok_or(ControlError::NotAttached(c))?;
        let person = s.person;
        s.decided();
        s.autopilot = on;
        s.defer_until = None;
        let _ = self.st.set_control(
            person,
            if on {
                ControlKind::Npc
            } else {
                ControlKind::External(c)
            },
        );
        self.emit(WorldEvent::Autopilot { controller: c, on });
        if !on {
            // As in `attach`: he may be asked at once.
            self.bodies_to_clock();
        }
        Ok(())
    }

    /// Marks a person busy for `minutes` from now.
    pub(crate) fn busy(&mut self, pid: PersonId, minutes: i64) {
        let until = self.st.now.minute().0.saturating_add(minutes.max(1));
        let old = self.st.people.get(pid).map(|p| p.plan.busy_until);
        if let Some(p) = self.st.people.get_mut(pid) {
            p.plan.busy_until = until;
        }
        self.st.schedule_wake(pid, old);
    }

    /// Applies a normalized intent: in a scene it waits for the moment, in the daily mode it runs now.
    pub(crate) fn apply_intent(
        &mut self,
        c: ControllerId,
        intent: &Intent,
        issues: &[IntentIssue],
    ) {
        self.note_unknown_light(c);
        let Some(s) = self.sessions.get_mut(&c) else {
            return;
        };
        let person = s.person;
        s.tick += 1;
        let kind = match &intent.choice {
            Choice::Move(id) => s
                .menu
                .iter()
                .find(|m| m.id == *id)
                .map(|m| m.kind.clone())
                .unwrap_or(MenuKind::Wait),
            Choice::Wait => MenuKind::Wait,
            Choice::Continue => MenuKind::Continue,
            Choice::Free(frame) => MenuKind::Free {
                frame: frame.clone(),
            },
        };
        let say = intent
            .speech
            .as_ref()
            .map(|sp| {
                // Speech that came without words is voiced by the act's fixed line
                // (stage::act_line) rather than silently dropped.
                let t = sp
                    .text
                    .clone()
                    .filter(|t| !t.0.trim().is_empty())
                    .unwrap_or_else(|| {
                        we_contracts::perception::SpeechText(
                            crate::stage::act_line(sp.act).to_string(),
                        )
                    });
                (t, sp.volume, sp.act)
            });
        let to = intent.speech.as_ref().and_then(|sp| match &sp.to {
            Some(we_contracts::control::SpeechTo::One(
                we_contracts::control::EntityRef::Known(h)
                | we_contracts::control::EntityRef::Stranger(h),
            )) => match s.resolve(h.0) {
                Some(HKey::Actor(a)) => Some(a),
                _ => None,
            },
            _ => None,
        });
        let in_scene = self
            .st
            .people
            .get(person)
            .is_some_and(|p| p.scene_held.is_some());
        s.decided();
        if in_scene {
            s.pending = Some(Pending { kind, say, to });
            return;
        }
        // The words are said where he stands now, before the act takes him anywhere.
        if let Some((text, volume, act)) = say {
            self.say_daily(person, &text, volume, act);
        }
        let now = self.st.now;
        let actor = ActorId::Person(person);
        let mut minutes: i64 = 1;
        let mut result: Option<OutcomeView> = None;
        if let Choice::Free(frame) = &intent.choice {
            let r = self.dispatch_free(c, person, frame);
            minutes = r.minutes.max(1);
            result = VerbKey::new(&r.verb).ok().map(|v| OutcomeView {
                verb: v,
                feel: r.feel,
                degree: None,
                refusal: r.refusal,
                issues: issues.to_vec(),
            });
        } else {
            match kind {
                MenuKind::World { verb, .. } if crate::observe::SAFE_VERBS.contains(&verb.as_str()) => {
                    // A safe verb (look around, listen, be silent) changes nothing: a minute passes.
                    minutes = 1;
                    result = VerbKey::new(&verb).ok().map(|v| OutcomeView {
                        verb: v,
                        feel: Feel::Done,
                        degree: None,
                        refusal: None,
                        issues: issues.to_vec(),
                    });
                }
                MenuKind::World { verb, target } => {
                    if let Ok(v) = VerbKey::new(&verb) {
                        let mut req = ActionRequest::new(actor, v.clone());
                        req.target = target.map(TargetRef::Actor);
                        let mut exec = we_sim::ports::LocalExecutor;
                        let (out, ev) =
                            we_sim::action::run(&mut self.st, &self.or, &mut exec, &req, Some(now));
                        self.log_sim(ev);
                        minutes = i64::from(out.cost.minutes).max(1);
                        self.emit(WorldEvent::Acted {
                            person,
                            verb: verb.clone(),
                            done: out.done,
                            minutes: out.cost.minutes,
                        });
                        result = Some(OutcomeView {
                            verb: v,
                            feel: if out.done { Feel::Done } else { Feel::Refused },
                            degree: out.degree,
                            refusal: None,
                            issues: issues.to_vec(),
                        });
                    }
                }
                MenuKind::Go { to } | MenuKind::Leave { to } => {
                    // Who cannot walk there stays where he is, and so does everybody on a road
                    // nobody knows: the attempt costs the minute.
                    let road = self.go_road(person, to, now);
                    if road == RoadTime::Unknown {
                        self.gap(GO_ROAD_GAP, GO_ROAD_ABOUT);
                    }
                    let undecided = self.go_ground_gaps(person, to, now);
                    let pace = self.go_pace(person, to, now);
                    let done = match road {
                        RoadTime::Minutes(m) => {
                            minutes = (m.ceil() as i64).max(1);
                            crate::engine::put(&mut self.st, actor, to)
                        }
                        RoadTime::CannotWalk | RoadTime::Unknown => false,
                    };
                    if done {
                        for (code, about) in undecided {
                            self.gap(code, about);
                        }
                        self.walked(person, minutes, pace);
                    }
                    self.emit(WorldEvent::Acted {
                        person,
                        verb: "go".into(),
                        done,
                        minutes: minutes as u32,
                    });
                    result = VerbKey::new("go").ok().map(|v| OutcomeView {
                        verb: v,
                        feel: if done { Feel::Done } else { Feel::Refused },
                        degree: None,
                        refusal: (road == RoadTime::CannotWalk)
                            .then_some(RefuseReason::BodyPosture),
                        issues: issues.to_vec(),
                    });
                }
                MenuKind::Wait | MenuKind::Continue => {
                    minutes = i64::from(self.cfg.scene.wait_min.max(1))
                }
                MenuKind::Link { .. } | MenuKind::Fight { .. } | MenuKind::Free { .. } => {}
            }
        }
        if let (Some(r), Some(s)) = (result, self.sessions.get_mut(&c)) {
            s.inbox.results.push(r);
        }
        self.busy(person, minutes);
    }

    /// The road of `person` to the neighbouring place `to` when he sets out at `at`, from the place
    /// whose exits his menu offers (`Engine::place_of`: the street for somebody off the graph).
    pub(crate) fn go_road(&self, person: PersonId, to: PlaceId, at: Instant) -> RoadTime {
        self.place_of(person).map_or(RoadTime::Unknown, |(_, here)| {
            self.or.road_time(&self.st, person, here, to, at)
        })
    }

    /// The gaps (code, subject) of the open ground `person` crosses to the neighbouring place `to` at
    /// `at`: undecided mud or snow. A road that never leaves a building crosses none (`agents::road_outside`).
    pub(crate) fn go_ground_gaps(
        &self,
        person: PersonId,
        to: PlaceId,
        at: Instant,
    ) -> Vec<(&'static str, &'static str)> {
        match self.place_of(person) {
            Some((_, here)) if we_sim::agents::road_outside(&self.st, &self.or, person, here, to) => {
                self.or.road_ground_gaps(&self.st, person, at)
            }
            _ => Vec::new(),
        }
    }

    /// How fast `person` walks the road to the neighbouring place `to` when he sets out at `at`, m/s: the
    /// pace the minutes of `go_road` are read from, under the open sky when the road crosses open ground,
    /// else on the floors of the building. None = his speed is unknown.
    pub(crate) fn go_pace(&self, person: PersonId, to: PlaceId, at: Instant) -> Option<f64> {
        let (_, here) = self.place_of(person)?;
        let pace = we_sim::oracles::WalkPace::of(&self.st, &self.or, person, at)?;
        let open = we_sim::agents::road_outside(&self.st, &self.or, person, here, to);
        Some(if open { pace.outdoors_ms } else { pace.indoors_ms })
    }

    /// A walk of `minutes` from now is an act like every other daily verb: its effort is logged and he
    /// is on screen until its end, so the time on the road is no off-screen rest (DECISIONS.md 35).
    /// `pace_m_s` is the pace he walked at (`go_pace`).
    fn walked(&mut self, person: PersonId, minutes: i64, pace_m_s: Option<f64>) {
        use we_contracts::effect::Effect;
        use we_contracts::scales::NeedKey;
        // MET x 10 x minutes, as the world verbs report it (w1 3.10).
        let effort = pace_m_s
            .and_then(we_acts::walk_met)
            .and_then(|met| minutes.checked_mul((met * 10.0).round() as i64))
            .and_then(|x| i32::try_from(x).ok());
        let Some(delta) = effort else {
            self.gap(
                "world.control.walk",
                format!("{person:?}: no effort for {minutes} min at {pace_m_s:?} m/s"),
            );
            return;
        };
        let spent = Span::minutes(minutes);
        // One batch: the effort covers the minutes of the time effect beside it.
        let fx = [
            Effect::Need { who: person, need: NeedKey::Fatigue, delta },
            Effect::Time { who: ActorId::Person(person), spent },
        ];
        let end = self.st.now.saturating_add(spent);
        match we_sim::apply_effects(&mut self.st, &self.or, &fx, None, end) {
            Ok(ev) => self.log_sim(ev),
            Err(e) => self.gap("world.control.walk", e.to_string()),
        }
    }

    /// Speech outside a scene: everybody at the same place hears the words (rooms and yards are
    /// within the speech range of the daily mode); controllers there get it in their inbox.
    fn say_daily(
        &mut self,
        speaker: PersonId,
        text: &SpeechText,
        volume: Volume,
        act: we_contracts::scales::SpeechAct,
    ) {
        let budget = self.speech_budget(speaker, 60.0, volume);
        let Some((kept, cut)) = crate::stage::fit_speech(&text.0, budget, self.cfg.scene.say_over)
        else {
            return;
        };
        let Some(place) = self.st.whereabouts.place_of(ActorId::Person(speaker)) else {
            return;
        };
        let there: Vec<PersonId> = self
            .st
            .whereabouts
            .who_at(place)
            .into_iter()
            .filter_map(|a| a.person())
            .filter(|p| *p != speaker)
            .collect();
        for s in self.sessions.values_mut() {
            if there.contains(&s.person) {
                s.inbox.heard.push(crate::scene::HeardRaw {
                    from: Some(ActorId::Person(speaker)),
                    item: we_contracts::control::HeardItem {
                        from: None,
                        level: we_contracts::scales::HearLevel::Words,
                        act: Some(act),
                        text: Some(SpeechText(kept.clone())),
                        lang: None,
                        sound: None,
                        bearing: None,
                        volume: Some(volume),
                        to_me: false,
                    },
                });
                if act == we_contracts::scales::SpeechAct::Greeting && !s.known.contains(&speaker) {
                    s.known.push(speaker);
                }
            }
        }
        self.emit(WorldEvent::Said {
            speaker,
            place,
            listeners: there.len() as u32,
            cut,
        });
    }
}

#[cfg(test)]
mod walk_tests {
    use super::*;
    use crate::scene::fixture::bare;
    use std::sync::Arc;
    use we_core::id::WoundId;
    use we_core::record::MemStore;
    use we_sim::oracles::{GraphRoads, WeatherSample, ROAD_MUD_ABOUT, ROAD_SNOW_ABOUT};
    use we_sim::sky::{MUD_GAP, SNOW_GAP};

    /// What came of a walk.
    struct Walk {
        done: bool,
        /// Minutes of the act in the record.
        minutes: u32,
        /// Minutes the walker is busy after it.
        busy: i64,
        /// What the road oracle told before he set out.
        road: Option<f64>,
        /// The gap of an undecided mud on a road was recorded.
        mud_gap: bool,
        /// The gap of an undecided snow cover on a road was recorded.
        snow_gap: bool,
        /// The gap of an exit without a known road was recorded.
        road_gap: bool,
        view: OutcomeView,
    }

    /// The head of a household picks the exit of his dwelling, a 600 m road, after `change` was
    /// made to him or to the world.
    fn go_out(road_known: bool, change: impl FnOnce(&mut Engine<MemStore>, PersonId)) -> Walk {
        let mut e = bare(43, 4, |_| {});
        let who = e.info().head.unwrap();
        // First: it rebuilds the place graphs and the roads.
        let c = e.attach(who, ControlMode::External).unwrap();
        for g in e.graphs.values_mut() {
            for l in &mut g.graph.links {
                l.length_m = Some(600.0);
            }
        }
        let graphs = e.graphs.iter().map(|(k, g)| (*k, g.graph.clone())).collect();
        e.or.roads = None;
        if road_known {
            e.or.roads = Some(Arc::new(GraphRoads {
                graphs,
                opts: Default::default(),
            }));
        }
        change(&mut e, who);
        let now = e.st.now;
        let stood = e.st.whereabouts.place_of(ActorId::Person(who)).unwrap();
        let (_, from) = e.place_of(who).unwrap();
        e.observe(c).unwrap();
        let menu = &e.sessions[&c].menu;
        let (go, exit) = menu
            .iter()
            .find_map(|m| match m.kind {
                MenuKind::Go { to } => Some((m.id, to)),
                _ => None,
            })
            .unwrap();
        let road = e.or.road_minutes(&e.st, who, from, exit, now);
        e.submit(c, Intent::pick(go)).unwrap();
        let acts: Vec<(bool, u32)> = e
            .god()
            .events_of::<WorldEvent>()
            .unwrap()
            .into_iter()
            .filter_map(|w| match w {
                WorldEvent::Acted {
                    person,
                    verb,
                    done,
                    minutes,
                } if person == who && verb == "go" => Some((done, minutes)),
                _ => None,
            })
            .collect();
        assert_eq!(acts.len(), 1, "{acts:?}");
        let to = e.st.whereabouts.place_of(ActorId::Person(who)).unwrap();
        let (done, minutes) = acts[0];
        assert_eq!(to, if done { exit } else { stood }, "he moves exactly when the act is done");
        let gap = |code: &str, subject: &str| {
            e.st.gaps
                .seen()
                .any(|(c, about)| c.as_str() == code && about == Some(subject))
        };
        Walk {
            done,
            minutes,
            busy: e.st.people.get(who).unwrap().plan.busy_until - now.minute().0,
            road,
            mud_gap: gap(MUD_GAP, ROAD_MUD_ABOUT),
            snow_gap: gap(SNOW_GAP, ROAD_SNOW_ABOUT),
            road_gap: gap(GO_ROAD_GAP, GO_ROAD_ABOUT),
            view: e.sessions[&c].inbox.results.last().unwrap().clone(),
        }
    }

    /// `go_out` with a leg wound of `severity` (0 = none).
    fn go_out_wounded(severity: u8) -> (bool, u32, OutcomeView) {
        let w = go_out(true, |e, who| {
            if severity == 0 {
                return;
            }
            let now = e.st.now;
            let body = e.st.people.get_mut(who).and_then(|p| p.body.as_mut());
            body.unwrap().wounds.push(we_body::types::Wound::new(
                WoundId(1),
                we_core::scale::BodyPart::LeftLeg,
                we_contracts::scales::WoundKind::Cut,
                severity,
                0.0,
                now,
            ));
        });
        (w.done, w.minutes, w.view)
    }

    /// requests:REQ-BODY-2: the move of the menu takes the minutes of the road oracle, so the age of
    /// the walker and the ground outside set the minutes of the act and the time he is busy.
    #[test]
    fn the_go_move_takes_the_walkers_own_minutes_on_the_ground_of_the_moment() {
        // Everybody is unloaded, so only the age and the ground differ.
        let walk = |age: f64, rain_mm_h: f64| {
            let w = go_out(true, |e, who| {
                let p = e.st.people.get_mut(who).unwrap();
                p.ext.gear.clear();
                p.body.as_mut().unwrap().profile.age = age;
                e.or.cfg.mud_rain_mm = Some(5.0);
                e.or.weather = Some(Arc::new(crate::genesis::ConstWeather(WeatherSample {
                    air_c: 16.0,
                    rh: 0.6,
                    wind_m_s: 2.0,
                    cloud: 0.4,
                    precip_mm_h: rain_mm_h,
                    snow_mm_h: 0.0,
                    fog: false,
                })));
            });
            let what = format!("age {age}, rain {rain_mm_h} mm/h");
            let road = w.road.expect("the road is known");
            assert!(w.done, "{what}");
            assert_eq!(i64::from(w.minutes), (road.ceil() as i64).max(1), "{what}: road {road}");
            assert_eq!(w.busy, i64::from(w.minutes), "{what}");
            w.minutes
        };
        let adult = walk(30.0, 0.0);
        let child = walk(3.0, 0.0);
        let mud = walk(30.0, 3.0);
        assert!(child > adult, "a child of 3: {child} vs {adult} min");
        assert!(mud > adult, "mud: {mud} vs {adult} min");
    }

    /// s01 3.9, s09 3.16: a walk over open ground records what is undecided of it: the mud of the rain
    /// without the owner's threshold, and in frost older snow the weather window does not decide. Neither is
    /// recorded in dry warmth, on the way between two rooms, or when nobody went.
    #[test]
    fn a_walk_records_the_undecided_mud_and_snow() {
        // (mud, snow) recorded.
        let walk = |air_c: f64,
                    precip_mm_h: f64,
                    mud_rain_mm: Option<f64>,
                    roofed: bool,
                    lame: bool| {
            let w = go_out(true, |e, who| {
                e.or.cfg.mud_rain_mm = mud_rain_mm;
                let p = e.st.people.get_mut(who).unwrap();
                let site = p.core.site;
                if lame {
                    p.body.as_mut().unwrap().wounds.push(we_body::types::Wound::new(
                        WoundId(1),
                        we_core::scale::BodyPart::LeftLeg,
                        we_contracts::scales::WoundKind::Cut,
                        5,
                        0.0,
                        e.st.now,
                    ));
                }
                if roofed {
                    for p in &mut e.graphs.get_mut(&site).unwrap().graph.places {
                        p.light = we_contracts::scales::Light::Indoor;
                        p.medium = we_contracts::scales::PlaceMedium::Land;
                    }
                    let graphs = e.graphs.iter().map(|(k, g)| (*k, g.graph.clone())).collect();
                    e.or.roads = Some(Arc::new(GraphRoads {
                        graphs,
                        opts: Default::default(),
                    }));
                }
                e.or.weather = Some(Arc::new(crate::genesis::ConstWeather(WeatherSample {
                    air_c,
                    rh: 0.6,
                    wind_m_s: 2.0,
                    cloud: 0.4,
                    precip_mm_h,
                    snow_mm_h: 0.0,
                    fog: false,
                })));
            });
            assert_eq!(w.done, !lame);
            (w.mud_gap, w.snow_gap)
        };
        let (mud, snow, neither) = ((true, false), (false, true), (false, false));
        assert_eq!(walk(16.0, 3.0, None, false, false), mud);
        assert_eq!(walk(16.0, 0.0, None, false, false), neither, "no rain");
        assert_eq!(walk(16.0, 3.0, Some(5.0), false, false), neither, "a decided threshold");
        assert_eq!(walk(16.0, 3.0, None, true, false), neither, "no open ground on the way");
        assert_eq!(walk(16.0, 3.0, None, false, true), neither, "nobody walked");

        assert_eq!(walk(-10.0, 0.0, None, false, false), snow);
        assert_eq!(walk(-10.0, 0.0, Some(5.0), false, false), snow, "a threshold of mud alone");
        assert_eq!(walk(-10.0, 3.0, None, false, false), neither, "the window shows the snow");
        assert_eq!(walk(-10.0, 0.0, None, true, false), neither, "no open ground on the way");
        assert_eq!(walk(-10.0, 0.0, None, false, true), neither, "nobody walked");
    }

    /// A worse leg makes the way longer, and the worst one stops it.
    #[test]
    fn who_cannot_walk_does_not_go() {
        let (done, healthy, view) = go_out_wounded(0);
        assert!(done && healthy > 1, "{healthy} min");
        assert_eq!((view.feel, view.refusal), (Feel::Done, None));

        let (done, lame, view) = go_out_wounded(4);
        assert!(done, "a lame leg still walks");
        assert!(lame > 2 * healthy, "{lame} vs {healthy} min");
        assert_eq!((view.feel, view.refusal), (Feel::Done, None));

        let (done, tried, view) = go_out_wounded(5);
        assert!(!done, "nobody arrives without a speed");
        assert_eq!(tried, 1, "the attempt costs the minute");
        assert_eq!(
            (view.feel, view.refusal),
            (Feel::Refused, Some(RefuseReason::BodyPosture))
        );
    }

    /// An exit without a known road is refused and told: no pace and no length is made up for it.
    #[test]
    fn a_road_nobody_knows_is_refused_and_told() {
        let w = go_out(false, |_, _| {});
        assert!(!w.done && w.road_gap);
        assert_eq!((w.minutes, w.busy), (1, 1), "the attempt costs the minute");
        assert_eq!((w.view.feel, w.view.refusal), (Feel::Refused, None), "his body is sound");
        assert!(!go_out(true, |_, _| {}).road_gap);
    }

    /// A refused free act tells its reason in the result, as the Go move does: the body that cannot walk,
    /// or none (and the gap) where the road is unknown.
    #[test]
    fn who_cannot_walk_is_told_so_by_a_free_act() {
        use we_contracts::control::{EntityRef, Handle};
        // The result of a `climb` to a neighbouring place 600 m away, and whether the road gap was told.
        let climb = |lame: bool, road_known: bool| {
            let mut e = bare(43, 4, |_| {});
            let who = e.info().head.unwrap();
            let c = e.attach(who, ControlMode::External).unwrap();
            for g in e.graphs.values_mut() {
                for l in &mut g.graph.links {
                    l.length_m = Some(600.0);
                }
            }
            let graphs = e.graphs.iter().map(|(k, g)| (*k, g.graph.clone())).collect();
            let roads = GraphRoads { graphs, opts: Default::default() };
            e.or.roads = None;
            if road_known {
                e.or.roads = Some(Arc::new(roads));
            }
            if lame {
                crate::scene::fixture::lame_leg(&mut e, who);
            }
            e.observe(c).unwrap();
            let here = e.st.whereabouts.place_of(ActorId::Person(who)).unwrap();
            let site = e.st.people.get(who).unwrap().core.site;
            let to = e.graphs[&site].neighbours(here)[0].0;
            let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Place(to));
            let exit = EntityRef::Place(Handle(h));
            let frame = we_contracts::control::Frame {
                class: we_contracts::keys::ClassId::new("climb").unwrap(),
                roles: [(we_contracts::scales::Role::Destination, exit)].into_iter().collect(),
                amount: None,
            };
            e.submit(c, Intent { choice: Choice::Free(frame), ..Intent::wait() }).unwrap();
            assert_eq!(e.st.whereabouts.place_of(ActorId::Person(who)), Some(here));
            let view = e.sessions[&c].inbox.results.last().unwrap();
            let told = e.st.gaps.seen().any(|(k, _)| k.as_str() == GO_ROAD_GAP);
            (view.feel, view.refusal, told)
        };
        assert_eq!(climb(true, true), (Feel::Refused, Some(RefuseReason::BodyPosture), false));
        assert_eq!(climb(false, false), (Feel::Refused, None, true));
    }

    /// Somebody whose place is not in the graph of his site is offered the exits of the street, and
    /// he walks from there.
    #[test]
    fn somebody_off_the_graph_walks_from_the_street() {
        let w = go_out(true, |e, who| {
            let nowhere = PlaceId(1);
            assert!(e.graphs.values().all(|g| g.place(nowhere).is_none()));
            assert!(crate::engine::put(&mut e.st, ActorId::Person(who), nowhere));
        });
        assert!(w.done && !w.road_gap);
        let road = w.road.expect("a road from the street");
        assert_eq!(i64::from(w.minutes), (road.ceil() as i64).max(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineConfig;
    use we_contracts::genesis::{GenesisSpec, TechTier};
    use we_contracts::keys::SceneKey;
    use we_contracts::scales::{CastTier, SceneKind};
    use we_contracts::scene::{CastRole, SceneSpec};
    use we_core::id::WorldSeed;
    use we_core::record::MemStore;
    use we_cosmos::life::service::timing_of;

    /// Leaves the scene by the first exit, then answers `then`.
    struct Script {
        leave: bool,
        then: Decision,
    }

    impl Controller for Script {
        fn decide(&mut self, obs: &Observation) -> Decision {
            if std::mem::take(&mut self.leave) {
                return Decision::Act(Intent::pick(first_exit(obs)));
            }
            self.then.clone()
        }
    }

    fn first_exit(obs: &Observation) -> MoveId {
        obs.menu
            .iter()
            .find(|m| m.verb.as_str() == "leave" && m.target.is_some())
            .map(|m| m.id)
            .expect("an exit")
    }

    /// A world whose head is free, at a place with an exit; nobody is controlled.
    fn world() -> (Engine<MemStore>, PersonId) {
        let mut spec: we_contracts::genesis::GenesisSpec =
            serde_json::from_str("{}").expect("default genesis spec");
        spec.persons = 6;
        let mut e = Engine::genesis(WorldSeed(85), &spec, EngineConfig::bare(), MemStore::new())
            .expect("bare genesis");
        let head = e.info().head.expect("a head");
        e.run_until_decision(Span::hours(8)).expect("run");
        let c = e.attach(head, ControlMode::External).expect("attach");
        e.run_until_decision(Span::hours(1)).expect("run");
        assert_eq!(e.waiting(), vec![c]);
        e.detach(c).expect("detach");
        (e, head)
    }

    /// Opens a scene of `who` alone, at his place, whose first moment is due now.
    fn open_alone(e: &mut Engine<MemStore>, who: PersonId) {
        let actor = ActorId::Person(who);
        let place = e.st.whereabouts.place_of(actor).expect("a placed person");
        e.open_scene(SceneSpec {
            key: SceneKey::new("t.alone").expect("key"),
            kind: SceneKind::Daily,
            place,
            start: e.now(),
            step: Span::seconds(30),
            cast: vec![CastRole {
                actor,
                tier: CastTier::Lead,
                side: None,
                group: None,
                at_m: None,
                face_deg: None,
            }],
            ends: vec![],
            max_moments: 20,
            beats: vec![],
        })
        .expect("scene");
    }

    fn body(e: &Engine<MemStore>, who: PersonId) -> &we_body::body::Body {
        e.st.people.get(who).and_then(|p| p.body.as_ref()).expect("a body")
    }

    /// `who` sleeps from now for `minutes` and does nothing for `busy` minutes.
    fn to_bed(e: &mut Engine<MemStore>, who: PersonId, minutes: i32, busy: i64) {
        use we_contracts::effect::Effect;
        use we_contracts::scales::NeedKey;
        let now = e.now();
        let fx = [Effect::Need { who, need: NeedKey::Sleep, delta: minutes }];
        we_sim::apply_effects(&mut e.st, &e.or, &fx, None, now).expect("to bed");
        assert!(body(e, who).asleep(), "{who:?}");
        e.busy(who, busy);
    }

    /// Outside scenes the bodies stand at their last daily step, inside the sleep. Who is asked after
    /// the night feels, sees and speaks by the bodies of this minute, his own and those around him.
    #[test]
    fn who_is_asked_after_a_night_finds_the_bodies_at_the_clock() {
        use we_contracts::body::VisibleSign;
        let (mut e, head) = world();
        let other = e
            .candidates(&BodyFilter::default())
            .into_iter()
            .map(|x| x.person)
            .find(|p| *p != head)
            .expect("a second person");
        let c = e.attach(head, ControlMode::External).expect("attach");
        let place = e.st.whereabouts.place_of(ActorId::Person(head)).expect("a placed person");
        to_bed(&mut e, head, 480, 490);
        to_bed(&mut e, other, 420, 5_000);
        // He acted this day, so no off-screen night is added to the one he had (w1 3.15 e).
        e.st.people.get_mut(other).expect("the other").ext.onscreen = Some(e.st.now);
        e.run_until_decision(Span::std_days(1)).expect("run");
        assert_eq!(e.waiting(), vec![c]);
        // Whoever comes to stand there is brought to the clock by the next run at the latest.
        assert!(crate::engine::put(&mut e.st, ActorId::Person(other), place));
        e.run_until_decision(Span::ZERO).expect("run");

        let now = e.now();
        for who in [head, other] {
            assert_eq!(e.st.people.get(who).expect("a person").cursor, now, "{who:?}");
            assert!(!body(&e, who).asleep(), "{who:?}");
        }
        assert!(e.speech_budget(head, 60.0, Volume::Normal) > 0);
        let obs = e.observe(c).expect("observation");
        assert!(obs.me.speech_syllables.is_some_and(|n| n > 0), "{:?}", obs.me);
        assert!(!obs.seen.is_empty());
        for x in &obs.seen {
            assert!(!x.signs.contains(&VisibleSign::Asleep), "{x:?}");
        }
        // Nothing is left to bring up: a second run changes nothing.
        let fp = e.fingerprint().expect("fingerprint");
        e.run_until_decision(Span::ZERO).expect("run");
        assert_eq!(e.fingerprint().expect("fingerprint"), fp);
    }

    /// A body taken after its sleep was over is awake at the first look, without a run between, and
    /// who only waits is awake whenever he is asked, through the nights too; both live and on replay.
    #[test]
    fn a_taken_body_is_awake_whenever_it_is_asked() {
        let (mut e, head) = world();
        to_bed(&mut e, head, 60, 600);
        e.run_until_decision(Span::hours(2)).expect("run");
        let now = e.now().minute().0;
        let p = e.st.people.get_mut(head).expect("the head");
        let old = std::mem::replace(&mut p.plan.busy_until, now);
        e.st.schedule_wake(head, Some(old));
        // No input frees him: the snapshot of `close` keeps it.
        e.close().expect("snapshot");
        assert!(e.st.people.get(head).expect("the head").cursor < e.now());

        let c = e.attach(head, ControlMode::External).expect("attach");
        assert_eq!(e.st.people.get(head).expect("the head").cursor, e.now());
        assert!(!body(&e, head).asleep());
        let obs = e.observe(c).expect("observation");
        assert!(obs.me.speech_syllables.is_some_and(|n| n > 0), "{:?}", obs.me);

        // He waits till ten in the evening and then for eight hours, on two days.
        let t = e.st.clock_of(head).local(e.now());
        let day = i64::from(t.day_minutes);
        let evening = (day - 120 - i64::from(t.minute)).rem_euclid(day).max(1);
        for minutes in [evening, 480, day - 480, 480] {
            e.wait(c, Span::minutes(minutes)).expect("wait");
            e.run_until_decision(Span::std_days(2)).expect("run");
            assert_eq!(e.waiting(), vec![c]);
            assert!(!body(&e, head).asleep(), "asked asleep at {:?}", e.now());
        }
        let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
        let again = Engine::open(e.into_store(), None).expect("the save opens");
        assert_eq!((again.fingerprint().expect("fingerprint"), again.now()), (fp, at));
    }

    /// Who has fallen asleep from exhaustion decides nothing until that sleep ends: he is not asked, and
    /// what is submitted for him is stale and moves nobody. Live and on replay.
    #[test]
    fn who_sleeps_from_exhaustion_is_not_asked_and_does_not_walk() {
        let (mut e, head) = world();
        let c = e.attach(head, ControlMode::External).expect("attach");
        let obs = e.observe(c).expect("observation");
        let go = obs.menu.iter().find(|m| m.verb.as_str() == "go" && m.target.is_some());
        let go = go.expect("an exit").id;
        let from = e.now();
        let ctx = e.st.step_ctx(head, from);
        let p = e.st.people.get_mut(head).expect("the head");
        // He acted just now, so no off-screen night is given.
        p.ext.onscreen = Some(from);
        // Eight 24ths of a day, as the body gives a sleep from exhaustion (s06 3.21).
        p.body.as_mut().expect("a body").fall_asleep(None, None, &ctx, &mut Vec::new());
        // No input does this: the snapshot of `close` keeps it.
        e.close().expect("snapshot");

        let r = e.run_until_decision(Span::ZERO).expect("run");
        assert!(r.waiting.is_empty(), "asked asleep");
        assert!(body(&e, head).asleep());
        let state = |e: &Engine<MemStore>| {
            let p = e.st.people.get(head).expect("the head");
            let place = e.st.whereabouts.place_of(ActorId::Person(head));
            (place, p.ext.met_min, p.ext.met_cover_min, p.ext.onscreen, p.plan.busy_until)
        };
        let before = state(&e);
        let issues = e.submit(c, Intent::pick(go)).expect("submit");
        assert_eq!(issues, vec![IntentIssue::Stale]);
        assert_eq!(state(&e), before);

        e.run_until_decision(Span::std_days(2)).expect("run");
        assert_eq!(e.waiting(), vec![c]);
        assert!(!body(&e, head).asleep());
        let third = i64::from(e.st.clock_of(head).local(from).day_minutes) / 3;
        let slept = e.now().minute().0 - from.minute().0;
        assert!((third..=third + 1).contains(&slept), "asked after {slept} minutes, not {third}");
        let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
        let again = Engine::open(e.into_store(), None).expect("the save opens");
        assert_eq!((again.fingerprint().expect("fingerprint"), again.now()), (fp, at));
    }

    /// Two of one place are taken one after the other in the night. The first look brings the second to
    /// the clock as a bystander, asleep; taken at that same instant, he too is awake when he is asked.
    #[test]
    fn two_of_one_house_taken_at_night_are_both_awake() {
        let mut spec: we_contracts::genesis::GenesisSpec =
            serde_json::from_str("{}").expect("default genesis spec");
        spec.persons = 6;
        let mut e = Engine::genesis(WorldSeed(85), &spec, EngineConfig::bare(), MemStore::new())
            .expect("bare genesis");
        let (head, home) = (e.info().head.expect("a head"), e.info().home_site);
        // Unwatched, the site is Background: nobody acts there, and everybody sleeps the off-screen night.
        e.watch(home, false).expect("unwatch");
        let second = e
            .candidates(&BodyFilter { site: Some(home), ..BodyFilter::default() })
            .into_iter()
            .map(|x| x.person)
            .find(|p| *p != head)
            .expect("a second person");
        // Three in the morning, local time, of a later day.
        let t = e.st.clock_of(head).local(e.now());
        let day = i64::from(t.day_minutes);
        let to_three = (180 - i64::from(t.minute)).rem_euclid(day) + day;
        e.run_until_decision(Span::minutes(to_three)).expect("run");
        assert_eq!(e.st.clock_of(head).local(e.now()).minute, 180);
        // No input puts him there: the snapshot of `close` keeps it.
        let place = e.st.whereabouts.place_of(ActorId::Person(head)).expect("a placed person");
        assert!(crate::engine::put(&mut e.st, ActorId::Person(second), place));
        e.close().expect("snapshot");
        for who in [head, second] {
            assert!(e.st.people.get(who).expect("a person").cursor < e.now(), "{who:?}");
        }

        let c1 = e.attach(head, ControlMode::External).expect("attach");
        assert!(!body(&e, head).asleep());
        assert!(body(&e, second).asleep(), "nobody drives him yet");
        assert_eq!(e.st.people.get(second).expect("the second").cursor, e.now());

        let c2 = e.attach(second, ControlMode::External).expect("attach");
        assert!(!body(&e, second).asleep());
        assert_eq!(e.waiting(), vec![c1, c2]);
        let obs = e.observe(c2).expect("observation");
        assert!(obs.me.speech_syllables.is_some_and(|n| n > 0), "{:?}", obs.me);

        // The run commits the rows since the snapshot.
        e.run_until_decision(Span::ZERO).expect("run");
        let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
        let again = Engine::open(e.into_store(), None).expect("the save opens");
        assert_eq!((again.fingerprint().expect("fingerprint"), again.now()), (fp, at));
    }

    /// A walk he chooses in the middle of his night is an act: he does not sleep over the road, nor over
    /// the wait after it. The place graphs have no road of many minutes and are derived again on replay,
    /// so the long road is walked live and the real one is replayed too.
    #[test]
    fn who_walks_in_his_night_does_not_sleep_on_the_road() {
        struct Road(f64);
        impl we_sim::oracles::RoadOracle for Road {
            fn road_minutes(&self, _: SiteId, _: PlaceId, _: PlaceId, _: &we_sim::oracles::WalkPace) -> Option<f64> {
                Some(self.0)
            }
        }
        for long in [true, false] {
            let (mut e, head) = world();
            // He has not acted for a day. No input does this: the snapshot of `close` keeps it.
            e.st.people.get_mut(head).expect("the head").ext.onscreen = None;
            e.close().expect("snapshot");
            let c = e.attach(head, ControlMode::External).expect("attach");
            assert_eq!(e.waiting(), vec![c]);
            // He waits till ten in the evening, and from there till two in the morning.
            let t = e.st.clock_of(head).local(e.now());
            let day = i64::from(t.day_minutes);
            let evening = (day - 120 - i64::from(t.minute)).rem_euclid(day).max(1);
            for minutes in [evening, 240] {
                e.wait(c, Span::minutes(minutes)).expect("wait");
                e.run_until_decision(Span::std_days(2)).expect("run");
                assert_eq!(e.waiting(), vec![c]);
            }
            assert_eq!(e.st.clock_of(head).local(e.now()).minute, 120);
            let night = body(&e, head).needs.sleep.clone();
            let slept = night.until - night.since;
            assert!(night.asleep && slept > 60.0 && slept < 180.0, "part of a night: {night:?}");

            if long {
                e.or.roads = Some(std::sync::Arc::new(Road(30.0)));
            }
            let from = e.now();
            let obs = e.observe(c).expect("observation");
            let go = obs.menu.iter().find(|m| m.verb.as_str() == "go" && m.target.is_some());
            e.submit(c, Intent::pick(go.expect("an exit").id)).expect("submit");
            let p = e.st.people.get(head).expect("the head");
            assert!(p.ext.met_min > 0 && p.ext.met_cover_min > 0, "the effort is logged");
            let arrives = p.plan.busy_until;
            let road = Span::minutes(arrives - from.minute().0);
            assert_eq!(p.ext.onscreen, Some(from.saturating_add(road)), "on screen until he arrives");
            assert!(!long || arrives == from.minute().0 + 30, "he left at {from:?}, busy till {arrives}");
            e.run_until_decision(Span::std_days(1)).expect("run");
            assert_eq!(e.waiting(), vec![c]);
            assert_eq!(e.now().minute().0, arrives);
            assert_eq!(e.st.people.get(head).expect("the head").cursor, e.now());
            assert!(!body(&e, head).asleep());
            assert_eq!(body(&e, head).needs.sleep, night, "he slept on the road");

            e.wait(c, Span::hours(1)).expect("wait");
            e.run_until_decision(Span::std_days(1)).expect("run");
            assert!(!body(&e, head).asleep());
            assert_eq!(body(&e, head).needs.sleep, night, "he lives by his acts now");
            if !long {
                let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
                let again = Engine::open(e.into_store(), None).expect("the save opens");
                assert_eq!((again.fingerprint().expect("fingerprint"), again.now()), (fp, at));
            }
        }
    }

    /// Words said with a move are heard where the speaker sets out, not where the move takes him.
    #[test]
    fn who_speaks_and_goes_is_heard_where_he_sets_out() {
        use we_contracts::control::Speech;
        use we_contracts::scales::SpeechAct;
        let (mut e, head) = world();
        let from = e.st.whereabouts.place_of(ActorId::Person(head)).expect("a placed person");
        let other = e
            .candidates(&BodyFilter::default())
            .into_iter()
            .map(|x| x.person)
            .find(|p| *p != head)
            .expect("a second person");
        let c = e.attach(head, ControlMode::External).expect("attach");
        let listener = e.attach(other, ControlMode::External).expect("attach");
        assert!(crate::engine::put(&mut e.st, ActorId::Person(other), from));

        let obs = e.observe(c).expect("observation");
        let go = obs.menu.iter().find(|m| m.verb.as_str() == "go" && m.target.is_some());
        let speech = Speech {
            act: SpeechAct::Farewell,
            text: Some(SpeechText("good day".into())),
            volume: Volume::Normal,
            to: None,
            lang: None,
            about: None,
        };
        let intent = Intent { speech: Some(speech), ..Intent::pick(go.expect("an exit").id) };
        e.submit(c, intent).expect("submit");

        assert_ne!(e.st.whereabouts.place_of(ActorId::Person(head)), Some(from), "he went");
        let heard = &e.sessions[&listener].inbox.heard;
        assert_eq!(heard.len(), 1, "{heard:?}");
        assert_eq!(heard[0].from, Some(ActorId::Person(head)));
        assert_eq!(heard[0].item.text, Some(SpeechText("good day".into())));
        let log = e.god().events_of::<WorldEvent>().expect("log");
        let said: Vec<PlaceId> = log
            .iter()
            .filter_map(|w| match w {
                WorldEvent::Said { speaker, place, .. } if *speaker == head => Some(*place),
                _ => None,
            })
            .collect();
        assert_eq!(said, vec![from]);
    }

    /// Words that came after his last look are not lost by the answer he gives without looking again: he
    /// hears them at his next look, once. Live and on replay.
    #[test]
    fn words_said_after_the_look_of_a_listener_reach_him() {
        use we_contracts::control::Speech;
        use we_contracts::scales::SpeechAct;
        type Answer = fn(&mut Engine<MemStore>, ControllerId);
        let answers: [(&str, Answer); 3] = [
            ("submit", |e, c| drop(e.submit(c, Intent::wait()).expect("submit"))),
            ("wait", |e, c| e.wait(c, Span::minutes(10)).expect("wait")),
            ("defer", |e, c| e.defer(c).expect("defer")),
        ];
        for (how, answer) in answers {
            let (mut e, head) = world();
            let from = e.st.whereabouts.place_of(ActorId::Person(head)).expect("a placed person");
            let other = e
                .candidates(&BodyFilter::default())
                .into_iter()
                .map(|x| x.person)
                .find(|p| *p != head)
                .expect("a second person");
            let c = e.attach(head, ControlMode::External).expect("attach");
            let listener = e.attach(other, ControlMode::External).expect("attach");
            // The second stands beside the first, asked at the same instant; the save starts from there.
            assert!(crate::engine::put(&mut e.st, ActorId::Person(other), from));
            e.st.people.get_mut(other).expect("the second").plan.busy_until = e.now().minute().0;
            e.save_point().expect("a save point");
            assert_eq!(e.waiting(), vec![c, listener], "{how}: both are asked at one instant");

            assert!(e.observe(listener).expect("observation").heard.is_empty(), "{how}");
            let speech = Speech {
                act: SpeechAct::Farewell,
                text: Some(SpeechText("good day".into())),
                volume: Volume::Normal,
                to: None,
                lang: None,
                about: None,
            };
            e.submit(c, Intent { speech: Some(speech), ..Intent::wait() }).expect("submit");
            answer(&mut e, listener);

            let mut heard = Vec::new();
            for _ in 0..2 {
                for _ in 0..50 {
                    let r = e.run_until_decision(Span::std_days(1)).expect("run");
                    if r.waiting.contains(&listener) {
                        break;
                    }
                    e.wait(c, Span::hours(1)).expect("wait");
                }
                heard.push(e.observe(listener).expect("observation").heard.len());
                e.wait(listener, Span::minutes(10)).expect("wait");
            }
            assert_eq!(heard, [1, 0], "{how}: heard once");
            e.run_until_decision(Span::ZERO).expect("run");
            let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
            let again = Engine::open(e.into_store(), None).expect("the save opens");
            assert_eq!((again.fingerprint().expect("fingerprint"), again.now()), (fp, at), "{how}");
        }
    }

    /// The result of an act is shown at the next decision and not again after a wait, a deferral or a
    /// time on the autopilot. Live and on replay.
    #[test]
    fn a_result_is_not_shown_again_after_a_wait_or_habit() {
        type Hand = fn(&mut Engine<MemStore>, ControllerId);
        let hands: [(&str, Hand); 3] = [
            ("wait", |e, c| e.wait(c, Span::minutes(10)).expect("wait")),
            ("defer", |e, c| e.defer(c).expect("defer")),
            ("autopilot", |e, c| {
                e.set_autopilot(c, true).expect("on");
                e.run_until_decision(Span::hours(1)).expect("run");
                e.set_autopilot(c, false).expect("off");
            }),
        ];
        for (how, hand) in hands {
            let (mut e, head) = world();
            let c = e.attach(head, ControlMode::External).expect("attach");
            let obs = e.observe(c).expect("observation");
            let go = obs.menu.iter().find(|m| m.verb.as_str() == "go" && m.target.is_some());
            e.submit(c, Intent::pick(go.expect("an exit").id)).expect("submit");
            e.run_until_decision(Span::std_days(1)).expect("run");
            assert_eq!(e.waiting(), vec![c], "{how}");
            assert_eq!(e.observe(c).expect("observation").results.len(), 1, "{how}: told once");

            hand(&mut e, c);
            e.run_until_decision(Span::std_days(2)).expect("run");
            assert_eq!(e.waiting(), vec![c], "{how}");
            let results = e.observe(c).expect("observation").results;
            assert!(results.is_empty(), "{how}: {results:?}");

            e.run_until_decision(Span::ZERO).expect("run");
            let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
            let again = Engine::open(e.into_store(), None).expect("the save opens");
            assert_eq!((again.fingerprint().expect("fingerprint"), again.now()), (fp, at), "{how}");
        }
    }

    /// What the controller was not shown yet outlives the deferrals of `advance`: the refused walk is told at
    /// his next look, once.
    #[test]
    fn a_result_nobody_saw_outlives_an_advance() {
        use we_contracts::control::Frame;
        let (mut e, head) = world();
        let c = e.attach(head, ControlMode::External).expect("attach");
        let walk = Frame { class: we_contracts::keys::ClassId::new("motion.walk").unwrap(), roles: Default::default(), amount: None };
        e.submit(c, Intent { choice: Choice::Free(walk), ..Intent::wait() }).expect("submit");
        let deferred = e.advance(Span::minutes(90)).expect("advance").deferred;
        assert!(deferred > 0, "the set-up: a deferral on the way");
        e.run_until_decision(Span::std_days(1)).expect("run");
        assert_eq!(e.waiting(), vec![c]);
        let results = e.observe(c).expect("observation").results;
        assert!(matches!(&results[..], [r] if r.verb.as_str() == "motion.walk"), "{results:?}");

        e.advance(Span::minutes(90)).expect("advance");
        e.run_until_decision(Span::std_days(1)).expect("run");
        let results = e.observe(c).expect("observation").results;
        assert!(results.is_empty(), "{results:?}");
        e.run_until_decision(Span::ZERO).expect("run");
        let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
        let again = Engine::open(e.into_store(), None).expect("the save opens");
        assert_eq!((again.fingerprint().expect("fingerprint"), again.now()), (fp, at));
    }

    /// A moment that brings the person nothing new does not repeat what the moment before it brought.
    #[test]
    fn a_quiet_moment_does_not_repeat_the_last_result() {
        let (mut e, head) = world();
        let c = e.attach(head, ControlMode::External).expect("attach");
        open_alone(&mut e, head);
        e.run_until_decision(Span::ZERO).expect("run");
        let obs = e.observe(c).expect("observation");
        let palm = obs.menu.iter().find(|m| m.verb.as_str() == "show_palm").expect("a link action");
        e.submit(c, Intent::pick(palm.id)).expect("submit");
        e.run_until_decision(Span::minutes(1)).expect("run");
        assert_eq!(e.waiting(), vec![c]);
        assert_eq!(e.observe(c).expect("observation").results.len(), 1, "told once");

        e.submit(c, Intent::wait()).expect("submit");
        e.run_until_decision(Span::minutes(1)).expect("run");
        assert_eq!(e.waiting(), vec![c]);
        assert_eq!(e.scenes.len(), 1, "still in the scene");
        let results = e.observe(c).expect("observation").results;
        assert!(results.is_empty(), "{results:?}");
    }

    /// Two scripted controllers due at one instant: the first leaves his scene to the place where
    /// the second stands. The second looks after the first has arrived, live and on replay.
    #[test]
    fn a_scripted_controller_looks_after_the_decision_before_his_has_settled() {
        // Where the exit leads: a dry run of the same world.
        let (mut dry, head) = world();
        let c = dry.attach(head, ControlMode::External).expect("attach");
        open_alone(&mut dry, head);
        dry.run_until_decision(Span::ZERO).expect("run");
        let id = first_exit(&dry.observe(c).expect("observation"));
        let to = match dry.sessions[&c].menu.iter().find(|m| m.id == id).map(|m| &m.kind) {
            Some(MenuKind::Leave { to }) => *to,
            other => panic!("the exit row is {other:?}"),
        };

        for then in [Decision::Defer, Decision::Wait(Span::minutes(90))] {
            let (mut e, first) = world();
            let second = e
                .candidates(&BodyFilter::default())
                .into_iter()
                .map(|x| x.person)
                .find(|p| *p != first)
                .expect("a second person");
            // He stands there, free now. No input does this: the snapshot of `close` keeps it.
            assert!(crate::engine::put(&mut e.st, ActorId::Person(second), to));
            let now = e.st.now.minute().0;
            let p = e.st.people.get_mut(second).expect("the second person");
            let old = std::mem::replace(&mut p.plan.busy_until, now);
            e.st.schedule_wake(second, Some(old));
            e.close().expect("snapshot");

            let script = |leave| Box::new(Script { leave, then: then.clone() });
            let c1 = e.attach(first, ControlMode::Scripted(script(true))).expect("attach");
            let c2 = e.attach(second, ControlMode::Scripted(script(false))).expect("attach");
            open_alone(&mut e, first);
            e.run_until_decision(Span::ZERO).expect("run");

            assert_eq!(e.st.whereabouts.place_of(ActorId::Person(first)), Some(to));
            let log = e.god().events_of::<WorldEvent>().expect("log");
            assert!(log
                .iter()
                .any(|w| matches!(w, WorldEvent::Observed { controller } if *controller == c2)));
            assert!(
                e.sessions[&c2].handles.contains_key(&HKey::Actor(ActorId::Person(first))),
                "{then:?}: the second looked before the first arrived"
            );
            let (fp, at) = (e.fingerprint().expect("fingerprint"), e.now());
            let mut again = Engine::open(e.into_store(), None).expect("the save opens");
            // Reopened sessions have lost their in-process controllers; that mark is state.
            again.reattach(c1, script(false)).expect("reattach");
            again.reattach(c2, script(false)).expect("reattach");
            assert_eq!(
                (again.fingerprint().expect("fingerprint"), again.now()),
                (fp, at),
                "{then:?}"
            );
        }
    }

    /// The stages change exactly at 12, 18 and 55 standard years.
    #[test]
    fn life_stages_cover_the_line() {
        for (age, want) in [
            (0.0, "child"),
            (11.9, "child"),
            (12.0, "teen"),
            (15.0, "teen"),
            (17.9, "teen"),
            (18.0, "adult"),
            (30.0, "adult"),
            (54.9, "adult"),
            (55.0, "elder"),
            (75.0, "elder"),
        ] {
            assert_eq!(life_stage(age), want, "age {age}");
        }
    }

    /// Persons of a native species get human ages, so their life stage is read on the human timing:
    /// in a world led by a species that is not adult at 40, a person of 40 is still an adult.
    #[test]
    fn people_of_a_native_species_have_the_life_stage_of_the_model_that_gave_their_age() {
        // The Neolithic needs no fire: a spec every species can meet.
        let spec = GenesisSpec { persons: 40, tech: TechTier::Neolithic, ..GenesisSpec::default() };
        let cfg = EngineConfig { cosmos_subdiv: 2, ..EngineConfig::default() };
        // The seed is pinned: a search builds a world per seed and took most of an hour.
        let seed = WorldSeed(44);
        let d = crate::genesis::derive(seed, &spec, &cfg).unwrap();
        let id = d.species.unwrap();
        let timing = timing_of(d.model.as_ref().unwrap().biosphere.as_ref().unwrap().species(id).unwrap());
        let at_40 = LIFE_STAGES[timing.stage_index(40.0)];
        assert_ne!(at_40, "adult", "the lead species of {seed:?} is adult at 40: pin a seed where it is not");
        let e = Engine::genesis(seed, &spec, cfg, MemStore::new()).unwrap();
        let people = e.candidates(&BodyFilter::default());
        let mut moved = 0;
        for x in &people {
            assert_eq!(x.species, Some(id));
            let want = match x.age_years {
                a if a < 12.0 => "child",
                a if a < 18.0 => "teen",
                a if a < 55.0 => "adult",
                _ => "elder",
            };
            assert_eq!(x.life_stage, want, "{x:?}");
            moved += usize::from(LIFE_STAGES[timing.stage_index(x.age_years)] != want);
        }
        // Not vacuous: the timing of the species would give some of these people another stage.
        assert!(moved > 0, "{timing:?} agrees with the human timing on all of {people:?}");
        // The head of a household with children at home, aged 30 to 50, is an adult.
        let heads: Vec<&Embodiable> = people
            .iter()
            .filter(|x| {
                let natural = &e.st.people.get(x.person).unwrap().core.natural;
                natural.strip_suffix(".head").is_some_and(|hh| {
                    let kid = format!("{hh}.child.");
                    e.st.people.iter().any(|(_, p)| p.core.natural.starts_with(&kid))
                }) && (30.0..=50.0).contains(&x.age_years)
            })
            .collect();
        assert!(!heads.is_empty(), "no parent of 30 to 50 among {people:?}");
        assert!(heads.iter().all(|x| x.life_stage == "adult"), "{heads:?}");
    }
}
