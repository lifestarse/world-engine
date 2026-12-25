//! Controller sessions (ARCHITECTURE.md 9.3, 9.4): attach / observe / submit / detach, candidates,
//! scripted controllers, autopilot, and the decision points of the daily mode.
//!
//! A controller never sees a world id: every entity of an observation is a per-session handle.
//! Every decision is logged (`IntentSubmitted`, `Deferred`, `Waited`), so a run with controllers
//! replays from the record without them.
use crate::engine::Engine;
use crate::error::{AttachError, ControlError, EngineError};
use crate::events::WorldEvent;
use crate::scene::Inbox;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
    /// The menu of the current observation.
    pub menu: Vec<MenuEntry>,
    pub inbox: Inbox,
    pub died: bool,
    /// People introduced by name in scenes.
    pub known: Vec<PersonId>,
}

impl Session {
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
    /// Life stage by the person's own species (`child`, `teen`, `adult`, `elder`): the
    /// species' timing from the biosphere, the template human (12 / 18 / 55 years) otherwise
    /// (requests/we-cli.md: life stage per species).
    #[serde(default)]
    pub life_stage: String,
}

/// Names of the four life stages, by `we_cosmos::life::biology::Timing::stage_index`.
pub const LIFE_STAGES: [&str; 4] = ["child", "teen", "adult", "elder"];

/// Life stage of a person of `species` at `age_y` standard years. The species profile comes
/// from the world's biosphere; a person without a species, or a species the biosphere does not
/// list (a bare world), is read as the template human.
pub fn life_stage(or: &we_sim::oracles::WorldOracles, species: Option<SpeciesId>, age_y: f64) -> &'static str {
    let profile = species.and_then(|s| or.model.as_ref()?.biosphere.as_ref()?.species(s).cloned());
    let timing = match profile {
        Some(p) => we_cosmos::life::service::timing_of(&p),
        None => we_cosmos::life::biology::Timing::of(&we_cosmos::life::species::human()),
    };
    LIFE_STAGES[timing.stage_index(age_y).min(3)]
}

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
                life_stage: life_stage(&self.or, p.core.species, age).to_string(),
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
        let _ = self.st.set_control(who, ControlKind::External(c));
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
                died: false,
                known: Vec::new(),
            },
        );
        self.emit(WorldEvent::Attached {
            controller: c,
            person: who,
        });
        self.reassign_lod();
        self.refresh_places();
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
        let mut any = false;
        for _ in 0..4096 {
            let mut progress = self.run_scenes()?;
            progress |= self.restore_deferred();
            progress |= self.drive_scripted();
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

    fn drive_scripted(&mut self) -> bool {
        if self.replaying {
            return false;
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
            let Ok(obs) = self.observe(c) else { continue };
            let Some(mut ctl) = self.scripted.remove(&c) else {
                continue;
            };
            let decision = ctl.decide(&obs);
            self.scripted.insert(c, ctl);
            match decision {
                Decision::Act(intent) => {
                    let _ = self.submit_with(c, intent, &obs);
                }
                Decision::Defer => self.defer_inner(c),
                Decision::Wait(span) => self.wait_inner(c, span),
            }
            progress = true;
        }
        progress
    }

    /// The observation of a controller at the current instant (ARCHITECTURE.md 9.4). Outside a
    /// decision point the observation is built on a copy of the session, so that looking never
    /// changes the world's fingerprint.
    pub fn observe(&mut self, c: ControllerId) -> Result<Observation, ControlError> {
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
        if at_point {
            self.sessions.insert(c, s);
        }
        Ok(obs)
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
        let obs = self.observe(c)?;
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
        if in_scene {
            s.pending = Some(Pending { kind, say, to });
            return;
        }
        s.inbox = Inbox::default();
        let now = self.st.now;
        let actor = ActorId::Person(person);
        let mut minutes: i64 = 1;
        let mut result: Option<OutcomeView> = None;
        if let Choice::Free(frame) = &intent.choice {
            let r = self.dispatch_free(c, person, frame);
            minutes = r.minutes.max(1);
            result = VerbKey::new(&r.verb).ok().map(|v| OutcomeView {
                verb: v,
                feel: if r.done { Feel::Done } else { Feel::Refused },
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
        if let Some((text, volume, act)) = say {
            self.say_daily(person, &text, volume, act);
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
mod tests {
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
