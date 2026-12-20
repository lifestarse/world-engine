//! Households (s07 3.13; Py person/household.py).
//!
//! Members share a residence. Default norms [OWNER, historical analogue: the undivided Russian peasant
//! household]; norms should come from culture (society) [NEW], so they are a plain input here.
//! Kept semantics (s07 7.15): dependents include a head without income; EldestMan falls back to the eldest
//! when no adult man exists.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::scales::Sex;
use we_core::id::{PersonId, PlaceId};
use we_core::units::Money;

/// How the head is chosen.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeadRule {
    EldestMan,
    Eldest,
    TopEarner,
}

/// Common or separate purse.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Budget {
    Common,
    Separate,
}

/// Duty group.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DutyGroup {
    M,
    F,
    Child,
    Old,
}

/// Household norms of a culture.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HouseholdNorms {
    pub head: HeadRule,
    pub budget: Budget,
    pub adult_age: u8,
    pub old_age: u8,
    pub duties: BTreeMap<DutyGroup, Vec<String>>,
}

impl Default for HouseholdNorms {
    fn default() -> Self {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let mut duties = BTreeMap::new();
        duties.insert(DutyGroup::M, s(&["field", "firewood", "repairs", "carting"]));
        duties.insert(DutyGroup::F, s(&["hearth", "water", "livestock", "children", "spinning"]));
        duties.insert(DutyGroup::Child, s(&["watch_younger", "small_chores"]));
        duties.insert(DutyGroup::Old, s(&["advice", "watch_children"]));
        HouseholdNorms { head: HeadRule::EldestMan, budget: Budget::Common, adult_age: 15, old_age: 60, duties }
    }
}

/// What the household rule needs to know about a person.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HouseMember {
    pub id: PersonId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub residence: Option<PlaceId>,
    pub age: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sex: Option<Sex>,
    pub income: Money,
}

/// A household.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Household {
    pub members: Vec<PersonId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<PersonId>,
    pub budget: Budget,
    pub duties: BTreeMap<PersonId, Vec<String>>,
    pub dependents: Vec<PersonId>,
}

/// Duty group of a member.
pub fn duty_group(m: &HouseMember, norms: &HouseholdNorms) -> DutyGroup {
    if m.age < f64::from(norms.adult_age) {
        DutyGroup::Child
    } else if m.age >= f64::from(norms.old_age) {
        DutyGroup::Old
    } else if m.sex == Some(Sex::Female) {
        DutyGroup::F
    } else {
        DutyGroup::M
    }
}

/// The household of `pid`: everyone with the same residence (no residence: just pid), sorted.
pub fn household_of(pid: PersonId, people: &[HouseMember], norms: &HouseholdNorms) -> Household {
    let me = people.iter().find(|p| p.id == pid);
    let res = me.and_then(|p| p.residence);
    let mut mem: Vec<&HouseMember> = match res {
        Some(r) => people.iter().filter(|p| p.residence == Some(r)).collect(),
        None => me.into_iter().collect(),
    };
    mem.sort_by_key(|p| p.id);
    mem.dedup_by_key(|p| p.id);
    let members: Vec<PersonId> = if mem.is_empty() { vec![pid] } else { mem.iter().map(|p| p.id).collect() };
    // Eldest first, ties to the smaller id.
    let eldest = |it: &mut dyn Iterator<Item = &&HouseMember>| it.min_by(|a, b| b.age.total_cmp(&a.age).then(a.id.cmp(&b.id))).map(|p| p.id);
    let head = match norms.head {
        HeadRule::EldestMan => eldest(&mut mem.iter().filter(|p| p.sex == Some(Sex::Male) && p.age >= f64::from(norms.adult_age))).or_else(|| eldest(&mut mem.iter())),
        HeadRule::Eldest => eldest(&mut mem.iter()),
        HeadRule::TopEarner => mem.iter().min_by(|a, b| b.income.cmp(&a.income).then(a.id.cmp(&b.id))).map(|p| p.id),
    }
    .or(if mem.is_empty() { Some(pid) } else { None });
    let dependents = mem.iter().filter(|p| p.age < f64::from(norms.adult_age) || p.income.0 <= 0).map(|p| p.id).collect();
    let duties = mem.iter().map(|p| (p.id, norms.duties.get(&duty_group(p, norms)).cloned().unwrap_or_default())).collect();
    Household { members, head, budget: norms.budget, duties, dependents }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: u64, age: f64, sex: Sex, inc: i64) -> HouseMember {
        HouseMember { id: PersonId(id), residence: Some(PlaceId(7)), age, sex: Some(sex), income: Money(inc) }
    }

    #[test]
    fn spec_case() {
        let (f, g, k, mo) = (PersonId(1), PersonId(2), PersonId(3), PersonId(4));
        let people = vec![m(4, 38.0, Sex::Female, 300), m(1, 40.0, Sex::Male, 100), m(3, 8.0, Sex::Female, 0), m(2, 70.0, Sex::Female, 0), HouseMember { residence: Some(PlaceId(8)), ..m(9, 30.0, Sex::Male, 5) }];
        let n = HouseholdNorms::default();
        let h = household_of(k, &people, &n);
        assert_eq!(h.members, vec![f, g, k, mo]);
        assert_eq!(h.head, Some(f));
        assert_eq!(household_of(k, &people, &HouseholdNorms { head: HeadRule::TopEarner, ..n.clone() }).head, Some(mo));
        assert_eq!(household_of(k, &people, &HouseholdNorms { head: HeadRule::Eldest, ..n.clone() }).head, Some(g));
        assert_eq!(h.dependents, vec![g, k]);
        assert_eq!(h.duties[&k], n.duties[&DutyGroup::Child]);
        assert_eq!(h.duties[&g], n.duties[&DutyGroup::Old]);
        let alone = household_of(PersonId(50), &people, &n);
        assert_eq!(alone.members, vec![PersonId(50)]);
        let women: Vec<HouseMember> = people.iter().filter(|p| p.sex == Some(Sex::Female)).cloned().collect();
        assert_eq!(household_of(k, &women, &n).head, Some(g));
    }
}
