//! Household generator of the genesis home (s04b F.5): place kind, job, family, housing, money,
//! belongings and address as typed keys. Generic rules; the job and belongings tables are small embedded
//! packs per tech band. \[NEW\] the Python tables covered the Modern tier only; the pre-industrial rows
//! here are this crate's own (w1 3.17 origins) and marked unverified.

use crate::geo::Reason;
use crate::tech::SizeTier;
use crate::{stream, DOM_HOME};
use serde::{Deserialize, Serialize};
use we_contracts::genesis::TechTier;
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
}

#[derive(Clone, Debug, PartialEq)]
pub struct HomePerson {
    pub relation: &'static str,
    /// Index into the neighbour settlements; None = lives in the home settlement.
    pub away: Option<usize>,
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
    pub scope: JobScope,
    pub first_tier: u8,
    pub last_tier: u8,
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
            let parse = |s: &str| HouseholdPack::from_json(s).unwrap_or_else(|e| unreachable!("embedded pack: {e}"));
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

    /// The job rows open at a settlement with their F.5 weights: tier range and minimum rank met;
    /// anywhere (weight 2), in town only (weight 2), at a site tag (weight 3; farmland also counts
    /// outside a town). Pack order is kept, so a weighted draw over the result is deterministic.
    pub fn job_rows(&self, tier: u8, rank: usize, in_town: bool, reasons: &[Reason]) -> Vec<(&JobSpec, f64)> {
        self.jobs
            .iter()
            .filter(|r| r.first_tier <= tier && tier <= r.last_tier && r.min_rank <= rank)
            .filter_map(|r| match r.scope {
                JobScope::Anywhere => Some((r, 2.0)),
                JobScope::Town => in_town.then_some((r, 2.0)),
                JobScope::Tag(t) => (reasons.contains(&t) || (t == Reason::Farmland && !in_town)).then_some((r, 3.0)),
            })
            .collect()
    }

    /// Keys must be valid property / good keys, wages positive, tier ranges ordered, and every tier from
    /// 'tiers' must have at least one rank-0 job anywhere (so every draw finds a job).
    pub fn validate(&self, tiers: impl IntoIterator<Item = u8>) -> Result<(), PackError> {
        let bad = |k: &str| PackError::BadKey { pack: self.name.clone(), key: k.to_string() };
        for (n, j) in self.jobs.iter().enumerate() {
            for k in [&j.occupation, &j.workplace] {
                we_contracts::keys::PropKey::new(k.as_str()).map_err(|_| bad(k))?;
            }
            we_contracts::keys::GoodId::new(j.item.as_str()).map_err(|_| bad(&j.item))?;
            if !(j.wage > 0.0) || !j.wage.is_finite() || j.first_tier > j.last_tier {
                return Err(PackError::BadRow { pack: self.name.clone(), row: n });
            }
        }
        for k in self.things.iter().chain(self.kit.iter().flat_map(|k| k.items.iter())) {
            we_contracts::keys::GoodId::new(k.as_str()).map_err(|_| bad(k))?;
        }
        for t in tiers {
            if !self.jobs.iter().any(|j| j.first_tier <= t && t <= j.last_tier && j.min_rank == 0 && j.scope == JobScope::Anywhere) {
                return Err(PackError::NoJob { pack: self.name.clone(), tier: t });
            }
        }
        Ok(())
    }
}

/// The first site reason in the F.5 order.
const TAG_ORDER: [Reason; 11] = [Reason::Harbor, Reason::Estuary, Reason::Coast, Reason::Lake, Reason::Confluence, Reason::River, Reason::Pass, Reason::Ore, Reason::Salt, Reason::Crossing, Reason::Trade];

/// (relation, chance present, chance of living in the home settlement).
const FAMILY: [(&str, f64, f64); 6] = [("mother", 0.90, 0.55), ("father", 0.78, 0.50), ("brother", 0.42, 0.45), ("sister", 0.42, 0.45), ("grandmother", 0.45, 0.40), ("grandfather", 0.25, 0.40)];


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
        CountryMoney { unit, base: (900.0 + 3300.0 * k("wealth")) * unit }
    }

    /// The step incomes are rounded down to.
    pub fn step(self) -> f64 {
        10.0 * self.unit
    }

    /// \[NEW\] What somebody who earns `income` here earns for the same work in the country with `other`.
    pub fn income_in(self, income: i64, other: CountryMoney) -> i64 {
        if self == other {
            return income;
        }
        let step = other.step();
        step.max((income as f64 * (other.base / self.base) / step).floor() * step) as i64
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
            [SizeTier::Hamlet, SizeTier::Village, SizeTier::Town, SizeTier::LargeTown, SizeTier::City, SizeTier::Metropolis][i.rank.min(5)].key()
        } else if i.rank >= 2 {
            "suburb"
        } else {
            "countryside"
        };
        // Job.
        let rows = pack.job_rows(tier, i.rank, i.in_town, i.reasons);
        let job: &JobSpec = weighted(&rows, u(&life, "job")).ok_or_else(|| PackError::NoJob { pack: pack.name.clone(), tier })?;
        // Family.
        let mut people: Vec<HomePerson> = Vec::new();
        for (r, chance, here) in FAMILY {
            if u(&life, ("family", r)) < chance {
                let away = (i.near > 0 && u(&life, ("family", r, "away")) >= here).then(|| ((u(&life, ("family", r, "where")) * i.near as f64) as usize).min(i.near - 1));
                people.push(HomePerson { relation: r, away });
            }
        }
        let partner = u(&life, "partner") < 0.34;
        if partner {
            people.push(HomePerson { relation: if u(&life, "partner-kind") < 0.6 { "husband" } else { "partner" }, away: None });
            if u(&life, "child") < 0.45 {
                people.push(HomePerson { relation: if u(&life, "child-sex") < 0.5 { "son" } else { "daughter" }, away: None });
            }
        }
        if people.is_empty() {
            let away = (i.near > 0 && u(&life, "cousin-away") < 0.5).then(|| ((u(&life, "cousin-where") * i.near as f64) as usize).min(i.near - 1));
            people.push(HomePerson { relation: "cousin", away });
        }
        let parent_here = people.iter().any(|p| matches!(p.relation, "mother" | "father") && p.away.is_none());
        // Housing: (key, rented).
        let mut housing: Vec<((&'static str, bool), f64)> = if i.in_town {
            vec![(("rented_flat", true), 4.0), (("rented_room", true), 3.0), (("dormitory", true), 1.0)]
        } else {
            vec![(("rented_house", true), 1.5), (("room_in_house", true), 1.5)]
        };
        if parent_here {
            housing.push(((if i.in_town { "parents_flat" } else { "parents_house" }, false), if i.in_town { 3.0 } else { 6.0 }));
        }
        if partner {
            housing.push(((if i.in_town { "own_flat_with_partner" } else { "own_house_with_partner" }, false), 6.0));
        }
        let (housing, rented) = weighted(&housing, u(&life, "housing")).unwrap_or(("rented_room", true));
        // Money (per country).
        let money = CountryMoney::of(i.seed, i.country);
        let (base, step) = (money.base, money.step());
        let income = (step).max((base * job.wage * (0.75 + 0.07 * i.rank as f64) * (0.85 + 0.3 * u(&life, "income")) / step).floor() * step);
        let rent = if rented { step.max((income * (0.2 + 0.18 * u(&life, "rent")) * if i.in_town { 1.0 } else { 0.7 } / step).floor() * step) } else { 0.0 };
        let us = u(&life, "savings");
        let savings = (income * 3.0 * us * us / step).floor() * step;
        // People around.
        for r in ["colleague", "boss", "friend", "neighbour"] {
            people.push(HomePerson { relation: r, away: None });
        }
        if rented {
            people.push(HomePerson { relation: "landlord", away: None });
        }
        // Belongings.
        let mut belongings: Vec<String> = pack.kit.iter().filter(|k| k.first_tier <= tier && tier <= k.last_tier).flat_map(|k| k.items.iter().cloned()).collect();
        belongings.push(job.item.clone());
        belongings.push(match (i.in_town, modern) {
            (true, true) => "transit_pass",
            (true, false) => "lantern",
            (false, _) => "torch",
        }.to_string());
        belongings.push(if i.t_mean_c < 8.0 { "coat" } else if i.t_mean_c > 22.0 { "fan" } else if modern { "raincoat" } else { "cloak" }.to_string());
        let mut things: Vec<(f64, &str)> = pack.things.iter().map(|t| (u(&life, ("thing", t.as_str())), t.as_str())).collect();
        things.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
        belongings.extend(things.iter().take(2 + (3.0 * u(&life, "things")) as usize).map(|t| t.1.to_string()));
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
    works_with_head(relation) || matches!(relation, "mother" | "father" | "brother" | "sister" | "husband" | "wife" | "partner" | "cousin" | "friend" | "neighbour" | "landlord")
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
pub fn person_job(seed: u64, pid: we_core::id::PersonId, tier: u8, rank: usize, in_town: bool, reasons: &[Reason]) -> Result<String, PackError> {
    pick_job(seed, pid, tier, &HouseholdPack::builtin().job_rows(tier, rank, in_town, reasons))
}

/// \[NEW\] \[unverified\] (truth:T3) The occupation of a colleague or the boss of the head: the draw of
/// [`person_job`] (same key) over the rows open at the home settlement whose workplace is the head's.
/// The head's own row is one of them, so a home always has an answer; a workplace with no open row is
/// refused with [`PackError::NoJob`].
pub fn coworker_job(seed: u64, pid: we_core::id::PersonId, tier: u8, rank: usize, in_town: bool, reasons: &[Reason], workplace: &str) -> Result<String, PackError> {
    let mut rows = HouseholdPack::builtin().job_rows(tier, rank, in_town, reasons);
    rows.retain(|(j, _)| j.workplace == workplace);
    pick_job(seed, pid, tier, &rows)
}

/// The weighted pick of one person over rows of the built-in pack: `draw[home]("job", pid)`.
fn pick_job(seed: u64, pid: we_core::id::PersonId, tier: u8, rows: &[(&JobSpec, f64)]) -> Result<String, PackError> {
    let u = crate::stream(seed, crate::DOM_HOME).unit(("job", pid));
    weighted(rows, u).map(|j| j.occupation.clone()).ok_or_else(|| PackError::NoJob { pack: HouseholdPack::builtin().name.clone(), tier })
}

/// s04b F.5 person_sex: fixed for gendered relation terms, else draw\[home.sex\](pid) < 0.5 -> female.
/// `genesis_home` stores it in `KnownPerson::sex`.
pub fn person_sex(seed: u64, relation: &str, pid: we_core::id::PersonId) -> we_contracts::scales::Sex {
    use we_contracts::scales::Sex;
    match relation {
        "mother" | "sister" | "grandmother" | "daughter" | "wife" | "aunt" | "niece" => Sex::Female,
        "father" | "brother" | "grandfather" | "son" | "husband" | "uncle" | "nephew" => Sex::Male,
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

    #[test]
    fn person_sex_follows_the_term() {
        use we_contracts::scales::Sex;
        use we_core::id::PersonId;
        assert_eq!(person_sex(1, "mother", PersonId(5)), Sex::Female);
        assert_eq!(person_sex(1, "son", PersonId(5)), Sex::Male);
        let f = (0..400u64).filter(|i| person_sex(1, "friend", PersonId(*i)) == Sex::Female).count();
        assert!((150..250).contains(&f), "{f}");
        assert_eq!(person_sex(1, "friend", PersonId(9)), person_sex(1, "friend", PersonId(9)));
    }

    /// truth:T3: a known person only gets a job of a row open where they live.
    #[test]
    fn person_job_draws_only_open_rows() {
        use std::collections::BTreeSet;
        use we_core::id::PersonId;
        const TOWN_ONLY: [&str; 10] = ["merchant", "scribe", "guard", "innkeeper", "baker", "clerk", "engineer", "accountant", "cook", "programmer"];
        const HARBOUR: [&str; 2] = ["fisher", "docker"];
        let pack = HouseholdPack::builtin();
        let places: [&[Reason]; 3] = [&[], &[Reason::Harbor], &[Reason::River, Reason::Ore]];
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for t in TechTier::ALL {
            let tier = t.index() as u8;
            for rank in [0usize, 2, 5] {
                for in_town in [false, true] {
                    for reasons in places {
                        let open: BTreeSet<&str> = pack.job_rows(tier, rank, in_town, reasons).iter().map(|(j, _)| j.occupation.as_str()).collect();
                        for pid in 0..40u64 {
                            let job = person_job(7, PersonId(pid), tier, rank, in_town, reasons).unwrap();
                            let at = format!("{job} at tier {tier}, rank {rank}, in town {in_town}, {reasons:?}");
                            assert!(open.contains(job.as_str()), "closed row: {at}");
                            assert!(in_town || !TOWN_ONLY.contains(&job.as_str()), "town job in the countryside: {at}");
                            assert!(reasons.contains(&Reason::Harbor) || !HARBOUR.contains(&job.as_str()), "harbour job without a harbour: {at}");
                            seen.insert(job);
                        }
                    }
                }
            }
        }
        // Where those rows are open they are drawn, so the checks above are not empty.
        for o in TOWN_ONLY.iter().chain(HARBOUR.iter()) {
            assert!(seen.contains(*o), "{o} is never drawn");
        }
        // No row open: refused, not a made-up job.
        assert_eq!(person_job(7, PersonId(1), 200, 0, false, &[]), Err(PackError::NoJob { pack: "builtin".into(), tier: 200 }));
    }

    /// truth:T3: the job is a fixed function of the person, spread over every open row, and its key is
    /// not the key of the sex draw (with a shared key women and men would each get one half of the rows).
    #[test]
    fn person_job_is_deterministic_and_keyed_by_the_person() {
        use std::collections::BTreeSet;
        use we_contracts::scales::Sex;
        use we_core::id::PersonId;
        let tier = TechTier::Medieval.index() as u8;
        let open: BTreeSet<String> = HouseholdPack::builtin().job_rows(tier, 0, false, &[]).iter().map(|(j, _)| j.occupation.clone()).collect();
        assert!(open.len() > 1);
        let (mut women, mut men) = (BTreeSet::new(), BTreeSet::new());
        for pid in (0..400u64).map(PersonId) {
            let job = person_job(7, pid, tier, 0, false, &[]).unwrap();
            assert_eq!(person_job(7, pid, tier, 0, false, &[]).unwrap(), job);
            match person_sex(7, "cousin", pid) {
                Sex::Female => women.insert(job),
                _ => men.insert(job),
            };
        }
        assert_eq!(women, open);
        assert_eq!(men, open);
    }

    /// truth:T3: a colleague and a boss get a row of the head's workplace, and every such row is drawn.
    #[test]
    fn coworker_job_draws_every_row_of_the_workplace_and_no_other() {
        use std::collections::BTreeSet;
        use we_core::id::PersonId;
        for (tier, rank) in [(TechTier::Medieval, 2usize), (TechTier::Modern, 3)] {
            let t = tier.index() as u8;
            let rows = HouseholdPack::builtin().job_rows(t, rank, true, &[Reason::Harbor]);
            let places: BTreeSet<&str> = rows.iter().map(|(j, _)| j.workplace.as_str()).collect();
            assert!(places.len() > 1 && places.len() < rows.len(), "{tier:?}: a workplace with several rows is needed");
            for w in places {
                let want: BTreeSet<String> = rows.iter().filter(|(j, _)| j.workplace == w).map(|(j, _)| j.occupation.clone()).collect();
                let got: BTreeSet<String> = (0..300u64).map(|pid| coworker_job(7, PersonId(pid), t, rank, true, &[Reason::Harbor], w).unwrap()).collect();
                assert_eq!(got, want, "{tier:?} {w}");
            }
            // A workplace with no open row is refused, not answered with another job.
            assert_eq!(coworker_job(7, PersonId(1), t, rank, true, &[Reason::Harbor], "nowhere"), Err(PackError::NoJob { pack: "builtin".into(), tier: t }));
        }
    }

    /// truth:T3: every relation word the household draw produces, and whether that person works. A new
    /// word in the draw fails here until it is put on one side.
    #[test]
    fn known_person_works_covers_every_drawn_relation() {
        use std::collections::BTreeSet;
        const WORKING: [&str; 12] = ["mother", "father", "brother", "sister", "husband", "partner", "cousin", "friend", "neighbour", "landlord", "colleague", "boss"];
        const OTHERS: [&str; 4] = ["son", "daughter", "grandmother", "grandfather"];
        // A cousin is drawn only for a person with no other family (about 2 homes in 1000).
        let mut drawn: BTreeSet<&str> = BTreeSet::new();
        for seed in 0..1000u64 {
            let i = HomeInput { seed, tier: TechTier::Medieval, in_town: false, capital: false, rank: 0, reasons: &[], near: 0, country: 1, t_mean_c: 10.0 };
            drawn.extend(Household::draw(&i).unwrap().people.iter().map(|p| p.relation));
        }
        assert_eq!(drawn, WORKING.iter().chain(OTHERS.iter()).copied().collect::<BTreeSet<&str>>());
        for r in WORKING {
            assert!(known_person_works(r), "{r}");
        }
        // The draw says "husband" or "partner"; "wife" is the same relation.
        assert!(known_person_works("wife"));
        for r in OTHERS {
            assert!(!known_person_works(r), "{r}");
        }
    }

    #[test]
    fn packs_load_validate_and_override() {
        let p = HouseholdPack::builtin();
        p.validate(TechTier::ALL.iter().map(|t| t.index() as u8)).unwrap();
        assert!(p.jobs.len() >= 20 && p.things.len() >= 10);
        // A pack round-trips through JSON.
        let s = serde_json::to_string(p).unwrap();
        assert_eq!(&HouseholdPack::from_json(&s).unwrap(), p);
        // A custom pack drives the draw.
        let custom = HouseholdPack {
            name: "test".into(),
            jobs: vec![JobSpec { occupation: "beekeeper".into(), workplace: "apiary".into(), wage: 1.0, min_rank: 0, item: "smoker".into(), scope: JobScope::Anywhere, first_tier: 0, last_tier: 6 }],
            things: vec!["honey_jar".into(), "candle".into(), "comb".into()],
            kit: vec![],
        };
        custom.validate(0..=6).unwrap();
        let i = HomeInput { seed: 3, tier: TechTier::Medieval, in_town: false, capital: false, rank: 0, reasons: &[], near: 0, country: 1, t_mean_c: 10.0 };
        let h = Household::draw_with(&i, &custom).unwrap();
        assert_eq!((h.occupation.as_str(), h.workplace.as_str()), ("beekeeper", "apiary"));
        assert!(h.belongings.iter().any(|b| b == "smoker"));
        // Bad packs are refused.
        let mut bad = custom.clone();
        bad.jobs[0].wage = -1.0;
        assert!(matches!(bad.validate(0..=6), Err(PackError::BadRow { .. })));
        let mut gap = custom.clone();
        gap.jobs[0].last_tier = 3;
        assert_eq!(gap.validate(0..=6), Err(PackError::NoJob { pack: "test".into(), tier: 4 }));
        // A draw at a tier the pack has no job for is refused, not given a made-up farmer.
        let late = HomeInput { tier: TechTier::Industrial, ..i };
        assert_eq!(Household::draw_with(&late, &gap), Err(PackError::NoJob { pack: "test".into(), tier: TechTier::Industrial.index() as u8 }));
        assert!(matches!(HouseholdPack::from_json("{"), Err(PackError::Parse(_))));
    }

    #[test]
    fn job_rows_follow_the_f5_scope_rank_and_weights() {
        let row = |o: &str, min_rank: usize, scope: JobScope| JobSpec { occupation: o.into(), workplace: "w".into(), wage: 1.0, min_rank, item: "i".into(), scope, first_tier: 1, last_tier: 4 };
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
        let got = |tier: u8, rank: usize, in_town: bool, reasons: &[Reason]| -> Vec<(String, f64)> { pack.job_rows(tier, rank, in_town, reasons).into_iter().map(|(j, w)| (j.occupation.clone(), w)).collect() };
        let v = |x: &[(&str, f64)]| -> Vec<(String, f64)> { x.iter().map(|(o, w)| (o.to_string(), *w)).collect() };
        // Countryside of rank 0 without tags: anywhere rows weigh 2, farmland counts outside a town (3).
        assert_eq!(got(2, 0, false, &[]), v(&[("any", 2.0), ("farmer", 3.0)]));
        // A coastal town of rank 2: town and ranked rows open, the coast tag weighs 3, farmland does not.
        assert_eq!(got(2, 2, true, &[Reason::Coast]), v(&[("any", 2.0), ("town", 2.0), ("ranked", 2.0), ("fisher", 3.0)]));
        // Outside the tier range nothing is open.
        assert!(got(5, 2, true, &[Reason::Coast]).is_empty());
        // The weighted pick walks the cumulative weights: any [0, 0.4), farmer [0.4, 1).
        let rows = pack.job_rows(2, 0, false, &[]);
        assert_eq!(weighted(&rows, 0.39).map(|j| j.occupation.as_str()), Some("any"));
        assert_eq!(weighted(&rows, 0.41).map(|j| j.occupation.as_str()), Some("farmer"));
        assert!(weighted::<&JobSpec>(&[], 0.5).is_none());
    }

    /// The same household in another country earns what `income_in` says, up to the rounding of both to
    /// whole steps; in its own country exactly what it earns.
    #[test]
    fn an_income_moves_between_countries_with_their_money() {
        let mut units = std::collections::BTreeSet::new();
        for country in 0..30u32 {
            let home = |country: u32| {
                let i = HomeInput { seed: 5, tier: TechTier::Medieval, in_town: false, capital: false, rank: 1, reasons: &[], near: 0, country, t_mean_c: 10.0 };
                Household::draw(&i).unwrap().income
            };
            let (here, there) = (CountryMoney::of(5, 0), CountryMoney::of(5, country));
            let (got, want) = (here.income_in(home(0), there) as f64, home(country) as f64);
            let slack = there.step() + here.step() * there.base / here.base;
            assert!((got - want).abs() <= slack, "country {country}: {got} for {want}");
            assert_eq!(got % there.step(), 0.0);
            assert_eq!(there.income_in(home(country), there), home(country));
            units.insert(there.unit as i64);
        }
        assert_eq!(units.len(), 3, "every scale is met: {units:?}");
    }

    #[test]
    fn households_are_sane_at_every_tier() {
        for tier in TechTier::ALL {
            for seed in 0..40u64 {
                let reasons = [Reason::Harbor, Reason::Farmland];
                let i = HomeInput { seed, tier: *tier, in_town: seed % 2 == 0, capital: false, rank: (seed % 6) as usize, reasons: &reasons, near: (seed % 3) as usize, country: 4, t_mean_c: 12.0 };
                let h = Household::draw(&i).unwrap();
                assert_eq!(h, Household::draw(&i).unwrap());
                assert!(h.income > 0 && h.rent >= 0 && h.savings >= 0 && h.rent < h.income);
                assert_eq!(h.rent > 0, h.rented);
                assert!(h.people.iter().any(|p| p.away.is_none()));
                assert!(h.people.iter().all(|p| p.away.is_none_or(|k| k < i.near)));
                assert!(h.belongings.len() >= 7 && h.flat.is_some() == i.in_town);
                assert_eq!(h.site_tag, Some(Reason::Harbor));
                let row = HouseholdPack::builtin().jobs.iter().find(|r| r.occupation == h.occupation && r.workplace == h.workplace).unwrap();
                assert!(row.first_tier <= tier.index() as u8 && tier.index() as u8 <= row.last_tier && row.min_rank <= i.rank);
                assert_eq!(h.belongings.iter().any(|b| b == "phone"), *tier == TechTier::Modern);
                // F.5: in town the place kind is the size tier key of the rank.
                if i.in_town {
                    assert_eq!(h.place_kind, crate::tech::tier_of([0, 500, 2000, 10_000, 50_000, 250_000][i.rank]).key());
                }
            }
        }
    }
}
