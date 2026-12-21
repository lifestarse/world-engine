//! \[NEW\] The household purse (w1 3.14 means-end chain; integration v2, life:WB-02 / WB-03): members of
//! a household who live in the head's home buy, cook and eat from one purse and one larder. A member
//! spends its own cash and goods first; what it lacks is taken from the head. Without this, a
//! dependent who holds no wage of its own can never pay for food, and the only thing keeping it
//! alive used to be the free off-screen ration handed to every NPC even on screen.
use crate::state::{Relation, WorldState};
use we_contracts::effect::{Effect, Party};
use we_core::id::PersonId;
use we_core::units::Money;
use we_mind::Econ;

/// Relations to the head that share the household purse when they live in the head's home.
pub fn shares_purse(r: Relation) -> bool {
    matches!(
        r,
        Relation::Mother
            | Relation::Father
            | Relation::Brother
            | Relation::Sister
            | Relation::Grandmother
            | Relation::Grandfather
            | Relation::Husband
            | Relation::Wife
            | Relation::Spouse
            | Relation::Partner
            | Relation::Son
            | Relation::Daughter
    )
}

/// The head who keeps the purse `pid` shares: its household head when both are alive, at the
/// same site, under the same roof, and the relation is one of household kin. None for the head
/// itself and for everybody who keeps its own purse (lodgers, neighbours, colleagues, soldiers).
pub fn purse_head(st: &WorldState, pid: PersonId) -> Option<PersonId> {
    let p = st.people.get(pid)?;
    let h = p.core.head.filter(|h| *h != pid)?;
    let head = st.people.get(h)?;
    let rel = p.core.relation?;
    let same_roof = p.ext.home.is_some() && p.ext.home == head.ext.home;
    (p.core.alive && head.core.alive && head.core.site == p.core.site && same_roof && shares_purse(rel) && p.ext.squad.is_none()).then_some(h)
}

/// The economy a member plans and pays with: its own, plus the head's cash and goods.
pub fn pooled_econ(st: &WorldState, pid: PersonId) -> Option<Econ> {
    let p = st.people.get(pid)?;
    let mut e = p.econ.clone();
    if let Some(head) = purse_head(st, pid).and_then(|h| st.people.get(h)) {
        e.wallet.cash = Money(e.wallet.cash.0.max(0).saturating_add(head.econ.wallet.cash.0.max(0)));
        for (g, n) in &head.econ.stock.0 {
            *e.stock.0.entry(g.clone()).or_insert(0) += *n;
        }
    }
    Some(e)
}

/// Rewrites the payments of a member's household verb onto the purse: money and goods that leave
/// the member beyond what it holds itself come from the head. Effects of a person without a
/// purse head are returned unchanged. The split is exact, so the batch stays double-entry and the
/// router still refuses an overdraft of the whole household. What the member receives earlier in
/// the batch is its own when a later effect spends it (a background day buys groceries, then cooks
/// them, then eats the portions: integration v3, life:WB-12).
pub fn pay_from_purse(st: &WorldState, pid: PersonId, fx: Vec<Effect>) -> Vec<Effect> {
    let Some(h) = purse_head(st, pid) else { return fx };
    let Some(p) = st.people.get(pid) else { return fx };
    let me = Party::Person(pid);
    let mut cash = p.econ.wallet.cash.0.max(0);
    let mut stock = p.econ.stock.clone();
    let mut out = Vec::with_capacity(fx.len());
    for e in fx {
        match e {
            Effect::Money { from, to, amount } if from == me && amount.0 > cash => {
                let own = cash;
                cash = 0;
                if own > 0 {
                    out.push(Effect::Money { from, to, amount: Money(own) });
                }
                out.push(Effect::Money { from: Party::Person(h), to, amount: Money(amount.0 - own) });
            }
            Effect::Money { from, to, amount } if from == me => {
                cash -= amount.0;
                out.push(Effect::Money { from, to, amount });
            }
            Effect::Thing { from, to, good, count } if from == me && count > 0 => {
                let have = i32::try_from(stock.count(&good)).unwrap_or(i32::MAX);
                let own = have.min(count);
                if own > 0 {
                    let _ = stock.apply(&good, -i64::from(own));
                    out.push(Effect::Thing { from, to, good: good.clone(), count: own });
                }
                if count > own {
                    out.push(Effect::Thing { from: Party::Person(h), to, good, count: count - own });
                }
            }
            Effect::Money { from, to, amount } if to == me && from != me => {
                cash = cash.saturating_add(amount.0.max(0));
                out.push(Effect::Money { from, to, amount });
            }
            Effect::Thing { from, to, good, count } if to == me && from != me && count > 0 => {
                let n = stock.0.entry(good.clone()).or_insert(0);
                *n = n.saturating_add(count.unsigned_abs());
                out.push(Effect::Thing { from, to, good, count });
            }
            other => out.push(other),
        }
    }
    out
}
