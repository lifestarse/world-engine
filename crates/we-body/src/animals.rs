//! Animals (s06 3.28 anatomy, natural weapons, individuals) and \[NEW\] 8.9 animal physiology
//! (allometric scaling instead of human tables).

use crate::util::{normal, unit};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_checks::body_ref::Body;
use we_checks::combat::{ArmorLayer, Catalog, Weapon};
use we_checks::CheckError;
use we_core::id::WorldSeed;
use we_core::math;
use we_core::scale::BodyPart;

/// Damuth 1981 (Nature 290:699): D = 10^4.23 M_g^-0.75.
pub const DAMUTH_LOG_A: f64 = 4.23;
/// Carbone & Gittleman 2002 (Science 295:2273): 90.1 M^-1.05 predators per 10 000 kg prey.
pub const CARBONE_A: f64 = 90.1;
pub const CARBONE_B: f64 = 1.05;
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

/// Medium of a species.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Medium {
    Land,
    Air,
    Water,
}

/// An ecology row (from the life subsystem).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EcologyRow {
    pub name: String,
    /// Individuals per km2.
    pub density_km2: f64,
    pub lifespan_y: f64,
    pub speed_m_s: f64,
    pub medium: Medium,
    /// Names of eaten species; plant names (not species rows) make a herbivore.
    pub diet: Vec<String>,
}

/// The rows of the one table of animals (`we_contracts::animals`), by name.
pub fn ecology() -> Vec<EcologyRow> {
    we_contracts::animals::animals()
        .iter()
        .map(|(name, r)| EcologyRow {
            name: name.clone(),
            density_km2: r.density_km2,
            lifespan_y: r.lifespan_y,
            speed_m_s: r.speed_m_min / 60.0,
            medium: match r.medium.as_str() {
                "water" => Medium::Water,
                "air" => Medium::Air,
                _ => Medium::Land,
            },
            diet: r.eats.clone(),
        })
        .collect()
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

/// Herbivore mass from density (Damuth): M_kg = (10^4.23/D)^(4/3)/1000.
pub fn damuth_kg(d: f64) -> f64 {
    math::powf(math::powf(10.0, DAMUTH_LOG_A) / d.max(1e-12), 4.0 / 3.0) / 1000.0
}

/// Predator mass from prey biomass (Carbone): M = (90.1 B/10000/D)^(1/1.05).
pub fn carbone_kg(prey_biomass_kg_km2: f64, d: f64) -> f64 {
    math::powf(
        CARBONE_A * prey_biomass_kg_km2 / 10_000.0 / d.max(1e-12),
        1.0 / CARBONE_B,
    )
}

/// Climate factor of size (Bergmann on land, temperature-size rule in water), clamped 0.7..1.3.
pub fn climate_factor(medium: Medium, t_mean_c: f64) -> f64 {
    let f = match medium {
        Medium::Water => math::exp(-0.03 * (t_mean_c - 15.0)),
        _ => 1.0 - 0.005 * (t_mean_c - 15.0),
    };
    f.clamp(0.7, 1.3)
}

/// fauna by life-model species id (s06 API form): the species of `fauna` keyed by
/// `SpeciesId::of_fauna(seed, name)` (the same id the scene layer gives a beast of that name).
pub fn fauna_by_id(
    seed: WorldSeed,
    rows: &[EcologyRow],
    gravity_g: f64,
    t_mean_c: f64,
) -> BTreeMap<we_contracts::keys::SpeciesId, AnimalSpecies> {
    fauna(seed, rows, gravity_g, t_mean_c)
        .into_iter()
        .map(|(n, s)| (we_contracts::keys::SpeciesId::of_fauna(seed, &n), s))
        .collect()
}

/// fauna(seed, rows, g, t_mean): species by name (BTreeMap: sorted output). Predators without known prey are omitted.
pub fn fauna(
    seed: WorldSeed,
    rows: &[EcologyRow],
    gravity_g: f64,
    t_mean_c: f64,
) -> BTreeMap<String, AnimalSpecies> {
    let by_name: BTreeMap<&str, &EcologyRow> = rows.iter().map(|r| (r.name.as_str(), r)).collect();
    let is_pred = |r: &EcologyRow| r.diet.iter().any(|d| by_name.contains_key(d.as_str()));
    let scatter = |name: &str| {
        math::powf(
            10.0,
            MASS_SCATTER * normal(seed, fauna_key(name).as_str(), "mass"),
        )
    };
    let env = |m: Medium| climate_factor(m, t_mean_c) / gravity_g.max(0.6);
    // herbivores first
    let mut herb_kg: BTreeMap<&str, f64> = BTreeMap::new();
    for r in rows.iter().filter(|r| !is_pred(r)) {
        herb_kg.insert(r.name.as_str(), damuth_kg(r.density_km2));
    }
    let mut out = BTreeMap::new();
    for r in rows {
        let pred = is_pred(r);
        let base = if pred {
            let b: f64 = r
                .diet
                .iter()
                .filter_map(|d| {
                    by_name
                        .get(d.as_str())
                        .and_then(|pr| herb_kg.get(d.as_str()).map(|m| pr.density_km2 * m))
                })
                .sum();
            if b <= 0.0 {
                continue;
            }
            carbone_kg(b, r.density_km2)
        } else {
            herb_kg[r.name.as_str()]
        };
        let kg = base * scatter(&r.name) * env(r.medium);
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
                    if unit(seed, fauna_key(&r.name).as_str(), "horns") < 0.5 {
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
        let dimorphism = lo + (hi - lo) * unit(seed, fauna_key(&r.name).as_str(), "dimorph");
        out.insert(
            r.name.clone(),
            AnimalSpecies {
                name: r.name.clone(),
                kg,
                medium: r.medium,
                predator: pred,
                build,
                hide,
                dimorphism,
                lifespan_y: r.lifespan_y,
                speed_m_s: r.speed_m_s,
            },
        );
    }
    out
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

    fn rows() -> Vec<EcologyRow> {
        vec![
            EcologyRow {
                name: "deer".into(),
                density_km2: 5.0,
                lifespan_y: 15.0,
                speed_m_s: 15.0,
                medium: Medium::Land,
                diet: vec!["grass".into()],
            },
            EcologyRow {
                name: "wolf".into(),
                density_km2: 0.02,
                lifespan_y: 10.0,
                speed_m_s: 16.0,
                medium: Medium::Land,
                diet: vec!["deer".into()],
            },
            EcologyRow {
                name: "ghost_cat".into(),
                density_km2: 0.01,
                lifespan_y: 10.0,
                speed_m_s: 16.0,
                medium: Medium::Land,
                diet: vec!["unicorn".into(), "wolf_".into()],
            },
            EcologyRow {
                name: "trout".into(),
                density_km2: 200.0,
                lifespan_y: 7.0,
                speed_m_s: 2.0,
                medium: Medium::Water,
                diet: vec!["algae".into()],
            },
        ]
    }

    #[test]
    fn mass_laws() {
        let m = damuth_kg(5.0);
        assert!((math::powf(10.0, 4.23) * math::powf(m * 1000.0, -0.75) - 5.0).abs() < 1e-6);
        let f = fauna(WorldSeed(1), &rows(), 1.0, 15.0);
        assert!(f.contains_key("wolf") && f["wolf"].predator);
        assert!(!f.contains_key("ghost_cat") || !f["ghost_cat"].predator);
        assert!(f["deer"].build.contains(&NaturalWeapon::Hoof));
        assert_eq!(f["trout"].build, vec![NaturalWeapon::Tail]);
        assert_eq!(fauna(WorldSeed(1), &rows(), 1.0, 15.0), f);
        assert!(f["deer"].kg > 10.0, "{}", f["deer"].kg);
        let by_id = fauna_by_id(WorldSeed(1), &rows(), 1.0, 15.0);
        let wolf = we_contracts::keys::SpeciesId::of_fauna(WorldSeed(1), "wolf");
        assert_eq!(by_id.len(), f.len());
        assert_eq!(by_id[&wolf], f["wolf"]);
        assert!(by_id.keys().all(|s| s.0 > 1), "0 and 1 are never fauna ids");
    }

    #[test]
    fn individuals() {
        let f = fauna(WorldSeed(2), &rows(), 1.0, 15.0);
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
