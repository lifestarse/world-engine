//! Orders and command (s04b E.2). An order is information; whether to obey is the recipient's decision.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::keys::{ActionKey, OrderId};
use we_contracts::scales::HearLevel;
use we_contracts::social::{GroupSpec, Order, OrderAddress};
use we_core::id::ActorId;
use we_core::time::Instant;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandRelation {
    Commander,
    Senior,
}

/// issue: the id is (by, minute, seq) hashed \[NEW\] (bug E-3: identical orders no longer collide).
pub fn issue(by: ActorId, to: OrderAddress, what: ActionKey, until: Option<Instant>, now: Instant, seq: u32) -> Order {
    let id: OrderId = we_core::id::derive_id(crate::stream(0, crate::DOM_ORDER), (by, now.total_ms(), seq));
    Order { id, by, to, what, until }
}

fn push(out: &mut Vec<ActorId>, by: ActorId, it: impl IntoIterator<Item = ActorId>) {
    for a in it {
        if a != by && !out.contains(&a) {
            out.push(a);
        }
    }
}

/// Person -> \[to\] unless to == by; Unit -> members of that unit (any group); Side -> members of groups of
/// that side; All -> members of every group containing 'by'. Order-preserving, issuer excluded.
pub fn recipients(o: &Order, groups: &[GroupSpec]) -> Vec<ActorId> {
    let mut out = Vec::new();
    match &o.to {
        OrderAddress::Person(p) => push(&mut out, o.by, [*p]),
        OrderAddress::Unit(u) => {
            for g in groups {
                for unit in g.units.iter().filter(|x| x.id == *u) {
                    push(&mut out, o.by, unit.members.iter().copied());
                }
            }
        }
        OrderAddress::Side(s) => {
            for g in groups.iter().filter(|g| g.side == *s) {
                push(&mut out, o.by, g.members.iter().copied());
            }
        }
        OrderAddress::All => {
            for g in groups.iter().filter(|g| g.members.contains(&o.by)) {
                push(&mut out, o.by, g.members.iter().copied());
            }
        }
    }
    out
}

/// Recipients who heard Words and understood, or who saw a pre-agreed signal. Voice (fragments) and
/// Noise are not commands.
pub fn reaches(recipients: &[ActorId], heard: &BTreeMap<ActorId, HearLevel>, understood: &dyn Fn(ActorId) -> bool, signal_seen: &BTreeSet<ActorId>) -> Vec<ActorId> {
    recipients.iter().copied().filter(|p| signal_seen.contains(p) || (heard.get(p) == Some(&HearLevel::Words) && understood(*p))).collect()
}

/// Commander if giver leads a group containing both; Senior if giver is earlier in \[leader\] + deputies,
/// or leads the receiver's unit.
pub fn relation_of(groups: &[GroupSpec], giver: ActorId, receiver: ActorId) -> Option<CommandRelation> {
    if giver == receiver {
        return None;
    }
    let mut senior = false;
    for g in groups.iter().filter(|g| g.members.contains(&giver) && g.members.contains(&receiver)) {
        if g.leader == Some(giver) {
            return Some(CommandRelation::Commander);
        }
        let line: Vec<ActorId> = g.leader.into_iter().chain(g.deputy_chain.iter().copied()).collect();
        let (gi, ri) = (line.iter().position(|x| *x == giver), line.iter().position(|x| *x == receiver));
        if let Some(gi) = gi {
            senior |= ri.is_none_or(|ri| gi < ri);
        }
        senior |= g.unit_of(receiver).is_some_and(|u| u.leader == Some(giver));
    }
    senior.then_some(CommandRelation::Senior)
}

/// \[NEW\] (8b-E1) order relay: an order reaches sub-units through their leaders. Returns each recipient
/// with the number of hops from the issuer (1 = hears the issuer directly: the chain of command and the
/// issuer's own unit; 2 = through the own unit leader). The caller applies a per-hop delay and hearing loss.
pub fn relay(o: &Order, groups: &[GroupSpec]) -> Vec<(ActorId, u8)> {
    let all = recipients(o, groups);
    all.iter()
        .map(|p| {
            let direct = groups.iter().filter(|g| g.members.contains(&o.by) && g.members.contains(p)).any(|g| {
                let in_line = g.leader == Some(*p) || g.deputy_chain.contains(p) || g.units.iter().any(|u| u.leader == Some(*p));
                let same_unit = g.unit_of(*p).is_some_and(|u| u.members.contains(&o.by));
                in_line || same_unit || g.unit_of(*p).is_none()
            });
            (*p, if direct { 1 } else { 2 })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::groups::tests::{a, g1};
    use we_contracts::keys::UnitId;

    fn order(to: OrderAddress, until: Option<Instant>) -> Order {
        issue(a(1), to, ActionKey::new("hold").unwrap(), until, Instant::at_minute(5), 0)
    }

    #[test]
    fn spec_cases() {
        let g = [g1()];
        assert_eq!(recipients(&order(OrderAddress::All, None), &g), vec![a(2), a(3), a(4)]);
        assert_eq!(recipients(&order(OrderAddress::Unit(UnitId(1)), None), &g), vec![a(3), a(4)]);
        assert_eq!(recipients(&order(OrderAddress::Person(a(1)), None), &g), vec![]);
        let heard: BTreeMap<ActorId, HearLevel> = [(a(2), HearLevel::Words), (a(3), HearLevel::Voice), (a(4), HearLevel::Words)].into_iter().collect();
        let und = |p: ActorId| p == a(2) || p == a(3);
        let rec = recipients(&order(OrderAddress::All, None), &g);
        assert_eq!(reaches(&rec, &heard, &und, &BTreeSet::new()), vec![a(2)]);
        assert_eq!(reaches(&rec, &heard, &und, &[a(4)].into_iter().collect()), vec![a(2), a(4)]);
        assert_eq!(relation_of(&g, a(1), a(4)), Some(CommandRelation::Commander));
        assert_eq!(relation_of(&g, a(2), a(4)), Some(CommandRelation::Senior));
        assert_eq!(relation_of(&g, a(3), a(4)), Some(CommandRelation::Senior));
        assert_eq!(relation_of(&g, a(4), a(1)), None);
        let o = order(OrderAddress::All, Some(Instant::at_minute(100)));
        assert!(o.active(Instant::at_minute(50)) && !o.active(Instant::at_minute(101)));
        assert_ne!(o.id, issue(a(1), OrderAddress::All, ActionKey::new("hold").unwrap(), None, Instant::at_minute(5), 1).id);
        assert_eq!(relay(&order(OrderAddress::All, None), &g), vec![(a(2), 1), (a(3), 1), (a(4), 2)]);
    }
}
