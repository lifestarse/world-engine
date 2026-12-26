//! Polity bridge (w1 3.22, 3.23, 8.10): country state per site, war, muster, draft, squads, stance.
//! Pure rules of sides and musters live in we-society; this module bridges them to persons.
use crate::det::{stream, D_LAW};
use crate::events::SimEvent;
use crate::law::Drafted;
use crate::life::apply_deaths;
use crate::oracles::{PolityUnavailable, WorldOracles};
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::keys::PolityId;
use we_contracts::scales::Sex;
use we_contracts::world_acts::LevyWay;
use we_core::id::{ActorId, PersonId, SiteId};
use we_core::time::{Instant, LocalDay};
use we_mind::agency::queue::WhereLabel;

/// Soldiers per unit (w1 test 28, muster.UNIT_SIZE).
pub const UNIT_SIZE: usize = 10;
/// Soldiers per company (muster.COMPANY).
pub const COMPANY: usize = 100;
/// Kept muster notices per world (w1 7.20: the list no longer grows without bound).
pub const KEEP_MUSTERS: usize = 64;

/// Rank inside a levy (w1 2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rank {
    Private,
    Sergeant,
    Captain,
}

/// Squad membership of a drafted person (w1 2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SquadMembership {
    pub unit: String,
    pub rank: Rank,
    pub leader: PersonId,
    pub enemy: PolityId,
    pub kit: bool,
}

/// What a site knows about its country today (w1 3.22.2 `polity`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolityNow {
    pub year: i64,
    pub polity: PolityId,
    pub wars: BTreeSet<PolityId>,
    pub allies: BTreeSet<PolityId>,
    pub army: u64,
    pub conscription: LevyWay,
    /// The guards of this settlement (`PolityOracle::site_guard`).
    pub guard: u32,
    /// First local day each open war was seen.
    pub since: BTreeMap<PolityId, LocalDay>,
}

/// \[NEW\] The years in which the facts of a site's country are missing (`SiteState.polity_lost`): a long
/// skip asks once per year, and the log keeps every gap once, so the site remembers when it began.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolityLost {
    pub polity: PolityId,
    /// The first timeline year without facts.
    pub from: i64,
    pub why: String,
}

/// One muster notice (w1 3.22.2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MusterNotice {
    pub day: LocalDay,
    pub enemy: PolityId,
    pub site: SiteId,
    pub size: u32,
    pub people_n: u32,
    pub way: LevyWay,
}

/// War tally from skirmishes (w1 3.22.3).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct WarTally {
    /// Score in millionths (integer: no float drift in the snapshot).
    pub score_ppm: i64,
    pub losses: BTreeMap<PolityId, u64>,
}

/// Conscription law of we-society for a contract levy way.
pub fn conscription_of(way: LevyWay) -> we_society::culture::Conscription {
    use we_society::culture::Conscription;
    match way {
        LevyWay::Levy => Conscription::Levy,
        LevyWay::Feudal => Conscription::Feudal,
        LevyWay::Standing => Conscription::Standing,
    }
}

/// The levy rule of a conscription law from the default culture pack (w1 3.22.2 `LEVY`,
/// `we_society::muster::levy_rule`).
pub fn levy_rule_of(way: LevyWay) -> we_society::culture::LevyRule {
    we_society::muster::levy_rule(conscription_of(way), None, we_society::culture::CulturePack::default_pack())
}

/// Conscription rule as (single sex or None for any, lowest age, highest age) in years.
pub fn levy_rule(way: LevyWay) -> (Option<Sex>, f64, f64) {
    let r = levy_rule_of(way);
    let sex = if r.sex.len() == 1 { r.sex.first().copied() } else { None };
    (sex, f64::from(r.age.0), f64::from(r.age.1))
}

/// Proportional muster size (w1 3.22.2, `we_society::muster::muster_size`):
/// floor(army * settlement population / country population).
pub fn muster_size(army: u64, site_pop: u64, country_pop: u64) -> u32 {
    if country_pop == 0 {
        return 0;
    }
    we_society::muster::muster_size(army as f64, site_pop, country_pop as f64)
}

/// Daily refresh of one site (w1 3.22.2): reads the country, notices new and ended wars, posts
/// muster notices, drafts the eligible, demobilises when a war ends \[NEW\] (w1 8.10, bug 7.20). The first
/// refresh of a timeline year also reads who owns the site in that year (`change_owner`), at every level of
/// detail: a dead country has no facts, so its site would never hear of the end of its wars.
///
/// \[NEW\] Without facts of the country the site keeps what it last knew of it, its wars included, and the
/// missing years are two gaps (`lose_facts`, `end_loss`).
pub fn refresh(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let year = at.year();
    let Some(s) = st.sites.get(site) else { return out };
    if s.polity_now.as_ref().map(|n| n.year) != Some(year) {
        match or.polity.as_ref().map(|p| p.site_polity(site, year)) {
            Some(Ok(Some(owner))) => out.extend(change_owner(st, site, owner, at)),
            // Nobody knows the owner of the year: the site keeps its country.
            None | Some(Ok(None)) => {}
            Some(Err(why)) => out.extend(st.gap("sim.polity.owner_unavailable", format!("{site:?}: {why}"))),
        }
    }
    let Some(s) = st.sites.get(site) else { return out };
    let Some(polity) = s.polity else { return out };
    let site_pop = s.population;
    let facts = match or.polity_facts(polity, year) {
        Ok(f) => f,
        Err(why) => {
            out.extend(lose_facts(st, site, polity, year, why.to_string()));
            return out;
        }
    };
    out.extend(end_loss(st, site, year));
    let old = st.sites.get(site).and_then(|s| s.polity_now.clone());
    let guard = match or.polity.as_ref().ok_or(PolityUnavailable::NoOracle).and_then(|p| p.site_guard(site, year)) {
        Ok(n) => u32::try_from(n).unwrap_or(u32::MAX),
        Err(why) => {
            out.extend(st.gap("sim.polity.guard_unavailable", format!("{site:?}: {why}")));
            old.as_ref().map_or(0, |o| o.guard)
        }
    };
    let old_wars: BTreeSet<PolityId> = old.as_ref().map(|o| o.wars.clone()).unwrap_or_default();
    let mut since: BTreeMap<PolityId, LocalDay> = old.map(|o| o.since).unwrap_or_default();
    since.retain(|e, _| facts.wars.contains(e));
    let new_wars: Vec<PolityId> = facts.wars.iter().copied().filter(|e| !old_wars.contains(e)).collect();
    let ended: Vec<PolityId> = old_wars.iter().copied().filter(|e| !facts.wars.contains(e)).collect();
    for e in &new_wars {
        since.entry(*e).or_insert(day);
        out.push(SimEvent::WarDeclared { site, enemy: *e });
    }
    if let Some(first) = new_wars.first().copied() {
        let rule = levy_rule_of(facts.conscription);
        let mut drafted = 0u32;
        let ids = st.residents(site);
        for pid in ids {
            if st.society.drafted.contains_key(&pid) {
                continue;
            }
            let Some(p) = st.people.get(pid) else { continue };
            let age = p.core.age_years(at);
            if p.core.sex.is_some_and(|x| we_society::muster::draft_eligible(&rule, x, age)) {
                st.society.drafted.insert(pid, Drafted { day, enemy: first });
                drafted += 1;
                out.push(SimEvent::Drafted { who: pid, enemy: first });
            }
        }
        let size = muster_size(facts.army, site_pop, facts.population);
        for e in &new_wars {
            st.society.musters.push(MusterNotice { day, enemy: *e, site, size, people_n: drafted, way: facts.conscription });
            out.push(SimEvent::Mustered { site, enemy: *e, size });
        }
        let extra = st.society.musters.len().saturating_sub(KEEP_MUSTERS);
        if extra > 0 {
            st.society.musters.drain(0..extra);
        }
    }
    for e in ended {
        out.push(end_war(st, site, e, at));
    }
    if let Some(s) = st.sites.get_mut(site) {
        if facts.law.is_some() {
            s.law_code = facts.law;
        }
        if facts.land.is_some() {
            s.land_law = facts.land;
        }
        s.polity_now = Some(PolityNow { year, polity, wars: facts.wars, allies: facts.allies, army: facts.army, conscription: facts.conscription, guard, since });
    }
    out
}

/// The facts of the site's country are missing in `year`: one gap with the year and the reason when that
/// begins, or when the country or the reason changes, and nothing for the days and years after it.
fn lose_facts(st: &mut WorldState, site: SiteId, polity: PolityId, year: i64, why: String) -> Vec<SimEvent> {
    let lost = st.sites.get(site).and_then(|s| s.polity_lost.as_ref());
    if lost.is_some_and(|l| l.polity == polity && l.why == why) {
        return Vec::new();
    }
    let mut out: Vec<SimEvent> = end_loss(st, site, year).into_iter().collect();
    out.extend(st.gap("sim.polity.unavailable", format!("{polity:?} from {year}: {why}")));
    if let Some(s) = st.sites.get_mut(site) {
        s.polity_lost = Some(PolityLost { polity, from: year, why });
    }
    out
}

/// A loss of a site's country ends in `year`, the first year with facts again or the one in which the country or the
/// reason changed (`lose_facts`): one gap with the range, `year` excluded.
fn end_loss(st: &mut WorldState, site: SiteId, year: i64) -> Option<SimEvent> {
    let lost = st.sites.get_mut(site)?.polity_lost.take()?;
    st.gap("sim.polity.years_unavailable", format!("{site:?}:{:?}:{}..{year}", lost.polity, lost.from))
}

/// The war of a site against `enemy` is over (w1 8.10): its soldiers from this site come home.
fn end_war(st: &mut WorldState, site: SiteId, enemy: PolityId, at: Instant) -> SimEvent {
    let back: Vec<PersonId> = st.society.drafted.iter().filter(|(_, d)| d.enemy == enemy).map(|(p, _)| *p).collect();
    for pid in back {
        let home = st.people.get(pid).map(|p| p.core.site);
        if home != Some(site) {
            continue;
        }
        st.society.drafted.remove(&pid);
        if let Some(p) = st.people.get_mut(pid) {
            p.ext.squad = None;
            p.plan.where_ = WhereLabel::Home;
            p.plan.goal = None;
        }
        // A soldier is fed and sleeps off screen at any level of detail (`daily`), so the needs
        // go along with the clock.
        crate::daily::pass_off_screen(st, pid, at);
    }
    SimEvent::WarEnded { site, enemy }
}

/// \[NEW\] (goldens:G6) The yearly polity step of a site in a long skip (ARCHITECTURE.md 7.2, the
/// Statistical tier, `daily::statistical_year`), called once per site and timeline year at the last local
/// midnight `at` of that year, after the natural deaths up to `at` (`life::settle_deaths_at`): the
/// `refresh` of that year, which also reads its owner, then the war casualties of the `days` days that end
/// at `at`.
pub(crate) fn refresh_year(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, days: u32) -> Vec<SimEvent> {
    let mut out = refresh(st, or, site, day, at);
    let lost = casualties_of_year(st, or, site, at.year(), days);
    for (pid, _) in &lost {
        // the clock and the needs of the fallen stop at the death, like those of everyone who dies off screen
        crate::daily::pass_off_screen(st, *pid, at);
    }
    out.extend(apply_deaths(st, &lost, at));
    out
}

/// The site belongs to `owner` from now on; nothing happens when it already does. The wars of the old
/// country end here with it, also one the new country fights against the same enemy: that is a war of its
/// own, which the `refresh` that called this declares, dates and musters for. Without this the soldiers of a dead
/// country would stay drafted, at worst against the country they now live in.
fn change_owner(st: &mut WorldState, site: SiteId, owner: PolityId, at: Instant) -> Vec<SimEvent> {
    let Some(s) = st.sites.get_mut(site) else { return Vec::new() };
    if s.polity == Some(owner) {
        return Vec::new();
    }
    s.polity = Some(owner);
    let wars = s.polity_now.take().map(|old| old.wars).unwrap_or_default();
    wars.into_iter().map(|e| end_war(st, site, e, at)).collect()
}

/// Share of the soldiers lost in `days` days at a daily loss of `p_day`: 1 - (1 - p_day)^days.
fn loss_over(p_day: f64, days: u32) -> f64 {
    if !(p_day > 0.0) || days == 0 {
        return 0.0;
    }
    if p_day >= 1.0 {
        return 1.0;
    }
    -we_core::math::exp_m1(f64::from(days) * we_core::math::ln_1p(-p_day))
}

/// \[NEW\] War casualties of `days` days of a timeline year among the drafted of a site: one keyed roll
/// per soldier and year. Unlike `casualties` it does not ask for a squad: the step stands at the end of
/// its days, so who is drafted in it has served in them. Squads form on the first simulated day
/// (`enlist`).
fn casualties_of_year(st: &WorldState, or: &WorldOracles, site: SiteId, year: i64, days: u32) -> Vec<(PersonId, String)> {
    let p = loss_over(or.cfg.war_loss_per_day, days);
    let s = stream(st.seed, D_LAW).sub("war_loss_year").sub(year);
    st.society
        .drafted
        .keys()
        .copied()
        .filter(|pid| st.people.get(*pid).is_some_and(|x| x.core.alive && x.core.site == site))
        .filter(|pid| s.unit(*pid) < p)
        .map(|pid| (pid, "war".to_string()))
        .collect()
}

/// War casualties among the drafted of a site \[NEW\] (w1 8.10): one keyed roll per soldier and day.
pub fn casualties(st: &WorldState, or: &WorldOracles, site: SiteId, day: LocalDay) -> Vec<(PersonId, String)> {
    let p_day = or.cfg.war_loss_per_day;
    if !(p_day > 0.0) {
        return Vec::new();
    }
    let s = stream(st.seed, D_LAW).sub("war_loss").sub(day);
    st.society
        .drafted
        .keys()
        .copied()
        .filter(|pid| st.people.get(*pid).is_some_and(|p| p.core.alive && p.core.site == site && p.ext.squad.is_some()))
        .filter(|pid| s.unit(*pid) < p_day)
        .map(|pid| (pid, "war".to_string()))
        .collect()
}

/// Muster gear strings to things (w1 3.22.5): "<metal>:<kind>" -> kind; "armour" -> mail + helmet;
/// a one-grip weapon without a listed shield adds one round shield; unknown names are kept.
pub fn things_of(gear: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for g in gear {
        let kind = g.rsplit(':').next().unwrap_or(g.as_str());
        if kind == "armour" || kind == "armor" {
            out.push("mail".to_string());
            out.push("helmet".to_string());
        } else {
            out.push(kind.to_string());
        }
    }
    let one_grip = out.iter().any(|k| crate::gear::spec(k).is_some_and(|s| s.weapon && s.grips == 1));
    let shield = out.iter().any(|k| k.starts_with("shield") || k == "buckler");
    if one_grip && !shield {
        out.push("shield_round".to_string());
    }
    out
}

/// Squad rank from a we-society rank (w1 3.22.4: Hundred and above = Captain, Ten = Sergeant).
pub fn rank_of(r: we_society::culture::Rank) -> Rank {
    use we_society::culture::Rank as R;
    match r {
        R::Private => Rank::Private,
        R::Ten => Rank::Sergeant,
        _ => Rank::Captain,
    }
}

/// Forms squads from the drafted of a site (w1 3.22.4): units of ten in id order, the oldest of a
/// unit is its boss, the oldest boss leads; Captain needs half a company.
pub fn enlist(st: &mut WorldState, site: SiteId, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let mut groups: BTreeMap<PolityId, Vec<PersonId>> = BTreeMap::new();
    for (pid, d) in &st.society.drafted {
        if st.people.get(*pid).is_some_and(|p| p.core.alive && p.core.site == site) {
            groups.entry(d.enemy).or_default().push(*pid);
        }
    }
    for (enemy, pids) in groups {
        if pids.iter().all(|p| st.people.get(*p).is_some_and(|x| x.ext.squad.is_some())) {
            continue;
        }
        // Ages in years at the enlistment instant; `we_society::muster::enlist` cuts tens in id order,
        // the oldest of a ten is its boss and the oldest boss leads (Hundred when n >= COMPANY / 2).
        let drafted: Vec<(ActorId, f64)> = pids.iter().map(|p| (ActorId::Person(*p), st.people.get(*p).map(|x| x.core.age_years(at)).unwrap_or(0.0))).collect();
        // Kit (w1 3.22.4): the gear rows of the site's muster of len(pids), soldier i (in id order)
        // gets row i; no muster model (no country facts) or no row -> gap and no kit
        // (integration v2, spec-world:WSPEC-08: a hard-coded spear used to stand in for it).
        let kits = muster_gear(st, site, pids.len());
        if kits.is_none() {
            out.extend(st.gap("sim.polity.no_muster", format!("{site:?}:{}", enemy.0)));
        }
        let mut sorted = pids.clone();
        sorted.sort();
        let kit_of = |pid: PersonId| -> Option<Vec<String>> {
            let i = sorted.iter().position(|p| *p == pid)?;
            kits.as_ref()?.get(i).cloned()
        };
        let mut rows: Vec<(PersonId, SquadMembership, Option<Vec<String>>)> = Vec::new();
        for slot in we_society::muster::enlist(&drafted) {
            let (Some(pid), Some(leader)) = (slot.who.person(), slot.leader.person()) else { continue };
            let kit = kit_of(pid);
            rows.push((pid, SquadMembership { unit: format!("{}:{}", enemy.0, slot.unit), rank: rank_of(slot.rank), leader, enemy, kit: kit.is_some() }, kit));
        }
        for (pid, m, kit) in rows {
            let Some(p) = st.people.get_mut(pid) else { continue };
            if p.ext.squad.is_some() {
                continue;
            }
            for thing in things_of(kit.as_deref().unwrap_or(&[])) {
                if let Ok(g) = we_contracts::keys::GoodId::new(thing) {
                    *p.econ.stock.0.entry(g).or_insert(0) += 1;
                }
            }
            p.plan.where_ = WhereLabel::Squad;
            p.plan.goal = None;
            out.push(SimEvent::Enlisted { who: pid, unit: m.unit.clone(), rank: m.rank });
            p.ext.squad = Some(m);
        }
    }
    out
}

/// The gear rows of the muster of `n` soldiers of a site (w1 3.22.2 `muster_of(n)`): the
/// we-society muster generator on the site's population, tech and conscription law (default
/// culture pack), in recruit order. None without the site's country facts.
pub fn muster_gear(st: &WorldState, site: SiteId, n: usize) -> Option<Vec<Vec<String>>> {
    let s = st.sites.get(site)?;
    let way = s.polity_now.as_ref()?.conscription;
    let sn = crate::guests::settlement_no(site);
    let ms = we_society::muster::MusterSettlement { id: sn, population: s.population, urban: s.urban.then_some(s.population), size_tier: None, capital: false, iron_price: None };
    let size = u32::try_from(n).unwrap_or(u32::MAX);
    let m = we_society::muster::muster(conscription_of(way), None, &ms, st.seed.0, size, s.tech, we_society::culture::CulturePack::default_pack());
    Some(m.people.into_iter().map(|r| r.gear).collect())
}

/// Stance between two persons (w1 3.23).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stance {
    Own,
    Enemy,
    Stranger,
    Unknown,
}

/// Allegiance of a person (w1 3.23).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Allegiance {
    pub site: Option<SiteId>,
    pub polity: Option<PolityId>,
    pub unit: Option<String>,
    pub rank: Option<Rank>,
    pub leader: Option<PersonId>,
    pub squad_enemy: Option<PolityId>,
    pub wars: BTreeSet<PolityId>,
    pub allies: BTreeSet<PolityId>,
}

/// Allegiance from the person's site and squad (or muster card).
pub fn allegiance(st: &WorldState, pid: PersonId) -> Allegiance {
    let Some(p) = st.people.get(pid) else { return Allegiance::default() };
    let site = st.sites.get(p.core.site);
    let now = site.and_then(|s| s.polity_now.as_ref());
    Allegiance {
        site: Some(p.core.site),
        polity: site.and_then(|s| s.polity),
        unit: p.ext.squad.as_ref().map(|s| s.unit.clone()).or_else(|| p.card.as_ref().and_then(|c| c.unit.clone())),
        rank: p.ext.squad.as_ref().map(|s| s.rank),
        leader: p.ext.squad.as_ref().map(|s| s.leader),
        squad_enemy: p.ext.squad.as_ref().map(|s| s.enemy),
        wars: now.map(|n| n.wars.clone()).unwrap_or_default(),
        allies: now.map(|n| n.allies.clone()).unwrap_or_default(),
    }
}

/// Pure stance rule, evaluated in the order of w1 3.23.
pub fn stance_between(a: &Allegiance, b: &Allegiance) -> Stance {
    if a.unit.is_some() && a.unit == b.unit {
        return Stance::Own;
    }
    let (Some(ca), Some(cb)) = (a.polity, b.polity) else { return Stance::Unknown };
    if ca != cb && (a.wars.contains(&cb) || b.wars.contains(&ca) || a.squad_enemy == Some(cb)) {
        return Stance::Enemy;
    }
    if ca == cb {
        return Stance::Own;
    }
    if a.allies.contains(&cb) || b.allies.contains(&ca) {
        return Stance::Own;
    }
    Stance::Stranger
}

/// Stance of `a` towards `b`.
pub fn stance(st: &WorldState, a: PersonId, b: PersonId) -> Stance {
    stance_between(&allegiance(st, a), &allegiance(st, b))
}

/// Default side keys of a cast (w1 3.23 `sides_for`): manual sides are kept; nothing is returned
/// unless at least two distinct sides exist (otherwise a fight would end at once).
pub fn sides_for(st: &WorldState, cast: &[PersonId], manual: &BTreeMap<PersonId, String>) -> BTreeMap<PersonId, String> {
    let mut out = BTreeMap::new();
    for pid in cast {
        if let Some(m) = manual.get(pid) {
            out.insert(*pid, m.clone());
            continue;
        }
        let a = allegiance(st, *pid);
        if let Some(u) = a.unit {
            out.insert(*pid, format!("unit:{u}"));
        } else if let Some(c) = a.polity {
            out.insert(*pid, format!("country:{}", c.0));
        }
    }
    let distinct: BTreeSet<&String> = out.values().collect();
    if distinct.len() < 2 { BTreeMap::new() } else { out }
}

/// Task of a squad member (w1 3.23 `side_task`).
pub fn side_task(st: &WorldState, pid: PersonId) -> Option<String> {
    st.people.get(pid).and_then(|p| p.ext.squad.as_ref()).map(|s| format!("war:{}", s.enemy.0))
}

/// The single distinct non-empty task, else none.
pub fn common_task(tasks: &[Option<String>]) -> Option<String> {
    let set: BTreeSet<&String> = tasks.iter().flatten().collect();
    if set.len() == 1 { set.into_iter().next().cloned() } else { None }
}

/// Adds the outcome of a skirmish to the war tally (w1 3.22.3).
pub fn apply_engagement(st: &mut WorldState, a: PolityId, b: PolityId, score_ppm: i64, losses_a: u64, losses_b: u64) {
    let (lo, hi, sign) = if a <= b { (a, b, 1) } else { (b, a, -1) };
    let t = st.society.war.entry(format!("{}-{}", lo.0, hi.0)).or_default();
    t.score_ppm += sign * score_ppm;
    *t.losses.entry(a).or_default() += losses_a;
    *t.losses.entry(b).or_default() += losses_b;
}

/// Result of a skirmish applied to a war (w1 3.22.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EngagementResult {
    pub tally: we_society::engagement::Tally,
    pub delta: we_society::engagement::WarDelta,
    /// Side key -> side id used for the tally (sorted keys, ids from 1).
    pub side_ids: BTreeMap<String, we_contracts::keys::SideId>,
}

/// Settles a skirmish through `we_society::engagement` (w1 3.22.3): sides come from the side keys
/// (as `sides_for` gives them), each side's country is the majority country of its cast
/// (`side_country`), the tally counts one outcome per person, and the war delta is added to the
/// tally of `war` (score in millionths, losses = dead + captured). None = fewer than two sides.
pub fn settle_engagement(st: &mut WorldState, sides: &BTreeMap<PersonId, String>, outcome: &we_society::engagement::EngagementOutcome, war: (PolityId, PolityId)) -> Option<EngagementResult> {
    use we_contracts::keys::{GroupId, SideId};
    use we_contracts::social::GroupSpec;
    let keys: BTreeSet<&String> = sides.values().collect();
    if keys.len() < 2 {
        return None;
    }
    let side_ids: BTreeMap<String, SideId> = keys.iter().enumerate().map(|(i, k)| ((*k).clone(), SideId(i as u64 + 1))).collect();
    let mut groups: Vec<GroupSpec> = Vec::new();
    let mut side_state: BTreeMap<SideId, PolityId> = BTreeMap::new();
    let mut armies: BTreeMap<PolityId, u64> = BTreeMap::new();
    for (key, sid) in &side_ids {
        let members: Vec<PersonId> = sides.iter().filter(|(_, k)| *k == key).map(|(p, _)| *p).collect();
        let countries: Vec<PolityId> = members.iter().filter_map(|p| allegiance(st, *p).polity).collect();
        if let Some(c) = we_society::engagement::side_country(&countries) {
            side_state.insert(*sid, c);
        }
        for p in &members {
            if let Some(now) = st.people.get(*p).and_then(|x| st.sites.get(x.core.site)).and_then(|s| s.polity_now.as_ref()) {
                armies.entry(now.polity).or_insert(now.army);
            }
        }
        let members: Vec<ActorId> = members.into_iter().map(ActorId::Person).collect();
        groups.push(GroupSpec { id: GroupId(sid.0), side: *sid, members, leader: None, deputy_chain: Vec::new(), units: Vec::new(), since_days: 0, fights: 0 });
    }
    let tally = we_society::engagement::tally(outcome, &groups);
    let delta = we_society::engagement::war_delta(&tally, &side_state, war, &armies);
    let ppm = (delta.score * 1e6).round();
    let ppm = if ppm.is_finite() { ppm as i64 } else { 0 };
    let loss = |c: PolityId| delta.army.get(&c).map_or(0, |v| v.unsigned_abs());
    apply_engagement(st, war.0, war.1, ppm, loss(war.0), loss(war.1));
    Some(EngagementResult { tally, delta, side_ids })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enlist_ranks_follow_we_society() {
        use we_society::culture::Rank as R;
        assert_eq!(rank_of(R::Private), Rank::Private);
        assert_eq!(rank_of(R::Ten), Rank::Sergeant);
        assert_eq!(rank_of(R::Hundred), Rank::Captain);
        let (_, lo, hi) = levy_rule(LevyWay::Levy);
        assert!(lo >= 10.0 && hi > lo);
    }

    /// The site takes the laws of its country from the facts; facts that do not know a law keep the
    /// one known before.
    #[test]
    fn a_refresh_brings_the_laws_of_the_country_to_the_site() {
        use we_society::culture::{LandLaw, LawCode};
        let site = crate::tests::site_a();
        let (mut st, _) = crate::tests::world(11, &WorldOracles::bare());
        st.sites.get_mut(site).expect("site").polity = Some(PolityId(7));
        let at = st.now;
        for (law, land) in [(Some(LawCode::Written), Some(LandLaw::Feudal)), (None, None)] {
            let mut t = crate::society::PolityTimeline::new();
            t.insert(
                at.year(),
                crate::oracles::PolityFacts { polity: PolityId(7), population: 10_000, army: 0, wars: BTreeSet::new(), allies: BTreeSet::new(), conscription: LevyWay::Levy, law, land, food_months: None },
            );
            t.insert_guard(at.year(), site, 0);
            let mut or = WorldOracles::bare();
            or.polity = Some(std::sync::Arc::new(t));
            refresh(&mut st, &or, site, LocalDay(0), at);
            let s = st.sites.get(site).expect("site");
            assert!(s.polity_now.is_some());
            assert_eq!((s.law_code, s.land_law), (Some(LawCode::Written), Some(LandLaw::Feudal)));
        }
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn gear_to_things() {
        // w1 3.22.5 tests.
        assert_eq!(things_of(&s(&["iron:sword", "armour"])), s(&["sword", "mail", "helmet", "shield_round"]));
        assert_eq!(things_of(&s(&["iron:bow"])), s(&["bow"]));
        assert_eq!(things_of(&s(&["bronze:whatsit"])), s(&["whatsit"]));
    }

    #[test]
    fn stance_order() {
        let c1 = PolityId(1);
        let c2 = PolityId(2);
        let base = |c: Option<PolityId>| Allegiance { polity: c, ..Allegiance::default() };
        let mut a = base(Some(c1));
        let mut b = base(Some(c2));
        assert_eq!(stance_between(&a, &b), Stance::Stranger);
        assert_eq!(stance_between(&a, &base(None)), Stance::Unknown);
        assert_eq!(stance_between(&a, &base(Some(c1))), Stance::Own);
        a.squad_enemy = Some(c2);
        assert_eq!(stance_between(&a, &b), Stance::Enemy);
        a.squad_enemy = None;
        b.wars.insert(c1);
        assert_eq!(stance_between(&a, &b), Stance::Enemy);
        b.wars.clear();
        a.allies.insert(c2);
        assert_eq!(stance_between(&a, &b), Stance::Own);
        a.unit = Some("2:0".into());
        b.unit = Some("2:0".into());
        b.wars.insert(c1);
        assert_eq!(stance_between(&a, &b), Stance::Own);
    }

    #[test]
    fn muster_is_proportional() {
        assert_eq!(muster_size(1000, 2000, 100_000), 20);
        assert_eq!(muster_size(1000, 2000, 0), 0);
        assert_eq!((UNIT_SIZE, COMPANY), (10, 100));
    }

    /// Facts of a country at war with the given ones.
    fn facts(polity: PolityId, wars: &[PolityId]) -> crate::oracles::PolityFacts {
        crate::oracles::PolityFacts { polity, population: 10_000, army: 400, wars: wars.iter().copied().collect(), allies: Default::default(), conscription: LevyWay::Levy, law: None, land: None, food_months: None }
    }

    /// Oracles whose country (of site a) is at war or at peace.
    fn country(at_war: bool) -> WorldOracles {
        let enemies = [PolityId(2)];
        let mut t = crate::society::PolityTimeline::new();
        t.insert(0, facts(PolityId(1), if at_war { &enemies[..] } else { &[] }));
        t.insert_guard(0, crate::tests::site_a(), 0);
        let mut or = crate::tests::oracles(true);
        // nobody falls: the test follows the soldiers home
        or.cfg.war_loss_per_day = 0.0;
        or.polity = Some(std::sync::Arc::new(t));
        or
    }

    /// A world at the local midnight of site a that made soldiers of two of its people.
    fn mustered() -> (WorldState, Vec<PersonId>) {
        use crate::tests::{site_a, world};
        let or = country(true);
        let (mut st, ids) = world(44, &or);
        st.sites.get_mut(site_a()).expect("a").polity = Some(PolityId(1));
        for pid in [ids[0], ids[2]] {
            st.people.get_mut(pid).expect("p").core.sex = Some(Sex::Male);
        }
        let now = st.now;
        let midnight = st.sites.get(site_a()).expect("a").clock(st.epoch).days_between(now, now + we_core::time::Span::minutes(1440)).next().expect("a midnight within a day").1;
        crate::daily::advance(&mut st, &or, &mut crate::action::NoExecutor, midnight).expect("a day in focus");
        let soldiers: Vec<PersonId> = st.society.drafted.keys().copied().collect();
        assert!(soldiers.contains(&ids[0]) && soldiers.contains(&ids[2]), "{soldiers:?}");
        assert!(soldiers.iter().all(|p| st.people.get(*p).is_some_and(|x| x.ext.squad.is_some())));
        (st, soldiers)
    }

    /// Minutes from the last meal, drink, sleep, wash and talk to the personal clock.
    fn needs(st: &WorldState, pid: PersonId) -> [i64; 5] {
        let p = st.people.get(pid).expect("p");
        [p.ext.last_meal, p.ext.last_drink, p.ext.woke, p.ext.last_wash, p.ext.last_talk].map(|m| p.plan.busy_until - m)
    }

    /// The war ends at the next local midnight. Who is discharged there was fed and slept off screen
    /// until then, on an Active site and out of focus, so nobody comes home with the hunger of the
    /// service.
    #[test]
    fn a_discharged_soldier_brings_no_hunger_home() {
        use we_core::sched::Lod;
        for lod in [Lod::Active, Lod::Background] {
            let (mut st, soldiers) = mustered();
            st.set_site_lod(crate::tests::site_a(), lod).expect("lod");
            let before: Vec<[i64; 5]> = soldiers.iter().map(|p| needs(&st, *p)).collect();
            let ev = crate::daily::advance_minutes(&mut st, &country(false), &mut crate::action::NoExecutor, 1440).expect("advance");
            assert!(ev.iter().any(|e| matches!(e, SimEvent::WarEnded { .. })), "{lod:?}: the war ends");
            assert!(st.society.drafted.is_empty(), "{lod:?}");
            let now = st.now.minute().0;
            for (pid, old) in soldiers.iter().zip(&before) {
                let p = st.people.get(*pid).expect("p");
                assert!(p.core.alive && p.ext.squad.is_none(), "{lod:?}: {pid:?}");
                assert_eq!((p.plan.where_, p.plan.busy_until), (WhereLabel::Home, now), "{lod:?}: {pid:?}");
                assert_eq!(needs(&st, *pid), *old, "{lod:?}: {pid:?} was fed and slept as a soldier");
                assert!(st.agenda.iter().any(|w| (w.0, w.1, w.2) == (st.now, crate::state::PHASE_WAKE, pid.0)), "{lod:?}: {pid:?} wakes at the clock");
            }
        }
    }

    /// The people a war gives back in a skip do not depend on how the skip is split (w1 6.1). The cut
    /// lies inside the last slice before the discharge.
    #[test]
    fn a_split_skip_discharges_the_same_soldiers() {
        use we_core::sched::Lod;
        let run = |steps: &[i64]| {
            let (mut st, _) = mustered();
            let or = country(false);
            let site = crate::tests::site_a();
            st.set_site_lod(site, Lod::Background).expect("lod");
            for m in steps {
                crate::daily::advance_minutes(&mut st, &or, &mut crate::action::NoExecutor, *m).expect("skip");
            }
            assert!(st.society.drafted.is_empty(), "the war ended in the skip");
            st.set_site_lod(site, Lod::Active).expect("lod");
            crate::daily::advance_minutes(&mut st, &or, &mut crate::action::NoExecutor, 600).expect("back in focus");
            st.fingerprint().expect("fp")
        };
        assert_eq!(run(&[2880]), run(&[1200, 1680]));
    }

    /// A timeline that also knows who owns the sites in the listed years.
    struct Owned {
        timeline: crate::society::PolityTimeline,
        owners: BTreeMap<i64, PolityId>,
    }
    impl crate::oracles::PolityOracle for Owned {
        fn facts(&self, polity: PolityId, year: i64) -> Result<crate::oracles::PolityFacts, PolityUnavailable> {
            crate::oracles::PolityOracle::facts(&self.timeline, polity, year)
        }
        fn site_guard(&self, _site: SiteId, _year: i64) -> Result<u64, PolityUnavailable> {
            Ok(0)
        }
        fn site_polity(&self, _site: SiteId, year: i64) -> Result<Option<PolityId>, PolityUnavailable> {
            Ok(self.owners.get(&year).copied())
        }
    }

    /// Oracles of (year, country, its wars) rows and (year, owner of the sites) rows.
    fn history(rows: &[(i64, PolityId, &[PolityId])], owners: &[(i64, PolityId)], war_loss_per_day: f64) -> WorldOracles {
        let mut timeline = crate::society::PolityTimeline::new();
        for (year, polity, wars) in rows {
            timeline.insert(*year, facts(*polity, wars));
        }
        let mut or = crate::tests::oracles(false);
        or.cfg.war_loss_per_day = war_loss_per_day;
        or.polity = Some(std::sync::Arc::new(Owned { timeline, owners: owners.iter().copied().collect() }));
        or
    }

    /// The test world with site a in country 1 and two men of an age to serve among its people.
    fn men() -> (WorldState, [PersonId; 2]) {
        let (mut st, ids) = crate::tests::world(44, &crate::tests::oracles(false));
        st.sites.get_mut(crate::tests::site_a()).expect("a").polity = Some(PolityId(1));
        for pid in [ids[0], ids[2]] {
            let core = &mut st.people.get_mut(pid).expect("p").core;
            core.sex = Some(Sex::Male);
            core.dies = Instant::at_minute(50 * we_core::time::MINUTES_PER_YEAR);
        }
        (st, [ids[0], ids[2]])
    }

    /// The local midnight in the first weeks of a timeline year at which the tests run the yearly step.
    fn step_of(st: &WorldState, year: i64) -> (LocalDay, Instant) {
        let clock = st.sites.get(crate::tests::site_a()).expect("a").clock(st.epoch);
        let day = clock.local(Instant::at_minute(year * we_core::time::MINUTES_PER_YEAR + 20_000)).day;
        let at = clock.day_start(day);
        assert_eq!(at.year(), year);
        (day, at)
    }

    /// The yearly step of site a in the given year.
    fn year_step(st: &mut WorldState, or: &WorldOracles, year: i64) -> Vec<SimEvent> {
        let (day, at) = step_of(st, year);
        refresh_year(st, or, crate::tests::site_a(), day, at, 365)
    }

    /// Declarations (true) and ends (false) of wars, in the order of the events.
    fn wars(ev: &[SimEvent]) -> Vec<(bool, PolityId)> {
        ev.iter()
            .filter_map(|e| match e {
                SimEvent::WarDeclared { enemy, .. } => Some((true, *enemy)),
                SimEvent::WarEnded { enemy, .. } => Some((false, *enemy)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_war_of_some_years_is_declared_once_and_ended_once() {
        let (home, enemy) = (PolityId(1), PolityId(2));
        let or = history(&[(0, home, &[]), (1, home, &[enemy]), (2, home, &[enemy]), (3, home, &[])], &[], 0.0);
        let (mut st, men) = men();
        let mut seen = Vec::new();
        for year in 0..4 {
            let ev = year_step(&mut st, &or, year);
            seen.push(wars(&ev));
            let serves = year == 1 || year == 2;
            assert!(men.iter().all(|p| st.society.drafted.contains_key(p) == serves), "year {year}");
            assert_eq!(st.sites.get(crate::tests::site_a()).expect("a").polity_now.as_ref().map(|n| n.year), Some(year));
        }
        assert_eq!(seen, [vec![], vec![(true, enemy)], vec![], vec![(false, enemy)]]);
        assert!(st.society.drafted.is_empty());
    }

    /// Country 1 dies in its war with country 2. Whoever takes the site, the soldiers of that war are
    /// released: under the old enemy, and under a third country with a war of its own against it.
    #[test]
    fn a_site_whose_country_ended_follows_the_new_owner() {
        let (dead, enemy, heir) = (PolityId(1), PolityId(2), PolityId(3));
        let site = crate::tests::site_a();
        for (owner, its_wars) in [(enemy, vec![]), (heir, vec![]), (heir, vec![enemy])] {
            let case = format!("{owner:?} at war with {its_wars:?}");
            let or = history(&[(1, dead, &[enemy]), (2, owner, &its_wars)], &[(1, dead), (2, owner)], 0.0);
            let (mut st, men) = men();
            assert_eq!(wars(&year_step(&mut st, &or, 1)), [(true, enemy)], "{case}");
            let at = step_of(&st, 1).1;
            enlist(&mut st, site, at);
            assert!(men.iter().all(|p| st.people.get(*p).expect("p").ext.squad.is_some()), "{case}");

            let ev = year_step(&mut st, &or, 2);
            let mut want = vec![(false, enemy)];
            want.extend(its_wars.iter().map(|e| (true, *e)));
            assert_eq!(wars(&ev), want, "{case}");
            assert!(!ev.iter().any(|e| matches!(e, SimEvent::Gap { .. })), "{case}: {ev:?}");
            let day = step_of(&st, 2).0;
            let s = st.sites.get(site).expect("a");
            assert_eq!(s.polity, Some(owner), "{case}");
            let now = s.polity_now.as_ref().expect("facts");
            assert_eq!((now.year, now.polity), (2, owner), "{case}");
            assert_eq!(now.since, its_wars.iter().map(|e| (*e, day)).collect::<BTreeMap<_, _>>(), "{case}: a new war has a new date");
            for pid in men {
                let p = st.people.get(pid).expect("p");
                assert!(p.ext.squad.is_none() && p.plan.where_ == WhereLabel::Home, "{case}: {pid:?} left the old army");
                let want = its_wars.first().map(|e| Drafted { day, enemy: *e });
                assert_eq!(st.society.drafted.get(&pid).copied(), want, "{case}: {pid:?}");
            }
        }
    }

    /// The same on simulated days: the first refresh in the new year reads its owner, without a yearly step.
    #[test]
    fn the_first_refresh_of_a_year_follows_the_owner() {
        use we_core::sched::Lod;
        let (dead, enemy, heir) = (PolityId(1), PolityId(2), PolityId(3));
        let site = crate::tests::site_a();
        let or = history(&[(1, dead, &[enemy]), (2, heir, &[])], &[(1, dead), (2, heir)], 0.0);
        let (mut st, men) = men();
        st.set_site_lod(site, Lod::Active).expect("lod");
        let clock = st.sites.get(site).expect("a").clock(st.epoch);
        let new_year = Instant::at_minute(2 * we_core::time::MINUTES_PER_YEAR);
        let last = clock.local(new_year.saturating_add(we_core::time::Span::ms(-1))).day;
        let step = |st: &mut WorldState, k: i64, year: i64| {
            let day = LocalDay(last.0 + k);
            let at = clock.day_start(day);
            assert_eq!(at.year(), year);
            let ev = refresh(st, &or, site, day, at);
            assert!(!ev.iter().any(|e| matches!(e, SimEvent::Gap { .. })), "{ev:?}");
            enlist(st, site, at);
            wars(&ev)
        };
        assert_eq!(step(&mut st, 0, 1), [(true, enemy)]);
        assert!(men.iter().all(|p| st.people.get(*p).expect("p").ext.squad.is_some()));

        assert_eq!(step(&mut st, 1, 2), [(false, enemy)]);
        let s = st.sites.get(site).expect("a");
        assert_eq!(s.polity, Some(heir));
        assert_eq!(s.polity_now.as_ref().map(|n| (n.year, n.polity)), Some((2, heir)));
        assert!(st.society.drafted.is_empty(), "the soldiers are released");
        for pid in men {
            let p = st.people.get(pid).expect("p");
            assert!(p.ext.squad.is_none() && p.plan.where_ == WhereLabel::Home, "{pid:?} left the old army");
        }
        assert!(step(&mut st, 2, 2).is_empty(), "nothing new on the next day");
    }

    /// An oracle that knows no owners leaves the site where it is, and the dead country is a gap.
    #[test]
    fn a_site_of_unknown_owner_keeps_its_polity() {
        let (home, enemy) = (PolityId(1), PolityId(2));
        let or = history(&[(1, home, &[enemy])], &[], 0.0);
        let (mut st, _) = men();
        year_step(&mut st, &or, 1);
        let ev = year_step(&mut st, &or, 2);
        assert!(matches!(&ev[..], [SimEvent::Gap { code }] if code.starts_with("sim.polity.unavailable")), "{ev:?}");
        assert_eq!(st.sites.get(crate::tests::site_a()).expect("a").polity, Some(home));
    }

    /// The codes of the gaps among the events.
    fn gaps(ev: &[SimEvent]) -> Vec<String> {
        ev.iter()
            .filter_map(|e| match e {
                SimEvent::Gap { code } => Some(code.clone()),
                _ => None,
            })
            .collect()
    }

    /// far-skip-rollup#15: however many years a skip has without facts, the log says from which year on, why,
    /// and until when; a second loss is told like the first.
    #[test]
    fn years_without_facts_are_one_range_with_their_reason() {
        let (home, site) = (PolityId(1), crate::tests::site_a());
        let or = history(&[(1, home, &[]), (5, home, &[]), (7, home, &[])], &[], 0.0);
        let (mut st, _) = men();
        let seen: Vec<Vec<String>> = (1..8).map(|y| gaps(&year_step(&mut st, &or, y))).collect();
        let lost = |y: i64| vec![format!("sim.polity.unavailable:{home:?} from {y}: nothing is recorded for the year")];
        let found = |from: i64, to: i64| vec![format!("sim.polity.years_unavailable:{site:?}:{home:?}:{from}..{to}")];
        assert_eq!(seen, [vec![], lost(2), vec![], vec![], found(2, 5), lost(6), found(6, 7)]);
        assert_eq!(st.sites.get(site).expect("a").polity_lost, None);
    }

    /// An oracle whose society refuses every question.
    struct Refused(we_contracts::polity::SocietyFault);
    impl crate::oracles::PolityOracle for Refused {
        fn facts(&self, _polity: PolityId, _year: i64) -> Result<crate::oracles::PolityFacts, PolityUnavailable> {
            Err(self.0.clone().into())
        }
        fn site_guard(&self, _site: SiteId, _year: i64) -> Result<u64, PolityUnavailable> {
            Err(self.0.clone().into())
        }
        fn site_polity(&self, _site: SiteId, _year: i64) -> Result<Option<PolityId>, PolityUnavailable> {
            Err(self.0.clone().into())
        }
    }

    /// society-port-planet#2, #16: the gaps name the fault of the society, on the first day only.
    #[test]
    fn a_fault_of_the_society_is_named_in_the_gap() {
        let site = crate::tests::site_a();
        let fault = we_contracts::polity::SocietyFault::HistoryUnavailable("no chronicle for the epoch".into());
        let mut or = crate::tests::oracles(false);
        or.polity = Some(std::sync::Arc::new(Refused(fault.clone())));
        let (mut st, _) = men();
        let (day, at) = step_of(&st, 1);
        let want = [format!("sim.polity.owner_unavailable:{site:?}: {fault}"), format!("sim.polity.unavailable:{:?} from 1: {fault}", PolityId(1))];
        assert_eq!(gaps(&refresh(&mut st, &or, site, day, at)), want);
        assert!(refresh(&mut st, &or, site, LocalDay(day.0 + 1), at).is_empty(), "the next day adds nothing");
        // A world without an oracle says so.
        or.polity = None;
        let ev = gaps(&refresh(&mut st, &or, site, day, at));
        assert_eq!(ev.last().map(String::as_str), Some(format!("sim.polity.unavailable:{:?} from 1: the world has no polity oracle", PolityId(1)).as_str()));
    }

    /// society-port-planet#24: the guard of the settlement decides what follows an offence, not the army of
    /// its country: a village without one spreads a rumour, a town with one detains the offender.
    #[test]
    fn an_offence_meets_the_guard_of_its_settlement() {
        use crate::law::{LawStepKind, RawCase};
        let site = crate::tests::site_a();
        for (guard, detains) in [(0, false), (6, true)] {
            let (mut st, ids) = crate::tests::world(44, &crate::tests::oracles(false));
            st.sites.get_mut(site).expect("a").polity = Some(PolityId(1));
            let (day, at) = step_of(&st, 1);
            let mut t = crate::society::PolityTimeline::new();
            t.insert(1, crate::oracles::PolityFacts { army: 100_000, ..facts(PolityId(1), &[]) });
            t.insert_guard(1, site, guard);
            let mut or = crate::tests::oracles(false);
            or.polity = Some(std::sync::Arc::new(t));
            assert!(gaps(&refresh(&mut st, &or, site, day, at)).is_empty());
            assert_eq!(st.sites.get(site).expect("a").polity_now.as_ref().map(|n| u64::from(n.guard)), Some(guard));
            let raw = RawCase { at, kind: we_contracts::effect::OffenceKind::Stole, actor: ids[0], victim: Some(ids[2]), witnesses: vec![ids[3]], victim_alive: true, actor_left: false, self_defence: false, at_war_with_victim: false };
            crate::law::record_offence(&mut st, raw).expect("an offence");
            crate::law::take_new(&mut st);
            let kinds: Vec<LawStepKind> = st.society.cases[0].steps.iter().map(|s| s.kind).collect();
            assert_eq!(kinds.contains(&LawStepKind::Guard), detains, "{guard} guards: {kinds:?}");
            assert_eq!(kinds == [LawStepKind::Rumor], !detains, "{guard} guards: {kinds:?}");
        }
    }

    /// A settlement whose guards are unknown is a gap and keeps those it last had.
    #[test]
    fn unknown_guards_are_a_gap() {
        let site = crate::tests::site_a();
        let mut t = crate::society::PolityTimeline::new();
        for year in [1, 2] {
            t.insert(year, facts(PolityId(1), &[]));
        }
        t.insert_guard(1, site, 9);
        let mut or = crate::tests::oracles(false);
        or.polity = Some(std::sync::Arc::new(t));
        let (mut st, _) = men();
        for (year, want) in [(1, vec![]), (2, vec![format!("sim.polity.guard_unavailable:{site:?}: nothing is recorded for the year")])] {
            assert_eq!(gaps(&year_step(&mut st, &or, year)), want);
            assert_eq!(st.sites.get(site).expect("a").polity_now.as_ref().map(|n| (n.year, n.guard)), Some((year, 9)));
        }
    }

    #[test]
    fn the_loss_of_many_days_is_the_loss_of_each() {
        let mut left = 1.0;
        for _ in 0..365 {
            left *= 1.0 - 0.0005;
        }
        assert!((loss_over(0.0005, 365) - (1.0 - left)).abs() < 1e-12);
        assert!((loss_over(0.0005, 1) - 0.0005).abs() < 1e-15);
        assert_eq!([loss_over(1.0, 0), loss_over(1.0, 9), loss_over(2.0, 9), loss_over(0.0, 9), loss_over(f64::NAN, 9)], [0.0, 1.0, 1.0, 0.0, 0.0]);
    }

    /// Soldiers fall in the year of their muster already, at the step, and nobody else does.
    #[test]
    fn the_yearly_step_takes_the_casualties_of_its_days() {
        let or = history(&[(1, PolityId(1), &[PolityId(2)])], &[], 1.0);
        let (day, at) = step_of(&men().0, 1);
        for (days, fall) in [(0, false), (365, true)] {
            let (mut st, men) = men();
            let ev = refresh_year(&mut st, &or, crate::tests::site_a(), day, at, days);
            let dead: Vec<PersonId> = ev.iter().filter_map(|e| match e { SimEvent::PersonDied { who, at: t, cause } if *t == at && cause == "war" => Some(*who), _ => None }).collect();
            let drafted: Vec<PersonId> = st.society.drafted.keys().copied().collect();
            assert!(men.iter().all(|p| drafted.contains(p)));
            assert_eq!(dead, if fall { drafted } else { Vec::new() }, "{days} days");
            for pid in &dead {
                let p = st.people.get(*pid).expect("p");
                assert_eq!((p.core.alive, p.core.dies, p.plan.busy_until), (false, at, at.minute().0), "{pid:?}");
            }
        }
    }

    #[test]
    fn equal_states_have_equal_years() {
        let (home, enemy) = (PolityId(1), PolityId(2));
        let or = history(&[(1, home, &[enemy]), (2, home, &[enemy]), (3, enemy, &[])], &[(3, enemy)], 0.002);
        let run = || {
            let (mut st, _) = men();
            let ev: Vec<SimEvent> = (1..4).flat_map(|y| year_step(&mut st, &or, y)).collect();
            (ev, st.fingerprint().expect("fp"))
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn tasks() {
        assert_eq!(common_task(&[Some("war:2".into()), None, Some("war:2".into())]), Some("war:2".to_string()));
        assert_eq!(common_task(&[Some("war:2".into()), Some("war:3".into())]), None);
    }
}
