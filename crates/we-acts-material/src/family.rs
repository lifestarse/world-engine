//! The six families as 'we_acts::ActFamily' implementations, so that the world can register them
//! in the shared act pipeline next to the core classes.
//!
//! Each family contributes its classes (namespaced ids: "food.cut", "body_care.wash_hands",
//! "craft.saw", "tr.mine_ore", "el.kindle", "land.plow") with plans built from its data; the hooks
//! add the family's skill and difficulty, its typical duration and MET, difficulty shifts from the
//! generic facts (dark, cold hands, tiredness) and its traces and injuries. The rich family engines
//! (food::judge, craft::judge, land::run_step, ...) take typed family facts and stay the full
//! reference; on their own these adapters only see the generic 'we_acts::Facts'.
//!
//! [NEW] pass 3: typed staging (works around requests 2, 3 and 5). Before the world runs an act
//! through the pipeline it may 'stage' the typed family facts ('typed::Typed') for that actor and
//! class. A staged act is judged, priced and resolved by the full family engine from inside the
//! hooks: 'judge_extra' runs 'typed::judge_typed' (refusals keep the family code's nearest
//! contract reason and its attempt flag), 'cost_extra' / 'met_extra' take its seconds and MET,
//! 'difficulty_shift' is 0 (the family check already holds the conditions), and 'outcome_extra'
//! runs 'typed::outcome_typed', appends the lowerable effects and keeps the rest as a 'Residue'
//! the world drains ('drain_residue'); an engine that cannot resolve the act leaves a 'StageError'
//! ('drain_errors'). The land adapter owns the 'land::LandStore' and its daily
//! tick ('daily_to'). An act without staged facts takes the generic path as before.

use crate::common::*;
use crate::typed::{judge_typed, outcome_typed, Typed, TypedVerdict};
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use we_core::id::ActorId;
use we_core::rng::Stream;
use we_acts::{ActEffect, ActFamily, ActRuling, ActWound, ClassDef, FamilyId, Facts, Plan, Prim, Severity, StepBind, StepTemplate, WoundSite};
use we_contracts::effect::TraceKind;
use we_contracts::keys::{ClassId, TraceKey};
use we_contracts::scales::{Channel, RefuseReason, Role};
use we_core::id::PlaceId;
use we_core::scale::{Degree, Difficulty, SkillId};
use we_core::time::Span;

/// What the adapters know about one class.
#[derive(Clone, Debug, PartialEq)]
pub struct ClassMeta {
    pub skill: Option<SkillId>,
    pub difficulty: Difficulty,
    /// Typical seconds of one performance.
    pub seconds: f64,
    pub met: Option<f64>,
    pub hands: u8,
    pub fine: bool,
    /// The traces a performance leaves, as the family's trace table describes them.
    pub traces: Vec<ClassTrace>,
    pub injury: Option<(ActWound, WoundSite)>,
    /// Beasts may do it (land animal classes, beast-ok elements, beast body care).
    pub beast: bool,
    pub human: bool,
}

/// One trace of a class: its exact key with the sense and the lifetime of the family's trace table.
#[derive(Clone, Debug, PartialEq)]
pub struct ClassTrace {
    pub key: TraceKey,
    pub channel: Channel,
    /// The table lifetime in calm dry weather (the generic facts carry only rain and wind flags, not
    /// the amounts the tables' weather factors need); None = permanent.
    pub life: Option<Span>,
}

impl ClassTrace {
    /// A key that is not a valid `TraceKey`, or an unknown sense, fails the family build.
    fn new(key: &str, sense: &str, hours: f64) -> Result<ClassTrace, String> {
        Ok(ClassTrace {
            key: TraceKey::new(key).map_err(|e| format!("trace key {key:?}: {e:?}"))?,
            channel: channel_of(Sense::of(sense).ok_or_else(|| format!("trace {key}: unknown sense {sense:?}"))?),
            life: life_of_hours(hours),
        })
    }
}

/// The traces of a class looked up in the family's trace table; 'read' gives a row's sense and hours.
fn class_traces<'a, D>(keys: impl IntoIterator<Item = &'a String>, table: &'a BTreeMap<String, D>, read: impl Fn(&'a D) -> (&'a str, f64)) -> Result<Vec<ClassTrace>, String> {
    keys.into_iter()
        .map(|k| {
            let (sense, hours) = read(table.get(k).ok_or_else(|| format!("trace {k}: not in the family's trace table"))?);
            ClassTrace::new(k, sense, hours)
        })
        .collect()
}

/// The perception channel of a family sense.
fn channel_of(s: Sense) -> Channel {
    match s {
        Sense::Sight => Channel::Sight,
        Sense::Sound => Channel::Hearing,
        Sense::Smell => Channel::Smell,
        Sense::Touch => Channel::Touch,
    }
}

/// Trace lifetime of a table's hours; infinite hours = permanent (None).
fn life_of_hours(h: f64) -> Option<Span> {
    h.is_finite().then_some(Span((h * 3_600_000.0) as i64))
}

/// [NEW] Typed facts staged for the next act of an actor in a class.
#[derive(Clone, Debug, PartialEq)]
pub struct Staged {
    pub typed: Typed,
}

/// [NEW] Family effects of a staged act that the pipeline effect cannot carry (made-thing mass and
/// food state, kcal and ml, intoxication, poisoning, symbolic deltas, creature patches, port calls,
/// deferred processes): the world routes them to their owners.
#[derive(Clone, Debug, PartialEq)]
pub struct Residue {
    /// The act number of the pipeline ('ActLogEntry.n').
    pub seq: u64,
    pub actor: ActorId,
    pub class: ClassId,
    pub effects: Vec<MatEffect>,
}

/// [NEW] A staged act the family engine could not resolve ('typed::outcome_typed'): it laid no effects,
/// and the world must record why.
#[derive(Clone, Debug, PartialEq)]
pub struct StageError {
    /// The act number of the pipeline ('ActLogEntry.n').
    pub seq: u64,
    pub actor: ActorId,
    pub class: ClassId,
    pub why: String,
}

/// [NEW] Most world days 'daily_to' replays in one call after a gap (a year); older days are
/// skipped (the store jumps to the window start).
pub const MAX_CATCHUP_DAYS: i64 = 366;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One family adapter.
#[derive(Debug)]
pub struct MaterialFamily {
    id: FamilyId,
    classes: Vec<ClassDef>,
    meta: BTreeMap<ClassId, ClassMeta>,
    root: Stream,
    stage: Mutex<BTreeMap<(ClassId, ActorId), Staged>>,
    residue: Mutex<Vec<Residue>>,
    errors: Mutex<Vec<StageError>>,
    land: Mutex<crate::land::LandStore>,
    /// [NEW] A stored state that did not decode, kept as it was so that taking the state back
    /// ('ActFamily::state') does not lose it.
    undecoded: Mutex<Option<we_contracts::simple::SimpleValue>>,
    /// [NEW] The last encode or decode failure of the family state ('take_state_fault').
    state_fault: Mutex<Option<String>>,
}

impl Clone for MaterialFamily {
    fn clone(&self) -> MaterialFamily {
        MaterialFamily {
            id: self.id.clone(),
            classes: self.classes.clone(),
            meta: self.meta.clone(),
            root: self.root,
            stage: Mutex::new(lock(&self.stage).clone()),
            residue: Mutex::new(lock(&self.residue).clone()),
            errors: Mutex::new(lock(&self.errors).clone()),
            land: Mutex::new(lock(&self.land).clone()),
            undecoded: Mutex::new(lock(&self.undecoded).clone()),
            state_fault: Mutex::new(lock(&self.state_fault).clone()),
        }
    }
}

fn role(s: &str) -> Option<Role> {
    match s {
        "actor" | "self" => None,
        "held" | "water" | "product" => Some(Role::Patient),
        "tool" => Some(Role::Instrument),
        _ => Role::from_key(s),
    }
}

/// Step binding of a data step: single role r -> (patient <- r) unless r is a place-like role.
fn bind_of(roles: &[String]) -> StepBind {
    let rs: Vec<Role> = roles.iter().filter_map(|r| role(r)).collect();
    match rs.as_slice() {
        [] => StepBind::AllKnown,
        [r] if !matches!(r, Role::Place | Role::Destination | Role::Recipient | Role::Source) => StepBind::Explicit(vec![(Role::Patient, *r)]),
        _ => {
            let mut v: Vec<(Role, Role)> = Vec::new();
            for r in rs {
                if !v.iter().any(|(a, _)| *a == r) {
                    v.push((r, r));
                }
            }
            StepBind::Explicit(v)
        }
    }
}

fn template(steps: &[(String, StepBind)]) -> Vec<StepTemplate> {
    let mut v: Vec<StepTemplate> = steps.iter().filter_map(|(p, b)| Prim::from_key(p).map(|prim| StepTemplate { prim, bind: b.clone() })).collect();
    if v.is_empty() {
        v.push(StepTemplate { prim: Prim::KeepDoing, bind: StepBind::AllKnown });
    }
    v
}

fn wound_of(s: &str) -> Option<(ActWound, WoundSite)> {
    let site = if s.contains("hand") || s.contains("finger") || ["cut", "puncture", "burn", "pinch", "scratch"].contains(&s) { WoundSite::Hand } else { WoundSite::Body };
    let kind = if s.contains("cut") || s.contains("puncture") || s.contains("scratch") || s.contains("bite") || s.contains("gore") {
        ActWound::Cut
    } else if s.contains("burn") || s.contains("scald") {
        ActWound::Burn
    } else if s.contains("strain") || s.contains("back") {
        ActWound::Strain
    } else if s.contains("choke") {
        ActWound::Choke
    } else {
        ActWound::Bruise
    };
    Some((kind, site))
}

/// Trace kind of a family trace key.
pub fn trace_kind(k: &str) -> TraceKind {
    let has = |xs: &[&str]| xs.iter().any(|x| k.contains(x));
    if has(&["print", "hooves"]) {
        TraceKind::Footprint
    } else if has(&["ash", "char"]) {
        TraceKind::Ash
    } else if has(&["blood"]) {
        TraceKind::Blood
    } else if has(&["shaving", "sawdust", "chips", "offcut", "combing", "flake", "clipping", "scrap", "dust"]) {
        TraceKind::Shavings
    } else if has(&["smell", "smoke", "dung", "scent", "steam"]) {
        TraceKind::Smell
    } else if has(&["stain", "dye", "splash", "wet", "puddle", "drop", "soap"]) {
        TraceKind::Stain
    } else if has(&["hole"]) {
        TraceKind::Hole
    } else if has(&["ditch", "pit", "furrow", "dug", "spoil_heap", "burrow", "scrape", "dam"]) {
        TraceKind::Dug
    } else if has(&["sown", "planted", "stubble", "grazed", "picked"]) {
        TraceKind::Planted
    } else if has(&["debris", "stump", "rubble", "chaff", "offal", "scale", "end"]) {
        TraceKind::Debris
    } else {
        TraceKind::Other
    }
}

fn meta(skill: Option<&str>, diff: Option<&str>, seconds: f64, met: Option<f64>, hands: u8) -> ClassMeta {
    ClassMeta {
        skill: skill.and_then(skill_of),
        difficulty: diff.and_then(difficulty_of).unwrap_or(Difficulty::Average),
        seconds,
        met,
        hands,
        fine: false,
        traces: Vec::new(),
        injury: None,
        beast: false,
        human: true,
    }
}

#[allow(clippy::expect_used)]
fn fam_id(s: &str) -> FamilyId {
    FamilyId::new(s).expect("family ids are slugs")
}

impl MaterialFamily {
    fn build(id: &str, rows: Vec<(String, Vec<(String, StepBind)>, ClassMeta, bool, Vec<u32>)>) -> Result<MaterialFamily, String> {
        let fid = fam_id(id);
        let mut classes = Vec::new();
        let mut metas = BTreeMap::new();
        for (cid, steps, m, durative, atus) in rows {
            let class_id = ClassId::new(cid.as_str()).map_err(|e| format!("{cid}: {e:?}"))?;
            classes.push(ClassDef { id: class_id.clone(), family: fid.clone(), vn_ref: None, plan: template(&steps), work: 1.0, durative, atus, needs: Vec::new(), contact_offence: None });
            metas.insert(class_id, m);
        }
        Ok(MaterialFamily {
            id: fid,
            classes,
            meta: metas,
            root: Stream::root(we_core::id::WorldSeed(0)),
            stage: Mutex::new(BTreeMap::new()),
            residue: Mutex::new(Vec::new()),
            errors: Mutex::new(Vec::new()),
            land: Mutex::new(crate::land::LandStore::default()),
            undecoded: Mutex::new(None),
            state_fault: Mutex::new(None),
        })
    }

    /// The root stream of the staged outcomes' dice (default: world seed 0). Dice of an act are
    /// keyed (DOMAIN, actor, act number) under it.
    #[must_use]
    pub fn with_root(mut self, root: Stream) -> MaterialFamily {
        self.root = root;
        self
    }

    /// [NEW] Stage typed facts for the next act of 'typed.actor()' in class 'cls'. Refused when the
    /// class is not this family's or the payload belongs to another family, and while the stored
    /// family state is one that did not decode: 'ActFamily::state' then gives that stored value
    /// back, so what the act wrote to the empty store would be lost (DECISIONS 48). A second stage for the
    /// same actor and class replaces the first. The act number comes with the outcome hook, so the
    /// dice, 'MadeKey.n' and the wound n of the staged act are those of 'ActLogEntry.n'.
    pub fn stage(&self, cls: &ClassId, typed: Typed) -> Result<(), String> {
        if !self.meta.contains_key(cls) {
            return Err(format!("{cls} is not a class of {}", self.id));
        }
        if typed.family() != self.id.as_str() {
            return Err(format!("{} facts staged on {}", typed.family(), self.id));
        }
        if lock(&self.undecoded).is_some() {
            return Err(format!("{}: the stored land store does not decode", self.id));
        }
        lock(&self.stage).insert((cls.clone(), typed.actor()), Staged { typed });
        Ok(())
    }

    /// [NEW] Fill the roles the frame leaves open with what the staged family engine binds
    /// ('typed::bound_roles'; a local workaround for request 9). A role is added only when the
    /// frame does not set it and adding it raises no new 'we_acts::frame_faults' (the entity is
    /// visible and of a kind the role takes). Without a staging the frame comes back unchanged.
    pub fn prebind(&self, cat: &we_acts::ActsCatalog, frame: &we_contracts::acts::ActFrame, actor: ActorId, facts: &Facts) -> we_contracts::acts::ActFrame {
        use we_contracts::acts::RoleFill;
        let Some(s) = self.staged(&frame.cls, actor) else { return frame.clone() };
        let bound = {
            let land = lock(&self.land);
            crate::typed::bound_roles(&s.typed, Some(&land))
        };
        let mut out = frame.clone();
        let mut faults = we_acts::frame_faults(cat, &out, facts).len();
        for (r, e) in bound {
            if out.roles.contains_key(&r) || !r.takes_entity() {
                continue;
            }
            out.roles.insert(r, RoleFill::Entity(e));
            let now = we_acts::frame_faults(cat, &out, facts).len();
            if now > faults {
                out.roles.remove(&r);
            } else {
                faults = now;
            }
        }
        out
    }

    /// The staged facts of an actor and class.
    pub fn staged(&self, cls: &ClassId, actor: ActorId) -> Option<Staged> {
        lock(&self.stage).get(&(cls.clone(), actor)).cloned()
    }

    /// Remove staged facts (an act the world cancelled).
    pub fn unstage(&self, cls: &ClassId, actor: ActorId) -> Option<Staged> {
        lock(&self.stage).remove(&(cls.clone(), actor))
    }

    pub fn clear_stage(&self) {
        lock(&self.stage).clear();
    }

    /// The residues of the staged outcomes so far, in outcome order; the list is emptied.
    pub fn drain_residue(&self) -> Vec<Residue> {
        std::mem::take(&mut *lock(&self.residue))
    }

    /// The errors of the staged outcomes so far, in outcome order; the list is emptied.
    pub fn drain_errors(&self) -> Vec<StageError> {
        std::mem::take(&mut *lock(&self.errors))
    }

    /// [NEW] How many errors wait for 'drain_errors'.
    pub fn errors_len(&self) -> usize {
        lock(&self.errors).len()
    }

    /// [NEW] How many staged facts wait for an act (none once every staged act has run).
    pub fn staged_len(&self) -> usize {
        lock(&self.stage).len()
    }

    /// [NEW] How many residues wait for 'drain_residue'.
    pub fn residue_len(&self) -> usize {
        lock(&self.residue).len()
    }

    /// [NEW] Whether the land store holds anything (plots, herds, traps, a ticked day, ...).
    pub fn land_is_empty(&self) -> bool {
        *lock(&self.land) == crate::land::LandStore::default()
    }

    /// A copy of the land store (LAND_ANIMALS owns it; empty for the other families).
    pub fn land_store(&self) -> crate::land::LandStore {
        lock(&self.land).clone()
    }

    /// Replace the land store (a loaded save). A stored state that did not decode is given up for it.
    pub fn set_land_store(&self, store: crate::land::LandStore) {
        *lock(&self.undecoded) = None;
        *lock(&self.land) = store;
    }

    /// Run 'f' on the land store (claims, hides, searches, offers, beast choice).
    pub fn with_land<R>(&self, f: impl FnOnce(&mut crate::land::LandStore) -> R) -> R {
        f(&mut lock(&self.land))
    }

    /// [NEW] Bring the land store up to world day 'day': every day after the store's last day is
    /// ticked once, in order (at most MAX_CATCHUP_DAYS), with the adapter's root stream. 'now_h'
    /// is the world hour at 'day' (earlier days are ticked at their own hour, 24 h apart).
    /// 'weather(place, d)' is asked for each replayed day 'd', so a gap across seasons uses
    /// each day's own weather. A place (of a plot, a trap) whose weather is unknown (None) on a day is left
    /// as it was and loses that day; the others are ticked. When there are plots and no place at all has known
    /// weather, the day is not ticked, nor any day after it: the store stays at the last day it could run and
    /// catches up on a later call. So nothing runs on made-up weather.
    /// Returns the number of days ticked; 0 when the store is current or ahead.
    pub fn daily_to(&self, day: i64, weather: &dyn Fn(&we_contracts::actions::TargetRef, i64) -> Option<crate::land::DayWeather>, now_h: f64) -> u32 {
        let mut st = lock(&self.land);
        let first = st.last_day.map_or(day, |d| (d + 1).max(day - MAX_CATCHUP_DAYS + 1));
        let mut n = 0u32;
        for d in first..=day {
            let h = now_h - (day - d) as f64 * 24.0;
            let w = |p: &we_contracts::actions::TargetRef| weather(p, d);
            // A day on which no place has known weather does not run, nor any day after it.
            if crate::land::daily(&mut st, d, &w, self.root, h).is_err() {
                break;
            }
            n += 1;
        }
        n
    }

    /// [NEW] What went wrong the last time the stored family state was taken from or handed to
    /// this adapter (`ActFamily::state` / `load_state`); taken by the caller.
    pub fn take_state_fault(&self) -> Option<String> {
        lock(&self.state_fault).take()
    }

    /// The staging the judge, cost and MET hooks work with. These hooks are not told the actor. When the
    /// facts have a Myself entity it is his own staging or none (never another actor's, as in the
    /// outcome hook); facts that do not name the actor give the only staging of the class.
    fn find_staged(&self, plan: &Plan, facts: &Facts) -> Option<Staged> {
        let st = lock(&self.stage);
        let cls = &plan.frame.cls;
        if let Some(me) = facts.myself() {
            return st.get(&(cls.clone(), me)).cloned();
        }
        let mut it = st.iter().filter(|((c, _), _)| c == cls);
        match (it.next(), it.next()) {
            (Some((_, s)), None) => Some(s.clone()),
            _ => None,
        }
    }

    /// The family judge on a staged act. A land act that goes on with the actor's work asks for no check:
    /// the degree of that work is rolled once ('kept_land_degree').
    fn typed_verdict(&self, s: &Staged) -> Result<TypedVerdict, FamRefusal> {
        let land = lock(&self.land);
        let mut v = judge_typed(&s.typed, Some(&land))?;
        if kept_land_degree(&s.typed, &land).is_some() {
            v.check = None;
        }
        Ok(v)
    }

    /// Resolve a staged act, act number 'n': family outcome, lowered effects to 'out' (time is already
    /// charged by the pipeline), the rest kept as a residue. For LAND_ANIMALS and ELEMENTS the state, thing and
    /// move effects of the core outcome (for LAND_ANIMALS also what it drops) give way to those of the land
    /// engine and of the element ports (DECISIONS 43). An act the family engine cannot resolve has no effects
    /// and is kept as a 'StageError'. The staging is consumed. The first act that writes to a land store no day has
    /// ticked yet dates it: the tick of the act's own day was at its midnight, so the days due start with the
    /// next one.
    fn staged_outcome(&self, plan: &Plan, degree: Degree, s: Staged, n: u64, out: &mut Vec<ActEffect>) {
        let me = s.typed.actor();
        let rolled = match self.typed_verdict(&s) {
            Ok(v) => v.check.is_some(),
            Err(_) => true,
        };
        let dice = KeyedDice::new(self.root, me, n);
        let resolved = {
            let mut land = lock(&self.land);
            let done = outcome_typed(&s.typed, rolled.then_some(degree), &dice, Some(&mut land));
            if let Typed::Land { facts, .. } = &s.typed {
                if land.last_day.is_none() && *land != crate::land::LandStore::default() {
                    land.last_day = Some(facts.day);
                }
            }
            done
        };
        lock(&self.stage).remove(&(plan.frame.cls.clone(), me));
        let effects = match resolved {
            Ok(v) => v,
            Err(why) => {
                lock(&self.errors).push(StageError { seq: n, actor: me, class: plan.frame.cls.clone(), why });
                return;
            }
        };
        match self.id.as_str() {
            // What the primitives alone would do to the things is not what field work does to them: a
            // guided spade is not led, thrown seed is sown and not dropped, cut corn is made below. The release
            // of a plan comes after the whole job, which takes many acts: the tool and the seed stay in hand.
            LAND => out.retain(|e| {
                !matches!(
                    e,
                    ActEffect::StateChange { .. } | ActEffect::Made { .. } | ActEffect::MoveEntity { .. } | ActEffect::OwnerChange { .. } | ActEffect::Obligation { .. } | ActEffect::Drop { .. }
                )
            }),
            // The ports own fire, water and works: lit wood is a fire of its place and no burning log, and
            // laid fuel is used up. What the hands take and let go stays, and so does where a carried
            // vessel ends up, which its port leaves to the bearer. The plan of 'el.dry' ends in 'wear', and the
            // core takes a thing in the hand for that: a worn shirt dries on the body.
            ELEMENTS => {
                let (carried, dried) = (plan.frame.cls.as_str() == "el.carry_water", plan.frame.cls.as_str() == "el.dry");
                out.retain(|e| match e {
                    ActEffect::StateChange { .. } | ActEffect::Made { .. } => false,
                    ActEffect::MoveEntity { .. } => carried,
                    ActEffect::Hold { .. } => !dried,
                    _ => true,
                });
            }
            _ => {}
        }
        let l = lower_all(&effects, n, me);
        out.extend(l.act.into_iter().filter(|e| !matches!(e, ActEffect::Time { .. })));
        if !l.rest.is_empty() {
            lock(&self.residue).push(Residue { seq: n, actor: me, class: plan.frame.cls.clone(), effects: l.rest });
        }
    }

    pub fn meta(&self, cls: &ClassId) -> Option<&ClassMeta> {
        self.meta.get(cls)
    }

    /// FOOD.
    pub fn food() -> Result<MaterialFamily, String> {
        let d = crate::food::data::data();
        let rows = d
            .classes
            .iter()
            .map(|(k, c)| {
                let steps = c.steps.iter().map(|(p, r)| (p.clone(), bind_of(std::slice::from_ref(r)))).collect();
                let mut m = meta(c.skill.as_deref(), c.difficulty.as_deref(), c.work.s, met_of(&c.met), c.need.hands);
                m.traces = class_traces(&c.traces, &d.traces, |t| (t.sense.as_str(), t.fade_h))?;
                m.injury = c.fail.values().find_map(|v| v.strip_prefix("injury_")).and_then(wound_of);
                m.beast = ["eat", "drink", "sniff", "taste", "spit", "vomit"].contains(&k.as_str());
                Ok((format!("food.{k}"), steps, m, c.passive.is_some(), Vec::new()))
            })
            .collect::<Result<Vec<_>, String>>()?;
        MaterialFamily::build(FOOD, rows)
    }

    /// BODY_CARE.
    pub fn body_care() -> Result<MaterialFamily, String> {
        let d = crate::body_care::data();
        let rows = d
            .classes
            .iter()
            .map(|(k, c)| {
                let steps = c.plan.iter().map(|st| (st[0].clone(), bind_of(&st[1..]))).collect();
                let hands = u8::from(c.species == "hands") + u8::from(c.needs.iter().any(|n| n == "hands2"));
                let mut m = meta(c.skill.as_deref(), Some(&c.diff), c.work_min.0 * 60.0, met_of(&c.met), hands);
                m.traces = class_traces(&c.traces, &d.traces, |t| (t.sense.as_str(), crate::body_care::trace_hours(&t.life)))?;
                m.injury = c.fx.get("harm").and_then(|rows| rows.iter().find(|r| r.get(1).map(String::as_str) == Some("wound"))).and_then(|r| r.get(2)).and_then(|s| wound_of(s));
                m.beast = c.group == "beast" || ["any", "mouth", "tongue", "fur", "paws_or_mouth"].contains(&c.species.as_str());
                m.human = c.group != "beast";
                let atus = c.atus.parse::<u32>().ok().into_iter().collect();
                Ok((k.clone(), steps, m, c.process_always, atus))
            })
            .collect::<Result<Vec<_>, String>>()?;
        MaterialFamily::build(BODY_CARE, rows)
    }

    /// CRAFT.
    pub fn craft() -> Result<MaterialFamily, String> {
        let d = crate::craft::data();
        let rows = d
            .actions
            .classes
            .iter()
            .map(|(k, c)| {
                let steps = c.plan.iter().map(|(p, r, _)| (p.clone(), bind_of(std::slice::from_ref(r)))).collect();
                let mut m = meta(Some("craft"), Some(&c.difficulty), c.work.s.max(10.0), met_of(&c.met), c.body.hands);
                m.fine = c.body.fine;
                // s12 has no craft trace table: the sense and base lifetime of the craft engine's own traces.
                m.traces = c.trace.iter().map(|t| ClassTrace::new(t, "sight", crate::craft::TRACE_BASE_H)).collect::<Result<Vec<_>, String>>()?;
                m.injury = c.injury.as_deref().and_then(wound_of);
                m.beast = c.body.manip.iter().any(|o| o == "beak" || o == "teeth");
                Ok((format!("craft.{k}"), steps, m, c.work.passive_s > 0.0 || !c.passive_by.is_empty(), Vec::new()))
            })
            .collect::<Result<Vec<_>, String>>()?;
        MaterialFamily::build(CRAFT, rows)
    }

    /// TRADES.
    pub fn trades() -> Result<MaterialFamily, String> {
        let d = crate::trades::data();
        let rows = d
            .classes
            .iter()
            .map(|(k, c)| {
                let steps = c.plan.iter().filter(|st| st.first().is_some_and(|h| !h.starts_with('@'))).map(|st| (st[0].clone(), bind_of(&st[1..]))).collect();
                let hands = if c.needs.iter().any(|n| n == "hands2") { 2 } else { u8::from(c.needs.iter().any(|n| n == "hands1")) };
                let mut m = meta(c.skill.as_deref(), Some(&c.diff), c.work_min.0 * 60.0, met_of(&c.met), hands);
                m.traces = class_traces(&c.traces, &d.traces, |t| (t.sense.as_str(), crate::body_care::trace_hours(&t.life)))?;
                m.injury = c.fx.get("harm").and_then(|rows| rows.iter().find(|r| r.get(1).map(String::as_str) == Some("wound"))).and_then(|r| r.get(3).or(r.get(2))).and_then(|s| wound_of(s));
                let atus = c.atus.parse::<u32>().ok().into_iter().collect();
                Ok((k.clone(), steps, m, c.process_always, atus))
            })
            .collect::<Result<Vec<_>, String>>()?;
        MaterialFamily::build(TRADES, rows)
    }

    /// ELEMENTS.
    pub fn elements() -> Result<MaterialFamily, String> {
        Self::elements_of(crate::elements::data())
    }

    /// The elements adapter of a set of tables. The generic path lays the traces of the full grade; the
    /// typed engine lays those of every grade, so the keys and senses of all of them are checked here.
    fn elements_of(d: &crate::elements::data::ElData) -> Result<MaterialFamily, String> {
        let rows = d
            .classes
            .iter()
            .map(|(k, c)| {
                let steps = c
                    .plan
                    .iter()
                    .map(|s| {
                        let pairs: Vec<(Role, Role)> = s.roles.iter().filter_map(|(a, b)| Some((role(a)?, role(b)?))).collect();
                        (s.p.clone(), if pairs.is_empty() { StepBind::AllKnown } else { StepBind::Explicit(pairs) })
                    })
                    .collect();
                let w = &d.world.work[&c.work];
                let secs = w.base.or_else(|| w.default.as_ref().and_then(|x| w.by.get(x)).and_then(|b| if let crate::elements::data::ByVal::Secs(s) = b { Some(*s) } else { None })).unwrap_or(60.0);
                let mut m = meta(c.skill.as_deref(), Some(&c.difficulty), secs, met_of(&c.met.0), c.species.hands);
                let laid = |keys: Option<&Vec<String>>| class_traces(keys.into_iter().flatten(), &d.world.traces, |t| (t.sense.as_str(), t.fade_h)).map_err(|e| format!("{k}: {e}"));
                for keys in c.traces.values() {
                    laid(Some(keys))?;
                }
                m.traces = laid(c.traces.get("full"))?;
                m.injury = c.injury.as_deref().and_then(wound_of);
                m.beast = c.species.beast_ok;
                Ok((k.clone(), steps, m, c.process, Vec::new()))
            })
            .collect::<Result<Vec<_>, String>>()?;
        MaterialFamily::build(ELEMENTS, rows)
    }

    /// LAND_ANIMALS.
    pub fn land() -> Result<MaterialFamily, String> {
        let d = crate::land::data();
        let rows = d
            .classes
            .iter()
            .map(|(k, c)| {
                let steps = c.plan.iter().filter(|(p, _, _)| p != "delegate").map(|(p, r, _)| (p.clone(), bind_of(r))).collect();
                let secs = match c.unit.as_str() {
                    "job" => c.job_min.or_else(|| c.tools.iter().find_map(|t| t.job_min)).unwrap_or(10.0) * 60.0,
                    _ => 3600.0,
                };
                let met = c.tools.first().and_then(|t| t.met).or(c.met);
                let mut m = meta(c.skill.as_deref(), c.difficulty.as_deref(), secs, met, c.body.hands);
                m.fine = c.body.fine;
                m.traces = class_traces(&c.traces, &d.traces.kinds, |t| (t.sense.as_str(), t.hours))?;
                m.injury = c.harm.as_ref().and_then(|h| wound_of(&format!("{}_{}", h.key, h.part)));
                m.beast = c.actor == "animal";
                m.human = c.actor == "human";
                Ok((format!("land.{k}"), steps, m, c.unit == "h", Vec::new()))
            })
            .collect::<Result<Vec<_>, String>>()?;
        MaterialFamily::build(LAND, rows)
    }

    /// All six families.
    pub fn all() -> Result<Vec<MaterialFamily>, String> {
        Ok(vec![MaterialFamily::food()?, MaterialFamily::body_care()?, MaterialFamily::craft()?, MaterialFamily::trades()?, MaterialFamily::elements()?, MaterialFamily::land()?])
    }
}

/// The degree a land act goes on with: the store holds the actor's work of the same class on the same patient,
/// and s12 3.6.2 run_step rolls once for the whole of it. None for a new work, or one without a check.
fn kept_land_degree(t: &Typed, land: &crate::land::LandStore) -> Option<Degree> {
    let Typed::Land { frame, facts, .. } = t else { return None };
    let going = land.procs.get(&facts.actor.id)?;
    let r = crate::land::judge(frame, facts, land).ok()?;
    if going.cls != r.class || going.patient != r.patient {
        return None;
    }
    going.degree.and_then(Degree::from_value)
}

fn is_beast(f: &Facts) -> bool {
    f.species.hands == 0 && !f.species.speech
}

impl ActFamily for MaterialFamily {
    fn id(&self) -> FamilyId {
        self.id.clone()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.classes
    }
    fn judge_extra(&self, plan: &Plan, facts: &Facts, core: &ActRuling) -> Option<ActRuling> {
        let m = self.meta.get(&plan.frame.cls)?;
        if !core.ok {
            return None;
        }
        // The steps do not read every role (food.knead: the instrument). A name that resolved to nothing
        // is not seen and never replaced (s11 PY-BUG-4), whichever role it was given for.
        if let Some(u) = plan.frame.unbound.iter().find(|u| u.role.is_none_or(Role::takes_entity)) {
            return Some(ActRuling::refuse(RefuseReason::ThingNotSeen, u.role));
        }
        if let Some(s) = self.find_staged(plan, facts) {
            return Some(match self.typed_verdict(&s) {
                Err(e) => ActRuling { attempt: e.attempted, ..ActRuling::refuse(e.reason(), None) },
                Ok(v) => {
                    let mut r = core.clone();
                    match v.check {
                        Some(c) => {
                            r.skill = Some(c.skill);
                            r.difficulty = c.difficulty;
                        }
                        None => {
                            r.skill = None;
                            r.difficulty = Difficulty::Average;
                        }
                    }
                    r
                }
            });
        }
        let beast = is_beast(facts);
        if (beast && !m.beast) || (!beast && !m.human) {
            return Some(ActRuling::refuse(RefuseReason::SpeciesCannot, None));
        }
        if m.hands > 0 && !beast && facts.species.hands < m.hands.min(2) {
            return Some(ActRuling::refuse(RefuseReason::BodyNoHands, None));
        }
        if m.fine && !beast && !facts.species.fine {
            return Some(ActRuling::refuse(RefuseReason::SpeciesCannot, None));
        }
        let mut r = core.clone();
        if let Some(s) = m.skill {
            r.skill = Some(s);
            r.difficulty = m.difficulty;
        }
        Some(r)
    }
    /// LAND_ANIMALS judges a staged act itself: its steps are written for a plot ("control the plough", "deform
    /// the ground"), and neither the plot nor a guided plough is a thing whose props the core primitives could
    /// ask for. The land engine has judged tools, light, ground and crop on typed facts. ELEMENTS does too: the
    /// water drawn and poured and the fire fanned or put out are no things of the facts either. Of the hands the
    /// engines know only how many the species has and, for work with bare hands, that one is free; hurt and
    /// lost hands are checked by the core ('judge_family_plan') for the classes that use hands ('uses_hands').
    fn judges_alone(&self, plan: &Plan, facts: &Facts) -> bool {
        matches!(self.id.as_str(), LAND | ELEMENTS) && self.find_staged(plan, facts).is_some()
    }
    /// The hands count of the class in its table (s12 3.5.1: `el.dry` and `el.extinguish` have 0). Their plans
    /// still list steps of the hands, which 'plan_bound' keeps only when they apply.
    fn uses_hands(&self, plan: &Plan) -> bool {
        self.meta.get(&plan.frame.cls).is_none_or(|m| m.hands > 0)
    }
    /// LAND_ANIMALS: a staged act that goes on with the actor's work has the degree of that work, so what is
    /// reported is what the land engine does.
    fn kept_degree(&self, plan: &Plan, facts: &Facts) -> Option<Degree> {
        let s = self.find_staged(plan, facts)?;
        kept_land_degree(&s.typed, &lock(&self.land))
    }
    fn cost_extra(&self, plan: &Plan, facts: &Facts, base_s: f64) -> f64 {
        let Some(m) = self.meta.get(&plan.frame.cls) else { return base_s };
        if let Some(s) = self.find_staged(plan, facts) {
            if let Ok(TypedVerdict { seconds: Some(x), .. }) = self.typed_verdict(&s) {
                if x.is_finite() && x >= 0.0 {
                    return x;
                }
            }
        }
        if m.seconds > 0.0 {
            // s06 3.23: the manual factor slows hand work only, never a class that uses no hands.
            let manual = if m.hands > 0 { facts.manual_factor() } else { 1.0 };
            m.seconds * manual / facts.tempo()
        } else {
            base_s
        }
    }
    fn met_extra(&self, plan: &Plan, facts: &Facts, base: Option<f64>) -> Option<f64> {
        if let Some(s) = self.find_staged(plan, facts) {
            if let Ok(TypedVerdict { met: Some(x), .. }) = self.typed_verdict(&s) {
                return Some(x);
            }
        }
        self.meta.get(&plan.frame.cls).and_then(|m| m.met).or(base)
    }
    fn difficulty_shift(&self, plan: &Plan, facts: &Facts) -> i8 {
        let Some(m) = self.meta.get(&plan.frame.cls) else { return 0 };
        if self.find_staged(plan, facts).is_some() {
            return 0;
        }
        if m.skill.is_none() {
            return 0;
        }
        let b = &facts.body;
        let mut s = 0i8;
        if !facts.place.lux_ok {
            s += if m.fine { 2 } else { 1 };
        }
        if b.cold_hands && m.hands > 0 {
            s += 1;
        }
        if b.tired >= 3 {
            s += 1;
        }
        if b.hurt_hands && m.hands > 0 {
            s += 1;
        }
        if self.id.as_str() == ELEMENTS && !facts.place.indoors && (facts.place.rain || facts.place.wind) {
            s += 1;
        }
        s
    }
    /// LAND_ANIMALS keeps its land store (plots, herds, traps, the last ticked day) in the world
    /// state: NULL while it is empty, so a world that never used the land saves as before. The
    /// other families keep nothing. An encode failure (a non-finite number in the store) is a
    /// fault and gives None, so the store keeps the state it had.
    fn state(&self) -> Option<we_contracts::simple::SimpleValue> {
        if self.id.as_str() != LAND {
            return None;
        }
        if let Some(raw) = lock(&self.undecoded).clone() {
            return Some(raw);
        }
        let land = lock(&self.land);
        if *land == crate::land::LandStore::default() {
            return Some(we_contracts::simple::SimpleValue::NULL);
        }
        match we_contracts::simple::SimpleValue::of(&*land) {
            Ok(v) => Some(v),
            Err(e) => {
                *lock(&self.state_fault) = Some(format!("{}: land store does not encode: {e}", self.id));
                None
            }
        }
    }
    /// LAND_ANIMALS: the stored land store (NULL = empty). A stored state that does not decode
    /// is a fault: the adapter gives the stored value back unchanged, and until a state that decodes
    /// is loaded it stages no act ('stage') and ticks no day ('daily') (DECISIONS 48).
    fn load_state(&self, state: &we_contracts::simple::SimpleValue) {
        if self.id.as_str() != LAND {
            return;
        }
        *lock(&self.undecoded) = None;
        if state.is_null() {
            *lock(&self.land) = crate::land::LandStore::default();
            return;
        }
        match serde_json::from_value::<crate::land::LandStore>(state.get().clone()) {
            Ok(st) => *lock(&self.land) = st,
            Err(e) => {
                *lock(&self.land) = crate::land::LandStore::default();
                *lock(&self.undecoded) = Some(state.clone());
                *lock(&self.state_fault) = Some(format!("{}: stored land store does not decode: {e}", self.id));
            }
        }
    }
    /// LAND_ANIMALS: the land tick up to the day ('daily_to'), with the day weather of the world
    /// and the hour of 'ctx.now'. An empty store has nothing to tick and stays empty (its
    /// state NULL), so a world that never used the land saves as before; its first tick is that of the
    /// day after its first act. A stored state that did not decode is not ticked either: the store
    /// here is not the world's.
    fn daily(&self, ctx: &we_acts::DailyCtx<'_>) {
        if self.id.as_str() != LAND || lock(&self.undecoded).is_some() || self.land_is_empty() {
            return;
        }
        let weather = |p: &we_contracts::actions::TargetRef, d: i64| {
            ctx.world.weather(p, d).map(|w| crate::land::DayWeather { t_c: w.t_c, rain_mm: w.rain_mm, density: w.density })
        };
        let now_h = ctx.now.minute().0 as f64 / 60.0;
        self.daily_to(ctx.day, &weather, now_h);
    }
    fn outcome_extra(&self, plan: &Plan, degree: Degree, facts: &Facts, actor: ActorId, n: u64, out: &mut Vec<ActEffect>) {
        let Some(m) = self.meta.get(&plan.frame.cls) else { return };
        if let Some(s) = self.staged(&plan.frame.cls, actor) {
            self.staged_outcome(plan, degree, s, n, out);
            return;
        }
        if degree.value() >= 1 {
            for t in &m.traces {
                out.push(ActEffect::Trace { place: facts.place.id, kind: trace_kind(t.key.as_str()), key: t.key.clone(), channel: t.channel, by: actor, life: t.life });
            }
        }
        if degree.value() <= -3 && !out.iter().any(|e| matches!(e, ActEffect::Wound { .. })) {
            if let Some((kind, site)) = m.injury {
                out.push(ActEffect::Wound { who: actor, by: actor, n, kind, site, severity: Severity::Minor });
            }
        }
    }
}

/// [NEW] Lower a family effect to the act pipeline's effect where one exists (time, wounds, traces,
/// states); the rest (made things with food state, needs, symbolic deltas, port calls) are routed by
/// the world to their owners directly.
pub fn lower(e: &MatEffect, n: u64, by: we_core::id::ActorId) -> Option<ActEffect> {
    use we_contracts::actions::TargetRef;
    match e {
        MatEffect::Time { who, seconds } => Some(ActEffect::Time { who: *who, seconds: *seconds }),
        MatEffect::Wound { who: TargetRef::Actor(a), kind, part, sev, .. } => {
            let (k, site) = wound_of(&format!("{kind}_{part}"))?;
            Some(ActEffect::Wound { who: *a, by, n, kind: k, site, severity: if *sev >= 2 { Severity::Moderate } else { Severity::Minor } })
        }
        MatEffect::Trace { place, kind, sense, fade_h, by } => {
            let pid: Option<PlaceId> = match place {
                Some(TargetRef::Place(p)) => Some(*p),
                _ => None,
            };
            // A key that is no TraceKey stays residue (the world routes it), it is not coarsened.
            let key = TraceKey::new(kind.as_str()).ok()?;
            Some(ActEffect::Trace { place: pid, kind: trace_kind(kind), key, channel: channel_of(*sense), by: *by, life: life_of_hours(*fade_h) })
        }
        MatEffect::State { entity, key, value } if key == "state" => {
            let to = we_contracts::keys::StateKey::new(value.as_str()).ok()?;
            Some(ActEffect::StateChange { entity: entity.clone(), from: None, to })
        }
        _ => None,
    }
}

/// [NEW] What lowering one family effect gave: pipeline effects (possibly several, for a deferred
/// process whose landed effects lower too) and the residue the world must route itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lowered {
    pub act: Vec<ActEffect>,
    pub rest: Vec<MatEffect>,
}

/// [NEW] Lower a whole family outcome. 'n' is the act sequence number (MadeKey.n, wound n), 'by'
/// the actor (maker of made things without an owner). Beyond 'lower', this lowers:
/// - Made -> ActEffect::Made (key {n, k} with k the made-thing index in this outcome, spec key,
///   inputs, place when 'at' is a place); the mass, count, notes and food state of the made thing
///   are not carried by ActEffect::Made, so the MatEffect::Made is kept in 'rest' as well so that
///   the world can attach them to the item it creates under the same MadeKey;
/// - Perceived -> ActEffect::Learn { about: Topic("<sense>:<tag>") };
/// - Process { then } is kept in 'rest' (its effects land later; the world lowers them then).
///
/// Everything 'lower' handles goes only to 'act'; any other variant goes only to 'rest'.
pub fn lower_all(effects: &[MatEffect], n: u64, by: we_core::id::ActorId) -> Lowered {
    use we_contracts::actions::TargetRef;
    let mut out = Lowered::default();
    let mut k: u32 = 0;
    for e in effects {
        match e {
            MatEffect::Made(m) => {
                if let Ok(kind) = we_contracts::keys::SpecKey::new(m.spec.as_str()) {
                    let at = match &m.at {
                        Some(TargetRef::Place(p)) => Some(*p),
                        _ => None,
                    };
                    out.act.push(ActEffect::Made { key: we_acts::MadeKey { n, k }, kind, from: m.from.clone(), by: m.owner.unwrap_or(by), at });
                    k += 1;
                }
                out.rest.push(e.clone());
            }
            MatEffect::Perceived { who, channel, tag } => {
                out.act.push(ActEffect::Learn { who: *who, about: we_acts::outcome::KnowRef::Topic(format!("{}:{tag}", channel.key())) });
            }
            _ => match lower(e, n, by) {
                Some(a) => out.act.push(a),
                None => out.rest.push(e.clone()),
            },
        }
    }
    out
}

/// Register all six families and load the merged catalogue (duplicate class ids are an error).
pub fn catalog(fams: &[MaterialFamily]) -> Result<we_acts::ActsCatalog, we_acts::CatalogError> {
    let data: Vec<we_acts::FamilyData> = fams.iter().map(|f| we_acts::system::family_data(f)).collect();
    we_acts::ActsCatalog::load(&we_acts::CoreData::embedded(), &data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_acts::Families;

    #[test]
    fn all_six_register_and_load_without_duplicates() {
        let fams = MaterialFamily::all().unwrap();
        let mut reg = Families::new();
        for f in &fams {
            reg.register(f).unwrap();
        }
        let cat = catalog(&fams).unwrap();
        let total: usize = fams.iter().map(|f| f.classes().len()).sum();
        assert!(total > 300, "{total}");
        for f in &fams {
            for c in f.classes() {
                assert!(cat.class(&c.id).is_some(), "{} missing", c.id);
            }
        }
    }

    #[test]
    fn lower_all_routes_made_and_perceived() {
        use we_contracts::actions::TargetRef;
        use we_core::id::{ActorId, ItemId, PersonId};
        let me = ActorId::Person(PersonId(1));
        let mut m = MadeThing::new("bread", 0.5);
        m.at = Some(TargetRef::Place(PlaceId(4)));
        m.from = vec![TargetRef::Item(ItemId(9))];
        let effs = vec![
            MatEffect::Time { who: me, seconds: 60.0 },
            MatEffect::Made(m.clone()),
            MatEffect::Made(MadeThing::new("crumbs", 0.01)),
            MatEffect::Perceived { who: me, channel: Sense::Smell, tag: "burnt".into() },
            MatEffect::Need { who: TargetRef::Actor(me), need: NeedKind::Kcal, delta: -10.0 },
        ];
        let l = lower_all(&effs, 7, me);
        assert!(matches!(l.act[0], ActEffect::Time { .. }));
        assert!(matches!(&l.act[1], ActEffect::Made { key, at: Some(PlaceId(4)), from, by, .. } if key.n == 7 && key.k == 0 && from.len() == 1 && *by == me));
        assert!(matches!(&l.act[2], ActEffect::Made { key, at: None, .. } if key.k == 1));
        assert!(matches!(&l.act[3], ActEffect::Learn { about: we_acts::outcome::KnowRef::Topic(t), .. } if t == "smell:burnt"));
        // made things stay in rest for their mass/food state; the need is not lowerable
        assert_eq!(l.rest.len(), 3);
        assert_eq!(l.act.len(), 4);
        assert_eq!(lower_all(&effs, 7, me), l);
    }

    fn person(n: u64) -> we_core::id::ActorId {
        we_core::id::ActorId::Person(we_core::id::PersonId(n))
    }

    fn cook_family() -> (MaterialFamily, Plan) {
        let fam = MaterialFamily::food().unwrap();
        let cls = we_contracts::keys::ClassId::new("food.cut").unwrap();
        let m = fam.meta.get(&cls).unwrap();
        assert!(m.injury.is_some() && !m.traces.is_empty(), "food.cut must have traces and an injury");
        let plan = Plan { frame: we_contracts::acts::ActFrame { cls, lemma: None, roles: BTreeMap::new(), unbound: vec![], source: we_contracts::scales::FrameSource::Free }, steps: vec![] };
        (fam, plan)
    }

    #[test]
    fn generic_traces_name_the_actor_without_a_myself_entity() {
        // ACTS-2: world-style facts carry no Myself entity and the core outcome may be empty.
        let (fam, plan) = cook_family();
        let facts = we_acts::human_facts();
        let mut out = Vec::new();
        fam.outcome_extra(&plan, Degree::Great, &facts, person(7), 1, &mut out);
        let traces: Vec<_> = out.iter().filter_map(|e| if let ActEffect::Trace { by, .. } = e { Some(*by) } else { None }).collect();
        assert!(!traces.is_empty(), "{out:?}");
        assert!(traces.iter().all(|b| *b == person(7)), "{out:?}");
        // REQ-TRACEKEY: each generic trace carries the class's exact key.
        let laid: Vec<_> = out.iter().filter_map(|e| if let ActEffect::Trace { key, kind, .. } = e { Some((key.as_str(), *kind)) } else { None }).collect();
        assert_eq!(laid, [("offcuts", TraceKind::Shavings)], "{out:?}");
    }

    /// (key, channel, life) of the traces a class leaves on the generic path.
    fn generic_traces(fam: &MaterialFamily, cls: &str) -> Vec<(String, Channel, Option<Span>)> {
        let cls = ClassId::new(cls).unwrap();
        assert!(fam.meta(&cls).is_some(), "{cls}");
        let plan = Plan { frame: we_contracts::acts::ActFrame { cls, lemma: None, roles: BTreeMap::new(), unbound: vec![], source: we_contracts::scales::FrameSource::Free }, steps: vec![] };
        let mut out = Vec::new();
        fam.outcome_extra(&plan, Degree::Success, &we_acts::human_facts(), person(7), 1, &mut out);
        out.into_iter().filter_map(|e| if let ActEffect::Trace { key, channel, life, .. } = e { Some((key.as_str().to_string(), channel, life)) } else { None }).collect()
    }

    #[test]
    fn generic_traces_keep_the_sense_and_lifetime_of_their_table() {
        let t = |k: &str, c: Channel, h: i64| (k.to_string(), c, Some(Span::hours(h)));
        let el = MaterialFamily::elements().unwrap();
        assert_eq!(generic_traces(&el, "el.boil"), [("steam_smell".to_string(), Channel::Smell, Some(Span(900_000)))]);
        assert_eq!(generic_traces(&el, "el.dig_ditch"), [t("ditch", Channel::Sight, 8760), t("spoil_heap", Channel::Sight, 2160), t("footprints", Channel::Sight, 24)]);
        let land = MaterialFamily::land().unwrap();
        assert_eq!(generic_traces(&land, "land.plow"), [t("furrow", Channel::Sight, 2000), t("prints_man", Channel::Sight, 36)]);
        // The coarse kinds of these two are Blood and Debris, but the table says they are smelled.
        assert_eq!(generic_traces(&land, "land.butcher"), [t("blood", Channel::Smell, 72), t("offal", Channel::Smell, 96)]);
        let food = MaterialFamily::food().unwrap();
        assert_eq!(generic_traces(&food, "food.vomit"), [t("vomit", Channel::Smell, 48)]);
        assert_eq!(generic_traces(&food, "food.cut"), [t("offcuts", Channel::Sight, 48)]);
        assert_eq!(generic_traces(&MaterialFamily::craft().unwrap(), "craft.saw"), [t("sawdust", Channel::Sight, 24)]);
        // These two tables give the lifetime as a word ("hours" = 6 h, "weeks" = 336 h).
        let body_care = MaterialFamily::body_care().unwrap();
        assert_eq!(generic_traces(&body_care, "body_care.launder"), [t("wet_patch", Channel::Sight, 6), t("dirty_water", Channel::Sight, 6), t("soap_smell", Channel::Smell, 6)]);
        let trades = MaterialFamily::trades().unwrap();
        assert_eq!(generic_traces(&trades, "tr.blast_rock"), [t("rock_chips", Channel::Sight, 336), t("blast_smoke", Channel::Smell, 6)]);
    }

    #[test]
    fn a_bad_trace_row_fails_the_family_build() {
        assert!(ClassTrace::new("offcuts", "see", 1.0).is_ok());
        assert!(ClassTrace::new("Bad Key", "see", 1.0).is_err());
        assert!(ClassTrace::new("offcuts", "taste", 1.0).is_err());
        assert_eq!(ClassTrace::new("offcuts", "see", f64::INFINITY).unwrap().life, None);
        let table: BTreeMap<String, f64> = [("offcuts".to_string(), 2.0)].into();
        let known = "offcuts".to_string();
        let unknown = "peelings".to_string();
        assert_eq!(class_traces([&known], &table, |h| ("sight", *h)).unwrap(), [ClassTrace::new("offcuts", "sight", 2.0).unwrap()]);
        assert!(class_traces([&known, &unknown], &table, |h| ("sight", *h)).is_err());
    }

    #[test]
    fn a_bad_trace_of_a_lesser_grade_fails_the_elements_build() {
        // burnt_smell is left by no full grade, so the generic path never lays it.
        let good = crate::elements::data();
        assert!(good.classes.values().all(|c| !c.traces.get("full").is_some_and(|ts| ts.iter().any(|t| t == "burnt_smell"))));
        assert!(MaterialFamily::elements_of(good).is_ok());
        let mut d = good.clone();
        d.world.traces.get_mut("burnt_smell").unwrap().sense = "smel".into();
        let e = MaterialFamily::elements_of(&d).unwrap_err();
        assert!(e.contains("trace burnt_smell: unknown sense \"smel\""), "{e}");
        d.world.traces.remove("burnt_smell");
        let e = MaterialFamily::elements_of(&d).unwrap_err();
        assert!(e.contains("trace burnt_smell: not in the family's trace table"), "{e}");
    }

    #[test]
    fn a_food_trace_row_without_a_sense_is_refused() {
        // s12 3.1 TraceDef: the sense is required, a missing one is not taken as "seen".
        use crate::food::data::{FoodData, CLASSES_JSON, FOODS_JSON, SPOIL_JSON, TOOLS_JSON};
        let mut classes: serde_json::Value = serde_json::from_str(CLASSES_JSON).unwrap();
        assert!(FoodData::parse(FOODS_JSON, TOOLS_JSON, &classes.to_string(), SPOIL_JSON).is_ok());
        assert!(classes["traces"]["stew_smell"].as_object_mut().unwrap().remove("sense").is_some());
        let err = FoodData::parse(FOODS_JSON, TOOLS_JSON, &classes.to_string(), SPOIL_JSON).unwrap_err();
        assert!(err.contains("sense"), "{err}");
    }

    #[test]
    fn the_manual_factor_slows_only_classes_that_use_hands() {
        // s06 3.23: clumsy hands (panic, cold) slow hand work, not running from a fire.
        let secs = |fam: &MaterialFamily, cls: &str, manual: f64| {
            let cls = ClassId::new(cls).unwrap();
            let hands = fam.meta(&cls).unwrap().hands;
            let plan = Plan { frame: we_contracts::acts::ActFrame { cls, lemma: None, roles: BTreeMap::new(), unbound: vec![], source: we_contracts::scales::FrameSource::Free }, steps: vec![] };
            let mut facts = we_acts::human_facts();
            facts.body.manual = manual;
            (hands, fam.cost_extra(&plan, &facts, 1.0))
        };
        let el = MaterialFamily::elements().unwrap();
        let land = MaterialFamily::land().unwrap();
        for (fam, cls, want) in [(&el, "el.flee_fire", 60.0), (&land, "land.herd", 3600.0)] {
            assert_eq!(secs(fam, cls, 1.0), (0, want), "{cls}");
            assert_eq!(secs(fam, cls, 3.0), (0, want), "{cls}");
        }
        // land.milk: two hands, a job of 8 minutes.
        assert_eq!(secs(&land, "land.milk", 1.0), (2, 480.0));
        assert_eq!(secs(&land, "land.milk", 3.0), (2, 1440.0));
    }

    #[test]
    fn a_core_wound_on_the_patient_does_not_make_the_patient_the_actor() {
        // spec-acts ACTS-2: the core wound names its victim; the family lays its traces for the actor.
        let (fam, plan) = cook_family();
        let facts = we_acts::human_facts();
        let wound = ActEffect::Wound { who: person(9), by: person(7), n: 3, kind: ActWound::Cut, site: WoundSite::Body, severity: Severity::Minor };
        let mut out = vec![wound.clone()];
        fam.outcome_extra(&plan, Degree::Great, &facts, person(7), 3, &mut out);
        let traces: Vec<_> = out.iter().filter_map(|e| if let ActEffect::Trace { by, .. } = e { Some(*by) } else { None }).collect();
        assert!(!traces.is_empty() && traces.iter().all(|b| *b == person(7)), "{out:?}");
        // On a fumble the patient's wound stands and no second wound is laid on anyone.
        let mut out = vec![wound.clone()];
        fam.outcome_extra(&plan, Degree::Fumble, &facts, person(7), 3, &mut out);
        assert_eq!(out.iter().filter(|e| matches!(e, ActEffect::Wound { .. })).count(), 1, "{out:?}");
        assert_eq!(out[0], wound);
    }

    #[test]
    fn generic_mishap_wound_hits_the_actor_with_the_act_number() {
        let (fam, plan) = cook_family();
        let facts = we_acts::human_facts();
        let (kind, site) = fam.meta(&plan.frame.cls).unwrap().injury.unwrap();
        let wound = ActEffect::Wound { who: person(7), by: person(7), n: 12, kind, site, severity: Severity::Minor };
        // No core effect and no Myself entity: the wound is still the actor's, under the number of his act.
        let mut out = Vec::new();
        fam.outcome_extra(&plan, Degree::Fumble, &facts, person(7), 12, &mut out);
        assert_eq!(out, vec![wound.clone()]);
        // A core effect that is no wound does not stand in for it.
        let key = we_acts::MadeKey { n: 12, k: 0 };
        let made = ActEffect::Made { key, kind: we_contracts::keys::SpecKey::new("offcuts").unwrap(), from: vec![], by: person(7), at: None };
        let mut out = vec![made.clone()];
        fam.outcome_extra(&plan, Degree::Fumble, &facts, person(7), 12, &mut out);
        assert_eq!(out, vec![made, wound]);
    }

    /// A roller that counts its rolls and gives the degree set last.
    struct Counted {
        degree: std::cell::Cell<Degree>,
        rolls: std::cell::Cell<u32>,
    }
    impl we_acts::SkillPort for Counted {
        fn roll(&self, _: &we_acts::RollSpec) -> we_acts::Rolled {
            self.rolls.set(self.rolls.get() + 1);
            we_acts::Rolled::Degree(self.degree.get())
        }
    }

    const FIELD: we_contracts::actions::TargetRef = we_contracts::actions::TargetRef::Place(PlaceId(7));

    /// A staged land act of person 7 on the field on a day, with one thing in his hand.
    fn field_act(class: &str, held: Option<crate::land::LaItem>, day: i64) -> Typed {
        use crate::land::{LaActor, LaFacts, LaFrame, LaPlace};
        let mut facts = LaFacts::new(LaActor::human(person(7)), LaPlace::field(FIELD));
        facts.held.extend(held);
        facts.day = day;
        Typed::Land { frame: LaFrame::new(class), facts, seconds: Some(3600.0) }
    }

    /// Two steps of one field work through the act pipeline, the second with a roller that would give a
    /// failure. The thing 'spec' is in the hand and named in 'role'. Returns the two reports, the land store
    /// after each and the number of rolls.
    fn two_steps(class: &str, spec: &str, kg: f64, role: Role, tilled: f64) -> (Vec<(we_acts::AttemptReport, crate::land::LandStore)>, u32) {
        use we_acts::{ActsStore, AttemptCtx, JudgeRules};
        use we_contracts::acts::{ActFrame, EntityFacts, RoleFill};
        use we_contracts::actions::TargetRef;
        use we_contracts::scales::{EntityKind, FrameSource};
        let fam = MaterialFamily::land().unwrap();
        let cat = catalog(std::slice::from_ref(&fam)).unwrap();
        let mut reg = Families::new();
        reg.register(&fam).unwrap();
        let thing = TargetRef::Item(we_core::id::ItemId(1));
        let facts = we_acts::human_facts().with_entity(thing.clone(), EntityFacts { held: true, ..we_acts::entity(EntityKind::Thing, &["grabbable"]) });
        let cls = ClassId::new(format!("land.{class}")).unwrap();
        let frame = ActFrame { cls: cls.clone(), lemma: None, roles: [(role, RoleFill::Entity(thing.clone()))].into_iter().collect(), unbound: vec![], source: FrameSource::Free };
        let roller = Counted { degree: std::cell::Cell::new(Degree::Great), rolls: std::cell::Cell::new(0) };
        let ctx = AttemptCtx { cat: &cat, families: &reg, rules: JudgeRules::default(), now: we_core::time::Instant::at_minute(10), step_s: None, roller: &roller, observers: &[] };
        let mut store = ActsStore::new();
        fam.with_land(|l| l.plot(&FIELD).tilled = tilled);
        store.family_state.insert(fam.id(), fam.state().unwrap());
        let mut ids = we_core::id::IdAlloc::default();
        let mut steps = Vec::new();
        for degree in [Degree::Great, Degree::from_value(-2).unwrap()] {
            roller.degree.set(degree);
            fam.stage(&cls, field_act(class, Some(crate::land::LaItem::new(thing.clone(), spec, kg)), 0)).unwrap();
            let rep = store.attempt(&ctx, &mut ids, person(7), &facts, &frame);
            assert!(rep.ledger.ok, "{class}: {:?}", rep.ledger);
            steps.push((rep, serde_json::from_value(store.family_state[&fam.id()].get().clone()).unwrap()));
        }
        (steps, roller.rolls.get())
    }

    /// The release of a land plan comes after the whole job (s12 3.6.2 run_step drops nothing): the spade and
    /// the rest of the seed stay in the hand for the next step.
    #[test]
    fn a_land_step_leaves_the_tool_and_the_seed_in_the_hand() {
        for (class, spec, kg, role, tilled) in [("plow", "spade", 2.0, Role::Instrument, 0.0), ("sow", "wheat", 50.0, Role::Material, 1.0)] {
            for (rep, _) in two_steps(class, spec, kg, role, tilled).0 {
                assert!(!rep.effects.iter().any(|e| matches!(e, ActEffect::Drop { .. })), "{class}: {:?}", rep.effects);
            }
        }
    }

    /// s12 3.6.2 run_step: the check is rolled once per work. The next step of the same work makes no roll and
    /// reports the degree the land engine works with.
    #[test]
    fn a_continued_land_work_keeps_its_degree() {
        let (steps, rolls) = two_steps("plow", "spade", 2.0, Role::Instrument, 0.0);
        assert_eq!(rolls, 1);
        let tilled: Vec<f64> = steps.iter().map(|(_, l)| l.plots[&FIELD].tilled).collect();
        assert!(tilled[0] > 0.0 && (tilled[1] - 2.0 * tilled[0]).abs() < 1e-9, "{tilled:?}");
        for (rep, land) in &steps {
            assert!(rep.observation.done, "{:?}", rep.observation);
            assert_eq!(rep.ledger.degree, Some(Degree::Great));
            assert_eq!(land.procs[&person(7)].degree, Some(Degree::Great.value()));
        }
    }

    /// The first act that writes to the land store dates it, so a gap right after it is caught up in full; an
    /// act that wrote nothing leaves the store empty.
    #[test]
    fn the_first_land_act_dates_the_store() {
        let fam = MaterialFamily::land().unwrap();
        let cls = ClassId::new("land.plow").unwrap();
        let plan = Plan { frame: we_contracts::acts::ActFrame { cls: cls.clone(), lemma: None, roles: BTreeMap::new(), unbound: vec![], source: we_contracts::scales::FrameSource::Free }, steps: vec![] };
        let plow = |class: &str, held: Option<crate::land::LaItem>| {
            fam.stage(&cls, field_act(class, held, 5)).unwrap();
            fam.outcome_extra(&plan, Degree::Great, &we_acts::human_facts(), person(7), 1, &mut Vec::new());
        };
        // Nothing to reap: the engine refuses.
        plow("reap", None);
        assert!(fam.land_is_empty(), "{:?}", fam.land_store());
        plow("plow", Some(crate::land::LaItem::new(we_contracts::actions::TargetRef::Item(we_core::id::ItemId(1)), "spade", 2.0)));
        assert_eq!(fam.land_store().last_day, Some(5));
        let weather = |_: &we_contracts::actions::TargetRef, _: i64| Some(crate::land::DayWeather { t_c: 15.0, rain_mm: 1.0, density: BTreeMap::new() });
        assert_eq!(fam.daily_to(105, &weather, 2520.0), 100);
        assert_eq!(fam.land_store().last_day, Some(105));
    }

    #[test]
    fn generic_cut_through_the_pipeline_names_the_actor() {
        use we_acts::{ActsStore, AttemptCtx, FixedRoller, JudgeRules, Rolled};
        use we_contracts::acts::{EntityFacts, RoleFill};
        use we_contracts::actions::TargetRef;
        use we_contracts::scales::{EntityKind, Role};
        let fams = MaterialFamily::all().unwrap();
        let cat = catalog(&fams).unwrap();
        let mut reg = Families::new();
        for f in &fams {
            reg.register(f).unwrap();
        }
        let roller = FixedRoller(Rolled::Degree(Degree::Great));
        let ctx = AttemptCtx { cat: &cat, families: &reg, rules: JudgeRules::default(), now: we_core::time::Instant::at_minute(10), step_s: None, roller: &roller, observers: &[] };
        let thing = |props: &[&str], held: bool| EntityFacts {
            kind: EntityKind::Thing,
            words: vec![],
            props: props.iter().map(|p| we_contracts::keys::PropKey::new(*p).unwrap()).collect(),
            reach: true,
            held,
            mass_kg: Some(1.0),
            owner: None,
            state: None,
            mine: true,
            item_kind: None,
        };
        let meat = TargetRef::Item(we_core::id::ItemId(1));
        let knife = TargetRef::Item(we_core::id::ItemId(2));
        let mut facts = we_acts::human_facts().with_entity(meat.clone(), thing(&["grabbable", "cuttable", "edible"], false)).with_entity(knife.clone(), thing(&["grabbable", "sharp"], true));
        facts.place.id = Some(PlaceId(3));
        let frame = we_contracts::acts::ActFrame { cls: we_contracts::keys::ClassId::new("food.cut").unwrap(), lemma: None, roles: [(Role::Patient, RoleFill::Entity(meat)), (Role::Instrument, RoleFill::Entity(knife))].into_iter().collect(), unbound: vec![], source: we_contracts::scales::FrameSource::Free };
        let mut store = ActsStore::new();
        let mut ids = we_core::id::IdAlloc::default();
        let rep = store.attempt(&ctx, &mut ids, person(7), &facts, &frame);
        assert!(rep.ledger.ok, "{:?} plan {:?}", rep.ledger, we_acts::decompose(&cat, &frame));
        let by: Vec<_> = rep.effects.iter().filter_map(|e| if let ActEffect::Trace { by, .. } = e { Some(*by) } else { None }).collect();
        assert!(!by.is_empty(), "{:?}", rep.effects);
        assert!(by.iter().all(|b| *b == person(7)), "{:?}", rep.effects);
        // REQ-TRACEKEY: the exact key reaches both the typed and the contract effects.
        assert!(rep.effects.iter().any(|e| matches!(e, ActEffect::Trace { key, .. } if key.as_str() == "offcuts")), "{:?}", rep.effects);
        assert!(rep.contract.iter().any(|e| matches!(e, we_contracts::effect::Effect::Trace { key, .. } if key.as_str() == "offcuts")), "{:?}", rep.contract);
        // It lies there for the 48 h of the family's trace table, no longer.
        let lies = |h: i64| store.traces_at(PlaceId(3), ctx.now + Span::hours(h), None).iter().any(|(t, _)| t.key.as_str() == "offcuts");
        assert!(lies(0) && lies(47));
        assert!(!lies(48));
        // s11 3.9: the cut ends with a release, a step without a risk, so the wound of a bad slip is the
        // family's own; he feels it all the same.
        let slip = FixedRoller(Rolled::Degree(Degree::Fumble));
        let ctx = AttemptCtx { cat: &cat, families: &reg, rules: JudgeRules::default(), now: we_core::time::Instant::at_minute(20), step_s: None, roller: &slip, observers: &[] };
        let rep = store.attempt(&ctx, &mut ids, person(7), &facts, &frame);
        assert!(rep.effects.iter().any(|e| matches!(e, ActEffect::Wound { who, .. } if *who == person(7))), "{:?}", rep.effects);
        assert_eq!(rep.observation.feel, we_contracts::scales::Feel::Hurt);
    }

    /// s11 PY-BUG-4 and PY-BUG-10 on the real data classes: a name that resolved to nothing is refused
    /// as not seen, whether a step reads its role or not.
    #[test]
    fn an_unresolved_name_is_not_seen() {
        use we_contracts::acts::{ActFrame, RoleFill, Unbound};
        use we_contracts::actions::TargetRef;
        use we_contracts::scales::{EntityKind, FrameSource};
        let fams = MaterialFamily::all().unwrap();
        let cat = catalog(&fams).unwrap();
        let food = TargetRef::Item(we_core::id::ItemId(1));
        let facts = we_acts::human_facts().with_entity(food.clone(), we_acts::entity(EntityKind::Thing, &["grabbable", "cuttable", "deformable", "edible"]));
        let plan = |cls: &str, unbound: Vec<Unbound>| {
            let roles = [(Role::Patient, RoleFill::Entity(food.clone()))].into_iter().collect();
            we_acts::decompose(&cat, &ActFrame { cls: ClassId::new(cls).unwrap(), lemma: None, roles, unbound, source: FrameSource::Free }).unwrap()
        };
        let ghost = || vec![Unbound::role(Role::Instrument, "ghost")];

        // food.cut grasps its instrument first: grasp(patient=instrument).
        for (unbound, reason) in [(ghost(), RefuseReason::ThingNotSeen), (vec![], RefuseReason::ThingNone)] {
            let r = we_acts::judge(&cat, &plan("food.cut", unbound), &facts);
            assert_eq!((r.reason, r.failed_step), (Some(reason), Some(0)), "{r:?}");
        }

        // No step of food.knead reads the instrument, so the core lets it through and the family refuses.
        let family = MaterialFamily::food().unwrap();
        let judged = |unbound: Vec<Unbound>| {
            let plan = plan("food.knead", unbound);
            let core = we_acts::judge(&cat, &plan, &facts);
            assert!(core.ok, "{core:?}");
            let r = family.judge_extra(&plan, &facts, &core).unwrap();
            (r.ok, r.reason, r.role)
        };
        assert_eq!(judged(ghost()), (false, Some(RefuseReason::ThingNotSeen), Some(Role::Instrument)));
        // A text role names no thing.
        assert_eq!(judged(vec![Unbound::role(Role::Topic, "ghost")]), (true, None, None));
        assert_eq!(judged(vec![]), (true, None, None));
    }

    #[test]
    fn lowering_and_trace_kinds() {
        use we_contracts::actions::TargetRef;
        use we_core::id::{ActorId, PersonId};
        let me = ActorId::Person(PersonId(1));
        let t = MatEffect::Trace { place: Some(TargetRef::Place(PlaceId(2))), kind: "ash".into(), sense: Sense::Sight, fade_h: 2.0, by: me };
        assert!(matches!(lower(&t, 0, person(1)), Some(ActEffect::Trace { kind: TraceKind::Ash, place: Some(PlaceId(2)), .. })));
        // REQ-TRACEKEY: the exact family key survives next to the coarse kind.
        let t = MatEffect::Trace { place: Some(TargetRef::Place(PlaceId(2))), kind: "prints_man".into(), sense: Sense::Sight, fade_h: 2.0, by: me };
        assert!(matches!(lower(&t, 0, person(1)), Some(ActEffect::Trace { kind: TraceKind::Footprint, key, .. }) if key.as_str() == "prints_man"));
        // The family's own sense wins over the coarse kind: vomit (Other) is smelled, steam (Smell) is seen.
        let t = MatEffect::Trace { place: None, kind: "vomit".into(), sense: Sense::Smell, fade_h: 48.0, by: me };
        assert!(matches!(lower(&t, 0, person(1)), Some(ActEffect::Trace { kind: TraceKind::Other, channel: Channel::Smell, .. })));
        let t = MatEffect::Trace { place: None, kind: "steam".into(), sense: Sense::Sight, fade_h: 0.25, by: me };
        assert!(matches!(lower(&t, 0, person(1)), Some(ActEffect::Trace { kind: TraceKind::Smell, channel: Channel::Sight, .. })));
        // A key that is no TraceKey is not lowered (it stays residue for the world).
        let t = MatEffect::Trace { place: Some(TargetRef::Place(PlaceId(2))), kind: "Bad Key".into(), sense: Sense::Sight, fade_h: 2.0, by: me };
        assert!(lower(&t, 0, person(1)).is_none());
        let w = MatEffect::Wound { who: TargetRef::Actor(me), kind: "burn".into(), part: "hand".into(), sev: 1, cause: "x".into() };
        assert!(matches!(lower(&w, 1, person(1)), Some(ActEffect::Wound { kind: ActWound::Burn, site: WoundSite::Hand, .. })));
        assert_eq!(trace_kind("prints_man"), TraceKind::Footprint);
        assert_eq!(trace_kind("sawdust"), TraceKind::Shavings);
    }
}
