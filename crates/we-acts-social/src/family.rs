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
use we_acts::outcome::MoveTo;
use we_acts::{ActEffect, ActFamily, ActRuling, ClassDef, FamilyId, Facts, Plan, Prim, StepBind, StepTemplate};
use we_contracts::acts::RoleFill;
use we_contracts::effect::TraceKind;
use we_contracts::keys::{ClassId, TraceKey};
use we_contracts::effect::OffenceKind;
use we_contracts::scales::{Channel, RefuseReason, Role};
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
    /// return). In any class a plain hand-over of someone else's thing keeps its owner (the core outcome
    /// sees to that); a trade ('exchange': sell, barter, buy) always passes it (s13 6.3.3).
    pub keep_owner: bool,
    /// The actor is the buyer, so the thing comes to him and is his (s13 6.3.3), when it is the named
    /// seller's (see 'purchase'). The core 'exchange' step knows only the giving side of a trade.
    pub to_actor: bool,
    /// The actor sells the thing: when it is somebody else's, the sale is a theft from the owner (s13 6.3.5;
    /// see 'theft_by_sale'). The core qualification has no rule for 'exchange'.
    pub sells: bool,
    /// Plain going on foot (walk, travel, approach, retreat, carry): not rolled, who can walk arrives (owner,
    /// 26 Dec 2026).
    pub on_foot: bool,
}

impl ClassMeta {
    fn new(skill: Option<SkillId>, difficulty: Difficulty, seconds: f64, met: Met) -> ClassMeta {
        ClassMeta { skill, difficulty, seconds, met: Some(met.value()), hands: 0, speech: false, beast_form: true, traces: Vec::new(), fine: false, keep_owner: false, to_actor: false, sells: false, on_foot: false }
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
fn trace_channel(k: &str) -> Channel {
    channel_for(crate::paf::traces_table().get(k).map(|d| d.sense), k)
}

/// The sense a trace declares; with none declared, the one of its coarse kind.
fn channel_for(sense: Option<crate::paf::TraceSense>, k: &str) -> Channel {
    use crate::paf::TraceSense;
    match sense {
        Some(TraceSense::See) => Channel::Sight,
        Some(TraceSense::Smell) => Channel::Smell,
        None => we_acts::trace::channel_of(trace_kind(k)),
    }
}

/// Trace lifetime of fade minutes; infinite minutes = permanent (None).
fn life_of_minutes(m: f64) -> Option<Span> {
    m.is_finite().then_some(Span((m * 60_000.0) as i64))
}

/// One trace of a class; a key that is no 'TraceKey' fails the family build.
fn class_trace(key: &str, fade_min: f64) -> Result<(TraceKey, Option<Span>), String> {
    Ok((TraceKey::new(key).map_err(|e| e.to_string())?, life_of_minutes(fade_min)))
}

/// Whether a class that hands a thing over leaves its owner as he was (s13 6.3.7 'keep_owner': hand over,
/// loan, return).
pub(crate) fn keeps_owner(c: crate::things::XCls) -> bool {
    use crate::things::XCls as C;
    matches!(c, C::Give | C::Lend | C::Return)
}

/// The entity a frame names in a role.
fn role_entity(plan: &Plan, r: Role) -> Option<&Ent> {
    match plan.frame.roles.get(&r) {
        Some(RoleFill::Entity(e)) => Some(e),
        _ => None,
    }
}

/// The thing the buyer 'me' gets by a class-table purchase (s13 6.3.1 'source_here', 'seller_has').
/// Err: the role that has nothing to give, so there is no purchase: 'Recipient' when the frame names no
/// person as the seller (the goods of a shop are not in the generic facts), 'Patient' when the thing is
/// not a named seller's. The generic facts tell the owner of a thing and not who holds it, so "the seller
/// has it" is read as "it is his".
fn purchase<'p>(plan: &'p Plan, facts: &Facts, me: Option<we_core::id::ActorId>) -> Result<&'p Ent, Role> {
    let sellers: Vec<_> = [Role::Recipient, Role::Source].into_iter().filter_map(|r| role_entity(plan, r)?.actor()).filter(|a| Some(*a) != me).collect();
    if sellers.is_empty() {
        return Err(Role::Recipient);
    }
    let thing = role_entity(plan, Role::Patient).ok_or(Role::Patient)?;
    let owner = facts.entity(thing).and_then(|e| e.owner);
    if owner.is_some_and(|o| sellers.contains(&o)) { Ok(thing) } else { Err(Role::Patient) }
}

/// The theft in a class-table sale (s13 6.3.5, 'things::offences_of'): the actor sells a thing that is
/// somebody else's. The owner who gets his own thing back, or who agreed to the sale, is no victim.
fn theft_by_sale(plan: &Plan, facts: &Facts) -> Option<we_acts::Offence> {
    let thing = facts.entity(role_entity(plan, Role::Patient)?)?;
    let owner = thing.owner.filter(|_| !thing.mine)?;
    let buyer = role_entity(plan, Role::Recipient).and_then(Ent::actor);
    let fair = facts.myself() == Some(owner) || buyer == Some(owner) || facts.consent.contains(&owner);
    (!fair).then_some(we_acts::Offence { kind: OffenceKind::Stole, victim: owner })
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
                m.on_foot = matches!(c, MCls::Walk | MCls::Travel | MCls::Approach | MCls::Retreat | MCls::Carry);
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
        // The class table has no actor: a body-timed act is priced for the reference adult, and
        // `cost_extra` applies the slowness of the real one.
        let params = we_body::params::BodyParams::default();
        let adult = we_body::timing::TimingView::reference(&params);
        let rows = XCls::ALL
            .iter()
            .map(|c| {
                let k = class(*c);
                let secs = match k.timing {
                    Some(act) => we_body::timing::timed_seconds(act, &adult, &params).ok_or_else(|| format!("{THINGS}.{}: no seconds of {act:?}", c.key()))?,
                    None => k.base_s,
                };
                let mut m = ClassMeta::new(None, Difficulty::Average, secs, k.met);
                m.hands = if k.pre.contains(&XPre::Hands2) { 2 } else if k.pre.contains(&XPre::Grasp) { 1 } else { 0 };
                m.fine = k.pre.contains(&XPre::Fine);
                m.speech = k.pre.contains(&XPre::Speech);
                m.beast_form = !k.pre.contains(&XPre::Trade);
                m.keep_owner = keeps_owner(*c);
                m.to_actor = matches!(c, XCls::Buy);
                m.sells = matches!(c, XCls::Sell);
                let offence = matches!(c, XCls::Steal).then_some(OffenceKind::Stole);
                Ok((c.key().to_string(), things_prims(*c).to_vec(), m, false, Vec::new(), offence))
            })
            .collect::<Result<Vec<_>, String>>()?;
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
        let mut f = Self::build(TALK, rows)?;
        // As the typed plan ('talk::phased'): the one hugged, kissed or comforted is the patient of the touch, also
        // when the frame names him as the recipient only. Letting go of him lays no held thing down.
        for c in &mut f.classes {
            if c.plan.iter().any(|s| s.prim == Prim::BodyContact) {
                c.plan.retain(|s| s.prim != Prim::Release);
                for s in c.plan.iter_mut().filter(|s| s.prim == Prim::BodyContact) {
                    s.bind = StepBind::Explicit(vec![(Role::Patient, Role::Recipient), (Role::Patient, Role::Patient)]);
                }
            }
        }
        Ok(f)
    }

    /// The play, art and faith family.
    pub fn play_art_faith() -> Result<SocialFamily, String> {
        Self::paf_of(crate::paf::catalogue())
    }

    /// The play, art and faith adapter of a catalogue. Every trace key of a class needs a row in the family
    /// trace table. The typed engine lays the traces of the act's variant when it has its own list
    /// ('paf::resolve'), so those keys are checked here too.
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
                m.traces = c.traces.iter().map(|t| trace_life_min(t).and_then(|life| class_trace(t, life))).collect::<Result<Vec<_>, _>>().map_err(|e| format!("{}: {e}", c.name))?;
                for (vn, v) in &c.variants {
                    for t in v.traces.iter().flatten() {
                        trace_life_min(t).and_then(|life| class_trace(t, life)).map_err(|e| format!("{}/{vn}: {e}", c.name))?;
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

// The judge, cost and MET hooks are not told the actor: they find his staging by the facts' Myself entity
// (the world adds one), and find none when the facts have no such entity. The outcome hook is told him.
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
        // The steps do not read every role (play_art_faith.contest: the recipient). A name that resolved to
        // nothing is not seen and never replaced (s11 PY-BUG-4), whichever role it was given for.
        if let Some(u) = plan.frame.unbound.iter().find(|u| u.role.is_none_or(Role::takes_entity)) {
            return Some(ActRuling::refuse(RefuseReason::ThingNotSeen, u.role));
        }
        let staged = facts.myself().and_then(|me| self.stage.get(me, &plan.frame.cls));
        if let Some(r) = staged.as_ref().and_then(|s| s.refusal()) {
            let mut out = ActRuling::refuse(r.coarse, r.role);
            out.attempt = r.attempt;
            return Some(out);
        }
        let sp = &facts.species;
        if m.speech && !sp.speech && !m.beast_form {
            return Some(ActRuling::refuse(RefuseReason::SpeciesCannot, None));
        }
        if m.hands > 0 && sp.hands < m.hands.min(2) && !(sp.mouth && m.hands == 1) {
            return Some(ActRuling::refuse(RefuseReason::BodyNoHands, None));
        }
        if m.fine && !sp.fine {
            return Some(ActRuling::refuse(RefuseReason::SpeciesCannot, None));
        }
        // The typed engine judges the seller of a staged purchase itself.
        if m.to_actor && staged.is_none() {
            if let Err(role) = purchase(plan, facts, facts.myself()) {
                return Some(ActRuling::refuse(RefuseReason::ThingNone, Some(role)));
            }
        }
        // Legs that do not carry him: the reason of the Go move. The staged engine asks for the legs itself.
        if m.on_foot && staged.is_none() && facts.body.speed_m_s.is_some_and(|v| v <= 0.0) {
            return Some(ActRuling::refuse(RefuseReason::BodyPosture, None));
        }
        let mut r = core.clone();
        if m.on_foot {
            r.skill = None;
            r.difficulty = Difficulty::Average;
        }
        if let Some(s) = m.skill {
            r.skill = Some(s);
            r.difficulty = m.difficulty;
        }
        // A staged sale carries the offences of the typed engine.
        if m.sells && staged.is_none() {
            r.quals.extend(theft_by_sale(plan, facts).filter(|o| !core.quals.contains(o)));
        }
        Some(r)
    }
    fn cost_extra(&self, plan: &Plan, facts: &Facts, base_s: f64) -> f64 {
        let Some(m) = self.meta.get(&plan.frame.cls) else { return base_s };
        if let Some((s, _)) = facts.myself().and_then(|me| self.stage.get(me, &plan.frame.cls)).and_then(|s| s.price()) {
            return s;
        }
        if m.seconds > 0.0 {
            // Fine work (a key in a lock) is hand work, also in a class that names no grasp.
            let manual = if m.hands > 0 || m.fine { facts.manual_factor() } else { 1.0 };
            m.seconds * manual / facts.tempo()
        } else {
            base_s
        }
    }
    fn met_extra(&self, plan: &Plan, facts: &Facts, base: Option<f64>) -> Option<f64> {
        if let Some(met) = facts.myself().and_then(|me| self.stage.get(me, &plan.frame.cls)).and_then(|s| s.met_value()) {
            return Some(met);
        }
        self.meta.get(&plan.frame.cls).and_then(|m| m.met).or(base)
    }
    fn difficulty_shift(&self, plan: &Plan, facts: &Facts) -> i8 {
        let Some(m) = self.meta.get(&plan.frame.cls) else { return 0 };
        if m.skill.is_none() {
            return 0;
        }
        let b = &facts.body;
        let mut s = 0i8;
        if !facts.place.lux_ok && (m.hands > 0 || m.skill == Some(SkillId::ATTENTION)) {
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
    fn outcome_extra(&self, plan: &Plan, degree: Degree, facts: &Facts, actor: we_core::id::ActorId, _n: u64, out: &mut Vec<ActEffect>) {
        let Some(m) = self.meta.get(&plan.frame.cls) else { return };
        if m.keep_owner {
            // 'transfer_possession' passes the ownership of the actor's own thing; this class does not.
            out.retain(|e| !matches!(e, ActEffect::OwnerChange { .. }));
        }
        if let Some(thing) = role_entity(plan, Role::Patient).filter(|_| m.to_actor) {
            // The core 'exchange' handed the thing to the seller: the wrong way round for a purchase.
            out.retain(|e| !matches!(e, ActEffect::MoveEntity { entity, .. } | ActEffect::OwnerChange { entity, .. } if entity == thing));
        }
        if let Some(s) = self.stage.remove(actor, &plan.frame.cls) {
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
                        *p = facts.place.id;
                    }
                    out.push(a);
                }
            }
            self.stage.finish(actor, &plan.frame.cls, run);
            return;
        }
        if degree.value() >= 1 {
            // 'judge_extra' refuses a purchase that is none; without that ruling it still moves nothing.
            if m.to_actor {
                if let Ok(thing) = purchase(plan, facts, Some(actor)) {
                    out.push(ActEffect::MoveEntity { entity: thing.clone(), to: MoveTo::WithActor(actor) });
                    out.push(ActEffect::OwnerChange { entity: thing.clone(), to: Ent::Actor(actor) });
                }
            }
            for (t, life) in &m.traces {
                out.push(ActEffect::Trace { place: facts.place.id, kind: trace_kind(t.as_str()), key: t.clone(), channel: trace_channel(t.as_str()), by: actor, life: *life });
            }
        }
    }
}

/// Lower a family trace, keeping its exact key; None when the key is no valid 'TraceKey'.
pub fn lower_trace(t: &Trace) -> Option<ActEffect> {
    let key = TraceKey::new(t.kind.as_str()).ok()?;
    Some(ActEffect::Trace { place: t.place, kind: trace_kind(&t.kind), key, channel: trace_channel(&t.kind), by: t.by, life: life_of_minutes(t.fade_min) })
}

/// [NEW] Lower a typed journal row to the act pipeline's effect where one exists, for the staged
/// outcome hook. Time is left out (the pipeline charges its own); rows with no 'ActEffect' variant
/// stay in the typed outcome the world takes with 'SocialFamily::take_outcome'. An item handed to a person's
/// hand (a stake, a purchase) goes with the pipeline's effects, in order with its owner change.
///
/// These rows also stay in the typed outcome (None), because an 'ActEffect' would cut them short or put
/// them in the wrong store (the rules of 'contract::lower_one_in'):
/// - a state that carries values (who stole it, which rope ties it): 'StateChange' holds only the key;
/// - a flag of an actor (in_water, swept): he has several at once, and the open-state store that
///   'StateChange' ends in keeps one key per entity;
/// - "hidden" of an item: a flag of the item record ('Effect::ItemHidden'), not its open state;
/// - a fact that carries values, or that was not seen (heard, inferred): 'Learn' holds only the topic, and
///   the world stores it as a bare fact the actor saw;
/// - an item put in another slot of a person (bag, belt, worn): 'MoveEntity' always means the hand.
pub fn lower_act(e: &SocEffect) -> Option<ActEffect> {
    use crate::contract::known_source;
    use we_acts::outcome::KnowRef;
    use we_contracts::scales::MemorySource;
    Some(match e {
        SocEffect::Posture { who, to } => ActEffect::Posture { who: *who, to: Some(*to) },
        SocEffect::SkillUsed { who, skill } => ActEffect::SkillUsed { who: *who, skill: *skill },
        SocEffect::State { who: Ent::Actor(_), .. } => return None,
        SocEffect::State { who: Ent::Item(_), key, .. } if key == "hidden" => return None,
        SocEffect::State { who, key, on: true, vals } if vals.is_empty() => ActEffect::StateChange { entity: who.clone(), from: None, to: we_contracts::keys::StateKey::new(key.clone()).ok()? },
        SocEffect::Item { item: item @ Ent::Item(_), to: to @ Ent::Actor(_), slot, .. } if matches!(slot.as_deref(), None | Some("hand")) => ActEffect::MoveEntity { entity: item.clone(), to: MoveTo::At(to.clone()) },
        SocEffect::Owner { item, to: Some(a) } => ActEffect::OwnerChange { entity: item.clone(), to: Ent::Actor(*a) },
        SocEffect::Known { who, key, vals } if vals.is_empty() && known_source(key, vals) == MemorySource::Seen => ActEffect::Learn { who: *who, about: KnowRef::Topic(key.clone()) },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paf::{PafFacts, PafFrame, TraceBase, TraceSense};
    use crate::staging::Staged;
    use we_contracts::acts::{ActFrame, EntityFacts};
    use we_contracts::effect::Effect;
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{EntityKind, FrameSource, PersonSlot};
    use we_core::id::{ActorId, ItemId, PersonId, PlaceId};

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    /// An act of person 1 on item 5 of 'owner' with the class's own plan; 'others' fill the other roles.
    fn act_on_item(fam: &SocialFamily, cls: &str, owner: Option<ActorId>, others: &[(Role, Ent)]) -> (Plan, Facts) {
        let thing = Ent::Item(ItemId(5));
        let mut e = we_acts::entity(EntityKind::Thing, &["grabbable"]);
        (e.held, e.mine, e.owner) = (true, owner == Some(p(1)), owner);
        let mut facts = facts_of_me().with_entity(thing.clone(), e);
        let mut roles: BTreeMap<Role, RoleFill> = [(Role::Patient, RoleFill::Entity(thing))].into_iter().collect();
        for (role, who) in others {
            // Person 1 is in the facts already, as Myself.
            if *who != Ent::Actor(p(1)) {
                let kind = if matches!(who, Ent::Actor(_)) { EntityKind::Person } else { EntityKind::Place };
                facts = facts.with_entity(who.clone(), we_acts::entity(kind, &["alive"]));
            }
            roles.insert(*role, RoleFill::Entity(who.clone()));
        }
        let id = ClassId::new(format!("{}.{cls}", fam.id.as_str())).unwrap();
        let def = fam.classes().iter().find(|c| c.id == id).unwrap();
        let steps = def.plan.iter().map(|s| we_acts::Step { prim: s.prim, roles: roles.clone(), work: 1.0 }).collect();
        (Plan { frame: ActFrame { cls: id, lemma: None, roles, unbound: vec![], source: FrameSource::Menu }, steps }, facts)
    }

    /// The contract of an act of person 1: its plan through the core outcome and the family hook.
    fn contract_of_plan(fam: &SocialFamily, plan: &Plan, facts: &Facts) -> Vec<Effect> {
        let cat = we_acts::ActsCatalog::standard();
        let ctx = we_acts::OutcomeCtx { cat: &cat, actor: p(1), facts, ruling: None, place: None, n: 1 };
        let mut fx = we_acts::outcome(&ctx, plan, None, 1.0).effects;
        fam.outcome_extra(plan, Degree::Critical, facts, p(1), 1, &mut fx);
        we_acts::lower(&fx, facts)
    }

    /// The contract of an act of person 1 on item 5 of 'owner' with person 2 in 'role'.
    fn contract_of(fam: &SocialFamily, cls: &str, owner: ActorId, role: Role) -> Vec<Effect> {
        let (plan, facts) = act_on_item(fam, cls, Some(owner), &[(role, Ent::Actor(p(2)))]);
        contract_of_plan(fam, &plan, &facts)
    }

    /// Person 1 handing item 5 (his own, or person 3's) to person 2 as a class of the things family.
    fn hand_over(cls: &str, own: bool) -> Vec<Effect> {
        contract_of(&SocialFamily::things().unwrap(), cls, p(if own { 1 } else { 3 }), Role::Recipient)
    }

    /// The hands item 5 goes to and the owners it gets, in order.
    fn moves_and_owners(fx: &[Effect]) -> (Vec<ActorId>, Vec<Option<ActorId>>) {
        let to = fx.iter().filter_map(|e| match e {
            Effect::ItemMoved { item: ItemId(5), to: ItemAt::Person { slot: PersonSlot::Hand, holder } } => Some(*holder),
            _ => None,
        });
        let owners = fx.iter().filter_map(|e| match e {
            Effect::ItemOwner { item: ItemId(5), to } => Some(*to),
            _ => None,
        });
        (to.collect(), owners.collect())
    }

    /// s13 6.3.3: the buyer has the thing and owns it, whoever sells it and however the frame names him; a
    /// sale goes the other way. A purchase from nobody moves nothing.
    #[test]
    fn a_bought_thing_comes_to_the_buyer() {
        let things = SocialFamily::things().unwrap();
        for role in [Role::Recipient, Role::Source] {
            let fx = contract_of(&things, "buy", p(2), role);
            assert_eq!(moves_and_owners(&fx), (vec![p(1)], vec![Some(p(1))]), "{role:?}: {fx:?}");
        }
        let fx = contract_of(&things, "buy", p(2), Role::Destination);
        assert_eq!(moves_and_owners(&fx), (vec![], vec![]), "{fx:?}");
        let fx = contract_of(&things, "sell", p(1), Role::Recipient);
        assert_eq!(moves_and_owners(&fx), (vec![p(2)], vec![Some(p(2))]), "{fx:?}");
    }

    /// DECISIONS 64: a door act by the class table takes the class seconds times 'manual', a key in a lock too;
    /// talk does not wait for the hands.
    #[test]
    fn poor_hands_slow_a_key_in_a_lock_as_they_slow_a_door() {
        let things = SocialFamily::things().unwrap();
        for (cls, slowed) in [("open", 2.0), ("close", 2.0), ("lock", 2.0), ("unlock", 2.0), ("tie", 2.0), ("borrow", 1.0)] {
            let (plan, mut facts) = act_on_item(&things, cls, Some(p(1)), &[]);
            let sound = things.cost_extra(&plan, &facts, 999.0);
            assert_eq!(sound, things.meta(&plan.frame.cls).unwrap().seconds, "{cls}");
            facts.body.manual = 2.0;
            assert_eq!(things.cost_extra(&plan, &facts, 999.0), slowed * sound, "{cls}");
        }
    }

    /// s13 6.3.1 'source_here', 'seller_has': a purchase that names no person as the seller, or a thing that
    /// is not the named seller's, is refused with the reason, and moves nothing.
    #[test]
    fn a_purchase_needs_a_seller_whose_thing_it_is() {
        let things = SocialFamily::things().unwrap();
        let cat = we_acts::ActsCatalog::standard();
        let (me, seller, third) = (Ent::Actor(p(1)), Ent::Actor(p(2)), Ent::Actor(p(3)));
        let shop = Ent::Place(PlaceId(5));
        let cases: Vec<(Option<ActorId>, Vec<(Role, Ent)>, Option<Role>)> = vec![
            (Some(p(2)), vec![(Role::Recipient, seller.clone())], None),
            (Some(p(2)), vec![(Role::Source, seller.clone())], None),
            // Bought from its owner for somebody else.
            (Some(p(3)), vec![(Role::Recipient, seller.clone()), (Role::Source, third)], None),
            // Nobody sells it: no role, a shop, the buyer himself.
            (Some(p(2)), vec![], Some(Role::Recipient)),
            (Some(p(2)), vec![(Role::Source, shop.clone())], Some(Role::Recipient)),
            (Some(p(2)), vec![(Role::Recipient, shop)], Some(Role::Recipient)),
            (Some(p(1)), vec![(Role::Recipient, me)], Some(Role::Recipient)),
            // Not the seller's: a third person's, nobody's, the buyer's own.
            (Some(p(3)), vec![(Role::Recipient, seller.clone())], Some(Role::Patient)),
            (None, vec![(Role::Recipient, seller.clone())], Some(Role::Patient)),
            (Some(p(1)), vec![(Role::Recipient, seller)], Some(Role::Patient)),
        ];
        for (owner, others, lacks) in cases {
            let (plan, facts) = act_on_item(&things, "buy", owner, &others);
            let core = we_acts::judge(&cat, &plan, &facts);
            assert!(core.ok, "the core does not know the seller: {core:?}");
            let r = things.judge_extra(&plan, &facts, &core).unwrap();
            let want = lacks.map(|role| (RefuseReason::ThingNone, Some(role)));
            assert_eq!((!r.ok).then_some((r.reason.unwrap_or(RefuseReason::Unclear), r.role)), want, "{owner:?} {others:?}");
            let got = moves_and_owners(&contract_of_plan(&things, &plan, &facts));
            let bought = if lacks.is_none() { (vec![p(1)], vec![Some(p(1))]) } else { (vec![], vec![]) };
            assert_eq!(got, bought, "{owner:?} {others:?}");
        }
        // Only a purchase asks for a seller: the actor sells his own thing.
        let (plan, facts) = act_on_item(&things, "sell", Some(p(1)), &[(Role::Recipient, Ent::Actor(p(2)))]);
        assert!(things.judge_extra(&plan, &facts, &we_acts::judge(&cat, &plan, &facts)).unwrap().ok);
    }

    /// s11 3.3, PY-BUG-4 and PY-BUG-10: a name that resolved to nothing is refused as not seen, though no
    /// step reads its role; a text role names nobody.
    #[test]
    fn an_unresolved_name_is_not_seen() {
        use we_contracts::acts::Unbound;
        let cat = we_acts::ActsCatalog::standard();
        let judged = |fam: &SocialFamily, cls: &str, unbound: Vec<Unbound>| {
            let (mut plan, facts) = act_on_item(fam, cls, Some(p(1)), &[]);
            plan.frame.unbound = unbound;
            let core = we_acts::judge(&cat, &plan, &facts);
            assert!(core.ok, "{cls}: {core:?}");
            let r = fam.judge_extra(&plan, &facts, &core).unwrap();
            (r.ok, r.reason, r.role)
        };
        let paf = SocialFamily::play_art_faith().unwrap();
        let unseen = |role| (false, Some(RefuseReason::ThingNotSeen), role);
        assert_eq!(judged(&paf, "contest", vec![Unbound::role(Role::Recipient, "ghost")]), unseen(Some(Role::Recipient)));
        assert_eq!(judged(&paf, "contest", vec![Unbound::any("ghost")]), unseen(None));
        assert_eq!(judged(&paf, "contest", vec![Unbound::role(Role::Topic, "ghost")]), (true, None, None));
        assert_eq!(judged(&paf, "contest", vec![]), (true, None, None));
    }

    /// s13 6.3.5 'sell': the owner of a thing somebody else sells is robbed; society never forbids it.
    #[test]
    fn selling_a_thing_of_somebody_else_is_a_theft_from_the_owner() {
        let things = SocialFamily::things().unwrap();
        let cat = we_acts::ActsCatalog::standard();
        let buyer = [(Role::Recipient, Ent::Actor(p(2)))];
        let quals = |cls: &str, owner: Option<ActorId>, agreed: bool| {
            let (plan, mut facts) = act_on_item(&things, cls, owner, &buyer);
            if agreed {
                facts.consent.extend(owner);
            }
            let r = things.judge_extra(&plan, &facts, &we_acts::judge(&cat, &plan, &facts)).unwrap();
            assert!(r.ok, "{cls} {owner:?}: {r:?}");
            r.quals
        };
        assert_eq!(quals("sell", Some(p(3)), false), vec![we_acts::Offence { kind: OffenceKind::Stole, victim: p(3) }]);
        // His own thing, nobody's, the buyer's, and one its owner agreed to sell.
        for (owner, agreed) in [(Some(p(1)), false), (None, false), (Some(p(2)), false), (Some(p(3)), true)] {
            assert_eq!(quals("sell", owner, agreed), vec![], "{owner:?} {agreed}");
        }
        // The buyer of the seller's thing steals nothing.
        assert_eq!(quals("buy", Some(p(2)), false), vec![]);
    }

    /// Owner, 26 Dec 2026: who can walk arrives, at any dice; legs that do not carry him are the named cause that
    /// stops him. Running is still rolled, and its fall hurts a leg.
    #[test]
    fn plain_going_is_not_rolled() {
        use we_acts::{ActWound, ActsStore, AttemptCtx, Families, FixedRoller, JudgeRules, Rolled, WoundSite};
        use we_contracts::scales::Feel;
        let motion = SocialFamily::motion().unwrap();
        let mut families = Families::new();
        families.register(&motion).unwrap();
        let cat = families.catalog().unwrap();
        let away = Ent::Place(PlaceId(6));
        let facts = facts_of_me().with_entity(away.clone(), we_acts::entity(EntityKind::Place, &[]));
        let roller = FixedRoller(Rolled::Degree(Degree::Fumble));
        let ctx = AttemptCtx { cat: &cat, families: &families, rules: JudgeRules::default(), now: we_core::time::Instant::at_minute(100), step_s: None, roller: &roller, observers: &[] };
        let go = |cls: &str, facts: &Facts| {
            let frame = ActFrame { cls: ClassId::new(format!("motion.{cls}")).unwrap(), lemma: None, roles: [(Role::Destination, RoleFill::Entity(away.clone()))].into_iter().collect(), unbound: vec![], source: FrameSource::Free };
            ActsStore::new().attempt(&ctx, &mut we_core::id::IdAlloc::default(), p(1), facts, &frame)
        };
        let mut lame = facts.clone();
        lame.body.speed_m_s = Some(0.0);
        for cls in ["walk", "travel", "approach", "retreat", "carry"] {
            let rep = go(cls, &facts);
            assert_eq!((rep.observation.done, rep.observation.feel, rep.ledger.degree), (true, Feel::Done, None), "{cls}: {rep:?}");
            assert!(rep.contract.iter().any(|e| matches!(e, Effect::Move { .. })), "{cls}: {:?}", rep.contract);
            let rep = go(cls, &lame);
            assert_eq!(rep.observation.refused.map(|r| r.reason), Some(RefuseReason::BodyPosture), "{cls}");
        }
        let rep = go("run", &facts);
        assert_eq!((rep.observation.done, rep.observation.feel), (false, Feel::Hurt));
        assert!(rep.effects.iter().any(|e| matches!(e, ActEffect::Wound { kind: ActWound::Bruise, site: WoundSite::Leg, .. })), "{:?}", rep.effects);
    }

    /// An agreement about a thing hands nothing over and passes no owner (s13 7).
    #[test]
    fn negotiating_over_a_thing_moves_nothing() {
        let talk = SocialFamily::talk().unwrap();
        for owner in [p(1), p(3)] {
            let fx = contract_of(&talk, "negotiate", owner, Role::Recipient);
            assert_eq!(moves_and_owners(&fx), (vec![], vec![]), "{owner:?}: {fx:?}");
        }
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
    fn the_class_table_and_the_things_engine_agree_on_the_owner() {
        // s13 6.3.7: the engine passes the owner of an own thing in exactly the handing classes whose
        // adapter does not keep it.
        use crate::things::{run, Slot, XCls, XEnt, XFacts, XFrame, XItem};
        use we_contracts::scales::ItemKind;
        let fam = SocialFamily::things().unwrap();
        for c in [XCls::Give, XCls::Gift, XCls::Lend, XCls::Return] {
            let knife = XItem::new("knife", ItemKind::Tool, Slot::Hand, Ent::Actor(p(1)), 0.2).owned(p(1));
            let mut x = XFacts::new(p(1)).with(ItemId(5), knife);
            x.place = Some(PlaceId(5));
            x.present = vec![p(1), p(2)];
            let f = XFrame::new(c, p(1)).p(XEnt::Item(ItemId(5))).to(p(2));
            let r = run(&f, &x, &FixedPhysics::degree(Degree::Success), &RollCtx::new(THINGS, c.key(), p(1), None, 1000, 7));
            assert!(r.ok, "{}: {r:?}", c.key());
            let passed = r.effects.iter().any(|e| matches!(e, SocEffect::Owner { .. }));
            let m = fam.meta(&ClassId::new(format!("{THINGS}.{}", c.key())).unwrap()).unwrap();
            assert_eq!(passed, !m.keep_owner, "{}: {:?}", c.key(), r.effects);
        }
    }

    /// A staged act of person 1 through the outcome hook at a degree: the contract effects the world gets
    /// from the pipeline, and the rows of the typed outcome that 'lower_act' leaves to it.
    fn staged_run(fam: &SocialFamily, s: Staged, degree: Degree) -> (Vec<Effect>, Vec<SocEffect>) {
        let c = fam.stage(s).unwrap();
        let plan = Plan { frame: ActFrame { cls: c.clone(), lemma: None, roles: BTreeMap::new(), unbound: vec![], source: FrameSource::Menu }, steps: vec![] };
        let facts = facts_of_me();
        let mut out = Vec::new();
        fam.outcome_extra(&plan, degree, &facts, p(1), 7, &mut out);
        let o = fam.take_outcome(p(1), &c).unwrap().outcome.unwrap();
        (we_acts::lower(&out, &facts), o.effects.into_iter().filter(|e| lower_act(e).is_none()).collect())
    }

    fn plain(who: Ent, key: &str) -> SocEffect {
        SocEffect::State { who, key: key.into(), on: true, vals: Vals::new() }
    }

    /// The stake of a staged game goes with the act's own effects: into the winner's hand, and his unless it
    /// was a third person's.
    #[test]
    fn a_staged_game_hands_the_stake_over_in_the_pipeline() {
        let fam = SocialFamily::play_art_faith().unwrap();
        for (owner, degree, winner, owners) in [
            (p(1), Degree::Failure, p(2), vec![Some(p(2))]),
            (p(3), Degree::Failure, p(2), vec![]),
            (p(1), Degree::Success, p(1), vec![Some(p(1))]),
        ] {
            let stake = Ent::Item(ItemId(5));
            let mut f = PafFrame::new("dice", p(1));
            f.recipient = Some(p(2));
            f.material = Some(stake.clone());
            let mut x = PafFacts { partners: Some(vec![p(2)]), ..PafFacts::default() };
            x.owners.insert(stake, owner);
            let (fx, left) = staged_run(&fam, Staged::Paf { f, x, roll: RollCtx::new(PAF, "dice", p(1), None, 1000, 7) }, degree);
            assert_eq!(moves_and_owners(&fx), (vec![winner], owners), "{owner:?} {degree:?}: {fx:?}");
            assert!(!left.iter().any(|e| matches!(e, SocEffect::Item { .. } | SocEffect::Owner { .. })), "{left:?}");
        }
    }

    #[test]
    fn lower_act_hands_over_only_into_the_hand() {
        let row = |to: Ent, slot: Option<&str>| lower_act(&SocEffect::Item { item: Ent::Item(ItemId(5)), from: None, to, slot: slot.map(str::to_string) });
        let handed = Some(ActEffect::MoveEntity { entity: Ent::Item(ItemId(5)), to: MoveTo::At(Ent::Actor(p(2))) });
        assert_eq!(row(Ent::Actor(p(2)), Some("hand")), handed);
        assert_eq!(row(Ent::Actor(p(2)), None), handed);
        assert_eq!(row(Ent::Actor(p(2)), Some("bag")), None);
        assert_eq!(row(Ent::Place(PlaceId(5)), None), None);
    }

    #[test]
    fn a_staged_ford_fumble_keeps_every_flag_of_the_actor() {
        use crate::motion::{EntKind, MActor, MCls, MFacts, MFrame, PEnt};
        let mut zone = PEnt::new(EntKind::Zone, Ent::Item(ItemId(1))).at(10.0);
        (zone.depth_m, zone.flow_ms, zone.crossing_m) = (Some(0.5), Some(0.2), Some(20.0));
        let s = Staged::Motion {
            f: MFrame::new(MCls::Ford, p(1)).dest(Ent::Item(ItemId(1))),
            x: MFacts::new(MActor::human(p(1))).with(zone),
            roll: RollCtx::new(MOTION, "ford", p(1), None, 1000, 7),
        };
        let (fx, left) = staged_run(&SocialFamily::motion().unwrap(), s, Degree::Fumble);
        // One open state per entity: "swept" would have replaced "in_water".
        assert!(!fx.iter().any(|e| matches!(e, Effect::EntityState { .. })), "{fx:?}");
        for key in ["in_water", "swept"] {
            assert!(left.contains(&plain(Ent::Actor(p(1)), key)), "{key}: {left:?}");
        }
    }

    #[test]
    fn a_staged_put_in_leaves_the_hidden_flag_to_the_item_record() {
        use crate::things::{Slot, XCls, XEnt, XFacts, XFrame, XItem};
        use we_contracts::scales::{ItemKind, ItemSize};
        let (knife, chest) = (ItemId(1), ItemId(2));
        let mut x = XFacts::new(p(1))
            .with(knife, XItem::new("knife", ItemKind::Tool, Slot::Hand, Ent::Actor(p(1)), 0.2))
            .with(chest, XItem::new("chest", ItemKind::Container, Slot::Place, Ent::Place(PlaceId(5)), 20.0).sized(ItemSize::Large).as_container());
        x.place = Some(PlaceId(5));
        x.present = vec![p(1)];
        x.store.open.insert(chest, true);
        let f = XFrame::new(XCls::PutIn, p(1)).p(XEnt::Item(knife)).dest(XEnt::Item(chest));
        let s = Staged::Things { f, x, roll: RollCtx::new(THINGS, "put_in", p(1), None, 1000, 7) };
        let (fx, left) = staged_run(&SocialFamily::things().unwrap(), s, Degree::Success);
        assert!(!fx.iter().any(|e| matches!(e, Effect::EntityState { .. })), "{fx:?}");
        assert!(left.contains(&plain(Ent::Item(knife), "hidden")), "{left:?}");
    }

    #[test]
    fn lower_act_learns_only_a_bare_fact_that_was_seen() {
        use we_acts::outcome::KnowRef;
        let row = |key: &str, vals: Vals| SocEffect::Known { who: p(1), key: key.into(), vals };
        assert_eq!(lower_act(&row("item:i5", Vals::new())), Some(ActEffect::Learn { who: p(1), about: KnowRef::Topic("item:i5".into()) }));
        // The fields of the mark, the hearing and the reckoning have no place in a 'Learn'.
        assert_eq!(lower_act(&row("mark:i5", vals(vec![("kind", Val::Text("notch".into()))]))), None);
        assert_eq!(lower_act(&row(&format!("said.{}.oath", p(2)), Vals::new())), None);
        assert_eq!(lower_act(&row("reckon:area", Vals::new())), None);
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

    /// A key that is a valid 'TraceKey' and has no row in the trace table (a misspelling) is refused at the
    /// build; it would be laid with a guessed sense and life.
    #[test]
    fn a_trace_without_a_table_row_fails_the_build() {
        let good = crate::paf::class("offering").unwrap();
        assert!(TraceKey::new("smoke_smel").is_ok());
        let mut c = good.clone();
        c.variants.get_mut("burn").unwrap().traces = Some(vec!["ash".into(), "smoke_smel".into()]);
        let e = SocialFamily::paf_of(&[c]).unwrap_err();
        assert!(e.contains("offering/burn") && e.contains("smoke_smel"), "{e}");
        let mut c = good.clone();
        c.traces = vec!["smoke_smel".into()];
        let e = SocialFamily::paf_of(&[c]).unwrap_err();
        assert!(e.contains("offering") && e.contains("smoke_smel"), "{e}");
    }

    /// Generic facts of an act of person 1 at place 5.
    fn facts_of_me() -> Facts {
        let me = EntityFacts { kind: EntityKind::Myself, words: vec![], props: vec![], reach: true, held: false, mass_kg: None, owner: None, state: None, mine: true, item_kind: None };
        let mut facts = we_acts::human_facts().with_entity(Ent::Actor(p(1)), me);
        facts.place.id = Some(PlaceId(5));
        facts
    }

    /// The traces the outcome hook lays for a staged play/art/faith act of person 1 at place 5; the typed
    /// facts do not name the place, so it comes from the generic facts.
    fn staged_traces(cls: &str, manner: Option<&str>) -> Vec<ActEffect> {
        let fam = SocialFamily::play_art_faith().unwrap();
        let mut f = PafFrame::new(cls, p(1));
        f.manner = manner.map(str::to_string);
        let c = fam.stage(Staged::Paf { f, x: PafFacts::default(), roll: RollCtx::new(PAF, cls, p(1), None, 1000, 7) }).unwrap();
        let plan = Plan { frame: ActFrame { cls: c, lemma: None, roles: BTreeMap::new(), unbound: vec![], source: FrameSource::Menu }, steps: vec![] };
        let mut out = Vec::new();
        fam.outcome_extra(&plan, Degree::Success, &facts_of_me(), p(1), 7, &mut out);
        out.retain(|e| matches!(e, ActEffect::Trace { .. }));
        out
    }

    #[test]
    fn a_staged_act_lays_its_exact_trace_keys() {
        // REQ-TRACEKEY on the path the world runs: the exact key, not the key of the coarse kind.
        let trace = |key: &str, kind: TraceKind, base: TraceBase| ActEffect::Trace {
            place: Some(PlaceId(5)),
            kind,
            key: TraceKey::new(key).unwrap(),
            channel: we_acts::trace::channel_of(kind),
            by: p(1),
            life: Some(Span((base.life_min() * 60_000.0) as i64)),
        };
        assert_eq!(staged_traces("dance", None), vec![trace("trampled", TraceKind::Footprint, TraceBase::Footprint)]);
        // The variant's own list, not the class's (which is empty).
        assert_eq!(staged_traces("offering", Some("burn")), vec![trace("ash", TraceKind::Ash, TraceBase::Ash), trace("smoke_smell", TraceKind::Smell, TraceBase::Smell)]);
    }

    /// ACTS-2: the outcome hook runs the staging of the actor it is told, also when the facts have no
    /// Myself entity and the core outcome is empty, and leaves the staging of anybody else alone.
    #[test]
    fn a_staged_act_runs_for_the_actor_of_the_hook() {
        let fam = SocialFamily::play_art_faith().unwrap();
        let c = fam.stage(Staged::Paf { f: PafFrame::new("dance", p(1)), x: PafFacts::default(), roll: RollCtx::new(PAF, "dance", p(1), None, 1000, 7) }).unwrap();
        let plan = Plan { frame: ActFrame { cls: c.clone(), lemma: None, roles: BTreeMap::new(), unbound: vec![], source: FrameSource::Menu }, steps: vec![] };
        let bare = we_acts::human_facts();
        assert_eq!(bare.myself(), None);
        let traces_by = |actor: ActorId| -> Vec<ActorId> {
            let mut out = Vec::new();
            fam.outcome_extra(&plan, Degree::Success, &bare, actor, 7, &mut out);
            out.into_iter().filter_map(|e| if let ActEffect::Trace { by, .. } = e { Some(by) } else { None }).collect()
        };
        // Person 2 dances by the class table: the staged dance is not his.
        assert_eq!(traces_by(p(2)), vec![p(2)]);
        assert!(fam.take_outcome(p(2), &c).is_none());
        assert!(fam.staged(p(1), &c).is_some());
        assert_eq!(traces_by(p(1)), vec![p(1)]);
        assert!(fam.staged(p(1), &c).is_none());
        assert!(fam.take_outcome(p(1), &c).unwrap().outcome.is_some());
    }

    /// ACTS-2: the bought thing comes to the actor of the hook, also when the facts have no Myself entity.
    #[test]
    fn a_bought_thing_comes_to_the_actor_of_the_hook() {
        let things = SocialFamily::things().unwrap();
        let (plan, mut facts) = act_on_item(&things, "buy", Some(p(2)), &[(Role::Recipient, Ent::Actor(p(2)))]);
        facts.entities.remove(&Ent::Actor(p(1)));
        assert_eq!(facts.myself(), None);
        let mut out = Vec::new();
        things.outcome_extra(&plan, Degree::Success, &facts, p(1), 1, &mut out);
        let thing = Ent::Item(ItemId(5));
        assert_eq!(out, vec![ActEffect::MoveEntity { entity: thing.clone(), to: MoveTo::WithActor(p(1)) }, ActEffect::OwnerChange { entity: thing, to: Ent::Actor(p(1)) }]);
    }

    #[test]
    fn generic_traces_keep_the_life_and_sense_of_their_family() {
        // The class-table path lays what the typed engine would, not a flat day.
        let laid = |fam: &SocialFamily, cls: &str| -> Vec<(String, Channel, Option<Span>)> {
            let plan = Plan { frame: ActFrame { cls: ClassId::new(cls).unwrap(), lemma: None, roles: BTreeMap::new(), unbound: vec![], source: FrameSource::Menu }, steps: vec![] };
            let mut out = Vec::new();
            fam.outcome_extra(&plan, Degree::Success, &we_acts::human_facts(), p(1), 1, &mut out);
            out.into_iter().filter_map(|e| if let ActEffect::Trace { key, channel, life, .. } = e { Some((key.as_str().to_string(), channel, life)) } else { None }).collect()
        };
        let half_day = Some(Span::minutes(720));
        assert_eq!(laid(&SocialFamily::talk().unwrap(), "talk_society.hug"), [("scent_transfer".to_string(), Channel::Smell, half_day)]);
        assert_eq!(laid(&SocialFamily::play_art_faith().unwrap(), "play_art_faith.dance"), [("trampled".to_string(), Channel::Sight, half_day)]);
        assert_eq!(laid(&SocialFamily::knowledge().unwrap(), "knowledge.draw_sign"), [("mark".to_string(), Channel::Sight, half_day)]);
        // Every row of the family trace table names a sense, and the trace keeps it.
        for (k, d) in crate::paf::traces_table() {
            let want = match d.sense {
                TraceSense::See => Channel::Sight,
                TraceSense::Smell => Channel::Smell,
            };
            assert_eq!(trace_channel(k), want, "{k}");
        }
    }

    #[test]
    fn the_declared_sense_of_a_trace_wins_over_its_coarse_kind() {
        // No row of today's table differs from its coarse kind, so the rule is tested on senses that do.
        assert_eq!(channel_for(Some(TraceSense::Smell), "blood_stain"), Channel::Smell);
        assert_eq!(channel_for(Some(TraceSense::See), "smoke_smell"), Channel::Sight);
        assert_eq!(channel_for(None, "smoke_smell"), Channel::Smell);
        assert_eq!(channel_for(None, "blood_stain"), Channel::Sight);
    }

    #[test]
    fn lower_trace_refuses_a_key_that_is_no_trace_key() {
        let t = |kind: &str| Trace { place: Some(PlaceId(5)), kind: kind.into(), on: None, by: p(1), fade_min: 10.0, strength: 0.5, meaning: None };
        assert!(matches!(lower_trace(&t("trampled")), Some(ActEffect::Trace { key, .. }) if key.as_str() == "trampled"));
        assert_eq!(lower_trace(&t("Not A Key")), None);
    }
}
