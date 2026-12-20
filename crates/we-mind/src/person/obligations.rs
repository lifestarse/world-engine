//! Debts, promises and contracts (s07 3.12; Py person/obligations.py).
//!
//! Ids are sequential per store. Broken obligations feed the tie rule not_repaid (creditor as victim)
//! and the law (claims with witnesses).

use crate::error::{bad, MindError, MindResult};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::{Effect, ObligationOp, Party};
use we_contracts::keys::{GoodId, ObligationId};
use we_core::id::PersonId;
use we_core::units::Money;

/// Kind of an obligation.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObligationKind {
    Debt,
    Promise,
    Contract,
}

/// State of an obligation.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObligationState {
    Open,
    Done,
    Broken,
    Forgiven,
}

/// What is owed.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owed {
    Cash,
    Good(GoodId),
    /// A deed tag ("help_harvest").
    Deed(String),
}

/// One obligation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Obligation {
    pub id: ObligationId,
    pub kind: ObligationKind,
    pub debtor: PersonId,
    pub creditor: PersonId,
    pub what: Owed,
    pub amount: u32,
    pub paid: u32,
    pub due: i64,
    pub made: i64,
    /// Excludes debtor and creditor.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub witnesses: BTreeSet<PersonId>,
    pub state: ObligationState,
    #[serde(default)]
    pub reported: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terms: Vec<String>,
}

impl Obligation {
    pub fn owed(&self) -> u32 {
        self.amount.saturating_sub(self.paid)
    }
}

/// An overdue, unreported obligation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObligationBroken {
    pub id: ObligationId,
    pub kind: ObligationKind,
    pub debtor: PersonId,
    pub creditor: PersonId,
    pub what: Owed,
    pub owed: u32,
    /// round3(owed / amount).
    pub share_unpaid: f64,
    pub overdue_min: i64,
    pub witnesses: Vec<PersonId>,
}

/// The obligation store.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ObligationStore {
    pub items: BTreeMap<ObligationId, Obligation>,
    pub next: u64,
}

/// Arguments of a new obligation.
#[derive(Clone, Debug, PartialEq)]
pub struct NewObligation {
    pub kind: ObligationKind,
    pub debtor: PersonId,
    pub creditor: PersonId,
    pub what: Owed,
    pub amount: u32,
    pub due: i64,
    pub made: i64,
    pub witnesses: Vec<PersonId>,
    pub terms: Vec<String>,
}

impl ObligationStore {
    /// add: errors when debtor == creditor, due < made, amount == 0. Witnesses lose the parties.
    pub fn add(&mut self, n: NewObligation) -> MindResult<ObligationId> {
        if n.debtor == n.creditor {
            return Err(MindError::SelfTransfer);
        }
        if n.due < n.made {
            return Err(bad("due", "before made"));
        }
        if n.amount == 0 {
            return Err(MindError::NonPositive);
        }
        let id = ObligationId(self.next);
        self.next += 1;
        let witnesses = n.witnesses.into_iter().filter(|w| *w != n.debtor && *w != n.creditor).collect();
        self.items.insert(id, Obligation { id, kind: n.kind, debtor: n.debtor, creditor: n.creditor, what: n.what, amount: n.amount, paid: 0, due: n.due, made: n.made, witnesses, state: ObligationState::Open, reported: false, terms: n.terms });
        Ok(id)
    }

    pub fn get(&self, id: ObligationId) -> Option<&Obligation> {
        self.items.get(&id)
    }

    fn open_mut(&mut self, id: ObligationId) -> MindResult<&mut Obligation> {
        let o = self.items.get_mut(&id).ok_or_else(|| MindError::NoObligation(id.to_string()))?;
        if o.state != ObligationState::Open {
            return Err(MindError::NotOpen);
        }
        Ok(o)
    }

    /// pay(id, amount): open only; 0 < amount <= remaining. Done when fully paid. Effects move cash or the
    /// good from debtor to creditor (a deed has no transfer).
    pub fn pay(&mut self, id: ObligationId, amount: u32) -> MindResult<Vec<Effect>> {
        let o = self.open_mut(id)?;
        if amount == 0 {
            return Err(MindError::NonPositive);
        }
        if amount > o.owed() {
            return Err(MindError::Overpay);
        }
        o.paid += amount;
        if o.owed() == 0 {
            o.state = ObligationState::Done;
        }
        let (from, to) = (Party::Person(o.debtor), Party::Person(o.creditor));
        Ok(match &o.what {
            Owed::Cash => vec![Effect::Money { from, to, amount: Money(i64::from(amount)) }],
            Owed::Good(g) => vec![Effect::Thing { from, to, good: g.clone(), count: amount as i32 }],
            Owed::Deed(_) => vec![],
        })
    }

    pub fn fulfil(&mut self, id: ObligationId) -> MindResult<()> {
        self.open_mut(id)?.state = ObligationState::Done;
        Ok(())
    }

    pub fn forgive(&mut self, id: ObligationId) -> MindResult<()> {
        self.open_mut(id)?.state = ObligationState::Forgiven;
        Ok(())
    }

    /// Open obligations where p is debtor or creditor.
    pub fn open_of(&self, p: PersonId) -> Vec<&Obligation> {
        self.items.values().filter(|o| o.state == ObligationState::Open && (o.debtor == p || o.creditor == p)).collect()
    }

    /// Open, overdue (now > due strictly), unreported obligations.
    pub fn due_events(&self, now: i64) -> Vec<ObligationBroken> {
        self.items
            .values()
            .filter(|o| o.state == ObligationState::Open && now > o.due && !o.reported)
            .map(|o| ObligationBroken {
                id: o.id,
                kind: o.kind,
                debtor: o.debtor,
                creditor: o.creditor,
                what: o.what.clone(),
                owed: o.owed(),
                share_unpaid: we_core::math::round_to(f64::from(o.owed()) / f64::from(o.amount.max(1)), 3),
                overdue_min: now - o.due,
                witnesses: o.witnesses.iter().copied().collect(),
            })
            .collect()
    }

    pub fn mark_reported(&mut self, id: ObligationId) {
        if let Some(o) = self.items.get_mut(&id) {
            o.reported = true;
        }
    }

    /// Break every overdue open obligation (state Broken, reported). Returns their events.
    pub fn break_overdue(&mut self, now: i64) -> Vec<ObligationBroken> {
        let ev = self.due_events(now);
        for e in &ev {
            if let Some(o) = self.items.get_mut(&e.id) {
                o.state = ObligationState::Broken;
                o.reported = true;
            }
        }
        ev
    }

    /// Apply a contracts obligation effect (persons only; other parties are a society matter).
    pub fn apply_op(&mut self, op: &ObligationOp, now: i64) -> MindResult<()> {
        match op {
            ObligationOp::Create { id, debtor: Party::Person(d), creditor: Party::Person(c), amount, due } => {
                if d == c {
                    return Err(MindError::SelfTransfer);
                }
                let amt = u32::try_from(amount.0).map_err(|_| MindError::NonPositive)?;
                if amt == 0 {
                    return Err(MindError::NonPositive);
                }
                let due_m = due.map_or(i64::MAX, |i| i.minute().0);
                self.items.insert(*id, Obligation { id: *id, kind: ObligationKind::Debt, debtor: *d, creditor: *c, what: Owed::Cash, amount: amt, paid: 0, due: due_m.max(now), made: now, witnesses: BTreeSet::new(), state: ObligationState::Open, reported: false, terms: vec![] });
                self.next = self.next.max(id.0 + 1);
                Ok(())
            }
            ObligationOp::Create { .. } => Err(bad("obligation", "non-person parties")),
            ObligationOp::Close { id } => self.fulfil(*id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: PersonId = PersonId(1);
    const B: PersonId = PersonId(2);
    const C: PersonId = PersonId(3);

    #[test]
    fn spec_case() {
        let mut s = ObligationStore::default();
        let id = s.add(NewObligation { kind: ObligationKind::Debt, debtor: A, creditor: B, what: Owed::Cash, amount: 100, due: 1000, made: 0, witnesses: vec![C, A], terms: vec![] }).unwrap();
        let fx = s.pay(id, 25).unwrap();
        assert_eq!(fx, vec![Effect::Money { from: Party::Person(A), to: Party::Person(B), amount: Money(25) }]);
        assert!(s.due_events(1000).is_empty());
        let ev = s.due_events(1060);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].owed, 75);
        assert_eq!(ev[0].share_unpaid, 0.75);
        assert_eq!(ev[0].overdue_min, 60);
        assert_eq!(ev[0].witnesses, vec![C]);
        s.mark_reported(id);
        assert!(s.due_events(1060).is_empty());
        assert!(s.pay(id, 76).is_err());
        s.pay(id, 75).unwrap();
        assert_eq!(s.get(id).unwrap().state, ObligationState::Done);
        assert!(s.pay(id, 1).is_err());
    }

    #[test]
    fn errors_and_states() {
        let mut s = ObligationStore::default();
        let base = NewObligation { kind: ObligationKind::Promise, debtor: A, creditor: B, what: Owed::Deed("help".into()), amount: 1, due: 10, made: 5, witnesses: vec![], terms: vec![] };
        assert!(s.add(NewObligation { creditor: A, ..base.clone() }).is_err());
        assert!(s.add(NewObligation { due: 1, ..base.clone() }).is_err());
        assert!(s.add(NewObligation { amount: 0, ..base.clone() }).is_err());
        let a = s.add(base.clone()).unwrap();
        let b = s.add(base.clone()).unwrap();
        assert_eq!(b.0, a.0 + 1);
        s.forgive(a).unwrap();
        assert_eq!(s.open_of(A).len(), 1);
        let ev = s.break_overdue(11);
        assert_eq!(ev.len(), 1);
        assert_eq!(s.get(b).unwrap().state, ObligationState::Broken);
        let op = ObligationOp::Create { id: ObligationId(50), debtor: Party::Person(A), creditor: Party::Person(C), amount: Money(10), due: None };
        s.apply_op(&op, 0).unwrap();
        assert_eq!(s.next, 51);
        s.apply_op(&ObligationOp::Close { id: ObligationId(50) }, 0).unwrap();
        assert_eq!(s.get(ObligationId(50)).unwrap().state, ObligationState::Done);
    }
}
