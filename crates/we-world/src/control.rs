//! Controller sessions (ARCHITECTURE.md 9.3, 9.4): attach / observe / submit / detach, candidates,
//! scripted controllers, autopilot, deferrals, and the decision points of the daily mode. Every input
//! ends with a commit.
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
    check_intent, normalize_intent, Choice, Controller, Decision, Intent, IntentIssue, LivedAct,
    LivedView, MoveId, NewsKind, Observation, OutcomeView,
};
use we_contracts::effect::{FactRef, FoodAt};
use we_contracts::keys::{ControllerId, SpeciesId, VerbKey};
use we_contracts::perception::SpeechText;
use we_contracts::scales::AddresseeGroup;
use we_contracts::scales::{Feel, GestureKind, Manner, RefuseReason, Sex, Volume};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::record::EventStore;
use we_core::time::{Instant, Span};
use we_links::social::AskedAct;
use we_links::{ActionId, Target};
use we_sim::events::SimEvent;
use we_sim::life::PersonKind;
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
    /// Somebody heard but not made out, e.g. who knocks: a handle that does not betray who he is.
    Unseen(ActorId),
    /// Another settlement, as a goal of a journey.
    Site(SiteId),
    /// Food of one kind in a store: where it is, and the number of its row (`we_contracts::makeup::spec_no`).
    Lot {
        at: FoodAt,
        no: u16,
    },
}

/// Why there is no way to a place now.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum NoWay {
    /// His body cannot carry him there.
    CannotWalk,
    /// Nobody knows a road there.
    Unknown,
    /// A door on the way is locked to him.
    Locked,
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
    /// A deed on the door of an indoor place (`verb` of the door port).
    Door {
        verb: String,
        place: PlaceId,
    },
    /// A journey to another settlement.
    Travel {
        to: SiteId,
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

/// What said words ask or claim, in the ids of the world.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaidWhat {
    Ask(AskedAct),
    Claim(FactRef),
}

/// The rest of a decision that waits for its scene moment, beside `Pending`.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct PendingRest {
    /// What of the intent could not be used; told with the outcome.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<IntentIssue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manner: Option<Manner>,
    /// The gesture and whom it is meant for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gesture: Option<(GestureKind, Option<ActorId>)>,
    /// Whom he turns to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toward: Option<ActorId>,
    /// The group the words are meant for, when no single person is named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<AddresseeGroup>,
    /// What the words ask or claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<SaidWhat>,
}

/// One thing that happened to the person, not shown to his controller yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewsRow {
    pub at: Instant,
    pub what: NewsKind,
}

/// The account of the time a person lived without his controller.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lived {
    /// Where the account begins.
    pub since: Instant,
    /// His coins at `since`.
    pub coins: i64,
    /// The NPC policy drove him in this time.
    pub by_habit: bool,
    /// What he did by habit, and how often.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub acts: BTreeMap<VerbKey, u32>,
    /// An observation has shown it.
    pub shown: bool,
}

/// Rows kept for a controller who does not look: the oldest go first \[unverified\].
const NEWS_MAX: usize = 32;
/// \[NEW\] \[unverified\] Most rows of one kind an inbox keeps.
pub(crate) const INBOX_KEPT: usize = 32;

/// One attached controller.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub controller: ControllerId,
    pub person: PersonId,
    /// Driven by an in-process controller (lost on reload: the session falls back to external).
    pub scripted: bool,
    /// The standing autopilot: the NPC policy drives the person until it is switched off.
    pub autopilot: bool,
    /// A one-off `Defer`: the NPC policy drives him until this instant. Never together with `autopilot`.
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
    /// The account of the time he lived without his controller.
    pub lived: Lived,
    /// He is only waiting: words meant for him end it.
    #[serde(default)]
    pub waiting: bool,
    /// The rest of the decision in `pending`.
    #[serde(default)]
    pub rest: PendingRest,
    /// What happened to him, oldest first.
    #[serde(default)]
    pub news: Vec<NewsRow>,
    /// How many of `news` an observation at this decision point has shown.
    #[serde(default)]
    pub news_shown: usize,
    /// \[NEW\] Whom he cares for, and the minute his act ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tending: Option<(PersonId, i64)>,
    pub died: bool,
}

/// Who decides for the person of a session now.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    /// A controller outside of the process.
    External,
    /// A controller in the process.
    Scripted,
    /// The NPC policy, until it is switched off.
    Autopilot,
    /// The NPC policy, until a set instant.
    Deferred,
}

/// One open session, as `Engine::sessions` lists it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenSession {
    pub controller: ControllerId,
    pub person: PersonId,
    pub mode: SessionMode,
    pub died: bool,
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
        self.waiting = false;
        let [heard, felt, results] = std::mem::take(&mut self.shown);
        self.inbox.heard.drain(..heard);
        self.inbox.felt.drain(..felt);
        self.inbox.results.drain(..results);
        let news = std::mem::take(&mut self.news_shown).min(self.news.len());
        self.news.drain(..news);
    }

    /// The NPC policy drives the person now: a standing autopilot or a one-off deferral.
    pub fn by_npc(&self) -> bool {
        self.autopilot || self.defer_until.is_some()
    }

    /// What a moment brought him joins what he was not shown yet (moments can pass while he is deferred).
    pub(crate) fn deliver(&mut self, inbox: Inbox) {
        self.inbox.heard.extend(inbox.heard);
        self.inbox.felt.extend(inbox.felt);
        self.inbox.results.extend(inbox.results);
        self.bound_inbox();
    }

    /// Keeps the newest `INBOX_KEPT` rows of each list: a person does not carry every word of a long time
    /// with him.
    pub(crate) fn bound_inbox(&mut self) {
        fn cut<T>(rows: &mut Vec<T>, shown: &mut usize) {
            let over = rows.len().saturating_sub(INBOX_KEPT);
            rows.drain(..over);
            *shown = shown.saturating_sub(over);
        }
        let [heard, felt, results] = &mut self.shown;
        cut(&mut self.inbox.heard, heard);
        cut(&mut self.inbox.felt, felt);
        cut(&mut self.inbox.results, results);
    }

    /// Something happened to him that his controller has to learn.
    pub(crate) fn tell(&mut self, at: Instant, what: NewsKind) {
        self.news.push(NewsRow { at, what });
        let extra = self.news.len().saturating_sub(NEWS_MAX);
        self.news.drain(..extra);
        self.news_shown = self.news_shown.saturating_sub(extra);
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
        self.handles
            .iter()
            .find(|(_, v)| **v == h)
            .map(|(k, _)| match *k {
                HKey::Unseen(a) => HKey::Actor(a),
                k => k,
            })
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

/// Life stage at `age_y` real years of a person of this kind: on the timing of his own species, the same
/// that gives him his life span, his household and his fertile years.
pub fn life_stage(kind: &PersonKind, age_y: f64) -> &'static str {
    LIFE_STAGES[kind.timing.stage_index(age_y).min(3)]
}

/// Bound of the passes of one `settle`: a world that never comes to rest at an instant must not
/// hang the engine.
const SETTLE_PASSES: u32 = 4096;

impl<S: EventStore> Engine<S> {
    /// Living, embodied persons that no session holds and who are not on the road, matching the filter, in id
    /// order.
    pub fn candidates(&self, f: &BodyFilter) -> Vec<Embodiable> {
        let now = self.st.now;
        let mut out = Vec::new();
        for (pid, p) in self.st.people.iter() {
            if !p.core.alive || p.body.is_none() || p.control != ControlKind::Npc {
                continue;
            }
            // Whoever `attach` would answer with `Taken` is not offered, also while he is deferred. Who is on
            // the road has nothing to decide until he arrives.
            if p.on_road() || self.sessions.values().any(|s| s.person == pid) {
                continue;
            }
            let age = now.since(p.core.born).as_minutes_floor() as f64
                / we_core::time::MINUTES_PER_YEAR as f64;
            if f.site.is_some_and(|s| !p.is_at(s))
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
                life_stage: life_stage(&we_sim::life::kind_or_human(&self.or, p.core.species), age)
                    .to_string(),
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
        let coins = p.econ.wallet.cash.0;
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
                lived: Lived {
                    since: self.st.now,
                    coins,
                    by_habit: false,
                    acts: BTreeMap::new(),
                    shown: false,
                },
                waiting: false,
                rest: PendingRest::default(),
                news: Vec::new(),
                news_shown: 0,
                tending: None,
                died: false,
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
        self.commit_input().map_err(AttachError::Commit)?;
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
        self.commit_input().map_err(ControlError::Commit)
    }

    /// The person of a controller.
    pub fn person_of(&self, c: ControllerId) -> Option<PersonId> {
        self.sessions.get(&c).map(|s| s.person)
    }

    /// Every open session, by controller id: who holds which person, and who decides for him now. The session
    /// of a dead person stays open until it is detached.
    pub fn sessions(&self) -> Vec<OpenSession> {
        self.sessions
            .values()
            .map(|s| OpenSession {
                controller: s.controller,
                person: s.person,
                mode: if s.defer_until.is_some() {
                    SessionMode::Deferred
                } else if s.autopilot {
                    SessionMode::Autopilot
                } else if s.scripted && self.scripted.contains_key(&s.controller) {
                    SessionMode::Scripted
                } else {
                    // Also a scripted session that lost its controller on reload.
                    SessionMode::External
                },
                died: s.died || !self.st.people.get(s.person).is_some_and(|p| p.core.alive),
            })
            .collect()
    }

    /// A controller decides for `p` now (not the NPC policy: no autopilot and no deferral).
    pub(crate) fn driven(&self, p: PersonId) -> bool {
        self.sessions
            .values()
            .any(|s| s.person == p && !s.by_npc() && !s.died)
            && self.st.people.get(p).is_some_and(|x| x.core.alive)
    }

    /// Outside scenes: is it this person's turn by the clock? Whether he can take it is asked by
    /// `needs_decision`.
    pub(crate) fn due_daily(&self, s: &Session) -> bool {
        !(s.by_npc() || s.died || s.pending.is_some())
            && self.st.people.get(s.person).is_some_and(|p| {
                p.core.alive
                    && p.scene_held.is_none()
                    && p.plan.busy_until <= self.st.now.minute().0
            })
    }

    /// Does this session stand at a decision point? Who is unconscious does not: he decides nothing until he
    /// comes to.
    pub(crate) fn needs_decision(&self, s: &Session) -> bool {
        let Some(p) = self.st.people.get(s.person) else {
            return false;
        };
        let Some(id) = p.scene_held else {
            return self.due_daily(s) && p.body.as_ref().is_some_and(|b| b.vit.conscious());
        };
        if s.by_npc() || s.died || s.pending.is_some() || !p.core.alive {
            return false;
        }
        self.scenes.get(&id).is_some_and(|run| {
            run.ready
                && run.next_time() <= self.st.now
                && run
                    .scene
                    .actors
                    .get(&ActorId::Person(s.person))
                    .is_some_and(|a| a.able())
        })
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

    /// Does an attached person bar the long skip? Everybody alive whose standing autopilot is off does:
    /// waiting, busy or deferred. The one rule of `advance` and `run_until_decision`.
    pub(crate) fn bars_long_skip(&self) -> bool {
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
            s.rest = PendingRest::default();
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
        // First everybody whose turn it is, also the unconscious one: he may have come to, or died.
        let due: BTreeSet<PersonId> = self
            .sessions
            .values()
            .filter(|s| self.due_daily(s))
            .map(|s| s.person)
            .collect();
        let mut moved = false;
        for pid in &due {
            moved |= self.body_to_clock(*pid);
        }
        // Then the people beside those who are asked after it.
        let mut beside: BTreeSet<PersonId> = BTreeSet::new();
        for s in self.sessions.values() {
            if !due.contains(&s.person) || !self.needs_decision(s) {
                continue;
            }
            if let Some(here) = self.here_now(s.person) {
                beside.extend(self.who_is_at(here));
            }
        }
        for pid in beside.difference(&due) {
            moved |= self.body_to_clock(*pid);
        }
        moved
    }

    /// \[NEW\] The controlled people who are busy outside a scene while blood runs out of them, or who lie senseless in
    /// the middle of it: their bodies are not left to the next daily step.
    pub(crate) fn bleeding_while_busy(&self) -> Vec<PersonId> {
        let now = self.st.now.minute().0;
        self.sessions
            .values()
            .filter(|s| !s.by_npc() && !s.died)
            .filter(|s| {
                self.st.people.get(s.person).is_some_and(|p| {
                    p.core.alive
                        && p.scene_held.is_none()
                        && !p.on_road()
                        && p.plan.busy_until > now
                        && p.body
                            .as_ref()
                            .is_some_and(|b| b.bleeds() || !b.vit.conscious())
                })
            })
            .map(|s| s.person)
            .collect()
    }

    /// \[NEW\] The controlled people busy with the care of somebody who bleeds or lies senseless: (who, whom).
    pub(crate) fn cared_for(&self) -> Vec<(PersonId, PersonId)> {
        let now = self.st.now.minute().0;
        self.sessions
            .values()
            .filter(|s| !s.by_npc() && !s.died)
            .filter_map(|s| {
                let (whom, until) = s.tending?;
                let me = self.st.people.get(s.person)?;
                let him = self.st.people.get(whom)?;
                (whom != s.person
                    && now < until
                    && me.plan.busy_until > now
                    && me.scene_held.is_none()
                    && him.core.alive
                    && him.scene_held.is_none()
                    && him
                        .body
                        .as_ref()
                        .is_some_and(|b| b.bleeds() || !b.vit.conscious()))
                .then_some((s.person, whom))
            })
            .collect()
    }

    /// \[NEW\] Lives the minutes of `cared_for` to the clock. Who sees the one he cares for faint, come to or die is asked
    /// again. True when anybody was.
    fn watch_the_cared_for(&mut self) -> bool {
        let now = self.st.now;
        let mut broken = false;
        for (carer, whom) in self.cared_for() {
            let state = |e: &Self| {
                e.st.people
                    .get(whom)
                    .and_then(|p| p.body.as_ref().map(|b| (p.core.alive, b.vit.conscious())))
            };
            let before = state(self);
            self.catch_up(whom, now);
            if state(self) == before {
                continue;
            }
            if let Some(p) = self.st.people.get_mut(carer) {
                let old = std::mem::replace(&mut p.plan.busy_until, now.minute().0);
                self.st.schedule_wake(carer, Some(old));
                broken = true;
            }
            for s in self.sessions.values_mut().filter(|s| s.person == carer) {
                s.waiting = false;
                s.tending = None;
            }
        }
        broken
    }

    /// \[NEW\] Lives the minutes of `bleeding_while_busy` to the clock. Who feels himself sink into a deeper shock, or falls
    /// senseless, does not go on with what he does: he is asked again, or when he comes to. True when anybody was.
    fn watch_the_bleeding(&mut self) -> bool {
        let now = self.st.now;
        let mut broken = false;
        for pid in self.bleeding_while_busy() {
            let feels = |e: &Self| {
                e.st.people
                    .get(pid)
                    .and_then(|p| p.body.as_ref())
                    .map(|b| (b.blood.shock_told, b.vit.conscious(), b.asleep()))
            };
            let before = feels(self);
            self.catch_up(pid, now);
            let (Some((was, _, _)), Some((is, conscious, asleep))) = (before, feels(self)) else {
                continue;
            };
            if conscious && (asleep || is <= was) {
                continue;
            }
            if let Some(p) = self.st.people.get_mut(pid).filter(|p| p.core.alive) {
                let old = std::mem::replace(&mut p.plan.busy_until, now.minute().0);
                self.st.schedule_wake(pid, Some(old));
                broken = true;
            }
            for s in self.sessions.values_mut().filter(|s| s.person == pid) {
                s.waiting = false;
            }
        }
        broken
    }

    /// Brings one body outside scenes to the clock; true when anything of him changed.
    fn body_to_clock(&mut self, pid: PersonId) -> bool {
        let now = self.st.now;
        let stand = |st: &we_sim::WorldState| {
            st.people
                .get(pid)
                .filter(|p| p.scene_held.is_none())
                .map(|p| {
                    let asleep = p.body.as_ref().is_some_and(|b| b.asleep());
                    let conscious = p.body.as_ref().is_some_and(|b| b.vit.conscious());
                    (p.cursor, p.plan.busy_until, asleep, conscious)
                })
        };
        let Some(before) = stand(&self.st) else {
            return false;
        };
        let evs = we_sim::daily::bring_to_decision(&mut self.st, &self.or, pid, now);
        self.log_sim(evs);
        // A body that cannot be stepped (dead, without a site) stays where it was.
        stand(&self.st).is_some_and(|after| after != before)
    }

    /// The controller has decided: ends the decision point (`Session::decided`). The account of the time lived
    /// without him starts anew, unless there is one he was not shown yet: then it goes on.
    pub(crate) fn answered(&mut self, c: ControllerId) {
        let Some(s) = self.sessions.get(&c) else {
            return;
        };
        let told = s.lived.shown || self.lived_view(s).is_none();
        let coins = self.st.people.get(s.person).map(|p| p.econ.wallet.cash.0);
        let since = self.st.now;
        let Some(s) = self.sessions.get_mut(&c) else {
            return;
        };
        s.decided();
        if let (true, Some(coins)) = (told, coins) {
            s.lived = Lived {
                since,
                coins,
                by_habit: false,
                acts: BTreeMap::new(),
                shown: false,
            };
        }
    }

    /// The account of the time since `lived.since`. None: he did not live by habit and did not sleep, so there
    /// is nothing to tell.
    pub(crate) fn lived_view(&self, s: &Session) -> Option<LivedView> {
        let p = self.st.people.get(s.person)?;
        // The sleep is read on the body's own clock, which stands at the cursor of the person. An anchor of one
        // awake has `until == since`, so its overlap is not above 0.
        let slept = p.body.as_ref().map_or(0.0, |b| {
            let span = p.cursor.since(s.lived.since).as_minutes_floor().max(0) as f64;
            let sleep = &b.needs.sleep;
            sleep.until.min(b.now_min()) - sleep.since.max(b.now_min() - span)
        });
        let slept = (slept >= 1.0).then(|| crate::stage::cost_class(slept));
        if !s.lived.by_habit && slept.is_none() {
            return None;
        }
        let took = self.st.now.since(s.lived.since).as_minutes_floor() as f64;
        Some(LivedView {
            took: crate::stage::cost_class(took),
            slept,
            coins: p.econ.wallet.cash.0 - s.lived.coins,
            acts: s
                .lived
                .acts
                .iter()
                .map(|(verb, times)| LivedAct {
                    verb: verb.clone(),
                    times: *times,
                })
                .collect(),
        })
    }

    /// Counts what people driven by the NPC policy did, for their accounts. Runs in the replay too.
    pub(crate) fn note_lived<'a>(&mut self, evs: impl Iterator<Item = &'a SimEvent>) {
        if !self.sessions.values().any(|s| s.by_npc()) {
            return;
        }
        for ev in evs {
            // (who, verb, times); a folded day tells of work and meals only.
            let rows: Vec<(PersonId, VerbKey, u32)> = match ev {
                SimEvent::Action {
                    actor: ActorId::Person(who),
                    verb,
                    done: true,
                    ..
                } => {
                    vec![(*who, verb.clone(), 1)]
                }
                SimEvent::Background {
                    who, worked, meals, ..
                } => [("work", u32::from(*worked)), ("eat", *meals)]
                    .into_iter()
                    .filter_map(|(v, n)| Some((*who, VerbKey::new(v).ok()?, n)))
                    .filter(|(_, _, n)| *n > 0)
                    .collect(),
                _ => continue,
            };
            for (who, verb, n) in rows {
                if let Some(s) = self
                    .sessions
                    .values_mut()
                    .find(|s| s.person == who && s.by_npc())
                {
                    let times = s.lived.acts.entry(verb).or_insert(0);
                    *times = times.saturating_add(n);
                }
            }
        }
    }

    /// The part of `settle` that asks nobody: due scene moments, expired deferrals and the bodies of
    /// those who are asked next.
    fn settle_world(&mut self) -> Result<bool, EngineError> {
        let mut any = false;
        for _ in 0..SETTLE_PASSES {
            let mut progress = self.run_scenes()?;
            progress |= self.restore_deferred();
            progress |= self.watch_the_bleeding();
            progress |= self.watch_the_cared_for();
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
            }
            let _ = self.st.set_control(*pid, ControlKind::External(*c));
        }
        !due.is_empty()
    }
}

#[cfg(test)]
mod walk_tests;

#[cfg(test)]
mod travel_tests;

#[cfg(test)]
mod tests;

mod daily_speech;

mod decisions;

mod intents;

mod news;
