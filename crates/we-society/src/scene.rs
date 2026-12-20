//! Scene society: side signs from people, scene groups and the stance between two persons
//! (s04b E.5; w1 3.23). Pure rules; the society system of we-links calls them per moment.

use crate::culture::{CulturePack, Rank};
use crate::sides::{self, SightStep, Stance};
use crate::status::{side_sign, speech_key};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::keys::{ActionKey, GroupId, PolityId, SideId, SignKey, UnitId};
use we_contracts::scales::{HearLevel, SideRelationKind, SightLevel};
use we_contracts::social::{GroupSpec, SideRelation, SideSign, SideSpec};
use we_core::id::ActorId;

/// Sorted unique status signs with a known kind (unknown skipped), plus the native speech.
pub fn person_signs(status_signs: &[SignKey], native_lang: Option<u32>, pack: &CulturePack) -> Vec<SideSign> {
    let keys: BTreeSet<&SignKey> = status_signs.iter().collect();
    let mut out: Vec<SideSign> = keys.into_iter().filter_map(|k| side_sign(k, pack)).collect();
    if let Some(l) = native_lang {
        out.extend(side_sign(&speech_key(l), pack));
    }
    out
}

fn default_task() -> ActionKey {
    ActionKey::new("none").unwrap_or_else(|_| unreachable!("static key"))
}

/// Per side: the signs held by at least 'share' of its people (1.0 = the Python intersection; the pack
/// default 0.6 fixes bug E-6), sorted by (kind, key); the task key from 'tasks'.
pub fn side_specs(members: &BTreeMap<SideId, Vec<Vec<SideSign>>>, tasks: &BTreeMap<SideId, ActionKey>, share: f64) -> BTreeMap<SideId, SideSpec> {
    let mut out = BTreeMap::new();
    for (side, people) in members {
        let mut count: BTreeMap<SignKey, (u32, SideSign)> = BTreeMap::new();
        for p in people {
            let uniq: BTreeMap<&SignKey, &SideSign> = p.iter().map(|s| (&s.key, s)).collect();
            for (k, s) in uniq {
                count.entry(k.clone()).or_insert((0, s.clone())).0 += 1;
            }
        }
        let need = ((share.clamp(0.0, 1.0) * people.len() as f64) - 1e-9).ceil().max(1.0) as u32;
        let mut signs: Vec<SideSign> = count.into_values().filter(|(n, _)| *n >= need).map(|(_, s)| s).collect();
        signs.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.key.cmp(&b.key)));
        out.insert(*side, SideSpec { id: *side, task: tasks.get(side).cloned().unwrap_or_else(default_task), signs });
    }
    out
}

/// Relations of the sides of a scene. \[NEW\] (bug E-7) starts from the polity relation of the sides'
/// states (war -> Enemy, alliance -> Ally); a scene fight overrides: every pair is Enemy.
pub fn relations_of(sides: &[SideId], fighting: bool, polity: &dyn Fn(SideId, SideId) -> Option<SideRelationKind>) -> Vec<SideRelation> {
    let uniq: BTreeSet<SideId> = sides.iter().copied().collect();
    let v: Vec<SideId> = uniq.into_iter().collect();
    let mut out = Vec::new();
    for (i, a) in v.iter().enumerate() {
        for b in &v[i + 1..] {
            let kind = if fighting { Some(SideRelationKind::Enemy) } else { polity(*a, *b).filter(|k| *k != SideRelationKind::Neutral) };
            if let Some(kind) = kind {
                out.push(SideRelation { a: *a, b: *b, kind });
            }
        }
    }
    out
}

/// Guess another person's side from what is seen and heard. Unknown without an observer side or specs.
pub fn guess(observer: Option<SideId>, other: &SideSpec, sight: SightLevel, heard: Option<HearLevel>, specs: &[SideSpec], rel: &[SideRelation]) -> Stance {
    let Some(obs) = observer else { return Stance::Unknown };
    if specs.is_empty() {
        return Stance::Unknown;
    }
    let seen = sides::visible_at_step(other, SightStep::from_sight(sight), heard.filter(|h| *h != HearLevel::None));
    sides::side_guess(obs, &seen, specs, rel)
}

/// Groups of a scene from roles (actor, side, group): members sorted unique; leader = highest status
/// score (ties by id); deputy_chain = the rest in that order.
pub fn build_groups(roles: &[(ActorId, SideId, GroupId)], scores: &BTreeMap<ActorId, f64>) -> BTreeMap<GroupId, GroupSpec> {
    let mut by: BTreeMap<GroupId, (SideId, BTreeSet<ActorId>)> = BTreeMap::new();
    for (a, s, g) in roles {
        by.entry(*g).or_insert((*s, BTreeSet::new())).1.insert(*a);
    }
    by.into_iter()
        .map(|(id, (side, set))| {
            let members: Vec<ActorId> = set.into_iter().collect();
            let mut order = members.clone();
            let sc = |a: &ActorId| scores.get(a).copied().unwrap_or(0.0);
            order.sort_by(|a, b| sc(b).total_cmp(&sc(a)).then(a.cmp(b)));
            let leader = order.first().copied();
            (id, GroupSpec { id, side, members, leader, deputy_chain: order.into_iter().skip(1).collect(), units: Vec::new(), since_days: 0, fights: 0 })
        })
        .collect()
}

// ---------------------------------------------------------------- stance between persons (w1 3.23)

/// Where a person belongs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Allegiance {
    pub country: Option<PolityId>,
    pub unit: Option<UnitId>,
    pub rank: Option<Rank>,
    pub leader: Option<ActorId>,
    /// The enemy the person was drafted against.
    pub enemy: Option<PolityId>,
}

/// Wars and alliances of one country.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CountryRelations {
    pub wars: BTreeSet<PolityId>,
    pub allies: BTreeSet<PolityId>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonStance {
    /// Same unit and b leads a.
    OwnLeader,
    OwnUnit,
    OwnCountry,
    OwnAlly,
    Enemy,
    Stranger,
    Unknown,
}

impl PersonStance {
    pub fn stance(self) -> Stance {
        match self {
            PersonStance::OwnLeader | PersonStance::OwnUnit | PersonStance::OwnCountry | PersonStance::OwnAlly => Stance::Own,
            PersonStance::Enemy => Stance::Enemy,
            PersonStance::Stranger => Stance::Neutral,
            PersonStance::Unknown => Stance::Unknown,
        }
    }
}

/// stance(a, b), evaluated in the order of w1 3.23.
pub fn stance(a: &Allegiance, b_id: ActorId, b: &Allegiance, rel: &BTreeMap<PolityId, CountryRelations>) -> PersonStance {
    if a.unit.is_some() && a.unit == b.unit {
        return if a.leader == Some(b_id) { PersonStance::OwnLeader } else { PersonStance::OwnUnit };
    }
    let (Some(ca), Some(cb)) = (a.country, b.country) else { return PersonStance::Unknown };
    let lists = |x: PolityId, y: PolityId, f: fn(&CountryRelations) -> &BTreeSet<PolityId>| rel.get(&x).is_some_and(|r| f(r).contains(&y));
    if ca != cb && (lists(ca, cb, |r| &r.wars) || lists(cb, ca, |r| &r.wars) || a.enemy == Some(cb)) {
        return PersonStance::Enemy;
    }
    if ca == cb {
        return PersonStance::OwnCountry;
    }
    if lists(ca, cb, |r| &r.allies) || lists(cb, ca, |r| &r.allies) {
        return PersonStance::OwnAlly;
    }
    PersonStance::Stranger
}

/// Default side of a cast member.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SideKey {
    Unit(UnitId),
    Country(PolityId),
}

/// sides_for: "unit" else "country" per member; empty unless at least two distinct sides exist
/// (otherwise a fight would end immediately).
pub fn sides_for(cast: &BTreeMap<ActorId, Allegiance>) -> BTreeMap<ActorId, SideKey> {
    let out: BTreeMap<ActorId, SideKey> = cast.iter().filter_map(|(id, a)| a.unit.map(SideKey::Unit).or(a.country.map(SideKey::Country)).map(|k| (*id, k))).collect();
    let distinct: BTreeSet<SideKey> = out.values().copied().collect();
    if distinct.len() >= 2 { out } else { BTreeMap::new() }
}

/// side_task: "war:<enemy>" from the squad's enemy.
pub fn side_task(a: &Allegiance) -> Option<ActionKey> {
    a.enemy.and_then(|e| ActionKey::new(format!("war:{}", e.0)).ok())
}

/// The single distinct task, else none.
pub fn common_task(tasks: &[Option<ActionKey>]) -> Option<ActionKey> {
    let set: BTreeSet<&ActionKey> = tasks.iter().flatten().collect();
    if set.len() == 1 { set.into_iter().next().cloned() } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::culture::LandLaw;
    use crate::groups::tests::a;
    use crate::status::{status_of, StatusCtx, StatusInput};
    use we_contracts::scales::Sex;

    fn pack() -> &'static CulturePack {
        CulturePack::default_pack()
    }

    fn warrior(country: u32, lang: u32) -> Vec<SideSign> {
        let i = StatusInput { occupation: Some("warrior".into()), sex: Some(Sex::Male), ..Default::default() };
        let s = status_of(&i, &StatusCtx { land_law: LandLaw::Feudal, country: Some(PolityId(country)), ..Default::default() }, pack()).unwrap();
        person_signs(&s.signs, Some(lang), pack())
    }

    #[test]
    fn banners_tell_sides_apart_at_figure() {
        let members: BTreeMap<SideId, Vec<Vec<SideSign>>> = [(SideId(1), vec![warrior(1, 7), warrior(1, 7)]), (SideId(2), vec![warrior(2, 7)])].into_iter().collect();
        let none = BTreeMap::new();
        let specs = side_specs(&members, &none, 1.0);
        let tasks: BTreeMap<SideId, ActionKey> = [(SideId(1), ActionKey::new("hold").unwrap())].into_iter().collect();
        let with = side_specs(&members, &tasks, 1.0);
        assert_eq!(with[&SideId(1)].signs, specs[&SideId(1)].signs);
        assert_eq!(with[&SideId(1)].task.as_str(), "hold");
        let all: Vec<SideSpec> = specs.values().cloned().collect();
        let rel = relations_of(&[SideId(1), SideId(2)], true, &|_, _| None);
        assert_eq!(guess(Some(SideId(1)), &all[1], SightLevel::Figure, None, &all, &rel), Stance::Enemy);
        assert_eq!(guess(Some(SideId(1)), &all[1], SightLevel::Silhouette, None, &all, &rel), Stance::Unknown);
        assert_eq!(guess(None, &all[1], SightLevel::Figure, None, &all, &rel), Stance::Unknown);
        assert!(relations_of(&[SideId(1), SideId(2)], false, &|_, _| None).is_empty());
        assert_eq!(relations_of(&[SideId(1), SideId(2)], false, &|_, _| Some(SideRelationKind::Ally))[0].kind, SideRelationKind::Ally);
        // One man without the banner no longer hides it for the side (share 0.6).
        let mut ragged = members.clone();
        ragged.get_mut(&SideId(1)).unwrap().push(vec![]);
        assert!(side_specs(&ragged, &none, 1.0)[&SideId(1)].signs.is_empty());
        assert!(!side_specs(&ragged, &none, 0.6)[&SideId(1)].signs.is_empty());
    }

    #[test]
    fn groups_from_roles() {
        let roles = [(a(3), SideId(1), GroupId(1)), (a(1), SideId(1), GroupId(1)), (a(2), SideId(1), GroupId(1)), (a(3), SideId(1), GroupId(1))];
        let scores: BTreeMap<ActorId, f64> = [(a(2), 4.0), (a(3), 4.0), (a(1), 1.0)].into_iter().collect();
        let g = &build_groups(&roles, &scores)[&GroupId(1)];
        assert_eq!(g.members, vec![a(1), a(2), a(3)]);
        assert_eq!((g.leader, g.deputy_chain.clone()), (Some(a(2)), vec![a(3), a(1)]));
        assert!(we_contracts::validate::Record::check(g).is_ok());
    }

    #[test]
    fn stances() {
        let al = |c: Option<u32>, u: Option<u64>| Allegiance { country: c.map(PolityId), unit: u.map(UnitId), ..Default::default() };
        let mut rel: BTreeMap<PolityId, CountryRelations> = BTreeMap::new();
        rel.entry(PolityId(1)).or_default().wars.insert(PolityId(2));
        rel.entry(PolityId(3)).or_default().allies.insert(PolityId(1));
        let lead = Allegiance { leader: Some(a(9)), ..al(Some(1), Some(5)) };
        assert_eq!(stance(&lead, a(9), &al(Some(1), Some(5)), &rel), PersonStance::OwnLeader);
        assert_eq!(stance(&lead, a(8), &al(Some(2), Some(5)), &rel), PersonStance::OwnUnit);
        assert_eq!(stance(&al(None, None), a(8), &al(Some(2), None), &rel), PersonStance::Unknown);
        assert_eq!(stance(&al(Some(2), None), a(8), &al(Some(1), None), &rel), PersonStance::Enemy);
        assert_eq!(stance(&al(Some(1), None), a(8), &al(Some(1), Some(2)), &rel), PersonStance::OwnCountry);
        assert_eq!(stance(&al(Some(1), None), a(8), &al(Some(3), None), &rel), PersonStance::OwnAlly);
        assert_eq!(stance(&al(Some(1), None), a(8), &al(Some(4), None), &rel), PersonStance::Stranger);
        let drafted = Allegiance { enemy: Some(PolityId(4)), ..al(Some(1), None) };
        assert_eq!(stance(&drafted, a(8), &al(Some(4), None), &rel), PersonStance::Enemy);
        assert_eq!(side_task(&drafted).unwrap().as_str(), "war:4");
        let cast: BTreeMap<ActorId, Allegiance> = [(a(1), al(Some(1), None)), (a(2), al(Some(1), None))].into_iter().collect();
        assert!(sides_for(&cast).is_empty());
        let cast: BTreeMap<ActorId, Allegiance> = [(a(1), al(Some(1), Some(3))), (a(2), al(Some(1), None))].into_iter().collect();
        assert_eq!(sides_for(&cast).len(), 2);
        assert_eq!(common_task(&[side_task(&drafted), None, side_task(&drafted)]), side_task(&drafted));
        assert_eq!(common_task(&[None]), None);
    }
}
