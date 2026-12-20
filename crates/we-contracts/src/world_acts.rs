//! World actions (s01 3.17): optional catalogue fields, normalised hook results, guest sources.
//! Book-era handler kinds (route, contact, compute, remote, gift, raw) are dropped.

use crate::actions::CodeKey;
use crate::effect::Effect;
use crate::error::ContractError;
use crate::keys::*;
use crate::scales::*;
use crate::simple::SimpleValue;
use crate::validate::Errs;
use serde::{Deserialize, Serialize};
use we_core::time::Span;
use we_core::units::Money;

/// No handler installed: done = false, world unchanged.
pub const NO_ENGINE: &str = "no_engine";

scale!(
    /// Target kind of a world verb.
    ActTargetKind { Person => "person", Place => "place", Item => "item", Door => "door" });

/// What a verb needs of the actor.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct VerbNeeds {
    pub hands: u8,
    pub posture: Option<CoarsePosture>,
    /// Must be within reach of the target.
    pub reach: bool,
    pub medium: Option<Medium>,
    /// A held or carried item spec.
    pub item: Option<SpecKey>,
    pub place_kind: Option<PlaceKind>,
}

/// Optional catalogue entry fields (absent = default). Every verb is open to any actor (no protagonist).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct VerbEntryExt {
    pub target_kind: Option<ActTargetKind>,
    pub needs: Option<VerbNeeds>,
    pub duration_key: Option<DurationKey>,
}

/// Raw hook result as handlers return it (before normalisation).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookResultRaw {
    pub ok: bool,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub seconds: Option<f64>,
    #[serde(default)]
    pub minutes: Option<u32>,
    #[serde(default)]
    pub event: SimpleValue,
    #[serde(default)]
    pub reason: Option<CodeKey>,
    #[serde(default)]
    pub money: Money,
    #[serde(default)]
    pub things: Vec<GoodId>,
}

/// A normalised hook result: time is one span (seconds win over minutes).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookResult {
    pub ok: bool,
    pub effects: Vec<Effect>,
    pub time: Option<Span>,
    pub event: SimpleValue,
    pub reason: Option<CodeKey>,
    /// Spent, >= 0.
    pub money: Money,
    /// Consumed.
    pub things: Vec<GoodId>,
}

impl HookResult {
    pub fn refused(reason: CodeKey) -> HookResult {
        HookResult { ok: false, effects: Vec::new(), time: None, event: SimpleValue::NULL, reason: Some(reason), money: Money::ZERO, things: Vec::new() }
    }
    /// The result when no handler is installed.
    pub fn no_engine() -> HookResult {
        match CodeKey::new(NO_ENGINE) {
            Ok(k) => HookResult::refused(k),
            Err(_) => HookResult { ok: false, effects: Vec::new(), time: None, event: SimpleValue::NULL, reason: None, money: Money::ZERO, things: Vec::new() },
        }
    }
}

/// check_hook_result: seconds finite >= 0 win over minutes; money >= 0; every effect valid.
pub fn check_hook_result(raw: HookResultRaw) -> Result<HookResult, ContractError> {
    let mut e = Errs::new();
    e.opt_nonneg("hook.seconds", raw.seconds);
    e.rule(raw.money.is_negative(), "hook.money", ">= 0");
    for fx in &raw.effects {
        e.nested(fx);
    }
    e.rule(!raw.event.is_simple(), "hook.event", "simple data only");
    if let Some(err) = e.finish().into_iter().next() {
        return Err(err);
    }
    let time = match (raw.seconds, raw.minutes) {
        (Some(s), _) => Some(Span::from_seconds_f64(s).map_err(|_| ContractError::rule("hook.seconds", "too long"))?),
        (None, Some(m)) => Some(Span::minutes(i64::from(m))),
        (None, None) => None,
    };
    Ok(HookResult { ok: raw.ok, effects: raw.effects, time, event: raw.event, reason: raw.reason, money: raw.money, things: raw.things })
}

scale!(
    /// How a person is materialised on demand.
    GuestSource { Resident => "resident", Contact => "contact", Courier => "courier", Muster => "muster" });
scale!(
    /// How a levy serves.
    LevyWay { Levy => "levy", Feudal => "feudal", Standing => "standing" });

/// A person drawn from a settlement's levy record ('muster:<seed>:<sid>:<i>').
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusterCard {
    pub seed: we_core::id::WorldSeed,
    pub settlement: SiteId,
    pub i: u32,
    /// Whole years.
    pub age: u32,
    pub sex: Sex,
    pub unit: UnitId,
    pub rank: TierKeyOrRank,
    pub gear: Vec<SpecKey>,
    pub way: LevyWay,
    pub occupation: ClassId,
    pub job: ClassId,
}

/// Rank of a muster card.
pub type TierKeyOrRank = crate::world::TierKey;

impl MusterCard {
    /// Stable key 'muster:<seed>:<sid>:<i>'.
    pub fn key(&self) -> String {
        format!("muster:{}:{}:{}:{}", self.seed.0, self.settlement.cell.0, self.settlement.nth, self.i)
    }
    /// econ.job.years = max(0, age - min_age(way)).
    pub fn job_years(&self, min_age: u32) -> u32 {
        self.age.saturating_sub(min_age)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::PersonId;

    #[test]
    fn hook_normalisation() {
        let raw = HookResultRaw { ok: true, effects: vec![], seconds: Some(4.5), minutes: Some(3), event: SimpleValue::NULL, reason: None, money: Money(2), things: vec![] };
        let r = check_hook_result(raw.clone()).unwrap();
        assert_eq!(r.time, Some(Span::ms(4500)), "seconds win");
        let r = check_hook_result(HookResultRaw { seconds: None, ..raw.clone() }).unwrap();
        assert_eq!(r.time, Some(Span::minutes(3)));
        assert!(check_hook_result(HookResultRaw { seconds: Some(-1.0), ..raw.clone() }).is_err());
        assert!(check_hook_result(HookResultRaw { money: Money(-1), ..raw.clone() }).is_err());
        let p = crate::effect::Party::Person(PersonId(1));
        assert!(check_hook_result(HookResultRaw { effects: vec![Effect::Money { from: p, to: p, amount: Money(1) }], ..raw.clone() }).is_err());
        assert!(serde_json::from_str::<HookResultRaw>(r#"{"ok":"yes"}"#).is_err());
        assert!(serde_json::from_str::<HookResultRaw>(r#"{"ok":true,"extra":1}"#).is_err());
        assert_eq!(HookResult::no_engine().reason.unwrap().as_str(), NO_ENGINE);
    }
}
