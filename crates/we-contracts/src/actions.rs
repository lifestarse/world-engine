//! Actions: request, ruling, verdict, cost, outcome (s01 3.3). An NPC brain or the world's compilation
//! of a controller 'Intent' produces an 'ActionRequest'; a judge made of laws returns 'Ruling's which fold
//! into a 'Verdict'; executing produces an 'Outcome'.

use crate::effect::Effect;
use crate::error::ContractError;
use crate::keys::*;
use crate::scales::{BodyPart, Degree, Difficulty, SkillId};
use crate::simple::{SimpleMap, SimpleValue};
use crate::validate::{is_default, is_false, is_zero_f64, Errs, Record};
use serde::{Deserialize, Serialize};
use we_core::error::InvalidReason;
use we_core::id::EventSeq;
use we_core::units::Money;

key_type!(
    /// A refusal code or reason key ("key.repeat", "body.exhausted", "cost.money"). Non-empty = refusal.
    CodeKey, crate::keys::is_dotted);

/// Refusal code of a replayed idempotency key (s01 5).
pub const KEY_REPEAT: &str = "key.repeat";

/// What an act, a move or an effect is aimed at (world side: holds world ids, never crosses into an
/// observation).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetRef {
    Actor(ActorId),
    Item(ItemId),
    Place(PlaceId),
    Door(DoorId),
    Zone(ZoneId),
    Exit(ExitId),
    /// A body part of an actor (press a wound, aim).
    Part(ActorId, BodyPart),
    /// A substance or counted good (water of the river, grain in store).
    Good(GoodId),
}

/// Entity reference of the act pipeline (same space as targets).
pub type EntityId = TargetRef;

impl TargetRef {
    pub fn actor(&self) -> Option<ActorId> {
        match self {
            TargetRef::Actor(a) | TargetRef::Part(a, _) => Some(*a),
            _ => None,
        }
    }

    /// \[NEW\] The word that names this target in a fact key ("saw.steal.<word>") or a fact value: the
    /// text form of its id, which `control::has_id_text` finds and an observation turns into a handle.
    /// A part is its actor and the part in lower case; a good has no id and keeps its key.
    pub fn fact_word(&self) -> String {
        match self {
            TargetRef::Actor(a) => a.to_string(),
            TargetRef::Item(i) => i.to_string(),
            TargetRef::Place(p) => p.to_string(),
            TargetRef::Door(d) => d.to_string(),
            TargetRef::Zone(z) => z.to_string(),
            TargetRef::Exit(x) => x.to_string(),
            TargetRef::Part(a, part) => format!("{a}.{}", format!("{part:?}").to_ascii_lowercase()),
            TargetRef::Good(g) => format!("g.{}", g.as_str()),
        }
    }
}

/// A request to act (s01 3.3). No place and no time: the world supplies them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionRequest {
    pub actor: ActorId,
    pub verb: VerbKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetRef>,
    /// Items used.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub using: Vec<ItemId>,
    #[serde(default, skip_serializing_if = "SimpleValue::is_null")]
    pub args: SimpleValue,
    /// Opposed check against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versus: Option<ActorId>,
    /// Idempotency key; empty = no replay protection.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// Involuntary move (panic, shock, swept): the judge skips laws of kind Will.
    #[serde(default, skip_serializing_if = "is_false")]
    pub forced: bool,
}

impl ActionRequest {
    pub fn new(actor: ActorId, verb: VerbKey) -> ActionRequest {
        ActionRequest { actor, verb, target: None, using: Vec::new(), args: SimpleValue::NULL, versus: None, key: String::new(), forced: false }
    }
}

impl Record for ActionRequest {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(!self.args.is_simple(), "args", "simple data only");
        e.rule(self.versus == Some(self.actor), "versus", "opposed against oneself");
        e.finish()
    }
}

/// Cost of an act. Money is non-negative (critic C6) and omitted from JSON when zero.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cost {
    pub minutes: u32,
    /// kcal ("effort" in Python).
    pub effort_kcal: u32,
    /// Consumed goods, one entry per unit (a repeated key = several units).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub things: Vec<GoodId>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub money: Money,
    /// Exact duration; 0 = only minutes known.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub seconds: f64,
}

impl Cost {
    pub fn minutes(m: u32) -> Cost {
        Cost { minutes: m, ..Cost::default() }
    }
    /// The duration in seconds: 'seconds' when set, else whole minutes.
    pub fn duration_s(&self) -> f64 {
        if self.seconds > 0.0 {
            self.seconds
        } else {
            f64::from(self.minutes) * 60.0
        }
    }
    /// Sum of two costs (things concatenated, money saturating).
    pub fn plus(&self, o: &Cost) -> Cost {
        let mut things = self.things.clone();
        things.extend(o.things.iter().cloned());
        Cost {
            minutes: self.minutes.saturating_add(o.minutes),
            effort_kcal: self.effort_kcal.saturating_add(o.effort_kcal),
            things,
            money: self.money + o.money,
            seconds: self.seconds + o.seconds,
        }
    }
}

impl Record for Cost {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        if self.money.is_negative() {
            e.bad("cost.money", InvalidReason::Negative);
        }
        e.nonneg("cost.seconds", self.seconds);
        e.finish()
    }
}

/// A skill check to roll for an act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckSpec {
    pub skill: SkillId,
    pub difficulty: Difficulty,
    #[serde(default, skip_serializing_if = "is_default")]
    pub modifier: i32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub advantage: u32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub disadvantage: u32,
    #[serde(default, skip_serializing_if = "SimpleValue::is_null")]
    pub tool: SimpleValue,
    /// Opponent's skill for an opposed roll.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versus_skill: Option<SkillId>,
}

impl CheckSpec {
    pub fn new(skill: SkillId) -> CheckSpec {
        CheckSpec { skill, difficulty: Difficulty::Average, modifier: 0, advantage: 0, disadvantage: 0, tool: SimpleValue::NULL, versus_skill: None }
    }
    /// Copy with the difficulty shifted by 'steps' (+ = harder), clamped to the scale.
    pub fn harder(&self, steps: i32) -> CheckSpec {
        CheckSpec { difficulty: self.difficulty.harder(steps), ..self.clone() }
    }
}

impl Record for CheckSpec {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(!self.tool.is_simple(), "check.tool", "simple data only");
        e.finish()
    }
}

/// The answer of ONE law. A refusal carries no adjustments.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ruling {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<CodeKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<CodeKey>,
    /// Difficulty steps (+ = harder).
    #[serde(default, skip_serializing_if = "is_default")]
    pub shift: i32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub modifier: i32,
}

impl Ruling {
    pub fn allow() -> Ruling {
        Ruling::default()
    }
    pub fn refuse(code: CodeKey) -> Ruling {
        Ruling { code: Some(code), ..Ruling::default() }
    }
    pub fn adjust(shift: i32, modifier: i32) -> Ruling {
        Ruling { code: None, reason: None, shift, modifier }
    }
    pub fn refused(&self) -> bool {
        self.code.is_some()
    }
}

impl Record for Ruling {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(self.refused() && (self.shift != 0 || self.modifier != 0), "ruling", "a refusal carries no adjustments");
        e.finish()
    }
}

scale!(
    /// Kind of a law. Will laws are skipped for forced requests. Society laws only qualify (tag offences),
    /// they never refuse (principle 10); a refusing society ruling is ignored by 'fold_rulings'.
    LawKind { Physics => "physics", Body => "body", Will => "will", Society => "society" });

/// The folded judgement of all laws.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verdict {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<CodeKey>,
    /// Name of the refusing law.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub law: Option<CodeKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<CodeKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<Cost>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<CheckSpec>,
}

impl Verdict {
    pub fn accept(cost: Option<Cost>, check: Option<CheckSpec>) -> Verdict {
        Verdict { ok: true, code: None, law: None, reason: None, cost, check }
    }
    pub fn refuse(code: CodeKey, law: Option<CodeKey>, reason: Option<CodeKey>) -> Verdict {
        Verdict { ok: false, code: Some(code), law, reason, cost: None, check: None }
    }
}

impl Record for Verdict {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(self.ok && self.code.is_some(), "verdict.code", "ok verdict carries no code");
        e.rule(!self.ok && self.code.is_none(), "verdict.code", "refusal needs a code");
        e.rule(!self.ok && self.check.is_some(), "verdict.check", "refusal carries no check");
        if let Some(c) = &self.cost {
            e.nested(c);
        }
        if let Some(c) = &self.check {
            e.nested(c);
        }
        e.finish()
    }
}

/// Fold rulings into a verdict (s01 3.3): laws in order; the first refusal (of a non-society law)
/// gives 'Verdict{ok:false}' without a check; otherwise the check's difficulty is shifted by the sum
/// of shifts (clamped) and the modifiers are added. Forced requests skip Will laws.
pub fn fold_rulings(check: Option<CheckSpec>, cost: Option<Cost>, rulings: &[(CodeKey, LawKind, Ruling)], forced: bool) -> Verdict {
    let mut shift = 0i32;
    let mut modifier = 0i32;
    for (law, kind, r) in rulings {
        if forced && *kind == LawKind::Will {
            continue;
        }
        if let Some(code) = &r.code {
            if *kind == LawKind::Society {
                continue;
            }
            return Verdict::refuse(code.clone(), Some(law.clone()), r.reason.clone());
        }
        shift = shift.saturating_add(r.shift);
        modifier = modifier.saturating_add(r.modifier);
    }
    let check = check.map(|c| {
        let mut c = c.harder(shift);
        c.modifier = c.modifier.saturating_add(modifier);
        c
    });
    Verdict::accept(cost, check)
}

/// The result of executing a request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub done: bool,
    /// Action serial number, 0 = not assigned.
    pub n: u64,
    pub verdict: Verdict,
    /// Physics roll result as-is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<SimpleMap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degree: Option<Degree>,
    /// Actual cost.
    pub cost: Cost,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    #[serde(default, skip_serializing_if = "SimpleValue::is_null")]
    pub event: SimpleValue,
    /// Ledger row number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<EventSeq>,
}

impl Outcome {
    /// An outcome of a refused request: not done, no cost, no effects.
    pub fn refused(n: u64, verdict: Verdict) -> Outcome {
        Outcome { done: false, n, verdict, check: None, degree: None, cost: Cost::default(), effects: Vec::new(), event: SimpleValue::NULL, seq: None }
    }
    pub fn code(&self) -> Option<&CodeKey> {
        self.verdict.code.as_ref()
    }
    pub fn reason(&self) -> Option<&CodeKey> {
        self.verdict.reason.as_ref()
    }
}

impl Record for Outcome {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(self.done && !self.verdict.ok, "outcome.done", "done needs an ok verdict");
        e.nested(&self.verdict);
        e.nested(&self.cost);
        e.rule(!self.event.is_simple(), "outcome.event", "simple data only");
        if let Some(c) = &self.check {
            e.rule(c.values().any(|v| !v.is_simple()), "outcome.check", "simple data only");
        }
        for fx in &self.effects {
            e.0.extend(fx.errors());
        }
        e.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::{parse, to_json};
    use we_core::id::PersonId;

    fn me() -> ActorId {
        ActorId::Person(PersonId(1))
    }
    fn k(s: &str) -> CodeKey {
        CodeKey::new(s).unwrap()
    }

    #[test]
    fn a_fact_word_fits_a_fact_key_and_shows_its_id() {
        use we_core::id::{CreatureId, ItemId, PlaceId};
        let ids = [
            TargetRef::Actor(me()),
            TargetRef::Actor(ActorId::Creature(CreatureId(0xa1))),
            TargetRef::Item(ItemId(7)),
            TargetRef::Place(PlaceId(8)),
            TargetRef::Door(DoorId(9)),
            TargetRef::Zone(ZoneId(10)),
            TargetRef::Exit(ExitId(11)),
            TargetRef::Part(me(), BodyPart::LeftArm),
        ];
        for t in &ids {
            let w = t.fact_word();
            assert!(FactId::new(format!("saw.steal.{w}")).is_ok(), "{w}");
            assert!(crate::control::has_id_text(&w), "{w}");
        }
        assert_eq!(ids[7].fact_word(), format!("{}.leftarm", me()));
        let good = TargetRef::Good(GoodId::new("grain.rye").unwrap()).fact_word();
        assert_eq!(good, "g.grain.rye");
        assert!(FactId::new(format!("acts.known.{good}")).is_ok());
    }

    #[test]
    fn difficulty_shift() {
        let c = CheckSpec::new(SkillId::CLIMBING);
        assert_eq!(c.harder(1).difficulty, Difficulty::Hard);
        assert_eq!(c.harder(-2).difficulty, Difficulty::Routine);
        assert_eq!(c.harder(-9).difficulty, Difficulty::Routine);
        assert_eq!(c.harder(9).difficulty, Difficulty::Extreme);
    }

    #[test]
    fn cost_plain_form() {
        assert_eq!(Cost::minutes(3), Cost { minutes: 3, effort_kcal: 0, things: vec![], money: Money(0), seconds: 0.0 });
        let c = Cost { minutes: 3, effort_kcal: 1, things: vec![GoodId::new("a").unwrap()], ..Cost::default() };
        assert_eq!(to_json(&c).unwrap(), r#"{"effort_kcal":1,"minutes":3,"things":["a"]}"#);
        let neg = Cost { money: Money(-1), ..Cost::default() };
        assert!(neg.check().is_err());
        assert!(parse::<Cost>(r#"{"minutes":1.5,"effort_kcal":0}"#).is_err(), "float minutes");
        assert!(parse::<Cost>(r#"{"minutes":-1,"effort_kcal":0}"#).is_err(), "negative minutes");
        assert!(parse::<Cost>(r#"{"minutes":true,"effort_kcal":0}"#).is_err(), "bool minutes");
        assert_eq!(parse::<Cost>(r#"{"minutes":3,"effort_kcal":0}"#).unwrap().money, Money(0));
    }

    #[test]
    fn outcome_money_forms() {
        let v = Verdict::accept(Some(Cost { money: Money(5), ..Cost::default() }), None);
        let o = Outcome { done: true, n: 1, verdict: v, check: None, degree: Some(Degree::Success), cost: Cost::default(), effects: vec![], event: SimpleValue::NULL, seq: None };
        let plain: serde_json::Value = serde_json::from_str(&to_json(&o).unwrap()).unwrap();
        assert!(plain["cost"].get("money").is_none());
        assert_eq!(plain["verdict"]["cost"]["money"], 5);
    }

    #[test]
    fn ruling_rules() {
        assert!(Ruling::refuse(k("x")).refused());
        assert!(!Ruling::adjust(1, 0).refused());
        let bad = Ruling { code: Some(k("x")), shift: 1, ..Ruling::default() };
        assert!(bad.check().is_err());
    }

    #[test]
    fn verdict_rules() {
        assert!(Verdict { ok: false, code: None, law: None, reason: None, cost: None, check: None }.check().is_err());
        assert!(Verdict { ok: true, code: Some(k("x")), law: None, reason: None, cost: None, check: None }.check().is_err());
        let mut v = Verdict::refuse(k("x"), None, None);
        v.check = Some(CheckSpec::new(SkillId::MELEE));
        assert!(v.check().is_err());
        assert!(parse::<Verdict>(r#"{"ok":1}"#).is_err());
    }

    #[test]
    fn outcome_rules() {
        let o = Outcome::refused(4, Verdict::refuse(k(KEY_REPEAT), None, None));
        assert_eq!(o.code().unwrap().as_str(), "key.repeat");
        assert_eq!(o.reason(), None);
        assert_eq!(o.cost, Cost::default());
        assert!(o.check.is_none() && o.seq.is_none());
        assert!(o.check().is_ok());
        let mut bad = o.clone();
        bad.done = true;
        assert!(bad.check().is_err());
        assert!(parse::<Outcome>(r#"{"done":false,"n":-1,"verdict":{"ok":true},"cost":{"minutes":0,"effort_kcal":0}}"#).is_err());
        assert!(parse::<Outcome>(r#"{"done":false,"n":1,"verdict":{"ok":true},"cost":{"minutes":0,"effort_kcal":0},"degree":0}"#).is_err());
        for d in Degree::ALL {
            let mut x = Outcome::refused(1, Verdict::accept(None, None));
            x.degree = Some(d);
            let back: Outcome = parse(&to_json(&x).unwrap()).unwrap();
            assert_eq!(back, x);
        }
    }

    #[test]
    fn request_round_trip_and_unknown_fields() {
        let mut r = ActionRequest::new(me(), VerbKey::new("climb").unwrap());
        r.args = SimpleValue::new(serde_json::json!({"h": 2})).unwrap();
        r.forced = true;
        let j = to_json(&r).unwrap();
        assert_eq!(parse::<ActionRequest>(&j).unwrap(), r);
        let mut v: serde_json::Value = serde_json::from_str(&j).unwrap();
        v["place"] = serde_json::json!(1);
        assert!(crate::validate::from_value::<ActionRequest>(v).is_err());
        assert!(parse::<ActionRequest>(r#"{"actor":{"person":1},"verb":""}"#).is_err());
        assert!(parse::<ActionRequest>(r#"{"actor":1,"verb":"x"}"#).is_err());
    }

    #[test]
    fn folding() {
        let check = Some(CheckSpec::new(SkillId::CLIMBING));
        let rs = vec![
            (k("wet"), LawKind::Physics, Ruling::adjust(1, -5)),
            (k("tired"), LawKind::Body, Ruling::adjust(1, 0)),
        ];
        let v = fold_rulings(check.clone(), None, &rs, false);
        assert!(v.ok);
        let c = v.check.unwrap();
        assert_eq!(c.difficulty, Difficulty::VeryHard);
        assert_eq!(c.modifier, -5);
        let rs2 = vec![(k("fear"), LawKind::Will, Ruling::refuse(k("will.afraid"))), (k("x"), LawKind::Physics, Ruling::adjust(1, 0))];
        let v2 = fold_rulings(check.clone(), None, &rs2, false);
        assert!(!v2.ok && v2.check.is_none());
        assert_eq!(v2.law.unwrap().as_str(), "fear");
        let v3 = fold_rulings(check.clone(), None, &rs2, true);
        assert!(v3.ok, "forced skips will laws");
        let rs3 = vec![(k("theft"), LawKind::Society, Ruling::refuse(k("law.theft")))];
        assert!(fold_rulings(check, None, &rs3, false).ok, "society qualifies, never forbids");
    }
}
