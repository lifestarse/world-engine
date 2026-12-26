//! Shared vocabulary of the six families (s13 2): entity references, refusals, gaps, signatures,
//! law events, traces, the typed effect journal, keyed dice and the physics port.
//!
//! Everything here is plain data. Families never mutate the world: they return 'SocEffect's that the
//! world applies in one transaction (s13 12 "typed effect journal").

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_checks::dice::{DiceScope, DiceSource, RollKey};
use we_contracts::effect::OffenceKind;
use we_contracts::ports::TimedAct;
use we_contracts::scales::{DoorState, Posture, RefuseReason, Role, TargetKind, Volume, WoundKind};
use we_core::id::{ActorId, PlaceId, WorldSeed};
use we_core::rng::Stream;
use we_core::scale::{BodyPart, Degree, Difficulty, SkillId};

pub use we_contracts::actions::TargetRef as Ent;
pub use we_contracts::scales::MoodAxis;

/// RNG domain of this crate (keyed family rolls).
pub const DOMAIN: we_core::rng::Domain = we_core::rng::Domain("acts_social");

/// Stable text key of an entity ("p1", "c3", "t7", "a2", "dr5" ...), used in roll keys and state keys.
pub fn ent_key(e: &Ent) -> String {
    use we_contracts::actions::TargetRef as T;
    match e {
        T::Actor(ActorId::Person(p)) => format!("p{}", p.0),
        T::Actor(ActorId::Creature(c)) => format!("c{}", c.0),
        T::Item(i) => format!("t{}", i.0),
        T::Place(p) => format!("a{}", p.0),
        T::Door(d) => format!("dr{}", d.0),
        T::Zone(z) => format!("zn{}", z.0),
        T::Exit(x) => format!("ex{}", x.0),
        T::Part(a, part) => format!("{}.{:?}", ent_key(&T::Actor(*a)), part).to_ascii_lowercase(),
        T::Good(g) => format!("g.{}", g.as_str()),
    }
}

/// Text key of an actor.
pub fn actor_key(a: ActorId) -> String {
    ent_key(&Ent::Actor(a))
}

/// A degree as the i8 of the specs.
pub fn dv(d: Option<Degree>) -> Option<i8> {
    d.map(Degree::value)
}

/// Round to two decimals (s13 3.3.7: seconds rounded to 0.01 s).
pub fn r2(x: f64) -> f64 {
    we_core::math::round_half_even(x * 100.0) / 100.0
}

/// A data hole: a physical constant needed for the computation is unset (s13 1 invariant 7). The act
/// does nothing and the world logs the gap.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Gap {
    pub what: String,
    pub missing: Vec<String>,
}

impl Gap {
    pub fn new(what: &str, missing: &[&str]) -> Gap {
        Gap { what: what.to_string(), missing: missing.iter().map(|s| (*s).to_string()).collect() }
    }
}

/// Name of a body-timed act in the facts and in the gaps (s13 3.3.7, 6.2).
pub fn timing_key(act: TimedAct) -> &'static str {
    match act {
        TimedAct::Take => "take",
        TimedAct::HandOver => "hand over",
        TimedAct::DoorOpen => "open door",
        TimedAct::DoorClose => "close door",
        TimedAct::Bolt => "bolt",
        TimedAct::KeyInLock => "key in lock",
        TimedAct::Round => "round_s",
        TimedAct::Step { .. } => "step",
    }
}

/// A refusal with its family reason (s13 2 'Refusal'). attempt = time was spent (s13 1 invariant 3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal<R> {
    pub reason: R,
    pub attempt: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
}

impl<R> Refusal<R> {
    pub fn new(reason: R, attempt: bool) -> Refusal<R> {
        Refusal { reason, attempt, role: None }
    }
    #[must_use]
    pub fn on(mut self, role: Role) -> Refusal<R> {
        self.role = Some(role);
        self
    }
}

/// A family reason: a stable key and the nearest coarse contract reason.
pub trait ReasonKey {
    fn key(&self) -> &'static str;
    fn coarse(&self) -> RefuseReason;
}

/// Where a delegated act goes (s13 2 'PlanOrDelegate::Delegate').
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subsystem {
    /// A fight-engine move (we-fight).
    Fight,
    /// A generic world verb.
    World,
    /// A society / link handler (prisoners, pursuit, intimidation).
    Link,
    /// Body locomotion and handling (we-body / we-space movers).
    Body,
    /// The in-scene place graph (go to a place of the scene).
    SceneGraph,
    /// Overworld travel (transport).
    Travel,
    /// The speech subsystem (say, ask, whisper...).
    Speech,
    /// A shop counter (buy from the place).
    Shop,
    /// Another family of this crate or of we-acts-material.
    Family,
    /// A person-level handler (pay rent, buy at a shop).
    Person,
}

/// One delegate step (s13 1 invariant 6: delegation, never duplication).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Delegate {
    pub to: Subsystem,
    /// Verb of the receiving subsystem ("strike", "bind_prisoner", "body_care.play_with", ...).
    pub verb: String,
    /// The compiled fight move when 'to' is Fight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fight: Option<we_contracts::fight::Move>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Ent>,
    pub target_kind: TargetKind,
    /// Extra typed arguments (mode, volume, text kind...).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub args: BTreeMap<String, String>,
}

impl Delegate {
    pub fn new(to: Subsystem, verb: &str, target: Option<Ent>, target_kind: TargetKind) -> Delegate {
        Delegate { to, verb: verb.to_string(), fight: None, target, target_kind, args: BTreeMap::new() }
    }
    #[must_use]
    pub fn arg(mut self, k: &str, v: &str) -> Delegate {
        self.args.insert(k.to_string(), v.to_string());
        self
    }
}

/// Compile a fight delegate to a we-fight move (s13 brief: violence compiles to we-fight Moves).
pub fn fight_move(actor: ActorId, key: &str, target: Option<Ent>, target_kind: TargetKind) -> Option<we_contracts::fight::Move> {
    let key = we_contracts::keys::MoveKey::new(key).ok()?;
    we_fight::MoveKind::of(&key)?;
    Some(we_contracts::fight::Move { actor, key, target, target_kind })
}

/// Sight signature of an act.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SightKind {
    Figure,
    Motion,
    Detail,
}

/// What witnesses may perceive of an act (s13 2 'Signature'); the perception crate decides who notices.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Signature {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sight: Option<SightKind>,
    /// Sound tag ("speech", "shout", "crack_underfoot", "splash", "fall"...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<Volume>,
    /// The victim's own sound (a scream), dropped when gagged, out or dead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub victim_volume: Option<Volume>,
    /// 0..3 loudness grade of motion.
    #[serde(default)]
    pub loud: u8,
    #[serde(default)]
    pub stealth: bool,
    #[serde(default)]
    pub low: bool,
    #[serde(default)]
    pub threat: bool,
}

/// The law offences the families report (society.law OFFENCES; s13 2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Offence {
    Struck,
    Wounded,
    Killed,
    Abducted,
    Confined,
    Robbed,
    Tortured,
    Insulted,
    Trespass,
    Stole,
    Damaged,
    Disobeyed,
}

impl Offence {
    pub fn key(self) -> &'static str {
        match self {
            Offence::Struck => "struck",
            Offence::Wounded => "wounded",
            Offence::Killed => "killed",
            Offence::Abducted => "abducted",
            Offence::Confined => "confined",
            Offence::Robbed => "robbed",
            Offence::Tortured => "tortured",
            Offence::Insulted => "insulted",
            Offence::Trespass => "trespass",
            Offence::Stole => "stole",
            Offence::Damaged => "damaged",
            Offence::Disobeyed => "disobeyed",
        }
    }
    /// The contract offence (one to one).
    pub fn kind(self) -> OffenceKind {
        match self {
            Offence::Struck => OffenceKind::Struck,
            Offence::Wounded => OffenceKind::Wounded,
            Offence::Killed => OffenceKind::Killed,
            Offence::Abducted => OffenceKind::Abducted,
            Offence::Confined => OffenceKind::Confined,
            Offence::Robbed => OffenceKind::Robbed,
            Offence::Stole => OffenceKind::Stole,
            Offence::Tortured => OffenceKind::Tortured,
            Offence::Insulted => OffenceKind::Insulted,
            Offence::Disobeyed => OffenceKind::Disobeyed,
            Offence::Trespass => OffenceKind::Trespassed,
            Offence::Damaged => OffenceKind::Damaged,
        }
    }
}

/// A law event for society.law.qualify (s13 3.3.5). Society never forbids: it qualifies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LawEvent {
    pub kind: Offence,
    pub actor: ActorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub victim: Option<Ent>,
    #[serde(default)]
    pub at_war: bool,
    #[serde(default)]
    pub self_defence: bool,
    /// The act was done by lawful order or sentence.
    #[serde(default)]
    pub order: bool,
}

impl LawEvent {
    pub fn new(kind: Offence, actor: ActorId, victim: Option<Ent>) -> LawEvent {
        LawEvent { kind, actor, victim, at_war: false, self_defence: false, order: false }
    }
}

/// A trace left by an act (s13 2 'Trace').
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trace {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<PlaceId>,
    /// Exact family trace key ("blood", "rope_marks", "drag_furrow", "pyre_ash"...).
    pub kind: String,
    /// The entity the trace is on (a body, a thing) when not the place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<Ent>,
    pub by: ActorId,
    /// Minutes the trace stays detectable (f64::INFINITY = lives with the item).
    pub fade_min: f64,
    /// 0..1.
    pub strength: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meaning: Option<String>,
}

/// Five tie scales of the social-ties spec (recipient's / witness's tie toward the actor).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TieAxis {
    Close,
    Trust,
    Respect,
    Grudge,
    Fear,
}

impl TieAxis {
    pub const ALL: [TieAxis; 5] = [TieAxis::Close, TieAxis::Trust, TieAxis::Respect, TieAxis::Grudge, TieAxis::Fear];
    pub fn key(self) -> &'static str {
        match self {
            TieAxis::Close => "close",
            TieAxis::Trust => "trust",
            TieAxis::Respect => "respect",
            TieAxis::Grudge => "grudge",
            TieAxis::Fear => "fear",
        }
    }
}

/// A typed value in a state or knowledge effect.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Val {
    Bool(bool),
    Int(i64),
    Num(f64),
    Text(String),
    Ent(Ent),
    Ents(Vec<Ent>),
}

/// Fields of a state or knowledge effect (sorted keys).
pub type Vals = BTreeMap<String, Val>;

/// Build a field map from pairs.
pub fn vals(pairs: Vec<(&str, Val)>) -> Vals {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

/// A wound effect (the body crate allocates the wound id and integrates bleeding).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WoundFx {
    pub part: Option<BodyPart>,
    pub kind: WoundKind,
    /// 1..5.
    pub severity: u8,
    pub bleed_ml_min: f64,
    /// Cause tag ("blow", "fall", "strain", "knuckles", "bite"...).
    pub cause: String,
}

/// One entry of the typed effect journal (s13 2 'Effect{who, what, key, delta}').
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocEffect {
    /// Time charged to the actor's clock.
    Time { who: ActorId, seconds: f64 },
    Wound { who: Ent, wound: WoundFx },
    /// A named body or social state of an entity ("bound", "gagged", "airway", "guarding", "riding",
    /// "elevated_m", "society.ban" ...). 'vals' empty with 'on=false' clears it.
    State { who: Ent, key: String, on: bool, vals: Vals },
    /// The actor grabs / keeps hold of somebody.
    Grab { who: ActorId, target: Ent },
    /// An item changes holder (from None = from the world / a place).
    Item { item: Ent, from: Option<Ent>, to: Ent, slot: Option<String> },
    /// The owner of an item changes (None = ownerless).
    Owner { item: Ent, to: Option<ActorId> },
    Door { door: Ent, from: Option<DoorState>, to: DoorState },
    /// A fact becomes known ("saw.bind.p_0000000000000001", "said.p_0000000000000002.oath" ...). An
    /// entity in the key is its `TargetRef::fact_word`, so an observation can show it as a handle.
    Known { who: ActorId, key: String, vals: Vals },
    /// An estimate on a fixed ordinal scale (s13 5.3.5). `about` is "count:<word>", "length:<word>",
    /// "mass:<word>" or "dir:<word>"; an entity in it is its `TargetRef::fact_word`, as in `Known`.
    Estimate { who: ActorId, about: String, est: crate::knowledge::Estimate },
    Posture { who: ActorId, to: Posture },
    /// Self-motion over a distance.
    Move { who: ActorId, cls: String, metres: f64, target: Option<Ent>, up_m: f64, finished: bool },
    Tie { who: Ent, toward: ActorId, axis: TieAxis, delta: i32 },
    Mood { who: Ent, axis: MoodAxis, delta: i32 },
    /// A skill growth mark (applied at sleep by the mind crate).
    SkillMark { who: ActorId, skill: SkillId, marks: i32 },
    /// A skill was used (decay clock).
    SkillUsed { who: ActorId, skill: SkillId },
    /// A memory-ledger call: perceive the scene with an attention factor.
    Perceive { who: ActorId, attention: f64 },
    /// A memory-ledger call: rehearse facts of a scope with a share.
    Rehearse { who: ActorId, scope: String, share: f64 },
    /// A thing is made (text copy, map, figurine, curio...).
    Made { by: ActorId, spec: String, on: Option<Ent>, vals: Vals },
    /// Money between parties (double entry).
    Money { from: Ent, to: Ent, amount: u32 },
    /// Counted goods between parties.
    Goods { from: Ent, to: Ent, good: String, n: u32 },
    /// An obligation (debt, oath, deal, truce, hire, marriage).
    Obligation { kind: String, debtor: Ent, creditor: Ent, good: Option<String>, amount: u32, due_min: Option<i64> },
    /// Debts settled.
    Settle { debtor: Ent, creditor: Ent, good: Option<String>, amount: u32 },
    /// A society record (s13 7.3.5).
    Record(crate::talk::SocialRecord),
    /// A symbolic delta of the play/art/faith fx tables (resolved by mind/body/society).
    Fx { who: Ent, what: String, key: String, delta: String },
    /// A request signal to another party (borrow; s13 6.3.7).
    Request { from: ActorId, to: Ent, what: String },
    /// A body-need delta (fasting start, portion eaten, sleep deferred).
    Need { who: ActorId, key: String, delta: f64 },
}

/// A process the act starts (s13 12 process manager).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProcessState {
    pub cls: String,
    pub actor: ActorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Ent>,
    pub seconds: f64,
    #[serde(default)]
    pub done_m: f64,
    #[serde(default)]
    pub total_m: f64,
    #[serde(default)]
    pub finished: bool,
    #[serde(default)]
    pub passive: bool,
}

/// One row of an action menu (s13 9 'OfferRow'), sorted by (-score, cls, target).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct OfferRow {
    pub cls: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Ent>,
    pub score: i32,
}

/// Sort menu rows deterministically: score descending, then class, then target key.
pub fn sort_offers(rows: &mut Vec<OfferRow>) {
    rows.sort_by(|a, b| {
        b.score.cmp(&a.score).then_with(|| a.cls.cmp(&b.cls)).then_with(|| a.target.as_ref().map(ent_key).cmp(&b.target.as_ref().map(ent_key)))
    });
    rows.dedup();
}

/// A check request (s13 2 'CheckSpec').
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckSpec {
    pub skill: SkillId,
    pub difficulty: Difficulty,
    /// Additive percentile-style modifier.
    #[serde(default)]
    pub modifier: i32,
    /// Opposed: the other side rolls this skill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versus: Option<SkillId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opponent: Option<ActorId>,
}

impl CheckSpec {
    pub fn plain(skill: SkillId, difficulty: Difficulty) -> CheckSpec {
        CheckSpec { skill, difficulty, modifier: 0, versus: None, opponent: None }
    }
}

/// Roll context: every roll key is (family, class, actor, other, scene ms, action counter, tag)
/// (s13 1 invariant 5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollCtx {
    pub family: String,
    pub cls: String,
    pub actor: ActorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<Ent>,
    /// World time in ms; that of an old world is past the range of an i64.
    #[serde(with = "we_core::canon::i128_str")]
    pub ms: i128,
    pub n: u64,
}

impl RollCtx {
    pub fn new(family: &str, cls: &str, actor: ActorId, other: Option<Ent>, ms: i128, n: u64) -> RollCtx {
        RollCtx { family: family.to_string(), cls: cls.to_string(), actor, other, ms, n }
    }
    /// The roll key of a tag.
    pub fn key(&self, tag: &str) -> RollKey {
        let other = self.other.as_ref().map(ent_key).unwrap_or_default();
        let (family, cls) = (self.family.as_str(), self.cls.as_str());
        // A key part is typed: a time that fits an i64 stays one, so its dice are those of before.
        let key = match i64::try_from(self.ms) {
            Ok(ms) => RollKey::new(("acts", family, cls, self.actor, (other.as_str(), ms, self.n))),
            Err(_) => RollKey::new(("acts", family, cls, self.actor, (other.as_str(), self.ms, self.n))),
        };
        key.sub(tag)
    }
}

/// The physics / checks port of the family executors (s13 10 "physics/checks"). Every answer may be
/// None: a missing sheet is a Gap, never a guessed roll.
pub trait Physics {
    /// A skill check: degree.
    fn check(&self, actor: ActorId, spec: &CheckSpec, key: &RollKey) -> Option<Degree>;
    /// Opposed check: (active degree, passive degree, active won).
    fn opposed(&self, actor: ActorId, other: ActorId, spec: &CheckSpec, key: &RollKey) -> Option<(Degree, Degree, bool)>;
    /// Force against force: (does 'a' win?, the degree of a's own wrestling check). The degree is None
    /// when physics decides without dice.
    fn force_vs_force(&self, a: ActorId, b: ActorId, key: &RollKey) -> Option<(bool, Option<Degree>)>;
    /// Effective pulling force of an actor, N.
    fn effective_force_n(&self, a: ActorId) -> Option<f64>;
    /// Hiding against one observer: (hide degree, detected). The hider rolls stealth at the difficulty
    /// and modifier of 'spec' (w1 7.10 / 8.7); the observer's side does not see it.
    fn stealth_vs_attention(&self, hider: ActorId, observer: ActorId, active: bool, spec: &CheckSpec, key: &RollKey) -> Option<(Degree, bool)>;
    /// Persuasion: agreed?
    fn persuade(&self, actor: ActorId, target: ActorId, trust: i32, topic: &str, cost: f64, key: &RollKey) -> Option<bool>;
    /// Persuasion with grounds (p6 3.16): agreed? None = no answer (a missing sheet: a gap).
    /// Every port answers it itself: a default could only drop the grounds unseen.
    #[allow(clippy::too_many_arguments)]
    fn persuade_with(&self, actor: ActorId, target: ActorId, trust: i32, topic: &str, cost: f64, grounds: &[we_checks::social::Ground], key: &RollKey) -> Option<bool>;
    /// A keyed die 1..=sides.
    fn die(&self, key: &RollKey, sides: u32) -> u32;
}

/// The we-checks backed physics port: one sheet per actor, the standard judge rules and act dice.
pub struct JudgePhysics {
    pub judge: we_checks::Judge,
    pub dice: DiceSource,
    pub sheets: BTreeMap<ActorId, we_checks::Actor>,
}

impl JudgePhysics {
    pub fn new(seed: WorldSeed) -> JudgePhysics {
        JudgePhysics { judge: we_checks::Judge::standard(), dice: DiceSource::new(seed, DiceScope::Act), sheets: BTreeMap::new() }
    }
    /// Add a reference-body sheet with skills.
    pub fn with_sheet(mut self, id: ActorId, age: f64, skills: &[(SkillId, u8)]) -> JudgePhysics {
        if let Ok(a) = we_checks::actor::sheet(id, age, skills, &[]) {
            self.sheets.insert(id, a);
        }
        self
    }
    fn ctx(spec: &CheckSpec) -> we_checks::CheckCtx {
        let mut c = we_checks::CheckCtx::at(spec.difficulty);
        c.modifier = f64::from(spec.modifier.clamp(-60, 60));
        c
    }
}

impl Physics for JudgePhysics {
    fn check(&self, actor: ActorId, spec: &CheckSpec, key: &RollKey) -> Option<Degree> {
        let a = self.sheets.get(&actor)?;
        self.judge.check(a, spec.skill, &self.dice, key, &Self::ctx(spec)).ok().map(|r| r.degree())
    }
    fn opposed(&self, actor: ActorId, other: ActorId, spec: &CheckSpec, key: &RollKey) -> Option<(Degree, Degree, bool)> {
        let a = self.sheets.get(&actor)?;
        let b = self.sheets.get(&other)?;
        let ra = self.judge.check(a, spec.skill, &self.dice, &key.sub("a"), &Self::ctx(spec)).ok()?;
        let rb = self.judge.check(b, spec.versus.unwrap_or(spec.skill), &self.dice, &key.sub("p"), &we_checks::CheckCtx::default()).ok()?;
        let o = we_checks::resolve::opposed(&ra, &rb, false);
        Some((ra.degree(), rb.degree(), o.active_won))
    }
    fn force_vs_force(&self, a: ActorId, b: ActorId, key: &RollKey) -> Option<(bool, Option<Degree>)> {
        let (x, y) = (self.sheets.get(&a)?, self.sheets.get(&b)?);
        self.judge.force_vs_force(x, y, &self.dice, key).ok().map(|r| (r.a_wins, r.a_check.as_ref().map(|c| c.degree())))
    }
    fn effective_force_n(&self, a: ActorId) -> Option<f64> {
        self.sheets.get(&a).map(we_checks::contests::effective_force_n)
    }
    fn stealth_vs_attention(&self, hider: ActorId, observer: ActorId, active: bool, spec: &CheckSpec, key: &RollKey) -> Option<(Degree, bool)> {
        let (h, o) = (self.sheets.get(&hider)?, self.sheets.get(&observer)?);
        self.judge.stealth_vs_attention_with(h, o, &self.dice, key, None, active, None, &Self::ctx(spec)).ok().map(|r| (r.hide.degree(), r.detected))
    }
    fn persuade(&self, actor: ActorId, target: ActorId, trust: i32, topic: &str, cost: f64, key: &RollKey) -> Option<bool> {
        self.persuade_with(actor, target, trust, topic, cost, &[], key)
    }
    fn persuade_with(&self, actor: ActorId, target: ActorId, trust: i32, topic: &str, cost: f64, grounds: &[we_checks::social::Ground], key: &RollKey) -> Option<bool> {
        let (a, b) = (self.sheets.get(&actor)?, self.sheets.get(&target)?);
        let att = we_checks::social::Attitude::new(trust.clamp(-100, 100));
        let ask = we_checks::social::Ask { topic: we_checks::TopicId::named(topic), cost: cost.clamp(0.0, 100.0) };
        self.judge.persuade(a, b, &att, &ask, grounds, &self.dice, key).ok().map(|(r, _)| r.agreed())
    }
    fn die(&self, key: &RollKey, sides: u32) -> u32 {
        self.dice.roll(key, sides.max(1))
    }
}

/// Fixed physics for tests and replays: degrees by (actor, skill) with a default, fixed contests.
#[derive(Clone, Debug, Default)]
pub struct FixedPhysics {
    pub degrees: BTreeMap<(ActorId, SkillId), Degree>,
    pub default: Option<Degree>,
    /// Does the active side win its opposed contests? A hider who wins is not detected.
    pub versus_won: Option<bool>,
    pub force_won: Option<bool>,
    pub force_n: BTreeMap<ActorId, f64>,
    /// Detection by single observers; overrides what 'versus_won' says for them.
    pub detected: BTreeMap<ActorId, bool>,
    pub agreed: Option<bool>,
    pub dies: BTreeMap<u32, u32>,
    /// Stream for unfixed dice.
    pub seed: u64,
}

impl FixedPhysics {
    pub fn degree(d: Degree) -> FixedPhysics {
        FixedPhysics { default: Some(d), versus_won: Some(true), force_won: Some(true), agreed: Some(true), ..FixedPhysics::default() }
    }
}

impl Physics for FixedPhysics {
    fn check(&self, actor: ActorId, spec: &CheckSpec, _key: &RollKey) -> Option<Degree> {
        self.degrees.get(&(actor, spec.skill)).copied().or(self.default)
    }
    fn opposed(&self, actor: ActorId, _other: ActorId, spec: &CheckSpec, key: &RollKey) -> Option<(Degree, Degree, bool)> {
        let d = self.check(actor, spec, key)?;
        Some((d, Degree::Failure, self.versus_won?))
    }
    /// The outcome is fixed without dice, so there is no degree of an own check.
    fn force_vs_force(&self, _a: ActorId, _b: ActorId, _key: &RollKey) -> Option<(bool, Option<Degree>)> {
        self.force_won.map(|won| (won, None))
    }
    fn effective_force_n(&self, a: ActorId) -> Option<f64> {
        self.force_n.get(&a).copied()
    }
    /// The degree and the detection are fixed, so the difficulty does not move them. An observer without
    /// an entry of its own follows 'versus_won'; with neither there is no answer.
    fn stealth_vs_attention(&self, hider: ActorId, observer: ActorId, _active: bool, spec: &CheckSpec, key: &RollKey) -> Option<(Degree, bool)> {
        let d = self.check(hider, spec, key)?;
        let detected = self.detected.get(&observer).copied().or_else(|| self.versus_won.map(|won| !won))?;
        Some((d, detected))
    }
    fn persuade(&self, _actor: ActorId, _target: ActorId, _trust: i32, _topic: &str, _cost: f64, _key: &RollKey) -> Option<bool> {
        self.agreed
    }
    /// The answer is fixed, so the grounds do not move it.
    fn persuade_with(&self, _actor: ActorId, _target: ActorId, _trust: i32, _topic: &str, _cost: f64, _grounds: &[we_checks::social::Ground], _key: &RollKey) -> Option<bool> {
        self.agreed
    }
    fn die(&self, key: &RollKey, sides: u32) -> u32 {
        if let Some(v) = self.dies.get(&sides) {
            return (*v).clamp(1, sides.max(1));
        }
        let s = Stream::from_key(key.raw()).sub(self.seed);
        s.die("die", sides)
    }
}

/// Grade a degree to the usual four-way result.
pub fn grade_degree(d: Option<Degree>) -> i8 {
    d.map_or(3, Degree::value)
}

/// MET values of the family MET keys (Compendium of Physical Activities 2011, Ainsworth et al.;
/// 1 MET = 1 kcal/kg/h).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Met {
    Rest,
    Sedentary,
    Stand,
    Hands,
    Walk,
    Walk3_2,
    Walk4_8,
    Walk5_6,
    Fight,
    FightLight,
    Wrestle,
    Drag,
    Run6_4,
    Run8,
    Run9_7,
    Run11_3,
    Run14_5,
    Run22_5,
    Cooking,
    Swim,
    ArmWork,
    Carry,
    PullOut,
    CarryUp11,
    CarryUp7,
    Ford,
    Lifting,
    Rowing,
    Dig,
}

impl Met {
    /// MET value.
    pub fn value(self) -> f64 {
        match self {
            Met::Rest => 1.0,          // 07010
            Met::Sedentary => 1.3,     // 07021 sitting quietly
            Met::Stand => 1.8,         // 09071 standing, talking [unverified]
            Met::Hands => 2.3,         // light hand work standing [unverified]
            Met::Walk => 3.5,          // 17190 walking 3.0 mph
            Met::Walk3_2 => 2.8,       // 17170 walking 2.0 mph
            Met::Walk4_8 => 3.5,       // 17190
            Met::Walk5_6 => 4.3,       // 17200 walking 3.5 mph
            Met::Fight => 10.0,        // 15430 martial arts / boxing in ring [unverified]
            Met::FightLight => 5.5,    // [unverified] half-hearted fighting
            Met::Wrestle => 6.0,       // 15730 wrestling
            Met::Drag => 6.0,          // [unverified] dragging a load
            Met::Run6_4 => 6.0,        // 12020 jogging general
            Met::Run8 => 8.3,          // 12030 running 5 mph
            Met::Run9_7 => 9.8,        // 12050 running 6 mph
            Met::Run11_3 => 11.0,      // 12070 running 7 mph
            Met::Run14_5 => 12.8,      // 12100 running 9 mph (14.5 km/h)
            Met::Run22_5 => 23.0,      // 12135 sprint 14 mph (22.5 km/h)
            Met::Cooking => 2.0,       // 05050 light manual work
            Met::Swim => 6.0,          // 18310 swimming leisurely
            Met::ArmWork => 3.5,       // [unverified] arm work
            Met::Carry => 5.0,         // 17020 carrying 1-15 lb
            Met::PullOut => 6.0,       // [unverified]
            Met::CarryUp11 => 11.0,    // carry up stairs (climb proxy; Compendium 2011 #15535 rock climbing 8.0)
            Met::CarryUp7 => 7.0,      // [unverified] climbing down proxy
            Met::Ford => 6.0,          // [unverified] wading against current
            Met::Lifting => 6.0,       // 11610 lifting heavy [unverified]
            Met::Rowing => 3.5,        // 18070 canoeing leisurely
            Met::Dig => 5.0,           // 08050 digging
        }
    }
    /// The nearest we-acts MET key (for the catalogue).
    pub fn acts(self) -> we_acts::MetKey {
        use we_acts::MetKey as M;
        match self {
            Met::Rest => M::Rest,
            Met::Sedentary => M::Sit,
            Met::Stand => M::Stand,
            Met::Hands | Met::Cooking | Met::ArmWork => M::Hands,
            Met::Fight | Met::FightLight | Met::Wrestle => M::Fight,
            Met::Drag | Met::Carry | Met::PullOut => M::Carry,
            Met::Lifting => M::Lift,
            Met::Dig | Met::CarryUp11 | Met::CarryUp7 => M::Dig,
            _ => M::Walk,
        }
    }
}

/// Difficulty from a data key.
pub fn diff(s: &str) -> Difficulty {
    match s {
        "routine" => Difficulty::Routine,
        "easy" => Difficulty::Easy,
        "hard" => Difficulty::Hard,
        "very_hard" => Difficulty::VeryHard,
        "extreme" => Difficulty::Extreme,
        _ => Difficulty::Average,
    }
}

/// Skill from a builtin name.
pub fn skill(s: &str) -> Option<SkillId> {
    SkillId::builtin_by_name(s)
}

/// Shared result of an act of a family (what the world applies).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Outcome {
    /// Family result key ("ok", "partial", "fail", "fumble", "resisted", "held", "out", "dead", "seen",
    /// "pending", "unheard", "win", "lose", ...).
    pub result: String,
    pub effects: Vec<SocEffect>,
    pub traces: Vec<Trace>,
    pub law: Vec<LawEvent>,
    pub signature: Signature,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<ProcessState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<Gap>,
    pub seconds: f64,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use we_core::id::PersonId;

    /// The clock of an old world does not fit an i64 of milliseconds: its rolls differ by the moment, and are
    /// kept in a record. The dice of a small clock stay what they were.
    #[test]
    fn the_rolls_of_an_old_world_have_their_keys() {
        let me = ActorId::Person(PersonId(1));
        let at = |ms: i128| RollCtx::new("paf", "pray", me, None, ms, 7);
        assert_eq!(at(1000).key("t"), RollKey::new(("acts", "paf", "pray", me, ("", 1000_i64, 7_u64))).sub("t"));
        let old = we_core::time::Instant::at_minute(7_250_000_000_000_000).total_ms();
        assert!(i64::try_from(old).is_err());
        assert_ne!(at(old).key("t"), at(old + 1).key("t"));
        let kept = serde_json::to_string(&at(old)).unwrap();
        assert_eq!(serde_json::from_str::<RollCtx>(&kept).unwrap(), at(old));
    }

    /// w1 7.10 / 8.7: the difficulty and the modifier of the act's spec reach the hide roll of a watched
    /// contest, whether the observer searches or not.
    #[test]
    fn the_spec_of_a_watched_hide_reaches_its_roll() {
        let p = |n: u64| ActorId::Person(PersonId(n));
        let phys = JudgePhysics::new(WorldSeed(11)).with_sheet(p(1), 30.0, &[(SkillId::STEALTH, 60)]).with_sheet(p(2), 30.0, &[(SkillId::ATTENTION, 40)]);
        let average = CheckSpec::plain(SkillId::STEALTH, Difficulty::Average);
        let very_hard = CheckSpec::plain(SkillId::STEALTH, Difficulty::VeryHard);
        let hindered = CheckSpec { modifier: -30, ..average.clone() };
        for active in [false, true] {
            for spec in [&very_hard, &hindered] {
                let (mut worse, mut newly_seen) = (0, 0);
                for n in 0..300u64 {
                    let key = RollKey::new(("watched-hide", n));
                    let (base, base_seen) = phys.stealth_vs_attention(p(1), p(2), active, &average, &key).unwrap();
                    let (d, seen) = phys.stealth_vs_attention(p(1), p(2), active, spec, &key).unwrap();
                    // The same dice: a harder check never hides better.
                    assert!(d.value() <= base.value(), "{n} active {active} {spec:?}: {d:?} {base:?}");
                    assert!(seen || !base_seen, "{n} active {active} {spec:?}");
                    worse += usize::from(d.value() < base.value());
                    newly_seen += usize::from(seen && !base_seen);
                }
                assert!(worse > 0 && newly_seen > 0, "active {active} {spec:?}: worse {worse}, newly seen {newly_seen}");
            }
        }
    }

    /// The fixed port never invents a roll or a blind watcher: without an answer it answers None.
    #[test]
    fn a_fixed_hide_without_an_answer_is_none() {
        let p = |n: u64| ActorId::Person(PersonId(n));
        let spec = CheckSpec::plain(SkillId::STEALTH, Difficulty::Average);
        let ask = |phys: &FixedPhysics| phys.stealth_vs_attention(p(1), p(3), false, &spec, &RollKey::new("fixed-hide"));
        assert_eq!(ask(&FixedPhysics::default()), None);
        // Only the degree, only the contest.
        assert_eq!(ask(&FixedPhysics { default: Some(Degree::Success), ..FixedPhysics::default() }), None);
        assert_eq!(ask(&FixedPhysics { versus_won: Some(true), ..FixedPhysics::default() }), None);
        // The contest decides the detection, and the observer's own entry goes before it.
        let mut phys = FixedPhysics::degree(Degree::Success);
        assert_eq!(ask(&phys), Some((Degree::Success, false)));
        phys.versus_won = Some(false);
        assert_eq!(ask(&phys), Some((Degree::Success, true)));
        phys.detected.insert(p(3), false);
        assert_eq!(ask(&phys), Some((Degree::Success, false)));
        // The hider's own degree goes before the default.
        phys.degrees.insert((p(1), SkillId::STEALTH), Degree::Failure);
        assert_eq!(ask(&phys), Some((Degree::Failure, false)));
    }

    /// A staged covert act follows the pipeline's degree: a failed one is noticed by whoever watches.
    #[test]
    fn a_failed_staged_covert_act_is_noticed_by_its_watcher() {
        use crate::staging::Staged;
        use crate::things::{Slot, Watcher, XCls, XEnt, XFacts, XFrame, XItem};
        use we_contracts::scales::ItemKind;
        use we_core::id::ItemId;
        let p = |n: u64| ActorId::Person(PersonId(n));
        let here = PlaceId(5);
        let mut x = XFacts::new(p(1)).with(ItemId(1), XItem::new("mug", ItemKind::Misc, Slot::Place, Ent::Place(here), 0.3).owned(p(2)));
        x.place = Some(here);
        x.present = vec![p(1), p(2), p(3), p(4)];
        x.watchers = vec![Watcher { id: p(3), sees: true }, Watcher { id: p(4), sees: false }];
        let thief = p(1);
        for (cls, fact) in [
            (XCls::Appropriate, format!("saw.appropriate.{thief}")),
            (XCls::Steal, format!("saw.steal.{thief}")),
            (XCls::Hide, format!("item:{}", Ent::Item(ItemId(1)).fact_word())),
        ] {
            let staged = Staged::Things { f: XFrame::new(cls, p(1)).p(XEnt::Item(ItemId(1))), x: x.clone(), roll: RollCtx::new(crate::things::FAMILY, cls.key(), p(1), None, 1000, 7) };
            for (degree, noticed) in [(Degree::Failure, true), (Degree::Success, false)] {
                let run = staged.run_at(degree);
                assert_eq!(run.refusal, None, "{} {degree:?}", cls.key());
                let o = run.outcome.unwrap();
                let told: Vec<ActorId> = o.effects.iter().filter_map(|e| if let SocEffect::Known { who, key, .. } = e { (*key == fact).then_some(*who) } else { None }).collect();
                let want = if noticed { vec![p(3)] } else { Vec::new() };
                assert_eq!(told, want, "{} {degree:?}: {o:?}", cls.key());
            }
        }
    }
}
