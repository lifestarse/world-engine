//! \[NEW\] What goes from mouth to mouth: the words of a people, and what it tells of the things it meets and cannot explain.
//! Both are heard from parents and neighbours. A child says most of it as it was said to it and some of it otherwise, so
//! provinces that seldom meet drift apart; who comes along the roads or marries over the border brings the sayings of his
//! home, so those that meet often stay alike. When a people finds a way to live by which the land keeps many more, it
//! spreads over it and its speech with it.
//!
//! A language is a name for provinces that still understand one another, a faith for those that tell the same, and their
//! number is not given. From the industrial tier on the older rule of the map stands (`PolityGeo::build`).

use crate::carriage::left_of_worth;
use crate::geo::{dijkstra, PolityGeo};
use crate::rngx::{key, mix, unit};
use crate::surface::Surface;
use crate::tech::tech;
use crate::DOM_CULTURE;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_contracts::genesis::TechTier;
use we_contracts::keys::SpecKey;
use we_contracts::polity::{Creed, Tellings, Tongue, Tongues};
use we_core::id::WorldSeed;
use we_core::math;

/// Everyday words that are followed.
const WORDS: usize = 60;
/// Part of the everyday words that a people says otherwise after a year: 14 % in a thousand years (Swadesh 1955). It is a
/// human one whose words carry all of a thought.
const NEW_WORD_Y: f64 = 1.5e-4;
/// \[A\] The same for a tale about something that is met as often as anything else.
const NEW_TALE_Y: f64 = 3.0e-4;
/// \[A\] Years of a generation: what a child hears it says for life.
const GENERATION_Y: f64 = 25.0;
/// \[A\] The part of what a child hears that comes from the people of a province next door that lies no way off at all:
/// by guests, by carriers, and by those who married over the border.
const NEXT_DOOR: f64 = 0.15;
/// \[A\] The part of the everyday words that he would take over so: these are learned from a mother before all others.
const OF_STRANGERS: f64 = 0.25;
/// \[A\] A people that finds a better way to live spreads over the land so fast, km a year (the first fields of Europe:
/// Ammerman and Cavalli-Sforza 1971).
const SPREADS_KM_Y: f64 = 1.0;
/// \[A\] Below this part of common words two do not understand each other: two languages.
const ONE_SPEECH: f64 = 0.75;
/// \[A\] Below it nobody hears that they were ever one: two families.
const ONE_FAMILY: f64 = 0.12;
/// \[A\] Those who tell so much alike hold one faith.
const ONE_FAITH: f64 = 0.55;
/// Years after which nothing is left of what was said at first: no use to begin earlier.
pub const FORGOTTEN_Y: f64 = 20_000.0;
/// Years of a step.
const STEP_Y: f64 = 100.0;
/// \[A\] Who tells a thing anew lays it half the time at its own door, and else at that of one that already answers for much;
/// the more so, the easier it is told.
const OWN_DOOR: f64 = 0.5;
const PULL: f64 = 1.5;
/// \[A\] The part of the new tales by the crafts of a tier that say: it goes by itself.
const BY_ITSELF: [f64; 7] = [0.0, 0.01, 0.03, 0.05, 0.12, 0.3, 0.5];
/// \[A\] The part of the whole that makes one power the only one, or two of them the only two.
const ALONE: f64 = 0.75;
/// \[A\] A ware that is worth its way: by it the reach of carriers is told.
const DEAR: &str = "cloth";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unknown {
    weighs: f64,
    realm: String,
    #[serde(rename = "as")]
    named: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    #[serde(rename = "about")]
    _about: String,
    unknowns: BTreeMap<String, Unknown>,
}

#[allow(clippy::panic)]
fn unknowns() -> &'static BTreeMap<String, Unknown> {
    static DATA: OnceLock<Data> = OnceLock::new();
    &DATA
        .get_or_init(
            || match serde_json::from_str(include_str!("../data/tales.json")) {
                Ok(d) => d,
                Err(e) => panic!("embedded tales.json is invalid: {e}"),
            },
        )
        .unknowns
}

/// What the sky of a planet shows.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sky {
    /// How far its axis leans, as the sine of the angle: the sun goes away for the winter.
    pub leans: f64,
    /// A moon counts the months.
    pub moon: bool,
}

/// Who tells and since when.
#[derive(Copy, Clone, Debug)]
pub struct Tellers<'a> {
    pub sky: Sky,
    /// How much of a thought the signals of the kind carry, 0..1 (`MindCard::words`).
    pub words: f64,
    /// Human years the kind lives through in one (`crate::people::pace`).
    pub pace: f64,
    /// The ways to live it went through, the oldest first: years before the map, and the tier.
    pub ages: &'a [(f64, TechTier)],
    pub seed: u64,
    /// The year of the map.
    pub year: i64,
}

/// What they tell in the year of the map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Told {
    pub year: i64,
    pub lang: Vec<u32>,
    pub faith: Vec<u32>,
    pub lore: Tellings,
    /// Per province and neighbour (as `PolityGeo::padj`): how often in a year the neighbour's tales take the place of its own.
    pub hears: Vec<Vec<f64>>,
    /// How often in a year a province has told itself out of the faith of the others.
    pub parts: f64,
}

/// How much of what a child of `p` hears comes from a neighbour `days` off, whose people are `many` times those of `p`.
fn heard(tier: TechTier, days: f64, by_water: f64, many: f64) -> f64 {
    let left = SpecKey::new(DEAR).map_or(0.0, |s| left_of_worth(tier, days, by_water, &s));
    NEXT_DOOR * left / (1.0 + days) * 2.0 * many / (1.0 + many)
}

/// How much each unknown is on the minds of a province.
fn met(s: &Surface, g: &PolityGeo, sky: Sky, p: usize) -> Vec<f64> {
    let pr = &g.provs[p];
    let n = pr.cells.len().max(1) as f64;
    let mean = |f: &dyn Fn(usize) -> f64| pr.cells.iter().map(|c| f(*c as usize)).sum::<f64>() / n;
    let part = |f: &dyn Fn(usize) -> bool| mean(&|c| f64::from(u8::from(f(c))));
    let near = |f: &dyn Fn(usize) -> bool| part(&|c| s.nbr[c].iter().any(|j| f(*j as usize)));
    let crowd = pr.k / pr.area_km2.max(1.0);
    let rain = mean(&|c| s.precip_mm[c]);
    let fields = 1.0 - math::exp(-crowd / 3.0);
    let w: Vec<f64> = unknowns()
        .iter()
        .map(|(k, u)| {
            u.weighs
                * match k.as_str() {
                    "sickness" => 0.3 + 0.7 * crowd / (crowd + 10.0),
                    "harvest" => fields / pr.most[g.tier.index()].max(0.5),
                    "sun" => {
                        0.3 + 0.7 * sky.leans * mean(&|c| math::sin(math::to_rad(s.lat[c])).abs())
                            / 0.4
                    }
                    "months" => f64::from(u8::from(sky.moon)),
                    "storm" => rain / (rain + 1000.0),
                    "drought" => 300.0 / (300.0 + rain),
                    "quake" => part(&|c| s.boundary[c] > 0),
                    "fire_mountain" => mean(&|c| s.volcano[c]).min(1.0),
                    "sea" => near(&|c| s.sea[c]),
                    "flood" => part(&|c| s.river[c]),
                    "wild" => 1.0 - 0.8 * fields,
                    _ => 1.0,
                }
        })
        .collect();
    let all: f64 = w.iter().sum();
    w.iter().map(|x| x / all.max(1e-9)).collect()
}

/// A saying: which one, and for a tale the unknown at whose door it lays the thing (past the last: it goes by itself).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct Saying {
    said: u32,
    by: u8,
}

/// The change of an age: when it begins (steps), its ways, and where the people come from that found them.
struct Age {
    from: f64,
    tier: TechTier,
    /// Per province: the step in which they come, the province they come from and the part of its people they then are.
    comers: Vec<(f64, u32, f64)>,
}

pub fn told(s: &Surface, g: &PolityGeo, t: &Tellers) -> Told {
    let np = g.provs.len();
    let nu = unknowns().len();
    let slots = WORDS + nu;
    let met: Vec<Vec<f64>> = (0..np).map(|p| met(s, g, t.sky, p)).collect();
    let pace = t.pace.max(0.01);
    let begun = t.ages.first().map_or(FORGOTTEN_Y, |a| a.0 * pace);
    let steps = (begun.min(FORGOTTEN_Y) / STEP_Y).ceil().max(1.0);
    let ages = ages(g, t, steps, pace);

    let mut now: Vec<Saying> = (0..np * slots)
        .map(|i| Saying {
            said: 0,
            by: (i % slots).saturating_sub(WORDS) as u8,
        })
        .collect();
    let mut next = now.clone();
    let mut hears: Vec<Vec<f64>> = Vec::new();
    let mut age = usize::MAX;
    let words = t.words.clamp(0.05, 1.0);
    let (new_word, new_tale) = (NEW_WORD_Y * STEP_Y / words, NEW_TALE_Y * STEP_Y / words);
    for step in 0..steps as usize {
        let at = step as f64;
        let a = ages.iter().rposition(|a| a.from <= at).unwrap_or(0);
        if a != age {
            age = a;
            hears = hearing(g, ages[a].tier);
        }
        let k = key(t.seed, DOM_CULTURE, ("told", step as u64));
        for p in 0..np {
            let come = (ages[..=a].iter())
                .filter_map(|x| x.comers.get(p))
                .find(|c| c.0 >= at && c.0 < at + 1.0);
            // Newcomers bring what they said at home, and the part of the others who learn it is theirs of the people.
            let mut doors = [0.0f64; 256];
            for u in 0..nu {
                doors[usize::from(now[p * slots + WORDS + u].by)] += met[p][u];
            }
            for i in 0..slots {
                let here = p * slots + i;
                let e = here as u64;
                next[here] = now[here];
                if let Some((_, from, part)) = come {
                    if unit(k, e, 1) < *part {
                        next[here] = now[*from as usize * slots + i];
                        continue;
                    }
                }
                let mut x = unit(k, e, 0);
                let u = i.checked_sub(WORDS);
                let per = STEP_Y / GENERATION_Y * u.map_or(OF_STRANGERS, |_| 1.0);
                let q = g.padj[p].iter().zip(&hears[p]).find(|(_, h)| {
                    x -= **h * per;
                    x < 0.0
                });
                if let Some(((q, _), _)) = q {
                    next[here] = now[*q as usize * slots + i];
                    continue;
                }
                // What is met seldom is told seldom, and what is told seldom changes.
                let new = u.map_or(new_word, |u| {
                    new_tale / (met[p][u] * nu as f64).clamp(0.25, 4.0)
                });
                if x < new {
                    let by = u.map_or(0, |u| {
                        door(&doors[..=nu], u, ages[a].tier, unit(k, e, 2), unit(k, e, 3))
                    });
                    next[here] = Saying {
                        said: (mix(k, e, 4) >> 32) as u32 | 1,
                        by,
                    };
                }
            }
        }
        std::mem::swap(&mut now, &mut next);
    }

    let row = |p: usize| &now[p * slots..(p + 1) * slots];
    let words_shared = |a: usize, b: usize| {
        let same = row(a)[..WORDS].iter().zip(&row(b)[..WORDS]);
        same.filter(|(x, y)| x == y).count() as f64 / WORDS as f64
    };
    let tales_shared = |a: usize, b: usize| {
        let pairs = row(a)[WORDS..].iter().zip(&row(b)[WORDS..]);
        let same = pairs.zip(met[a].iter().zip(&met[b]));
        same.filter(|((x, y), _)| x == y)
            .map(|(_, (m, n))| 0.5 * (m + n))
            .sum::<f64>()
    };
    let (lang, speakers) = alike(g, &words_shared, ONE_SPEECH);
    let (faith, tellers) = alike(g, &tales_shared, ONE_FAITH);
    let mut tongues = tree(&speakers, &words_shared);
    for (l, p) in speakers.iter().enumerate() {
        let near = g.padj[*p].iter().map(|(q, _)| *q as usize);
        let strange = near.filter(|q| tongues.0[lang[*q] as usize].family != tongues.0[l].family);
        let most = strange.map(|q| (lang[q], words_shared(*p, q)));
        tongues.0[l].lent =
            (most.max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))).filter(|m| m.1 > 0.0);
    }
    let creeds = tellers
        .iter()
        .map(|p| creed(&row(*p)[WORDS..], &met[*p]))
        .collect();
    let hears = (0..np)
        .map(|p| hears[p].iter().map(|h| h * pace / GENERATION_Y).collect())
        .collect();
    let keys = || unknowns().keys().cloned();
    Told {
        year: t.year,
        lang,
        faith,
        lore: Tellings {
            tongues,
            creeds,
            met: met
                .iter()
                .map(|m| keys().zip(m.iter().copied()).collect())
                .collect(),
        },
        hears,
        parts: NEW_TALE_Y / words * pace / (1.0 - ONE_FAITH),
    }
}

/// The tree of the languages of a map as the names are made of it.
pub fn languages(seed: WorldSeed, tongues: &Tongues) -> we_names::LanguageTree {
    let row = |t: &Tongue| {
        let centuries = -math::ln(t.kept.max(1e-3)) / (NEW_WORD_Y * 100.0);
        (
            t.family,
            t.parent,
            math::round(centuries).clamp(1.0, 999.0) as u16,
        )
    };
    let rows: Vec<_> = tongues.0.iter().map(row).collect();
    we_names::LanguageTree::of_rows(seed, we_core::time::Instant::at_minute(0), &rows)
}

/// How much of what a child hears comes from each neighbour, by the ways of a tier.
fn hearing(g: &PolityGeo, tier: TechTier) -> Vec<Vec<f64>> {
    let i = tier.index();
    let slower = tech(g.tier).kmd / tech(tier).kmd;
    let people = |p: usize| g.provs[p].keeps[i].max(1.0);
    let mut boats: BTreeMap<(u32, u32), f64> = BTreeMap::new();
    for r in &g.roads {
        let (a, b) = (g.sites[r.a as usize].prov, g.sites[r.b as usize].prov);
        for way in [(a, b), (b, a)] {
            let most = boats.entry(way).or_insert(0.0);
            *most = most.max(r.by_water);
        }
    }
    (0..g.provs.len())
        .map(|p| {
            let row = g.padj[p].iter();
            row.map(|(q, d)| {
                let wet = boats.get(&(p as u32, *q)).copied().unwrap_or(0.0);
                heard(tier, d * slower, wet, people(*q as usize) / people(p))
            })
            .collect()
        })
        .collect()
}

/// The ages of a people in steps from the first, each with the spread of those who found its ways.
fn ages(g: &PolityGeo, t: &Tellers, steps: f64, pace: f64) -> Vec<Age> {
    let mut before: Option<TechTier> = None;
    let mut out = Vec::new();
    for (ago, tier) in t.ages {
        let from = (steps - ago * pace / STEP_Y).max(0.0);
        let mut comers = Vec::new();
        if let Some(old) = before.filter(|_| ago * pace / STEP_Y < steps) {
            let (o, n) = (old.index(), tier.index());
            let more = |p: usize| {
                let k = &g.provs[p].keeps;
                (1.0 - k[o] / k[n].max(1e-9)).clamp(0.0, 1.0)
            };
            let gains = |p: usize| more(p) * g.provs[p].keeps[n];
            let first =
                (0..g.provs.len()).max_by(|a, b| gains(*a).total_cmp(&gains(*b)).then(b.cmp(a)));
            if let Some(first) = first {
                let years = tech(g.tier).kmd / SPREADS_KM_Y;
                let (at, _, by) = dijkstra(
                    g.provs.len(),
                    &[(first as u32, 0)],
                    f64::INFINITY,
                    &|p, out| {
                        out.extend(g.padj[p].iter().map(|(q, d)| (*q, d * years)));
                    },
                );
                comers = (0..g.provs.len())
                    .map(|p| match by[p] {
                        q if q >= 0 => (from + at[p] / STEP_Y, q as u32, more(p)),
                        _ => (f64::INFINITY, 0, 0.0),
                    })
                    .collect();
            }
        }
        out.push(Age {
            from,
            tier: *tier,
            comers,
        });
        before = Some(*tier);
    }
    if out.is_empty() {
        out.push(Age {
            from: 0.0,
            tier: g.tier,
            comers: Vec::new(),
        });
    }
    out
}

/// At whose door a thing is laid that is told anew.
fn door(doors: &[f64], own: usize, tier: TechTier, by_itself: f64, x: f64) -> u8 {
    let nobody = doors.len() - 1;
    if by_itself < BY_ITSELF[tier.index()] {
        return nobody as u8;
    }
    if x < OWN_DOOR {
        return own as u8;
    }
    let pull = |d: &f64| math::powf(*d, PULL);
    let all: f64 = doors[..nobody].iter().map(pull).sum();
    let mut x = (x - OWN_DOOR) / (1.0 - OWN_DOOR) * all;
    for (i, d) in doors[..nobody].iter().enumerate() {
        x -= pull(d);
        if x < 0.0 {
            return i as u8;
        }
    }
    own as u8
}

/// Groups of provinces that lie together and share at least `least` with the most peopled of them: the group of each province
/// and the first of each group.
fn alike(
    g: &PolityGeo,
    shared: &dyn Fn(usize, usize) -> f64,
    least: f64,
) -> (Vec<u32>, Vec<usize>) {
    let np = g.provs.len();
    let mut order: Vec<usize> = (0..np).collect();
    order.sort_by(|a, b| g.provs[*b].k.total_cmp(&g.provs[*a].k).then(a.cmp(b)));
    let mut group = vec![u32::MAX; np];
    let mut first = Vec::new();
    for lead in order {
        if group[lead] != u32::MAX {
            continue;
        }
        let id = first.len() as u32;
        first.push(lead);
        group[lead] = id;
        let mut edge = vec![lead];
        while let Some(p) = edge.pop() {
            for (q, _) in &g.padj[p] {
                let q = *q as usize;
                if group[q] == u32::MAX && shared(lead, q) >= least {
                    group[q] = id;
                    edge.push(q);
                }
            }
        }
    }
    (group, first)
}

/// The tree of the languages by what each pair of them still shares: the closest parted last.
fn tree(speakers: &[usize], shared: &dyn Fn(usize, usize) -> f64) -> Tongues {
    let n = speakers.len();
    // The widest spanning tree (Prim): the pairs by which the languages hang together.
    let mut best: Vec<(f64, usize)> = vec![(-1.0, 0); n];
    let mut joined = vec![false; n];
    let mut pairs = Vec::new();
    let mut last = 0;
    for _ in 1..n {
        joined[last] = true;
        for i in (0..n).filter(|i| !joined[*i]) {
            let x = shared(speakers[last], speakers[i]);
            if x > best[i].0 {
                best[i] = (x, last);
            }
        }
        let next = (0..n)
            .filter(|i| !joined[*i])
            .max_by(|a, b| best[*a].0.total_cmp(&best[*b].0).then(b.cmp(a)));
        let Some(i) = next else { break };
        pairs.push((best[i].0, best[i].1, i));
        last = i;
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    // Rows: the living languages, then the dead ones they came from.
    let mut rows: Vec<(Option<usize>, f64)> = vec![(None, 1.0); n];
    let root = |rows: &[(Option<usize>, f64)], mut i: usize| {
        while let Some(up) = rows[i].0 {
            i = up;
        }
        i
    };
    let mut height = vec![1.0f64; n];
    for (x, a, b) in pairs.into_iter().filter(|p| p.0 >= ONE_FAMILY) {
        let (a, b) = (root(&rows, a), root(&rows, b));
        let up = rows.len();
        rows.push((None, 1.0));
        height.push(x);
        for c in [a, b] {
            // Two that part share what each has kept of the words of their parent.
            rows[c] = (Some(up), math::sqrt((x / height[c]).min(1.0)));
        }
    }
    let mut families = BTreeMap::new();
    let tongues = (0..rows.len())
        .map(|i| {
            let next = families.len() as u32;
            Tongue {
                family: *families.entry(root(&rows, i)).or_insert(next),
                parent: rows[i].0.map(|p| p as u32),
                kept: rows[i].1,
                lent: None,
            }
        })
        .collect();
    Tongues(tongues)
}

/// What a faith is by what it tells.
fn creed(tales: &[Saying], met: &[f64]) -> Creed {
    let all: Vec<(&String, &Unknown)> = unknowns().iter().collect();
    let mut powers: BTreeMap<String, f64> = BTreeMap::new();
    let mut doors = vec![0.0; all.len() + 1];
    for (t, m) in tales.iter().zip(met) {
        doors[usize::from(t.by).min(all.len())] += m;
    }
    let grave = all.iter().position(|(k, _)| *k == "death");
    let dead = grave.and_then(|g| all.get(usize::from(tales[g].by)));
    let mut realms: BTreeMap<&str, f64> = BTreeMap::new();
    for ((_, u), d) in all.iter().zip(&doors).filter(|(_, d)| **d > 0.0) {
        *powers.entry(u.named.clone()).or_insert(0.0) += d;
        *realms.entry(&u.realm).or_insert(0.0) += d;
    }
    let mut most: Vec<f64> = powers.values().copied().collect();
    most.sort_by(|a, b| b.total_cmp(a));
    let (one, two) = (
        most.first().copied().unwrap_or(0.0),
        most.get(1).copied().unwrap_or(0.0),
    );
    let kind = if doors[all.len()] > 0.5 {
        "philosophy"
    } else if one >= ALONE {
        "one_god"
    } else if one + two >= ALONE && two >= 0.5 * one {
        "dual_creed"
    } else {
        let lead = realms
            .iter()
            .max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(a.0)));
        lead.map_or("ancestor_cult", |l| l.0)
    };
    Creed {
        kind: kind.to_string(),
        powers,
        dead: dead.map_or_else(String::new, |(_, u)| u.named.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_keeps_what_its_languages_share() {
        // Two sisters and a stranger.
        let shared = |a: usize, b: usize| match (a.min(b), a.max(b)) {
            (0, 1) => 0.64,
            _ => 0.02,
        };
        let t = tree(&[0, 1, 2], &shared);
        assert!((t.shared(0, 1) - 0.64).abs() < 1e-9);
        assert_eq!(t.shared(0, 2), 0.0);
        assert_eq!(t.0[0].family, t.0[1].family);
        assert_ne!(t.0[0].family, t.0[2].family);
        let names = languages(WorldSeed(5), &t);
        assert_ne!(
            names.numbered(WorldSeed(5), 0),
            names.numbered(WorldSeed(5), 1)
        );
    }

    #[test]
    fn a_faith_is_named_by_whom_it_turns_to() {
        let own: Vec<Saying> = (0..unknowns().len() as u8)
            .map(|by| Saying { said: 0, by })
            .collect();
        let met = vec![1.0 / own.len() as f64; own.len()];
        let many = creed(&own, &met);
        assert!(many.powers.len() > 3 && many.kind != "one_god");
        assert_eq!(many.dead, "ancestors");
        let one: Vec<Saying> = own.iter().map(|s| Saying { by: 0, ..*s }).collect();
        assert_eq!(creed(&one, &met).kind, "one_god");
    }
}
