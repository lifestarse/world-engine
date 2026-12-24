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
use we_contracts::scales::{Feel, Sex, Volume};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::record::EventStore;
use we_core::time::{Instant, Span};
use we_links::{ActionId, Target};
use we_sim::state::ControlKind;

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

/// The request of a world verb chosen from a menu row. The target of a contest verb (hide, lie,
/// wrestle) is also its opponent: the judge refuses a contest without one (`versus.none`, w1 3.7.3).
pub(crate) fn world_request(
    actor: ActorId,
    verb: VerbKey,
    target: Option<ActorId>,
) -> ActionRequest {
    let contest = we_sim::action::entry(verb.as_str()).is_some_and(|c| c.contest.is_some());
    let mut req = ActionRequest::new(actor, verb);
    req.target = target.map(TargetRef::Actor);
    if contest {
        req.versus = target;
    }
    req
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
            let (done, m, verb) = self.dispatch_free(c, person, frame);
            minutes = m.max(1);
            result = VerbKey::new(&verb).ok().map(|v| OutcomeView {
                verb: v,
                feel: if done { Feel::Done } else { Feel::Refused },
                degree: None,
                refusal: None,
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
                        let req = world_request(actor, v.clone(), target);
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
                        // A contest that was held and lost is an attempt that failed, not a refusal.
                        let lost = out
                            .check
                            .as_ref()
                            .and_then(|m| m.get("won"))
                            .and_then(|w| w.get().as_bool())
                            == Some(false);
                        result = Some(OutcomeView {
                            verb: v,
                            feel: if out.done {
                                Feel::Done
                            } else if lost {
                                Feel::Partial
                            } else {
                                Feel::Refused
                            },
                            degree: out.degree,
                            refusal: None,
                            issues: issues.to_vec(),
                        });
                    }
                }
                MenuKind::Go { to } | MenuKind::Leave { to } => {
                    let site = self.st.people.get(person).map(|p| p.core.site);
                    let from = self.st.whereabouts.place_of(actor);
                    let road = match (site, from, self.or.roads.as_ref()) {
                        (Some(site), Some(from), Some(r)) => r.road_minutes(person, site, from, to),
                        _ => None,
                    };
                    // Unknown road: the length of the link at 1.4 m/s walking pace (Bohannon 1997).
                    let link_m = self.place_of(person).and_then(|(g, here)| {
                        g.graph
                            .links
                            .iter()
                            .find(|l| (l.a == here && l.b == to) || (l.b == here && l.a == to))
                            .and_then(|l| l.length_m)
                    });
                    minutes = road
                        .filter(|m| m.is_finite() && *m > 0.0)
                        .or(link_m.map(|m| m / 1.4 / 60.0))
                        .map_or(1, |m| m.ceil() as i64)
                        .max(1);
                    let done = crate::engine::put(&mut self.st, actor, to);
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
                        refusal: None,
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
    use crate::config::EngineConfig;
    use we_contracts::genesis::GenesisSpec;
    use we_core::id::WorldSeed;
    use we_core::record::MemStore;
    use we_core::scale::SkillId;

    /// Applies the menu row `verb` against `target`; the feel of its result and the number of
    /// actions the world ran for it (a refused one consumes no number).
    fn choose(
        e: &mut Engine<MemStore>,
        c: ControllerId,
        verb: &str,
        target: Option<ActorId>,
    ) -> (Feel, u64) {
        let n = e.st.act.n;
        e.sessions.get_mut(&c).unwrap().menu = vec![MenuEntry {
            id: MoveId(0),
            kind: MenuKind::World {
                verb: verb.into(),
                target,
            },
        }];
        e.apply_intent(c, &Intent::pick(MoveId(0)), &[]);
        let results = &e.sessions[&c].inbox.results;
        assert_eq!(results.len(), 1, "{verb}: {results:?}");
        assert_eq!(results[0].verb.as_str(), verb);
        (results[0].feel, e.st.act.n - n)
    }

    /// C6: a contest row of the menu is run against its target. A lost contest is shown as a failed
    /// attempt; only a contest that could not be held is a refusal.
    #[test]
    fn a_contest_row_is_opposed_by_its_target() {
        let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 9;
        let mut e =
            Engine::genesis(WorldSeed(45), &spec, EngineConfig::bare(), MemStore::new()).unwrap();
        let adults = e.candidates(&BodyFilter {
            min_age: Some(18.0),
            ..BodyFilter::default()
        });
        assert!(adults.len() >= 2, "two adults of nine");
        let (me, other) = (adults[0].person, adults[1].person);
        e.st.people.get_mut(me).unwrap().mind.learned.extend([
            (SkillId::STEALTH, 60),
            (SkillId::DECEPTION, 60),
            (SkillId::WRESTLING, 50),
        ]);
        e.st.people.get_mut(other).unwrap().mind.learned.extend([
            (SkillId::ATTENTION, 40),
            (SkillId::INSIGHT, 40),
            (SkillId::WRESTLING, 50),
        ]);
        let c = e.attach(me, ControlMode::External).unwrap();
        let versus = Some(ActorId::Person(other));
        let (mut won, mut lost) = (0, 0);
        for verb in ["hide", "lie", "wrestle"] {
            assert_eq!(choose(&mut e, c, verb, None), (Feel::Refused, 0), "{verb}");
            for _ in 0..40 {
                let (feel, ran) = choose(&mut e, c, verb, versus);
                assert_eq!(ran, 1, "{verb}: the contest was not held");
                match feel {
                    Feel::Done => won += 1,
                    Feel::Partial => lost += 1,
                    other => panic!("{verb}: {other:?}"),
                }
                if verb == "lie" {
                    let l = e.st.marks.lies.last().expect("the listener was lied to");
                    assert_eq!((l.speaker, Some(l.listener)), (ActorId::Person(me), versus));
                    assert_eq!(l.believed, feel == Feel::Done);
                }
            }
        }
        assert!(won > 0 && lost > 0, "both outcomes occur: {won} won, {lost} lost");
    }
}
