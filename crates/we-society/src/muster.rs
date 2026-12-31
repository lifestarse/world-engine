//! Muster: raising a troop from a settlement; draft eligibility and squads (s04b E.1; w1 3.22).

use crate::culture::{Conscription, CulturePack, LevyRule, Rank};
use crate::rngx;
use crate::status::Norms;
use crate::tech::{tech, tier_of, SizeTier};
use crate::DOM_MUSTER;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::genesis::TechTier;
use we_contracts::scales::Sex;
use we_core::id::ActorId;

/// A "ten".
pub const UNIT_SIZE: usize = 10;
/// A "hundred"; the troop gets a Hundred-rank leader when n >= COMPANY / 2.
pub const COMPANY: usize = 100;
/// Iron per armour, kg (mail ~10 kg) \[unverified\].
pub const ARMOR_IRON_KG: f64 = 10.0;
/// (close, trust) of neighbours: the person subsystem's START\["neighbour"\].
pub const NEIGHBOR_TIE: (i32, i32) = (5, 10);
/// Everybody knows everybody in these tiers \[unverified; Dunbar ~150 suggested\].
pub const SMALL_TIERS: [SizeTier; 2] = [SizeTier::Hamlet, SizeTier::Village];
/// War mobilisation target, same as the polity war step (s04 B.4).
pub const WAR_ARMY_MULT: f64 = 1.8;
/// The armour gear key.
pub const ARMOR: &str = "armor";

/// What the muster needs to know about a settlement.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MusterSettlement {
    pub id: u32,
    pub population: u64,
    pub urban: Option<u64>,
    pub size_tier: Option<SizeTier>,
    pub capital: bool,
    /// Local iron price (None = no iron market).
    pub iron_price: Option<f64>,
    /// \[NEW\] What the arms of its land are made of; None = by the tier.
    pub metal: Option<String>,
}

/// Synthetic recruit id (seed, settlement, index).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RecruitId {
    pub seed: u64,
    pub settlement: u32,
    pub i: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recruit {
    pub id: RecruitId,
    pub age: u32,
    pub sex: Sex,
    pub occupation: String,
    pub rank: Rank,
    /// "<metal>:<kind>" weapons and ARMOR.
    pub gear: Vec<String>,
    pub unit: u32,
    pub home: u32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TieScope {
    Settlement,
    Unit,
}

/// Ties as a rule, never as pairs.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TieRule {
    pub start: (i32, i32),
    pub scope: TieScope,
    pub n: u32,
}

/// One ten.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MusterUnit {
    pub id: u32,
    pub first: u32,
    pub len: u32,
    pub leader: RecruitId,
}

/// \[NEW\] (bug E-1) a level of the decimal command tree above the tens: hundreds, thousands...
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Formation {
    pub rank: Rank,
    pub leader: RecruitId,
    /// Range of child indices (units for a Hundred, hundreds for a Thousand...).
    pub first: u32,
    pub len: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Muster {
    pub people: Vec<Recruit>,
    pub units: Vec<MusterUnit>,
    /// Hundreds, then thousands, then the host: each level groups ten of the level below.
    pub formations: Vec<Vec<Formation>>,
    pub leader: Option<RecruitId>,
    pub deputy_chain: Vec<RecruitId>,
    pub ties: TieRule,
    pub way: Conscription,
    /// How many of the asked size could not be raised.
    pub short: u32,
}

/// The most that a settlement can raise. The asked size is its part of the armed whom the state feeds (`muster_size`), so
/// before machines only those who fit the rule limit it; an age of machines has the share of its table.
pub fn muster_cap(population: u64, rule: &LevyRule, tier: TechTier) -> u64 {
    let share = if crate::power::holds_in(tier.index()) {
        eligible_share(rule)
    } else {
        tech(tier).army * WAR_ARMY_MULT
    };
    (population as f64 * share).floor() as u64
}

/// The levy rule of a conscription law with norm overrides.
pub fn levy_rule(way: Conscription, norms: Option<&Norms>, pack: &CulturePack) -> LevyRule {
    let mut r = pack.levy.get(&way).cloned().unwrap_or(LevyRule {
        age: (16, 50),
        sex: vec![Sex::Male],
    });
    // A pack row that CulturePack::errors() would flag is normalised rather than trusted: swapped ages
    // are put in order and an empty sex list falls back to men (muster never panics on a loaded pack).
    r.age = (r.age.0.min(r.age.1), r.age.0.max(r.age.1));
    if r.sex.is_empty() {
        r.sex = vec![Sex::Male];
    }
    if let Some(n) = norms {
        if let Some(a) = n.levy_age {
            r.age = (a.0.min(a.1), a.0.max(a.1));
        }
        if let Some(s) = n.levy_sex.as_ref().filter(|s| !s.is_empty()) {
            r.sex = s.clone();
        }
    }
    r
}

/// Draft eligibility (w1 3.22.2): sex in the rule and lo <= age <= hi.
pub fn draft_eligible(rule: &LevyRule, sex: Sex, age_y: f64) -> bool {
    rule.sex.contains(&sex) && age_y >= f64::from(rule.age.0) && age_y < f64::from(rule.age.1) + 1.0
}

/// \[NEW\] The oldest age of the survival-shaped age prior, years \[unverified\]; the same number as
/// `we_world::genesis::HH_MAX_AGE`.
pub const OLDEST_Y: f64 = 85.0;

/// \[NEW\] Share of the people of a settlement who fit a levy rule. Ages thin out linearly from birth to none at
/// `OLDEST_Y` (the prior of the genesis roster), and either sex is half of the people. A share of the whole
/// settlement: it does not depend on who of it is simulated.
pub fn eligible_share(rule: &LevyRule) -> f64 {
    let below = |a: f64| {
        let a = a.clamp(0.0, OLDEST_Y);
        (a - a * a / (2.0 * OLDEST_Y)) / (OLDEST_Y / 2.0)
    };
    let sexes = [Sex::Female, Sex::Male]
        .iter()
        .filter(|x| rule.sex.contains(x))
        .count() as f64
        / 2.0;
    (below(f64::from(rule.age.1) + 1.0) - below(f64::from(rule.age.0))).max(0.0) * sexes
}

/// Size of a settlement's contingent (w1 3.22.2): floor(army * settlement population / state population).
pub fn muster_size(state_army: f64, settlement_population: u64, state_population: f64) -> u32 {
    if !(state_population > 0.0) || !(state_army > 0.0) {
        return 0;
    }
    (state_army * settlement_population as f64 / state_population)
        .floor()
        .min(f64::from(u32::MAX)) as u32
}

fn rank_of_level(level: usize) -> Rank {
    match level {
        0 => Rank::Hundred,
        1 => Rank::Thousand,
        _ => Rank::Voivode,
    }
}

/// Head count a formation must cover for its leader to take the rank (s04b E.1 step 6: a Hundred at
/// n >= COMPANY / 2; bug E-1 extends it decimally: a Thousand at ten times that, a Voivode at a hundred times).
pub fn rank_min_heads(rank: Rank) -> usize {
    match rank {
        Rank::Private | Rank::Ten => 0,
        Rank::Hundred => COMPANY / 2,
        Rank::Thousand => 10 * COMPANY / 2,
        Rank::Voivode | Rank::Prince => 100 * COMPANY / 2,
    }
}

/// muster (s04b E.1). Draw domains: muster.age, muster.sex, muster.weapon (channels of one key).
pub fn muster(
    way: Conscription,
    norms: Option<&Norms>,
    s: &MusterSettlement,
    seed: u64,
    size: u32,
    tier: TechTier,
    pack: &CulturePack,
) -> Muster {
    let rule = levy_rule(way, norms, pack);
    let cap = muster_cap(s.population, &rule, tier);
    let n = u64::from(size).min(cap) as u32;
    let short = size - n;
    let armors = match s.iron_price {
        Some(p)
            if p > 0.0
                && s.metal
                    .as_ref()
                    .map_or(tier >= TechTier::Iron, |m| m == "iron") =>
        {
            (pack.kit_budget.get(&way).copied().unwrap_or(0.0) / (p * ARMOR_IRON_KG)).floor()
                as usize
        }
        _ => 0,
    };
    let k = rngx::key(seed, DOM_MUSTER, s.id);
    let of_tier = if tier >= TechTier::Iron {
        "iron"
    } else if tier >= TechTier::Bronze {
        "bronze"
    } else {
        "stone"
    };
    let metal = s.metal.as_deref().unwrap_or(of_tier);
    let default_pool = vec!["spear".to_string()];
    let pool = pack
        .weapons
        .get(&way)
        .filter(|p| !p.is_empty())
        .unwrap_or(&default_pool);
    let training = pack
        .training
        .get(&way)
        .cloned()
        .unwrap_or_else(|| "militiaman".to_string());
    let span = u64::from(rule.age.1 - rule.age.0) + 1;
    let mut people: Vec<Recruit> = (0..n)
        .map(|i| {
            let e = u64::from(i);
            Recruit {
                id: RecruitId {
                    seed,
                    settlement: s.id,
                    i,
                },
                age: rule.age.0 + rngx::pick(k, e, 0, span) as u32,
                sex: rule.sex[rngx::pick(k, e, 1, rule.sex.len() as u64) as usize],
                occupation: training.clone(),
                rank: Rank::Private,
                gear: vec![format!(
                    "{metal}:{}",
                    pool[rngx::pick(k, e, 2, pool.len() as u64) as usize]
                )],
                unit: i / UNIT_SIZE as u32,
                home: s.id,
            }
        })
        .collect();
    // Units: consecutive slices of ten; the ten-leader is the oldest (ties: larger index, bug E-8 numeric).
    let mut units = Vec::new();
    let mut first = 0usize;
    while first < people.len() {
        let len = UNIT_SIZE.min(people.len() - first);
        let boss = (first..first + len)
            .max_by_key(|i| (people[*i].age, *i))
            .unwrap_or(first);
        people[boss].rank = Rank::Ten;
        people[boss].occupation = "ten_leader".to_string();
        units.push(MusterUnit {
            id: units.len() as u32,
            first: first as u32,
            len: len as u32,
            leader: people[boss].id,
        });
        first += len;
    }
    // Chiefs: ten-leaders by (age desc, index).
    let mut chiefs: Vec<usize> = units.iter().map(|u| u.leader.i as usize).collect();
    chiefs.sort_by(|a, b| people[*b].age.cmp(&people[*a].age).then(a.cmp(b)));
    // Decimal tree above the tens: each formation is led by its most senior child leader.
    let mut formations: Vec<Vec<Formation>> = Vec::new();
    // Ranks follow the head count a formation covers, not its depth alone: a level is formed only while the
    // whole troop reaches the level's threshold, and a formation below it (a trailing one-man ten, say) keeps
    // its leader's rank instead of promoting him.
    let mut level_leaders: Vec<u32> = units.iter().map(|u| u.leader.i).collect();
    let mut level_heads: Vec<usize> = units.iter().map(|u| u.len as usize).collect();
    let mut level = 0usize;
    while people.len() >= rank_min_heads(rank_of_level(level)) {
        let mut row = Vec::new();
        let mut next = Vec::new();
        let mut next_heads = Vec::new();
        let mut f = 0usize;
        while f < level_leaders.len() {
            let len = 10.min(level_leaders.len() - f);
            let lead = level_leaders[f..f + len]
                .iter()
                .copied()
                .max_by(|a, b| {
                    people[*a as usize]
                        .rank
                        .cmp(&people[*b as usize].rank)
                        .then(people[*a as usize].age.cmp(&people[*b as usize].age))
                        .then(b.cmp(a))
                })
                .unwrap_or(level_leaders[f]);
            let heads: usize = level_heads[f..f + len].iter().sum();
            let level_rank = rank_of_level(level);
            if heads >= rank_min_heads(level_rank) && people[lead as usize].rank < level_rank {
                people[lead as usize].rank = level_rank;
                people[lead as usize].occupation = if level_rank == Rank::Hundred {
                    "hundred_leader".to_string()
                } else {
                    people[lead as usize].occupation.clone()
                };
            }
            let rank = people[lead as usize].rank;
            row.push(Formation {
                rank,
                leader: people[lead as usize].id,
                first: f as u32,
                len: len as u32,
            });
            next.push(lead);
            next_heads.push(heads);
            f += len;
        }
        formations.push(row);
        level_leaders = next;
        level_heads = next_heads;
        level += 1;
        if level_leaders.len() <= 1 {
            break;
        }
    }
    // Seniority: highest rank, then age, then index. The overall leader is the most senior chief.
    chiefs.sort_by(|a, b| {
        people[*b]
            .rank
            .cmp(&people[*a].rank)
            .then(people[*b].age.cmp(&people[*a].age))
            .then(a.cmp(b))
    });
    let leader = chiefs.first().map(|i| people[*i].id);
    let deputy_chain: Vec<RecruitId> = chiefs.iter().skip(1).map(|i| people[*i].id).collect();
    // Armour: chiefs first, then privates in order.
    let order: Vec<usize> = chiefs
        .iter()
        .copied()
        .chain((0..people.len()).filter(|i| people[*i].rank == Rank::Private))
        .collect();
    for i in order.into_iter().take(armors) {
        people[i].gear.push(ARMOR.to_string());
    }
    let small = match (s.size_tier, s.capital) {
        (Some(t), false) => SMALL_TIERS.contains(&t),
        _ => SMALL_TIERS.contains(&tier_of(s.urban.unwrap_or(s.population))),
    };
    let ties = TieRule {
        start: NEIGHBOR_TIE,
        scope: if small {
            TieScope::Settlement
        } else {
            TieScope::Unit
        },
        n,
    };
    Muster {
        people,
        units,
        formations,
        leader,
        deputy_chain,
        ties,
        way,
        short,
    }
}

impl Muster {
    fn has(&self, r: RecruitId) -> bool {
        self.people.get(r.i as usize).is_some_and(|p| p.id == r)
    }
    /// The tie between two recruits of this muster, if the rule gives one.
    pub fn tie(&self, a: RecruitId, b: RecruitId) -> Option<(i32, i32)> {
        if a == b || !self.has(a) || !self.has(b) {
            return None;
        }
        let same_unit = a.i / UNIT_SIZE as u32 == b.i / UNIT_SIZE as u32;
        (self.ties.scope == TieScope::Settlement || same_unit).then_some(self.ties.start)
    }
    /// Everybody 'p' is tied to: all others (Settlement) or the own unit (Unit).
    pub fn ties_of(&self, p: RecruitId) -> Vec<(RecruitId, (i32, i32))> {
        if !self.has(p) {
            return Vec::new();
        }
        let range = match self.ties.scope {
            TieScope::Settlement => 0..self.people.len(),
            TieScope::Unit => {
                let u = &self.units[(p.i as usize) / UNIT_SIZE];
                u.first as usize..(u.first + u.len) as usize
            }
        };
        range
            .filter(|i| *i != p.i as usize)
            .map(|i| (self.people[i].id, self.ties.start))
            .collect()
    }
}

/// Rank of a drafted person in a squad (w1 3.22.4: Captain = Hundred, Sergeant = Ten).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SquadSlot {
    pub who: ActorId,
    pub unit: u32,
    pub rank: Rank,
    pub leader: ActorId,
}

/// \[NEW\] One man of a troop as he stands: `unit` None = a newcomer.
#[derive(Clone, Debug, PartialEq)]
pub struct Standing {
    pub who: ActorId,
    pub age_y: f64,
    pub unit: Option<u32>,
    pub rank: Rank,
}

/// \[NEW\] Newcomers fill the units in id order, the lowest unit with a free place first; nobody changes his unit. The
/// boss of a unit is its highest rank, then its oldest (ties by the lower id), so a unit that lost its boss gets
/// another one. The leader is the first of the bosses by the same order, a Hundred when n >= COMPANY / 2.
/// Nobody loses a rank.
pub fn fill_ranks(men: &[Standing]) -> Vec<SquadSlot> {
    let mut m = men.to_vec();
    m.sort_by_key(|x| x.who);
    m.dedup_by(|a, b| a.who == b.who);
    let mut heads: BTreeMap<u32, usize> = BTreeMap::new();
    for u in m.iter().filter_map(|x| x.unit) {
        *heads.entry(u).or_insert(0) += 1;
    }
    let mut next = 0u32;
    for x in m.iter_mut().filter(|x| x.unit.is_none()) {
        while heads.get(&next).is_some_and(|n| *n >= UNIT_SIZE) {
            next += 1;
        }
        *heads.entry(next).or_insert(0) += 1;
        x.unit = Some(next);
    }
    let senior = |a: &Standing, b: &Standing| {
        a.rank
            .cmp(&b.rank)
            .then(a.age_y.total_cmp(&b.age_y))
            .then(b.who.cmp(&a.who))
    };
    let mut bosses: BTreeMap<u32, &Standing> = BTreeMap::new();
    for x in &m {
        let u = x.unit.unwrap_or(0);
        if bosses.get(&u).is_none_or(|b| senior(x, b).is_gt()) {
            bosses.insert(u, x);
        }
    }
    let Some(leader) = bosses.values().copied().max_by(|a, b| senior(a, b)) else {
        return Vec::new();
    };
    let big = m.len() >= COMPANY / 2;
    m.iter()
        .map(|x| {
            let unit = x.unit.unwrap_or(0);
            let boss = bosses.get(&unit).is_some_and(|b| b.who == x.who);
            let rank = if x.who == leader.who && big {
                x.rank.max(Rank::Hundred)
            } else if boss {
                x.rank.max(Rank::Ten)
            } else {
                x.rank
            };
            SquadSlot {
                who: x.who,
                unit,
                rank,
                leader: leader.who,
            }
        })
        .collect()
}

/// enlist (w1 3.22.4): drafted persons (id, age) of one enemy are cut into units of ten in id order; the
/// unit boss is the oldest (ties by id), the leader the oldest boss; Hundred if leader and n >= 50.
pub fn enlist(drafted: &[(ActorId, f64)]) -> Vec<SquadSlot> {
    fill_ranks(
        &drafted
            .iter()
            .map(|(who, age_y)| Standing {
                who: *who,
                age_y: *age_y,
                unit: None,
                rank: Rank::Private,
            })
            .collect::<Vec<_>>(),
    )
}

/// things_of (w1 3.22.5): "<metal>:<kind>" -> kind; armour -> mail + helmet; a one-grip weapon without a
/// listed shield adds one round shield; unknown names are kept.
pub fn things_of(gear: &[String]) -> Vec<String> {
    const ONE_GRIP: [&str; 4] = ["sword", "axe", "mace", "club"];
    let mut out: Vec<String> = Vec::new();
    for g in gear {
        if g == ARMOR {
            out.push("mail".to_string());
            out.push("helmet".to_string());
        } else {
            out.push(g.split_once(':').map_or(g.as_str(), |x| x.1).to_string());
        }
    }
    if out.iter().any(|x| ONE_GRIP.contains(&x.as_str()))
        && !out.iter().any(|x| x.contains("shield"))
    {
        out.push("round_shield".to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack() -> &'static CulturePack {
        CulturePack::default_pack()
    }
    fn town() -> MusterSettlement {
        MusterSettlement {
            id: 7,
            population: 3000,
            iron_price: Some(10.0),
            ..Default::default()
        }
    }

    #[test]
    fn feudal_town() {
        let small = MusterSettlement {
            population: 366,
            ..town()
        };
        let m = muster(
            Conscription::Feudal,
            None,
            &small,
            1,
            1000,
            TechTier::Medieval,
            pack(),
        );
        assert_eq!(
            m,
            muster(
                Conscription::Feudal,
                None,
                &small,
                1,
                1000,
                TechTier::Medieval,
                pack()
            )
        );
        // Men of 18 to 45 are a fifth of the people; with machines the table has its share.
        let rule = levy_rule(Conscription::Feudal, None, pack());
        assert_eq!(muster_cap(366, &rule, TechTier::Medieval), 75);
        assert_eq!(
            muster_cap(3000, &rule, TechTier::Modern),
            (3000.0 * tech(TechTier::Modern).army * WAR_ARMY_MULT).floor() as u64
        );
        assert_eq!((m.people.len(), m.short), (75, 925));
        assert_eq!(
            m.people.iter().filter(|p| p.rank == Rank::Hundred).count(),
            1
        );
        assert_eq!(
            m.people
                .iter()
                .filter(|p| p.gear.iter().any(|g| g == ARMOR))
                .count(),
            4
        );
        let m = muster(
            Conscription::Feudal,
            None,
            &town(),
            1,
            25,
            TechTier::Medieval,
            pack(),
        );
        assert_eq!(m.units.len(), 3);
        assert!(m.leader.is_some() && m.deputy_chain.len() == 2);
        assert!(m
            .people
            .iter()
            .all(|p| (18..=45).contains(&p.age) && p.gear[0].starts_with("iron:")));
        assert!(m.people.iter().all(|p| !m.ties_of(p.id).is_empty()));
        assert!(
            m.people.iter().all(|p| p.rank <= Rank::Ten),
            "no hundred below 50 men"
        );
        for u in &m.units {
            let boss = &m.people[u.leader.i as usize];
            assert!((u.first..u.first + u.len).all(|i| m.people[i as usize].age <= boss.age));
        }
    }

    #[test]
    fn tie_scopes() {
        let village = MusterSettlement {
            id: 2,
            population: 1500,
            size_tier: Some(SizeTier::Village),
            ..Default::default()
        };
        let m = muster(
            Conscription::Levy,
            None,
            &village,
            1,
            20,
            TechTier::Medieval,
            pack(),
        );
        assert_eq!(m.ties.scope, TieScope::Settlement);
        assert_eq!(m.tie(m.people[0].id, m.people[19].id), Some((5, 10)));
        assert_eq!(m.ties_of(m.people[0].id).len(), 19);
        let metro = MusterSettlement {
            id: 3,
            population: 300_000,
            size_tier: Some(SizeTier::Metropolis),
            capital: true,
            ..Default::default()
        };
        let m = muster(
            Conscription::Levy,
            None,
            &metro,
            1,
            45,
            TechTier::Medieval,
            pack(),
        );
        assert_eq!(m.people.len(), 45);
        assert_eq!(m.tie(m.people[0].id, m.people[44].id), None);
        assert!(m.tie(m.people[0].id, m.people[1].id).is_some());
        assert_eq!(
            muster(
                Conscription::Levy,
                None,
                &MusterSettlement::default(),
                1,
                10,
                TechTier::Medieval,
                pack()
            )
            .people
            .len(),
            0
        );
        let no_id = MusterSettlement {
            population: 3000,
            ..Default::default()
        };
        assert_eq!(
            muster(
                Conscription::Levy,
                None,
                &no_id,
                1,
                10,
                TechTier::Medieval,
                pack()
            )
            .people
            .len(),
            10
        );
    }

    #[test]
    fn big_host_has_a_tree_and_no_pairs() {
        let big = MusterSettlement {
            id: 1,
            population: 9_000_000,
            ..Default::default()
        };
        let m = muster(
            Conscription::Standing,
            None,
            &big,
            5,
            20_000,
            TechTier::Modern,
            pack(),
        );
        assert_eq!(m.people.len(), 20_000);
        assert_eq!(m.units.len(), 2000);
        assert_eq!(
            m.formations.iter().map(|f| f.len()).collect::<Vec<_>>(),
            vec![200, 20, 2, 1]
        );
        assert!(m.ties_of(m.people[123].id).len() <= 9);
        assert!(m.deputy_chain.len() < m.people.len());
        let top = &m.people[m.leader.unwrap().i as usize];
        assert_eq!(top.rank, Rank::Voivode);
        assert!(m.people.iter().all(|p| (18..=35).contains(&p.age)));
    }

    fn top_rank(m: &Muster) -> Rank {
        m.people
            .iter()
            .map(|p| p.rank)
            .max()
            .unwrap_or(Rank::Private)
    }

    #[test]
    fn ranks_follow_the_head_count_not_the_depth() {
        let big = MusterSettlement {
            id: 1,
            population: 9_000_000,
            ..Default::default()
        };
        let raise = |n: u32| {
            muster(
                Conscription::Standing,
                None,
                &big,
                5,
                n,
                TechTier::Modern,
                pack(),
            )
        };
        // ~101 men: a Hundred leads, no Thousand (s04b E.1 step 6).
        let m = raise(101);
        assert_eq!(m.people.len(), 101);
        assert_eq!(top_rank(&m), Rank::Hundred);
        assert_eq!(
            m.people.iter().filter(|p| p.rank == Rank::Hundred).count(),
            1,
            "the one-man trailing ten is not a Hundred"
        );
        assert_eq!(m.people[m.leader.unwrap().i as usize].rank, Rank::Hundred);
        let trailing = m.units.last().unwrap();
        assert_eq!(trailing.len, 1);
        assert_eq!(m.people[trailing.leader.i as usize].rank, Rank::Ten);
        assert!(m
            .formations
            .iter()
            .flatten()
            .all(|f| m.people[f.leader.i as usize].rank == f.rank));
        // 60 men: one Hundred.
        let m = raise(60);
        assert_eq!(
            m.people.iter().filter(|p| p.rank == Rank::Hundred).count(),
            1
        );
        assert_eq!(top_rank(&m), Rank::Hundred);
        // 49 men: nobody above Ten.
        assert_eq!(top_rank(&raise(49)), Rank::Ten);
        // 600 men: six Hundreds under a Thousand.
        let m = raise(600);
        assert_eq!(top_rank(&m), Rank::Thousand);
        assert_eq!(
            m.people.iter().filter(|p| p.rank == Rank::Thousand).count(),
            1
        );
        assert_eq!(
            m.people.iter().filter(|p| p.rank >= Rank::Hundred).count(),
            6
        );
        assert_eq!(m.people[m.leader.unwrap().i as usize].rank, Rank::Thousand);
        // 499 men: Hundreds only.
        assert_eq!(top_rank(&raise(499)), Rank::Hundred);
        // 1005 men: the trailing half-ten under its own formation is never promoted.
        let m = raise(1005);
        assert_eq!(top_rank(&m), Rank::Thousand);
        assert_eq!(
            m.people.iter().filter(|p| p.rank == Rank::Hundred).count(),
            9
        );
        assert_eq!(
            m.people[m.units.last().unwrap().leader.i as usize].rank,
            Rank::Ten
        );
    }

    #[test]
    fn norms_draft_and_things() {
        let n = Norms {
            levy_age: Some((20, 30)),
            levy_sex: Some(vec![Sex::Female, Sex::Male]),
            ..Default::default()
        };
        let m = muster(
            Conscription::Levy,
            Some(&n),
            &town(),
            3,
            40,
            TechTier::Bronze,
            pack(),
        );
        assert!(m
            .people
            .iter()
            .all(|p| (20..=30).contains(&p.age) && p.gear[0].starts_with("bronze:")));
        assert!(m.people.iter().any(|p| p.sex == Sex::Female));
        // The arms are of the metal its land works, whatever the tier.
        let copper = MusterSettlement {
            metal: Some("copper".to_string()),
            ..town()
        };
        let m = muster(
            Conscription::Levy,
            None,
            &copper,
            3,
            40,
            TechTier::Iron,
            pack(),
        );
        assert!(m.people.iter().all(|p| p.gear[0].starts_with("copper:")));
        let rule = levy_rule(Conscription::Levy, None, pack());
        assert!(draft_eligible(&rule, Sex::Male, 16.0) && draft_eligible(&rule, Sex::Male, 50.9));
        assert!(
            !draft_eligible(&rule, Sex::Male, 51.0) && !draft_eligible(&rule, Sex::Female, 30.0)
        );
        assert_eq!(muster_size(1000.0, 3000, 100_000.0), 30);
        let t = |v: &[&str]| things_of(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            t(&["iron:sword", "armor"]),
            vec!["sword", "mail", "helmet", "round_shield"]
        );
        assert_eq!(t(&["iron:boar_spear"]), vec!["boar_spear"]);
        assert_eq!(t(&["thing"]), vec!["thing"]);
    }

    #[test]
    fn a_bad_pack_row_is_normalised_not_a_panic() {
        let mut bad = pack().clone();
        bad.levy.insert(
            Conscription::Levy,
            LevyRule {
                age: (40, 18),
                sex: vec![],
            },
        );
        let m = muster(
            Conscription::Levy,
            None,
            &town(),
            3,
            30,
            TechTier::Medieval,
            &bad,
        );
        assert_eq!(m.people.len(), 30);
        assert!(m
            .people
            .iter()
            .all(|p| (18..=40).contains(&p.age) && p.sex == Sex::Male));
    }

    #[test]
    fn squads() {
        use we_core::id::PersonId;
        let d: Vec<(ActorId, f64)> = (0..60u64)
            .map(|i| (ActorId::Person(PersonId(i)), 20.0 + (i % 7) as f64))
            .collect();
        let s = enlist(&d);
        assert_eq!(s.len(), 60);
        assert_eq!(s.iter().filter(|x| x.rank == Rank::Hundred).count(), 1);
        assert_eq!(s.iter().filter(|x| x.rank == Rank::Ten).count(), 5);
        assert!(s.iter().all(|x| x.leader == s[0].leader));
        assert!(enlist(&d[..12]).iter().all(|x| x.rank != Rank::Hundred));
    }

    /// Hand values: men 16..=50 are (51 - 51^2/170) - (16 - 16^2/170) = 21.205882 of 42.5 of their sex.
    #[test]
    fn the_eligible_share_is_that_of_the_age_prior() {
        let men = LevyRule {
            age: (16, 50),
            sex: vec![Sex::Male],
        };
        assert!(
            (eligible_share(&men) - 0.249_481).abs() < 1e-6,
            "{}",
            eligible_share(&men)
        );
        let both = LevyRule {
            age: (16, 50),
            sex: vec![Sex::Female, Sex::Male],
        };
        assert!(
            (eligible_share(&both) - 0.498_962).abs() < 1e-6,
            "{}",
            eligible_share(&both)
        );
        // Everybody fits a rule without limits, nobody a rule of ages no one reaches.
        assert!(
            (eligible_share(&LevyRule {
                age: (0, 200),
                sex: vec![Sex::Female, Sex::Male]
            }) - 1.0)
                .abs()
                < 1e-12
        );
        assert_eq!(
            eligible_share(&LevyRule {
                age: (90, 99),
                sex: vec![Sex::Male]
            }),
            0.0
        );
    }

    #[test]
    fn newcomers_do_not_disturb_the_units() {
        use we_core::id::PersonId;
        let who = |i: u64| ActorId::Person(PersonId(i));
        let new = |i: u64, age_y: f64| Standing {
            who: who(i),
            age_y,
            unit: None,
            rank: Rank::Private,
        };
        let first = fill_ranks(
            &(1..=12u64)
                .map(|i| new(i, 20.0 + i as f64))
                .collect::<Vec<_>>(),
        );
        let slot = |s: &[SquadSlot], i: u64| s.iter().find(|x| x.who == who(i)).cloned().unwrap();
        for i in 1..=12u64 {
            let x = slot(&first, i);
            assert_eq!(x.unit, u32::from(i > 10), "man {i}");
            assert_eq!(
                x.rank,
                if i == 10 || i == 12 {
                    Rank::Ten
                } else {
                    Rank::Private
                },
                "man {i}"
            );
            assert_eq!(x.leader, who(12));
        }
        // The troop as it stands, less one man perhaps, and a recruit of 49.
        let again = |gone: Option<u64>| {
            let mut men: Vec<Standing> = (1..=12u64)
                .filter(|i| Some(*i) != gone)
                .map(|i| {
                    let x = slot(&first, i);
                    Standing {
                        who: x.who,
                        age_y: 20.0 + i as f64,
                        unit: Some(x.unit),
                        rank: x.rank,
                    }
                })
                .collect();
            men.push(new(13, 49.0));
            fill_ranks(&men)
        };
        let s = again(Some(10));
        assert_eq!((slot(&s, 13).unit, slot(&s, 13).rank), (0, Rank::Ten));
        for i in (1..=12u64).filter(|i| *i != 10) {
            assert_eq!(
                slot(&s, i).unit,
                slot(&first, i).unit,
                "man {i} changed his unit"
            );
            assert_eq!(
                slot(&s, i).rank,
                slot(&first, i).rank,
                "man {i} changed his rank"
            );
        }
        assert!(
            s.iter().all(|x| x.leader == who(12)),
            "a Ten of 32 goes before a private of 49"
        );
        let s = again(None);
        assert_eq!((slot(&s, 13).unit, slot(&s, 13).rank), (1, Rank::Private));
        assert!(fill_ranks(&[]).is_empty());
    }
}
