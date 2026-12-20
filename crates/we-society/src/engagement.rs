//! Engagement tally and war delta (s04b E.3).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::keys::{PolityId, SideId};
use we_contracts::social::GroupSpec;
use we_core::id::ActorId;

/// What happened to the people of a fight.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngagementOutcome {
    pub dead: Vec<ActorId>,
    pub wounded: Vec<ActorId>,
    pub fled: Vec<ActorId>,
    pub captured: Vec<ActorId>,
    pub held_field: Option<SideId>,
    pub minutes: Option<u32>,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SideTally {
    pub start: u32,
    pub dead: u32,
    pub wounded: u32,
    pub fled: u32,
    pub captured: u32,
    pub left: u32,
    /// (dead + fled + captured) / start, 6 decimals.
    pub out_share: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tally {
    pub sides: BTreeMap<SideId, SideTally>,
    pub winner: Option<SideId>,
    pub held_field: Option<SideId>,
}

/// Change of a polity war from one engagement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WarDelta {
    pub war: (PolityId, PolityId),
    /// In favour of war.0, same units as the polity war score.
    pub score: f64,
    /// Minus the losses (dead + captured) per state; wounded stay in the army.
    pub army: BTreeMap<PolityId, i64>,
}

/// tally with one outcome per person \[NEW\] (bug E-4): dead > captured > fled; membership deduplicated
/// (first group wins); the winner is the strict minimum of out_share over all sides.
pub fn tally(o: &EngagementOutcome, groups: &[GroupSpec]) -> Tally {
    let mut side_of: BTreeMap<ActorId, SideId> = BTreeMap::new();
    let mut sides: BTreeMap<SideId, SideTally> = BTreeMap::new();
    for g in groups {
        let t = sides.entry(g.side).or_default();
        for m in &g.members {
            if !side_of.contains_key(m) {
                side_of.insert(*m, g.side);
                t.start += 1;
            }
        }
    }
    let dead: BTreeSet<ActorId> = o.dead.iter().copied().collect();
    let captured: BTreeSet<ActorId> = o.captured.iter().copied().filter(|a| !dead.contains(a)).collect();
    let fled: BTreeSet<ActorId> = o.fled.iter().copied().filter(|a| !dead.contains(a) && !captured.contains(a)).collect();
    let wounded: BTreeSet<ActorId> = o.wounded.iter().copied().filter(|a| !dead.contains(a)).collect();
    let mut count = |set: &BTreeSet<ActorId>, f: fn(&mut SideTally) -> &mut u32| {
        for a in set {
            if let Some(t) = side_of.get(a).and_then(|s| sides.get_mut(s)) {
                *f(t) += 1;
            }
        }
    };
    count(&dead, |t| &mut t.dead);
    count(&captured, |t| &mut t.captured);
    count(&fled, |t| &mut t.fled);
    count(&wounded, |t| &mut t.wounded);
    for t in sides.values_mut() {
        let out = t.dead + t.fled + t.captured;
        t.left = t.start.saturating_sub(out);
        t.out_share = if t.start == 0 { 0.0 } else { we_core::math::round_to(f64::from(out) / f64::from(t.start), 6) };
    }
    let held_field = o.held_field.filter(|s| sides.contains_key(s));
    let winner = held_field.or_else(|| {
        if sides.len() < 2 {
            return None;
        }
        let mut order: Vec<(f64, SideId)> = sides.iter().map(|(s, t)| (t.out_share, *s)).collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        (order[0].0 < order[1].0).then_some(order[0].1)
    });
    Tally { sides, winner, held_field }
}

/// war_delta: share = out / start per state; weight = min(1, engaged / (army_a + army_b));
/// score = round((share_b - share_a) * weight, 6); army\[state\] = -(dead + captured).
pub fn war_delta(t: &Tally, side_state: &BTreeMap<SideId, PolityId>, war: (PolityId, PolityId), armies: &BTreeMap<PolityId, u64>) -> WarDelta {
    let mut agg: BTreeMap<PolityId, (u32, u32, u32)> = BTreeMap::new();
    for (side, st) in &t.sides {
        if let Some(state) = side_state.get(side) {
            let e = agg.entry(*state).or_default();
            e.0 += st.start;
            e.1 += st.dead + st.fled + st.captured;
            e.2 += st.dead + st.captured;
        }
    }
    let zero = WarDelta { war, score: 0.0, army: BTreeMap::new() };
    let (Some(a), Some(b)) = (agg.get(&war.0), agg.get(&war.1)) else { return zero };
    if a.0 == 0 || b.0 == 0 {
        return zero;
    }
    let share = |x: &(u32, u32, u32)| f64::from(x.1) / f64::from(x.0);
    let engaged = f64::from(a.0 + b.0);
    let total = armies.get(&war.0).copied().unwrap_or(0) + armies.get(&war.1).copied().unwrap_or(0);
    let weight = if total == 0 { 1.0 } else { (engaged / total as f64).min(1.0) };
    let score = we_core::math::round_to((share(b) - share(a)) * weight, 6);
    WarDelta { war, score, army: [(war.0, -i64::from(a.2)), (war.1, -i64::from(b.2))].into_iter().collect() }
}

/// Side -> country = majority country of the side's cast (tie: smaller id) (w1 3.22.3).
pub fn side_country(countries: &[PolityId]) -> Option<PolityId> {
    let mut n: BTreeMap<PolityId, u32> = BTreeMap::new();
    for c in countries {
        *n.entry(*c).or_default() += 1;
    }
    n.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))).map(|x| x.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::groups::tests::a;
    use we_contracts::keys::GroupId;

    fn group(id: u64, side: u64, members: std::ops::Range<u64>) -> GroupSpec {
        GroupSpec { id: GroupId(id), side: SideId(side), members: members.map(a).collect(), leader: None, deputy_chain: vec![], units: vec![], since_days: 0, fights: 0 }
    }

    #[test]
    fn tally_and_delta() {
        let groups = [group(1, 1, 0..10), group(2, 2, 10..20)];
        let o = EngagementOutcome { dead: vec![a(10), a(11), a(10)], wounded: vec![a(1), a(10)], fled: vec![a(12), a(11)], captured: vec![a(13)], ..Default::default() };
        let t = tally(&o, &groups);
        let (w, e) = (t.sides[&SideId(1)], t.sides[&SideId(2)]);
        assert_eq!((w.start, w.left, w.wounded, w.out_share), (10, 10, 1, 0.0));
        assert_eq!((e.dead, e.fled, e.captured, e.wounded, e.left, e.out_share), (2, 1, 1, 0, 6, 0.4));
        assert_eq!(t.winner, Some(SideId(1)));
        let states: BTreeMap<SideId, PolityId> = [(SideId(1), PolityId(5)), (SideId(2), PolityId(6))].into_iter().collect();
        let armies: BTreeMap<PolityId, u64> = [(PolityId(5), 50), (PolityId(6), 50)].into_iter().collect();
        let d = war_delta(&t, &states, (PolityId(5), PolityId(6)), &armies);
        assert_eq!(d.score, 0.08);
        assert_eq!(d.army[&PolityId(6)], -3);
        assert_eq!(war_delta(&t, &states, (PolityId(5), PolityId(9)), &armies).score, 0.0);
        // Ties give no winner; the holder of the field wins regardless.
        assert_eq!(tally(&EngagementOutcome::default(), &groups).winner, None);
        assert_eq!(tally(&EngagementOutcome { held_field: Some(SideId(2)), ..o }, &groups).winner, Some(SideId(2)));
        assert_eq!(side_country(&[PolityId(2), PolityId(1), PolityId(2), PolityId(1)]), Some(PolityId(1)));
    }
}
