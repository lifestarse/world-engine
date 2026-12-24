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
use we_contracts::scales::{Channel, RefuseReason};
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
    /// The exact trace keys of the class (a key that is no 'TraceKey' fails the family build).
    /// Each with its lifetime (None = permanent) as the typed engine of the family gives it.
    pub traces: Vec<(TraceKey, Option<Span>)>,
    pub fine: bool,
    /// The thing handed over changes hands only, never its owner (s13 6.3.7 'keep_owner': hand over, loan,
    /// return). Someone else's thing keeps its owner in every class: the core outcome sees to that.
    pub keep_owner: bool,
}

impl ClassMeta {
    fn new(skill: Option<SkillId>, difficulty: Difficulty, seconds: f64, met: Met) -> ClassMeta {
        ClassMeta { skill, difficulty, seconds, met: Some(met.value()), hands: 0, speech: false, beast_form: true, traces: Vec::new(), fine: false, keep_owner: false }
    }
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

/// The sense that finds a social trace: the one its row of the family trace table declares (s13 8,
/// 'paf_traces.json'); the other social families declare none, so theirs follows the coarse kind.
pub(crate) fn trace_channel(k: &str) -> Channel {
    match crate::paf::traces_table().get(k).map(|d| d.sense.as_str()) {
        Some("see") => Channel::Sight,
        Some("smell") => Channel::Smell,
        _ => we_acts::trace::channel_of(trace_kind(k)),
    }
}

/// Trace lifetime of fade minutes; infinite minutes = permanent (None).
fn life_of_minutes(m: f64) -> Option<Span> {
    m.is_finite().then(|| Span((m * 60_000.0) as i64))
}

/// One trace of a class; a key that is no 'TraceKey' fails the family build.
fn class_trace(key: &str, fade_min: f64) -> Result<(TraceKey, Option<Span>), String> {
    Ok((TraceKey::new(key).map_err(|e| e.to_string())?, life_of_minutes(fade_min)))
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
        use crate::knowledge::{class, met_of, KCheck, KCls, TRACE_DEFAULT_FADE_MIN};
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
                // The generic facts name no surface: the mark fades as on an unknown one.
                m.traces = k.mark.into_iter().map(|t| class_trace(t, TRACE_DEFAULT_FADE_MIN)).collect::<Result<Vec<_>, _>>()?;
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
                m.keep_owner = matches!(c, XCls::Give | XCls::Lend | XCls::Return);
                let offence = matches!(c, XCls::Steal).then_some(OffenceKind::Stole);
                (c.key().to_string(), things_prims(*c).to_vec(), m, false, Vec::new(), offence)
            })
            .collect();
        Self::build(THINGS, rows)
    }

    /// The talk-and-society family.
    pub fn talk() -> Result<SocialFamily, String> {
        use crate::talk::{class, trace_fade_min, wordy, TCls, TNeed, TalkCheck};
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
                m.traces = k.trace.into_iter().map(|(t, _)| class_trace(t, trace_fade_min(t))).collect::<Result<Vec<_>, _>>()?;
                // ATUS 120101 socialising and communicating [unverified: section-level code].
                Ok((c.key().to_string(), k.plan.to_vec(), m, false, vec![120101], k.offence.map(Offence::kind)))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Self::build(TALK, rows)
    }

    /// The play, art and faith family.
    pub fn play_art_faith() -> Result<SocialFamily, String> {
        Self::paf_of(crate::paf::catalogue())
    }

    /// The play, art and faith adapter of a catalogue. The typed engine lays the traces of the act's
    /// variant when it has its own list ('paf::resolve'), so those keys are checked here too.
    fn paf_of(cat: &[crate::paf::PafClass]) -> Result<SocialFamily, String> {
        use crate::paf::{trace_life_min, Caps};
        let rows = cat
            .iter()
            .map(|c| {
                let mut m = ClassMeta::new(c.skill, c.diff, c.work_min.0 * 60.0, c.met);
                m.hands = match c.needs.iter().any(|n| n == "hands2") {
                    true => 2,
                    false => u8::from(c.species == Caps::Hands || c.needs.iter().any(|n| n == "hands1")),
                };
                m.speech = matches!(c.species, Caps::Speech);
                m.beast_form = matches!(c.species, Caps::Any);
                m.traces = c.traces.iter().map(|t| class_trace(t, trace_life_min(t))).collect::<Result<Vec<_>, _>>().map_err(|e| format!("{}: {e}", c.name))?;
                for (vn, v) in &c.variants {
                    for t in v.traces.iter().flatten() {
                        TraceKey::new(t).map_err(|e| format!("{}/{vn}: {e}", c.name))?;
                    }
                }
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
        if m.keep_owner {
            // 'transfer_possession' passes the ownership of the actor's own thing; this class does not.
            out.retain(|e| !matches!(e, ActEffect::OwnerChange { .. }));
        }
        let Some(me) = actor_of(facts, out) else { return };
        if let Some(s) = self.stage.remove(me, &plan.frame.cls) {
            let run = s.run_at(degree);
            if let Some(o) = &run.outcome {
                for e in &o.effects {
                    if let Some(a) = lower_act(e) {
                        out.push(a);
                    }
                }
                // A trace whose key is no TraceKey stays in the typed outcome only ('take_outcome'); the
                // world finds it there by the same 'lower_trace' and records the gap.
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
            for (t, life) in &m.traces {
                out.push(ActEffect::Trace { place: facts.act.place.id, kind: trace_kind(t.as_str()), key: t.clone(), channel: trace_channel(t.as_str()), by: me, life: *life });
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
    let key = TraceKey::new(t.kind.as_str()).ok()?;
    Some(ActEffect::Trace { place: t.place, kind: trace_kind(&t.kind), key, channel: trace_channel(&t.kind), by: t.by, life: life_of_minutes(t.fade_min) })
}

/// [NEW] Lower a typed journal row to the act pipeline's effect where one exists, for the staged
/// outcome hook. Time is left out (the pipeline charges its own); rows with no 'ActEffect' variant
/// stay in the typed outcome the world takes with 'SocialFamily::take_outcome'. So does a state that
/// carries values (who stole it, which rope ties it): 'StateChange' holds only the key, as in
/// 'contract::lower_one_in'.
pub fn lower_act(e: &SocEffect) -> Option<ActEffect> {
    use we_acts::outcome::KnowRef;
    Some(match e {
        SocEffect::Posture { who, to } => ActEffect::Posture { who: *who, to: Some(*to) },
        SocEffect::SkillUsed { who, skill } => ActEffect::SkillUsed { who: *who, skill: *skill },
        SocEffect::State { who, key, on: true, vals } if vals.is_empty() => ActEffect::StateChange { entity: who.clone(), from: None, to: we_contracts::keys::StateKey::new(key.clone()).ok()? },
        SocEffect::Owner { item, to: Some(a) } => ActEffect::OwnerChange { entity: item.clone(), to: Ent::Actor(*a) },
        SocEffect::Known { who, key, .. } => ActEffect::Learn { who: *who, about: KnowRef::Topic(key.clone()) },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paf::{base_life_min, PafFacts, PafFrame};
    use crate::staging::Staged;
    use we_contracts::acts::{ActFrame, EntityFacts, RoleFill};
    use we_contracts::effect::Effect;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{EntityKind, FrameSource, Role};
    use we_core::id::{ActorId, ItemId, PersonId, PlaceId};

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    /// The contract of person 1 handing item 5 (his own, or person 3's) to person 2 as a class of the
    /// things family: the class's own plan through the core outcome and the family hook.
    fn hand_over(cls: &str, own: bool) -> Vec<Effect> {
        let fam = SocialFamily::things().unwrap();
        let cat = we_acts::ActsCatalog::standard();
        let (thing, to) = (Ent::Item(ItemId(5)), Ent::Actor(p(2)));
        let mut e = we_acts::entity(EntityKind::Thing, &["grabbable"]);
        (e.held, e.mine, e.owner) = (true, own, Some(p(if own { 1 } else { 3 })));
        let facts = Facts::human().with_entity(thing.clone(), e).with_entity(to.clone(), we_acts::entity(EntityKind::Person, &["alive"]));
        let id = ClassId::new(format!("{THINGS}.{cls}")).unwrap();
        let def = fam.classes().iter().find(|c| c.id == id).unwrap();
        let roles: BTreeMap<Role, RoleFill> = [(Role::Patient, RoleFill::Entity(thing)), (Role::Recipient, RoleFill::Entity(to))].into_iter().collect();
        let steps = def.plan.iter().map(|s| we_acts::Step { prim: s.prim, roles: roles.clone(), work: 1.0 }).collect();
        let plan = Plan { frame: ActFrame { cls: id, lemma: None, roles, unbound: vec![], source: FrameSource::Menu }, steps };
        let ctx = we_acts::OutcomeCtx { cat: &cat, actor: p(1), facts: &facts, ruling: None, place: None, n: 1 };
        let mut fx = we_acts::outcome(&ctx, &plan, None, 1.0).effects;
        fam.outcome_extra(&plan, Degree::Critical, &facts, &mut fx);
        we_acts::lower(&fx, &facts)
    }

    #[test]
    fn only_a_gift_of_an_own_thing_passes_its_owner() {
        // s13 6.3.7 'keep_owner', 6.4 "gift moves owner", "lend keeps owner".
        for (cls, own, owner) in [
            ("gift", true, Some(p(2))),
            ("gift", false, None),
            ("lend", true, None),
            ("lend", false, None),
            ("give", true, None),
            ("give", false, None),
            ("return", true, None),
            ("return", false, None),
        ] {
            let fx = hand_over(cls, own);
            let moved = fx.iter().filter(|e| matches!(e, Effect::ItemMoved { item: ItemId(5), to: ItemAt::Person { holder, .. } } if *holder == p(2))).count();
            assert_eq!(moved, 1, "{cls} own={own}: {fx:?}");
            let owners: Vec<Option<ActorId>> = fx.iter().filter_map(|e| if let Effect::ItemOwner { to, .. } = e { Some(*to) } else { None }).collect();
            assert_eq!(owners, owner.map(Some).into_iter().collect::<Vec<_>>(), "{cls} own={own}: {fx:?}");
        }
    }

    #[test]
    fn lower_act_keeps_a_state_with_values() {
        let row = |key: &str, vals: Vals| SocEffect::State { who: Ent::Item(ItemId(2)), key: key.into(), on: true, vals };
        assert!(matches!(lower_act(&row("stolen", Vals::new())), Some(ActEffect::StateChange { .. })));
        // The thief, the rope or the height has no place in a StateChange: the row stays in the typed
        // outcome, where the world reports it.
        assert_eq!(lower_act(&row("stolen", vals(vec![("by", Val::Ent(Ent::Actor(p(1)))), ("minute", Val::Int(5))]))), None);
        assert_eq!(lower_act(&row("tied", vals(vec![("rope", Val::Ent(Ent::Item(ItemId(3)))), ("knot", Val::Int(1))]))), None);
        assert_eq!(lower_act(&row("elevated_m", vals(vec![("m", Val::Num(0.0))]))), None);
    }

    #[test]
    fn a_bad_trace_key_of_a_class_or_a_variant_fails_the_build() {
        let good = crate::paf::class("offering").unwrap();
        assert!(SocialFamily::paf_of(std::slice::from_ref(good)).is_ok());
        let mut c = good.clone();
        c.variants.get_mut("burn").unwrap().traces = Some(vec!["ash".into(), "smoke smell".into()]);
        let e = SocialFamily::paf_of(&[c]).unwrap_err();
        assert!(e.contains("offering/burn") && e.contains("smoke smell"), "{e}");
        let mut c = good.clone();
        c.traces = vec!["Not A Key".into()];
        let e = SocialFamily::paf_of(&[c]).unwrap_err();
        assert!(e.contains("Not A Key"), "{e}");
    }

    /// The traces the outcome hook lays for a staged play/art/faith act of person 1 at place 5; the typed
    /// facts do not name the place, so it comes from the generic facts.
    fn staged_traces(cls: &str, manner: Option<&str>) -> Vec<ActEffect> {
        let fam = SocialFamily::play_art_faith().unwrap();
        let mut f = PafFrame::new(cls, p(1));
        f.manner = manner.map(str::to_string);
        let c = fam.stage(Staged::Paf { f, x: PafFacts::default(), roll: RollCtx::new(PAF, cls, p(1), None, 1000, 7) }).unwrap();
        let plan = Plan { frame: ActFrame { cls: c, lemma: None, roles: BTreeMap::new(), unbound: vec![], source: FrameSource::Menu }, steps: vec![] };
        let me = EntityFacts { kind: EntityKind::Myself, words: vec![], props: vec![], reach: true, held: false, mass_kg: None, owner: None, state: None, mine: true };
        let mut facts = Facts::human().with_entity(Ent::Actor(p(1)), me);
        facts.act.place.id = Some(PlaceId(5));
        let mut out = Vec::new();
        fam.outcome_extra(&plan, Degree::Success, &facts, &mut out);
        out.retain(|e| matches!(e, ActEffect::Trace { .. }));
        out
    }

    #[test]
    fn a_staged_act_lays_its_exact_trace_keys() {
        // REQ-TRACEKEY on the path the world runs: the exact key, not the key of the coarse kind.
        let trace = |key: &str, kind: TraceKind, base: &str| ActEffect::Trace {
            place: Some(PlaceId(5)),
            kind,
            key: TraceKey::new(key).unwrap(),
            channel: we_acts::trace::channel_of(kind),
            by: p(1),
            life: Some(Span((base_life_min(base) * 60_000.0) as i64)),
        };
        assert_eq!(staged_traces("dance", None), vec![trace("trampled", TraceKind::Footprint, "footprint")]);
        // The variant's own list, not the class's (which is empty).
        assert_eq!(staged_traces("offering", Some("burn")), vec![trace("ash", TraceKind::Ash, "ash"), trace("smoke_smell", TraceKind::Smell, "smell")]);
    }

    #[test]
    fn generic_traces_keep_the_life_and_sense_of_their_family() {
        // The class-table path lays what the typed engine would, not a flat day.
        let laid = |fam: &SocialFamily, cls: &str| -> Vec<(String, Channel, Option<Span>)> {
            let plan = Plan { frame: ActFrame { cls: ClassId::new(cls).unwrap(), lemma: None, roles: BTreeMap::new(), unbound: vec![], source: FrameSource::Menu }, steps: vec![] };
            let mut out = vec![ActEffect::Wait { who: p(1), seconds: 1.0 }];
            fam.outcome_extra(&plan, Degree::Success, &Facts::human(), &mut out);
            out.into_iter().filter_map(|e| if let ActEffect::Trace { key, channel, life, .. } = e { Some((key.as_str().to_string(), channel, life)) } else { None }).collect()
        };
        let half_day = Some(Span::minutes(720));
        assert_eq!(laid(&SocialFamily::talk().unwrap(), "talk_society.hug"), [("scent_transfer".to_string(), Channel::Smell, half_day)]);
        assert_eq!(laid(&SocialFamily::play_art_faith().unwrap(), "play_art_faith.dance"), [("trampled".to_string(), Channel::Sight, half_day)]);
        // Every row of the family trace table names a sense, and the trace keeps it.
        for (k, d) in crate::paf::traces_table() {
            let want = match d.sense.as_str() {
                "see" => Channel::Sight,
                "smell" => Channel::Smell,
                other => panic!("{k}: unknown sense {other}"),
            };
            assert_eq!(trace_channel(k), want, "{k}");
        }
    }

    #[test]
    fn lower_trace_refuses_a_key_that_is_no_trace_key() {
        let t = |kind: &str| Trace { place: Some(PlaceId(5)), kind: kind.into(), on: None, by: p(1), fade_min: 10.0, strength: 0.5, meaning: None };
        assert!(matches!(lower_trace(&t("trampled")), Some(ActEffect::Trace { key, .. }) if key.as_str() == "trampled"));
        assert_eq!(lower_trace(&t("Not A Key")), None);
    }
}
