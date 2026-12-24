//! The six families as 'we_acts::ActFamily' implementations, so that the world can register them in
//! the shared act pipeline next to the core classes.
//!
//! Each family contributes its classes (namespaced ids: "violence.attack", "motion.walk",
//! "knowledge.count", "things_exchange.take", "talk_society.greet", "play_art_faith.dice") with plans
//! built from its class table; the hooks add the family's skill and difficulty, its typical duration
//! and MET, difficulty shifts from the generic facts and the family's traces. The typed family
//! engines ('violence::run', 'motion::run', 'knowledge::run', 'things::run', 'talk::run',
//! 'paf::resolve') take typed family facts and stay the full reference. The hooks see only the generic
//! 'we_acts::Facts' (request 2 in requests/we-acts-social.md); [NEW] the world can stage the typed
//! facts first ('SocialFamily::stage', module 'staging'), and the hooks then run the typed engine
//! (judge, price, outcome at the pipeline's degree) and keep its full 'Outcome' for 'take_outcome'.

use crate::common::*;
use std::collections::BTreeMap;
use we_acts::{ActEffect, ActFamily, ActRuling, ClassDef, FamilyId, Facts, Plan, Prim, StepBind, StepTemplate};
use we_contracts::effect::TraceKind;
use we_contracts::keys::{ClassId, TraceKey};
use we_contracts::effect::OffenceKind;
use we_contracts::scales::RefuseReason;
use we_core::scale::{Degree, Difficulty, SkillId};
use we_core::time::Span;

pub const VIOLENCE: &str = "violence";
pub const MOTION: &str = "motion";
pub const KNOWLEDGE: &str = "knowledge";
pub const THINGS: &str = crate::things::FAMILY;
pub const TALK: &str = crate::talk::FAMILY;
pub const PAF: &str = crate::paf::FAMILY;

/// What the adapters know about one class.
#[derive(Clone, Debug, PartialEq)]
pub struct ClassMeta {
    pub skill: Option<SkillId>,
    pub difficulty: Difficulty,
    /// Typical seconds of one performance (0 = the core price stands).
    pub seconds: f64,
    pub met: Option<f64>,
    pub hands: u8,
    /// Needs a language (beasts refused unless the class has a beast form).
    pub speech: bool,
    pub beast_form: bool,
    pub traces: Vec<TraceKey>,
    pub fine: bool,
}

impl ClassMeta {
    fn new(skill: Option<SkillId>, difficulty: Difficulty, seconds: f64, met: Met) -> ClassMeta {
        ClassMeta { skill, difficulty, seconds, met: Some(met.value()), hands: 0, speech: false, beast_form: true, traces: Vec::new(), fine: false }
    }
}

/// The exact trace keys of a class (a key that is not a valid `TraceKey` fails the family build).
fn trace_keys<S: AsRef<str>>(v: impl IntoIterator<Item = S>) -> Result<Vec<TraceKey>, String> {
    v.into_iter().map(|s| TraceKey::new(s.as_ref()).map_err(|e| format!("trace key {:?}: {e:?}", s.as_ref()))).collect()
}

/// One family adapter.
#[derive(Clone, Debug)]
pub struct SocialFamily {
    id: FamilyId,
    classes: Vec<ClassDef>,
    meta: BTreeMap<ClassId, ClassMeta>,
    /// [NEW] Typed staging area shared by clones of this adapter (see 'staging').
    stage: std::sync::Arc<crate::staging::Stage>,
}

#[allow(clippy::expect_used)]
fn fam_id(s: &str) -> FamilyId {
    FamilyId::new(s).expect("family ids are slugs")
}

fn plan_of(prims: &[Prim]) -> Vec<StepTemplate> {
    let mut v: Vec<StepTemplate> = prims.iter().map(|p| StepTemplate { prim: *p, bind: StepBind::AllKnown }).collect();
    if v.is_empty() {
        v.push(StepTemplate { prim: Prim::KeepDoing, bind: StepBind::AllKnown });
    }
    v
}

/// Trace kind of a family trace key.
pub fn trace_kind(k: &str) -> TraceKind {
    let has = |xs: &[&str]| xs.iter().any(|x| k.contains(x));
    if has(&["print", "trampled", "play_marks", "drag"]) {
        TraceKind::Footprint
    } else if has(&["ash"]) {
        TraceKind::Ash
    } else if has(&["blood"]) {
        TraceKind::Blood
    } else if has(&["shaving"]) {
        TraceKind::Shavings
    } else if has(&["smell", "smoke", "scent", "exposed"]) {
        TraceKind::Smell
    } else if has(&["stain", "wet", "drip", "tear"]) {
        TraceKind::Stain
    } else if has(&["grave", "hole"]) {
        TraceKind::Hole
    } else if has(&["dug"]) {
        TraceKind::Dug
    } else if has(&["debris", "crumbs", "ends", "stems", "litter", "left", "cairn", "marker", "leftovers", "disorder", "bits", "scratch", "arrow"]) {
        TraceKind::Debris
    } else {
        TraceKind::Other
    }
}

/// Things-and-exchange class primitives.
fn things_prims(c: crate::things::XCls) -> &'static [Prim] {
    use crate::things::XCls as C;
    match c {
        C::Take | C::TakeOut | C::Unpack | C::Steal | C::Appropriate => &[Prim::Grasp],
        C::Put | C::PutIn | C::Pack | C::Hide => &[Prim::Place],
        C::Open => &[Prim::Open],
        C::Close => &[Prim::Close],
        C::Lock | C::Unlock => &[Prim::Operate],
        C::Search | C::Find => &[Prim::Search],
        C::Tie => &[Prim::Attach],
        C::Untie => &[Prim::Detach],
        C::Break => &[Prim::Break],
        C::Discard => &[Prim::Release],
        C::Weigh => &[Prim::Measure],
        C::Give | C::Gift | C::Lend | C::Return | C::Pay | C::Share => &[Prim::TransferPossession],
        C::Borrow | C::Haggle => &[Prim::Say],
        C::Buy | C::Sell | C::Barter => &[Prim::Exchange],
    }
}

fn knowledge_prims(c: &crate::knowledge::KClass) -> Vec<Prim> {
    use crate::knowledge::KCheck;
    match c.check {
        KCheck::Delegate => vec![Prim::Say],
        _ if c.mark.is_some() => vec![Prim::WriteMark],
        _ => vec![Prim::Perceive],
    }
}

impl SocialFamily {
    fn build(id: &str, rows: Vec<(String, Vec<Prim>, ClassMeta, bool, Vec<u32>, Option<OffenceKind>)>) -> Result<SocialFamily, String> {
        let fid = fam_id(id);
        let mut classes = Vec::new();
        let mut meta = BTreeMap::new();
        for (name, prims, m, durative, atus, offence) in rows {
            let cid = format!("{id}.{name}");
            let class_id = ClassId::new(cid.as_str()).map_err(|e| format!("{cid}: {e:?}"))?;
            classes.push(ClassDef { id: class_id.clone(), family: fid.clone(), vn_ref: None, plan: plan_of(&prims), work: 1.0, durative, atus, needs: Vec::new(), contact_offence: offence });
            meta.insert(class_id, m);
        }
        Ok(SocialFamily { id: fid, classes, meta, stage: Default::default() })
    }

    /// The violence family.
    pub fn violence() -> Result<SocialFamily, String> {
        use crate::violence::{class, VCls};
        let rows = VCls::ALL
            .iter()
            .map(|c| {
                let k = class(*c);
                let prims: Vec<Prim> = k.plan.iter().map(|s| s.prim).collect();
                let mut m = ClassMeta::new(k.check.skill, k.check.difficulty, 0.0, k.met);
                m.hands = 1;
                let offence = k.offence.map(Offence::kind);
                (c.key().to_string(), prims, m, k.process, Vec::new(), offence)
            })
            .collect();
        Self::build(VIOLENCE, rows)
    }

    /// The motion family.
    pub fn motion() -> Result<SocialFamily, String> {
        use crate::motion::{class, MCls};
        let rows = MCls::ALL
            .iter()
            .map(|c| {
                let k = class(*c);
                let mut m = ClassMeta::new(k.skill, k.difficulty.unwrap_or(Difficulty::Average), 0.0, k.met);
                m.hands = k.hands;
                (c.key().to_string(), k.prims.to_vec(), m, k.process, Vec::new(), None)
            })
            .collect();
        Self::build(MOTION, rows)
    }

    /// The knowledge family.
    pub fn knowledge() -> Result<SocialFamily, String> {
        use crate::knowledge::{class, met_of, KCheck, KCls};
        let rows = KCls::ALL
            .iter()
            .map(|c| {
                let k = class(*c);
                let (skill, diff) = match k.check {
                    KCheck::Skill(s, d) => (Some(s), d),
                    KCheck::Topic(d) => (None, d),
                    _ => (None, Difficulty::Average),
                };
                let mut m = ClassMeta::new(skill, diff, k.work_s, met_of(&k, skill));
                m.beast_form = k.beast;
                m.traces = trace_keys(k.mark)?;
                Ok((c.key().to_string(), knowledge_prims(&k), m, false, Vec::new(), None))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Self::build(KNOWLEDGE, rows)
    }

    /// The things-and-exchange family.
    pub fn things() -> Result<SocialFamily, String> {
        use crate::things::{class, XCls, XPre};
        let timing = crate::things::timing();
        let rows = XCls::ALL
            .iter()
            .map(|c| {
                let k = class(*c);
                let secs = k.timing.and_then(|t| timing.get(t).copied()).unwrap_or(k.base_s);
                let mut m = ClassMeta::new(None, Difficulty::Average, secs, k.met);
                m.hands = if k.pre.contains(&XPre::Hands2) { 2 } else if k.pre.contains(&XPre::Grasp) { 1 } else { 0 };
                m.fine = k.pre.contains(&XPre::Fine);
                m.speech = k.pre.contains(&XPre::Speech);
                m.beast_form = !k.pre.contains(&XPre::Trade);
                let offence = matches!(c, XCls::Steal).then_some(OffenceKind::Stole);
                (c.key().to_string(), things_prims(*c).to_vec(), m, false, Vec::new(), offence)
            })
            .collect();
        Self::build(THINGS, rows)
    }

    /// The talk-and-society family.
    pub fn talk() -> Result<SocialFamily, String> {
        use crate::talk::{class, wordy, TCls, TNeed, TalkCheck};
        let rows = TCls::ALL
            .iter()
            .map(|c| {
                let k = class(*c);
                let (skill, diff) = match k.check {
                    TalkCheck::Skill(s, d) | TalkCheck::Opposed(s, _, d) => (Some(s), d),
                    TalkCheck::Persuade(_) | TalkCheck::Consent => (Some(SkillId::PERSUASION), Difficulty::Average),
                    _ => (None, Difficulty::Average),
                };
                let mut m = ClassMeta::new(skill, diff, k.work_s, k.met);
                m.speech = wordy(&k) || k.delegate.is_some_and(|(v, _)| v == "say");
                m.beast_form = k.beast.is_some();
                m.hands = u8::from(k.needs.contains(&TNeed::Hands));
                m.traces = trace_keys(k.trace.map(|(t, _)| t))?;
                // ATUS 120101 socialising and communicating [unverified: section-level code].
                Ok((c.key().to_string(), k.plan.to_vec(), m, false, vec![120101], k.offence.map(Offence::kind)))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Self::build(TALK, rows)
    }

    /// The play, art and faith family.
    pub fn play_art_faith() -> Result<SocialFamily, String> {
        use crate::paf::{catalogue, Caps};
        let rows = catalogue()
            .iter()
            .map(|c| {
                let mut m = ClassMeta::new(c.skill, c.diff, c.work_min.0 * 60.0, c.met);
                m.hands = match c.needs.iter().any(|n| n == "hands2") {
                    true => 2,
                    false => u8::from(c.species == Caps::Hands || c.needs.iter().any(|n| n == "hands1")),
                };
                m.speech = matches!(c.species, Caps::Speech);
                m.beast_form = matches!(c.species, Caps::Any);
                m.traces = trace_keys(&c.traces)?;
                let prims: Vec<Prim> = c.plan.iter().map(|s| s.prim).collect();
                let atus = c.atus.parse::<u32>().map(|a| vec![a]).unwrap_or_default();
                Ok((c.name.clone(), prims, m, c.process_always, atus, None))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Self::build(PAF, rows)
    }

    /// All six families.
    pub fn all() -> Result<Vec<SocialFamily>, String> {
        Ok(vec![Self::violence()?, Self::motion()?, Self::knowledge()?, Self::things()?, Self::talk()?, Self::play_art_faith()?])
    }

    /// Class metadata.
    pub fn meta(&self, c: &ClassId) -> Option<&ClassMeta> {
        self.meta.get(c)
    }

    /// [NEW] Stage the typed facts of an act before running it through the pipeline (request 2
    /// workaround). The staged act must belong to this family and name one of its classes.
    pub fn stage(&self, s: crate::staging::Staged) -> Result<ClassId, String> {
        if s.family() != self.id.as_str() {
            return Err(format!("staged {} act on the {} family", s.family(), self.id.as_str()));
        }
        let c = s.class_id().ok_or_else(|| "bad class id".to_string())?;
        if !self.meta.contains_key(&c) {
            return Err(format!("unknown class {}", c.as_str()));
        }
        self.stage.put(s)
    }

    /// [NEW] Drop a staged act (the world cancelled it).
    pub fn unstage(&self, actor: we_core::id::ActorId, c: &ClassId) -> Option<crate::staging::Staged> {
        self.stage.remove(actor, c)
    }

    /// [NEW] The staged act of an actor, if any.
    pub fn staged(&self, actor: we_core::id::ActorId, c: &ClassId) -> Option<crate::staging::Staged> {
        self.stage.get(actor, c)
    }

    /// [NEW] How many staged acts wait for their run.
    pub fn staged_len(&self) -> usize {
        self.stage.staged_len()
    }

    /// [NEW] How many typed runs of staged acts wait for 'take_outcome'.
    pub fn outcomes_len(&self) -> usize {
        self.stage.done_len()
    }

    /// [NEW] The typed run the outcome hook produced for a staged act (taken once).
    pub fn take_outcome(&self, actor: we_core::id::ActorId, c: &ClassId) -> Option<crate::staging::StagedRun> {
        self.stage.take(actor, c)
    }
}

/// Register the families in a pipeline.
pub fn register_all<'a>(fs: &mut we_acts::Families<'a>, fams: &'a [SocialFamily]) -> Result<(), String> {
    for f in fams {
        fs.register(f).map_err(|e| format!("{e:?}"))?;
    }
    Ok(())
}

/// The acting actor: the frame's Myself entity (the world adds one; the staging is keyed by it), else
/// the doer of the core outcome's own effects in 'out' (the hooks are not told the actor,
/// requests/we-acts-material.md 10). None when neither names one: nothing is then staged or laid for a
/// stranger.
pub(crate) fn actor_of(facts: &Facts, out: &[ActEffect]) -> Option<we_core::id::ActorId> {
    facts.myself().or_else(|| out.iter().find_map(ActEffect::doer))
}

impl ActFamily for SocialFamily {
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
        if let Some(s) = actor_of(facts, &[]).and_then(|me| self.stage.get(me, &plan.frame.cls)) {
            if let Some(r) = s.refusal() {
                let mut out = ActRuling::refuse(r.coarse, r.role);
                out.attempt = r.attempt;
                return Some(out);
            }
        }
        let sp = &facts.act.species;
        if m.speech && !sp.speech && !m.beast_form {
            return Some(ActRuling::refuse(RefuseReason::SpeciesCannot, None));
        }
        if m.hands > 0 && sp.hands < m.hands.min(2) && !(sp.mouth && m.hands == 1) {
            return Some(ActRuling::refuse(RefuseReason::BodyNoHands, None));
        }
        if m.fine && !sp.fine {
            return Some(ActRuling::refuse(RefuseReason::SpeciesCannot, None));
        }
        let mut r = core.clone();
        if let Some(s) = m.skill {
            r.skill = Some(s);
            r.difficulty = m.difficulty;
        }
        Some(r)
    }
    fn cost_extra(&self, plan: &Plan, facts: &Facts, base_s: f64) -> f64 {
        let Some(m) = self.meta.get(&plan.frame.cls) else { return base_s };
        if let Some((s, _)) = actor_of(facts, &[]).and_then(|me| self.stage.get(me, &plan.frame.cls)).and_then(|s| s.price()) {
            return s;
        }
        let tempo = if facts.act.body.tempo.is_finite() && facts.act.body.tempo > 0.0 { facts.act.body.tempo } else { 1.0 };
        let manual = if facts.manual.is_finite() && facts.manual > 0.0 { facts.manual } else { 1.0 };
        if m.seconds > 0.0 {
            m.seconds * if m.hands > 0 { manual } else { 1.0 } / tempo
        } else {
            base_s
        }
    }
    fn met_extra(&self, plan: &Plan, facts: &Facts, base: Option<f64>) -> Option<f64> {
        if let Some(met) = actor_of(facts, &[]).and_then(|me| self.stage.get(me, &plan.frame.cls)).and_then(|s| s.met_value()) {
            return Some(met);
        }
        self.meta.get(&plan.frame.cls).and_then(|m| m.met).or(base)
    }
    fn difficulty_shift(&self, plan: &Plan, facts: &Facts) -> i8 {
        let Some(m) = self.meta.get(&plan.frame.cls) else { return 0 };
        if m.skill.is_none() {
            return 0;
        }
        let b = &facts.act.body;
        let mut s = 0i8;
        if !facts.act.place.lux_ok && (m.hands > 0 || m.skill == Some(SkillId::ATTENTION)) {
            s += if m.fine { 2 } else { 1 };
        }
        if b.cold_hands && m.hands > 0 {
            s += 1;
        }
        if b.tired >= 3 {
            s += 1;
        }
        // [unverified] pain 0..1: strong pain from 0.5 makes the act a step harder.
        if b.pain >= 0.5 {
            s += 1;
        }
        s
    }
    fn outcome_extra(&self, plan: &Plan, degree: Degree, facts: &Facts, out: &mut Vec<ActEffect>) {
        let Some(m) = self.meta.get(&plan.frame.cls) else { return };
        let Some(me) = actor_of(facts, out) else { return };
        if let Some(s) = self.stage.remove(me, &plan.frame.cls) {
            let run = s.run_at(degree);
            if let Some(o) = &run.outcome {
                for e in &o.effects {
                    if let Some(a) = lower_act(e) {
                        out.push(a);
                    }
                }
                // A trace whose key is no TraceKey stays in the typed outcome only ('take_outcome').
                for t in &o.traces {
                    let Some(mut a) = lower_trace(t) else { continue };
                    if let ActEffect::Trace { place: p @ None, .. } = &mut a {
                        *p = facts.act.place.id;
                    }
                    out.push(a);
                }
            }
            self.stage.finish(me, &plan.frame.cls, run);
            return;
        }
        if degree.value() >= 1 {
            for t in &m.traces {
                out.push(ActEffect::Trace { place: facts.act.place.id, kind: trace_kind(t.as_str()), key: t.clone(), by: me, life: Some(Span(24 * 3_600_000)) });
            }
        }
    }
}

/// Lower a family effect to the act pipeline's effect where one exists (time, traces); the rest
/// (ties, records, money, estimates, symbolic deltas) are routed by the world to their owners.
pub fn lower(e: &SocEffect) -> Option<ActEffect> {
    match e {
        SocEffect::Time { who, seconds } => Some(ActEffect::Time { who: *who, seconds: *seconds }),
        _ => None,
    }
}

/// Lower a family trace, keeping its exact key; None when the key is no valid 'TraceKey'.
pub fn lower_trace(t: &Trace) -> Option<ActEffect> {
    let life = t.fade_min.is_finite().then_some(Span((t.fade_min * 60_000.0) as i64));
    Some(ActEffect::Trace { place: t.place, kind: trace_kind(&t.kind), key: TraceKey::new(t.kind.as_str()).ok()?, by: t.by, life })
}

/// [NEW] Lower a typed journal row to the act pipeline's effect where one exists, for the staged
/// outcome hook. Time is left out (the pipeline charges its own); rows with no 'ActEffect' variant
/// stay in the typed outcome the world takes with 'SocialFamily::take_outcome'.
pub fn lower_act(e: &SocEffect) -> Option<ActEffect> {
    use we_acts::outcome::KnowRef;
    Some(match e {
        SocEffect::Posture { who, to } => ActEffect::Posture { who: *who, to: Some(*to) },
        SocEffect::SkillUsed { who, skill } => ActEffect::SkillUsed { who: *who, skill: *skill },
        SocEffect::State { who, key, on: true, .. } => ActEffect::StateChange { entity: who.clone(), from: None, to: we_contracts::keys::StateKey::new(key.clone()).ok()? },
        SocEffect::Owner { item, to: Some(a) } => ActEffect::OwnerChange { entity: item.clone(), to: Ent::Actor(*a) },
        SocEffect::Known { who, key, .. } => ActEffect::Learn { who: *who, about: KnowRef::Topic(key.clone()) },
        _ => return None,
    })
}
