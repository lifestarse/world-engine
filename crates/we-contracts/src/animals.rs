//! The animals of the open country as data: one table for everybody who asks how many there are, how long they
//! live, how fast they go and what they eat. There is no mass here: it follows from these rows, the seed, the
//! gravity and the temperature by the law in `we_body::animals::fauna`.
//!
//! The densities are of the size Damuth 1981 (Nature 290:699) tells for mammals; speeds and stomachs are estimates
//! \[unverified\].

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;

pub const ANIMALS_JSON: &str = include_str!("../data/animals.json");

/// The word of a diet for thinking beings, which have no row here.
pub const SAPIENT: &str = "sapient";

/// One species.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimalRow {
    /// Individuals per km2 of their own medium in a country of richness 1.
    pub density_km2: f64,
    pub lifespan_y: f64,
    pub speed_m_min: f64,
    /// "land", "air" or "water".
    pub medium: String,
    /// Names of other rows, or `SAPIENT`. Empty = it eats no animals.
    #[serde(default)]
    pub eats: Vec<String>,
    /// What the stomach holds, kg per kg of the animal \[unverified\].
    pub stomach: f64,
}

fn read(text: &str) -> Result<BTreeMap<String, AnimalRow>, String> {
    let rows: BTreeMap<String, AnimalRow> =
        serde_json::from_str(text).map_err(|e| e.to_string())?;
    for (name, r) in &rows {
        let positive = [
            ("density_km2", r.density_km2),
            ("lifespan_y", r.lifespan_y),
            ("speed_m_min", r.speed_m_min),
            ("stomach", r.stomach),
        ];
        if let Some((field, _)) = positive.iter().find(|(_, v)| !(v.is_finite() && *v > 0.0)) {
            return Err(format!("{name}.{field}: finite and above 0"));
        }
        if r.stomach > 1.0 {
            return Err(format!("{name}.stomach: at most 1"));
        }
        if !["land", "air", "water"].contains(&r.medium.as_str()) {
            return Err(format!("{name}.medium: unknown \"{}\"", r.medium));
        }
        if let Some(e) = r
            .eats
            .iter()
            .find(|e| *e != SAPIENT && !rows.contains_key(*e))
        {
            return Err(format!("{name}.eats: no row \"{e}\""));
        }
    }
    Ok(rows)
}

static ANIMALS: OnceLock<Result<BTreeMap<String, AnimalRow>, String>> = OnceLock::new();

/// The embedded table by name, checked once.
#[allow(clippy::panic)]
pub fn animals() -> &'static BTreeMap<String, AnimalRow> {
    match ANIMALS.get_or_init(|| read(ANIMALS_JSON)) {
        Ok(rows) => rows,
        Err(e) => panic!("the embedded table of animals is invalid: {e}"),
    }
}
