//! \[NEW\] The household purse (w1 3.14 means-end chain; integration v2, life:WB-02 / WB-03): members of
//! a household who live in the head's home buy, cook and eat from one purse and one larder. A member
//! spends its own cash and goods first; what it lacks is taken from the head. Without this, a
//! dependent who holds no wage of its own can never pay for food, and the only thing keeping it
//! alive used to be the free off-screen ration handed to every NPC even on screen.
use crate::state::{Person, PersonCore, Relation, WorldState};
use std::borrow::Cow;
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::keys::SpecKey;
use we_core::id::{PersonId, PlaceId};
use we_core::time::Instant;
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
            | Relation::Grandson
            | Relation::Granddaughter
    )
}

/// \[NEW\] Whether somebody is one of the household of his head: by the relation, or as other kin that was taken in.
pub fn of_the_house(c: &PersonCore) -> bool {
    let taken_in = c.lives_in && c.relation == Some(Relation::Cousin);
    taken_in || c.relation.is_some_and(shares_purse)
}

/// \[NEW\] Whether two people live in one dwelling now: the home the present address gives after a loss, not the lost one
/// `ext.home` names until the place graph is rebuilt. The instant is far off because a purse asks for the present
/// dwelling, and `st.now` lags behind inside a fold.
pub(crate) fn same_dwelling(st: &WorldState, a: PersonId, b: PersonId) -> bool {
    let home = |p: PersonId| {
        st.people
            .get(p)
            .and_then(|p| crate::hazards::home_on(st.seed, p, Instant::MAX))
    };
    home(a).is_some() && home(a) == home(b)
}

/// The dwelling a person belongs to: of who is away from his settlement the one he left there.
fn settled_home(st: &WorldState, p: &Person) -> Option<PlaceId> {
    let Some(left) = p.ext.left.as_ref() else {
        return crate::hazards::home_on(st.seed, p, Instant::MAX);
    };
    let home = left.home?;
    if left.displaced.as_ref().is_none_or(|d| d.home != Some(home)) {
        return Some(home);
    }
    let key = left
        .address
        .as_ref()
        .map_or_else(|| format!("p{}", p.core.natural), |a| a.to_string());
    Some(crate::hazards::home_place_id(st.seed, left.site, &key))
}

/// \[NEW\] Whether two people are kin of one household under one roof: one of them its head, or both members of the same
/// head. Asked also about somebody who has just died.
pub(crate) fn same_household(st: &WorldState, a: PersonId, b: PersonId) -> bool {
    let (Some(pa), Some(pb)) = (st.people.get(a), st.people.get(b)) else {
        return false;
    };
    let member = |p: &Person| of_the_house(&p.core);
    let (ha, hb) = (
        pa.core.head.filter(|h| *h != a),
        pb.core.head.filter(|h| *h != b),
    );
    let kin = (ha == Some(b) && member(pa))
        || (hb == Some(a) && member(pb))
        || (ha.is_some() && ha == hb && member(pa) && member(pb));
    let (home, other) = (settled_home(st, pa), settled_home(st, pb));
    a != b && pa.home_site() == pb.home_site() && kin && home.is_some() && home == other
}

/// The head who keeps the purse `pid` shares: its household head when both are alive, at the
/// same site and neither of them on the road, under the same roof, and the relation is one of household kin. None
/// for the head itself and for everybody who keeps its own purse (lodgers, neighbours, colleagues, soldiers). A head
/// who goes away takes his purse with him.
pub fn purse_head(st: &WorldState, pid: PersonId) -> Option<PersonId> {
    let p = st.people.get(pid)?;
    let h = p.core.head.filter(|h| *h != pid)?;
    let head = st.people.get(h)?;
    let here = head.is_at(p.core.site) && !p.on_road();
    (p.core.alive
        && head.core.alive
        && here
        && same_dwelling(st, pid, h)
        && of_the_house(&p.core)
        && p.ext.squad.is_none())
    .then_some(h)
}

/// The economy a member plans and pays with: its own, plus the head's cash, goods and food.
pub fn pooled_econ(st: &WorldState, pid: PersonId) -> Option<Econ> {
    let p = st.people.get(pid)?;
    let Some(head) = purse_head(st, pid).and_then(|h| st.people.get(h)) else {
        return Some(p.econ.clone());
    };
    let mut e = without_goods(p, head);
    e.dues = p.econ.dues.clone();
    e.stock = p.econ.stock.clone();
    for (g, n) in &head.econ.stock.0 {
        *e.stock.0.entry(g.clone()).or_insert(0) += *n;
    }
    Some(e)
}

/// \[NEW\] `pooled_econ` as the planner reads it (`DailyWorld::econ`): his own as it is, else the one he shares, without
/// the goods and the dues.
pub(crate) fn planned_econ(st: &WorldState, pid: PersonId) -> Option<Cow<'_, Econ>> {
    let p = st.people.get(pid)?;
    Some(match purse_head(st, pid).and_then(|h| st.people.get(h)) {
        Some(head) => Cow::Owned(without_goods(p, head)),
        None => Cow::Borrowed(&p.econ),
    })
}

/// The purse, the food, the home and the work of `pooled_econ`.
fn without_goods(p: &Person, head: &Person) -> Econ {
    let mut e = Econ {
        wallet: p.econ.wallet,
        stock: Default::default(),
        larder: p.econ.larder.clone(),
        home: p.econ.home.clone(),
        job: p.econ.job.clone(),
        dues: Vec::new(),
        income: p.econ.income,
    };
    e.wallet.cash = Money(
        e.wallet
            .cash
            .0
            .max(0)
            .saturating_add(head.econ.wallet.cash.0.max(0)),
    );
    for lot in &head.econ.larder.0 {
        e.larder.put(lot.clone());
    }
    e
}

/// Rewrites the payments of a member's household verb onto the purse: money, goods and food that leave
/// the member beyond what it holds itself come from the head. Effects of a person without a
/// purse head are returned unchanged. The split is exact, so the batch stays double-entry and the
/// router still refuses an overdraft of the whole household. What the member receives earlier in
/// the batch is its own when a later effect spends it (integration v3, life:WB-12); food goes to the larder of the
/// household at once.
pub fn pay_from_purse(st: &WorldState, pid: PersonId, fx: Vec<Effect>) -> Vec<Effect> {
    let Some(h) = purse_head(st, pid) else {
        return fx;
    };
    let Some(p) = st.people.get(pid) else {
        return fx;
    };
    let me = Party::Person(pid);
    let mut cash = p.econ.wallet.cash.0.max(0);
    let mut stock = p.econ.stock.clone();
    // Grams of each food in his own larder.
    let mut food: BTreeMap<SpecKey, u32> = BTreeMap::new();
    let mut out = Vec::with_capacity(fx.len());
    for e in fx {
        match e {
            Effect::Money { from, to, amount } if from == me && amount.0 > cash => {
                let own = cash;
                cash = 0;
                if own > 0 {
                    out.push(Effect::Money {
                        from,
                        to,
                        amount: Money(own),
                    });
                }
                out.push(Effect::Money {
                    from: Party::Person(h),
                    to,
                    amount: Money(amount.0 - own),
                });
            }
            Effect::Money { from, to, amount } if from == me => {
                cash -= amount.0;
                out.push(Effect::Money { from, to, amount });
            }
            Effect::Thing {
                from,
                to,
                good,
                count,
            } if from == me && count > 0 => {
                let have = i32::try_from(stock.count(&good)).unwrap_or(i32::MAX);
                let own = have.min(count);
                if own > 0 {
                    let _ = stock.apply(&good, -i64::from(own));
                    out.push(Effect::Thing {
                        from,
                        to,
                        good: good.clone(),
                        count: own,
                    });
                }
                if count > own {
                    out.push(Effect::Thing {
                        from: Party::Person(h),
                        to,
                        good,
                        count: count - own,
                    });
                }
            }
            Effect::Food {
                from,
                to,
                spec,
                grams,
            } if from == FoodAt::Of(me) => {
                let have = food
                    .entry(spec.clone())
                    .or_insert_with(|| p.econ.larder.grams(&spec));
                let own = grams.min(*have);
                *have -= own;
                if own > 0 {
                    out.push(Effect::Food {
                        from,
                        to,
                        spec: spec.clone(),
                        grams: own,
                    });
                }
                let head = FoodAt::Of(Party::Person(h));
                // What goes from him to his household is there already.
                if grams > own && to != head {
                    out.push(Effect::Food {
                        from: head,
                        to,
                        spec,
                        grams: grams - own,
                    });
                }
            }
            Effect::Money { from, to, amount } if to == me && from != me => {
                cash = cash.saturating_add(amount.0.max(0));
                out.push(Effect::Money { from, to, amount });
            }
            Effect::Thing {
                from,
                to,
                good,
                count,
            } if to == me && from != me && count > 0 => {
                let n = stock.0.entry(good.clone()).or_insert(0);
                *n = n.saturating_add(count.unsigned_abs());
                out.push(Effect::Thing {
                    from,
                    to,
                    good,
                    count,
                });
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{oracles, world};
    use crate::wide::Displaced;
    use we_contracts::space::Address;
    use we_core::time::LocalDay;

    /// Head and member lost two different homes and moved to one new address; the graph still knows the old ones.
    #[test]
    fn a_moved_household_shares_the_purse_at_once() {
        let (mut st, ids) = world(21, &oracles(false));
        let (head, member) = (ids[0], ids[1]);
        let new = Address {
            street: 3,
            house: 7,
            flat: None,
        };
        for (pid, old) in [(head, PlaceId(501)), (member, PlaceId(502))] {
            let at = st.now;
            let p = st.people.get_mut(pid).expect("p");
            p.ext.home = Some(old);
            p.ext.address = Some(new);
            p.ext.displaced = Some(Displaced {
                day: LocalDay(6),
                at,
                cause: "fire".to_string(),
                from: Address {
                    street: 1,
                    house: old.0 as u32,
                    flat: None,
                },
                home: Some(old),
            });
        }
        assert!(same_dwelling(&st, head, member));
        assert_eq!(purse_head(&st, member), Some(head));
        // A roof of one's own is a purse of one's own.
        st.people.get_mut(member).expect("p").ext.address = Some(Address { house: 8, ..new });
        assert_eq!(purse_head(&st, member), None);
    }

    #[test]
    fn a_neighbour_is_of_no_household() {
        let (mut st, ids) = world(22, &oracles(false));
        for pid in &ids[..3] {
            st.people.get_mut(*pid).expect("p").ext.home = Some(PlaceId(501));
        }
        assert!(same_household(&st, ids[0], ids[1]) && same_household(&st, ids[1], ids[0]));
        assert!(!same_household(&st, ids[0], ids[2]) && !same_household(&st, ids[1], ids[2]));
        assert!(!same_household(&st, ids[0], ids[0]));
    }
}
