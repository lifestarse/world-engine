//! \[NEW\] What a death and a broken debt do to others. Every path of death (a scene, a day on screen or off, a folded
//! year) comes through `after_death`, called by `life::apply_deaths_at`: the debts are paid, the heir takes the rest, the
//! household gets its next head, and who was close grieves when the news comes, at the latest at the next local
//! midnight of the settlement (`news_due`).
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::household::{same_dwelling, same_household, shares_purse};
use crate::kin::{children_of, next_of_kin, pair_bases};
use crate::oracles::WorldOracles;
use crate::state::{Relation, WorldState};
use crate::vital::spouse_of;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::error::ContractError;
use we_contracts::items::ItemAt;
use we_contracts::keys::{FactId, GoodId, ObligationId, SpecKey};
use we_contracts::larder::market;
use we_contracts::lump::Sink;
use we_contracts::scales::{MemorySource, PersonSlot, PlaceSlot, Sex};
use we_core::id::{ActorId, ItemId, PersonId, SiteId};
use we_core::math;
use we_core::time::Instant;
use we_core::units::Money;
use we_mind::error::MindResult;
use we_mind::events::{Memory, MindEvent, MoodChanged, TieChanged};
use we_mind::mind::mood::{temper, Emotion};
use we_mind::person::money::Stock;
use we_mind::person::obligations::{NewObligation, ObligationKind, ObligationStore, Owed};
use we_mind::person::ties::{apply_perceived, DeedKind, PerceivedDeed, TieAxis, TieRole};
use we_mind::person::verbs::vkey;
use we_mind::person::work::{Job, JobState};
use we_perception::knowledge::{Learn, PersonRef, Provenance, TellerRef, Value};
use we_perception::KnowledgeError;

/// Closeness from which somebody outside the household mourns: the start tie of a neighbour. Below 5 a tenth of it
/// rounds to no grief at all.
const MOURN_CLOSE: i8 = 10;
/// Steps along a chain of heirs who died themselves.
const HEIR_DEPTH: usize = 8;

/// A death whose consequences are not all done yet (saved, `WorldState::open_deaths`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenDeath {
    pub at: Instant,
    /// Who the estate went to.
    pub heir: Party,
    /// Goods still on the body: he died in a scene that is still open.
    pub goods: bool,
    /// Who has the news, for the others to hear it from.
    pub teller: Option<PersonId>,
    /// Who is concerned and does not know yet.
    pub untold: BTreeMap<PersonId, Mourner>,
}

/// Somebody a death concerns.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mourner {
    /// Closeness to the dead at the instant of the death (kin base included).
    pub close: i8,
    /// Of the household of the dead, under his roof.
    pub household: bool,
}

/// "person.<id>.dead", value `Value::text("dead")`.
pub fn death_fact(dead: PersonId) -> Result<FactId, ContractError> {
    FactId::new(format!("person.{dead}.dead"))
}

/// Everything the death of `dead` at `at` does at once. The caller has set `alive = false`, also for everybody else who
/// died at that instant. A soldier leaves the service first: the kit of the country is no part of the estate.
pub(crate) fn after_death(
    st: &mut WorldState,
    or: &WorldOracles,
    dead: PersonId,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = crate::polity::leave_service(st, or, dead, at);
    let Some(p) = st.people.get(dead) else {
        return out;
    };
    let goods = p.scene_held.is_some();
    // Who is close and who follows is read before any word of the household changes.
    let untold = mourners(st, or, dead, at);
    let successor = successor_of(st, or, dead, at);
    let heirs = heirs_of(st, dead);
    let heir = heir_of(st, dead, &heirs);
    out.extend(settle_estate(st, or, dead, (heir, &heirs), !goods, at));
    crate::holdings::pass(st, dead, &heirs);
    succeed(st, dead, successor, heir, at);
    let there = st
        .people
        .get(dead)
        .filter(|p| !p.on_road())
        .map(|p| p.core.site);
    if let Some(site) = there {
        let all = st.residents(site);
        crate::customs::held(st, crate::customs::DEATH, &all, at);
    }
    st.open_deaths.insert(
        dead,
        OpenDeath {
            at,
            heir,
            goods,
            teller: None,
            untold,
        },
    );
    out.extend(witness(st, or, dead, at));
    close_entry(st, dead);
    out
}

/// Drops the row of a death that has nothing left to do.
fn close_entry(st: &mut WorldState, dead: PersonId) {
    if st
        .open_deaths
        .get(&dead)
        .is_some_and(|d| !d.goods && d.untold.is_empty())
    {
        st.open_deaths.remove(&dead);
    }
}

/// Whom the death concerns among those present in the settlement where he died: his household and who was close to
/// him. Nobody where he died on a road: the news of that travels with people.
pub(crate) fn mourners(
    st: &WorldState,
    or: &WorldOracles,
    dead: PersonId,
    at: Instant,
) -> BTreeMap<PersonId, Mourner> {
    let mut out = BTreeMap::new();
    let Some(p) = st.people.get(dead).filter(|p| !p.on_road()) else {
        return out;
    };
    let day_min = st
        .sites
        .get(p.core.site)
        .map_or(or.bare.day_min, |s| s.day_min());
    for pid in st.residents(p.core.site) {
        if pid == dead {
            continue;
        }
        let household = same_household(st, pid, dead);
        let bases = pair_bases(st, pid, dead);
        if !household && bases.is_empty() && st.ties.get(pid, dead).is_none() {
            continue;
        }
        let close = st.ties.value(
            pid,
            dead,
            TieAxis::Close,
            at.minute().0,
            &bases,
            day_min,
            &or.mind.ties,
        );
        if household || close >= MOURN_CLOSE {
            out.insert(pid, Mourner { close, household });
        }
    }
    out
}

/// Who inherits, all alike: the partner; without one the children who still live in the house of the dead, for the others
/// took their part when they left it, else all the children; else the next of kin (`kin::next_of_kin`). Only who belongs
/// to the same settlement. The same rule divided the houses a new world begins with (`we_society::village`).
fn heirs_of(st: &WorldState, dead: PersonId) -> Vec<PersonId> {
    let Some(home) = st.people.get(dead).map(|p| p.home_site()) else {
        return Vec::new();
    };
    let here = |h: &PersonId| {
        st.people
            .get(*h)
            .is_some_and(|x| x.core.alive && x.home_site() == home)
    };
    if let Some(partner) = spouse_of(st, dead).filter(here) {
        return vec![partner];
    }
    let mut children: Vec<PersonId> = children_of(st, dead).into_iter().filter(here).collect();
    if !crate::holdings::of_houses(st, home) {
        // With machines the eldest has it all.
        children.truncate(1);
    }
    let at_home: Vec<PersonId> = children
        .iter()
        .copied()
        .filter(|c| same_household(st, *c, dead))
        .collect();
    if !at_home.is_empty() {
        at_home
    } else if !children.is_empty() {
        children
    } else {
        next_of_kin(st, dead, None)
            .filter(here)
            .into_iter()
            .collect()
    }
}

/// The first of the heirs, else the country of the settlement, else nobody of the modelled economy.
fn heir_of(st: &WorldState, dead: PersonId, heirs: &[PersonId]) -> Party {
    let Some(home) = st.people.get(dead).map(|p| p.home_site()) else {
        return Party::World;
    };
    match heirs.first() {
        Some(h) => Party::Person(*h),
        None => st
            .sites
            .get(home)
            .and_then(|s| s.polity)
            .map_or(Party::World, Party::Polity),
    }
}

/// Who heads the household after its dead head: his partner, else the eldest who is of working age, else the eldest.
/// None when he headed nobody.
fn successor_of(
    st: &WorldState,
    or: &WorldOracles,
    dead: PersonId,
    at: Instant,
) -> Option<PersonId> {
    let site = st.people.get(dead)?.home_site();
    let work_y = crate::life::work_age_y(st.sites.get(site)?.tech);
    let mut members: Vec<_> = st
        .people
        .living()
        .filter(|(id, p)| {
            p.core.alive
                && p.core.head == Some(dead)
                && p.ext.squad.is_none()
                && same_household(st, *id, dead)
        })
        .collect();
    members.sort_by_key(|(id, p)| (p.core.born, *id));
    let partner = members
        .iter()
        .find(|(_, p)| p.core.relation.is_some_and(Relation::is_partner));
    let grown = || {
        members.iter().find(|(_, p)| {
            p.core.age_years(at) >= crate::life::kind_or_human(or, p.core.species).years(work_y)
        })
    };
    partner
        .or_else(grown)
        .or_else(|| members.first())
        .map(|(id, _)| *id)
}

/// What somebody who was `r` to the dead head is to his successor, who was `rs` to him.
fn word(rs: Relation, r: Relation, sex: Option<Sex>) -> Relation {
    use Relation as R;
    let by_sex = |f: Relation, m: Relation| if sex == Some(Sex::Male) { m } else { f };
    match (rs, r) {
        // The husband's kin stay the wife's kin.
        (rs, r) if rs.is_partner() => r,
        // A partner of the dead who does not follow him (a soldier) is nobody's partner now.
        (R::Son | R::Daughter, r) if r.is_partner() => by_sex(R::Mother, R::Father),
        (R::Mother | R::Father, r) if r.is_partner() => by_sex(R::Daughter, R::Son),
        (_, r) if r.is_partner() => by_sex(R::Sister, R::Brother),
        (R::Son | R::Daughter, R::Son) => R::Brother,
        (R::Son | R::Daughter, R::Daughter) => R::Sister,
        (R::Son | R::Daughter, R::Mother) => R::Grandmother,
        (R::Son | R::Daughter, R::Father) => R::Grandfather,
        (R::Mother | R::Father, R::Son) => R::Grandson,
        (R::Mother | R::Father, R::Daughter) => R::Granddaughter,
        (R::Mother | R::Father, R::Brother) => R::Son,
        (R::Mother | R::Father, R::Sister) => R::Daughter,
        (R::Mother | R::Father, R::Father) => R::Husband,
        (R::Mother | R::Father, R::Mother) => R::Wife,
        (_, r) => r,
    }
}

/// The household and the papers after the death: a new head with the lease, the others in their relation to him, no job
/// and no income of the dead, and the heir in his place as hirer, payer and landlord. The record of the dead himself
/// keeps its words: names read them. What a hirer still owed him for his work is owed to the heir (`inherit_work`).
fn succeed(
    st: &mut WorldState,
    dead: PersonId,
    successor: Option<PersonId>,
    heir: Party,
    at: Instant,
) {
    let Some(p) = st.people.get_mut(dead) else {
        return;
    };
    let mut lease = p.econ.home.take();
    let mut jobs: Vec<Job> = p.econ.job.take().into_iter().collect();
    p.econ.dues.clear();
    p.econ.income = Money(0);
    if let Some(left) = p.ext.left.as_mut() {
        lease = left.lease.take();
        jobs.extend(left.job.take());
    }
    if let Some(s) = successor {
        let rs = st
            .people
            .get(s)
            .and_then(|p| p.core.relation)
            .unwrap_or(Relation::Head);
        let members: Vec<PersonId> = st
            .people
            .living()
            .filter(|(id, p)| *id != s && p.core.alive && p.core.head == Some(dead))
            .map(|(id, _)| id)
            .collect();
        for id in members {
            let under = same_dwelling(st, id, s);
            let Some(m) = st.people.get_mut(id) else {
                continue;
            };
            m.core.head = Some(s);
            if let Some(r) = m.core.relation {
                m.core.relation = Some(word(rs, r, m.core.sex));
                // A brother or a mother of the new head lives with him only when it is set down.
                m.core.lives_in |= under && shares_purse(r);
            }
        }
        if let Some(p) = st.people.get_mut(s) {
            p.core.relation = Some(Relation::Head);
            p.core.head = None;
            p.core.succeeded = Some(dead);
            match p.ext.left.as_mut() {
                Some(left) if left.lease.is_none() => left.lease = lease,
                None if p.econ.home.is_none() => p.econ.home = lease,
                _ => {}
            }
        }
    }
    let gone = Party::Person(dead);
    let ids: Vec<PersonId> = st.people.keys().collect();
    for id in ids {
        let own = heir == Party::Person(id);
        let till = (st.people.get(id)).map(|p| crate::prices::till(st, p.core.site));
        let (Some(p), Some(till)) = (st.people.get_mut(id), till) else {
            continue;
        };
        let (away_job, away_lease) = p
            .ext
            .left
            .as_mut()
            .map_or((None, None), |l| (l.job.as_mut(), l.lease.as_mut()));
        for job in [p.econ.job.as_mut(), away_job]
            .into_iter()
            .flatten()
            .filter(|j| j.hirer == gone)
        {
            job.hirer = if own { till } else { heir };
        }
        for home in [p.econ.home.as_mut(), away_lease]
            .into_iter()
            .flatten()
            .filter(|h| h.landlord == gone)
        {
            if own {
                // It is his own house now.
                home.rent = Money(0);
                home.landlord = Party::World;
            } else {
                home.landlord = heir;
            }
        }
        p.econ.dues.retain(|d| !(own && d.payer == gone));
        for d in p.econ.dues.iter_mut().filter(|d| d.payer == gone) {
            d.payer = heir;
        }
    }
    if let Party::Person(h) = heir {
        for job in jobs {
            inherit_work(st, h, job, at);
        }
    }
}

/// The work of a dead man that is not paid yet is owed to his heir: with that of somebody of his house who works for the same
/// hirer, else as that of a work which has ended. A hirer who is a person owes the coin for it where the heir has
/// another work.
fn inherit_work(st: &mut WorldState, heir: PersonId, job: Job, at: Instant) {
    if !(job.owed_s > 0.0) || job.hirer == Party::Person(heir) {
        return;
    }
    let head = crate::larder::holder(st, heir);
    let house = st
        .people
        .living()
        .filter(|(id, p)| p.core.alive && crate::larder::holder(st, *id) == head)
        .map(|(id, _)| id);
    let same = [heir, head].into_iter().chain(house).find(|id| {
        let j = st.people.get(*id).and_then(|p| p.econ.job.as_ref());
        j.is_some_and(|j| j.hirer == job.hirer)
    });
    if let Some(j) = same
        .and_then(|id| st.people.get_mut(id))
        .and_then(|p| p.econ.job.as_mut())
    {
        // The same coin, or where there is none the same hours.
        let rate = if job.wage.0 > 0 && j.wage.0 > 0 {
            job.wage.0 as f64 / j.wage.0 as f64
        } else {
            1.0
        };
        j.owed_s += job.owed_s * rate;
        return;
    }
    let Some(p) = st.people.get_mut(heir) else {
        return;
    };
    if p.econ.job.is_none() {
        p.econ.job = Some(Job {
            person: heir,
            place: None,
            shift: None,
            since: None,
            duties: Vec::new(),
            rank: 0,
            strikes: 0,
            state: JobState::Quit,
            years: None,
            own: None,
            days: BTreeMap::new(),
            ..job
        });
        return;
    }
    let coins = job.owed_s * job.wage.0.max(0) as f64 / market().month_work_s;
    if let Party::Person(hirer) = job.hirer {
        let now = at.minute().0;
        let made = st.obligations.add(NewObligation {
            kind: ObligationKind::Debt,
            debtor: hirer,
            creditor: heir,
            what: Owed::Cash,
            amount: coins.clamp(0.0, f64::from(u32::MAX)) as u32,
            due: now
                + crate::ports::LOAN_DAYS
                    * i64::from(st.sites.get(p.core.site).map_or(1440, |s| s.day_min())),
            made: now,
            witnesses: Vec::new(),
            terms: Vec::new(),
        });
        if let Err(e) = made.map(|_| ()) {
            if coins >= 1.0 {
                let _ = st.gap("sim.estate.batch", format!("{heir:?}:{e}"));
            }
        }
    }
}

/// Debts, claims, cash and goods in one batch: all of it or nothing. The oldest debts are paid first; what the estate
/// cannot pay lapses, and so does a promised deed. A debt in goods of a man who died in a scene lapses too: that is
/// the price of not taking things out of a fight. His larder is at home, so it is settled at once in any case.
fn settle_estate(
    st: &mut WorldState,
    or: &WorldOracles,
    dead: PersonId,
    (heir, heirs): (Party, &[PersonId]),
    with_goods: bool,
    at: Instant,
) -> Vec<SimEvent> {
    let planned = estate_batch(st, dead, (heir, heirs), with_goods, at);
    let (store, fx) = match planned {
        Ok(x) => x,
        Err(e) => {
            return st
                .gap("sim.estate.batch", format!("{dead:?}:{e}"))
                .into_iter()
                .collect()
        }
    };
    let before = std::mem::replace(&mut st.obligations, store);
    let (out, ok) = commit(st, or, dead, &fx, at);
    if !ok {
        st.obligations = before;
    }
    out
}

/// Applies the effects of an estate; false = refused, nothing is written but the gap.
fn commit(
    st: &mut WorldState,
    or: &WorldOracles,
    dead: PersonId,
    fx: &[Effect],
    at: Instant,
) -> (Vec<SimEvent>, bool) {
    if fx.is_empty() {
        return (Vec::new(), true);
    }
    match apply_effects(st, or, fx, None, at) {
        Ok(rows) => (rows, true),
        Err(e) => (
            st.gap("sim.estate.batch", format!("{dead:?}:{e}"))
                .into_iter()
                .collect(),
            false,
        ),
    }
}

/// The book of debts after the death and the effects that go with it.
fn estate_batch(
    st: &WorldState,
    dead: PersonId,
    (heir, heirs): (Party, &[PersonId]),
    with_goods: bool,
    at: Instant,
) -> MindResult<(ObligationStore, Vec<Effect>)> {
    let mut store = st.obligations.clone();
    let mut fx: Vec<Effect> = Vec::new();
    let mut taken: BTreeSet<ItemId> = BTreeSet::new();
    let (mut cash, mut stock) = st.people.get(dead).map_or((0, Stock::default()), |p| {
        (p.econ.wallet.cash.0.max(0), p.econ.stock.clone())
    });
    let mut food: BTreeMap<SpecKey, u32> = BTreeMap::new();
    if let Some(p) = st.people.get(dead) {
        for lot in &p.econ.larder.0 {
            food.entry(lot.spec.clone())
                .or_insert_with(|| p.econ.larder.grams(&lot.spec));
        }
    }
    let debts: Vec<(ObligationId, PersonId, Owed, u32)> = store
        .debts_of(dead)
        .into_iter()
        .map(|o| (o.id, o.creditor, o.what.clone(), o.owed()))
        .collect();
    for (id, creditor, what, owed) in debts {
        match what {
            Owed::Cash => {
                let n = owed.min(u32::try_from(cash).unwrap_or(u32::MAX));
                if n > 0 {
                    fx.extend(store.pay(id, n)?);
                    cash -= i64::from(n);
                }
            }
            Owed::Good(g) if with_goods => {
                let n = owed.min(stock.count(&g));
                if n > 0 {
                    store.settle(id, n)?;
                    fx.extend(goods_fx(
                        st,
                        dead,
                        Party::Person(creditor),
                        &g,
                        n,
                        &mut taken,
                    ));
                    stock.apply(&g, -i64::from(n))?;
                }
            }
            Owed::Food { spec, grams } => {
                let have = food.entry(spec.clone()).or_default();
                let n = have.checked_div(grams).unwrap_or(0).min(owed);
                if n > 0 {
                    *have -= n * grams;
                    fx.extend(store.pay(id, n)?);
                }
            }
            Owed::Good(_) | Owed::Deed(_) => {}
        }
        if store.get(id).is_some_and(|o| o.payable()) {
            store.forgive(id)?;
        }
    }
    let claims: Vec<(ObligationId, bool)> = store
        .claims_of(dead)
        .into_iter()
        .map(|o| (o.id, matches!(o.what, Owed::Deed(_))))
        .collect();
    let mut next = heirs.iter().cycle();
    for (id, deed) in claims {
        match next.next() {
            Some(h) if !deed => store.pass_claim(id, *h)?,
            _ => store.forgive(id)?,
        }
    }
    // Equal parts; what cannot be divided is the first one's.
    let part = cash / heirs.len().max(1) as i64;
    let rest = cash - part * heirs.len().saturating_sub(1) as i64;
    let others = heirs.iter().skip(1).map(|h| (Party::Person(*h), part));
    for (to, n) in std::iter::once((heir, rest)).chain(others) {
        if n > 0 {
            fx.push(Effect::Money {
                from: Party::Person(dead),
                to,
                amount: Money(n),
            });
        }
    }
    // The food of the household stays on the table of the first heir, or it rots where nobody of the settlement inherits.
    for (spec, grams) in food.into_iter().filter(|(_, g)| *g > 0) {
        fx.push(Effect::Food {
            from: FoodAt::Of(Party::Person(dead)),
            to: match heir {
                Party::Person(_) => FoodAt::Of(heir),
                _ => FoodAt::Out(Sink::Ground),
            },
            spec,
            grams,
        });
    }
    let mut things = Vec::new();
    if with_goods {
        things.extend(rest_of_goods(st, dead, heir, &stock, &taken, at));
    }
    things.extend(owned_fx(st, dead, heir, &taken));
    fx.extend(deal(things, heirs));
    Ok((store, fx))
}

/// Things that would all go to the first of the heirs are dealt out among them, one after the other; whoever gets a thing owns
/// it.
fn deal(mut fx: Vec<Effect>, heirs: &[PersonId]) -> Vec<Effect> {
    let Some(first) = heirs.first().filter(|_| heirs.len() > 1) else {
        return fx;
    };
    let me = ActorId::Person(*first);
    let mut whose: BTreeMap<ItemId, PersonId> = BTreeMap::new();
    let mut turn = heirs.iter().copied().cycle();
    let mut next = || turn.next().unwrap_or(*first);
    for e in &mut fx {
        match e {
            Effect::ItemMoved {
                item,
                to: ItemAt::Person { holder, .. },
            } if *holder == me => {
                *holder = ActorId::Person(*whose.entry(*item).or_insert_with(&mut next));
            }
            Effect::ItemOwner { item, to } if *to == Some(me) => {
                *to = Some(ActorId::Person(
                    *whose.entry(*item).or_insert_with(&mut next),
                ));
            }
            Effect::Thing { to, .. } if *to == Party::Person(*first) => *to = Party::Person(next()),
            _ => {}
        }
    }
    fx
}

fn person_of(p: Party) -> Option<ActorId> {
    match p {
        Party::Person(h) => Some(ActorId::Person(h)),
        _ => None,
    }
}

/// Everything he owned, wherever it lies, is the heir's, or nobody's.
fn owned_fx(st: &WorldState, dead: PersonId, heir: Party, taken: &BTreeSet<ItemId>) -> Vec<Effect> {
    let me = Some(ActorId::Person(dead));
    st.items
        .iter()
        .filter(|it| it.owner == me && !taken.contains(&it.id))
        .map(|it| Effect::ItemOwner {
            item: it.id,
            to: person_of(heir),
        })
        .collect()
}

/// \[NEW\] Moves `n` of a good from a person to another: the things themselves where the good has a catalogue row (the
/// oldest first, into the bag, with the ownership when it was his), counters for the rest. `taken` are things already given
/// away in the same batch.
pub(crate) fn goods_fx(
    st: &WorldState,
    from: PersonId,
    to: Party,
    good: &GoodId,
    n: u32,
    taken: &mut BTreeSet<ItemId>,
) -> Vec<Effect> {
    let me = ActorId::Person(from);
    let mut out = Vec::new();
    let mut left = n;
    if let (Some(row), Some(holder)) = (crate::gear::spec(good.as_str()), person_of(to)) {
        for it in st.items.carried(me) {
            let same = crate::gear::spec(it.spec.as_str()).is_some_and(|s| s.key == row.key);
            if left == 0 || !same || !taken.insert(it.id) {
                continue;
            }
            left -= 1;
            out.push(Effect::ItemMoved {
                item: it.id,
                to: ItemAt::Person {
                    slot: PersonSlot::Bag,
                    holder,
                },
            });
            if it.owner == Some(me) {
                out.push(Effect::ItemOwner {
                    item: it.id,
                    to: Some(holder),
                });
            }
        }
    }
    if left > 0 {
        out.push(Effect::Thing {
            from: Party::Person(from),
            to,
            good: good.clone(),
            count: i32::try_from(left).unwrap_or(i32::MAX),
        });
    }
    out
}

/// What the body still has: every thing to the bag of the heir, or to the ground where the body lies when no person
/// inherits (he keeps them where that place is unknown), and the counters no thing stands for.
fn rest_of_goods(
    st: &WorldState,
    dead: PersonId,
    heir: Party,
    stock: &Stock,
    taken: &BTreeSet<ItemId>,
    at: Instant,
) -> Vec<Effect> {
    let me = ActorId::Person(dead);
    let to = match person_of(heir) {
        Some(holder) => Some(ItemAt::Person {
            slot: PersonSlot::Bag,
            holder,
        }),
        None => crate::agents::where_at(st, dead, at)
            .or_else(|| {
                crate::remains::remains_of(st, dead).and_then(|item| st.items.place_of(item))
            })
            .or_else(|| st.people.get(dead).and_then(|p| p.ext.home))
            .map(|holder| ItemAt::Place {
                slot: PlaceSlot::Place,
                holder,
                pos: None,
            }),
    };
    let mut out = Vec::new();
    if let Some(to) = to {
        out.extend(
            st.items
                .on(me)
                .into_iter()
                .filter(|it| !taken.contains(&it.id))
                .map(|it| Effect::ItemMoved {
                    item: it.id,
                    to: to.clone(),
                }),
        );
    }
    // Things of each catalogue row that are still his: what their counters say is moved with them.
    let mut things: BTreeMap<&'static str, u32> = BTreeMap::new();
    for it in st
        .items
        .carried(me)
        .into_iter()
        .filter(|it| !taken.contains(&it.id))
    {
        if let Some(s) = crate::gear::spec(it.spec.as_str()) {
            *things.entry(s.key).or_default() += 1;
        }
    }
    for (good, n) in &stock.0 {
        let with_things = crate::gear::spec(good.as_str())
            .and_then(|s| things.get_mut(s.key))
            .map_or(0, |k| {
                let m = (*k).min(*n);
                *k -= m;
                m
            });
        if *n > with_things {
            out.push(Effect::Thing {
                from: Party::Person(dead),
                to: heir,
                good: good.clone(),
                count: i32::try_from(*n - with_things).unwrap_or(i32::MAX),
            });
        }
    }
    out
}

/// The goods of somebody who died in a scene, once it is over: what is still on the body goes to the heir, or, when
/// he has died since, to the heir of that one.
pub fn hand_over(
    st: &mut WorldState,
    or: &WorldOracles,
    dead: PersonId,
    at: Instant,
) -> Vec<SimEvent> {
    let Some(mut heir) = st
        .open_deaths
        .get(&dead)
        .filter(|d| d.goods)
        .map(|d| d.heir)
    else {
        return Vec::new();
    };
    if st.people.get(dead).is_none_or(|p| p.scene_held.is_some()) {
        return Vec::new();
    }
    // The kit of his country is no part of the estate.
    let mut out = crate::polity::return_kit(st, or, dead, at);
    let Some(p) = st.people.get(dead) else {
        return Vec::new();
    };
    let stock = p.econ.stock.clone();
    let lives = |st: &WorldState, h: PersonId| st.people.get(h).is_some_and(|x| x.core.alive);
    for step in 0.. {
        let Party::Person(h) = heir else { break };
        if lives(st, h) {
            break;
        }
        heir = if step < HEIR_DEPTH {
            heir_of(st, h, &heirs_of(st, h))
        } else {
            Party::World
        };
    }
    let none = BTreeSet::new();
    let mut fx = rest_of_goods(st, dead, heir, &stock, &none, at);
    fx.extend(owned_fx(st, dead, heir, &none));
    let heirs = heirs_of(st, dead);
    if heirs.first().map(|h| Party::Person(*h)) == Some(heir) {
        fx = deal(fx, &heirs);
    }
    out.extend(commit(st, or, dead, &fx, at).0);
    if let Some(d) = st.open_deaths.get_mut(&dead) {
        d.goods = false;
        d.heir = heir;
    }
    close_entry(st, dead);
    out
}

/// Who is at the place where he dies, awake, and takes him in (`senses::notice`), knows it at once. Where nobody knows the light, it is
/// taken to be enough.
fn witness(st: &mut WorldState, or: &WorldOracles, dead: PersonId, at: Instant) -> Vec<SimEvent> {
    let me = ActorId::Person(dead);
    let (Some(place), Some(site)) = (
        crate::agents::where_at(st, dead, at),
        st.people.get(dead).map(|p| p.core.site),
    ) else {
        return Vec::new();
    };
    let lux = crate::sky::light_in(st, or, site, Some(place), at);
    let here: Vec<PersonId> = crate::agents::people_at(st, place, at)
        .into_iter()
        .filter(|p| *p != dead && !st.hidden_from(me, ActorId::Person(*p)))
        .filter(|p| {
            crate::senses::view_of(st, or, *p, place, at).is_some_and(|v| {
                lux.is_none() || crate::senses::notice(st, or, &v, lux, dead, true).any()
            })
        })
        .collect();
    let mut out = Vec::new();
    let mut teller: Option<(bool, PersonId)> = None;
    for pid in here {
        let mourner = st
            .open_deaths
            .get_mut(&dead)
            .and_then(|d| d.untold.remove(&pid));
        out.extend(learn_death(st, pid, dead, None, at));
        if let Some(m) = mourner {
            out.extend(grieve(st, or, pid, dead, m.close, at));
        }
        let household = mourner.is_some_and(|m| m.household);
        if teller.is_none_or(|(h, _)| household && !h) {
            teller = Some((household, pid));
        }
    }
    if let Some(d) = st.open_deaths.get_mut(&dead) {
        d.teller = teller.map(|(_, pid)| pid);
    }
    out
}

/// The news of the deaths in a settlement by its next local midnight: somebody of the household finds or misses the
/// dead, the others concerned hear it from him. People of another town are not told here: the fact travels with those
/// who know it.
pub(crate) fn news_due(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Vec<SimEvent> {
    let rows: Vec<PersonId> = st
        .open_deaths
        .iter()
        .filter(|(id, d)| d.at <= at && st.people.get(**id).is_some_and(|p| p.core.site == site))
        .map(|(id, _)| *id)
        .collect();
    let mut out = Vec::new();
    for dead in rows {
        out.extend(hand_over(st, or, dead, at));
        let Some(row) = st.open_deaths.get(&dead).cloned() else {
            continue;
        };
        let there = |p: PersonId| {
            st.people
                .get(p)
                .is_some_and(|x| x.core.alive && x.is_at(site))
        };
        let mut untold: BTreeMap<PersonId, Mourner> = row
            .untold
            .iter()
            .filter(|(p, _)| there(**p))
            .map(|(p, m)| (*p, *m))
            .collect();
        let mut teller = row
            .teller
            .filter(|t| st.people.get(*t).is_some_and(|x| x.core.alive));
        if teller.is_none() {
            let finder = untold
                .iter()
                .max_by_key(|(p, m)| (m.household, m.close, std::cmp::Reverse(**p)))
                .map(|(p, m)| (*p, *m));
            if let Some((pid, m)) = finder {
                untold.remove(&pid);
                out.extend(learn_death(st, pid, dead, None, at));
                out.extend(grieve(st, or, pid, dead, m.close, at));
                teller = Some(pid);
            }
        }
        for (pid, m) in untold {
            out.extend(learn_death(st, pid, dead, teller, at));
            out.extend(grieve(st, or, pid, dead, m.close, at));
        }
        if let Some(d) = st.open_deaths.get_mut(&dead) {
            d.untold.clear();
            d.teller = teller;
        }
        close_entry(st, dead);
    }
    out
}

fn learn_death(
    st: &mut WorldState,
    pid: PersonId,
    dead: PersonId,
    teller: Option<PersonId>,
    at: Instant,
) -> Option<SimEvent> {
    match death_fact(dead) {
        Ok(fact) => teach(
            st,
            pid,
            fact,
            Value::text("dead"),
            teller,
            at,
            "sim.estate.news",
        ),
        Err(e) => st.gap("sim.estate.news", e),
    }
}

/// \[NEW\] `pid` learns a fact of great weight: Seen by himself, or Heard from `teller`. The dead learn nothing, which is no
/// fault; another refusal is the gap `code`.
pub(crate) fn teach(
    st: &mut WorldState,
    pid: PersonId,
    fact: FactId,
    value: Value,
    teller: Option<PersonId>,
    at: Instant,
    code: &'static str,
) -> Option<SimEvent> {
    let mut l = Learn::new(fact, value, at).with_imp(0.9);
    if let Some(t) = teller.filter(|t| *t != pid).map(ActorId::Person) {
        l = l
            .with_source(MemorySource::Heard)
            .with_from(Provenance::One(TellerRef::new(
                Some(t),
                PersonRef::actor(t),
            )));
    }
    match st.knowledge.learn(ActorId::Person(pid), l) {
        Ok(_) | Err(KnowledgeError::Dead) => None,
        Err(e) => st.gap(code, format!("{pid:?}:{e}")),
    }
}

/// Grief for the dead: a tenth of the closeness, 0..=10.
fn grieve(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    dead: PersonId,
    close: i8,
    at: Instant,
) -> Vec<SimEvent> {
    let strength = math::round_half_even(f64::from(close) / 10.0).clamp(0.0, 10.0) as u8;
    feel(
        st,
        or,
        pid,
        "death",
        dead,
        Emotion::Distress,
        strength,
        at,
        "sim.estate.news",
    )
}

/// \[NEW\] An emotion about somebody, with the memory of it; strength 0 is none. No anchor of the mind runs back.
#[allow(clippy::too_many_arguments)]
pub(crate) fn feel(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    verb: &str,
    about: PersonId,
    e: Emotion,
    strength: u8,
    at: Instant,
    code: &'static str,
) -> Vec<SimEvent> {
    let Some(p) = st
        .people
        .get_mut(pid)
        .filter(|p| p.core.alive && strength > 0)
    else {
        return Vec::new();
    };
    let t = at.minute().0.max(p.mind.mood.m).max(p.mind.stress.m);
    match p.mind.feel_emotion(
        temper(&p.mind.nature),
        t,
        vkey(verb),
        Some(about),
        e,
        strength,
        &or.mind.mood,
    ) {
        Ok((ch, ev)) => {
            let mut out = vec![SimEvent::Mind(MindEvent::MoodChanged(MoodChanged {
                pid,
                dp: ch.dp,
                da: ch.da,
                dstress: ch.dstress,
            }))];
            out.extend(ev.map(|ev| SimEvent::Mind(MindEvent::Memory(Memory { pid, ev }))));
            out
        }
        Err(e) => st.gap(code, format!("{pid:?}:{e}")).into_iter().collect(),
    }
}

/// Every debt overdue at `at` breaks, whatever the settlement of the debtor, and is told once. The creditor and the
/// witnesses hold it against him by the share that is unpaid.
pub(crate) fn break_overdue(st: &mut WorldState, or: &WorldOracles, at: Instant) -> Vec<SimEvent> {
    let now = at.minute().0;
    let mut out = Vec::new();
    crate::debts::put_off(st, at);
    for b in st.obligations.break_overdue(now) {
        out.push(SimEvent::ObligationBroken {
            debtor: format!("{:?}", b.debtor),
            creditor: format!("{:?}", b.creditor),
        });
        let mut knows = vec![b.creditor];
        knows.extend(b.witnesses.iter().copied());
        let deed = PerceivedDeed {
            kind: DeedKind::NotRepaid,
            actor: Some(b.debtor),
            perceived_by: knows.clone(),
            with: None,
            scale: b.share_unpaid,
        };
        for observer in knows {
            out.extend(crate::debts::hears_word(st, observer, b.debtor, false, at));
            let Some(p) = st.people.get(observer).filter(|p| p.core.alive) else {
                continue;
            };
            let day_min = st
                .sites
                .get(p.core.site)
                .map_or(or.bare.day_min, |s| s.day_min());
            let role = if observer == b.creditor {
                TieRole::Victim
            } else {
                TieRole::Witness
            };
            let bases = pair_bases(st, observer, b.debtor);
            let changes = apply_perceived(
                &mut st.ties,
                observer,
                &deed,
                role,
                now,
                &bases,
                day_min,
                &or.mind.ties,
            );
            out.extend(changes.into_iter().map(|change| {
                SimEvent::Mind(MindEvent::TieChanged(TieChanged {
                    change,
                    cause: "not_repaid".to_string(),
                }))
            }));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::life::apply_deaths;
    use crate::tests::{oracles, site_a, site_b, world};
    use we_contracts::keys::PolityId;
    use we_core::id::PlaceId;
    use we_core::time::Span;
    use we_mind::person::obligations::{NewObligation, ObligationKind, ObligationState};
    use we_mind::person::ties::{Tie, TieChange};

    const HOME: PlaceId = PlaceId(900);

    /// A man at the head, his wife and a son of 8 under one roof, and two neighbours; everybody without money.
    fn family(seed: u64) -> (WorldState, WorldOracles, Vec<PersonId>) {
        let or = oracles(false);
        let (mut st, ids) = world(seed, &or);
        let rows = [
            (ids[0], Relation::Head, Sex::Male),
            (ids[1], Relation::Wife, Sex::Female),
            (ids[4], Relation::Son, Sex::Male),
        ];
        for (pid, rel, sex) in rows {
            let p = st.people.get_mut(pid).expect("p");
            (p.core.relation, p.core.sex, p.ext.home) = (Some(rel), Some(sex), Some(HOME));
        }
        for pid in &ids {
            let p = st.people.get_mut(*pid).expect("p");
            p.econ.wallet.cash = Money(0);
            // Nobody dies of age in these tests.
            p.core.dies = st.now.saturating_add(Span::saturating_years(50));
        }
        (st, or, ids)
    }

    fn cash(st: &WorldState, p: PersonId) -> i64 {
        st.people.get(p).expect("p").econ.wallet.cash.0
    }

    fn pay_in(st: &mut WorldState, p: PersonId, n: i64) {
        st.people.get_mut(p).expect("p").econ.wallet.cash = Money(n);
    }

    fn total(st: &WorldState) -> i64 {
        st.people
            .iter()
            .map(|(_, p)| p.econ.wallet.cash.0)
            .sum::<i64>()
            + st.accounts.cash.values().map(|m| m.0).sum::<i64>()
            + st.accounts.world_cash
    }

    fn owe(
        st: &mut WorldState,
        debtor: PersonId,
        creditor: PersonId,
        amount: u32,
        made: i64,
        witnesses: Vec<PersonId>,
    ) -> ObligationId {
        let due = st.now.minute().0 + 10_000;
        st.obligations
            .add(NewObligation {
                kind: ObligationKind::Debt,
                debtor,
                creditor,
                what: Owed::Cash,
                amount,
                due,
                made,
                witnesses,
                terms: Vec::new(),
            })
            .expect("debt")
    }

    fn kill(
        st: &mut WorldState,
        or: &WorldOracles,
        who: &[PersonId],
        at: Instant,
    ) -> Vec<SimEvent> {
        let rows: Vec<(PersonId, String)> = who.iter().map(|p| (*p, "fall".to_string())).collect();
        apply_deaths(st, or, &rows, at)
    }

    fn moods(rows: &[SimEvent], who: PersonId) -> Vec<(i32, i32, i32)> {
        rows.iter()
            .filter_map(|e| match e {
                SimEvent::Mind(MindEvent::MoodChanged(m)) if m.pid == who => {
                    Some((m.dp, m.da, m.dstress))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_widow_inherits_after_the_debts() {
        let (mut st, or, ids) = family(31);
        let (man, wife, lender, debtor) = (ids[0], ids[1], ids[2], ids[3]);
        pay_in(&mut st, man, 5000);
        pay_in(&mut st, debtor, 30);
        let debt = owe(&mut st, man, lender, 100, 1, Vec::new());
        let claim = owe(&mut st, debtor, man, 30, 2, Vec::new());
        let before = total(&st);
        let at = st.now;
        kill(&mut st, &or, &[man], at);
        assert_eq!(
            (cash(&st, man), cash(&st, wife), cash(&st, lender)),
            (0, 4900, 100)
        );
        assert_eq!(total(&st), before);
        assert_eq!(
            st.obligations.get(debt).expect("debt").state,
            ObligationState::Done
        );
        assert_eq!(st.obligations.get(claim).expect("claim").creditor, wife);
        let dead = st.people.get(man).expect("p");
        assert!(
            dead.econ.job.is_none() && dead.econ.home.is_none() && dead.econ.stock.0.is_empty(),
            "{:?}",
            dead.econ
        );
        let fx = st.obligations.pay(claim, 30).expect("pay");
        apply_effects(&mut st, &or, &fx, None, at).expect("paid");
        assert_eq!(cash(&st, wife), 4930);
        // She heads the household now, and the son is still her son.
        let (w, son) = (
            &st.people.get(wife).expect("p").core,
            &st.people.get(ids[4]).expect("p").core,
        );
        assert_eq!(
            (w.relation, w.head, w.succeeded),
            (Some(Relation::Head), None, Some(man))
        );
        assert_eq!((son.relation, son.head), (Some(Relation::Son), Some(wife)));
        assert_eq!(crate::household::purse_head(&st, ids[4]), Some(wife));
    }

    #[test]
    fn an_estate_too_small_pays_the_oldest_first() {
        let (mut st, or, ids) = family(32);
        pay_in(&mut st, ids[0], 60);
        let first = owe(&mut st, ids[0], ids[2], 50, 1, Vec::new());
        let second = owe(&mut st, ids[0], ids[3], 100, 2, Vec::new());
        let at = st.now;
        kill(&mut st, &or, &[ids[0]], at);
        assert_eq!(
            (cash(&st, ids[1]), cash(&st, ids[2]), cash(&st, ids[3])),
            (0, 50, 10)
        );
        let state = |id| st.obligations.get(id).expect("debt").state;
        assert_eq!(
            (state(first), state(second)),
            (ObligationState::Done, ObligationState::Forgiven)
        );
        let late = at.saturating_add(Span::std_days(30));
        assert!(
            break_overdue(&mut st, &or, late).is_empty(),
            "a dead man breaks no word"
        );
    }

    /// The field and the money of the last parent are divided among the children, and what was owed for his work is still owed.
    #[test]
    fn children_share_what_is_left_and_the_hirer_still_owes() {
        let (mut st, or, ids) = family(42);
        let (man, wife, son, daughter) = (ids[0], ids[1], ids[4], ids[2]);
        let p = st.people.get_mut(daughter).expect("p");
        (p.core.relation, p.core.sex) = (Some(Relation::Daughter), Some(Sex::Female));
        (p.core.head, p.ext.home, p.core.father) = (Some(man), Some(HOME), Some(man));
        for pid in [son, daughter] {
            st.people.get_mut(pid).expect("p").econ.job = None;
        }
        pay_in(&mut st, man, 301);
        crate::holdings::enter(&mut st, site_a(), ("farmer", false), man, 2.0);
        let job = st.people.get_mut(man).and_then(|p| p.econ.job.as_mut());
        job.expect("he works").owed_s = 5000.0;
        let at = st.now;
        kill(&mut st, &or, &[wife], at);
        kill(&mut st, &or, &[man], at);
        assert_eq!(cash(&st, son) + cash(&st, daughter), 301);
        assert!((cash(&st, son) - cash(&st, daughter)).abs() == 1);
        for child in [son, daughter] {
            assert_eq!(crate::holdings::held(&st, child), 1.0);
        }
        let owed: f64 = st
            .people
            .iter()
            .filter(|(_, p)| p.core.alive)
            .filter_map(|(_, p)| p.econ.job.as_ref())
            .map(|j| j.owed_s)
            .sum();
        assert_eq!(owed, 5000.0);
    }

    #[test]
    fn without_kin_the_state_inherits() {
        for polity in [Some(PolityId(9)), None] {
            let (mut st, or, ids) = family(33);
            st.sites.get_mut(site_b()).expect("site").polity = polity;
            pay_in(&mut st, ids[5], 70);
            let (before, world) = (total(&st), st.accounts.world_cash);
            let at = st.now;
            kill(&mut st, &or, &[ids[5]], at);
            match polity {
                Some(p) => assert_eq!(st.accounts.balance(Party::Polity(p)), Money(70)),
                None => assert_eq!(st.accounts.world_cash, world + 70),
            }
            assert_eq!(total(&st), before);
        }
    }

    #[test]
    fn a_sword_passes_once() {
        let (mut st, or, ids) = family(34);
        let (man, wife) = (ids[0], ids[1]);
        let sword = GoodId::new("sword").expect("good");
        st.people
            .get_mut(man)
            .expect("p")
            .econ
            .stock
            .0
            .insert(sword.clone(), 1);
        crate::gear::materialize_items(&mut st, man);
        let swords = |st: &WorldState| {
            st.items
                .iter()
                .filter(|i| i.spec.as_str() == "sword")
                .map(|i| i.id)
                .collect::<Vec<_>>()
        };
        let had = swords(&st);
        assert_eq!(had.len(), 1);
        let at = st.now;
        kill(&mut st, &or, &[man], at);
        crate::gear::sync(&mut st);
        assert_eq!(swords(&st), had);
        let it = st.items.get(had[0]).expect("sword");
        assert_eq!(
            it.at,
            ItemAt::Person {
                slot: PersonSlot::Bag,
                holder: ActorId::Person(wife)
            }
        );
        assert_eq!(it.owner, Some(ActorId::Person(wife)));
        assert_eq!(st.people.get(wife).expect("p").econ.stock.count(&sword), 1);
    }

    #[test]
    fn they_die_together() {
        let (mut st, or, ids) = family(35);
        let (man, wife, son) = (ids[0], ids[1], ids[4]);
        pay_in(&mut st, man, 300);
        pay_in(&mut st, wife, 40);
        let at = st.now;
        kill(&mut st, &or, &[man, wife], at);
        assert_eq!(
            (cash(&st, man), cash(&st, wife), cash(&st, son)),
            (0, 0, 340)
        );
        let c = &st.people.get(son).expect("p").core;
        assert_eq!((c.relation, c.succeeded), (Some(Relation::Head), Some(man)));
    }

    /// A brother who followed the father has the others as brothers, under his roof.
    #[test]
    fn the_household_stays_together_under_a_son() {
        let (mut st, or, ids) = family(36);
        let (man, eldest, young) = (ids[0], ids[2], ids[4]);
        let mother = ids[1];
        for (pid, rel) in [(eldest, Relation::Son), (mother, Relation::Mother)] {
            let p = st.people.get_mut(pid).expect("p");
            (p.core.relation, p.ext.home) = (Some(rel), Some(HOME));
        }
        let at = st.now;
        // The grown son and not the older mother: the eldest of working age is she.
        kill(&mut st, &or, &[mother], at);
        kill(&mut st, &or, &[man], at);
        let core = |p: PersonId| &st.people.get(p).expect("p").core;
        assert_eq!(core(eldest).relation, Some(Relation::Head));
        assert_eq!(
            (core(young).relation, core(young).head, core(young).lives_in),
            (Some(Relation::Brother), Some(eldest), true)
        );
        assert_eq!(
            word(Relation::Mother, Relation::Son, Some(Sex::Male)),
            Relation::Grandson
        );
        assert_eq!(
            word(Relation::Daughter, Relation::Mother, None),
            Relation::Grandmother
        );
        assert_eq!(
            word(Relation::Son, Relation::Wife, Some(Sex::Female)),
            Relation::Mother
        );
    }

    #[test]
    fn a_death_in_the_room() {
        let (mut st, or, ids) = family(37);
        let (man, wife) = (ids[0], ids[1]);
        // Noon by the clock of the site.
        let at = Instant::at_minute(10_760);
        for pid in [man, wife] {
            st.whereabouts
                .relocate(ActorId::Person(pid), HOME, None, st.now);
        }
        st.ties
            .insert(wife, man, Tie::new(75, 75, st.now.minute().0));
        for pid in [ids[2], ids[3], ids[4]] {
            st.people.get_mut(pid).expect("p").core.site = site_b();
        }
        let rows = kill(&mut st, &or, &[man], at);
        let b = st
            .knowledge
            .belief(ActorId::Person(wife), &death_fact(man).expect("fact"), at)
            .expect("she knows");
        assert_eq!((b.record.source, b.record.t), (MemorySource::Seen, at));
        assert_eq!(moods(&rows, wife), [(-160, -80, 80)]);
        let memory = rows.iter().find_map(|e| match e {
            SimEvent::Mind(MindEvent::Memory(m)) if m.pid == wife => Some(m.ev.clone()),
            _ => None,
        });
        let memory = memory.expect("a memory");
        assert_eq!(
            (memory.kind, memory.who, i64::from(memory.weight)),
            (vkey("death"), Some(man), 9)
        );
        assert!(st.open_deaths.is_empty(), "{:?}", st.open_deaths);
    }

    #[test]
    fn news_by_midnight() {
        let (mut st, or, ids) = family(38);
        let (man, wife, neighbour, elsewhere) = (ids[0], ids[1], ids[2], ids[5]);
        let m = st.now.minute().0;
        st.whereabouts
            .relocate(ActorId::Person(man), PlaceId(901), None, st.now);
        st.whereabouts
            .relocate(ActorId::Person(wife), HOME, None, st.now);
        st.ties.insert(wife, man, Tie::new(75, 75, m));
        st.ties.insert(neighbour, man, Tie::new(10, 20, m));
        let at = st.now;
        let fact = death_fact(man).expect("fact");
        assert!(moods(&kill(&mut st, &or, &[man], at), wife).is_empty());
        let knows = |st: &WorldState, p: PersonId, t: Instant| {
            st.knowledge
                .belief(ActorId::Person(p), &fact, t)
                .map(|b| b.record.source)
        };
        assert_eq!(
            (knows(&st, wife, at), knows(&st, neighbour, at)),
            (None, None)
        );
        let night = at.saturating_add(Span::hours(10));
        let rows = news_due(&mut st, &or, site_a(), night);
        assert_eq!(
            (knows(&st, wife, night), knows(&st, neighbour, night)),
            (Some(MemorySource::Seen), Some(MemorySource::Heard))
        );
        assert_eq!(knows(&st, elsewhere, night), None);
        assert_eq!(moods(&rows, wife), [(-160, -80, 80)]);
        assert_eq!(moods(&rows, neighbour), [(-20, -10, 10)]);
        assert!(st.open_deaths.is_empty());
        assert!(
            news_due(&mut st, &or, site_a(), night).is_empty(),
            "told once"
        );
    }

    /// What a man who dies in a scene has on him stays on him until it is over; his heir owns it at once.
    #[test]
    fn the_goods_wait_for_the_scene() {
        let (mut st, or, ids) = family(39);
        let (man, wife) = (ids[0], ids[1]);
        let knife = GoodId::new("knife").expect("good");
        crate::tests::empty_handed(&mut st, man);
        st.people
            .get_mut(man)
            .expect("p")
            .econ
            .stock
            .0
            .insert(knife.clone(), 1);
        crate::gear::materialize_items(&mut st, man);
        let at = st.now;
        let p = st.people.get_mut(man).expect("p");
        (p.scene_held, p.held_since) = (Some(we_core::id::SceneId(4)), Some(at));
        kill(&mut st, &or, &[man], at);
        let at_man = |st: &WorldState| {
            st.items
                .on(ActorId::Person(man))
                .iter()
                .map(|i| (i.id, i.owner))
                .collect::<Vec<_>>()
        };
        let on = at_man(&st);
        assert_eq!(on.len(), 1);
        assert_eq!(on[0].1, Some(ActorId::Person(wife)));
        assert!(
            hand_over(&mut st, &or, man, at).is_empty(),
            "the scene goes on"
        );
        let p = st.people.get_mut(man).expect("p");
        (p.scene_held, p.held_since) = (None, None);
        assert!(!hand_over(&mut st, &or, man, at).is_empty());
        assert!(at_man(&st).is_empty());
        assert_eq!(
            st.items.get(on[0].0).and_then(|i| i.at.holder_actor()),
            Some(ActorId::Person(wife))
        );
        assert!(st.open_deaths.get(&man).is_none_or(|d| !d.goods));
    }

    #[test]
    fn a_debt_between_two_towns_breaks_once() {
        for (paid, trust, grudge) in [(0, -12, 10), (50, -6, 5)] {
            let (mut st, or, ids) = family(40);
            let (debtor, creditor, witness) = (ids[5], ids[2], ids[3]);
            pay_in(&mut st, debtor, 100);
            let id = owe(&mut st, debtor, creditor, 100, 1, vec![witness]);
            if paid > 0 {
                let fx = st.obligations.pay(id, paid).expect("pay");
                let at = st.now;
                apply_effects(&mut st, &or, &fx, None, at).expect("paid");
            }
            let late = st.now.saturating_add(Span::minutes(10_001));
            let mut rows = break_overdue(&mut st, &or, late);
            rows.extend(break_overdue(&mut st, &or, late));
            assert_eq!(
                rows.iter()
                    .filter(|e| matches!(e, SimEvent::ObligationBroken { .. }))
                    .count(),
                1
            );
            let changes: Vec<TieChange> = rows
                .iter()
                .filter_map(|e| match e {
                    SimEvent::Mind(MindEvent::TieChanged(t)) => {
                        assert_eq!(t.cause, "not_repaid");
                        Some(t.change)
                    }
                    _ => None,
                })
                .collect();
            let of = |a: PersonId, axis: TieAxis| {
                changes
                    .iter()
                    .find(|c| (c.a, c.b, c.axis) == (a, debtor, axis))
                    .map(|c| c.delta)
            };
            assert_eq!(
                (of(creditor, TieAxis::Trust), of(creditor, TieAxis::Grudge)),
                (Some(trust), Some(grudge))
            );
            if paid == 0 {
                assert_eq!(
                    (of(witness, TieAxis::Respect), of(witness, TieAxis::Trust)),
                    (Some(-4), Some(-3))
                );
            }
            // It can still be repaid.
            let fx = st.obligations.pay(id, 100 - paid).expect("pay late");
            apply_effects(&mut st, &or, &fx, None, late).expect("paid");
            assert_eq!(
                st.obligations.get(id).expect("debt").state,
                ObligationState::Done
            );
            assert_eq!(cash(&st, creditor), 100);
        }
    }

    #[test]
    fn the_family_eats_after_the_father_dies() {
        let (mut st, or, ids) = family(41);
        let (man, wife, son) = (ids[0], ids[1], ids[4]);
        st.set_site_lod(site_a(), we_core::sched::Lod::Background)
            .expect("site");
        pay_in(&mut st, man, 50_000);
        // One dwelling, and nobody else earns.
        let address = st.people.get(man).expect("p").ext.address;
        for pid in [man, wife, son] {
            let p = st.people.get_mut(pid).expect("p");
            p.ext.address = address;
            p.econ.stock.0.clear();
            if pid != man {
                p.econ.job = None;
            }
        }
        let start = st.now;
        st.people.get_mut(man).expect("p").core.dies = start.saturating_add(Span::std_days(1));
        let rows = crate::daily::advance(
            &mut st,
            &or,
            &mut crate::action::NoExecutor,
            start.saturating_add(Span::std_days(10)),
        )
        .expect("ten days");
        assert!(!st.people.get(man).expect("p").core.alive);
        for pid in [wife, son] {
            assert_eq!(st.people.get(pid).expect("p").ext.address, address);
            let meals: Vec<u32> = rows
                .iter()
                .filter_map(|e| match e {
                    SimEvent::Background { who, meals, .. } if *who == pid => Some(*meals),
                    _ => None,
                })
                .collect();
            assert!(
                meals.len() >= 9 && meals.iter().all(|m| *m > 0),
                "{pid:?}: {meals:?}"
            );
        }
        assert_eq!(crate::household::purse_head(&st, son), Some(wife));
    }
}
