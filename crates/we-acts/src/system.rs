//! The stateful service (s11 2.6, 4, 8.2, 8.6): the acts store (traces, processes, log, made things,
//! energy records, roll counter), the family trait and the full attempt:
//! frame -> plan -> judge -> cost -> roll -> outcome -> commit -> notice.

use crate::catalog::{ActsCatalog, ClassDef, FamilyData, FamilyId, PropRow, RuleRow};
use crate::cost::{
    attempt_met, attempt_seconds, duration_class, plan_met, plan_seconds, step_seconds, SLOW_FACTOR,
};
use crate::error::CatalogError;
use crate::events::ActEvent;
use crate::judge::{judge_family_plan, judge_steps, of_things, quals, ActRuling, Offence};
use crate::notice::{notices, signature, step_signature, NoticeRec, ObserverView};
use crate::outcome::{lower, outcome, outcome_around, wounds_self, ActEffect, OutcomeCtx};
use crate::plan::{decompose, frame_faults, Facts, Plan};
use crate::process::{ProcState, Process};
use crate::timeuse::{time_use, TimeUse};
use crate::trace::{TraceRec, TraceStore};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_checks::resolve::{Tool, IMPROVISED_QUALITY};
use we_checks::{Actor, CheckCtx, DiceSource, Judge, RollKey};
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFrame, Refusal};
use we_contracts::effect::{Effect, ProcessOp, Taken, TraceKind};
use we_contracts::keys::{ActorId, ClassId, PlaceId, ProcessId, TraceKey};
use we_contracts::scales::{Channel, CostClass, Feel, RefuseReason, Role};
use we_contracts::simple::SimpleValue;
use we_core::id::IdAlloc;
use we_core::scale::{Degree, Difficulty, SkillId};
use we_core::time::{Instant, Span};
use we_core::units::Permille;

// ------------------------------------------------------------------------------------------ families

/// An action family (s11 8.2): declared here, implemented in the family crates, registered by the
/// world. The hooks run after the core stage they extend.
pub trait ActFamily: Send + Sync {
    fn id(&self) -> FamilyId;
    /// Classes merged into the catalogue (a duplicate id is a load error).
    fn classes(&self) -> &[ClassDef];
    fn props(&self) -> &[PropRow] {
        &[]
    }
    fn rules(&self) -> &[RuleRow] {
        &[]
    }
    /// Extra checks after the core judge allowed the plan. A returned ruling replaces the core one
    /// (a refusal, or the same ruling with another skill, difficulty or more offences).
    fn judge_extra(&self, _plan: &Plan, _facts: &Facts, _core: &ActRuling) -> Option<ActRuling> {
        None
    }
    /// \[NEW\] Whether the family judges this plan itself: 'judge_extra' holds the typed facts of the
    /// tools, the materials and the ground, which the needs of the core primitives cannot read. The core
    /// then only checks who can act at all, the hands that work (for a plan that 'uses_hands'), that the
    /// named things are there and, for a step that heats, the fire of the place ('judge_family_plan',
    /// DECISIONS 43). A family that answers true must refuse in 'judge_extra' what cannot be done.
    fn judges_alone(&self, _plan: &Plan, _facts: &Facts) -> bool {
        false
    }
    /// \[NEW\] Whether the class of this plan needs hands at all, for a plan the family judges itself
    /// ('judges_alone'). When false, 'judge_family_plan' asks no step for hands: the plan of the class may
    /// list steps the family does only under a condition. It is asked again in every re-check of a long act,
    /// when the typed facts are used up, so it must depend on the plan only.
    fn uses_hands(&self, _plan: &Plan) -> bool {
        true
    }
    /// \[NEW\] Whether what comes of this act is the family's to say: its engine has the act of 'actor' on its stage. The core
    /// then does its part before and around it (the gates, the seconds, the roll, the way there, what he shows and what is
    /// noticed, the start of a process) and gives no effect, no product and no offence of its own; all of them are the
    /// family's ('outcome_extra' and what it hands to the world). When false the core alone makes them.
    fn owns_outcome(&self, _plan: &Plan, _actor: ActorId) -> bool {
        false
    }
    /// Seconds of the plan given the core price.
    fn cost_extra(&self, _plan: &Plan, _facts: &Facts, base_s: f64) -> f64 {
        base_s
    }
    /// Energy load given the core MET.
    fn met_extra(&self, _plan: &Plan, _facts: &Facts, base: Option<f64>) -> Option<f64> {
        base
    }
    /// Integer difficulty steps added to the roll (+1 = harder).
    fn difficulty_shift(&self, _plan: &Plan, _facts: &Facts) -> i8 {
        0
    }
    /// \[NEW\] The degree of a work this plan goes on with, when the family rolls once for the whole work
    /// (s12 3.6.2). Asked only when the ruling has no skill: no roll is made, and the log, the price and the
    /// outcome use this degree. None: nothing was rolled before.
    fn kept_degree(&self, _plan: &Plan, _facts: &Facts) -> Option<Degree> {
        None
    }
    /// Add, change or remove effects of the core outcome. \[NEW\] 'actor' is the acting actor and 'n' the
    /// act sequence number of the store, the same 'n' as in 'MadeKey', in the wounds of the core outcome
    /// and in 'ActLogEntry' (DECISIONS 39): a family's own things and wounds are named with them, also
    /// when the core outcome is empty and the facts carry no 'Myself' entity.
    fn outcome_extra(
        &self,
        _plan: &Plan,
        _degree: Degree,
        _facts: &Facts,
        _actor: ActorId,
        _n: u64,
        _out: &mut Vec<ActEffect>,
    ) {
    }
    /// Opaque payload stored on a process this family's class starts.
    fn process_data(&self, _plan: &Plan, _facts: &Facts) -> SimpleValue {
        SimpleValue::NULL
    }
    /// \[NEW\] Persistent state of the family (plots, herds, open contracts...) as simple data; None =
    /// the family keeps no state. The world state owns it: 'ActsStore' keeps it in 'family_state',
    /// hands it to the family ('load_state') before every hook call the store makes and takes it back
    /// here after, so a family rebuilt per act, or a restored save, sees the same state. A family
    /// returns 'SimpleValue::NULL' for an empty state (the store then keeps no entry).
    fn state(&self) -> Option<SimpleValue> {
        None
    }
    /// \[NEW\] Replace the family's state with the stored one ('SimpleValue::NULL' = empty).
    fn load_state(&self, _state: &SimpleValue) {}
    /// \[NEW\] Day upkeep (crops grow, herds graze, contracts fall due): run once per world day by
    /// 'ActsStore::daily', with the family's state loaded.
    fn daily(&self, _ctx: &DailyCtx<'_>) {}
}

// ----------------------------------------------------------------------------------------- day upkeep

/// \[NEW\] Snow lying on a piece of ground.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SnowPack {
    /// Water equivalent, mm.
    pub swe_mm: f64,
    /// It has melted since the last snowfall (old snow takes more sun).
    pub melted: bool,
}

/// \[NEW\] Weather of one world day at one place, as the world's weather and fauna oracles give it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DayWeatherView {
    /// Mean air temperature of the day, degrees C.
    pub t_c: f64,
    /// Water that reached the soil on this day, mm: rain and melted snow.
    pub rain_mm: f64,
    /// The snow that lies at the end of the day.
    pub snow: SnowPack,
    /// Sunlight on the ground through the day, MJ/m2.
    pub sun_mj_m2: f64,
    /// Heat the ground gets from the sky less what it gives to it, MJ/m2; below 0 as a rule.
    pub sky_mj_m2: f64,
    /// Wild animals by species class: how thick they stand and how they fill a gap (empty when the world has no fauna
    /// model).
    pub density: BTreeMap<String, we_contracts::animals::WildStock>,
}

/// \[NEW\] What the world supplies to a family's day upkeep.
pub trait DailyWorld {
    /// Weather of world day 'day' at 'place', where 'snow' lay before it; None = unknown (a family then does
    /// not run the day on made-up weather).
    fn weather(&self, place: &TargetRef, day: i64, snow: SnowPack) -> Option<DayWeatherView>;
}

/// \[NEW\] Inputs of one day upkeep ('ActFamily::daily').
pub struct DailyCtx<'a> {
    /// The world day being run (whole standard days of 24 h since the epoch, a unit of time and not the
    /// day of a place).
    pub day: i64,
    /// The world instant of the upkeep (the start of 'day').
    pub now: Instant,
    pub world: &'a dyn DailyWorld,
}

/// \[NEW\] The acts of a closed world day ('ActsStore::close_day').
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DayActs {
    pub day: i64,
    /// Logged seconds of the taken rows by ATUS code (s11 8.9).
    pub time_use: TimeUse,
    /// The rows taken out of the store, in log order.
    pub rows: Vec<ActLogEntry>,
}

/// The rows of a family as catalogue input.
pub fn family_data(f: &dyn ActFamily) -> FamilyData {
    FamilyData {
        id: Some(f.id()),
        classes: f.classes().to_vec(),
        props: f.props().to_vec(),
        rules: f.rules().to_vec(),
    }
}

/// The registered families, by id.
#[derive(Default)]
pub struct Families<'a> {
    by_id: BTreeMap<FamilyId, &'a dyn ActFamily>,
}

impl<'a> Families<'a> {
    pub fn new() -> Families<'a> {
        Families {
            by_id: BTreeMap::new(),
        }
    }
    pub fn register(&mut self, f: &'a dyn ActFamily) -> Result<(), CatalogError> {
        let id = f.id();
        if id.is_core() || self.by_id.contains_key(&id) {
            return Err(CatalogError::DuplicateFamily(id.to_string()));
        }
        self.by_id.insert(id, f);
        Ok(())
    }
    pub fn get(&self, id: &FamilyId) -> Option<&'a dyn ActFamily> {
        self.by_id.get(id).copied()
    }
    pub fn ids(&self) -> impl Iterator<Item = &FamilyId> {
        self.by_id.keys()
    }
    /// The catalogue of the core tables plus every registered family.
    pub fn catalog(&self) -> Result<ActsCatalog, CatalogError> {
        let data: Vec<FamilyData> = self.by_id.values().map(|f| family_data(*f)).collect();
        ActsCatalog::load(&crate::catalog::CoreData::embedded(), &data)
    }
}

// --------------------------------------------------------------------------------------------- rolls

/// What the pipeline asks the skill subsystem to roll.
#[derive(Clone, Debug, PartialEq)]
pub struct RollSpec {
    pub actor: ActorId,
    pub skill: SkillId,
    pub difficulty: Difficulty,
    pub family: FamilyId,
    /// World-persistent roll counter.
    pub n: u64,
    /// Tool of the check: the bound `Role::Instrument` for surgery when one is named, None = improvised.
    pub tool: Option<Tool>,
}

/// Quality of a real instrument bound to a surgery act's frame (neutral scale middle; improvised is -15). [unverified]
pub const SURGICAL_TOOL_QUALITY: f64 = 0.0;

/// What serves the care of a wound: what cuts or sews, and a dressing.
const SURGICAL: [&str; 3] = ["sharp", "sewing", "dressing"];

/// Tool for a SURGERY roll: the item bound as `Role::Instrument` when it is one for wounds, at neutral quality. None
/// with no such item (check_ctx then supplies the improvised dressing of -15, s06 3.13): a spoon is no scalpel.
fn surgery_tool(facts: &Facts, frame: &ActFrame, skill: SkillId) -> Option<Tool> {
    if skill != SkillId::SURGERY {
        return None;
    }
    let inst = frame.roles.get(&Role::Instrument)?;
    let e = match inst {
        we_contracts::acts::RoleFill::Entity(e) => e,
        _ => return None,
    };
    match e {
        TargetRef::Item(_) => {
            let props = &facts.entity(e)?.props;
            let serves = props.iter().any(|p| SURGICAL.contains(&p.as_str()));
            serves.then(|| Tool::new(SURGICAL_TOOL_QUALITY, &[SkillId::SURGERY]))
        }
        _ => None,
    }
}

impl RollSpec {
    /// Key of the roll: ("acts", family, actor, skill, n) (s11 3.7).
    pub fn key(&self) -> RollKey {
        RollKey::new(("acts", self.family.as_str(), self.actor, self.skill, self.n))
    }
}

/// Answer of the skill subsystem.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Rolled {
    Degree(Degree),
    /// The actor has no sheet.
    NoSheet,
    /// The body cannot attempt the check at all (dead, unconscious, collapsed, a capacity too low).
    Cannot(RefuseReason),
}

/// Port to the skill check (implemented over we-checks by 'SheetRoller'; the world may wrap it).
pub trait SkillPort {
    fn roll(&self, spec: &RollSpec) -> Rolled;
    /// \[NEW\] Why he could not even try the check, without rolling; None = he can, or nobody knows better.
    fn bars(&self, _spec: &RollSpec) -> Option<RefuseReason> {
        None
    }
    /// \[NEW\] Chance of success without rolling (prices, NPC utility); None when unknown.
    fn expect(&self, _spec: &RollSpec) -> Option<f64> {
        None
    }
}

/// Rolls on we-checks sheets: 'Judge::check' with dice of one scope, keyed by the roll spec.
pub struct SheetRoller<'a> {
    pub judge: &'a Judge,
    pub dice: DiceSource,
    pub sheets: &'a BTreeMap<ActorId, Actor>,
}

fn cannot_reason(r: we_checks::resolve::ImpossibleReason) -> RefuseReason {
    use we_checks::resolve::ImpossibleReason as I;
    match r {
        I::Dead | I::Unconscious => RefuseReason::BodyDown,
        I::Collapsed => RefuseReason::BodyTired,
        I::Body(_) | I::NoSenses => RefuseReason::SpeciesCannot,
        I::NoTool => RefuseReason::ThingNoTool,
    }
}

/// Who has no sheet can try nothing that is rolled for.
const NO_SHEET: RefuseReason = RefuseReason::BodyDown;

/// The refusal of a check that cannot be tried: the first of its reasons.
fn barred(reasons: &[we_checks::resolve::ImpossibleReason]) -> RefuseReason {
    (reasons.first().copied()).map_or(RefuseReason::BodyDown, cannot_reason)
}

/// The setting of a check of an act. Surgery is never done without a tool (we-checks): the needs of the act have
/// asked for the instrument it takes, and what has none is done with what is at hand, as an aid in a fight
/// (s06 3.13).
fn check_ctx(spec: &RollSpec) -> CheckCtx {
    let ctx = CheckCtx::at(spec.difficulty);
    if spec.skill == SkillId::SURGERY {
        let t = spec
            .tool
            .clone()
            .unwrap_or_else(|| Tool::new(IMPROVISED_QUALITY, &[SkillId::SURGERY]));
        ctx.with_tool(t)
    } else {
        ctx
    }
}

impl SkillPort for SheetRoller<'_> {
    fn roll(&self, spec: &RollSpec) -> Rolled {
        let Some(sheet) = self.sheets.get(&spec.actor) else {
            return Rolled::NoSheet;
        };
        match self
            .judge
            .check(sheet, spec.skill, &self.dice, &spec.key(), &check_ctx(spec))
        {
            Ok(res) if res.possible() => Rolled::Degree(res.degree()),
            Ok(res) => Rolled::Cannot(barred(&res.plan.reasons)),
            Err(_) => Rolled::NoSheet,
        }
    }
    fn bars(&self, spec: &RollSpec) -> Option<RefuseReason> {
        let sheet = self.sheets.get(&spec.actor);
        let plan = sheet.map(|s| self.judge.compute_target(s, spec.skill, &check_ctx(spec)));
        match plan {
            Some(Ok(plan)) => (!plan.reasons.is_empty()).then(|| barred(&plan.reasons)),
            _ => Some(NO_SHEET),
        }
    }
    fn expect(&self, spec: &RollSpec) -> Option<f64> {
        let sheet = self.sheets.get(&spec.actor)?;
        self.judge
            .expected_success(sheet, spec.skill, &check_ctx(spec))
            .ok()
    }
}

/// Always the same answer (tests, forced outcomes).
#[derive(Copy, Clone, Debug)]
pub struct FixedRoller(pub Rolled);

impl SkillPort for FixedRoller {
    fn roll(&self, _spec: &RollSpec) -> Rolled {
        self.0
    }
}

// --------------------------------------------------------------------------------------------- store

/// Ledger row of one attempt: the numbers the controller never sees.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActLogEntry {
    /// Roll number of the attempt (0 = refused before any commitment).
    pub n: u64,
    pub at: Instant,
    pub actor: ActorId,
    pub class: ClassId,
    pub family: FamilyId,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<SkillId>,
    pub difficulty: Difficulty,
    /// None = no roll.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degree: Option<Degree>,
    pub seconds: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub met: Option<f64>,
    pub effects: Vec<ActEffect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quals: Vec<Offence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<ProcessId>,
}

/// Energy load of an actor's current act.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MetRec {
    pub met: f64,
    pub seconds: f64,
    pub at: Instant,
}

/// The acts store of the world (ARCHITECTURE.md 8.2 'WorldState.acts'): mutated only by this crate.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct ActsStore {
    pub traces: TraceStore,
    pub log: Vec<ActLogEntry>,
    pub processes: BTreeMap<ProcessId, Process>,
    #[serde(with = "we_contracts::validate::pairs")]
    pub met: BTreeMap<ActorId, MetRec>,
    /// Roll counter (sub-key of the deterministic dice).
    pub n: u64,
    /// \[NEW\] State of the stateful families by family (see 'ActFamily::state'); absent = empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub family_state: BTreeMap<FamilyId, SimpleValue>,
}

/// What the actor's controller is told: keys and bands, no numbers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActObservation {
    pub done: bool,
    pub feel: Feel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<Refusal>,
    pub duration: CostClass,
    /// The act goes on as a long action.
    #[serde(default)]
    pub going: bool,
}

/// Everything one attempt produced.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AttemptReport {
    pub observation: ActObservation,
    pub ledger: ActLogEntry,
    /// Typed effects to route (for a started process: only time and process control; the rest is deferred).
    pub effects: Vec<ActEffect>,
    /// The same effects lowered to contract effects, plus offences and process operations. The
    /// 'Effect::Trace' rows tell what was laid: this store has laid those traces already, so a caller must
    /// not apply them again.
    pub contract: Vec<Effect>,
    pub events: Vec<ActEvent>,
    pub noticed: Vec<NoticeRec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<ProcessId>,
    /// \[NEW\] What came of it is the family's to say ('ActFamily::owns_outcome').
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owned: bool,
}

/// What one process did in a tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProcessReport {
    pub id: ProcessId,
    pub actor: ActorId,
    pub state: ProcState,
    /// Why it was interrupted (a re-check refused).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<Refusal>,
    pub feel: Feel,
    pub effects: Vec<ActEffect>,
    /// The effects lowered, as planned when the act STARTED: this store knows neither which things still
    /// exist nor their states of now (the facts of the re-check name only the things of the roles). The
    /// caller resolves them against its stores before applying them ('we_sim::effects::settle_late'), so
    /// that a thing used up or changed meanwhile does not cost the time, the skill use and the wounds. The
    /// 'Effect::Trace' rows are laid already, as in 'AttemptReport.contract'.
    pub contract: Vec<Effect>,
    pub events: Vec<ActEvent>,
    pub noticed: Vec<NoticeRec>,
}

/// Read-only inputs of an attempt.
pub struct AttemptCtx<'a> {
    pub cat: &'a ActsCatalog,
    pub families: &'a Families<'a>,
    pub now: Instant,
    /// Length of the scene step in seconds; None outside scenes (daily mode: acts commit at once and
    /// the caller sets 'busy_until' from the seconds).
    pub step_s: Option<f64>,
    pub roller: &'a dyn SkillPort,
    /// How the others currently perceive the actor.
    pub observers: &'a [ObserverView],
}

/// What the world supplies to a process tick.
pub trait ProcessWorld {
    /// Current tempo of the actor (1 = reference adult).
    fn tempo(&self, actor: ActorId) -> f64;
    /// Current facts of the actor for the mid-process re-check (s11 8.6); None = no re-check.
    fn facts(&self, actor: ActorId) -> Option<Facts>;
    fn observers(&self, actor: ActorId) -> Vec<ObserverView>;
}

fn offence_effects(actor: ActorId, quals: &[Offence]) -> Vec<Effect> {
    let Some(p) = actor.person() else {
        return Vec::new();
    };
    quals
        .iter()
        .filter(|o| o.victim != actor)
        .map(|o| Effect::Offence {
            kind: o.kind,
            actor: p,
            victim: o.victim.person(),
            taken: o.item.map(Taken::Item).into_iter().collect(),
        })
        .collect()
}

fn patient_label(plan: &Plan, facts: &Facts) -> Option<String> {
    match plan.frame.roles.get(&Role::Patient) {
        Some(we_contracts::acts::RoleFill::Entity(id)) => {
            facts.entity(id).and_then(|e| e.words.first().cloned())
        }
        _ => None,
    }
}

fn span_of(seconds: f64) -> Span {
    Span::from_seconds_f64(if seconds.is_finite() {
        seconds.max(0.0)
    } else {
        0.0
    })
    .unwrap_or(Span::MAX)
}

/// The core's part of the ruling on a plan: the core judge, or only its gate for a plan the family judges
/// 'alone'. It names the offences only when no family owns what comes of the act ('owned').
fn core_ruling(
    cat: &ActsCatalog,
    fam: Option<&dyn ActFamily>,
    plan: &Plan,
    facts: &Facts,
    alone: bool,
    owned: bool,
) -> ActRuling {
    let mut out = if alone {
        judge_family_plan(cat, plan, facts, fam.is_none_or(|f| f.uses_hands(plan)))
    } else {
        judge_steps(cat, plan, facts)
    };
    if out.ok && !owned {
        out.quals = quals(cat, plan, facts);
    }
    out
}

/// The family's own judge on a plan the core allows.
fn family_ruling(
    fam: Option<&dyn ActFamily>,
    plan: &Plan,
    facts: &Facts,
    core: ActRuling,
) -> ActRuling {
    if !core.ok {
        return core;
    }
    fam.and_then(|f| f.judge_extra(plan, facts, &core))
        .unwrap_or(core)
}

/// The ruling on a plan: the core's part ('core_ruling'), then the family's own judge.
fn ruling_of(
    cat: &ActsCatalog,
    fam: Option<&dyn ActFamily>,
    plan: &Plan,
    facts: &Facts,
    alone: bool,
    owned: bool,
) -> ActRuling {
    let core = core_ruling(cat, fam, plan, facts, alone, owned);
    family_ruling(fam, plan, facts, core)
}

impl ActsStore {
    pub fn new() -> ActsStore {
        ActsStore::default()
    }

    /// Expected seconds of a frame for this actor, without rolling or committing; None when the frame
    /// is refused.
    pub fn price(ctx: &AttemptCtx<'_>, facts: &Facts, frame: &ActFrame) -> Option<f64> {
        let roll = facts.myself().map(|me| (ctx.roller, me));
        ActsStore::foresee(ctx.cat, ctx.families, roll, facts, frame).ok()
    }

    /// \[NEW\] The judgement of an attempt without the attempt: the seconds it would take, or why it would be refused.
    /// `roll`: who would roll for it and by what; None = nobody asks whether he could try.
    pub fn foresee(
        cat: &ActsCatalog,
        families: &Families<'_>,
        roll: Option<(&dyn SkillPort, ActorId)>,
        facts: &Facts,
        frame: &ActFrame,
    ) -> Result<f64, RefuseReason> {
        if let Some(fault) = frame_faults(cat, frame, facts).first() {
            return Err(fault.refusal().reason);
        }
        let plan = decompose(cat, frame).map_err(|r| r.reason)?;
        let fam = cat.class(&frame.cls).and_then(|c| families.get(&c.family));
        let alone = fam.is_some_and(|f| f.judges_alone(&plan, facts));
        // Whom it would wrong is not asked.
        let ruling = ruling_of(cat, fam, &plan, facts, alone, true);
        if !ruling.ok {
            return Err(ruling.reason.unwrap_or(RefuseReason::Unclear));
        }
        // What is rolled for, he must be able to try.
        if let (Some(skill), Some((roller, actor))) = (ruling.skill, roll) {
            let spec = RollSpec {
                actor,
                skill,
                difficulty: ruling.difficulty,
                family: fam.map_or_else(FamilyId::core, |f| f.id()),
                n: 0,
                tool: surgery_tool(facts, frame, skill),
            };
            if let Some(why) = roller.bars(&spec) {
                return Err(why);
            }
        }
        let base = plan_seconds(cat, &plan, facts);
        Ok(fam.map_or(base, |f| f.cost_extra(&plan, facts, base)))
    }

    #[allow(clippy::too_many_arguments)]
    fn refuse(
        &mut self,
        ctx: &AttemptCtx<'_>,
        actor: ActorId,
        frame: &ActFrame,
        family: FamilyId,
        refusal: Refusal,
        attempt: bool,
        seconds: f64,
        met: Option<f64>,
    ) -> AttemptReport {
        let mut effects = Vec::new();
        if seconds > 0.0 {
            effects.push(ActEffect::Time {
                who: actor,
                seconds,
            });
            if let Some(m) = met {
                self.met.insert(
                    actor,
                    MetRec {
                        met: m,
                        seconds,
                        at: ctx.now,
                    },
                );
            }
        }
        let ledger = ActLogEntry {
            n: 0,
            at: ctx.now,
            actor,
            class: frame.cls.clone(),
            family,
            ok: false,
            refusal: Some(refusal.clone()),
            skill: None,
            difficulty: Difficulty::Average,
            degree: None,
            seconds,
            met,
            effects: effects.clone(),
            quals: Vec::new(),
            process: None,
        };
        self.log.push(ledger.clone());
        let mut events = vec![ActEvent::Refused {
            actor,
            class: frame.cls.clone(),
            reason: refusal.reason,
            role: refusal.role,
            attempt,
        }];
        if let (Some(m), true) = (met, seconds > 0.0) {
            events.push(ActEvent::EnergySpent {
                actor,
                met: m,
                seconds,
            });
        }
        AttemptReport {
            observation: ActObservation {
                done: false,
                feel: Feel::Refused,
                refused: Some(refusal),
                duration: duration_class(seconds),
                going: false,
            },
            ledger,
            contract: lower(&effects, &crate::plan::human_facts()),
            effects,
            events,
            noticed: Vec::new(),
            process: None,
            owned: false,
        }
    }

    /// Commit effects that belong to this store (traces, made things) and describe the rest. A trace
    /// effect carries its life: its maker has already applied the weather ('trace::life_of').
    fn commit(
        &mut self,
        ctx_now: Instant,
        actor: ActorId,
        family: &FamilyId,
        effects: &[ActEffect],
        events: &mut Vec<ActEvent>,
    ) {
        for fx in effects {
            match fx {
                ActEffect::Trace {
                    place: Some(place),
                    kind,
                    key,
                    channel,
                    by,
                    life,
                } => {
                    self.traces.add(
                        *place,
                        *kind,
                        key.clone(),
                        *channel,
                        *by,
                        ctx_now,
                        family.clone(),
                        *life,
                        SimpleValue::NULL,
                    );
                    events.push(ActEvent::TraceLeft {
                        place: *place,
                        kind: *kind,
                        key: key.clone(),
                        by: *by,
                        life: *life,
                    });
                }
                ActEffect::Made {
                    key,
                    kind,
                    from,
                    by,
                    at,
                } => {
                    events.push(ActEvent::ThingMade {
                        key: *key,
                        kind: kind.clone(),
                        from: from.clone(),
                        by: *by,
                        at: *at,
                    });
                }
                ActEffect::StateChange { entity, from, to } => {
                    events.push(ActEvent::EntityStateChanged {
                        entity: entity.clone(),
                        from: from.clone(),
                        to: to.clone(),
                        by: actor,
                    })
                }
                ActEffect::Wound {
                    who,
                    by,
                    kind,
                    site,
                    severity,
                    ..
                } => events.push(ActEvent::WoundInflicted {
                    actor: *by,
                    victim: *who,
                    kind: *kind,
                    site: *site,
                    severity: *severity,
                }),
                _ => {}
            }
        }
    }

    /// The full attempt (s11 4). Refusals cost no time unless the attempt had started (PY-BUG-11); a
    /// success "with difficulty" takes 1.5 times longer (PY-BUG-9); in a scene an act longer than the
    /// step, or a durative class, becomes a process whose outcome is deferred (PY-BUG-7).
    pub fn attempt(
        &mut self,
        ctx: &AttemptCtx<'_>,
        ids: &mut IdAlloc,
        actor: ActorId,
        facts: &Facts,
        frame: &ActFrame,
    ) -> AttemptReport {
        let fam = ctx
            .cat
            .class(&frame.cls)
            .and_then(|c| ctx.families.get(&c.family));
        if let Some(f) = fam {
            self.load_family(f);
        }
        let rep = self.attempt_inner(ctx, ids, actor, facts, frame);
        if let Some(f) = fam {
            self.keep_family(f);
        }
        rep
    }

    /// Hand the stored state of a family to it ('SimpleValue::NULL' when none is stored).
    fn load_family(&self, f: &dyn ActFamily) {
        f.load_state(self.family_state.get(&f.id()).unwrap_or(&SimpleValue::NULL));
    }

    /// Take the state of a stateful family back into the store (an empty state leaves no entry).
    /// The world calls it too, after it has changed that state through the family itself.
    pub fn keep_family(&mut self, f: &dyn ActFamily) {
        match f.state() {
            None => {}
            Some(s) if s.is_null() => {
                self.family_state.remove(&f.id());
            }
            Some(s) => {
                self.family_state.insert(f.id(), s);
            }
        }
    }

    /// \[NEW\] Day upkeep of every registered family, in family id order, each with its stored state
    /// loaded before and taken back after. The world calls it once per world day.
    pub fn daily(&mut self, families: &Families<'_>, ctx: &DailyCtx<'_>) {
        let ids: Vec<FamilyId> = families.ids().cloned().collect();
        for id in ids {
            let Some(f) = families.get(&id) else { continue };
            self.load_family(f);
            f.daily(ctx);
            self.keep_family(f);
        }
    }

    fn attempt_inner(
        &mut self,
        ctx: &AttemptCtx<'_>,
        ids: &mut IdAlloc,
        actor: ActorId,
        facts: &Facts,
        frame: &ActFrame,
    ) -> AttemptReport {
        let class = ctx.cat.class(&frame.cls);
        let family = class.map_or_else(FamilyId::core, |c| c.family.clone());
        let fam = ctx.families.get(&family);
        // 1. Frame validation: you cannot act on what you do not perceive.
        if let Some(fault) = frame_faults(ctx.cat, frame, facts).into_iter().next() {
            return self.refuse(ctx, actor, frame, family, fault.refusal(), false, 0.0, None);
        }
        // 2. Decompose.
        let plan = match decompose(ctx.cat, frame) {
            Ok(p) => p,
            Err(r) => return self.refuse(ctx, actor, frame, family, r, false, 0.0, None),
        };
        // 3. Judge: physics forbids, society only qualifies.
        let alone = fam.is_some_and(|f| f.judges_alone(&plan, facts));
        let owned = fam.is_some_and(|f| f.owns_outcome(&plan, actor));
        let ruling = ruling_of(ctx.cat, fam, &plan, facts, alone, owned);
        if !ruling.ok {
            let refusal = Refusal {
                reason: ruling.reason.unwrap_or(RefuseReason::Unclear),
                role: ruling.role,
                detail: None,
            };
            let (secs, met) = if ruling.attempt {
                {
                    // A refusal with no step named came after the whole plan was tried.
                    let upto = ruling
                        .failed_step
                        .unwrap_or(plan.steps.len().saturating_sub(1));
                    (
                        attempt_seconds(ctx.cat, &plan, facts, upto),
                        attempt_met(ctx.cat, &plan, facts, upto),
                    )
                }
            } else {
                (0.0, None)
            };
            return self.refuse(
                ctx,
                actor,
                frame,
                family,
                refusal,
                ruling.attempt,
                secs,
                met,
            );
        }
        // 4. Cost.
        let base_s = plan_seconds(ctx.cat, &plan, facts);
        let mut seconds = fam.map_or(base_s, |f| f.cost_extra(&plan, facts, base_s));
        if !(seconds.is_finite() && seconds >= 0.0) {
            seconds = base_s;
        }
        let met0 = plan_met(ctx.cat, &plan, facts);
        let met = fam.map_or(met0, |f| f.met_extra(&plan, facts, met0));
        // 5. Roll.
        self.n += 1;
        let n = self.n;
        let mut difficulty = ruling.difficulty;
        let degree = match ruling.skill {
            Some(skill) => {
                difficulty = difficulty.harder(i32::from(
                    fam.map_or(0, |f| f.difficulty_shift(&plan, facts)),
                ));
                match ctx.roller.roll(&RollSpec {
                    actor,
                    skill,
                    difficulty,
                    family: family.clone(),
                    n,
                    tool: surgery_tool(facts, frame, skill),
                }) {
                    Rolled::Degree(d) => Some(d),
                    Rolled::NoSheet => {
                        return self.refuse(
                            ctx,
                            actor,
                            frame,
                            family,
                            Refusal {
                                reason: NO_SHEET,
                                role: None,
                                detail: None,
                            },
                            false,
                            0.0,
                            None,
                        )
                    }
                    Rolled::Cannot(reason) => {
                        return self.refuse(
                            ctx,
                            actor,
                            frame,
                            family,
                            Refusal {
                                reason,
                                role: None,
                                detail: None,
                            },
                            false,
                            0.0,
                            None,
                        )
                    }
                }
            }
            None => fam.and_then(|f| f.kept_degree(&plan, facts)),
        };
        if degree == Some(Degree::Success) {
            seconds *= SLOW_FACTOR;
        }
        // 6. Outcome.
        let octx = OutcomeCtx {
            cat: ctx.cat,
            actor,
            facts,
            ruling: Some(&ruling),
            place: facts.place.id,
            n,
        };
        let mut result = if owned {
            outcome_around(&octx, &plan, degree, seconds)
        } else {
            outcome(&octx, &plan, degree, seconds)
        };
        if let Some(f) = fam {
            f.outcome_extra(&plan, result.degree, facts, actor, n, &mut result.effects);
            // The family may be the one that wounds him: by the last step of the core plan alone he would
            // feel an act gone wrong while his hand bleeds (s11 3.9: a wound of the actor is `hurt`).
            if result.degree.value() <= -3 && wounds_self(&result.effects, actor) {
                result.feel = Feel::Hurt;
            }
        }
        if let (Some(skill), true) = (ruling.skill, degree.is_some()) {
            // One roll is one use, also when the engine of the family counts it itself.
            let used = ActEffect::SkillUsed { who: actor, skill };
            if !result.effects.contains(&used) {
                result.effects.push(used);
            }
        }
        let sig = signature(ctx.cat, &plan);
        let noticed = notices(
            &sig,
            actor,
            &frame.cls,
            patient_label(&plan, facts).as_deref(),
            ctx.observers,
        );
        let mut events = vec![ActEvent::Attempted {
            actor,
            class: frame.cls.clone(),
            family: family.clone(),
            n,
            skill: ruling.skill,
            difficulty,
            degree,
            seconds,
            met,
        }];
        let mut contract = offence_effects(actor, &ruling.quals);
        for q in &ruling.quals {
            events.push(ActEvent::OffenceCommitted {
                kind: q.kind,
                actor,
                victim: q.victim,
                witnesses: noticed.iter().map(|x| x.observer).collect(),
            });
        }
        for x in &noticed {
            events.push(ActEvent::Noticed {
                observer: x.observer,
                actor,
                channel: x.channel,
                level: x.level,
                bearing: x.bearing,
            });
        }
        // 7. Long act: start a process, defer the outcome.
        let durative = class.is_some_and(|c| c.durative);
        let long = ctx
            .step_s
            .is_some_and(|step| seconds > 0.0 && (seconds > step || durative));
        if long {
            let pid: ProcessId = ids.alloc();
            // Work-seconds at tempo 1: the tick multiplies elapsed time by the tempo of the moment.
            let mut p = Process::start(
                pid,
                actor,
                plan.clone(),
                seconds * facts.tempo(),
                facts.place.id,
                result.effects.clone(),
                family.clone(),
                fam.map_or(SimpleValue::NULL, |f| f.process_data(&plan, facts)),
                ctx.now,
            );
            p.degree = degree;
            p.feel = result.feel;
            p.n = n;
            p.met = met;
            p.quals = ruling.quals.clone();
            p.alone = alone;
            p.owned = owned;
            self.processes.insert(pid, p);
            if let Some(m) = met {
                self.met.insert(
                    actor,
                    MetRec {
                        met: m,
                        seconds,
                        at: ctx.now,
                    },
                );
            }
            let until = ctx.now.saturating_add(span_of(seconds));
            contract.push(Effect::Process {
                op: ProcessOp::Start {
                    id: pid,
                    actor,
                    class: frame.cls.clone(),
                    until,
                },
            });
            events.push(ActEvent::ProcessStarted {
                pid,
                actor,
                family: family.clone(),
            });
            let ledger = ActLogEntry {
                n,
                at: ctx.now,
                actor,
                class: frame.cls.clone(),
                family,
                ok: true,
                refusal: None,
                skill: ruling.skill,
                difficulty,
                degree,
                seconds,
                met,
                effects: Vec::new(),
                quals: ruling.quals,
                process: Some(pid),
            };
            self.log.push(ledger.clone());
            return AttemptReport {
                observation: ActObservation {
                    done: false,
                    feel: Feel::Going,
                    refused: None,
                    duration: duration_class(seconds),
                    going: true,
                },
                ledger,
                effects: Vec::new(),
                contract,
                events,
                noticed,
                process: Some(pid),
                owned,
            };
        }
        // 8. Commit at once.
        result.effects.push(ActEffect::Time {
            who: actor,
            seconds,
        });
        self.commit(ctx.now, actor, &family, &result.effects, &mut events);
        if let Some(m) = met {
            self.met.insert(
                actor,
                MetRec {
                    met: m,
                    seconds,
                    at: ctx.now,
                },
            );
            events.push(ActEvent::EnergySpent {
                actor,
                met: m,
                seconds,
            });
        }
        contract.extend(lower(&result.effects, facts));
        let ledger = ActLogEntry {
            n,
            at: ctx.now,
            actor,
            class: frame.cls.clone(),
            family,
            ok: true,
            refusal: None,
            skill: ruling.skill,
            difficulty,
            degree,
            seconds,
            met,
            effects: result.effects.clone(),
            quals: ruling.quals,
            process: None,
        };
        self.log.push(ledger.clone());
        AttemptReport {
            observation: ActObservation {
                done: result.done,
                feel: result.feel,
                refused: None,
                duration: duration_class(seconds),
                going: false,
            },
            ledger,
            effects: result.effects,
            contract,
            events,
            noticed,
            process: None,
            owned,
        }
    }

    /// Advance every going process by 'dt_s' seconds at the actor's current tempo, in id order. A
    /// finished process commits its deferred effects, and an offence that only the re-check of its last
    /// tick finds (the owner had taken his thing back since) is tagged then; a process whose plan the
    /// judge now refuses is interrupted (s11 8.6); observers notice the step being worked on.
    pub fn advance_processes(
        &mut self,
        cat: &ActsCatalog,
        world: &dyn ProcessWorld,
        now: Instant,
        dt_s: f64,
    ) -> Vec<ProcessReport> {
        self.advance_processes_with(cat, None, world, now, dt_s)
    }

    /// As 'advance_processes', and the mid-process re-check (s11 8.6) also runs the owning family's
    /// 'judge_extra', so family-only preconditions are re-checked while the process runs.
    pub fn advance_processes_with(
        &mut self,
        cat: &ActsCatalog,
        families: Option<&Families<'_>>,
        world: &dyn ProcessWorld,
        now: Instant,
        dt_s: f64,
    ) -> Vec<ProcessReport> {
        self.advance_going(cat, families, world, None, now, dt_s)
    }

    /// \[NEW\] As 'advance_processes_with', for the going processes of the given actors only: the
    /// world runs one scene clock per scene, so a scene moment advances the long acts of its own
    /// cast and no others.
    #[allow(clippy::too_many_arguments)]
    pub fn advance_processes_of(
        &mut self,
        cat: &ActsCatalog,
        families: Option<&Families<'_>>,
        world: &dyn ProcessWorld,
        actors: &BTreeSet<ActorId>,
        now: Instant,
        dt_s: f64,
    ) -> Vec<ProcessReport> {
        self.advance_going(cat, families, world, Some(actors), now, dt_s)
    }

    #[allow(clippy::too_many_arguments)]
    fn advance_going(
        &mut self,
        cat: &ActsCatalog,
        families: Option<&Families<'_>>,
        world: &dyn ProcessWorld,
        actors: Option<&BTreeSet<ActorId>>,
        now: Instant,
        dt_s: f64,
    ) -> Vec<ProcessReport> {
        let ids: Vec<ProcessId> = self
            .processes
            .iter()
            .filter(|(_, p)| {
                p.state == ProcState::Going && actors.is_none_or(|a| a.contains(&p.actor))
            })
            .map(|(id, _)| *id)
            .collect();
        let mut out = Vec::new();
        for id in ids {
            let Some(p) = self.processes.get(&id).cloned() else {
                continue;
            };
            let facts = world.facts(p.actor);
            // The offences the act is by the facts of now, by the core judge. An act whose outcome is its family's has
            // none here: the family names them with what became of the things.
            let mut quals = Vec::new();
            if let Some(f) = &facts {
                let fam = families.and_then(|fs| fs.get(&p.family));
                let core = core_ruling(cat, fam, &p.plan, f, p.alone, p.owned);
                quals = core.quals.clone();
                if let Some(fam) = fam {
                    self.load_family(fam);
                }
                let ruling = family_ruling(fam, &p.plan, f, core);
                if let Some(fam) = fam {
                    self.keep_family(fam);
                }
                if !ruling.ok {
                    let refusal = Refusal {
                        reason: ruling.reason.unwrap_or(RefuseReason::Unclear),
                        role: ruling.role,
                        detail: None,
                    };
                    if let Some(mut rep) = self.interrupt(id, now, facts.as_ref()) {
                        rep.refused = Some(refusal);
                        out.push(rep);
                    }
                    continue;
                }
            }
            let human = crate::plan::human_facts();
            let f = facts.as_ref().unwrap_or(&human);
            let secs: Vec<f64> = p
                .plan
                .steps
                .iter()
                .map(|s| step_seconds(cat, s, f))
                .collect();
            let noticed = match p.plan.steps.get(p.current_step(&secs)) {
                Some(step) => notices(
                    &step_signature(cat, step),
                    p.actor,
                    &p.plan.frame.cls,
                    patient_label(&p.plan, f).as_deref(),
                    &world.observers(p.actor),
                ),
                None => Vec::new(),
            };
            let mut events: Vec<ActEvent> = noticed
                .iter()
                .map(|x| ActEvent::Noticed {
                    observer: x.observer,
                    actor: p.actor,
                    channel: x.channel,
                    level: x.level,
                    bearing: x.bearing,
                })
                .collect();
            let Some(live) = self.processes.get_mut(&id) else {
                continue;
            };
            let wall0 = live.wall_s;
            let finished = live.advance(dt_s, world.tempo(p.actor));
            let share = live.share();
            let (wall_total, tick_s) = (live.wall_s, (live.wall_s - wall0).max(0.0));
            let mut contract = Vec::new();
            let mut effects = Vec::new();
            let mut feel = Feel::Going;
            if finished {
                effects = p.effects.clone();
                effects.push(ActEffect::Time {
                    who: p.actor,
                    seconds: tick_s,
                });
                feel = p.feel;
                self.commit(now, p.actor, &p.family, &effects, &mut events);
                contract.push(Effect::Process {
                    op: ProcessOp::Finish { id },
                });
                // Taking a man's thing and harming it are one deed, tagged at the start under either name.
                let told = |q: &Offence| {
                    p.quals.contains(q)
                        || (of_things(q.kind)
                            && p.quals
                                .iter()
                                .any(|o| of_things(o.kind) && o.victim == q.victim))
                };
                let fresh: Vec<Offence> = quals.into_iter().filter(|q| !told(q)).collect();
                contract.extend(offence_effects(p.actor, &fresh));
                for q in &fresh {
                    events.push(ActEvent::OffenceCommitted {
                        kind: q.kind,
                        actor: p.actor,
                        victim: q.victim,
                        witnesses: noticed.iter().map(|x| x.observer).collect(),
                    });
                }
                contract.extend(lower(&effects, f));
                events.push(ActEvent::ProcessFinished {
                    pid: id,
                    actor: p.actor,
                    family: p.family.clone(),
                });
                if let Some(m) = p.met {
                    self.met.insert(
                        p.actor,
                        MetRec {
                            met: m,
                            seconds: tick_s,
                            at: now,
                        },
                    );
                    // Wall-clock seconds spent on it (not work-seconds at tempo 1).
                    events.push(ActEvent::EnergySpent {
                        actor: p.actor,
                        met: m,
                        seconds: wall_total,
                    });
                }
                if let Some(row) = self.log.iter_mut().rev().find(|r| r.process == Some(id)) {
                    row.effects = effects.clone();
                    row.quals.extend(fresh);
                }
            } else {
                effects.push(ActEffect::Time {
                    who: p.actor,
                    seconds: dt_s.max(0.0),
                });
                if let Some(m) = p.met {
                    self.met.insert(
                        p.actor,
                        MetRec {
                            met: m,
                            seconds: dt_s.max(0.0),
                            at: now,
                        },
                    );
                }
                contract.push(Effect::Process {
                    op: ProcessOp::Progress {
                        id,
                        done: Permille((share * 1000.0).floor() as i32),
                    },
                });
                contract.extend(lower(&effects, f));
                events.push(ActEvent::ProcessAdvanced {
                    pid: id,
                    actor: p.actor,
                    family: p.family.clone(),
                    share,
                });
            }
            out.push(ProcessReport {
                id,
                actor: p.actor,
                state: if finished {
                    ProcState::Done
                } else {
                    ProcState::Going
                },
                refused: None,
                feel,
                effects,
                contract,
                events,
                noticed,
            });
        }
        out
    }

    /// Interrupt a going process: deferred state changes become "half" if any work was done (a join such
    /// as worn or attached is left out, see `Process::interrupt`). None when the process does not exist
    /// or is not going.
    pub fn interrupt(
        &mut self,
        id: ProcessId,
        now: Instant,
        facts: Option<&Facts>,
    ) -> Option<ProcessReport> {
        let p = self
            .processes
            .get_mut(&id)
            .filter(|p| p.state == ProcState::Going)?;
        let effects = p.interrupt();
        let (actor, family) = (p.actor, p.family.clone());
        // The record of the start covers the whole planned time, which he no longer works.
        self.met.remove(&actor);
        let mut events = Vec::new();
        self.commit(now, actor, &family, &effects, &mut events);
        events.push(ActEvent::ProcessInterrupted {
            pid: id,
            actor,
            family,
        });
        let mut contract = Vec::new();
        if let Ok(why) = we_contracts::actions::CodeKey::new("acts.interrupted") {
            contract.push(Effect::Process {
                op: ProcessOp::Interrupt { id, why },
            });
        }
        let human = crate::plan::human_facts();
        contract.extend(lower(&effects, facts.unwrap_or(&human)));
        Some(ProcessReport {
            id,
            actor,
            state: ProcState::Stopped,
            refused: None,
            feel: Feel::Stopped,
            effects,
            contract,
            events,
            noticed: Vec::new(),
        })
    }

    /// Processes sorted by id, optionally of one family or actor, going only or all.
    pub fn procs_of(
        &self,
        family: Option<&FamilyId>,
        actor: Option<ActorId>,
        going_only: bool,
    ) -> Vec<&Process> {
        self.processes
            .values()
            .filter(|p| {
                family.is_none_or(|f| &p.family == f)
                    && actor.is_none_or(|a| p.actor == a)
                    && (!going_only || p.state == ProcState::Going)
            })
            .collect()
    }

    /// Drop finished and stopped processes (the world calls it after routing their reports).
    pub fn sweep_processes(&mut self) -> usize {
        let before = self.processes.len();
        self.processes.retain(|_, p| p.state == ProcState::Going);
        before - self.processes.len()
    }

    /// Start a family process directly (families run their own long actions on the shared store).
    #[allow(clippy::too_many_arguments)]
    pub fn start_process(
        &mut self,
        ids: &mut IdAlloc,
        actor: ActorId,
        plan: Plan,
        need_s: f64,
        place: Option<PlaceId>,
        effects: Vec<ActEffect>,
        family: FamilyId,
        data: SimpleValue,
        now: Instant,
    ) -> ProcessId {
        let pid: ProcessId = ids.alloc();
        self.processes.insert(
            pid,
            Process::start(pid, actor, plan, need_s, place, effects, family, data, now),
        );
        pid
    }

    /// Traces alive at a place with their freshness.
    pub fn traces_at(
        &self,
        place: PlaceId,
        now: Instant,
        family: Option<&FamilyId>,
    ) -> Vec<(TraceRec, f64)> {
        self.traces.alive(place, now, family)
    }

    /// Leave a trace directly (families, the fight, the weather). 'channel' is the sense that finds it;
    /// 'life' None = permanent. The weather does not change the life given here: for the lifetime of a
    /// kind in an environment pass 'Some(life_of(kind, env))'.
    #[allow(clippy::too_many_arguments)]
    pub fn leave_trace(
        &mut self,
        place: PlaceId,
        kind: TraceKind,
        key: TraceKey,
        channel: Channel,
        by: ActorId,
        at: Instant,
        family: FamilyId,
        life: Option<Span>,
        extra: SimpleValue,
    ) {
        self.traces
            .add(place, kind, key, channel, by, at, family, life, extra);
    }

    pub fn decay_traces(&mut self, now: Instant) {
        self.traces.decay(now);
    }

    /// \[NEW\] Mean energy load of the actor over the time from 'from' to 'to', MET: that of his act for the part of
    /// the time it takes and rest (1 MET) for the other part. None when he does no act in this time.
    pub fn met_over(&self, actor: ActorId, from: Instant, to: Instant) -> Option<f64> {
        let r = self.met.get(&actor)?;
        let len = to.since(from).as_seconds_f64();
        let end = r.at.saturating_add(span_of(r.seconds)).min(to);
        let overlap = end.since(r.at.max(from)).as_seconds_f64();
        (overlap > 0.0 && len > 0.0).then(|| (r.met * overlap + 1.0 * (len - overlap)) / len)
    }

    /// Take every log row. The day boundary uses 'close_day', which keeps the rows of going processes.
    pub fn drain_log(&mut self) -> Vec<ActLogEntry> {
        std::mem::take(&mut self.log)
    }

    /// \[NEW\] Close the log at a world day boundary so the store (and every save) stays bounded: take
    /// every row except those of processes still going (their finish fills the row's effects in) and
    /// sum the taken rows by ATUS code (s11 8.9). The world calls it once per day and keeps the
    /// summary, not the rows.
    pub fn close_day(&mut self, cat: &ActsCatalog, day: i64) -> DayActs {
        let going = |r: &ActLogEntry| {
            r.process.is_some_and(|id| {
                self.processes
                    .get(&id)
                    .is_some_and(|p| p.state == ProcState::Going)
            })
        };
        let (keep, rows): (Vec<ActLogEntry>, Vec<ActLogEntry>) =
            std::mem::take(&mut self.log).into_iter().partition(going);
        self.log = keep;
        DayActs {
            day,
            time_use: time_use(cat, &rows),
            rows,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::keys::PersonId;

    /// REQ-TRACEKEY: the store keeps the sense the family gave the trace, not the one of its coarse kind.
    #[test]
    fn a_committed_trace_keeps_its_channel() {
        let (place, by, now) = (PlaceId(9), ActorId::Person(PersonId(1)), Instant::ZERO);
        let key = TraceKey::new("offal").expect("key");
        let offal = ActEffect::Trace {
            place: Some(place),
            kind: TraceKind::Debris,
            key: key.clone(),
            channel: Channel::Smell,
            by,
            life: Some(Span::hours(1)),
        };
        let mut store = ActsStore::new();
        store.commit(now, by, &FamilyId::core(), &[offal], &mut Vec::new());
        store.leave_trace(
            place,
            TraceKind::Smell,
            key,
            Channel::Sight,
            by,
            now,
            FamilyId::core(),
            Some(Span::hours(1)),
            SimpleValue::NULL,
        );
        let senses: Vec<Channel> = store
            .traces
            .present(place, now)
            .iter()
            .map(|t| t.channel)
            .collect();
        assert_eq!(senses, [Channel::Smell, Channel::Sight]);
    }

    /// The store lays exactly the life it is given, None = permanent, on both ways in: it never puts the
    /// lifetime of the coarse kind (a smell: 2 h) in its place.
    #[test]
    fn a_trace_keeps_the_life_it_is_given() {
        let (place, by, now) = (PlaceId(9), ActorId::Person(PersonId(1)), Instant::ZERO);
        let lives = [Some(Span::minutes(7)), None];
        let mut store = ActsStore::new();
        for life in lives {
            let fx = ActEffect::Trace {
                place: Some(place),
                kind: TraceKind::Smell,
                key: TraceKey::from(TraceKind::Smell),
                channel: Channel::Smell,
                by,
                life,
            };
            store.commit(now, by, &FamilyId::core(), &[fx], &mut Vec::new());
            store.leave_trace(
                place,
                TraceKind::Smell,
                TraceKey::from(TraceKind::Smell),
                Channel::Smell,
                by,
                now,
                FamilyId::core(),
                life,
                SimpleValue::NULL,
            );
        }
        let laid: Vec<Option<Span>> = store
            .traces_at(place, now, None)
            .into_iter()
            .map(|(t, _)| t.life)
            .collect();
        assert_eq!(laid, [lives[0], lives[0], lives[1], lives[1]]);
    }
}
