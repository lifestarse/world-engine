//! Animals (s06 3.28 anatomy, natural weapons, individuals) and \[NEW\] 8.9 animal physiology
//! (allometric scaling instead of human tables).

use crate::util::{normal, unit};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_checks::body_ref::Body;
use we_checks::combat::{ArmorLayer, Catalog, Weapon};
use we_checks::CheckError;
use we_contracts::animals::{AnimalCard, Web, WildStock, DEAD, FLESH, FOODS, GREEN, HAS, RICH};
pub use we_contracts::animals::{Kinds, Medium};
use we_core::id::WorldSeed;
use we_core::math;
use we_core::scale::BodyPart;

/// \[NEW\] Heaviest body that legs carry at 1 g, kg: bones hold by their section and bear by the volume, so it goes with
/// g^-3. The greatest sauropods weighed about as much \[A\].
pub const LEGS_KG: f64 = 80_000.0;
/// \[NEW\] Heaviest body that flies at 1 g in the air of the sea shore of the Earth, kg, and that air, kg/m3: a great
/// bustard. The power flight asks grows as M^(7/6) g^(3/2) air^(-1/2), what muscles give as M^(2/3) (Pennycuick 1975).
pub const WINGS_KG: f64 = 16.0;
const SHORE_AIR_KG_M3: f64 = 1.225;
/// Land herbivores from this mass have hooves.
pub const HOOF_MIN_KG: f64 = 2.0;
/// Individual mass cv (3 x 0.041).
pub const MASS_CV: f64 = 3.0 * 0.041;
/// Then et al. 2015 (ICES J Mar Sci 72:82): mortality = 4.899 lifespan^-0.916.
pub const THEN_A: f64 = 4.899;
pub const THEN_B: f64 = -0.916;
/// Human anchor mass for weapon scaling, kg.
pub const HUMAN_ANCHOR_KG: f64 = 70.0;
/// \[NEW\] 8.9 blood volume, ml/kg.
pub const ANIMAL_BLOOD_ML_KG: f64 = 70.0;
/// \[NEW\] 8.9 W'0 per kg (human 20 kJ / 70 kg). // [unverified]
pub const ANIMAL_W0_J_KG: f64 = 285.0;

/// \[NEW\] The country an animal lives in.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Country {
    pub gravity_g: f64,
    /// Yearly mean temperature, C.
    pub t_c: f64,
    pub air_kg_m3: f64,
}

impl Country {
    /// A country of the Earth with a yearly mean of `t_c`.
    pub fn on_earth(t_c: f64) -> Country {
        Country {
            gravity_g: 1.0,
            t_c,
            air_kg_m3: SHORE_AIR_KG_M3,
        }
    }
    /// The heaviest body that this country lets live, kg. Water carries whatever swims.
    pub fn heaviest_kg(&self, medium: Medium) -> f64 {
        let g3 = math::powf(self.gravity_g.max(0.01), -3.0);
        match medium {
            Medium::Land => LEGS_KG * g3,
            Medium::Air => WINGS_KG * g3 * self.air_kg_m3.max(0.0) / SHORE_AIR_KG_M3,
            Medium::Water => f64::INFINITY,
        }
    }
    /// Whether a kind can live here at all: its warmth, legs that bear it and air to fly in.
    pub fn suits(&self, c: &AnimalCard) -> bool {
        (c.t_c.0..=c.t_c.1).contains(&self.t_c) && self.heaviest_kg(c.medium) >= c.kg
    }
}

/// Body parts of a natural weapon.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NaturalWeapon {
    Teeth,
    Incisors,
    Claws,
    Beak,
    Horns,
    Hoof,
    Tail,
}

impl NaturalWeapon {
    /// Template weapon in the standard catalogue.
    pub fn template(self) -> &'static str {
        match self {
            NaturalWeapon::Teeth
            | NaturalWeapon::Incisors
            | NaturalWeapon::Claws
            | NaturalWeapon::Beak => "knife",
            NaturalWeapon::Horns => "spear",
            NaturalWeapon::Hoof | NaturalWeapon::Tail => "fist",
        }
    }
    pub fn kind(self) -> we_checks::DamageKind {
        match self {
            NaturalWeapon::Claws => we_checks::DamageKind::Cut,
            NaturalWeapon::Hoof | NaturalWeapon::Tail => we_checks::DamageKind::Blunt,
            _ => we_checks::DamageKind::Pierce,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            NaturalWeapon::Teeth => "teeth",
            NaturalWeapon::Incisors => "incisors",
            NaturalWeapon::Claws => "claws",
            NaturalWeapon::Beak => "beak",
            NaturalWeapon::Horns => "horns",
            NaturalWeapon::Hoof => "hoof",
            NaturalWeapon::Tail => "tail",
        }
    }
}

/// A species of the world.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimalSpecies {
    pub name: String,
    /// Adult mean mass, kg (sexes averaged).
    pub kg: f64,
    pub medium: Medium,
    pub predator: bool,
    pub build: Vec<NaturalWeapon>,
    pub hide: bool,
    /// Male/female mass ratio.
    pub dimorphism: f64,
    pub lifespan_y: f64,
    pub speed_m_s: f64,
}

fn fauna_key(name: &str) -> String {
    format!("fauna:{name}")
}

/// \[NEW\] The body of a kind, read off its card: its horns are what those carry who fight for the others, and so is what
/// one sex weighs more.
pub fn species_of(name: &str, c: &AnimalCard) -> AnimalSpecies {
    let predator = c.hunts();
    let mut build = Vec::new();
    match (c.medium, predator) {
        (Medium::Water, true) => build.push(NaturalWeapon::Teeth),
        (Medium::Water, false) => build.push(NaturalWeapon::Tail),
        (Medium::Air, p) => {
            build.push(NaturalWeapon::Beak);
            if p {
                build.push(NaturalWeapon::Claws);
            }
        }
        (Medium::Land, true) => {
            build.push(NaturalWeapon::Teeth);
            if c.legs + c.hands > 0 {
                build.push(NaturalWeapon::Claws);
            }
        }
        (Medium::Land, false) if c.kg >= HOOF_MIN_KG && c.legs > 0 => {
            build.push(NaturalWeapon::Hoof);
            if c.sign >= HAS {
                build.push(NaturalWeapon::Horns);
            }
        }
        (Medium::Land, false) => build.push(NaturalWeapon::Incisors),
    }
    // Who fights for young is the greater \[A\]; who casts many eggs has room for them.
    let eggs = (1.0 - c.inside) * c.litter / (c.litter + EGGS_ROOM);
    let fights = match c.medium {
        Medium::Air => 0.4,
        _ => 0.7,
    };
    AnimalSpecies {
        name: name.to_string(),
        kg: c.kg,
        medium: c.medium,
        predator,
        build,
        // A skin over bones or a shell; a soft body has none that stops anything.
        hide: c.medium == Medium::Land && c.bone.max(c.shell) >= HAS,
        dimorphism: (1.0 + fights * c.sign) * (1.0 - 0.3 * eggs),
        lifespan_y: c.life_y,
        speed_m_s: c.speed_m_s,
    }
}

/// \[A\] With so many eggs at a time she who lays them is half as much greater for them as she can be.
const EGGS_ROOM: f64 = 100.0;

/// \[NEW\] \[A\] How well a beast is made to eat one with the natural logarithm of the mass ratio `over`: best at twenty times
/// its mass.
pub fn fits_gape(over: f64) -> f64 {
    if over < -1.0 {
        return 0.0;
    }
    let d = (over - 3.0) / 2.0;
    1.0 / (1.0 + d * d)
}

/// \[NEW\] What a grown one of this kind burns in a year of life in the open, kcal. Cold blood goes by the warmth round it.
pub fn need_kcal_year(web: &Web, c: &AnimalCard, t_c: f64) -> f64 {
    crate::needs::kleiber_kcal_day(c.kg)
        * web.active
        * YEAR_DAYS
        * c.costs
        * blood_pace(web, c.warm, t_c)
}

/// \[NEW\] What blood so warm burns at rest against warm blood.
pub fn blood_pace(web: &Web, warm: f64, t_c: f64) -> f64 {
    warm + (1.0 - warm) * web.cold_need * cold_pace(web, t_c)
}

/// \[NEW\] How fast cold blood burns in this warmth against the warmth of warm blood.
pub fn cold_pace(web: &Web, t_c: f64) -> f64 {
    let t_k = t_c.max(web.cold_least_c) + 273.15;
    math::exp(web.cold_ev / BOLTZMANN_EV_K * (1.0 / WARM_BLOOD_K - 1.0 / t_k))
}

/// \[NEW\] New grown ones of a year for each that lives: the flesh a kind makes beside what it burns
/// (`need_kcal_year`), in bodies of its own mass. In a full country as many die.
pub fn young_a_year(web: &Web, c: &AnimalCard, t_c: f64) -> f64 {
    let grows = web.grows(c.warm);
    need_kcal_year(web, c, t_c) * grows / (1.0 - grows) / (web.flesh_kcal_kg * c.kg)
}

/// \[NEW\] A kind that stands `per_km2` thick in a country of this warmth.
pub fn wild_stock(web: &Web, c: &AnimalCard, t_c: f64, per_km2: f64) -> WildStock {
    WildStock {
        per_km2,
        full_km2: per_km2,
        young_a_day: young_a_year(web, c, t_c) / YEAR_DAYS,
        stray_km: web.stray_km * math::powf(c.kg, web.stray_exp),
        card: *c,
    }
}
/// Days of a year of the Earth, for which growth is counted.
const YEAR_DAYS: f64 = 365.25;
const BOLTZMANN_EV_K: f64 = 8.617e-5;
/// Blood of a warm animal, K.
const WARM_BLOOD_K: f64 = 310.15;

/// \[NEW\] The plants of a country, on its land or in its water.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Pasture {
    /// What grows in a year, g of dry matter per m2.
    pub grows_g_m2: f64,
    /// Part of it that can be eaten where it stands (the part of its leaves and fruit that hangs low).
    pub reach: f64,
    pub km2: f64,
}

/// \[A\] Where others of the planet cannot live, their food lies for those who can: one of them gets at most so many times his
/// common part of it, as much as a full table feeds against one that is eaten down (`FULL_TABLE` of the tree of life).
const MOST_LEFT: f64 = 2.5;

/// \[NEW\] How many of each of `kinds` live on a km2 of the land (or of the water) of a country: as many as its food keeps.
/// The food is what grows there, in the parts of `Web::lies`. Each kind gets its part of what is digested of each
/// (`AnimalCard::takes`), burns the most and makes new flesh of the rest. That flesh feeds the hunters, and what of it no hunter
/// gets falls to the eaters of the dead, as do leaves and fruit that hang too high for all. So nothing is eaten that did not
/// grow there. A kind that has less than `Web::least_kind` in its country does not live there, and feeds nobody.
pub fn per_km2(
    web: &Web,
    kinds: &Kinds,
    at: &Country,
    food: &Pasture,
    water: bool,
) -> BTreeMap<String, f64> {
    let grown = food.grows_g_m2.max(0.0) * 1000.0 * web.plant_kcal_kg;
    let all: Vec<(&String, &AnimalCard)> = kinds
        .iter()
        .filter(|(_, c)| c.in_water() == water)
        .collect();
    let taken = |of: &[(&String, &AnimalCard)], f: usize| -> f64 {
        of.iter().map(|(_, c)| c.takes[f]).sum()
    };
    let mut here: Vec<(&String, &AnimalCard)> =
        all.iter().filter(|(_, c)| at.suits(c)).copied().collect();
    loop {
        let mut room = [0.0; FOODS];
        for (f, x) in room.iter_mut().enumerate() {
            let now = taken(&here, f);
            if now > 0.0 {
                *x = (taken(&all, f) / now).min(MOST_LEFT);
            }
        }
        // What stands within the reach of a kind: the high part for as much of its life as it is up there.
        let reach = |c: &AnimalCard, f: usize| {
            if f == GREEN || f == RICH {
                food.reach + (1.0 - food.reach) * c.above
            } else {
                1.0
            }
        };
        let part = |c: &AnimalCard, f: usize| c.takes[f] * room[f];
        let mut dead = grown * web.part(DEAD, water);
        for f in [GREEN, RICH] {
            let high: f64 = here.iter().map(|(_, c)| part(c, f) * c.above).sum();
            dead += grown * web.part(f, water) * (1.0 - food.reach) * (1.0 - high).max(0.0);
        }
        dead *= web.digests(DEAD);
        // New flesh of a year as food, `flesh`, is made of what is eaten, and that partly of flesh: one equation for all.
        let hunted: f64 = here.iter().map(|(_, c)| part(c, FLESH)).sum();
        let of_flesh = |c: &AnimalCard| part(c, FLESH) + part(c, DEAD) * (1.0 - hunted).max(0.0);
        let of_growth = |c: &AnimalCard| {
            let plants: f64 = (0..FLESH)
                .filter(|f| *f != DEAD)
                .map(|f| part(c, f) * reach(c, f) * grown * web.part(f, water) * web.digests(f))
                .sum();
            plants + part(c, DEAD) * dead
        };
        let made = |of: &dyn Fn(&AnimalCard) -> f64| -> f64 {
            let new: f64 = here.iter().map(|(_, c)| web.grows(c.warm) * of(c)).sum();
            new * web.digests(FLESH)
        };
        let flesh = made(&of_growth) / (1.0 - made(&of_flesh));
        let lives = |c: &AnimalCard| {
            (of_growth(c) + of_flesh(c) * flesh) * (1.0 - web.grows(c.warm))
                / need_kcal_year(web, c, at.t_c)
        };
        let out: BTreeMap<String, f64> = here
            .iter()
            .map(|(name, c)| (name.to_string(), lives(c)))
            .filter(|(_, n)| *n > 0.0 && n * food.km2 >= web.least_kind)
            .collect();
        if out.len() == here.len() {
            return out;
        }
        here.retain(|(name, _)| out.contains_key(*name));
    }
}

/// \[A\] At so much of the common prey a hunter finds half of the most he can get: he sees, runs and digests no faster.
const HALF_FULL: f64 = 0.4;
/// \[A\] Hunters stand in each other's way and fight for their ground: each gets less with this power of how many they are.
const IN_THE_WAY: f64 = 0.3;
/// Longest step of the numbers of a country, days, and how far one kind may go in it (logarithm).
const STEP_D: f64 = 5.0;
const STEP_MOST: f64 = 0.7;
/// \[A\] The most of the young of a kind that hunters get; the rest dies of want and age.
const KILLED_MOST: f64 = 0.9;
/// Whoever is this small a part of its number is the last of its kind there.
const LAST: f64 = 1.0e-6;
/// \[A\] A gap of so many years is lived whole; the numbers of a longer one no longer know where they began.
const REMEMBERS_Y: f64 = 100.0;

/// \[NEW\] Young of a kind against those of a full country when each finds so many times its need: a full table feeds
/// `MOST_LEFT` times as many, and who finds nothing has none.
fn bears(food: f64) -> f64 {
    MOST_LEFT * food / (MOST_LEFT - 1.0 + food)
}

/// What a hunter gets against what he needs where there is so much prey against a full country (Holling 1959, type II).
fn catches(prey: f64) -> f64 {
    prey * (1.0 + HALF_FULL) / (prey + HALF_FULL)
}

/// \[NEW\] The wild kinds of a country live on for so many days from the numbers `now`, each against as many as the food keeps
/// (`WildStock::per_km2`; one that is not named is whole). Each has its own part of what grows, so where few are left each
/// finds more and bears more; hunters bear by the prey there is and kill by how many they are. At their full numbers as many are born as
/// die, and nobody comes from nothing: into a country with others around it (`across_km`, from its middle to its edge;
/// None = there is none beyond) the young of these stray.
pub fn live_on(
    fauna: &BTreeMap<String, WildStock>,
    now: &mut BTreeMap<String, f64>,
    days: f64,
    across_km: Option<f64>,
) {
    let web = &we_contracts::animals::table().web;
    for water in [false, true] {
        let of: Vec<(&String, &WildStock)> = fauna
            .iter()
            .filter(|(_, s)| s.card.in_water() == water && s.per_km2 > 0.0)
            .collect();
        let whole = |(name, _): &(&String, &WildStock)| now.get(*name).is_none_or(|x| *x == 1.0);
        if of.iter().all(whole) {
            continue;
        }
        // Who hunts whom: each hunter eats of the kinds that fit his jaws as much as there is new flesh of them.
        let mut killed = vec![0.0; of.len()];
        let mut hunts: Vec<(usize, Vec<(usize, f64)>, f64)> = Vec::new();
        for (i, (_, h)) in of
            .iter()
            .enumerate()
            .filter(|(_, r)| r.1.card.food[FLESH] > 0.0)
        {
            let mut prey: Vec<(usize, f64)> = (of.iter().enumerate())
                .map(|(j, (_, s))| {
                    let new = s.per_km2 * s.young_a_day * s.card.kg;
                    // He goes after what suits him, not after whatever he could swallow \[A\].
                    let fits = fits_gape(math::ln(h.card.kg / s.card.kg));
                    (j, new * fits * fits)
                })
                .filter(|(_, w)| *w > 0.0)
                .collect();
            let all: f64 = prey.iter().map(|p| p.1).sum();
            if !(all > 0.0) {
                continue;
            }
            prey.iter_mut().for_each(|p| p.1 /= all);
            let eats = h.per_km2 * h.young_a_day * h.card.kg * h.card.food[FLESH]
                / web.grows(h.card.warm)
                / web.digests(FLESH);
            for (j, part) in &prey {
                let s = of[*j].1;
                killed[*j] += eats * part / (s.per_km2 * s.young_a_day * s.card.kg);
            }
            hunts.push((i, prey, eats));
        }
        // Of a kind no more is killed than is born.
        let most = |j: usize| (KILLED_MOST / killed[j].max(1e-300)).min(1.0);
        let by: Vec<Vec<(usize, f64)>> = (hunts.iter())
            .map(|(_, prey, eats)| {
                let part = |(j, part): &(usize, f64)| {
                    let s = of[*j].1;
                    let new = s.per_km2 * s.young_a_day * s.card.kg;
                    (*j, eats * part / new * most(*j))
                };
                prey.iter().map(part).collect()
            })
            .collect();
        let strays: Vec<f64> = (of.iter())
            .map(|(_, s)| {
                across_km.map_or(0.0, |km| {
                    math::exp(-std::f64::consts::LN_2 * km / s.stray_km)
                })
            })
            .collect();
        let mut x: Vec<f64> = (of.iter())
            .map(|(name, _)| now.get(*name).copied().unwrap_or(1.0))
            .collect();
        let days = days.clamp(0.0, REMEMBERS_Y * YEAR_DAYS);
        let steps = (days / STEP_D).ceil().max(1.0);
        let dt = days / steps;
        for _ in 0..steps as u64 {
            let (mut gets, mut dies) = (vec![0.0; of.len()], vec![0.0; of.len()]);
            for ((i, prey, _), by) in hunts.iter().zip(&by) {
                let there: f64 = prey.iter().map(|(j, w)| w * x[*j]).sum();
                gets[*i] = catches(there) * math::powf(x[*i].max(LAST), -IN_THE_WAY);
                let each = x[*i] * gets[*i] / there.max(LAST);
                by.iter().for_each(|(j, w)| dies[*j] += w * each);
            }
            for (i, (_, s)) in of.iter().enumerate() {
                let flesh = s.card.food[FLESH];
                let food = (1.0 - flesh) / x[i].max(LAST) + flesh * gets[i];
                let other = 1.0 - killed[i].min(KILLED_MOST);
                let more = s.young_a_day * dt * (bears(food) - other - dies[i]);
                let come = (1.0 - math::exp(-s.young_a_day * dt)) * strays[i] * (1.0 - x[i]);
                x[i] = x[i] * math::exp(more.clamp(-STEP_MOST, STEP_MOST)) + come;
                if x[i] < LAST {
                    x[i] = 0.0;
                }
            }
        }
        for ((name, _), x) in of.iter().zip(x) {
            if (x - 1.0).abs() < 1.0e-4 {
                now.remove(*name);
            } else {
                now.insert((*name).clone(), x);
            }
        }
    }
}

/// \[A\] Chance that a beast gives a germ of the beasts on in a day of closeness, how hard it takes them, how many of the hard
/// cases die, and the days for which one is safe after it.
const BEASTS_GIVE: f64 = 0.06;
const BEASTS_SUFFER: f64 = 0.35;
const BEASTS_DIE: f64 = 0.4;
const BEASTS_SAFE_D: u32 = 730;
/// \[A\] Part of the beasts of a common country that carry such a germ on a mean day: for these the chances to leap to people
/// are told (`IllnessSpec::herd_leap`, `IllnessSpec::wild_leap`).
pub const BEASTS_ILL: f64 = 0.02;

/// \[NEW\] A germ that leaps from beasts to people, as it goes round among the beasts; None = it lives in people or in water.
pub fn in_beasts(spec: &crate::illness::IllnessSpec) -> Option<crate::illness::IllnessSpec> {
    let leaps = spec.herd_leap + spec.wild_leap > 0.0 && !spec.waterborne;
    leaps.then(|| crate::illness::IllnessSpec {
        contagion: BEASTS_GIVE,
        virulence: BEASTS_SUFFER,
        death_severe: BEASTS_DIE,
        immunity_days: Some(BEASTS_SAFE_D),
        herd_leap: 0.0,
        wild_leap: 0.0,
        ..spec.clone()
    })
}

/// \[NEW\] What is left of a kind, against a full country, where the hunters of each km2 spend so many hours a day on it for good:
/// the young that find more food just make up for those that are taken.
pub fn left_under(s: &WildStock, hours_km2_day: f64) -> f64 {
    let taken = hours_km2_day * s.card.swept_km2_h() / s.young_a_day.max(1e-300);
    ((MOST_LEFT / (1.0 + taken) - 1.0) / (MOST_LEFT - 1.0)).max(0.0)
}

/// von Bertalanffy growth share of adult mass at age t.
pub fn growth_frac(adult_kg: f64, lifespan_y: f64, t_y: f64) -> f64 {
    let mg = adult_kg * 1000.0;
    let b = (0.097 * math::powf(mg, 0.92) / mg).min(0.5);
    let mortality = THEN_A * math::powf(lifespan_y.max(0.01), THEN_B);
    let k = mortality / 1.5;
    let x = 1.0 - (1.0 - math::cbrt(b)) * math::exp(-k * t_y.max(0.0));
    x * x * x
}

/// One animal with physiology (8.9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimalBody {
    pub species: String,
    pub id: u64,
    pub female: bool,
    pub age_y: f64,
    pub kg: f64,
    /// Kleiber 70 M^0.75 kcal/day.
    pub bmr_kcal_day: f64,
    pub blood_l: f64,
    pub w0_j: f64,
    pub sprint_m_s: f64,
    /// Water need, ml/day (human 2500 ml at 1700 kcal scaled by BMR).
    pub water_ml_day: f64,
    pub weapons: Vec<Weapon>,
    pub hide: Option<ArmorLayer>,
}

/// Natural weapon by geometric similarity: mass x r, speed of the fist, contact x r^(2/3), reach x r^(1/3).
pub fn natural_weapon(
    w: NaturalWeapon,
    kg: f64,
    anchor_kg: f64,
    cat: &Catalog,
) -> Result<Weapon, CheckError> {
    let r = kg / anchor_kg;
    let fist = cat.weapon("fist")?;
    let t = cat.weapon(w.template())?;
    let mut out = t.clone();
    out.name = w.key().to_string();
    out.kind = w.kind();
    out.mass_kg = fist.mass_kg * r;
    out.speed_m_s = fist.speed_m_s;
    out.contact_cm2 = t.contact_cm2 * math::powf(r, 2.0 / 3.0);
    out.reach_m = Some(fist.reach_m.unwrap_or(1.0) * math::cbrt(r));
    out.bare_hand = false;
    out.range_m = None;
    out.max_range_m = None;
    Ok(out)
}

/// Hide: excess = r^(1/3) - 1 > 0 -> leather x excess on all parts.
pub fn hide_of(kg: f64, anchor_kg: f64, cat: &Catalog) -> Result<Option<ArmorLayer>, CheckError> {
    let excess = math::cbrt(kg / anchor_kg) - 1.0;
    if excess <= 0.0 {
        return Ok(None);
    }
    let mut l = cat.armor_layer("leather")?.clone();
    l.name = "hide".into();
    l.parts = BodyPart::ALL.iter().copied().collect();
    for a in &mut l.absorb_j {
        *a *= excess;
    }
    l.rigid = false;
    Ok(Some(l))
}

/// animal_individual(species, seed, id, age_y, anchor_kg).
pub fn animal_individual(
    sp: &AnimalSpecies,
    seed: WorldSeed,
    id: u64,
    age_y: f64,
    anchor_kg: f64,
) -> Result<AnimalBody, CheckError> {
    let key = (fauna_key(&sp.name), id);
    let female = unit(seed, (key.0.as_str(), key.1), "sex") < 0.5;
    let fem = 2.0 * sp.kg / (1.0 + sp.dimorphism);
    let adult = if female { fem } else { fem * sp.dimorphism };
    let z = normal(seed, (key.0.as_str(), key.1), "kg");
    let kg = adult
        * growth_frac(adult, sp.lifespan_y, age_y)
        * math::exp(MASS_CV * z - MASS_CV * MASS_CV / 2.0);
    let cat = Catalog::standard();
    let weapons = sp
        .build
        .iter()
        .map(|w| natural_weapon(*w, kg, anchor_kg, &cat))
        .collect::<Result<Vec<_>, _>>()?;
    let hide = if sp.hide {
        hide_of(kg, anchor_kg, &cat)?
    } else {
        None
    };
    let bmr = crate::needs::kleiber_kcal_day(kg);
    Ok(AnimalBody {
        species: sp.name.clone(),
        id,
        female,
        age_y,
        kg,
        bmr_kcal_day: bmr,
        blood_l: kg * ANIMAL_BLOOD_ML_KG / 1000.0,
        w0_j: kg * ANIMAL_W0_J_KG,
        sprint_m_s: sp.speed_m_s * growth_frac(adult, sp.lifespan_y, age_y).min(1.0),
        water_ml_day: 2500.0 * bmr / 1700.0,
        weapons,
        hide,
    })
}

impl AnimalBody {
    /// \[NEW\] 8.9 a checks body for combat: human part layout reused; size-scaled attributes. // [unverified]
    pub fn phys(&self) -> Result<Body, CheckError> {
        let mut b = Body::reference(20.0)?;
        let r = self.kg / HUMAN_ANCHOR_KG;
        b.mass_kg = self.kg;
        b.height_m *= math::cbrt(r);
        b.grip_kg = we_checks::body_ref::REF_GRIP_KG * math::powf(r, 2.0 / 3.0);
        b.sprint_m_s = self.sprint_m_s;
        b.reaction_ms = 240.0 * math::powf(r, 0.25).clamp(0.5, 2.0);
        b.speech = 0.0;
        b.cognition = 0.2;
        b.fine_motor = 0.1;
        Ok(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given() -> &'static Kinds {
        &we_contracts::animals::table().given
    }

    #[test]
    fn a_body_follows_from_the_card() {
        let of = |name: &str| species_of(name, &given()[name]);
        assert!(of("predator").predator && !of("ungulate").predator);
        assert!(of("ungulate").build.contains(&NaturalWeapon::Hoof));
        // Horns and a greater male go with what those carry who court.
        let plain = AnimalCard {
            sign: 0.0,
            ..given()["ungulate"]
        };
        assert!(of("ungulate").build.contains(&NaturalWeapon::Horns));
        assert!(!species_of("ungulate", &plain)
            .build
            .contains(&NaturalWeapon::Horns));
        assert!(of("ungulate").dimorphism > 1.2 && of("fish").dimorphism < 1.0);
        // A fish lives on other fish for the most part; one that eats weed has nothing but its tail.
        assert_eq!(of("fish").build, vec![NaturalWeapon::Teeth]);
        let grazer = AnimalCard {
            food: [1.0, 0.0, 0.0, 0.0, 0.0],
            ..given()["fish"]
        };
        assert_eq!(species_of("fish", &grazer).build, vec![NaturalWeapon::Tail]);
        assert_eq!(of("ungulate"), of("ungulate"));
        assert!(of("ungulate").hide && !of("worm").hide && !of("fish").hide);
    }

    /// \[NEW\] A country that is hunted holds fewer, the more hours the fewer, and one that is let alone fills up again.
    #[test]
    fn what_is_hunted_falls_and_comes_back() {
        let web = &we_contracts::animals::table().web;
        let deer = wild_stock(web, &given()["ungulate"], 10.0, 5.0);
        assert_eq!(left_under(&deer, 0.0), 1.0);
        assert!(left_under(&deer, 0.1) > left_under(&deer, 1.0));
        let fauna = BTreeMap::from([("ungulate".to_string(), deer)]);
        let mut now = BTreeMap::from([("ungulate".to_string(), 0.4)]);
        live_on(&fauna, &mut now, 365.0, None);
        let soon = now.get("ungulate").copied().unwrap_or(1.0);
        assert!(soon > 0.4 && soon < 1.0, "{soon}");
        live_on(&fauna, &mut now, 100.0 * 365.0, None);
        assert!(now.get("ungulate").copied().unwrap_or(1.0) > 0.95);
    }

    #[test]
    fn gravity_and_air_set_the_heaviest_body() {
        let earth = Country::on_earth(15.0);
        let heavy = Country {
            gravity_g: 2.0,
            ..earth
        };
        let thin = Country {
            air_kg_m3: earth.air_kg_m3 / 1000.0,
            ..earth
        };
        assert!((heavy.heaviest_kg(Medium::Land) - LEGS_KG / 8.0).abs() < 1e-6);
        assert!((heavy.heaviest_kg(Medium::Air) - WINGS_KG / 8.0).abs() < 1e-9);
        let bird = given()["bird"];
        assert!(heavy.suits(&bird) && !thin.suits(&bird));
    }

    /// Numbers follow the food, hunters follow the prey, and where nothing grows nobody lives.
    #[test]
    fn a_country_keeps_as_many_as_it_feeds() {
        let web = &we_contracts::animals::table().web;
        let at = Country::on_earth(15.0);
        let live = |grows_g_m2: f64, km2: f64| {
            let food = Pasture {
                grows_g_m2,
                reach: 1.0,
                km2,
            };
            per_km2(web, given(), &at, &food, false)
        };
        let (poor, rich) = (live(300.0, 1.0e6), live(600.0, 1.0e6));
        assert!((rich["ungulate"] / poor["ungulate"] - 2.0).abs() < 1e-9);
        assert!((rich["predator"] / poor["predator"] - 2.0).abs() < 1e-9);
        assert!(rich["predator"] < 0.1 * rich["ungulate"]);
        assert!(!rich.contains_key("fish"));
        assert!(live(0.0, 1.0e6).is_empty());
        let small = live(300.0, 1.0e3);
        assert!(small.contains_key("ungulate") && !small.contains_key("predator"));
    }

    /// All that is digested on the land is no more than what of its growth can be.
    #[test]
    fn nothing_is_eaten_that_did_not_grow() {
        let web = &we_contracts::animals::table().web;
        for (t_c, reach) in [(15.0, 1.0), (15.0, 0.2), (-20.0, 1.0)] {
            let (at, km2) = (Country::on_earth(t_c), 1.0e6);
            let food = Pasture {
                grows_g_m2: 500.0,
                reach,
                km2,
            };
            let burnt: f64 = per_km2(web, given(), &at, &food, false)
                .iter()
                .map(|(name, n)| n * need_kcal_year(web, &given()[name], t_c))
                .sum();
            assert!(burnt > 0.0 && burnt < 500.0 * 1000.0 * web.plant_kcal_kg * web.digests_plants);
        }
    }

    #[test]
    fn individuals() {
        let w = species_of("predator", &given()["predator"]);
        let young = animal_individual(&w, WorldSeed(2), 1, 0.1, 70.0).unwrap();
        let adult = animal_individual(&w, WorldSeed(2), 1, 8.0, 70.0).unwrap();
        assert!(young.kg < adult.kg);
        assert!(growth_frac(30.0, 10.0, 50.0) > 0.99);
        assert_eq!(adult.weapons.len(), 2);
        assert!(adult.phys().is_ok());
        assert!((adult.bmr_kcal_day - 70.0 * math::powf(adult.kg, 0.75)).abs() < 1e-9);
        let big = natural_weapon(NaturalWeapon::Teeth, 560.0, 70.0, &Catalog::standard()).unwrap();
        assert!((big.mass_kg - 2.5 * 8.0).abs() < 1e-9);
        assert!(hide_of(560.0, 70.0, &Catalog::standard())
            .unwrap()
            .is_some());
        assert!(hide_of(10.0, 70.0, &Catalog::standard()).unwrap().is_none());
    }
}
