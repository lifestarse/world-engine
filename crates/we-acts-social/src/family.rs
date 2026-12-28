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
use crate::staging::Staged;
use std::collections::BTreeMap;
use we_acts::outcome::MoveTo;
use we_acts::{
    ActEffect, ActFamily, ActRuling, ClassDef, Facts, FamilyId, Plan, Prim, StepBind, StepTemplate,
};
use we_contracts::acts::RoleFill;
use we_contracts::effect::OffenceKind;
use we_contracts::effect::TraceKind;
use we_contracts::keys::{ClassId, TraceKey};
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
        ClassMeta {
            skill,
            difficulty,
            seconds,
            met: Some(met.value()),
            hands: 0,
            speech: false,
            beast_form: true,
            traces: Vec::new(),
            fine: false,
            keep_owner: false,
            to_actor: false,
            sells: false,
            on_foot: false,
        }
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
    let mut v: Vec<StepTemplate> = prims
        .iter()
        .map(|p| StepTemplate {
            prim: *p,
            bind: StepBind::AllKnown,
        })
        .collect();
    if v.is_empty() {
        v.push(StepTemplate {
            prim: Prim::KeepDoing,
            bind: StepBind::AllKnown,
        });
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
    } else if has(&[
        "debris",
        "crumbs",
        "ends",
        "stems",
        "litter",
        "left",
        "cairn",
        "marker",
        "leftovers",
        "disorder",
        "bits",
        "scratch",
        "arrow",
    ]) {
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
    Ok((
        TraceKey::new(key).map_err(|e| e.to_string())?,
        life_of_minutes(fade_min),
    ))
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
fn purchase<'p>(
    plan: &'p Plan,
    facts: &Facts,
    me: Option<we_core::id::ActorId>,
) -> Result<&'p Ent, Role> {
    let sellers: Vec<_> = [Role::Recipient, Role::Source]
        .into_iter()
        .filter_map(|r| role_entity(plan, r)?.actor())
        .filter(|a| Some(*a) != me)
        .collect();
    if sellers.is_empty() {
        return Err(Role::Recipient);
    }
    let thing = role_entity(plan, Role::Patient).ok_or(Role::Patient)?;
    let owner = facts.entity(thing).and_then(|e| e.owner);
    if owner.is_some_and(|o| sellers.contains(&o)) {
        Ok(thing)
    } else {
        Err(Role::Patient)
    }
}

/// The theft in a class-table sale (s13 6.3.5, 'things::offences_of'): the actor sells a thing that is
/// somebody else's. The owner who gets his own thing back, or who agreed to the sale, is no victim.
fn theft_by_sale(plan: &Plan, facts: &Facts) -> Option<we_acts::Offence> {
    let named = role_entity(plan, Role::Patient)?;
    let thing = facts.entity(named)?;
    let owner = thing.owner.filter(|_| !thing.mine)?;
    let buyer = role_entity(plan, Role::Recipient).and_then(Ent::actor);
    let fair =
        facts.myself() == Some(owner) || buyer == Some(owner) || facts.consent.contains(&owner);
    let item = if let Ent::Item(i) = named {
        Some(*i)
    } else {
        None
    };
    (!fair).then_some(we_acts::Offence {
        kind: OffenceKind::Stole,
        victim: owner,
        item,
    })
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
    use crate::knowledge::{KCheck, KCls};
    match c.check {
        // A lesson is spoken.
        _ if c.cls == KCls::Teach => vec![Prim::Say],
        KCheck::Delegate => vec![Prim::Say],
        _ if c.mark.is_some() => vec![Prim::WriteMark],
        _ => vec![Prim::Perceive],
    }
}

impl SocialFamily {
    fn build(
        id: &str,
        rows: Vec<(
            String,
            Vec<Prim>,
            ClassMeta,
            bool,
            Vec<u32>,
            Option<OffenceKind>,
        )>,
    ) -> Result<SocialFamily, String> {
        let fid = fam_id(id);
        let mut classes = Vec::new();
        let mut meta = BTreeMap::new();
        for (name, prims, m, durative, atus, offence) in rows {
            let cid = format!("{id}.{name}");
            let class_id = ClassId::new(cid.as_str()).map_err(|e| format!("{cid}: {e:?}"))?;
            classes.push(ClassDef {
                id: class_id.clone(),
                family: fid.clone(),
                vn_ref: None,
                plan: plan_of(&prims),
                work: 1.0,
                durative,
                atus,
                needs: Vec::new(),
                contact_offence: offence,
            });
            meta.insert(class_id, m);
        }
        Ok(SocialFamily {
            id: fid,
            classes,
            meta,
            stage: Default::default(),
        })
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
                (
                    c.key().to_string(),
                    prims,
                    m,
                    k.process,
                    Vec::new(),
                    offence,
                )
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
                let mut m = ClassMeta::new(
                    k.skill,
                    k.difficulty.unwrap_or(Difficulty::Average),
                    0.0,
                    k.met,
                );
                m.hands = k.hands;
                m.on_foot = matches!(
                    c,
                    MCls::Walk | MCls::Travel | MCls::Approach | MCls::Retreat | MCls::Carry
                );
                (
                    c.key().to_string(),
                    k.prims.to_vec(),
                    m,
                    k.process,
                    Vec::new(),
                    None,
                )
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
                m.traces = k
                    .mark
                    .into_iter()
                    .map(|t| class_trace(t, TRACE_DEFAULT_FADE_MIN))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((
                    c.key().to_string(),
                    knowledge_prims(&k),
                    m,
                    false,
                    Vec::new(),
                    None,
                ))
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
                    Some(act) => we_body::timing::timed_seconds(act, &adult, &params)
                        .ok_or_else(|| format!("{THINGS}.{}: no seconds of {act:?}", c.key()))?,
                    None => k.base_s,
                };
                let mut m = ClassMeta::new(None, Difficulty::Average, secs, k.met);
                m.hands = if k.pre.contains(&XPre::Hands2) {
                    2
                } else if k.pre.contains(&XPre::Grasp) {
                    1
                } else {
                    0
                };
                m.fine = k.pre.contains(&XPre::Fine);
                m.speech = k.pre.contains(&XPre::Speech);
                m.beast_form = !k.pre.contains(&XPre::Trade);
                m.keep_owner = keeps_owner(*c);
                m.to_actor = matches!(c, XCls::Buy);
                m.sells = matches!(c, XCls::Sell);
                let offence = matches!(c, XCls::Steal).then_some(OffenceKind::Stole);
                Ok((
                    c.key().to_string(),
                    things_prims(*c).to_vec(),
                    m,
                    false,
                    Vec::new(),
                    offence,
                ))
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
                    TalkCheck::Persuade(_) | TalkCheck::Consent => {
                        (Some(SkillId::PERSUASION), Difficulty::Average)
                    }
                    _ => (None, Difficulty::Average),
                };
                let mut m = ClassMeta::new(skill, diff, k.work_s, k.met);
                m.speech = wordy(&k) || k.delegate.is_some_and(|(v, _)| v == "say");
                m.beast_form = k.beast.is_some();
                m.hands = u8::from(k.needs.contains(&TNeed::Hands));
                m.traces = k
                    .trace
                    .into_iter()
                    .map(|(t, _)| class_trace(t, trace_fade_min(t)))
                    .collect::<Result<Vec<_>, _>>()?;
                // ATUS 120101 socialising and communicating [unverified: section-level code].
                Ok((
                    c.key().to_string(),
                    k.plan.to_vec(),
                    m,
                    false,
                    vec![120101],
                    k.offence.map(Offence::kind),
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut f = Self::build(TALK, rows)?;
        // As the typed plan ('talk::phased'): the one hugged, kissed or comforted is the patient of the touch, also
        // when the frame names him as the recipient only. Letting go of him lays no held thing down.
        for c in &mut f.classes {
            if c.plan.iter().any(|s| s.prim == Prim::BodyContact) {
                c.plan.retain(|s| s.prim != Prim::Release);
                for s in c.plan.iter_mut().filter(|s| s.prim == Prim::BodyContact) {
                    s.bind = StepBind::Explicit(vec![
                        (Role::Patient, Role::Recipient),
                        (Role::Patient, Role::Patient),
                    ]);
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
                    false => {
                        u8::from(c.species == Caps::Hands || c.needs.iter().any(|n| n == "hands1"))
                    }
                };
                m.speech = matches!(c.species, Caps::Speech);
                m.beast_form = matches!(c.species, Caps::Any);
                m.traces = c
                    .traces
                    .iter()
                    .map(|t| trace_life_min(t).and_then(|life| class_trace(t, life)))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| format!("{}: {e}", c.name))?;
                for (vn, v) in &c.variants {
                    for t in v.traces.iter().flatten() {
                        trace_life_min(t)
                            .and_then(|life| class_trace(t, life))
                            .map_err(|e| format!("{}/{vn}: {e}", c.name))?;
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
        Ok(vec![
            Self::violence()?,
            Self::motion()?,
            Self::knowledge()?,
            Self::things()?,
            Self::talk()?,
            Self::play_art_faith()?,
        ])
    }

    /// Class metadata.
    pub fn meta(&self, c: &ClassId) -> Option<&ClassMeta> {
        self.meta.get(c)
    }

    /// [NEW] Stage the typed facts of an act before running it through the pipeline (request 2
    /// workaround). The staged act must belong to this family and name one of its classes.
    pub fn stage(&self, s: crate::staging::Staged) -> Result<ClassId, String> {
        if s.family() != self.id.as_str() {
            return Err(format!(
                "staged {} act on the {} family",
                s.family(),
                self.id.as_str()
            ));
        }
        let c = s.class_id().ok_or_else(|| "bad class id".to_string())?;
        if !self.meta.contains_key(&c) {
            return Err(format!("unknown class {}", c.as_str()));
        }
        self.stage.put(s)
    }

    /// [NEW] Drop a staged act (the world cancelled it).
    pub fn unstage(
        &self,
        actor: we_core::id::ActorId,
        c: &ClassId,
    ) -> Option<crate::staging::Staged> {
        self.stage.remove(actor, c)
    }

    /// [NEW] The staged act of an actor, if any.
    pub fn staged(
        &self,
        actor: we_core::id::ActorId,
        c: &ClassId,
    ) -> Option<crate::staging::Staged> {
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
    pub fn take_outcome(
        &self,
        actor: we_core::id::ActorId,
        c: &ClassId,
    ) -> Option<crate::staging::StagedRun> {
        self.stage.take(actor, c)
    }
}

/// Register the families in a pipeline.
pub fn register_all<'a>(
    fs: &mut we_acts::Families<'a>,
    fams: &'a [SocialFamily],
) -> Result<(), String> {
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
    /// A staged act whose typed engine is the only judge.
    fn judges_alone(&self, plan: &Plan, facts: &Facts) -> bool {
        facts
            .myself()
            .and_then(|me| self.stage.get(me, &plan.frame.cls))
            .is_some_and(|s| s.alone())
    }
    fn judge_extra(&self, plan: &Plan, facts: &Facts, core: &ActRuling) -> Option<ActRuling> {
        let m = self.meta.get(&plan.frame.cls)?;
        if !core.ok {
            return None;
        }
        // The steps do not read every role (play_art_faith.contest: the recipient). A name that resolved to
        // nothing is not seen and never replaced (s11 PY-BUG-4), whichever role it was given for.
        if let Some(u) = plan
            .frame
            .unbound
            .iter()
            .find(|u| u.role.is_none_or(Role::takes_entity))
        {
            return Some(ActRuling::refuse(RefuseReason::ThingNotSeen, u.role));
        }
        let staged = facts
            .myself()
            .and_then(|me| self.stage.get(me, &plan.frame.cls));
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
            r.quals
                .extend(theft_by_sale(plan, facts).filter(|o| !core.quals.contains(o)));
        }
        if let Some(s) = &staged {
            if let Some((skill, difficulty)) = s.check() {
                r.skill = Some(skill);
                r.difficulty = difficulty;
            }
            // The typed engine tags its own offences; the core would call a purchase a theft.
            if matches!(
                s,
                Staged::Things { .. } | Staged::Knowledge { .. } | Staged::Talk { .. }
            ) {
                r.quals.clear();
            }
        }
        Some(r)
    }
    fn cost_extra(&self, plan: &Plan, facts: &Facts, base_s: f64) -> f64 {
        let Some(m) = self.meta.get(&plan.frame.cls) else {
            return base_s;
        };
        if let Some((s, _)) = facts
            .myself()
            .and_then(|me| self.stage.get(me, &plan.frame.cls))
            .and_then(|s| s.price())
        {
            return s;
        }
        if m.seconds > 0.0 {
            // Fine work (a key in a lock) is hand work, also in a class that names no grasp.
            let manual = if m.hands > 0 || m.fine {
                facts.manual_factor()
            } else {
                1.0
            };
            m.seconds * manual / facts.tempo()
        } else {
            base_s
        }
    }
    fn met_extra(&self, plan: &Plan, facts: &Facts, base: Option<f64>) -> Option<f64> {
        if let Some(met) = facts
            .myself()
            .and_then(|me| self.stage.get(me, &plan.frame.cls))
            .and_then(|s| s.met_value())
        {
            return Some(met);
        }
        self.meta.get(&plan.frame.cls).and_then(|m| m.met).or(base)
    }
    fn difficulty_shift(&self, plan: &Plan, facts: &Facts) -> i8 {
        let Some(m) = self.meta.get(&plan.frame.cls) else {
            return 0;
        };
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
    fn outcome_extra(
        &self,
        plan: &Plan,
        degree: Degree,
        facts: &Facts,
        actor: we_core::id::ActorId,
        _n: u64,
        out: &mut Vec<ActEffect>,
    ) {
        let Some(m) = self.meta.get(&plan.frame.cls) else {
            return;
        };
        if m.keep_owner {
            // 'transfer_possession' passes the ownership of the actor's own thing; this class does not.
            out.retain(|e| !matches!(e, ActEffect::OwnerChange { .. }));
        }
        if let Some(thing) = role_entity(plan, Role::Patient).filter(|_| m.to_actor) {
            // The core 'exchange' handed the thing to the seller: the wrong way round for a purchase.
            out.retain(|e| !matches!(e, ActEffect::MoveEntity { entity, .. } | ActEffect::OwnerChange { entity, .. } if entity == thing));
        }
        if let Some(s) = self.stage.remove(actor, &plan.frame.cls) {
            // The typed engine tells the whole result: what the core steps of the class guessed goes.
            match &s {
                Staged::Things { .. } | Staged::Knowledge { .. } => out.retain(|e| {
                    matches!(
                        e,
                        ActEffect::Time { .. }
                            | ActEffect::SkillUsed { .. }
                            | ActEffect::Signal { .. }
                    )
                }),
                Staged::Talk { .. } => out.retain(|e| {
                    !matches!(
                        e,
                        ActEffect::Obligation { .. }
                            | ActEffect::MoveEntity { .. }
                            | ActEffect::OwnerChange { .. }
                    )
                }),
                // The rite itself does to the remains what is done to them.
                Staged::Paf { f, .. }
                    if crate::paf::class(&f.cls)
                        .is_some_and(|c| c.patient == crate::paf::PatientKind::Corpse) =>
                {
                    out.retain(|e| {
                        !matches!(
                            e,
                            // The words over him are told to nobody who could hear them.
                            ActEffect::MoveEntity { .. }
                                | ActEffect::Drop { .. }
                                | ActEffect::Signal { .. }
                        )
                    })
                }
                _ => {}
            }
            // The world applies all rows of a things act as one batch, from the typed outcome.
            let whole = matches!(&s, Staged::Things { .. });
            let run = s.run_at(degree);
            if let Some(o) = &run.outcome {
                for e in &o.effects {
                    if whole {
                        continue;
                    }
                    if let Some(a) = lower_act(e) {
                        out.push(a);
                    }
                }
                // A trace whose key is no TraceKey stays in the typed outcome only ('take_outcome'); the
                // world finds it there by the same 'lower_trace' and records the gap.
                for t in &o.traces {
                    let Some(mut a) = lower_trace(t) else {
                        continue;
                    };
                    if let ActEffect::Trace {
                        place: p @ None, ..
                    } = &mut a
                    {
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
                    out.push(ActEffect::MoveEntity {
                        entity: thing.clone(),
                        to: MoveTo::WithActor(actor),
                    });
                    out.push(ActEffect::OwnerChange {
                        entity: thing.clone(),
                        to: Ent::Actor(actor),
                    });
                }
            }
            for (t, life) in &m.traces {
                out.push(ActEffect::Trace {
                    place: facts.place.id,
                    kind: trace_kind(t.as_str()),
                    key: t.clone(),
                    channel: trace_channel(t.as_str()),
                    by: actor,
                    life: *life,
                });
            }
        }
    }
}

/// Lower a family trace, keeping its exact key; None when the key is no valid 'TraceKey'.
pub fn lower_trace(t: &Trace) -> Option<ActEffect> {
    let key = TraceKey::new(t.kind.as_str()).ok()?;
    Some(ActEffect::Trace {
        place: t.place,
        kind: trace_kind(&t.kind),
        key,
        channel: trace_channel(&t.kind),
        by: t.by,
        life: life_of_minutes(t.fade_min),
    })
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
        SocEffect::Posture { who, to } => ActEffect::Posture {
            who: *who,
            to: Some(*to),
        },
        SocEffect::SkillUsed { who, skill } => ActEffect::SkillUsed {
            who: *who,
            skill: *skill,
        },
        SocEffect::State {
            who: Ent::Actor(_), ..
        } => return None,
        SocEffect::State {
            who: Ent::Item(_),
            key,
            ..
        } if key == "hidden" => return None,
        SocEffect::State {
            who,
            key,
            on: true,
            vals,
        } if vals.is_empty() => ActEffect::StateChange {
            entity: who.clone(),
            from: None,
            to: we_contracts::keys::StateKey::new(key.clone()).ok()?,
        },
        SocEffect::Item {
            item: item @ Ent::Item(_),
            to: to @ Ent::Actor(_),
            slot,
            ..
        } if matches!(slot.as_deref(), None | Some("hand")) => ActEffect::MoveEntity {
            entity: item.clone(),
            to: MoveTo::At(to.clone()),
        },
        SocEffect::Owner { item, to: Some(a) } => ActEffect::OwnerChange {
            entity: item.clone(),
            to: Ent::Actor(*a),
        },
        SocEffect::Known { who, key, vals }
            if vals.is_empty() && known_source(key, vals) == MemorySource::Seen =>
        {
            ActEffect::Learn {
                who: *who,
                about: KnowRef::Topic(key.clone()),
            }
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
