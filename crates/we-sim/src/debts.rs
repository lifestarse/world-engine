//! \[NEW\] What people owe one another for food, and whose word is good. Kin give; to everybody else the food of a hungry day is
//! lent, and the same food is owed back out of what is left over at a table. Who gave it back keeps his word, who did
//! not has broken it: the lender knows it, the talk of the settlement carries it on, and who has heard of it does not lend.
//! So it is before the industrial level.
use crate::effects::apply_effects;
use crate::estate::teach;
use crate::events::SimEvent;
use crate::kin::pair_bases;
use crate::larder::{grams_in, holder, need_of};
use crate::oracles::WorldOracles;
use crate::state::{Person, WorldState};
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::error::ContractError;
use we_contracts::genesis::TechTier;
use we_contracts::keys::{FactId, ObligationId, SpecKey};
use we_contracts::larder::market;
use we_contracts::makeup;
use we_core::id::{ActorId, PersonId, SiteId};
use we_core::time::{Instant, MINUTES_PER_YEAR};
use we_core::units::Money;
use we_mind::events::{MindEvent, TieChanged};
use we_mind::person::money::{food_price, main_ware};
use we_mind::person::obligations::{NewObligation, ObligationKind, ObligationState, Owed};
use we_mind::person::ties::{apply_perceived, DeedKind, PerceivedDeed, TieRole};
use we_mind::person::trades::{in_fields, in_herds, work_in_kg};
use we_perception::knowledge::Value;
use we_society::status::Standing;

/// \[A\] What a meal costs him who has it over, against what it is worth to the hungry: he lends when the hope to see it
/// again is larger.
const COST_TO_GAIN: f64 = 1.0 / 3.0;
/// \[A\] One broken word weighs as much as so many kept ones.
const BROKEN_WEIGHS: f64 = 4.0;
/// Food is owed until the next harvest.
const DUE_MIN: i64 = MINUTES_PER_YEAR;

/// "person.<id>.word": "kept" or "broken".
pub fn word_fact(who: PersonId) -> Result<FactId, ContractError> {
    FactId::new(format!("person.{who}.word"))
}
const KEPT: &str = "kept";
const BROKEN: &str = "broken";

/// How likely `debtor` gives back what he is lent, as `lender` sees it, 0..1: by what he has lived with him himself, else by
/// what he has heard of him.
pub fn trusts(st: &WorldState, lender: PersonId, debtor: PersonId, at: Instant) -> f64 {
    let (mut kept, mut broken) = (0.0, 0.0);
    let between =
        |o: &&we_mind::person::obligations::Obligation| o.creditor == lender && o.debtor == debtor;
    for o in st.obligations.items.values().filter(between) {
        match o.state {
            ObligationState::Done => kept += 1.0,
            ObligationState::Broken => broken += 1.0,
            ObligationState::Open | ObligationState::Forgiven => {}
        }
    }
    if kept + broken == 0.0 {
        let heard = word_fact(debtor)
            .ok()
            .and_then(|f| st.knowledge.belief(ActorId::Person(lender), &f, at));
        match heard.map(|b| b.value) {
            Some(Value::Str(s)) if s == KEPT => kept = 1.0,
            Some(Value::Str(s)) if s == BROKEN => broken = 1.0,
            _ => {}
        }
    }
    (kept + 1.0) / (kept + BROKEN_WEIGHS * broken + 2.0)
}

fn are_kin(st: &WorldState, a: PersonId, b: PersonId) -> bool {
    !pair_bases(st, a, b).is_empty()
}

/// Whether `helper` gives food to `eater`, whose table `payer` keeps: to kin and to a child always, to another when he trusts him
/// to give it back.
pub(crate) fn lends(
    st: &WorldState,
    or: &WorldOracles,
    helper: PersonId,
    (payer, eater): (PersonId, PersonId),
    at: Instant,
) -> bool {
    let debtor = holder(st, payer);
    let lent = |p: &Person| crate::holdings::of_houses(st, p.core.site);
    if !st.people.get(debtor).is_some_and(lent) {
        return true;
    }
    let child = || {
        st.people.get(eater).is_some_and(|p| {
            let tech = st.sites.get(p.core.site).map(|s| s.tech);
            let work = tech.map_or(0.0, crate::life::work_age_y);
            p.core.age_years(at) < crate::life::kind_or_human(or, p.core.species).years(work)
        })
    };
    let shop = st.people.get(debtor).map(|p| p.core.site);
    are_kin(st, helper, debtor)
        || are_kin(st, helper, eater)
        || crate::customs::hope(st, helper, debtor, at) > COST_TO_GAIN
        || shop.is_some_and(|s| crate::customs::one_table(st, s, at))
        || child()
}

/// `helper` has given so many kcal to somebody of the table of `payer`: unless they are kin, as much grain is owed for it.
pub(crate) fn fed(
    st: &mut WorldState,
    or: &WorldOracles,
    (helper, payer): (PersonId, PersonId),
    kcal: f64,
    at: Instant,
) -> Option<SimEvent> {
    let (creditor, debtor) = (holder(st, helper), holder(st, payer));
    let site = st.people.get(debtor)?.core.site;
    if !crate::holdings::of_houses(st, site) || crate::customs::one_table(st, site, at) {
        return None;
    }
    let spec = main_ware()?;
    let grams = (kcal / makeup::kcal_per_kg(spec.as_str()) * 1000.0).round();
    if !(grams >= 1.0) || creditor == debtor || are_kin(st, creditor, debtor) {
        return None;
    }
    let grams = grams.min(f64::from(u32::MAX)) as u32;
    owe(st, or, (creditor, debtor), spec, grams, at)
}

/// `debtor` owes `creditor` so many grams more of a food until the next harvest.
pub(crate) fn owe(
    st: &mut WorldState,
    or: &WorldOracles,
    (creditor, debtor): (PersonId, PersonId),
    spec: &SpecKey,
    grams: u32,
    at: Instant,
) -> Option<SimEvent> {
    let what = Owed::Food {
        spec: spec.clone(),
        grams: 1,
    };
    // The meals of one hungry time are one debt.
    let same = st
        .obligations
        .debts_of(debtor)
        .into_iter()
        .find(|o| o.state == ObligationState::Open && o.creditor == creditor && o.what == what)
        .map(|o| o.id);
    let now = at.minute().0;
    let made = match same {
        Some(id) => st.obligations.grow(id, grams),
        None => {
            let new = NewObligation {
                kind: ObligationKind::Debt,
                debtor,
                creditor,
                what,
                amount: grams,
                due: now + DUE_MIN,
                made: now,
                witnesses: Vec::new(),
                terms: Vec::new(),
            };
            st.obligations.add(new).map(|_| {
                let role = TieRole::Beneficiary;
                deed(st, or, DeedKind::Lent, (creditor, debtor), role, at);
            })
        }
    };
    made.err()
        .and_then(|e| st.gap("sim.debts.food", format!("{debtor:?}:{e}")))
}

/// What a deed of `actor` does to the ties of one it was done to or who saw it.
pub(crate) fn deed(
    st: &mut WorldState,
    or: &WorldOracles,
    kind: DeedKind,
    (actor, to): (PersonId, PersonId),
    role: TieRole,
    at: Instant,
) -> Vec<SimEvent> {
    let site = st.people.get(to).map(|p| p.core.site);
    let day_min = site
        .and_then(|s| st.sites.get(s))
        .map_or(or.bare.day_min, |s| s.day_min());
    let bases = pair_bases(st, to, actor);
    let seen = PerceivedDeed {
        kind,
        actor: Some(actor),
        perceived_by: vec![to],
        with: None,
        scale: 1.0,
    };
    let now = at.minute().0;
    let ties = &or.mind.ties;
    apply_perceived(&mut st.ties, to, &seen, role, now, &bases, day_min, ties)
        .into_iter()
        .map(|change| {
            SimEvent::Mind(MindEvent::TieChanged(TieChanged {
                change,
                cause: match kind {
                    DeedKind::Lent => "lent",
                    DeedKind::Repaid => "repaid",
                    _ => "custom",
                }
                .to_string(),
            }))
        })
        .collect()
}

/// What the house of somebody holds and owes, before the industrial level.
pub fn standing(st: &WorldState, who: PersonId) -> Option<Standing> {
    let p = st.people.get(who)?;
    let site = st.sites.get(p.core.site)?;
    if site.tech >= TechTier::Industrial {
        return None;
    }
    let house = holder(st, who);
    let job = p.econ.job.as_ref();
    let tills =
        |j: &we_mind::person::work::Job| in_fields(&j.occupation) || in_herds(&j.occupation);
    let month = site.ref_income.0.max(1) as f64;
    let owes = |o: &&we_mind::person::obligations::Obligation| match &o.what {
        Owed::Cash => f64::from(o.owed()) / month,
        Owed::Food { spec, grams } => {
            let kg = f64::from(*grams) / 1000.0 * f64::from(o.owed());
            kg * work_in_kg(spec).unwrap_or(0.0) / market().month_work_s
        }
        Owed::Good(_) | Owed::Deed(_) => 0.0,
    };
    let debts = st.obligations.debts_of(house);
    Some(Standing {
        ground: crate::holdings::held(st, house),
        tills: job.is_some_and(tills),
        owes_months: debts.iter().filter(|o| o.payable()).map(owes).sum(),
    })
}

/// `who` knows now that `debtor` has kept his word, or broken it.
pub(crate) fn hears_word(
    st: &mut WorldState,
    who: PersonId,
    debtor: PersonId,
    kept: bool,
    at: Instant,
) -> Option<SimEvent> {
    let word = Value::text(if kept { KEPT } else { BROKEN });
    match word_fact(debtor) {
        Ok(fact) => teach(st, who, fact, word, None, at, "sim.debts.word"),
        Err(e) => st.gap("sim.debts.word", e),
    }
}

/// The food debts of the households of a settlement are paid back, the oldest first, out of what a table has over its shop days:
/// in the same food, or with the coin for it.
pub(crate) fn repay(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let rows: Vec<(ObligationId, PersonId, PersonId, SpecKey, u32, u32)> = st
        .obligations
        .items
        .values()
        .filter(|o| o.payable())
        .filter_map(|o| match &o.what {
            Owed::Food { spec, grams } if *grams > 0 => {
                Some((o.id, o.debtor, o.creditor, spec.clone(), *grams, o.owed()))
            }
            _ => None,
        })
        .collect();
    let here = |st: &WorldState, p: PersonId| {
        let p = st.people.get(p);
        p.is_some_and(|p| p.core.alive && p.is_at(site))
    };
    for (id, debtor, creditor, spec, grams, owed) in rows {
        if !here(st, debtor) || !here(st, creditor) {
            continue;
        }
        let table = holder(st, debtor);
        let need = need_of(st, table) * market().shop_days;
        let over = st
            .people
            .get(table)
            .map_or(0.0, |p| p.econ.larder.kcal(false))
            - need;
        let kcal = makeup::kcal_per_kg(spec.as_str()) * f64::from(grams) / 1000.0;
        let has = grams_in(st, FoodAt::Of(Party::Person(table)), &spec) / f64::from(grams);
        let food = has.min(over / kcal).clamp(0.0, f64::from(owed)).floor() as u32;
        let mut paid = food;
        let mut fx = Vec::new();
        if food > 0 {
            fx.push(Effect::Food {
                from: FoodAt::Of(Party::Person(table)),
                to: FoodAt::Of(Party::Person(holder(st, creditor))),
                spec: spec.clone(),
                grams: food.saturating_mul(grams),
            });
        }
        let left = owed - food;
        if let Some((n, coin)) = in_coin(st, or, (site, table), (&spec, grams, left), need, at) {
            paid += n;
            fx.push(Effect::Money {
                from: Party::Person(table),
                to: Party::Person(creditor),
                amount: coin,
            });
        }
        if paid == 0 {
            continue;
        }
        let done = apply_effects(st, or, &fx, None, at)
            .map_err(|e| e.to_string())
            .and_then(|rows| {
                out.extend(rows);
                st.obligations.settle(id, paid).map_err(|e| e.to_string())
            });
        match done {
            Err(e) => out.extend(st.gap("sim.debts.repay", format!("{debtor:?}:{e}"))),
            Ok(()) if paid == owed => {
                let role = TieRole::Beneficiary;
                out.extend(deed(st, or, DeedKind::Repaid, (debtor, creditor), role, at));
                out.extend(hears_word(st, creditor, debtor, true, at));
            }
            Ok(()) => {}
        }
    }
    out
}

/// Whoever has nothing over when his food debts fall due owes it to nobody that they stay unpaid (`repay` takes what is over on
/// any day): his word is good, and the debt waits for the next harvest. Of who has gone away nobody knows that he had nothing.
pub(crate) fn put_off(st: &mut WorldState, at: Instant) {
    let now = at.minute().0;
    let late = st.obligations.items.values().filter(|o| {
        o.state == ObligationState::Open && o.due < now && matches!(o.what, Owed::Food { .. })
    });
    let here = |o: &&we_mind::person::obligations::Obligation| {
        let of = |p| st.people.get(p).filter(|p| p.core.alive);
        of(o.debtor)
            .zip(of(o.creditor))
            .is_some_and(|(d, c)| d.is_at(c.core.site))
    };
    let late: Vec<ObligationId> = late.filter(here).map(|o| o.id).collect();
    for id in late {
        if let Some(o) = st.obligations.items.get_mut(&id) {
            o.due = now + DUE_MIN;
        }
    }
}

/// How many helpings a table can pay with coin beyond the price of its own food until it goes shopping again, and the coin.
fn in_coin(
    st: &WorldState,
    or: &WorldOracles,
    (site, table): (SiteId, PersonId),
    (spec, grams, owed): (&SpecKey, u32, u32),
    need_kcal: f64,
    at: Instant,
) -> Option<(u32, Money)> {
    let prices = crate::prices::site_prices(st, or, site, at)?;
    let cash = st.people.get(table)?.econ.wallet.cash.0;
    if owed == 0 || prices.ref_income.0 <= 0 || cash <= 0 {
        return None;
    }
    let own = need_kcal / makeup::kcal_per_kg(spec.as_str()) * 1000.0;
    let own = food_price(spec, (own.ceil() as u32).max(1), prices).ok()?;
    let spare = cash - own.0;
    let all = food_price(spec, grams.saturating_mul(owed), prices).ok()?;
    if spare <= 0 || all.0 <= 0 {
        return None;
    }
    if all.0 <= spare {
        return Some((owed, all));
    }
    let n = (f64::from(owed) * spare as f64 / all.0 as f64).floor() as u32;
    let price = food_price(spec, grams.saturating_mul(n), prices).ok()?;
    (n > 0 && price.0 <= spare).then_some((n, price))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{oracles, site_a, world};
    use we_core::time::Span;

    #[test]
    fn food_is_lent_given_back_and_a_broken_word_is_heard_of() {
        let or = oracles(false);
        let (mut st, ids) = world(3, &or);
        let (lender, poor, other) = (ids[0], ids[2], ids[3]);
        let (site, at) = (site_a(), st.now);
        let spec = main_ware().expect("ware").clone();
        assert!(lends(&st, &or, lender, (poor, poor), at));
        fed(&mut st, &or, (lender, poor), 5000.0, at);
        fed(&mut st, &or, (lender, poor), 5000.0, at);
        let owed: Vec<u32> = st
            .obligations
            .debts_of(poor)
            .iter()
            .map(|o| o.owed())
            .collect();
        assert_eq!(owed.len(), 1, "one hungry time is one debt");
        // He has nothing over: nothing is paid. Then he has.
        let p = st.people.get_mut(poor).expect("p");
        (p.econ.larder, p.econ.wallet.cash) = (Default::default(), Money(0));
        repay(&mut st, &or, site, at);
        assert_eq!(st.obligations.debts_of(poor).len(), 1);
        crate::larder::stock(
            &mut st,
            FoodAt::Of(Party::Person(poor)),
            &[(spec.as_str(), 200.0)],
        );
        repay(&mut st, &or, site, at);
        assert!(st.obligations.debts_of(poor).is_empty());
        assert!(trusts(&st, lender, poor, at) > 0.5);
        // Who has nothing over is not blamed: the debt waits. Who has gone away with it is not lent to again, nor by who has
        // heard of it.
        fed(&mut st, &or, (lender, poor), 5000.0, at);
        let late = at.saturating_add(Span::minutes(DUE_MIN + 1));
        crate::estate::break_overdue(&mut st, &or, late);
        assert!(trusts(&st, lender, poor, late) > 0.5);
        st.people.get_mut(poor).expect("p").core.site = crate::tests::site_b();
        let late = late.saturating_add(Span::minutes(DUE_MIN + 1));
        crate::estate::break_overdue(&mut st, &or, late);
        fed(&mut st, &or, (lender, poor), 5000.0, late);
        assert!(trusts(&st, lender, poor, late) <= COST_TO_GAIN);
        assert!(trusts(&st, other, poor, late) > COST_TO_GAIN);
        hears_word(&mut st, other, poor, false, late);
        assert!(trusts(&st, other, poor, late) <= COST_TO_GAIN);
    }
}
