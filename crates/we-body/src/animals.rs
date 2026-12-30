//! Animals (s06 3.28 anatomy, natural weapons, individuals) and \[NEW\] 8.9 animal physiology
//! (allometric scaling instead of human tables).

use crate::util::{normal, unit};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_checks::body_ref::Body;
use we_checks::combat::{ArmorLayer, Catalog, Weapon};
use we_checks::CheckError;
pub use we_contracts::animals::Medium;
use we_contracts::animals::{AnimalRow, AnimalTable, Web, WildStock, DEAD, PLANTS};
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
/// World scatter of species mass, log10 sd. // [unverified]
pub const MASS_SCATTER: f64 = 0.3;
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

/// The table of the kinds by name.
pub type Kinds = BTreeMap<String, AnimalRow>;

/// \[NEW\] The country an animal lives in.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Country {
    pub gravity_g: f64,
    /// Yearly mean temperature, C.
    pub t_c: f64,
    /// Rain of a year, mm.
    pub rain_mm: f64,
    pub air_kg_m3: f64,
}

impl Country {
    /// A country of the Earth with a yearly mean of `t_c` and rain enough.
    pub fn on_earth(t_c: f64) -> Country {
        Country {
            gravity_g: 1.0,
            t_c,
            rain_mm: 1000.0,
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
    /// Whether a kind can live here at all: its warmth, its rain, and air to fly in.
    pub fn suits(&self, r: &AnimalRow) -> bool {
        (r.t_c.0..=r.t_c.1).contains(&self.t_c)
            && (r.medium == Medium::Water || self.rain_mm >= r.rain_mm)
            && self.heaviest_kg(r.medium) >= LEAST_OF_ITS_SIZE * r.kg
    }
}

/// \[NEW\] A kind that would have to be smaller than this part of its size on the Earth is no longer that kind \[A\].
const LEAST_OF_ITS_SIZE: f64 = 0.1;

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

/// Climate factor of size (Bergmann on land, temperature-size rule in water), clamped 0.7..1.3.
pub fn climate_factor(medium: Medium, t_mean_c: f64) -> f64 {
    let f = match medium {
        Medium::Water => math::exp(-0.03 * (t_mean_c - 15.0)),
        _ => 1.0 - 0.005 * (t_mean_c - 15.0),
    };
    f.clamp(0.7, 1.3)
}

/// The species of `fauna` keyed by `SpeciesId::of_fauna(seed, name)` (the same id the scene layer gives a beast of that
/// name).
pub fn fauna_by_id(
    seed: WorldSeed,
    rows: &Kinds,
    at: &Country,
) -> BTreeMap<we_contracts::keys::SpeciesId, AnimalSpecies> {
    fauna(seed, rows, at)
        .into_iter()
        .map(|(n, s)| (we_contracts::keys::SpeciesId::of_fauna(seed, &n), s))
        .collect()
}

/// The kinds that can live in a country, by name, each with the size it has there: that of its row, the scatter of the
/// world, the warmth and the gravity, and never more than legs or wings carry there.
pub fn fauna(seed: WorldSeed, rows: &Kinds, at: &Country) -> BTreeMap<String, AnimalSpecies> {
    let mut out = BTreeMap::new();
    for (name, r) in rows.iter().filter(|(_, r)| at.suits(r)) {
        let key = fauna_key(name);
        let scatter = math::powf(10.0, MASS_SCATTER * normal(seed, key.as_str(), "mass"));
        let env = climate_factor(r.medium, at.t_c) / at.gravity_g.max(0.6);
        let kg = (r.kg * scatter * env).min(at.heaviest_kg(r.medium));
        let pred = r.hunts();
        let mut build = Vec::new();
        let mut hide = false;
        match (r.medium, pred) {
            (Medium::Water, true) => build.push(NaturalWeapon::Teeth),
            (Medium::Water, false) => build.push(NaturalWeapon::Tail),
            (Medium::Air, p) => {
                build.push(NaturalWeapon::Beak);
                if p {
                    build.push(NaturalWeapon::Claws);
                }
            }
            (Medium::Land, true) => {
                build.extend([NaturalWeapon::Teeth, NaturalWeapon::Claws]);
                hide = true;
            }
            (Medium::Land, false) => {
                hide = true;
                if kg >= HOOF_MIN_KG {
                    build.push(NaturalWeapon::Hoof);
                    if unit(seed, key.as_str(), "horns") < 0.5 {
                        build.push(NaturalWeapon::Horns);
                    }
                } else {
                    build.push(NaturalWeapon::Incisors);
                }
            }
        }
        let (lo, hi) = match r.medium {
            Medium::Land => (1.0, 1.5),
            Medium::Air => (0.9, 1.3),
            Medium::Water => (0.8, 1.0),
        };
        let dimorphism = lo + (hi - lo) * unit(seed, key.as_str(), "dimorph");
        out.insert(
            name.clone(),
            AnimalSpecies {
                name: name.clone(),
                kg,
                medium: r.medium,
                predator: pred,
                build,
                hide,
                dimorphism,
                lifespan_y: r.lifespan_y,
                speed_m_s: r.speed_m_min / 60.0,
            },
        );
    }
    out
}

/// \[NEW\] What a grown one of this mass burns in a year of life in the open, kcal. Cold blood goes by the warmth round it.
pub fn need_kcal_year(web: &Web, r: &AnimalRow, kg: f64, t_c: f64) -> f64 {
    let warm = crate::needs::kleiber_kcal_day(kg) * web.active * YEAR_DAYS;
    if r.warm {
        return warm;
    }
    warm * web.cold_need * cold_pace(web, t_c)
}

/// \[NEW\] How fast cold blood burns in this warmth against the warmth of warm blood.
pub fn cold_pace(web: &Web, t_c: f64) -> f64 {
    let t_k = t_c.max(web.cold_least_c) + 273.15;
    math::exp(web.cold_ev / BOLTZMANN_EV_K * (1.0 / WARM_BLOOD_K - 1.0 / t_k))
}

/// \[NEW\] New grown ones of a year for each that lives: the flesh a kind makes beside what it burns
/// (`need_kcal_year`), in bodies of its own mass. In a full country as many die.
pub fn young_a_year(web: &Web, r: &AnimalRow, kg: f64, t_c: f64) -> f64 {
    let grows = if r.warm {
        web.warm_grows
    } else {
        web.cold_grows
    };
    need_kcal_year(web, r, kg, t_c) * grows / (1.0 - grows) / (web.flesh_kcal_kg * kg)
}

/// \[NEW\] A kind that stands `per_km2` thick in a country of this warmth.
pub fn wild_stock(web: &Web, r: &AnimalRow, kg: f64, t_c: f64, per_km2: f64) -> WildStock {
    WildStock {
        per_km2,
        young_a_day: young_a_year(web, r, kg, t_c) / YEAR_DAYS,
        stray_km: web.stray_km * math::powf(kg, web.stray_exp),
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
    /// Part of it that can be eaten where it stands (`AnimalTable::reach`).
    pub reach: f64,
    pub km2: f64,
}

/// What one kind has of its food, kcal per km2 and year.
struct Fed<'a> {
    table: &'a AnimalTable,
    fauna: &'a BTreeMap<String, AnimalSpecies>,
    t_c: f64,
    km2: f64,
    dead: f64,
    /// By name: what it digests of the plants.
    plants: BTreeMap<&'a str, f64>,
    /// By name: how many live on a km2 and the new flesh of a year.
    out: BTreeMap<&'a str, (f64, f64)>,
}

impl<'a> Fed<'a> {
    /// The new flesh of a kind; its prey is worked out first (nobody eats his own eaters: the table is checked).
    fn flesh(&mut self, name: &'a str) -> f64 {
        if let Some((_, flesh)) = self.out.get(name) {
            return *flesh;
        }
        let (Some(grazed), Some(r), Some(sp)) = (
            self.plants.get(name).copied(),
            self.table.kinds.get(name),
            self.fauna.get(name),
        ) else {
            return 0.0;
        };
        let web = &self.table.web;
        let mut digested = grazed;
        for (food, part) in &r.eats {
            digested += part
                * match food.as_str() {
                    PLANTS => 0.0,
                    DEAD => self.dead * web.digests_dead,
                    prey => self.flesh(prey) * web.digests_flesh,
                };
        }
        let grows = if r.warm {
            web.warm_grows
        } else {
            web.cold_grows
        };
        let n = digested * (1.0 - grows) / need_kcal_year(web, r, sp.kg, self.t_c);
        let lives = n * self.km2 >= web.least_kind;
        let got = if lives {
            let young = n * young_a_year(web, r, sp.kg, self.t_c);
            (n, young * sp.kg * web.flesh_kcal_kg)
        } else {
            (0.0, 0.0)
        };
        self.out.insert(name, got);
        got.1
    }
}

/// \[NEW\] How many of each kind of `fauna` live on a km2 of the land (or of the water) of a country: as many as its food
/// keeps. The food is what grows there. Each kind finds its part of what it eats, digests a part of that, burns the most
/// and makes new flesh of the rest; that flesh feeds the hunters. What nobody digested alive is dead matter for others.
/// A kind that finds too little to have `Web::least_kind` in its country does not live there, and feeds nobody.
pub fn per_km2(
    table: &AnimalTable,
    fauna: &BTreeMap<String, AnimalSpecies>,
    at: &Country,
    food: &Pasture,
    water: bool,
) -> BTreeMap<String, f64> {
    let web = &table.web;
    let grown = food.grows_g_m2.max(0.0) * 1000.0 * web.plant_kcal_kg;
    let here = |r: &AnimalRow| (r.medium == Medium::Water) == water;
    let plants: BTreeMap<&str, f64> = table
        .kinds
        .iter()
        .filter(|(name, r)| here(r) && fauna.contains_key(*name))
        .map(|(name, r)| {
            let part = r.eats.get(PLANTS).copied().unwrap_or(0.0);
            (
                name.as_str(),
                grown * food.reach * part * web.digests_plants,
            )
        })
        .collect();
    let names: Vec<&str> = plants.keys().copied().collect();
    let mut fed = Fed {
        table,
        fauna,
        t_c: at.t_c,
        km2: food.km2,
        dead: grown - plants.values().sum::<f64>(),
        plants,
        out: BTreeMap::new(),
    };
    for name in names {
        fed.flesh(name);
    }
    fed.out
        .into_iter()
        .filter(|(_, (n, _))| *n > 0.0)
        .map(|(name, (n, _))| (name.to_string(), n))
        .collect()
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

    fn row(kg: f64, speed_m_min: f64, medium: Medium, eats: &[(&str, f64)]) -> AnimalRow {
        AnimalRow {
            kg,
            warm: medium != Medium::Water,
            lifespan_y: 10.0,
            speed_m_min,
            medium,
            t_c: (-50.0, 50.0),
            rain_mm: 0.0,
            stomach: 0.1,
            sea: false,
            eats: eats.iter().map(|(n, p)| (n.to_string(), *p)).collect(),
        }
    }

    fn rows() -> Kinds {
        BTreeMap::from([
            (
                "deer".into(),
                row(50.0, 900.0, Medium::Land, &[(PLANTS, 0.01)]),
            ),
            (
                "wolf".into(),
                row(30.0, 960.0, Medium::Land, &[("deer", 0.3)]),
            ),
            (
                "trout".into(),
                row(0.3, 120.0, Medium::Water, &[(PLANTS, 0.01)]),
            ),
        ])
    }

    #[test]
    fn mass_laws() {
        let (earth, of) = (Country::on_earth(15.0), WorldSeed(1));
        let f = fauna(of, &rows(), &earth);
        assert!(f["wolf"].predator && !f["deer"].predator);
        assert!(f["deer"].build.contains(&NaturalWeapon::Hoof));
        assert_eq!(f["trout"].build, vec![NaturalWeapon::Tail]);
        assert_eq!(fauna(of, &rows(), &earth), f);
        assert!(f["deer"].kg > 10.0, "{}", f["deer"].kg);
        let by_id = fauna_by_id(of, &rows(), &earth);
        let wolf = we_contracts::keys::SpeciesId::of_fauna(of, "wolf");
        assert_eq!(by_id.len(), f.len());
        assert_eq!(by_id[&wolf], f["wolf"]);
        assert!(by_id.keys().all(|s| s.0 > 1), "0 and 1 are never fauna ids");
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
        let bird = row(0.3, 120.0, Medium::Air, &[(PLANTS, 0.01)]);
        assert!(heavy.suits(&bird) && !thin.suits(&bird));
    }

    /// Numbers follow the food, hunters follow the prey, and where nothing grows nobody lives.
    #[test]
    fn a_country_keeps_as_many_as_it_feeds() {
        let table = AnimalTable {
            kinds: rows(),
            ..we_contracts::animals::table().clone()
        };
        let at = Country::on_earth(10.0);
        let f = fauna(WorldSeed(1), &table.kinds, &at);
        let live = |grows_g_m2: f64, km2: f64| {
            let food = Pasture {
                grows_g_m2,
                reach: 1.0,
                km2,
            };
            per_km2(&table, &f, &at, &food, false)
        };
        let (poor, rich) = (live(300.0, 1.0e6), live(600.0, 1.0e6));
        assert!((rich["deer"] / poor["deer"] - 2.0).abs() < 1e-9);
        assert!((rich["wolf"] / poor["wolf"] - 2.0).abs() < 1e-9);
        assert!(rich["wolf"] < 0.1 * rich["deer"]);
        assert!(!rich.contains_key("trout"));
        assert!(live(0.0, 1.0e6).is_empty());
        let small = live(300.0, 1.0e3);
        assert!(small.contains_key("deer") && !small.contains_key("wolf"));
    }

    #[test]
    fn individuals() {
        let f = fauna(WorldSeed(2), &rows(), &Country::on_earth(15.0));
        let w = &f["wolf"];
        let young = animal_individual(w, WorldSeed(2), 1, 0.1, 70.0).unwrap();
        let adult = animal_individual(w, WorldSeed(2), 1, 8.0, 70.0).unwrap();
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
