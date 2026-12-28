//! Polity bridge (w1 3.22, 3.23, 8.10): country state per site, war, muster, draft, squads, stance.
//! Pure rules of sides and musters live in we-society; this module bridges them to persons.
use crate::det::{stream, D_LAW};
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::law::{in_custody, Drafted};
use crate::life::{apply_deaths_at, human_age};
use crate::oracles::{PolityFacts, PolityUnavailable, StateFacts, WorldOracles};
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::keys::{FactId, GoodId, PolityId, SpecKey};
use we_contracts::lump::Sink;
use we_contracts::scales::{MemorySource, ServiceRank, Sex};
use we_contracts::world_acts::LevyWay;
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::time::{Instant, LocalDay, Span};
use we_core::units::Money;
use we_mind::agency::queue::WhereLabel;
use we_perception::knowledge::{Learn, PersonRef, Provenance, TellerRef, Value};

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

impl Rank {
    /// \[NEW\] The rank as a controller reads it.
    pub fn view(self) -> ServiceRank {
        match self {
            Rank::Private => ServiceRank::Private,
            Rank::Sergeant => ServiceRank::Sergeant,
            Rank::Captain => ServiceRank::Captain,
        }
    }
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

/// \[NEW\] What a soldier got and has to give back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuedKit {
    pub owner: Party,
    pub goods: BTreeMap<GoodId, u32>,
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
    /// \[NEW\] The timeline year in which the present unbroken war time began; None = peace. Key of the draft roll.
    pub war_year: Option<i64>,
    /// \[NEW\] Food stock of the country in months; None = unknown.
    pub food_months: Option<f64>,
    /// \[NEW\] Who rules it, its names, tax and faith; None = this oracle does not know.
    pub state: Option<StateFacts>,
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
    /// How many known people of the settlement serve on that day.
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

/// \[NEW\] What the people of the running world did to the countries in one calendar year: the polity simulation takes it
/// (`PolityOracle::hear`).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct OutsideYear {
    /// Key "<lower id>-<higher id>", score in favour of the lower.
    pub wars: BTreeMap<String, WarTally>,
    /// Fines in thousandths of a person-year of output, scaled to the whole settlement.
    pub fines_milli: BTreeMap<PolityId, i64>,
}

impl OutsideYear {
    /// The wars as (lower country, higher country, tally).
    pub fn pairs(&self) -> impl Iterator<Item = (PolityId, PolityId, &WarTally)> + '_ {
        self.wars.iter().filter_map(|(k, t)| {
            let (a, b) = k.split_once('-')?;
            Some((PolityId(a.parse().ok()?), PolityId(b.parse().ok()?), t))
        })
    }
    /// Soldiers a country lost in all its wars of the year.
    pub fn lost(&self, c: PolityId) -> u64 {
        self.wars.values().filter_map(|t| t.losses.get(&c)).sum()
    }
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

/// \[NEW\] The key of the place where the soldiers of a settlement stand: its open field (`we_world::places::site_graph`).
pub const MUSTER_PLACE_KEY: &str = "field";

/// \[NEW\] The camp of a settlement. None = no place graph is known, or it has no field: its soldiers are then away.
pub fn muster_place(graph: Option<&we_contracts::space::PlaceGraph>) -> Option<PlaceId> {
    graph?
        .places
        .iter()
        .find(|p| p.key == MUSTER_PLACE_KEY)
        .map(|p| p.id)
}

/// \[NEW\] Whom the soldiers of a settlement fight: the enemy of its oldest open war (ties: the smaller id).
pub fn service_enemy(since: &BTreeMap<PolityId, LocalDay>) -> Option<PolityId> {
    since
        .iter()
        .min_by_key(|(e, d)| (**d, **e))
        .map(|(e, _)| *e)
}

/// \[NEW\] Share of the eligible who serve: the muster of the settlement over its eligible people, at most all.
fn draft_share(rule: &we_society::culture::LevyRule, size: u32, site_pop: u64) -> f64 {
    let eligible = we_society::muster::eligible_share(rule) * site_pop as f64;
    if size == 0 || !(eligible > 0.0) {
        0.0
    } else {
        (f64::from(size) / eligible).min(1.0)
    }
}

/// \[NEW\] The number of a person in the draft of one unbroken war time, 0..1. A pure function, so asking him again
/// changes nothing, and it does not matter when he was materialised or came of age.
fn draft_number(
    seed: we_core::id::WorldSeed,
    country: PolityId,
    war_year: i64,
    pid: PersonId,
) -> f64 {
    stream(seed, D_LAW)
        .sub("draft")
        .sub(i64::from(country.0))
        .sub(war_year)
        .unit(pid)
}

/// The name of unit `n` of the troop against `enemy`.
fn unit_name(enemy: PolityId, n: u32) -> String {
    format!("{}:{n}", enemy.0)
}

fn unit_no(unit: &str) -> Option<u32> {
    unit.rsplit(':').next()?.parse().ok()
}

/// Rank of we-society for a squad rank (the way back of `rank_of`).
fn society_rank(r: Rank) -> we_society::culture::Rank {
    use we_society::culture::Rank as R;
    match r {
        Rank::Private => R::Private,
        Rank::Sergeant => R::Ten,
        Rank::Captain => R::Hundred,
    }
}

/// \[NEW\] A controller lives this person's days: what happens to him is played, not rolled. The one place that says so
/// for the war losses.
pub fn lived_on_screen(p: &crate::state::Person) -> bool {
    matches!(p.control, crate::state::ControlKind::External(_))
}

/// Daily refresh of one site (w1 3.22.2): reads the country, notices new and ended wars, posts
/// muster notices, drafts in every day of a war the share of the eligible that its army takes (`draft_share`),
/// demobilises when the last war ends \[NEW\] (w1 8.10, bug 7.20). The first refresh of a timeline year also reads who
/// owns the site in that year (`change_owner`), at every level of detail: a dead country has no facts, so its site would
/// never hear of the end of its wars. With the owner come the place itself (`refresh_place`) and its province
/// (`refresh_society`).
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
    if let Some(p) = &or.polity {
        p.hear(&st.society.outside);
    }
    let Some(s) = st.sites.get(site) else {
        return out;
    };
    if s.polity_now.as_ref().map(|n| n.year) != Some(year) {
        match or.polity.as_ref().map(|p| p.site_polity(site, year)) {
            Some(Ok(Some(owner))) => out.extend(change_owner(st, or, site, owner, at)),
            // Nobody knows the owner of the year: the site keeps its country.
            None | Some(Ok(None)) => {}
            Some(Err(why)) => {
                out.extend(st.gap("sim.polity.owner_unavailable", format!("{site:?}: {why}")))
            }
        }
        out.extend(refresh_place(st, or, site, year));
        // A place without a country passes here every day; its province is asked once a year.
        if st
            .sites
            .get(site)
            .is_some_and(|s| s.society.as_ref().is_none_or(|x| x.year != year))
        {
            out.extend(refresh_society(st, or, site, year));
        }
    }
    let Some(s) = st.sites.get(site) else {
        return out;
    };
    let Some(polity) = s.polity else { return out };
    let site_pop = s.population;
    let mut facts = match or.polity_facts(polity, year) {
        Ok(f) => f,
        Err(why) => {
            out.extend(lose_facts(st, site, polity, year, why.to_string()));
            return out;
        }
    };
    out.extend(end_loss(st, site, year));
    // The fallen of this year; next year the simulation of the countries has them.
    facts.army = facts
        .army
        .saturating_sub(st.society.outside.get(&year).map_or(0, |o| o.lost(polity)));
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
    out.extend(tell_country(
        st,
        site,
        polity,
        old.as_ref(),
        &facts,
        year,
        at,
    ));
    let old_war_year = old.as_ref().and_then(|o| o.war_year);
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
    let enemy = service_enemy(&since);
    // The war time goes on while one war follows another without a refresh in peace.
    let war_year = enemy.map(|_| old_war_year.unwrap_or(year));
    out.extend(settle_service(st, or, site, polity, enemy, &facts.wars, at));
    if let (Some(enemy), Some(war_year)) = (enemy, war_year) {
        let rule = levy_rule_of(facts.conscription);
        let size = muster_size(facts.army, site_pop, facts.population);
        let p = draft_share(&rule, size, site_pop);
        for pid in st.residents(site) {
            if st.society.drafted.contains_key(&pid) || in_custody(st, pid) {
                continue;
            }
            // A visitor is nobody's levy.
            let Some(x) = st.people.get(pid).filter(|x| x.home_site() == site) else {
                continue;
            };
            let age = human_age(or, &x.core, at);
            let fits = x
                .core
                .sex
                .is_some_and(|s| we_society::muster::draft_eligible(&rule, s, age));
            if fits && draft_number(st.seed, polity, war_year, pid) < p {
                st.society.drafted.insert(
                    pid,
                    Drafted {
                        day,
                        enemy,
                        country: polity,
                        site,
                    },
                );
                out.push(SimEvent::Drafted { who: pid, enemy });
            }
        }
        let serving = st
            .society
            .drafted
            .values()
            .filter(|d| d.site == site)
            .count() as u32;
        for e in &new_wars {
            st.society.musters.push(MusterNotice {
                day,
                enemy: *e,
                site,
                size,
                people_n: serving,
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
    out.extend(
        ended
            .into_iter()
            .map(|e| SimEvent::WarEnded { site, enemy: e }),
    );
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
            war_year,
            food_months: facts.food_months,
            state: facts.state,
        });
    }
    out
}

/// \[NEW\] The place itself in `year`: its tier, townspeople, species and reasons. A year or an oracle without an answer
/// leaves what was known, a refusal is a gap.
pub fn refresh_place(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    year: i64,
) -> Option<SimEvent> {
    let y = match or.polity.as_ref().map(|p| p.site_year(site, year)) {
        None | Some(Ok(None)) => return None,
        Some(Err(why)) => {
            return st.gap("sim.polity.place_unavailable", format!("{site:?}: {why}"))
        }
        Some(Ok(Some(y))) => y,
    };
    let s = st.sites.get_mut(site)?;
    s.set_tech(y.tech);
    match y.seat {
        Some(t) => {
            s.urban_share = if t.people == 0 {
                0.0
            } else {
                (t.urban as f64 / t.people as f64).min(1.0)
            };
            s.species = t.species;
            s.reasons = t.reasons;
        }
        // Deserted in the map of the year (DECISIONS 66: its people are 0); species and reasons stay as they were.
        None => s.urban_share = 0.0,
    }
    None
}

/// \[NEW\] The province of the site in `year`. It is asked for a place without a country too. A refusal keeps what was
/// known.
fn refresh_society(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    year: i64,
) -> Option<SimEvent> {
    match or.polity.as_ref().map(|p| p.site_society(site, year)) {
        None | Some(Ok(None)) => None,
        Some(Ok(Some(x))) => {
            st.sites.get_mut(site)?.society = Some(x);
            None
        }
        Some(Err(why)) => st.gap("sim.polity.society_unavailable", format!("{site:?}: {why}")),
    }
}

/// \[NEW\] Once a year the residents hear who rules them and what the tax is; a new ruler of the same country is an event.
/// It is hearsay without a named teller.
fn tell_country(
    st: &mut WorldState,
    site: SiteId,
    polity: PolityId,
    old: Option<&PolityNow>,
    facts: &PolityFacts,
    year: i64,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(now) = &facts.state else { return out };
    if old.is_some_and(|o| o.year == year) {
        return out;
    }
    let before = old
        .filter(|o| o.polity == polity)
        .and_then(|o| o.state.as_ref());
    if let Some(b) = before.filter(|b| b.ruler.figure != now.ruler.figure) {
        out.push(SimEvent::RulerChanged {
            site,
            polity,
            figure: now.ruler.figure,
            name: now.ruler.name.clone(),
            house_name: now.ruler.house_name.clone(),
            new_house: b.ruler.house != now.ruler.house,
        });
    }
    let percent = |t: f64| format!("{:.0}%", t * 100.0);
    let tax = percent(now.tax);
    let same_tax = before.is_some_and(|b| percent(b.tax) == tax);
    let rows = [
        (
            "ruler",
            now.ruler.name.clone(),
            before.is_some_and(|b| b.ruler == now.ruler),
        ),
        ("tax", Some(tax), same_tax),
    ];
    for (key, value, same) in rows {
        let Some(value) = value else { continue };
        let fact = match FactId::new(format!("polity.c{}.{key}", polity.0)) {
            Ok(f) => f,
            Err(e) => {
                out.extend(st.gap("sim.polity.news", format!("{key}: {e}")));
                continue;
            }
        };
        for pid in st.residents(site) {
            let who = ActorId::Person(pid);
            let held = st.knowledge.belief(who, &fact, at).map(|b| b.record.id);
            if same && held.is_some() {
                continue;
            }
            // The importance is \[unverified\].
            let mut l = Learn {
                conf: 0.9,
                imp: 0.4,
                ..Learn::new(fact.clone(), Value::text(value.clone()), at)
            }
            .with_source(MemorySource::Heard)
            .with_from(Provenance::One(TellerRef::known(PersonRef::Someone)));
            if let Some(id) = held {
                l = l.with_supersedes(id);
            }
            if let Err(e) = st.knowledge.learn(who, l) {
                out.extend(st.gap("sim.polity.news", format!("{pid:?}:{key}:{e}")));
            }
        }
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

/// \[NEW\] Brings the service of everybody this settlement mustered in line with its country (w1 8.10, 7.20). The dead,
/// the prisoners, who serves another country and, in peace, everybody leave it; who fought a war that is over goes to
/// `enemy`, in his unit and with his kit. Who is held by a scene is discharged on the first refresh after it.
fn settle_service(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    country: PolityId,
    enemy: Option<PolityId>,
    wars: &BTreeSet<PolityId>,
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let rows: Vec<(PersonId, Drafted)> = st
        .society
        .drafted
        .iter()
        .filter(|(_, d)| d.site == site)
        .map(|(p, d)| (*p, *d))
        .collect();
    for (pid, d) in rows {
        let stays = d.country == country
            && st.people.get(pid).is_some_and(|p| p.core.alive)
            && !in_custody(st, pid);
        let Some(next) = enemy.filter(|_| stays) else {
            out.extend(leave_service(st, or, pid, at));
            continue;
        };
        if wars.contains(&d.enemy) {
            continue;
        }
        if let Some(row) = st.society.drafted.get_mut(&pid) {
            row.enemy = next;
        }
        if let Some(m) = st.people.get_mut(pid).and_then(|p| p.ext.squad.as_mut()) {
            if let Some(n) = unit_no(&m.unit) {
                m.unit = unit_name(next, n);
            }
            m.enemy = next;
        }
        out.push(SimEvent::Drafted {
            who: pid,
            enemy: next,
        });
    }
    out
}

/// \[NEW\] A person leaves the army: discharge, arrest or death. He gives back the kit, the living go home and pass the
/// service off screen (`daily::pass_off_screen`). Nothing for who neither serves nor holds a kit, and nothing yet for
/// a living person whom a scene holds: his things and his place are the scene's (`settle_service` comes back to him).
pub fn leave_service(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Vec<SimEvent> {
    let Some(p) = st.people.get(pid) else {
        st.society.drafted.remove(&pid);
        return Vec::new();
    };
    let (alive, in_squad, home, site) =
        (p.core.alive, p.ext.squad.is_some(), p.ext.home, p.core.site);
    let held = p.scene_held.is_some();
    if alive && held {
        return Vec::new();
    }
    let served = st.society.drafted.remove(&pid).is_some() || in_squad;
    // Who dies in a scene has his things on him until it is over (`estate::hand_over`).
    let out = if held {
        Vec::new()
    } else {
        return_kit(st, or, pid, at)
    };
    if !served {
        return out;
    }
    if let Some(p) = st.people.get_mut(pid) {
        p.ext.squad = None;
        if alive {
            p.plan.where_ = WhereLabel::Home;
            p.plan.goal = None;
        }
    }
    if alive {
        if let Some(home) = home.filter(|_| in_squad) {
            // Who walked out of the camp by himself stays where he is.
            let me = ActorId::Person(pid);
            let camp = muster_place(or.place_graph(site));
            if st
                .whereabouts
                .where_is(me)
                .is_none_or(|w| w.transit.is_none() && Some(w.place) == camp)
            {
                st.whereabouts.relocate(me, home, None, at);
            }
        }
        crate::daily::pass_off_screen(st, pid, at);
    }
    out
}

/// \[NEW\] Gives `things` to a soldier, only those he does not own already: from the stock of `owner` as far as it goes,
/// the rest from `Party::World` (made outside the modelled economy). Food comes out of the stores of the country and is
/// his to eat: nobody gives it back. Nothing for who holds a kit already.
pub fn issue_kit(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    owner: Party,
    things: &[String],
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let mut want: Vec<GoodId> = Vec::new();
    let mut food: BTreeMap<SpecKey, u32> = BTreeMap::new();
    for t in things {
        if let Some((spec, grams)) = crate::larder::food_piece(t) {
            let g = food.entry(spec).or_default();
            *g = g.saturating_add(grams);
            continue;
        }
        match GoodId::new(t.clone()) {
            Ok(g) => want.push(g),
            Err(e) => out.extend(st.gap("sim.polity.kit_name", format!("{t}:{e}"))),
        }
    }
    let Some(p) = st.people.get(pid).filter(|p| p.ext.issued.is_none()) else {
        return out;
    };
    let mut store = st.accounts.goods.get(&owner).cloned().unwrap_or_default();
    let mut goods: BTreeMap<GoodId, u32> = BTreeMap::new();
    let mut fx = Vec::new();
    for good in p.econ.stock.lacking(&want) {
        let from = if owner != Party::World && store.apply(&good, -1).is_ok() {
            owner
        } else {
            Party::World
        };
        *goods.entry(good.clone()).or_insert(0) += 1;
        fx.push(Effect::Thing {
            from,
            to: Party::Person(pid),
            good,
            count: 1,
        });
    }
    fx.extend(food.into_iter().map(|(spec, grams)| Effect::Food {
        from: FoodAt::Out(Sink::Grown),
        to: FoodAt::Of(Party::Person(pid)),
        spec,
        grams,
    }));
    if !fx.is_empty() {
        match apply_effects(st, or, &fx, None, at) {
            Ok(ev) => out.extend(ev),
            Err(e) => {
                out.extend(st.gap("sim.polity.kit_refused", format!("{pid:?}:{e}")));
                return out;
            }
        }
    }
    if let Some(p) = st.people.get_mut(pid) {
        p.ext.issued = Some(IssuedKit { owner, goods });
    }
    out.extend(crate::gear::sync_person(st, pid));
    out
}

/// \[NEW\] Gives back what the person still has of his kit; what he sold or lost is gone.
pub(crate) fn return_kit(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
) -> Vec<SimEvent> {
    let Some((kit, stock)) = st
        .people
        .get(pid)
        .and_then(|p| Some((p.ext.issued.clone()?, p.econ.stock.clone())))
    else {
        return Vec::new();
    };
    let fx: Vec<Effect> = kit
        .goods
        .iter()
        .map(|(g, n)| (g, stock.count(g).min(*n)))
        .filter(|(_, n)| *n > 0)
        .map(|(g, n)| Effect::Thing {
            from: Party::Person(pid),
            to: kit.owner,
            good: g.clone(),
            count: i32::try_from(n).unwrap_or(i32::MAX),
        })
        .collect();
    let mut out = Vec::new();
    if !fx.is_empty() {
        match apply_effects(st, or, &fx, None, at) {
            Ok(ev) => out.extend(ev),
            Err(e) => {
                // still his to give back
                out.extend(st.gap("sim.polity.kit_not_returned", format!("{pid:?}:{e}")));
                return out;
            }
        }
    }
    if let Some(p) = st.people.get_mut(pid) {
        p.ext.issued = None;
    }
    out.extend(crate::gear::sync_person(st, pid));
    out
}

/// \[NEW\] (goldens:G6) The polity step of a stretch of skipped days (ARCHITECTURE.md 7.2, the Statistical tier,
/// `daily::statistical_year`): a year or a part of one. Called once per site and stretch at its last local midnight
/// `at`, which starts `day`; `first` is the day whose midnight settled the first day of it. After the natural deaths up
/// to `at` (`life::settle_deaths_at`): the `refresh` of the year, which also reads its owner, then the war casualties of
/// the stretch, each at his own instant, then the squads and kits of who was drafted. The next day settled one by one
/// goes on with `casualties`. Rows in the order of time.
pub(crate) fn refresh_year(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    first: LocalDay,
    day: LocalDay,
    at: Instant,
) -> Vec<(Instant, SimEvent)> {
    let days = u32::try_from(day.0 - first.0 + 1).unwrap_or(0);
    let mut out: Vec<(Instant, SimEvent)> = refresh(st, or, site, day, at)
        .into_iter()
        .map(|e| (at, e))
        .collect();
    let lost = casualties_of_span(st, or, site, first, days);
    for (pid, _, t) in &lost {
        // the clock and the needs of the fallen stop at the death, like those of everyone who dies off screen
        crate::daily::end_clock(st, *pid, *t);
    }
    out.extend(apply_deaths_at(st, or, &lost));
    out.extend(enlist(st, or, site, at).into_iter().map(|e| (at, e)));
    out.sort_by_key(|(t, _)| *t);
    out
}

/// The site belongs to `owner` from now on; nothing happens when it already does. The wars of the old
/// country end here with it, also one the new country fights against the same enemy: that is a war of its
/// own, which the `refresh` that called this declares, dates and musters for. Without this the soldiers of a dead
/// country would stay drafted, at worst against the country they now live in. Their kit goes back to the old country.
fn change_owner(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    owner: PolityId,
    at: Instant,
) -> Vec<SimEvent> {
    let Some(s) = st.sites.get_mut(site) else {
        return Vec::new();
    };
    if s.polity == Some(owner) {
        return Vec::new();
    }
    s.polity = Some(owner);
    let wars = s.polity_now.take().map(|old| old.wars).unwrap_or_default();
    let mut out = settle_service(st, or, site, owner, None, &BTreeSet::new(), at);
    out.extend(
        wars.into_iter()
            .map(|e| SimEvent::WarEnded { site, enemy: e }),
    );
    out
}

/// Share of the soldiers lost in `std_days` standard days (24 h) at a loss of `p_day` per standard day:
/// 1 - (1 - p_day)^std_days.
fn loss_over(p_day: f64, std_days: f64) -> f64 {
    if !(p_day > 0.0) || !(std_days > 0.0) {
        return 0.0;
    }
    if p_day >= 1.0 {
        return 1.0;
    }
    if std_days == 1.0 {
        return p_day;
    }
    -we_core::math::exp_m1(std_days * we_core::math::ln_1p(-p_day))
}

/// Standard days in `days` local days of a site; 0 for an unknown site, where nobody serves.
fn std_days(st: &WorldState, site: SiteId, days: u32) -> f64 {
    let day_min = st.sites.get(site).map_or(0, |s| s.day_min());
    f64::from(days) * f64::from(day_min) / we_core::time::STD_DAY_MINUTES as f64
}

/// When a soldier whose roll over a stretch is `u` falls: after ln(1 - u) / ln(1 - p_day) standard days of it.
fn fall_instant(u: f64, p_day: f64, from: Instant, to: Instant) -> Instant {
    let days = if p_day >= 1.0 {
        0.0
    } else {
        we_core::math::ln_1p(-u) / we_core::math::ln_1p(-p_day)
    };
    let min = (days * we_core::time::STD_DAY_MINUTES as f64)
        .ceil()
        .max(1.0) as i64;
    from.saturating_add(Span::minutes(min)).min(to)
}

/// Whether the war may take a drafted person of `site` by a roll: alive, not a prisoner, not in a scene, which decides
/// itself who falls in it, and not lived by a controller.
fn may_fall(st: &WorldState, site: SiteId, pid: PersonId, d: &Drafted) -> bool {
    d.site == site
        && st
            .people
            .get(pid)
            .is_some_and(|x| x.core.alive && x.scene_held.is_none() && !lived_on_screen(x))
        && !in_custody(st, pid)
}

/// \[NEW\] War casualties of the `days` local days that were settled from the midnight of `first` on, among the drafted of
/// a site: one keyed roll per soldier and stretch, and the instant of each fall. The key is the first day, so two
/// stretches of one year never share a draw. Unlike `casualties` it does not ask for a squad: the step stands at the end
/// of its days, so who is drafted in it has served in them.
fn casualties_of_span(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    first: LocalDay,
    days: u32,
) -> Vec<(PersonId, String, Instant)> {
    let Some(clock) = st.sites.get(site).map(|s| s.clock(st.epoch)) else {
        return Vec::new();
    };
    let p_day = or.cfg.war_loss_per_day;
    if !(p_day > 0.0) {
        return Vec::new();
    }
    let from = clock.day_start(LocalDay(first.0 - 1));
    let to = clock.day_start(LocalDay(first.0 - 1 + i64::from(days)));
    let s = stream(st.seed, D_LAW).sub("war_loss_span").sub(first.0);
    st.society
        .drafted
        .iter()
        .filter(|(pid, d)| may_fall(st, site, **pid, d))
        .filter_map(|(pid, d)| {
            // Who is drafted in this stretch serves from the year of his war on, not from the last midnight of the old one.
            let begin = if d.day.0 >= first.0 {
                let year = clock.day_start(first).year();
                from.max(Instant::at_minute(year * we_core::time::MINUTES_PER_YEAR))
            } else {
                from
            };
            let served =
                to.since(begin).as_minutes_floor() as f64 / we_core::time::STD_DAY_MINUTES as f64;
            let u = s.unit(*pid);
            (u < loss_over(p_day, served))
                .then(|| (*pid, "war".to_string(), fall_instant(u, p_day, begin, to)))
        })
        .collect()
}

/// War casualties among the drafted of a site \[NEW\] (w1 8.10): one keyed roll per soldier and local day.
pub fn casualties(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    day: LocalDay,
) -> Vec<(PersonId, String)> {
    let p_day = loss_over(or.cfg.war_loss_per_day, std_days(st, site, 1));
    if !(p_day > 0.0) {
        return Vec::new();
    }
    let s = stream(st.seed, D_LAW).sub("war_loss").sub(day);
    st.society
        .drafted
        .iter()
        .filter(|(pid, d)| {
            may_fall(st, site, **pid, d)
                && st.people.get(**pid).is_some_and(|p| p.ext.squad.is_some())
        })
        .map(|(pid, _)| *pid)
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
            out.push(crate::gear::alias(kind).to_string());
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

/// Forms and fills the units of a site (w1 3.22.4): `we_society::muster::fill_ranks` puts newcomers into the units that
/// have room, without disturbing the others, and gives a unit that lost its boss another one. A newcomer goes to the
/// camp of the settlement (`muster_place`) and gets his row of the muster as kit. Who is held by a scene joins after it.
pub fn enlist(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let mut groups: BTreeMap<PolityId, Vec<PersonId>> = BTreeMap::new();
    for (pid, d) in &st.society.drafted {
        let ready = st.people.get(*pid).is_some_and(|p| {
            p.core.alive && p.is_at(site) && (p.ext.squad.is_some() || p.scene_held.is_none())
        });
        if d.site == site && ready && !in_custody(st, *pid) {
            groups.entry(d.enemy).or_default().push(*pid);
        }
    }
    let camp = muster_place(or.place_graph(site));
    let owner = st
        .sites
        .get(site)
        .and_then(|s| s.polity)
        .map_or(Party::World, Party::Polity);
    for (enemy, pids) in groups {
        let men: Vec<we_society::muster::Standing> = pids
            .iter()
            .filter_map(|pid| {
                let p = st.people.get(*pid)?;
                let squad = p.ext.squad.as_ref();
                Some(we_society::muster::Standing {
                    who: ActorId::Person(*pid),
                    age_y: human_age(or, &p.core, at),
                    unit: squad.and_then(|m| unit_no(&m.unit)),
                    rank: squad
                        .map_or(we_society::culture::Rank::Private, |m| society_rank(m.rank)),
                })
            })
            .collect();
        // Soldier i in id order gets row i of the muster of the whole troop; no country facts, no kit, and a gap.
        let newcomers = pids
            .iter()
            .any(|p| st.people.get(*p).is_some_and(|x| x.ext.squad.is_none()));
        let kits = if newcomers {
            muster_gear(st, site, pids.len())
        } else {
            None
        };
        if newcomers && kits.is_none() {
            out.extend(st.gap("sim.polity.no_muster", format!("{site:?}:{}", enemy.0)));
        }
        for slot in we_society::muster::fill_ranks(&men) {
            let (Some(pid), Some(leader)) = (slot.who.person(), slot.leader.person()) else {
                continue;
            };
            let (unit, rank) = (unit_name(enemy, slot.unit), rank_of(slot.rank));
            let row = pids
                .iter()
                .position(|p| *p == pid)
                .and_then(|i| kits.as_ref()?.get(i).cloned());
            let Some(p) = st.people.get_mut(pid) else {
                continue;
            };
            if let Some(m) = p.ext.squad.as_mut() {
                m.leader = leader;
                if m.rank != rank {
                    m.rank = rank;
                    out.push(SimEvent::Enlisted {
                        who: pid,
                        unit,
                        rank,
                    });
                }
                continue;
            }
            let kit = row.is_some() || p.ext.issued.is_some();
            p.ext.squad = Some(SquadMembership {
                unit: unit.clone(),
                rank,
                leader,
                enemy,
                kit,
            });
            p.plan.where_ = WhereLabel::Squad;
            p.plan.goal = None;
            out.push(SimEvent::Enlisted {
                who: pid,
                unit,
                rank,
            });
            if let Some(row) = row {
                out.extend(issue_kit(st, or, pid, owner, &things_of(&row), at));
            }
            let me = ActorId::Person(pid);
            match camp {
                Some(camp) => st.whereabouts.relocate(me, camp, None, at),
                None => {
                    st.whereabouts.depart(me, at);
                }
            }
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
        urban: Some(s.urban_people()).filter(|n| *n > 0),
        size_tier: None,
        capital: false,
        iron_price: s.society.as_ref().map(|x| x.iron_price),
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

/// Allegiance from the settlement a person belongs to, wherever he is, and his squad (or muster card).
pub fn allegiance(st: &WorldState, pid: PersonId) -> Allegiance {
    let Some(p) = st.people.get(pid) else {
        return Allegiance::default();
    };
    let home = p.home_site();
    let site = st.sites.get(home);
    let now = site.and_then(|s| s.polity_now.as_ref());
    Allegiance {
        site: Some(home),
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

/// \[NEW\] How two countries stand to each other, from what the settlements know of them (`PolityNow`): a war known to
/// either makes enemies, else an alliance known to either makes allies. None = neither, or the same country.
pub fn polity_relation(
    st: &WorldState,
    a: PolityId,
    b: PolityId,
) -> Option<we_contracts::scales::SideRelationKind> {
    use we_contracts::scales::SideRelationKind as K;
    if a == b {
        return None;
    }
    let knows = |of: fn(&PolityNow) -> &BTreeSet<PolityId>| {
        st.sites
            .values()
            .filter_map(|s| s.polity_now.as_ref())
            .any(|n| (n.polity == a && of(n).contains(&b)) || (n.polity == b && of(n).contains(&a)))
    };
    if knows(|n| &n.wars) {
        Some(K::Enemy)
    } else if knows(|n| &n.allies) {
        Some(K::Ally)
    } else {
        None
    }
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

/// Adds the outcome of a skirmish to the war tally of the calendar year of `at` (w1 3.22.3).
pub fn apply_engagement(
    st: &mut WorldState,
    a: PolityId,
    b: PolityId,
    score_ppm: i64,
    losses_a: u64,
    losses_b: u64,
    at: Instant,
) {
    let (lo, hi, sign) = if a <= b { (a, b, 1) } else { (b, a, -1) };
    let t = st
        .society
        .outside
        .entry(at.year())
        .or_default()
        .wars
        .entry(format!("{}-{}", lo.0, hi.0))
        .or_default();
    t.score_ppm += sign * score_ppm;
    *t.losses.entry(a).or_default() += losses_a;
    *t.losses.entry(b).or_default() += losses_b;
}

/// \[NEW\] Share of the two armies that fought (`we_society::engagement::war_delta`). None = an army nobody knows.
pub fn skirmish_weight(
    st: &WorldState,
    or: Option<&WorldOracles>,
    a: PolityId,
    b: PolityId,
    engaged: u32,
    at: Instant,
) -> Option<f64> {
    let army = |c: PolityId| {
        let seen = st
            .sites
            .iter()
            .filter_map(|(_, s)| s.polity_now.as_ref())
            .find(|n| n.polity == c)
            .map(|n| n.army);
        seen.or_else(|| or?.polity_facts(c, at.year()).ok().map(|f| f.army))
    };
    let all = army(a)? + army(b)?;
    Some(if all == 0 {
        1.0
    } else {
        (f64::from(engaged) / all as f64).min(1.0)
    })
}

/// \[NEW\] A fine paid to a country, for its treasury: in person-years of output (12 reference incomes), times the people
/// each known resident stands for.
pub fn book_fine(
    st: &mut WorldState,
    to: Party,
    site: SiteId,
    paid: Money,
    at: Instant,
) -> Option<SimEvent> {
    let Party::Polity(c) = to else { return None };
    if paid.0 <= 0 {
        return None;
    }
    let known = st.residents(site).len() as f64;
    let s = st.sites.get(site)?;
    let year_coins = 12.0 * s.ref_income.0 as f64;
    if !(year_coins > 0.0) || !(known > 0.0) {
        return st.gap("sim.polity.fine_unscaled", format!("{site:?}"));
    }
    let milli = (1000.0 * paid.0 as f64 / year_coins * (s.population as f64 / known).max(1.0))
        .round() as i64;
    *st.society
        .outside
        .entry(at.year())
        .or_default()
        .fines_milli
        .entry(c)
        .or_default() += milli;
    None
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
    at: Instant,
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
                .and_then(|x| st.sites.get(x.home_site()))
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
    apply_engagement(st, war.0, war.1, ppm, loss(war.0), loss(war.1), at);
    Some(EngagementResult {
        tally,
        delta,
        side_ids,
    })
}

#[cfg(test)]
mod tests;
