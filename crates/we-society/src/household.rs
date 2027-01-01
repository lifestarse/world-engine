//! Household generator of the genesis home (s04b F.5): place kind, job, family, housing, money,
//! belongings and address as typed keys. Generic rules; the job and belongings tables are small embedded
//! packs per tech band. \[NEW\] the Python tables covered the Modern tier only; the pre-industrial rows
//! here are this crate's own (w1 3.17 origins) and marked unverified.

use crate::geo::{Ground, Reason};
use crate::tech::SizeTier;
use crate::village::{Kin, Lived, Quarter, KEEPS_HOUSE_Y, LANDLESS};
use crate::{stream, DOM_HOME};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use we_contracts::genesis::TechTier;
use we_contracts::larder::market;
use we_contracts::scales::Sex;
use we_contracts::world::HeadFacts;
use we_core::rng::{KeyPart, Stream};

pub struct HomeInput<'a> {
    pub seed: u64,
    pub tier: TechTier,
    pub in_town: bool,
    pub capital: bool,
    /// Index of tier_of(urban): Hamlet 0 .. Metropolis 5.
    pub rank: usize,
    pub reasons: &'a [Reason],
    /// Number of neighbour settlements relatives may live in.
    pub near: usize,
    pub country: u32,
    pub t_mean_c: f64,
    /// \[NEW\] Age and sex of the head, and the ages his species works and pairs from.
    pub head: HeadFacts,
    /// \[NEW\] The ground within a daily walk (`geo::ground_at`).
    pub ground: &'a BTreeSet<Ground>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HomePerson {
    pub relation: &'static str,
    /// Index into the neighbour settlements; None = lives in the home settlement.
    pub away: Option<usize>,
    /// \[NEW\] What the lived generations tell of a kin; None = he was not taken from them.
    pub kin: Option<KinFacts>,
}

/// \[NEW\] What the count of the generations tells of a kin of the head.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct KinFacts {
    /// His number in the count, and those of his parents.
    pub id: u32,
    pub mother: Option<u32>,
    pub father: Option<u32>,
    /// Real years.
    pub age_years: f64,
    /// Under the roof of the home.
    pub lives_in: bool,
    /// He goes to work.
    pub works: bool,
}

/// \[NEW\] A house of kin of the head who live apart in the same settlement.
#[derive(Clone, Debug, PartialEq)]
pub struct HouseOfKin {
    /// Its part of the field and of the food laid by, 1 = that of the mean house.
    pub land: f64,
    pub store: f64,
    /// Everybody under its roof with what he is to its head, the head first.
    pub members: Vec<(&'static str, Sex, KinFacts)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Household {
    pub place_kind: &'static str,
    pub site_tag: Option<Reason>,
    pub occupation: String,
    pub workplace: String,
    pub housing: &'static str,
    pub rented: bool,
    pub income: i64,
    pub rent: i64,
    pub savings: i64,
    pub people: Vec<HomePerson>,
    /// \[NEW\] The parent who earns, rents and owns here when the head is a child (index into `people`); None = the head.
    /// Job, money and belongings are the holder's. Before the industrial tier also the parent in whose house an unmarried
    /// head lives.
    pub holder: Option<usize>,
    /// \[NEW\] The part of the field this house has, 1 = the mean house; None = nobody counted.
    pub land: Option<f64>,
    /// \[NEW\] Its part of the food laid by of the last harvest, 1 = that of the mean house.
    pub store: Option<f64>,
    /// \[NEW\] The houses of the kin of the head who live apart here.
    pub houses: Vec<HouseOfKin>,
    pub belongings: Vec<String>,
    pub street: u32,
    pub house: u32,
    pub flat: Option<u32>,
}

/// Where a job row applies (F.5): anywhere (weight 2), in town only (weight 2) or at a site tag (weight 3).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobScope {
    Anywhere,
    Town,
    Tag(Reason),
}

/// One job row of a household pack: (occupation, workplace kind, wage multiplier, minimum settlement
/// rank, work item, scope, tier range as TechTier::index()).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobSpec {
    pub occupation: String,
    pub workplace: String,
    pub wage: f64,
    pub min_rank: usize,
    pub item: String,
    /// \[NEW\] What the work item is of no use without (the arrows of a bow).
    #[serde(default)]
    pub with: Option<String>,
    pub scope: JobScope,
    pub first_tier: u8,
    pub last_tier: u8,
    /// \[NEW\] The ground the trade needs within a daily walk; None = it needs none.
    #[serde(default)]
    pub ground: Option<Ground>,
    /// \[NEW\] A producer of food.
    #[serde(default)]
    pub food: bool,
    /// \[NEW\] \[A\] Seconds of its service one person asks for in a day, mending what he owns among them.
    #[serde(default)]
    pub asks_s: f64,
    /// \[NEW\] Seconds a day in the wares it makes for one person, by their rates (`we_sim::lacks` works them out of the
    /// recipes, and its test keeps this column to them).
    #[serde(default)]
    pub wares_s: f64,
}

/// \[NEW\] \[A\] Seconds of work in the food of one person for a day.
const FOOD_S: f64 = 6000.0;
/// \[NEW\] The first tier whose trades nobody has counted the asking for: they keep the F.5 weights.
const UNCOUNTED_TIER: u8 = 5;

/// \[NEW\] Where a person looks for work: the tier, the settlement and the land around the home.
#[derive(Copy, Clone, Debug)]
pub struct JobSite<'a> {
    pub tier: u8,
    /// Index of tier_of(urban): Hamlet 0 .. Metropolis 5.
    pub rank: usize,
    pub in_town: bool,
    pub reasons: &'a [Reason],
    pub ground: &'a BTreeSet<Ground>,
}

/// \[NEW\] The reasons of a settlement that open a trade there. The harbour of the map means a sea cell beside this one,
/// which can be a hundred kilometres away: without water within a walk the reasons of the water open nothing.
pub fn open_reasons(reasons: &[Reason], water: bool) -> Vec<Reason> {
    let wet = |r: &Reason| {
        matches!(
            r,
            Reason::Harbor
                | Reason::Estuary
                | Reason::Coast
                | Reason::Lake
                | Reason::Confluence
                | Reason::River
                | Reason::Crossing
        )
    };
    reasons
        .iter()
        .copied()
        .filter(|r| water || !wet(r))
        .collect()
}

/// The step incomes and rents are rounded down to where the coin is metal by weight.
const COIN_STEP: f64 = 10.0;
/// A rent is paid for so many days.
const RENT_DAYS: f64 = 30.0;

/// \[NEW\] \[A\] The part of a house a rented dwelling is.
fn part_of_house(housing: &str) -> f64 {
    match housing {
        "rented_flat" => 0.5,
        "rented_room" | "room_in_house" => 0.25,
        "dormitory" => 0.1,
        _ => 1.0,
    }
}

/// \[NEW\] Is there coin at this tier? Before it nobody has an income, a rent or savings.
pub fn has_money(tier: TechTier) -> bool {
    tier >= TechTier::Bronze
}

/// \[NEW\] Incomes in a settlement of a rank against the base of the country.
pub fn rank_factor(rank: usize) -> f64 {
    0.75 + 0.07 * rank as f64
}

/// The basic kit carried at a tier range.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KitSpec {
    pub first_tier: u8,
    pub last_tier: u8,
    pub items: Vec<String>,
}

/// s04b F.5 household data pack (data/households/*.json; the spec names TOML, but this crate has no TOML
/// dependency, so the packs are JSON with the same fields). \[unverified\] rows; the pre-industrial pack
/// is this crate's own (w1 3.17 origins).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HouseholdPack {
    pub name: String,
    pub jobs: Vec<JobSpec>,
    /// Small personal things, two to four drawn per household.
    #[serde(default)]
    pub things: Vec<String>,
    #[serde(default)]
    pub kit: Vec<KitSpec>,
}

/// Why a pack was refused.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum PackError {
    #[error("household pack does not parse: {0}")]
    Parse(String),
    #[error("household pack {pack}: bad key {key:?}")]
    BadKey { pack: String, key: String },
    #[error("household pack {pack}: no job at tier {tier}")]
    NoJob { pack: String, tier: u8 },
    #[error("household pack {pack}: bad row {row}")]
    BadRow { pack: String, row: usize },
}

const PACK_PREMODERN: &str = include_str!("../data/households/premodern.json");
const PACK_MODERN: &str = include_str!("../data/households/modern.json");

impl HouseholdPack {
    pub fn from_json(s: &str) -> Result<HouseholdPack, PackError> {
        serde_json::from_str(s).map_err(|e| PackError::Parse(e.to_string()))
    }

    /// Every pack shipped with the crate, merged (pre-industrial + modern).
    pub fn builtin() -> &'static HouseholdPack {
        static PACK: std::sync::OnceLock<HouseholdPack> = std::sync::OnceLock::new();
        PACK.get_or_init(|| {
            let parse = |s: &str| {
                HouseholdPack::from_json(s).unwrap_or_else(|e| unreachable!("embedded pack: {e}"))
            };
            let mut p = parse(PACK_PREMODERN);
            p.merge(parse(PACK_MODERN));
            p.name = "builtin".into();
            p
        })
    }

    /// Append another pack's rows (things deduplicated, first occurrence kept).
    pub fn merge(&mut self, other: HouseholdPack) {
        self.jobs.extend(other.jobs);
        for t in other.things {
            if !self.things.contains(&t) {
                self.things.push(t);
            }
        }
        self.kit.extend(other.kit);
    }

    /// The job rows open at a settlement with their weights: tier range and minimum rank met; anywhere, in town only, or at
    /// a site tag (farmland also counts outside a town). Pack order is kept, so a weighted draw over the result is
    /// deterministic.
    ///
    /// \[NEW\] A trade that needs a ground is open only where the ground is within a walk. Before the industrial tier a trade
    /// weighs the seconds a day that people ask of it: so many hands take it up as it feeds. The food falls on those who
    /// look for it, 3 parts to a trade of a site tag and 2 to another; a town of a higher rank gets more of it from
    /// farther off. From the industrial tier on the F.5 weights stand: 2, at a site tag 3.
    pub fn job_rows(&self, at: &JobSite<'_>) -> Vec<(&JobSpec, f64)> {
        let mut rows: Vec<(&JobSpec, f64)> = self
            .jobs
            .iter()
            .filter(|r| r.first_tier <= at.tier && at.tier <= r.last_tier && r.min_rank <= at.rank)
            .filter(|r| r.ground.is_none_or(|g| at.ground.contains(&g)))
            .filter_map(|r| match r.scope {
                JobScope::Anywhere => Some((r, 2.0)),
                JobScope::Town => at.in_town.then_some((r, 2.0)),
                JobScope::Tag(t) => (at.reasons.contains(&t)
                    || (t == Reason::Farmland && !at.in_town))
                    .then_some((r, 3.0)),
            })
            .collect();
        if at.tier < UNCOUNTED_TIER {
            let food: f64 = rows.iter().filter(|r| r.0.food).map(|r| r.1).sum();
            let near = if at.in_town {
                FOOD_S / (at.rank + 1) as f64
            } else {
                FOOD_S
            };
            for (job, weight) in &mut rows {
                *weight = if job.food {
                    near * *weight / food
                } else {
                    job.asks_s + job.wares_s
                };
            }
        }
        rows
    }

    /// \[NEW\] What a worker of the tier carries: the basic kit and the thing of the trade.
    pub fn outfit(&self, tier: u8, occupation: Option<&str>) -> Vec<String> {
        let kit = self
            .kit
            .iter()
            .filter(|k| k.first_tier <= tier && tier <= k.last_tier)
            .flat_map(|k| k.items.iter().cloned());
        let job = occupation.and_then(|o| {
            self.jobs
                .iter()
                .find(|j| j.occupation == o && j.first_tier <= tier && tier <= j.last_tier)
        });
        let tool = job
            .into_iter()
            .flat_map(|j| std::iter::once(&j.item).chain(&j.with));
        kit.chain(tool.cloned()).collect()
    }

    /// Keys must be valid property / good keys, wages positive, tier ranges ordered, and every tier from
    /// 'tiers' must have at least one rank-0 job anywhere that needs no ground (so every draw finds a job).
    pub fn validate(&self, tiers: impl IntoIterator<Item = u8>) -> Result<(), PackError> {
        let bad = |k: &str| PackError::BadKey {
            pack: self.name.clone(),
            key: k.to_string(),
        };
        for (n, j) in self.jobs.iter().enumerate() {
            for k in [&j.occupation, &j.workplace] {
                we_contracts::keys::PropKey::new(k.as_str()).map_err(|_| bad(k))?;
            }
            for i in std::iter::once(&j.item).chain(&j.with) {
                we_contracts::keys::GoodId::new(i.as_str()).map_err(|_| bad(i))?;
            }
            if !(j.wage > 0.0) || !j.wage.is_finite() || j.first_tier > j.last_tier {
                return Err(PackError::BadRow {
                    pack: self.name.clone(),
                    row: n,
                });
            }
        }
        for k in self
            .things
            .iter()
            .chain(self.kit.iter().flat_map(|k| k.items.iter()))
        {
            we_contracts::keys::GoodId::new(k.as_str()).map_err(|_| bad(k))?;
        }
        for t in tiers {
            if !self.jobs.iter().any(|j| {
                j.first_tier <= t
                    && t <= j.last_tier
                    && j.min_rank == 0
                    && j.scope == JobScope::Anywhere
                    && j.ground.is_none()
            }) {
                return Err(PackError::NoJob {
                    pack: self.name.clone(),
                    tier: t,
                });
            }
        }
        Ok(())
    }
}

/// The first site reason in the F.5 order.
const TAG_ORDER: [Reason; 11] = [
    Reason::Harbor,
    Reason::Estuary,
    Reason::Coast,
    Reason::Lake,
    Reason::Confluence,
    Reason::River,
    Reason::Pass,
    Reason::Ore,
    Reason::Salt,
    Reason::Crossing,
    Reason::Trade,
];

/// From the industrial tier on: (relation, chance present, chance of living in the home settlement).
const FAMILY: [(&str, f64, f64); 6] = [
    ("mother", 0.90, 0.55),
    ("father", 0.78, 0.50),
    ("brother", 0.42, 0.45),
    ("sister", 0.42, 0.45),
    ("grandmother", 0.45, 0.40),
    ("grandfather", 0.25, 0.40),
];

/// A weighted pick: `u` in [0, 1) walks the cumulative weights (None for no rows).
pub fn weighted<T: Copy>(rows: &[(T, f64)], u: f64) -> Option<T> {
    let sum: f64 = rows.iter().map(|r| r.1).sum();
    let mut roll = u * sum;
    for (x, w) in rows {
        roll -= w;
        if roll < 0.0 {
            return Some(*x);
        }
    }
    rows.last().map(|r| r.0)
}

/// The money scale of a country (F.5): incomes there are multiples of `base`, in whole steps.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CountryMoney {
    /// 1, 10 or 100.
    pub unit: f64,
    /// Monthly income at job wage 1, before the settlement and the person.
    pub base: f64,
}

impl CountryMoney {
    /// The draw of a country of the world with this seed (`engine::polity_seed`).
    pub fn of(seed: u64, country: u32) -> CountryMoney {
        let k = |x: &'static str| stream(seed, DOM_HOME).unit(("country", country, x));
        let unit = [1.0, 10.0, 100.0][((3.0 * k("unit")) as usize).min(2)];
        CountryMoney {
            unit,
            base: (900.0 + 3300.0 * k("wealth")) * unit,
        }
    }

    /// The step incomes are rounded down to.
    pub fn step(self) -> f64 {
        10.0 * self.unit
    }

    /// \[NEW\] What a usual job (wage 1) pays a month in a settlement of a rank, without the luck of a person.
    pub fn reference(self, rank: usize) -> i64 {
        let step = self.step();
        step.max((self.base * rank_factor(rank) / step).floor() * step) as i64
    }
}

/// The kin of a head with what he has.
struct Family {
    people: Vec<HomePerson>,
    /// Who keeps the house of the head, by his place in `people`; None = the head himself.
    holder: Option<usize>,
    partner: bool,
    /// Where the generations were counted: the parts of the field and of the food laid by which the house has.
    means: Option<(f64, f64)>,
    houses: Vec<HouseOfKin>,
}

/// \[NEW\] Whether a house with such a part of the field lives on the ground of others.
pub fn on_others_ground(land: f64) -> bool {
    land < LANDLESS
}

/// \[NEW\] The family of a head before the industrial tier: that of somebody of his sex and age among the lived generations
/// of a quarter, the like of his neighbours'. None = the count has nobody like him.
fn lived_family(i: &HomeInput<'_>, life: Stream) -> Option<Family> {
    // Real years in a human one.
    let year = i.head.work_age_y / KEEPS_HOUSE_Y;
    let age = i.head.age_years / year;
    let child = age < KEEPS_HOUSE_Y;
    let q = Quarter::live(life.sub("quarter"));
    let me = q.like(i.head.sex, age, child)?;
    let who = q.person(me)?;
    let house = q.houses.get(who.house? as usize)?;
    // The nearest in age is hardly a year off; the ages of his house keep their distance from his.
    let off = age - who.age;
    let facts = |id: u32, p: &Lived| KinFacts {
        id,
        mother: p.mother,
        father: p.father,
        age_years: (p.age + off).max(0.1) * year,
        lives_in: p.house == who.house,
        works: q.works(id, !has_money(i.tier)),
    };
    let mut people: Vec<HomePerson> = Vec::new();
    let mut holder = None;
    // The houses of those who live apart.
    let mut apart: BTreeSet<u32> = BTreeSet::new();
    let mut add = |id: Option<u32>, relation: &'static str| {
        let Some((id, p)) = id.and_then(|x| Some((x, q.person(x)?))) else {
            return;
        };
        if !p.alive || id == me {
            return;
        }
        if id == house.head && matches!(relation, "mother" | "father") {
            holder = Some(people.len());
        }
        let away = (p.away && i.near > 0)
            .then(|| ((life.unit(("away", id)) * i.near as f64) as usize).min(i.near - 1));
        if away.is_none() && p.house != who.house {
            apart.extend(p.house);
        }
        people.push(HomePerson {
            relation,
            away,
            kin: Some(facts(id, p)),
        });
    };
    add(who.mother, "mother");
    add(who.father, "father");
    let by_sex = |x: u32, f: &'static str, m: &'static str| {
        if q.person(x).is_some_and(|p| p.sex == Sex::Male) {
            m
        } else {
            f
        }
    };
    if let Some(x) = who.partner {
        add(Some(x), by_sex(x, "wife", "husband"));
    }
    let children: Vec<u32> = q.children(me).collect();
    for x in &children {
        add(Some(*x), by_sex(*x, "daughter", "son"));
    }
    for x in children.iter().flat_map(|c| q.children(*c)) {
        // Grandchildren are of another house, unless they were taken in.
        if q.person(x).is_some_and(|p| p.house == who.house) {
            add(Some(x), by_sex(x, "granddaughter", "grandson"));
        }
    }
    let mut siblings: Vec<u32> = [who.mother, who.father]
        .into_iter()
        .flatten()
        .flat_map(|x| q.children(x))
        .filter(|x| *x != me)
        .collect();
    siblings.sort_unstable();
    siblings.dedup();
    for x in siblings {
        add(Some(x), by_sex(x, "sister", "brother"));
    }
    for up in [who.mother, who.father].into_iter().flatten() {
        if let Some(p) = q.person(up) {
            add(p.mother, "grandmother");
            add(p.father, "grandfather");
        }
    }
    let houses = apart.into_iter().filter_map(|h| {
        let of = q.houses.get(h as usize)?;
        let row = |(m, _): (u32, Kin)| {
            let p = q.person(m)?;
            Some((q.word(m), p.sex, facts(m, p)))
        };
        Some(HouseOfKin {
            land: of.land,
            store: q.stored(h),
            members: q.table(h).into_iter().filter_map(row).collect(),
        })
    });
    Some(Family {
        houses: houses.collect(),
        people,
        holder,
        partner: who.partner.is_some(),
        means: Some((house.land, q.stored(who.house?))),
    })
}

/// The family of a head from the industrial tier on, by the tables of F.5.
fn drawn_family(i: &HomeInput<'_>, life: Stream) -> Family {
    let child = i.head.age_years < i.head.work_age_y;
    let mut people: Vec<HomePerson> = Vec::new();
    for (r, chance, here) in FAMILY {
        if life.unit(("family", r)) < chance {
            let away = (i.near > 0 && life.unit(("family", r, "away")) >= here).then(|| {
                ((life.unit(("family", r, "where")) * i.near as f64) as usize).min(i.near - 1)
            });
            people.push(HomePerson {
                relation: r,
                away,
                kin: None,
            });
        }
    }
    // A child lives with a parent, who holds the home.
    let parent_of = |p: &HomePerson| matches!(p.relation, "mother" | "father");
    if child && !people.iter().any(|p| parent_of(p) && p.away.is_none()) {
        match people.iter_mut().find(|p| parent_of(p)) {
            Some(p) => p.away = None,
            None => people.push(HomePerson {
                relation: "mother",
                away: None,
                kin: None,
            }),
        }
    }
    let holder = if child {
        people.iter().position(|p| parent_of(p) && p.away.is_none())
    } else {
        None
    };
    let partner = i.head.age_years >= i.head.partner_age_y && life.unit("partner") < 0.34;
    if partner {
        let with_child =
            i.head.age_years >= i.head.partner_age_y + 1.0 && life.unit("child") < 0.45;
        let spouse = if i.head.sex == Sex::Male {
            "wife"
        } else {
            "husband"
        };
        people.push(HomePerson {
            relation: if with_child || life.unit("partner-kind") < 0.6 {
                spouse
            } else {
                "partner"
            },
            away: None,
            kin: None,
        });
        if with_child {
            people.push(HomePerson {
                relation: if life.unit("child-sex") < 0.5 {
                    "son"
                } else {
                    "daughter"
                },
                away: None,
                kin: None,
            });
        }
    }
    if people.is_empty() {
        let away = (i.near > 0 && life.unit("cousin-away") < 0.5)
            .then(|| ((life.unit("cousin-where") * i.near as f64) as usize).min(i.near - 1));
        people.push(HomePerson {
            relation: "cousin",
            away,
            kin: None,
        });
    }
    Family {
        people,
        holder,
        partner,
        means: None,
        houses: Vec::new(),
    }
}

impl Household {
    /// Draw with the built-in packs.
    pub fn draw(i: &HomeInput<'_>) -> Result<Household, PackError> {
        Household::draw_with(i, HouseholdPack::builtin())
    }

    /// Draw with a given pack. A pack with no job open at this place is refused with
    /// [`PackError::NoJob`] ([`HouseholdPack::validate`] rules that out for its tiers).
    pub fn draw_with(i: &HomeInput<'_>, pack: &HouseholdPack) -> Result<Household, PackError> {
        let life: Stream = stream(i.seed, DOM_HOME).sub("life");
        fn u(s: &Stream, k: impl KeyPart) -> f64 {
            s.unit(k)
        }
        let tier = i.tier.index() as u8;
        let modern = tier >= 5;
        let site_tag = TAG_ORDER.iter().copied().find(|t| i.reasons.contains(t));
        let place_kind = if i.capital && i.in_town {
            "capital"
        } else if i.in_town {
            // F.5 "in town -> size kind": the SizeTier key of the rank (hamlet .. metropolis).
            [
                SizeTier::Hamlet,
                SizeTier::Village,
                SizeTier::Town,
                SizeTier::LargeTown,
                SizeTier::City,
                SizeTier::Metropolis,
            ][i.rank.min(5)]
            .key()
        } else if i.rank >= 2 {
            "suburb"
        } else {
            "countryside"
        };
        let child = i.head.age_years < i.head.work_age_y;
        let money = has_money(i.tier);
        // Job: that of the earner, the head or the holder.
        let rows = pack.job_rows(&JobSite {
            tier,
            rank: i.rank,
            in_town: i.in_town,
            reasons: i.reasons,
            ground: i.ground,
        });
        let job: &JobSpec = weighted(&rows, u(&life, "job")).ok_or_else(|| PackError::NoJob {
            pack: pack.name.clone(),
            tier,
        })?;
        // Family: that of the lived generations before the machines, the tables from then on.
        let lived = if modern { None } else { lived_family(i, life) };
        let Family {
            mut people,
            holder,
            partner,
            means,
            houses,
        } = match lived {
            Some(f) => f,
            None => drawn_family(i, life),
        };
        let parent_here = people.iter().any(|p| {
            matches!(p.relation, "mother" | "father")
                && p.away.is_none()
                && p.kin.is_none_or(|k| k.lives_in)
        });
        // Housing: (key, rented). Where there is no coin nobody rents.
        let mut housing: Vec<((&'static str, bool), f64)> = if !money {
            Vec::new()
        } else if i.in_town {
            vec![
                (("rented_flat", true), 4.0),
                (("rented_room", true), 3.0),
                (("dormitory", true), 1.0),
            ]
        } else {
            vec![
                (("rented_house", true), 1.5),
                (("room_in_house", true), 1.5),
            ]
        };
        // A house of the count stands on its own ground or on that of others.
        let of_others = means.is_some_and(|(land, _)| on_others_ground(land));
        if means.is_some() && !of_others {
            housing.clear();
        }
        if parent_here && !of_others {
            housing.push((
                (
                    if i.in_town {
                        "parents_flat"
                    } else {
                        "parents_house"
                    },
                    false,
                ),
                if i.in_town { 3.0 } else { 6.0 },
            ));
        }
        if partner && !of_others {
            housing.push((
                (
                    if i.in_town {
                        "own_flat_with_partner"
                    } else {
                        "own_house_with_partner"
                    },
                    false,
                ),
                6.0,
            ));
        }
        let (housing, rented) = weighted(&housing, u(&life, "housing"))
            .unwrap_or((if i.in_town { "own_flat" } else { "own_house" }, false));
        // Money: before the machines an hour of work is worth an hour of work, whoever does it and wherever, and a home
        // costs the work that wears off it. From the industrial tier on the money of the country and the tables.
        let coin = CountryMoney::of(i.seed, i.country);
        let step = if modern { coin.step() } else { COIN_STEP };
        let round = |x: f64| step.max((x / step).floor() * step);
        let income = if !money {
            0.0
        } else if modern {
            let luck = 0.85 + 0.3 * u(&life, "income");
            round(coin.base * job.wage * rank_factor(i.rank) * luck)
        } else {
            round(market().month_pay().0 as f64)
        };
        let rent = if !rented {
            0.0
        } else if modern {
            let there = if i.in_town { 1.0 } else { 0.7 };
            round(income * (0.2 + 0.18 * u(&life, "rent")) * there)
        } else {
            round(income * market().house_share(RENT_DAYS) * part_of_house(housing))
        };
        // What a house of the count has laid by is food (`store`).
        let saved = match means {
            Some(_) => 0.0,
            None => {
                let us = u(&life, "savings");
                income * 3.0 * us * us
            }
        };
        let savings = (saved / step).floor() * step;
        // People around.
        // A child works with nobody.
        for r in ["colleague", "boss", "friend", "neighbour"] {
            if !(child && works_with_head(r)) {
                people.push(HomePerson {
                    relation: r,
                    away: None,
                    kin: None,
                });
            }
        }
        if rented {
            people.push(HomePerson {
                relation: "landlord",
                away: None,
                kin: None,
            });
        }
        // Belongings.
        let mut belongings = pack.outfit(tier, Some(&job.occupation));
        belongings.push(
            match (i.in_town, modern) {
                (true, true) => "transit_pass",
                (true, false) => "lantern",
                (false, _) => "torch",
            }
            .to_string(),
        );
        belongings.push(
            if i.t_mean_c < 8.0 {
                "coat"
            } else if i.t_mean_c > 22.0 {
                "fan"
            } else if modern {
                "raincoat"
            } else {
                "cloak"
            }
            .to_string(),
        );
        let mut things: Vec<(f64, &str)> = pack
            .things
            .iter()
            .map(|t| (u(&life, ("thing", t.as_str())), t.as_str()))
            .collect();
        things.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
        belongings.extend(
            things
                .iter()
                .take(2 + (3.0 * u(&life, "things")) as usize)
                .map(|t| t.1.to_string()),
        );
        Ok(Household {
            place_kind,
            site_tag,
            occupation: job.occupation.clone(),
            workplace: job.workplace.clone(),
            housing,
            rented,
            income: income as i64,
            rent: rent as i64,
            savings: savings as i64,
            people,
            holder,
            land: means.map(|m| m.0),
            store: means.map(|m| m.1),
            houses,
            belongings,
            street: (u(&life, "street") * 1000.0) as u32,
            house: 1 + (120.0 * u(&life, "house")) as u32,
            flat: i.in_town.then(|| 1 + (80.0 * u(&life, "flat")) as u32),
        })
    }
}

/// \[NEW\] \[unverified\] (truth:T3) Whether a known person of a genesis home has an occupation of their
/// own: the parents, siblings, partner, cousin, friend, neighbour and landlord, drawn by [`person_job`], and
/// the people who work with the head ([`works_with_head`]), drawn by [`coworker_job`]. Children and
/// grandparents do not (the home record knows no ages, and these are the relations most likely too young or
/// too old to work).
pub fn known_person_works(relation: &str) -> bool {
    works_with_head(relation)
        || matches!(
            relation,
            "mother"
                | "father"
                | "brother"
                | "sister"
                | "husband"
                | "wife"
                | "partner"
                | "cousin"
                | "friend"
                | "neighbour"
                | "landlord"
        )
}

/// \[NEW\] (truth:T3) Whether a known person of a genesis home works where the head does, so that the job
/// is [`coworker_job`] and not an independent [`person_job`].
pub fn works_with_head(relation: &str) -> bool {
    matches!(relation, "colleague" | "boss")
}

/// \[NEW\] (truth:T3) The occupation of a known person of a genesis home: the F.5 weighted job draw
/// over the built-in pack's rows open where the person lives, keyed by the person
/// (`draw[home]("job", pid)`), so it never moves the household's own draws: those are children of the
/// "life" stream, and no other key of the domain starts with "job".
pub fn person_job(
    seed: u64,
    pid: we_core::id::PersonId,
    at: &JobSite<'_>,
) -> Result<String, PackError> {
    pick_job(seed, pid, at.tier, &HouseholdPack::builtin().job_rows(at))
}

/// \[NEW\] \[unverified\] (truth:T3) The occupation of a colleague or the boss of the head: the draw of
/// [`person_job`] (same key) over the rows open at the home settlement whose workplace is the head's.
/// The head's own row is one of them, so a home always has an answer; a workplace with no open row is
/// refused with [`PackError::NoJob`].
pub fn coworker_job(
    seed: u64,
    pid: we_core::id::PersonId,
    at: &JobSite<'_>,
    workplace: &str,
) -> Result<String, PackError> {
    let mut rows = HouseholdPack::builtin().job_rows(at);
    rows.retain(|(j, _)| j.workplace == workplace);
    pick_job(seed, pid, at.tier, &rows)
}

/// The weighted pick of one person over rows of the built-in pack: `draw[home]("job", pid)`.
fn pick_job(
    seed: u64,
    pid: we_core::id::PersonId,
    tier: u8,
    rows: &[(&JobSpec, f64)],
) -> Result<String, PackError> {
    let u = crate::stream(seed, crate::DOM_HOME).unit(("job", pid));
    weighted(rows, u)
        .map(|j| j.occupation.clone())
        .ok_or_else(|| PackError::NoJob {
            pack: HouseholdPack::builtin().name.clone(),
            tier,
        })
}

/// s04b F.5 person_sex: fixed for gendered relation terms, else draw\[home.sex\](pid) < 0.5 -> female.
/// `genesis_home` stores it in `KnownPerson::sex`.
pub fn person_sex(seed: u64, relation: &str, pid: we_core::id::PersonId) -> Sex {
    match relation {
        "mother" | "sister" | "grandmother" | "daughter" | "granddaughter" | "wife" | "aunt"
        | "niece" => Sex::Female,
        "father" | "brother" | "grandfather" | "son" | "grandson" | "husband" | "uncle"
        | "nephew" => Sex::Male,
        _ => {
            if crate::stream(seed, crate::DOM_HOME).unit(("sex", pid)) < 0.5 {
                Sex::Female
            } else {
                Sex::Male
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// All five grounds.
    fn all_ground() -> BTreeSet<Ground> {
        BTreeSet::from([
            Ground::Field,
            Ground::Pasture,
            Ground::Wood,
            Ground::Game,
            Ground::Water,
        ])
    }

    fn head(age_years: f64, sex: Sex) -> HeadFacts {
        HeadFacts {
            age_years,
            sex,
            work_age_y: 12.0,
            partner_age_y: 17.0,
        }
    }

    /// The home of a medieval village without neighbours.
    fn village(seed: u64, head: HeadFacts, ground: &BTreeSet<Ground>) -> HomeInput<'_> {
        HomeInput {
            seed,
            tier: TechTier::Medieval,
            in_town: false,
            capital: false,
            rank: 0,
            reasons: &[],
            near: 0,
            country: 1,
            t_mean_c: 10.0,
            head,
            ground,
        }
    }

    #[test]
    fn person_sex_follows_the_term() {
        use we_core::id::PersonId;
        assert_eq!(person_sex(1, "mother", PersonId(5)), Sex::Female);
        assert_eq!(person_sex(1, "son", PersonId(5)), Sex::Male);
        let f = (0..400u64)
            .filter(|i| person_sex(1, "friend", PersonId(*i)) == Sex::Female)
            .count();
        assert!((150..250).contains(&f), "{f}");
        assert_eq!(
            person_sex(1, "friend", PersonId(9)),
            person_sex(1, "friend", PersonId(9))
        );
    }

    /// The part of the working people of a place in each trade, by the weights of its open rows.
    fn shares(pack: &HouseholdPack, place: &JobSite<'_>) -> BTreeMap<String, f64> {
        let rows = pack.job_rows(place);
        let all: f64 = rows.iter().map(|r| r.1).sum();
        let mut of = BTreeMap::new();
        for (j, w) in rows {
            *of.entry(j.occupation.clone()).or_insert(0.0) += w / all;
        }
        of
    }

    /// truth:T3: a known person only gets a job of a row open where they live.
    #[test]
    fn person_job_draws_only_open_rows() {
        use we_core::id::PersonId;
        const TOWN_ONLY: [&str; 10] = [
            "merchant",
            "scribe",
            "guard",
            "innkeeper",
            "baker",
            "clerk",
            "engineer",
            "accountant",
            "cook",
            "programmer",
        ];
        const HARBOUR: [&str; 2] = ["fisher", "docker"];
        let pack = HouseholdPack::builtin();
        let places: [&[Reason]; 3] = [&[], &[Reason::Harbor], &[Reason::River, Reason::Ore]];
        let (all, none) = (all_ground(), BTreeSet::new());
        for t in TechTier::ALL {
            let tier = t.index() as u8;
            for rank in [0usize, 2, 5] {
                for in_town in [false, true] {
                    for (reasons, ground) in
                        places.into_iter().flat_map(|r| [(r, &all), (r, &none)])
                    {
                        let place = JobSite {
                            tier,
                            rank,
                            in_town,
                            reasons,
                            ground,
                        };
                        let open: BTreeSet<&str> = pack
                            .job_rows(&place)
                            .iter()
                            .map(|(j, _)| j.occupation.as_str())
                            .collect();
                        for pid in 0..40u64 {
                            let job = person_job(7, PersonId(pid), &place).unwrap();
                            let at = format!("{job} at {place:?}");
                            assert!(open.contains(job.as_str()), "closed row: {at}");
                            assert!(
                                in_town || !TOWN_ONLY.contains(&job.as_str()),
                                "town job in the countryside: {at}"
                            );
                            assert!(
                                (reasons.contains(&Reason::Harbor)
                                    && ground.contains(&Ground::Water))
                                    || !HARBOUR.contains(&job.as_str()),
                                "harbour job without a harbour: {at}"
                            );
                        }
                    }
                }
            }
        }
        // A trade is as common as the work that is asked of it. Where each of those rows weighs most, a crowd that has
        // twenty of them on the mean has some, so the checks above are not empty.
        for o in TOWN_ONLY.iter().chain(HARBOUR.iter()) {
            let (mut best, mut at) = (0.0, None);
            for (t, rank) in TechTier::ALL
                .into_iter()
                .flat_map(|t| [(t, 0), (t, 2), (t, 5)])
            {
                let place = JobSite {
                    tier: t.index() as u8,
                    rank,
                    in_town: true,
                    reasons: &[Reason::Harbor],
                    ground: &all,
                };
                let part = shares(&pack, &place).get(*o).copied().unwrap_or(0.0);
                if part > best {
                    (best, at) = (part, Some(place));
                }
            }
            let place = at.unwrap_or_else(|| panic!("{o} is open nowhere"));
            let crowd = (20.0_f64 / best).ceil() as u64;
            assert!(
                (0..crowd).any(|pid| person_job(7, PersonId(pid), &place).unwrap() == *o),
                "{o} is never drawn among {crowd}"
            );
        }
        // No row open: refused, not a made-up job.
        assert_eq!(
            person_job(
                7,
                PersonId(1),
                &JobSite {
                    tier: 200,
                    rank: 0,
                    in_town: false,
                    reasons: &[],
                    ground: &all
                }
            ),
            Err(PackError::NoJob {
                pack: "builtin".into(),
                tier: 200
            })
        );
    }

    /// truth:T3: the job is a fixed function of the person, spread over the open rows by their weights, and its key is
    /// not the key of the sex draw (with a shared key women and men would each get one half of the rows).
    #[test]
    fn person_job_is_deterministic_and_keyed_by_the_person() {
        use we_core::id::PersonId;
        let all = all_ground();
        let place = JobSite {
            tier: TechTier::Medieval.index() as u8,
            rank: 0,
            in_town: true,
            reasons: &[],
            ground: &all,
        };
        let shares = shares(&HouseholdPack::builtin(), &place);
        assert!(shares.len() > 1);
        // So many that the rarest trade has a dozen women and a dozen men.
        let least = shares.values().copied().fold(f64::INFINITY, f64::min);
        let crowd = (24.0_f64 / least).ceil() as u64;
        let mut drawn = [BTreeMap::new(), BTreeMap::new()];
        let mut heads = [0.0; 2];
        for pid in (0..crowd).map(PersonId) {
            let job = person_job(7, pid, &place).unwrap();
            assert_eq!(person_job(7, pid, &place).unwrap(), job);
            let men = usize::from(person_sex(7, "cousin", pid) != Sex::Female);
            heads[men] += 1.0;
            *drawn[men].entry(job).or_insert(0.0) += 1.0;
        }
        for (drawn, heads) in drawn.iter().zip(heads) {
            assert!(drawn.keys().eq(shares.keys()), "{drawn:?}");
            for (job, part) in &shares {
                // Five standard deviations of a count.
                let (n, mean): (f64, f64) = (drawn[job], heads * part);
                let off = 5.0 * (mean * (1.0 - part)).sqrt();
                assert!((n - mean).abs() <= off, "{job}: {n} for {mean} of {heads}");
            }
        }
    }

    /// truth:T3: a colleague and a boss get a row of the head's workplace, and every such row is drawn.
    #[test]
    fn coworker_job_draws_every_row_of_the_workplace_and_no_other() {
        use we_core::id::PersonId;
        let all = all_ground();
        for (tier, rank) in [(TechTier::Medieval, 2usize), (TechTier::Modern, 3)] {
            let t = tier.index() as u8;
            let place = JobSite {
                tier: t,
                rank,
                in_town: true,
                reasons: &[Reason::Harbor],
                ground: &all,
            };
            let rows = HouseholdPack::builtin().job_rows(&place);
            let places: BTreeSet<&str> = rows.iter().map(|(j, _)| j.workplace.as_str()).collect();
            assert!(
                places.len() > 1 && places.len() < rows.len(),
                "{tier:?}: a workplace with several rows is needed"
            );
            for w in places {
                let want: BTreeSet<String> = rows
                    .iter()
                    .filter(|(j, _)| j.workplace == w)
                    .map(|(j, _)| j.occupation.clone())
                    .collect();
                let got: BTreeSet<String> = (0..300u64)
                    .map(|pid| coworker_job(7, PersonId(pid), &place, w).unwrap())
                    .collect();
                assert_eq!(got, want, "{tier:?} {w}");
            }
            // A workplace with no open row is refused, not answered with another job.
            assert_eq!(
                coworker_job(7, PersonId(1), &place, "nowhere"),
                Err(PackError::NoJob {
                    pack: "builtin".into(),
                    tier: t
                })
            );
        }
    }

    /// truth:T3: every relation word the household draw produces, and whether that person works. A new
    /// word in the draw fails here until it is put on one side.
    #[test]
    fn known_person_works_covers_every_drawn_relation() {
        const WORKING: [&str; 13] = [
            "mother",
            "father",
            "brother",
            "sister",
            "husband",
            "wife",
            "partner",
            "cousin",
            "friend",
            "neighbour",
            "landlord",
            "colleague",
            "boss",
        ];
        const OTHERS: [&str; 4] = ["son", "daughter", "grandmother", "grandfather"];
        // A cousin is drawn only for a person with no other family (about 2 homes in 1000).
        let all = all_ground();
        let mut drawn: BTreeSet<&str> = BTreeSet::new();
        for seed in 0..1000u64 {
            for sex in [Sex::Female, Sex::Male] {
                drawn.extend(
                    Household::draw(&HomeInput {
                        tier: TechTier::Industrial,
                        ..village(seed, head(30.0, sex), &all)
                    })
                    .unwrap()
                    .people
                    .iter()
                    .map(|p| p.relation),
                );
            }
        }
        assert_eq!(
            drawn,
            WORKING
                .iter()
                .chain(OTHERS.iter())
                .copied()
                .collect::<BTreeSet<&str>>()
        );
        for r in WORKING {
            assert!(known_person_works(r), "{r}");
        }
        for r in OTHERS {
            assert!(!known_person_works(r), "{r}");
        }
    }

    #[test]
    fn packs_load_validate_and_override() {
        let p = HouseholdPack::builtin();
        p.validate(TechTier::ALL.iter().map(|t| t.index() as u8))
            .unwrap();
        assert!(p.jobs.len() >= 20 && p.things.len() >= 10);
        // A pack round-trips through JSON.
        let s = serde_json::to_string(p).unwrap();
        assert_eq!(&HouseholdPack::from_json(&s).unwrap(), p);
        // A custom pack drives the draw.
        let custom = HouseholdPack {
            name: "test".into(),
            jobs: vec![JobSpec {
                occupation: "beekeeper".into(),
                workplace: "apiary".into(),
                wage: 1.0,
                min_rank: 0,
                item: "smoker".into(),
                with: None,
                scope: JobScope::Anywhere,
                first_tier: 0,
                last_tier: 6,
                ground: None,
                food: false,
                asks_s: 0.0,
                wares_s: 0.0,
            }],
            things: vec!["honey_jar".into(), "candle".into(), "comb".into()],
            kit: vec![],
        };
        custom.validate(0..=6).unwrap();
        let all = all_ground();
        let i = village(3, head(30.0, Sex::Female), &all);
        let h = Household::draw_with(&i, &custom).unwrap();
        assert_eq!(
            (h.occupation.as_str(), h.workplace.as_str()),
            ("beekeeper", "apiary")
        );
        assert!(h.belongings.iter().any(|b| b == "smoker"));
        // Bad packs are refused.
        let mut bad = custom.clone();
        bad.jobs[0].wage = -1.0;
        assert!(matches!(bad.validate(0..=6), Err(PackError::BadRow { .. })));
        let mut gap = custom.clone();
        gap.jobs[0].last_tier = 3;
        assert_eq!(
            gap.validate(0..=6),
            Err(PackError::NoJob {
                pack: "test".into(),
                tier: 4
            })
        );
        // A row that needs a ground opens no tier: a place without it would have no job.
        let mut field = custom.clone();
        field.jobs[0].ground = Some(Ground::Field);
        assert_eq!(
            field.validate(0..=6),
            Err(PackError::NoJob {
                pack: "test".into(),
                tier: 0
            })
        );
        // A draw at a tier the pack has no job for is refused, not given a made-up farmer.
        let late = HomeInput {
            tier: TechTier::Industrial,
            ..i
        };
        assert_eq!(
            Household::draw_with(&late, &gap),
            Err(PackError::NoJob {
                pack: "test".into(),
                tier: TechTier::Industrial.index() as u8
            })
        );
        assert!(matches!(
            HouseholdPack::from_json("{"),
            Err(PackError::Parse(_))
        ));
    }

    #[test]
    fn job_rows_follow_the_f5_scope_rank_and_weights() {
        let row = |o: &str, min_rank: usize, scope: JobScope| JobSpec {
            occupation: o.into(),
            workplace: "w".into(),
            wage: 1.0,
            min_rank,
            item: "i".into(),
            with: None,
            scope,
            first_tier: 1,
            last_tier: 4,
            ground: None,
            food: matches!(o, "fisher" | "farmer"),
            asks_s: 500.0,
            wares_s: 100.0,
        };
        let pack = HouseholdPack {
            name: "t".into(),
            jobs: vec![
                row("any", 0, JobScope::Anywhere),
                row("town", 0, JobScope::Town),
                row("ranked", 2, JobScope::Anywhere),
                row("fisher", 0, JobScope::Tag(Reason::Coast)),
                row("farmer", 0, JobScope::Tag(Reason::Farmland)),
            ],
            things: vec![],
            kit: vec![],
        };
        let none = BTreeSet::new();
        let got =
            |tier: u8, rank: usize, in_town: bool, reasons: &[Reason]| -> Vec<(String, f64)> {
                pack.job_rows(&JobSite {
                    tier,
                    rank,
                    in_town,
                    reasons,
                    ground: &none,
                })
                .into_iter()
                .map(|(j, w)| (j.occupation.clone(), w))
                .collect()
            };
        let v = |x: &[(&str, f64)]| -> Vec<(String, f64)> {
            x.iter().map(|(o, w)| (o.to_string(), *w)).collect()
        };
        // Countryside of rank 0 without tags: farmland counts outside a town, and gives all the food.
        assert_eq!(
            got(2, 0, false, &[]),
            v(&[("any", 600.0), ("farmer", 6000.0)])
        );
        // A coastal town of rank 2: town and ranked rows open, the fisher feeds a third of it, farmland does not count.
        assert_eq!(
            got(2, 2, true, &[Reason::Coast]),
            v(&[
                ("any", 600.0),
                ("town", 600.0),
                ("ranked", 600.0),
                ("fisher", 2000.0)
            ])
        );
        // Outside the tier range nothing is open.
        assert!(got(5, 2, true, &[Reason::Coast]).is_empty());
        // The weighted pick walks the cumulative weights: any [0, 1/11), farmer [1/11, 1).
        let rows = pack.job_rows(&JobSite {
            tier: 2,
            rank: 0,
            in_town: false,
            reasons: &[],
            ground: &none,
        });
        assert_eq!(
            weighted(&rows, 0.08).map(|j| j.occupation.as_str()),
            Some("any")
        );
        assert_eq!(
            weighted(&rows, 0.10).map(|j| j.occupation.as_str()),
            Some("farmer")
        );
        assert!(weighted::<&JobSpec>(&[], 0.5).is_none());
    }

    /// Rows of the built-in pack at a place, by occupation.
    fn rows_at(
        tier: TechTier,
        rank: usize,
        in_town: bool,
        reasons: &[Reason],
        ground: &BTreeSet<Ground>,
    ) -> Vec<(&'static str, f64)> {
        HouseholdPack::builtin()
            .job_rows(&JobSite {
                tier: tier.index() as u8,
                rank,
                in_town,
                reasons,
                ground,
            })
            .into_iter()
            .map(|(j, w)| (j.occupation.as_str(), w))
            .collect()
    }

    /// Whoever looks for food in the country finds all of it: farmer, herder and hunter 2/9 of it, the ploughman 3/9. A craft
    /// weighs what people ask of it, and most of them live off the land.
    #[test]
    fn country_people_work_the_land() {
        let ground = BTreeSet::from([Ground::Field, Ground::Pasture, Ground::Wood, Ground::Game]);
        for (tier, rows) in [(TechTier::Medieval, 16), (TechTier::Neolithic, 13)] {
            let got = rows_at(tier, 0, false, &[], &ground);
            assert_eq!(got.len(), rows, "{got:?}");
            let (mut food, mut craft) = (0.0, 0.0);
            for (o, w) in &got {
                let part = match *o {
                    "farmer" | "herder" | "hunter" => 2.0 / 9.0,
                    "ploughman" => 3.0 / 9.0,
                    _ => {
                        assert!(*w > 0.0, "nobody asks for a {o}");
                        craft += w;
                        continue;
                    }
                };
                assert!((w - FOOD_S * part).abs() < 1e-9, "{tier:?} {o}: {w}");
                food += w;
            }
            assert!(
                (food - FOOD_S).abs() < 1e-9 && craft < food,
                "{tier:?}: {craft}"
            );
        }
    }

    #[test]
    fn no_trade_without_its_ground() {
        let crafts = [
            "potter",
            "weaver",
            "carpenter",
            "tanner",
            "healer",
            "midwife",
            "brewer",
            "miller",
        ];
        let got = rows_at(
            TechTier::Medieval,
            0,
            false,
            &[Reason::Harbor],
            &BTreeSet::new(),
        );
        let got: Vec<&str> = got.into_iter().map(|r| r.0).collect();
        assert_eq!(got, crafts);
        let port = |ground: &BTreeSet<Ground>| {
            rows_at(TechTier::Medieval, 2, true, &[Reason::Harbor], ground)
                .into_iter()
                .find(|r| r.0 == "fisher")
        };
        assert_eq!(port(&BTreeSet::new()), None);
        assert!(port(&BTreeSet::from([Ground::Water])).is_some());
    }

    #[test]
    fn a_far_harbour_opens_nothing() {
        let reasons = [Reason::Harbor, Reason::Ore, Reason::River];
        assert_eq!(open_reasons(&reasons, false), vec![Reason::Ore]);
        assert_eq!(open_reasons(&reasons, true), reasons.to_vec());
    }

    /// Hand values: 2010 x 0.75 = 1507.5 and 2010 x 0.89 = 1788.9, in steps of ten units.
    #[test]
    fn a_reference_income_has_no_trade_and_no_luck() {
        let small = CountryMoney {
            unit: 1.0,
            base: 2010.0,
        };
        assert_eq!((small.reference(0), small.reference(2)), (1500, 1780));
        assert_eq!(
            CountryMoney {
                unit: 10.0,
                base: 20_100.0
            }
            .reference(2),
            17_800
        );
        let units: BTreeSet<i64> = (0..30)
            .map(|country| CountryMoney::of(5, country).unit as i64)
            .collect();
        assert_eq!(units.len(), 3, "every scale is met: {units:?}");
    }

    #[test]
    fn a_child_has_no_trade_partner_or_child() {
        let all = all_ground();
        for seed in 0..300u64 {
            for near in [0, 2] {
                let h = Household::draw(&HomeInput {
                    near,
                    ..village(seed, head(5.0, Sex::Female), &all)
                })
                .unwrap();
                for p in &h.people {
                    assert!(
                        !matches!(
                            p.relation,
                            "husband"
                                | "wife"
                                | "partner"
                                | "son"
                                | "daughter"
                                | "colleague"
                                | "boss"
                        ),
                        "seed {seed}: {}",
                        p.relation
                    );
                }
                let holder = &h.people[h.holder.expect("somebody holds the home of a child")];
                assert!(
                    matches!(holder.relation, "mother" | "father") && holder.away.is_none(),
                    "seed {seed}: {holder:?}"
                );
            }
        }
    }

    #[test]
    fn the_partner_word_follows_the_sex() {
        let all = all_ground();
        let mut words = BTreeSet::new();
        for seed in 0..300u64 {
            for (sex, wrong) in [(Sex::Male, "husband"), (Sex::Female, "wife")] {
                let h = Household::draw(&HomeInput {
                    tier: TechTier::Industrial,
                    ..village(seed, head(30.0, sex), &all)
                })
                .unwrap();
                let has = |r: &str| h.people.iter().any(|p| p.relation == r);
                assert!(!has(wrong), "seed {seed}: a {sex:?} head has a {wrong}");
                assert!(
                    !(has("son") || has("daughter")) || has("husband") || has("wife"),
                    "seed {seed}"
                );
                assert_eq!(h.holder, None);
                words.extend(
                    ["husband", "wife", "partner"]
                        .into_iter()
                        .filter(|r| has(r)),
                );
            }
        }
        assert_eq!(words.len(), 3, "{words:?}");
    }

    /// Before the machines the family of a head is one of the lived generations: the ages fit, and its house has its part of
    /// the field.
    #[test]
    fn a_family_of_the_count_fits_together() {
        let all = all_ground();
        let mut siblings = 0;
        for seed in 0..20u64 {
            for (age, sex) in [(5.0, Sex::Male), (24.0, Sex::Female), (45.0, Sex::Male)] {
                let h = Household::draw(&village(seed, head(age, sex), &all)).unwrap();
                assert!(h.land.is_some_and(|l| l >= 0.0));
                for p in h.people.iter().filter(|p| !works_with_head(p.relation)) {
                    let Some(k) = p.kin else {
                        assert!(matches!(p.relation, "friend" | "neighbour" | "landlord"));
                        continue;
                    };
                    let gap = k.age_years - age;
                    match p.relation {
                        "mother" | "father" => assert!(gap > 14.0, "{gap}"),
                        "son" | "daughter" => assert!(gap < -14.0, "{gap}"),
                        "brother" | "sister" => siblings += 1,
                        _ => {}
                    }
                }
            }
        }
        assert!(siblings > 20, "{siblings}");
    }

    #[test]
    fn households_are_sane_at_every_tier() {
        let all = all_ground();
        for tier in TechTier::ALL {
            for seed in 0..40u64 {
                let reasons = [Reason::Harbor, Reason::Farmland];
                let i = HomeInput {
                    seed,
                    tier: *tier,
                    in_town: seed % 2 == 0,
                    capital: false,
                    rank: (seed % 6) as usize,
                    reasons: &reasons,
                    near: (seed % 3) as usize,
                    country: 4,
                    t_mean_c: 12.0,
                    head: head(30.0, Sex::Female),
                    ground: &all,
                };
                let h = Household::draw(&i).unwrap();
                assert_eq!(h, Household::draw(&i).unwrap());
                if has_money(*tier) {
                    assert!(h.income > 0 && h.rent >= 0 && h.savings >= 0 && h.rent < h.income);
                    assert_eq!(h.rent > 0, h.rented);
                    // Before the machines nobody earns more than another by luck or trade.
                    let month = market().month_pay().0;
                    assert!(tier.index() >= 5 || (h.income - month).abs() < 10);
                } else {
                    assert_eq!((h.income, h.rent, h.savings, h.rented), (0, 0, 0, false));
                }
                assert_eq!(h.people.iter().any(|p| p.relation == "landlord"), h.rented);
                // Before the machines a house has food laid by and no coin; kin who live apart have houses of their own.
                assert_eq!(h.store.is_some(), tier.index() < 5);
                assert!(h.store.is_none() || h.savings == 0);
                let here = |k: &KinFacts| {
                    !k.lives_in
                        && h.houses
                            .iter()
                            .any(|x| x.members.iter().any(|m| m.2.id == k.id))
                };
                let apart = h.people.iter().filter(|p| p.away.is_none());
                let apart: Vec<KinFacts> = apart
                    .filter_map(|p| p.kin)
                    .filter(|k| !k.lives_in)
                    .collect();
                assert!(apart.iter().all(here));
                assert!(h.houses.iter().all(|x| x.members[0].0 == "head"));
                assert!(h.people.iter().any(|p| p.away.is_none()));
                assert!(h.people.iter().all(|p| p.away.is_none_or(|k| k < i.near)));
                assert!(h.belongings.len() >= 7 && h.flat.is_some() == i.in_town);
                assert_eq!(h.site_tag, Some(Reason::Harbor));
                let row = HouseholdPack::builtin()
                    .jobs
                    .iter()
                    .find(|r| r.occupation == h.occupation && r.workplace == h.workplace)
                    .unwrap();
                assert!(
                    row.first_tier <= tier.index() as u8
                        && tier.index() as u8 <= row.last_tier
                        && row.min_rank <= i.rank
                );
                assert_eq!(
                    h.belongings.iter().any(|b| b == "phone"),
                    *tier == TechTier::Modern
                );
                // F.5: in town the place kind is the size tier key of the rank.
                if i.in_town {
                    assert_eq!(
                        h.place_kind,
                        crate::tech::tier_of([0, 500, 2000, 10_000, 50_000, 250_000][i.rank]).key()
                    );
                }
            }
        }
    }
}
