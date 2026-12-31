//! Debts, promises and contracts (s07 3.12; Py person/obligations.py).
//!
//! Ids are sequential per store. Broken obligations feed the tie rule not_repaid (creditor as victim)
//! and the law (claims with witnesses).

use crate::error::{bad, MindError, MindResult};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::{Effect, FoodAt, ObligationOp, Party};
use we_contracts::keys::{GoodId, ObligationId, SpecKey};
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
    /// \[NEW\] Food by weight; the amount of the obligation counts such helpings.
    Food {
        spec: SpecKey,
        grams: u32,
    },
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
    /// \[NEW\] Something is left to pay: an open or a broken obligation. Being late does not end a debt.
    pub fn payable(&self) -> bool {
        matches!(self.state, ObligationState::Open | ObligationState::Broken) && self.owed() > 0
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
        let witnesses = n
            .witnesses
            .into_iter()
            .filter(|w| *w != n.debtor && *w != n.creditor)
            .collect();
        self.items.insert(
            id,
            Obligation {
                id,
                kind: n.kind,
                debtor: n.debtor,
                creditor: n.creditor,
                what: n.what,
                amount: n.amount,
                paid: 0,
                due: n.due,
                made: n.made,
                witnesses,
                state: ObligationState::Open,
                reported: false,
                terms: n.terms,
            },
        );
        Ok(id)
    }

    pub fn get(&self, id: ObligationId) -> Option<&Obligation> {
        self.items.get(&id)
    }

    /// An open or a broken obligation.
    fn payable_mut(&mut self, id: ObligationId) -> MindResult<&mut Obligation> {
        let o = self
            .items
            .get_mut(&id)
            .ok_or_else(|| MindError::NoObligation(id.to_string()))?;
        if !matches!(o.state, ObligationState::Open | ObligationState::Broken) {
            return Err(MindError::NotOpen);
        }
        Ok(o)
    }

    /// The payable obligations that fit, the oldest first.
    fn payable_where(&self, of: impl Fn(&Obligation) -> bool) -> Vec<&Obligation> {
        let mut out: Vec<&Obligation> = self
            .items
            .values()
            .filter(|o| o.payable() && of(o))
            .collect();
        out.sort_by_key(|o| (o.made, o.id));
        out
    }

    /// \[NEW\] What a debtor still has to pay, the oldest first.
    pub fn debts_of(&self, debtor: PersonId) -> Vec<&Obligation> {
        self.payable_where(|o| o.debtor == debtor)
    }

    /// \[NEW\] What is still to be paid to a creditor, the oldest first.
    pub fn claims_of(&self, creditor: PersonId) -> Vec<&Obligation> {
        self.payable_where(|o| o.creditor == creditor)
    }

    /// \[NEW\] The claim goes to another person. Against himself it lapses.
    pub fn pass_claim(&mut self, id: ObligationId, to: PersonId) -> MindResult<()> {
        let o = self.payable_mut(id)?;
        if to == o.debtor {
            o.state = ObligationState::Forgiven;
        } else {
            o.creditor = to;
            o.witnesses.remove(&to);
        }
        Ok(())
    }

    /// pay(id, amount): open or broken; 0 < amount <= remaining. Done when fully paid. Effects move cash, the
    /// good or the food from debtor to creditor (a deed has no transfer).
    pub fn pay(&mut self, id: ObligationId, amount: u32) -> MindResult<Vec<Effect>> {
        let o = self.payable_mut(id)?;
        let (from, to, what) = (
            Party::Person(o.debtor),
            Party::Person(o.creditor),
            o.what.clone(),
        );
        self.settle(id, amount)?;
        Ok(match what {
            Owed::Cash => vec![Effect::Money {
                from,
                to,
                amount: Money(i64::from(amount)),
            }],
            Owed::Good(good) => vec![Effect::Thing {
                from,
                to,
                good,
                count: amount as i32,
            }],
            Owed::Food { spec, grams } => vec![Effect::Food {
                from: FoodAt::Of(from),
                to: FoodAt::Of(to),
                spec,
                grams: grams.saturating_mul(amount),
            }],
            Owed::Deed(_) => vec![],
        })
    }

    /// \[NEW\] More of the same is lent on an open obligation.
    pub fn grow(&mut self, id: ObligationId, more: u32) -> MindResult<()> {
        let o = self
            .items
            .get_mut(&id)
            .ok_or_else(|| MindError::NoObligation(id.to_string()))?;
        if o.state != ObligationState::Open {
            return Err(MindError::NotOpen);
        }
        o.amount = o.amount.saturating_add(more);
        Ok(())
    }

    /// \[NEW\] Books a payment whose transfer is made elsewhere. A broken debt paid in part stays broken.
    pub fn settle(&mut self, id: ObligationId, amount: u32) -> MindResult<()> {
        let o = self.payable_mut(id)?;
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
        Ok(())
    }

    pub fn fulfil(&mut self, id: ObligationId) -> MindResult<()> {
        let o = self.payable_mut(id)?;
        o.paid = o.amount;
        o.state = ObligationState::Done;
        Ok(())
    }

    pub fn forgive(&mut self, id: ObligationId) -> MindResult<()> {
        self.payable_mut(id)?.state = ObligationState::Forgiven;
        Ok(())
    }

    /// Open obligations where p is debtor or creditor.
    pub fn open_of(&self, p: PersonId) -> Vec<&Obligation> {
        self.items
            .values()
            .filter(|o| o.state == ObligationState::Open && (o.debtor == p || o.creditor == p))
            .collect()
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
                share_unpaid: we_core::math::round_to(
                    f64::from(o.owed()) / f64::from(o.amount.max(1)),
                    3,
                ),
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
            ObligationOp::Create {
                id,
                debtor: Party::Person(d),
                creditor: Party::Person(c),
                amount,
                due,
            } => {
                if d == c {
                    return Err(MindError::SelfTransfer);
                }
                let amt = u32::try_from(amount.0).map_err(|_| MindError::NonPositive)?;
                if amt == 0 {
                    return Err(MindError::NonPositive);
                }
                let due_m = due.map_or(i64::MAX, |i| i.minute().0);
                self.items.insert(
                    *id,
                    Obligation {
                        id: *id,
                        kind: ObligationKind::Debt,
                        debtor: *d,
                        creditor: *c,
                        what: Owed::Cash,
                        amount: amt,
                        paid: 0,
                        due: due_m.max(now),
                        made: now,
                        witnesses: BTreeSet::new(),
                        state: ObligationState::Open,
                        reported: false,
                        terms: vec![],
                    },
                );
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
        let id = s
            .add(NewObligation {
                kind: ObligationKind::Debt,
                debtor: A,
                creditor: B,
                what: Owed::Cash,
                amount: 100,
                due: 1000,
                made: 0,
                witnesses: vec![C, A],
                terms: vec![],
            })
            .unwrap();
        let fx = s.pay(id, 25).unwrap();
        assert_eq!(
            fx,
            vec![Effect::Money {
                from: Party::Person(A),
                to: Party::Person(B),
                amount: Money(25)
            }]
        );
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

    fn debt() -> NewObligation {
        NewObligation {
            kind: ObligationKind::Debt,
            debtor: A,
            creditor: B,
            what: Owed::Cash,
            amount: 100,
            due: 10,
            made: 0,
            witnesses: vec![C],
            terms: vec![],
        }
    }

    #[test]
    fn a_late_debt_can_still_be_paid() {
        let mut s = ObligationStore::default();
        let id = s.add(debt()).unwrap();
        assert_eq!(s.break_overdue(11).len(), 1);
        assert_eq!(
            (
                s.debts_of(A).len(),
                s.claims_of(B).len(),
                s.open_of(A).len()
            ),
            (1, 1, 0)
        );
        assert_eq!(
            s.pay(id, 40).unwrap(),
            vec![Effect::Money {
                from: Party::Person(A),
                to: Party::Person(B),
                amount: Money(40)
            }]
        );
        assert_eq!(
            (s.get(id).unwrap().state, s.get(id).unwrap().owed()),
            (ObligationState::Broken, 60)
        );
        assert!(s.settle(id, 0).is_err() && s.settle(id, 61).is_err());
        s.pay(id, 60).unwrap();
        assert_eq!(s.get(id).unwrap().state, ObligationState::Done);
        assert!(
            s.break_overdue(12).is_empty() && s.debts_of(A).is_empty() && s.claims_of(B).is_empty()
        );
    }

    #[test]
    fn debts_come_oldest_first() {
        let mut s = ObligationStore::default();
        let late = s.add(NewObligation { made: 5, ..debt() }).unwrap();
        let early = s.add(debt()).unwrap();
        assert_eq!(
            s.debts_of(A).iter().map(|o| o.id).collect::<Vec<_>>(),
            [early, late]
        );
        s.fulfil(early).unwrap();
        assert_eq!(s.get(early).unwrap().owed(), 0);
        assert_eq!(s.claims_of(B).len(), 1);
    }

    #[test]
    fn a_claim_passes_to_an_heir_and_lapses_against_himself() {
        let mut s = ObligationStore::default();
        let id = s.add(debt()).unwrap();
        s.pass_claim(id, C).unwrap();
        assert_eq!(
            (
                s.get(id).unwrap().creditor,
                s.get(id).unwrap().witnesses.len()
            ),
            (C, 0)
        );
        s.pass_claim(id, A).unwrap();
        assert_eq!(s.get(id).unwrap().state, ObligationState::Forgiven);
        assert!(s.pass_claim(id, B).is_err());
    }

    #[test]
    fn errors_and_states() {
        let mut s = ObligationStore::default();
        let base = NewObligation {
            kind: ObligationKind::Promise,
            debtor: A,
            creditor: B,
            what: Owed::Deed("help".into()),
            amount: 1,
            due: 10,
            made: 5,
            witnesses: vec![],
            terms: vec![],
        };
        assert!(s
            .add(NewObligation {
                creditor: A,
                ..base.clone()
            })
            .is_err());
        assert!(s
            .add(NewObligation {
                due: 1,
                ..base.clone()
            })
            .is_err());
        assert!(s
            .add(NewObligation {
                amount: 0,
                ..base.clone()
            })
            .is_err());
        let a = s.add(base.clone()).unwrap();
        let b = s.add(base.clone()).unwrap();
        assert_eq!(b.0, a.0 + 1);
        s.forgive(a).unwrap();
        assert_eq!(s.open_of(A).len(), 1);
        let ev = s.break_overdue(11);
        assert_eq!(ev.len(), 1);
        assert_eq!(s.get(b).unwrap().state, ObligationState::Broken);
        let op = ObligationOp::Create {
            id: ObligationId(50),
            debtor: Party::Person(A),
            creditor: Party::Person(C),
            amount: Money(10),
            due: None,
        };
        s.apply_op(&op, 0).unwrap();
        assert_eq!(s.next, 51);
        s.apply_op(
            &ObligationOp::Close {
                id: ObligationId(50),
            },
            0,
        )
        .unwrap();
        assert_eq!(
            s.get(ObligationId(50)).unwrap().state,
            ObligationState::Done
        );
    }
}
