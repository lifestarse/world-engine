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
    we_society::muster::levy_rule(
        conscription_of(way),
        None,
        we_society::culture::CulturePack::default_pack(),
    )
}

/// Conscription rule as (single sex or None for any, lowest age, highest age) in years.
pub fn levy_rule(way: LevyWay) -> (Option<Sex>, f64, f64) {
    let r = levy_rule_of(way);
    let sex = if r.sex.len() == 1 {
        r.sex.first().copied()
    } else {
        None
    };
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
pub fn refresh(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let year = at.year();
    let Some(s) = st.sites.get(site) else {
        return out;
    };
    if s.polity_now.as_ref().map(|n| n.year) != Some(year) {
        match or.polity.as_ref().map(|p| p.site_polity(site, year)) {
            Some(Ok(Some(owner))) => out.extend(change_owner(st, site, owner, at)),
            // Nobody knows the owner of the year: the site keeps its country.
            None | Some(Ok(None)) => {}
            Some(Err(why)) => {
                out.extend(st.gap("sim.polity.owner_unavailable", format!("{site:?}: {why}")))
            }
        }
    }
    let Some(s) = st.sites.get(site) else {
        return out;
    };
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
    let guard = match or
        .polity
        .as_ref()
        .ok_or(PolityUnavailable::NoOracle)
        .and_then(|p| p.site_guard(site, year))
    {
        Ok(n) => u32::try_from(n).unwrap_or(u32::MAX),
        Err(why) => {
            out.extend(st.gap("sim.polity.guard_unavailable", format!("{site:?}: {why}")));
            old.as_ref().map_or(0, |o| o.guard)
        }
    };
    let old_wars: BTreeSet<PolityId> = old.as_ref().map(|o| o.wars.clone()).unwrap_or_default();
    let mut since: BTreeMap<PolityId, LocalDay> = old.map(|o| o.since).unwrap_or_default();
    since.retain(|e, _| facts.wars.contains(e));
    let new_wars: Vec<PolityId> = facts
        .wars
        .iter()
        .copied()
        .filter(|e| !old_wars.contains(e))
        .collect();
    let ended: Vec<PolityId> = old_wars
        .iter()
        .copied()
        .filter(|e| !facts.wars.contains(e))
        .collect();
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
            let Some(p) = st.people.get(pid) else {
                continue;
            };
            let age = p.core.age_years(at);
            if p.core
                .sex
                .is_some_and(|x| we_society::muster::draft_eligible(&rule, x, age))
            {
                st.society
                    .drafted
                    .insert(pid, Drafted { day, enemy: first });
                drafted += 1;
                out.push(SimEvent::Drafted {
                    who: pid,
                    enemy: first,
                });
            }
        }
        let size = muster_size(facts.army, site_pop, facts.population);
        for e in &new_wars {
            st.society.musters.push(MusterNotice {
                day,
                enemy: *e,
                site,
                size,
                people_n: drafted,
                way: facts.conscription,
            });
            out.push(SimEvent::Mustered {
                site,
                enemy: *e,
                size,
            });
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
        s.polity_now = Some(PolityNow {
            year,
            polity,
            wars: facts.wars,
            allies: facts.allies,
            army: facts.army,
            conscription: facts.conscription,
            guard,
            since,
        });
    }
    out
}

/// The facts of the site's country are missing in `year`: one gap with the year and the reason when that
/// begins, or when the country or the reason changes, and nothing for the days and years after it.
fn lose_facts(
    st: &mut WorldState,
    site: SiteId,
    polity: PolityId,
    year: i64,
    why: String,
) -> Vec<SimEvent> {
    let lost = st.sites.get(site).and_then(|s| s.polity_lost.as_ref());
    if lost.is_some_and(|l| l.polity == polity && l.why == why) {
        return Vec::new();
    }
    let mut out: Vec<SimEvent> = end_loss(st, site, year).into_iter().collect();
    out.extend(st.gap(
        "sim.polity.unavailable",
        format!("{polity:?} from {year}: {why}"),
    ));
    if let Some(s) = st.sites.get_mut(site) {
        s.polity_lost = Some(PolityLost {
            polity,
            from: year,
            why,
        });
    }
    out
}

/// A loss of a site's country ends in `year`, the first year with facts again or the one in which the country or the
/// reason changed (`lose_facts`): one gap with the range, `year` excluded.
fn end_loss(st: &mut WorldState, site: SiteId, year: i64) -> Option<SimEvent> {
    let lost = st.sites.get_mut(site)?.polity_lost.take()?;
    st.gap(
        "sim.polity.years_unavailable",
        format!("{site:?}:{:?}:{}..{year}", lost.polity, lost.from),
    )
}

/// The war of a site against `enemy` is over (w1 8.10): its soldiers from this site come home.
fn end_war(st: &mut WorldState, site: SiteId, enemy: PolityId, at: Instant) -> SimEvent {
    let back: Vec<PersonId> = st
        .society
        .drafted
        .iter()
        .filter(|(_, d)| d.enemy == enemy)
        .map(|(p, _)| *p)
        .collect();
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
pub(crate) fn refresh_year(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
    at: Instant,
    days: u32,
) -> Vec<SimEvent> {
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
    let Some(s) = st.sites.get_mut(site) else {
        return Vec::new();
    };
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
fn casualties_of_year(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    year: i64,
    days: u32,
) -> Vec<(PersonId, String)> {
    let p = loss_over(or.cfg.war_loss_per_day, days);
    let s = stream(st.seed, D_LAW).sub("war_loss_year").sub(year);
    st.society
        .drafted
        .keys()
        .copied()
        .filter(|pid| {
            st.people
                .get(*pid)
                .is_some_and(|x| x.core.alive && x.core.site == site)
        })
        .filter(|pid| s.unit(*pid) < p)
        .map(|pid| (pid, "war".to_string()))
        .collect()
}

/// War casualties among the drafted of a site \[NEW\] (w1 8.10): one keyed roll per soldier and day.
pub fn casualties(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
) -> Vec<(PersonId, String)> {
    let p_day = or.cfg.war_loss_per_day;
    if !(p_day > 0.0) {
        return Vec::new();
    }
    let s = stream(st.seed, D_LAW).sub("war_loss").sub(day);
    st.society
        .drafted
        .keys()
        .copied()
        .filter(|pid| {
            st.people
                .get(*pid)
                .is_some_and(|p| p.core.alive && p.core.site == site && p.ext.squad.is_some())
        })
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
    let one_grip = out
        .iter()
        .any(|k| crate::gear::spec(k).is_some_and(|s| s.weapon && s.grips == 1));
    let shield = out
        .iter()
        .any(|k| k.starts_with("shield") || k == "buckler");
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
        if st
            .people
            .get(*pid)
            .is_some_and(|p| p.core.alive && p.core.site == site)
        {
            groups.entry(d.enemy).or_default().push(*pid);
        }
    }
    for (enemy, pids) in groups {
        if pids
            .iter()
            .all(|p| st.people.get(*p).is_some_and(|x| x.ext.squad.is_some()))
        {
            continue;
        }
        // Ages in years at the enlistment instant; `we_society::muster::enlist` cuts tens in id order,
        // the oldest of a ten is its boss and the oldest boss leads (Hundred when n >= COMPANY / 2).
        let drafted: Vec<(ActorId, f64)> = pids
            .iter()
            .map(|p| {
                (
                    ActorId::Person(*p),
                    st.people
                        .get(*p)
                        .map(|x| x.core.age_years(at))
                        .unwrap_or(0.0),
                )
            })
            .collect();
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
            let (Some(pid), Some(leader)) = (slot.who.person(), slot.leader.person()) else {
                continue;
            };
            let kit = kit_of(pid);
            rows.push((
                pid,
                SquadMembership {
                    unit: format!("{}:{}", enemy.0, slot.unit),
                    rank: rank_of(slot.rank),
                    leader,
                    enemy,
                    kit: kit.is_some(),
                },
                kit,
            ));
        }
        for (pid, m, kit) in rows {
            let Some(p) = st.people.get_mut(pid) else {
                continue;
            };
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
            out.push(SimEvent::Enlisted {
                who: pid,
                unit: m.unit.clone(),
                rank: m.rank,
            });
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
    let ms = we_society::muster::MusterSettlement {
        id: sn,
        population: s.population,
        urban: s.urban.then_some(s.population),
        size_tier: None,
        capital: false,
        iron_price: None,
    };
    let size = u32::try_from(n).unwrap_or(u32::MAX);
    let m = we_society::muster::muster(
        conscription_of(way),
        None,
        &ms,
        st.seed.0,
        size,
        s.tech,
        we_society::culture::CulturePack::default_pack(),
    );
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
    let Some(p) = st.people.get(pid) else {
        return Allegiance::default();
    };
    let site = st.sites.get(p.core.site);
    let now = site.and_then(|s| s.polity_now.as_ref());
    Allegiance {
        site: Some(p.core.site),
        polity: site.and_then(|s| s.polity),
        unit: p
            .ext
            .squad
            .as_ref()
            .map(|s| s.unit.clone())
            .or_else(|| p.card.as_ref().and_then(|c| c.unit.clone())),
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
    let (Some(ca), Some(cb)) = (a.polity, b.polity) else {
        return Stance::Unknown;
    };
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
pub fn sides_for(
    st: &WorldState,
    cast: &[PersonId],
    manual: &BTreeMap<PersonId, String>,
) -> BTreeMap<PersonId, String> {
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
    if distinct.len() < 2 {
        BTreeMap::new()
    } else {
        out
    }
}

/// Task of a squad member (w1 3.23 `side_task`).
pub fn side_task(st: &WorldState, pid: PersonId) -> Option<String> {
    st.people
        .get(pid)
        .and_then(|p| p.ext.squad.as_ref())
        .map(|s| format!("war:{}", s.enemy.0))
}

/// The single distinct non-empty task, else none.
pub fn common_task(tasks: &[Option<String>]) -> Option<String> {
    let set: BTreeSet<&String> = tasks.iter().flatten().collect();
    if set.len() == 1 {
        set.into_iter().next().cloned()
    } else {
        None
    }
}

/// Adds the outcome of a skirmish to the war tally (w1 3.22.3).
pub fn apply_engagement(
    st: &mut WorldState,
    a: PolityId,
    b: PolityId,
    score_ppm: i64,
    losses_a: u64,
    losses_b: u64,
) {
    let (lo, hi, sign) = if a <= b { (a, b, 1) } else { (b, a, -1) };
    let t = st
        .society
        .war
        .entry(format!("{}-{}", lo.0, hi.0))
        .or_default();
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
pub fn settle_engagement(
    st: &mut WorldState,
    sides: &BTreeMap<PersonId, String>,
    outcome: &we_society::engagement::EngagementOutcome,
    war: (PolityId, PolityId),
) -> Option<EngagementResult> {
    use we_contracts::keys::{GroupId, SideId};
    use we_contracts::social::GroupSpec;
    let keys: BTreeSet<&String> = sides.values().collect();
    if keys.len() < 2 {
        return None;
    }
    let side_ids: BTreeMap<String, SideId> = keys
        .iter()
        .enumerate()
        .map(|(i, k)| ((*k).clone(), SideId(i as u64 + 1)))
        .collect();
    let mut groups: Vec<GroupSpec> = Vec::new();
    let mut side_state: BTreeMap<SideId, PolityId> = BTreeMap::new();
    let mut armies: BTreeMap<PolityId, u64> = BTreeMap::new();
    for (key, sid) in &side_ids {
        let members: Vec<PersonId> = sides
            .iter()
            .filter(|(_, k)| *k == key)
            .map(|(p, _)| *p)
            .collect();
        let countries: Vec<PolityId> = members
            .iter()
            .filter_map(|p| allegiance(st, *p).polity)
            .collect();
        if let Some(c) = we_society::engagement::side_country(&countries) {
            side_state.insert(*sid, c);
        }
        for p in &members {
            if let Some(now) = st
                .people
                .get(*p)
                .and_then(|x| st.sites.get(x.core.site))
                .and_then(|s| s.polity_now.as_ref())
            {
                armies.entry(now.polity).or_insert(now.army);
            }
        }
        let members: Vec<ActorId> = members.into_iter().map(ActorId::Person).collect();
        groups.push(GroupSpec {
            id: GroupId(sid.0),
            side: *sid,
            members,
            leader: None,
            deputy_chain: Vec::new(),
            units: Vec::new(),
            since_days: 0,
            fights: 0,
        });
    }
    let tally = we_society::engagement::tally(outcome, &groups);
    let delta = we_society::engagement::war_delta(&tally, &side_state, war, &armies);
    let ppm = (delta.score * 1e6).round();
    let ppm = if ppm.is_finite() { ppm as i64 } else { 0 };
    let loss = |c: PolityId| delta.army.get(&c).map_or(0, |v| v.unsigned_abs());
    apply_engagement(st, war.0, war.1, ppm, loss(war.0), loss(war.1));
    Some(EngagementResult {
        tally,
        delta,
        side_ids,
    })
}

#[cfg(test)]
mod tests;
