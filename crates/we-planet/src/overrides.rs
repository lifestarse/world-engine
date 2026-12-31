//! Generation parameters (s03 2.3, 3.2).
//!
//! Every field is optional. The draw-order discipline of s03 3.1 holds: the generator draws every
//! sampled quantity in its fixed order and only then replaces it by the override, so fixing one
//! parameter leaves every other sampled parameter unchanged.

use crate::consts::{cells_for, DEFAULT_SUBDIV, MAX_SUBDIV, MIN_SUBDIV};
use crate::error::PlanetError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One explicit moon: mass ratio to the planet in (0, 0.1], distance in planet radii in (1, 1e4].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoonSpec {
    pub mass_ratio: f64,
    pub dist_r: f64,
}

/// Generation overrides. Unknown keys are an error; ranges are inclusive and validated before
/// any work. The stored copy (without the defaulted subdiv) is part of the fingerprint.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanetOverrides {
    /// 2..=7, default 5; cells n = 10*4^subdiv + 2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subdiv: Option<u8>,
    /// [NEW] Which draw of star, body, inside and air this is; none or 0 = the first. A search that turns a planet down
    /// asks for the next draw; the relief stays that of the planet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redraw: Option<u32>,
    /// Msun, 0.08..=8.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub star_mass: Option<f64>,
    /// [NEW] Mass of a second star that the planet circles together with the first, Msun, 0.0..=8.0: it pulls, while
    /// the lifetime stays that of the first. Its light is a part of `star_luminosity`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub companion_mass: Option<f64>,
    /// Gyr, 0.01..=14.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_gyr: Option<f64>,
    /// [Fe/H] dex, -2.0..=1.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feh: Option<f64>,
    /// [NEW] The matter of the star by element; without it the Sun's, scaled by `feh`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub star_matter: Option<crate::matter::StarMatter>,
    /// AU, 0.01..=100.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_au: Option<f64>,
    /// 0.0..=0.95.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eccentricity: Option<f64>,
    /// Earth masses, 0.01..=20.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mass: Option<f64>,
    /// Core mass fraction, 0.01..=0.9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmf: Option<f64>,
    /// Mass fraction of water, 0.0..=0.5.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water_fraction: Option<f64>,
    /// Sidereal rotation, h, 1.0..=1e5. Setting it disables tidal locking (unless `tidally_locked`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation_h: Option<f64>,
    /// Degrees, 0.0..=180.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obliquity: Option<f64>,
    /// Solar longitude of perihelion, degrees, 0.0..=360.0 (0 = northern spring equinox).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perihelion_deg: Option<f64>,
    /// Explicit moon list; moons that cannot exist or unstable pairs are an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moons: Option<Vec<MoonSpec>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tectonics: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photosynthesis: Option<bool>,
    /// 0.0..=10.0 (applies only when photosynthesis ends up true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub o2_bar: Option<f64>,
    /// 0.0..=1000.0, multiplier of the Earth N2 inventory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n2_factor: Option<f64>,
    /// 0.0..=1000.0, multiplier of the 60 bar-equivalent CO2 inventory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub co2_factor: Option<f64>,
    /// 0.0..=1.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continental_fraction: Option<f64>,
    /// 1..=min(64, n_cells).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n_plates: Option<u32>,
    /// 0.0..=100.0, radiogenic abundance relative to Earth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rad_factor: Option<f64>,
    /// [NEW] Gyr, 0.0..=14.0: age from which another planet of the star has life and its rocks can bring it here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub neighbour_life_gyr: Option<f64>,
    /// Amendment of ARCHITECTURE.md 12.4: luminosity from `we_astro::stars`, Lsun. [unverified range 1e-6..=1e7]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub star_luminosity: Option<f64>,
    /// Amendment 12.4: stellar radius, Rsun. [unverified range 1e-3..=2000]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub star_radius: Option<f64>,
    /// Amendment 12.4: effective temperature, K. [unverified range 500..=1e5]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub star_teff: Option<f64>,
    /// [NEW] Lock state judged by `we-sky` (ARCHITECTURE.md 12.5). `Some(true)` forces synchronous
    /// rotation, `Some(false)` forbids locking; None lets the model decide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tidally_locked: Option<bool>,
}

/// Inclusive ranges of the numeric overrides.
pub const RANGES: &[(&str, f64, f64)] = &[
    ("star_mass", 0.08, 8.0),
    ("companion_mass", 0.0, 8.0),
    ("age_gyr", 0.01, 14.0),
    ("feh", -2.0, 1.0),
    ("a_au", 0.01, 100.0),
    ("eccentricity", 0.0, 0.95),
    ("mass", 0.01, 20.0),
    ("cmf", 0.01, 0.9),
    ("water_fraction", 0.0, 0.5),
    ("rotation_h", 1.0, 1e5),
    ("obliquity", 0.0, 180.0),
    ("perihelion_deg", 0.0, 360.0),
    ("o2_bar", 0.0, 10.0),
    ("n2_factor", 0.0, 1000.0),
    ("co2_factor", 0.0, 1000.0),
    ("continental_fraction", 0.0, 1.0),
    ("rad_factor", 0.0, 100.0),
    ("neighbour_life_gyr", 0.0, 14.0),
    ("star_luminosity", 1e-6, 1e7),
    ("star_radius", 1e-3, 2000.0),
    ("star_teff", 500.0, 1e5),
];

/// Every key the model knows.
pub const KEYS: &[&str] = &[
    "subdiv",
    "redraw",
    "star_mass",
    "companion_mass",
    "age_gyr",
    "feh",
    "star_matter",
    "a_au",
    "eccentricity",
    "mass",
    "cmf",
    "water_fraction",
    "rotation_h",
    "obliquity",
    "perihelion_deg",
    "moons",
    "tectonics",
    "photosynthesis",
    "o2_bar",
    "n2_factor",
    "co2_factor",
    "continental_fraction",
    "n_plates",
    "rad_factor",
    "neighbour_life_gyr",
    "star_luminosity",
    "star_radius",
    "star_teff",
    "tidally_locked",
];

fn range_of(key: &'static str) -> (f64, f64) {
    RANGES
        .iter()
        .find(|r| r.0 == key)
        .map_or((f64::NEG_INFINITY, f64::INFINITY), |r| (r.1, r.2))
}

fn check(key: &'static str, v: Option<f64>) -> Result<(), PlanetError> {
    if let Some(x) = v {
        let (lo, hi) = range_of(key);
        if !x.is_finite() || x < lo || x > hi {
            return Err(PlanetError::OutOfRange {
                key,
                lo,
                hi,
                got: x,
            });
        }
    }
    Ok(())
}

impl PlanetOverrides {
    /// The Earth preset (Python EARTH): star_mass 1.0, age_gyr 4.57, feh 0.0, a_au 1.0,
    /// eccentricity 0.0167, mass 1.0, cmf 0.325, water_fraction 2.3e-4, rotation_h 23.934,
    /// obliquity 23.44, perihelion_deg 283, moons [{0.0123, 60.3}], tectonics, photosynthesis, o2_bar 0.2095,
    /// n2_factor 1.0, co2_factor 1.0, continental_fraction 0.40, n_plates 12, rad_factor 1.0.
    pub fn earth() -> PlanetOverrides {
        PlanetOverrides {
            star_mass: Some(1.0),
            age_gyr: Some(4.57),
            feh: Some(0.0),
            a_au: Some(1.0),
            eccentricity: Some(0.0167),
            mass: Some(1.0),
            cmf: Some(0.325),
            water_fraction: Some(2.3e-4),
            rotation_h: Some(23.934),
            obliquity: Some(23.44),
            perihelion_deg: Some(283.0),
            moons: Some(vec![MoonSpec {
                mass_ratio: 0.0123,
                dist_r: 60.3,
            }]),
            tectonics: Some(true),
            photosynthesis: Some(true),
            o2_bar: Some(0.2095),
            n2_factor: Some(1.0),
            co2_factor: Some(1.0),
            continental_fraction: Some(0.40),
            n_plates: Some(12),
            rad_factor: Some(1.0),
            ..PlanetOverrides::default()
        }
    }

    /// The Earth preset at another subdivision.
    pub fn earth_at(subdiv: u8) -> PlanetOverrides {
        PlanetOverrides {
            subdiv: Some(subdiv),
            ..PlanetOverrides::earth()
        }
    }

    /// The subdivision level in effect (default 5).
    pub fn subdiv_or_default(&self) -> u8 {
        self.subdiv.unwrap_or(DEFAULT_SUBDIV)
    }

    /// Validate every field (s03 2.3). Returns the subdivision level in effect.
    pub fn validate(&self) -> Result<u8, PlanetError> {
        let subdiv = self.subdiv_or_default();
        if !(MIN_SUBDIV..=MAX_SUBDIV).contains(&subdiv) {
            return Err(PlanetError::OutOfRange {
                key: "subdiv",
                lo: f64::from(MIN_SUBDIV),
                hi: f64::from(MAX_SUBDIV),
                got: f64::from(subdiv),
            });
        }
        check("star_mass", self.star_mass)?;
        check("companion_mass", self.companion_mass)?;
        check("age_gyr", self.age_gyr)?;
        check("feh", self.feh)?;
        if self.star_matter.is_some_and(|m| !m.is_sane()) {
            return Err(PlanetError::BadType {
                key: "star_matter".into(),
            });
        }
        check("a_au", self.a_au)?;
        check("eccentricity", self.eccentricity)?;
        check("mass", self.mass)?;
        check("cmf", self.cmf)?;
        check("water_fraction", self.water_fraction)?;
        check("rotation_h", self.rotation_h)?;
        check("obliquity", self.obliquity)?;
        check("perihelion_deg", self.perihelion_deg)?;
        check("o2_bar", self.o2_bar)?;
        check("n2_factor", self.n2_factor)?;
        check("co2_factor", self.co2_factor)?;
        check("continental_fraction", self.continental_fraction)?;
        check("rad_factor", self.rad_factor)?;
        check("neighbour_life_gyr", self.neighbour_life_gyr)?;
        check("star_luminosity", self.star_luminosity)?;
        check("star_radius", self.star_radius)?;
        check("star_teff", self.star_teff)?;
        if let Some(k) = self.n_plates {
            let hi = cells_for(subdiv).min(64) as u32;
            if k < 1 || k > hi {
                return Err(PlanetError::OutOfRange {
                    key: "n_plates",
                    lo: 1.0,
                    hi: f64::from(hi),
                    got: f64::from(k),
                });
            }
        }
        if let Some(moons) = &self.moons {
            for (index, m) in moons.iter().enumerate() {
                if !m.mass_ratio.is_finite() || !m.dist_r.is_finite() {
                    return Err(PlanetError::BadMoon {
                        index,
                        reason: "moon parameters must be finite",
                    });
                }
                if !(m.mass_ratio > 0.0 && m.mass_ratio <= 0.1) {
                    return Err(PlanetError::BadMoon {
                        index,
                        reason: "mass_ratio must be in (0, 0.1]",
                    });
                }
                if !(m.dist_r > 1.0 && m.dist_r <= 1e4) {
                    return Err(PlanetError::BadMoon {
                        index,
                        reason: "dist_r must be in (1, 10000]",
                    });
                }
            }
        }
        Ok(subdiv)
    }

    /// Parse loosely typed JSON overrides with the Python error rules: unknown keys are listed,
    /// booleans are not numbers, `n_plates` and `subdiv` must be integers, `tectonics` and
    /// `photosynthesis` strictly boolean, each moon has exactly the two fields. Ranges are checked too.
    pub fn from_json(v: &Value) -> Result<PlanetOverrides, PlanetError> {
        let obj = v
            .as_object()
            .ok_or_else(|| PlanetError::BadType { key: String::new() })?;
        let mut unknown: Vec<String> = obj
            .keys()
            .filter(|k| !KEYS.contains(&k.as_str()))
            .cloned()
            .collect();
        if !unknown.is_empty() {
            unknown.sort();
            return Err(PlanetError::UnknownKey(unknown));
        }
        let mut ov = PlanetOverrides::default();
        let num = |key: &str| -> Result<Option<f64>, PlanetError> {
            match obj.get(key) {
                None => Ok(None),
                Some(Value::Number(n)) => {
                    n.as_f64().map(Some).ok_or_else(|| PlanetError::BadType {
                        key: key.to_string(),
                    })
                }
                Some(_) => Err(PlanetError::BadType {
                    key: key.to_string(),
                }),
            }
        };
        let int = |key: &str| -> Result<Option<u64>, PlanetError> {
            match obj.get(key) {
                None => Ok(None),
                Some(Value::Number(n)) => {
                    n.as_u64().map(Some).ok_or_else(|| PlanetError::BadType {
                        key: key.to_string(),
                    })
                }
                Some(_) => Err(PlanetError::BadType {
                    key: key.to_string(),
                }),
            }
        };
        let boolean = |key: &str| -> Result<Option<bool>, PlanetError> {
            match obj.get(key) {
                None => Ok(None),
                Some(Value::Bool(b)) => Ok(Some(*b)),
                Some(_) => Err(PlanetError::BadType {
                    key: key.to_string(),
                }),
            }
        };
        if let Some(s) = int("subdiv")? {
            ov.subdiv = Some(u8::try_from(s).unwrap_or(u8::MAX));
        }
        if let Some(n) = int("redraw")? {
            ov.redraw = Some(u32::try_from(n).unwrap_or(u32::MAX));
        }
        ov.star_mass = num("star_mass")?;
        ov.companion_mass = num("companion_mass")?;
        ov.age_gyr = num("age_gyr")?;
        ov.feh = num("feh")?;
        if let Some(m) = obj.get("star_matter") {
            ov.star_matter =
                Some(
                    serde_json::from_value(m.clone()).map_err(|_| PlanetError::BadType {
                        key: "star_matter".into(),
                    })?,
                );
        }
        ov.a_au = num("a_au")?;
        ov.eccentricity = num("eccentricity")?;
        ov.mass = num("mass")?;
        ov.cmf = num("cmf")?;
        ov.water_fraction = num("water_fraction")?;
        ov.rotation_h = num("rotation_h")?;
        ov.obliquity = num("obliquity")?;
        ov.perihelion_deg = num("perihelion_deg")?;
        ov.o2_bar = num("o2_bar")?;
        ov.n2_factor = num("n2_factor")?;
        ov.co2_factor = num("co2_factor")?;
        ov.continental_fraction = num("continental_fraction")?;
        ov.rad_factor = num("rad_factor")?;
        ov.neighbour_life_gyr = num("neighbour_life_gyr")?;
        ov.star_luminosity = num("star_luminosity")?;
        ov.star_radius = num("star_radius")?;
        ov.star_teff = num("star_teff")?;
        ov.tectonics = boolean("tectonics")?;
        ov.photosynthesis = boolean("photosynthesis")?;
        ov.tidally_locked = boolean("tidally_locked")?;
        if let Some(k) = int("n_plates")? {
            ov.n_plates = Some(u32::try_from(k).unwrap_or(u32::MAX));
        }
        if let Some(m) = obj.get("moons") {
            let list = m.as_array().ok_or_else(|| PlanetError::BadType {
                key: "moons".into(),
            })?;
            let mut out = Vec::with_capacity(list.len());
            for (index, item) in list.iter().enumerate() {
                let o = item.as_object().ok_or(PlanetError::BadMoon {
                    index,
                    reason: "a moon is an object",
                })?;
                if o.len() != 2 || !o.contains_key("mass_ratio") || !o.contains_key("dist_r") {
                    return Err(PlanetError::BadMoon {
                        index,
                        reason: "a moon needs exactly mass_ratio and dist_r",
                    });
                }
                let f = |k: &str| match o.get(k) {
                    Some(Value::Number(n)) => n.as_f64().ok_or(PlanetError::BadMoon {
                        index,
                        reason: "not a number",
                    }),
                    _ => Err(PlanetError::BadMoon {
                        index,
                        reason: "moon parameters must be finite numbers",
                    }),
                };
                out.push(MoonSpec {
                    mass_ratio: f("mass_ratio")?,
                    dist_r: f("dist_r")?,
                });
            }
            ov.moons = Some(out);
        }
        ov.validate()?;
        Ok(ov)
    }
}
