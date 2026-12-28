//! What things are made of, as data (data/makeup.json): the make-up and form of a thing by its spec, the make-up of a
//! dead body, the parts it is cut into, the media of cooking, and how people read the germs in a lump.
//!
//! All values of the file are estimates of common food tables \[unverified\]; sugars count as starch. "carcass" and
//! "body" have no row: their matter comes from [`crate::lump::Lump::of_body`]. Nothing here decides what becomes of matter:
//! that is the book of laws.
//!
//! Not in the prelude: import `we_contracts::makeup` by name.

use crate::lump::Rot;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

pub const MAKEUP_JSON: &str = include_str!("../data/makeup.json");

/// Shares of a row may miss 1 by this much; the largest kind takes the difference.
const SHARES_EPS: f64 = 1e-6;

/// What a thing of one spec is made of when it comes into being.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Makeup {
    /// Shares of the mass by substance; they add up to 1.
    pub of: BTreeMap<String, f64>,
    /// kg of germs per kg, taken off the water, or off the largest kind where there is none.
    #[serde(default)]
    pub germs: f64,
    /// Thickness over width of a piece, 0 < flat <= 1.
    pub flat: f64,
    /// Heat conductivity of the piece itself, W/m/K. A liquid stirs itself, which carries more heat than it conducts: 10
    /// for the liquids \[unverified\].
    pub inner_k: f64,
    /// Share of the drying of a wet bare surface that its surface lets through, 0..=1.
    pub bare: f64,
    /// Alcohol is no substance of the book yet; it is counted in the sugar.
    #[serde(default)]
    pub ethanol_g_per_kg: f64,
}

/// A part of a cut-up animal: the share it takes of every kind, and other shares for the kinds it names.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartShare {
    pub share: f64,
    #[serde(default)]
    pub kinds: BTreeMap<String, f64>,
}

/// What lies around a thing that is cooked.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Medium {
    /// "water" or "air".
    pub around: String,
    /// None: the water boils at the pressure of the place.
    #[serde(default)]
    pub kelvin: Option<f64>,
}

/// The make-up and form of a whole body.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bodies {
    /// Shares of the lean mass; what is missing to 1 is protein.
    pub lean: BTreeMap<String, f64>,
    pub gut_germs_kg_per_kg: f64,
    /// Share of fat of an animal of which nothing else is known.
    pub beast_fat: f64,
    /// Skin in m2 of a body of 1 kg; it grows with kg^(2/3).
    pub skin_m2_kg23: f64,
    /// Size in m of a body of 1 kg; it grows with kg^(1/3).
    pub size_m_kg13: f64,
    /// Thickness in m of a body of 1 kg; it grows with kg^(1/3).
    pub thick_m_kg13: f64,
    pub inner_k: f64,
    pub bare: f64,
}

/// The whole file.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MakeupFile {
    /// What an eater gets out of a kg of a substance.
    pub energy_kcal_kg: BTreeMap<String, f64>,
    /// How people call matter with at most so many kg of germs per kg; above the last it is rotten.
    pub levels: Vec<(String, f64)>,
    /// kg of germs swallowed at which the chance to fall ill is 1 - 1/e.
    pub dose_kg: f64,
    /// kg of germs per kg of air where there is life.
    pub air_germs: f64,
    /// Speed at which they settle.
    pub falls_in_m_s: f64,
    pub bodies: Bodies,
    pub media: BTreeMap<String, Medium>,
    pub parts: BTreeMap<String, PartShare>,
    /// The spec of what is left of an animal when all parts are off.
    pub flesh: String,
    pub specs: BTreeMap<String, Makeup>,
}

/// Err with the name of the number when the rule does not hold (NaN breaks every rule).
fn ask(holds: bool, what: &str) -> Result<(), String> {
    if holds {
        Ok(())
    } else {
        Err(format!("{what} is out of range"))
    }
}

fn is_share(x: f64) -> bool {
    (0.0..=1.0).contains(&x)
}

fn above_zero(x: f64) -> bool {
    x.is_finite() && x > 0.0
}

fn not_below_zero(x: f64) -> bool {
    x.is_finite() && x >= 0.0
}

impl MakeupFile {
    fn parse(json: &str) -> Result<MakeupFile, String> {
        let file: MakeupFile = serde_json::from_str(json).map_err(|e| e.to_string())?;
        file.check()?;
        Ok(file)
    }

    fn check(&self) -> Result<(), String> {
        for (kind, kcal) in &self.energy_kcal_kg {
            ask(not_below_zero(*kcal), &format!("energy_kcal_kg.{kind}"))?;
        }
        let names: Vec<&str> = self.levels.iter().map(|(name, _)| name.as_str()).collect();
        let want: Vec<&str> = Rot::ALL
            .iter()
            .filter(|r| **r != Rot::Rotten)
            .map(|r| r.key())
            .collect();
        ask(names == want, "levels: the names")?;
        ask(
            self.levels.iter().all(|(_, most)| above_zero(*most)),
            "levels",
        )?;
        ask(
            self.levels.windows(2).all(|w| w[0].1 < w[1].1),
            "levels: the order",
        )?;
        ask(above_zero(self.dose_kg), "dose_kg")?;
        ask(is_share(self.air_germs), "air_germs")?;
        ask(not_below_zero(self.falls_in_m_s), "falls_in_m_s")?;

        let b = &self.bodies;
        ask(b.lean.values().all(|x| is_share(*x)), "bodies.lean")?;
        ask(
            b.lean.values().sum::<f64>() <= 1.0 + SHARES_EPS,
            "bodies.lean: the sum",
        )?;
        ask(
            is_share(b.gut_germs_kg_per_kg),
            "bodies.gut_germs_kg_per_kg",
        )?;
        ask(is_share(b.beast_fat), "bodies.beast_fat")?;
        for (x, what) in [
            (b.skin_m2_kg23, "bodies.skin_m2_kg23"),
            (b.size_m_kg13, "bodies.size_m_kg13"),
            (b.thick_m_kg13, "bodies.thick_m_kg13"),
            (b.inner_k, "bodies.inner_k"),
        ] {
            ask(above_zero(x), what)?;
        }
        ask(is_share(b.bare), "bodies.bare")?;

        for (name, m) in &self.media {
            let known = match m.around.as_str() {
                "water" => m.kelvin.is_none_or(above_zero),
                "air" => m.kelvin.is_some_and(above_zero),
                _ => false,
            };
            ask(known, &format!("media.{name}"))?;
        }

        for (name, p) in &self.parts {
            ask(
                is_share(p.share) && p.kinds.values().all(|x| is_share(*x)),
                &format!("parts.{name}"),
            )?;
            ask(
                self.specs.contains_key(name),
                &format!("parts.{name}: its row in specs"),
            )?;
        }
        // All parts together take no more of a kind than there is, of the kinds that no part names too.
        let named: BTreeSet<&str> = self
            .parts
            .values()
            .flat_map(|p| p.kinds.keys().map(String::as_str))
            .collect();
        for kind in named.into_iter().chain([""]) {
            let sum: f64 = self
                .parts
                .values()
                .map(|p| p.kinds.get(kind).copied().unwrap_or(p.share))
                .sum();
            ask(
                sum <= 1.0,
                &format!("parts: the sum of the shares of \"{kind}\""),
            )?;
        }
        ask(
            self.specs.contains_key(&self.flesh),
            "flesh: its row in specs",
        )?;

        for (spec, m) in &self.specs {
            let row = |what: &str| format!("specs.{spec}.{what}");
            ask(m.of.values().all(|x| *x > 0.0 && is_share(*x)), &row("of"))?;
            ask(
                (m.of.values().sum::<f64>() - 1.0).abs() <= SHARES_EPS,
                &row("of: the sum"),
            )?;
            ask(
                !m.of.contains_key(crate::lump::GERMS),
                &row("of: germs stand on their own"),
            )?;
            ask(is_share(m.germs), &row("germs"))?;
            ask(m.flat > 0.0 && m.flat <= 1.0, &row("flat"))?;
            ask(above_zero(m.inner_k), &row("inner_k"))?;
            ask(is_share(m.bare), &row("bare"))?;
            ask(not_below_zero(m.ethanol_g_per_kg), &row("ethanol_g_per_kg"))?;
        }
        Ok(())
    }
}

static DATA: OnceLock<Result<MakeupFile, String>> = OnceLock::new();

/// The embedded table, checked once.
#[allow(clippy::panic)]
pub fn data() -> &'static MakeupFile {
    match DATA.get_or_init(|| MakeupFile::parse(MAKEUP_JSON)) {
        Ok(d) => d,
        Err(e) => panic!("the embedded make-up table is invalid: {e}"),
    }
}

/// The row of a spec.
pub fn of(spec: &str) -> Option<&'static Makeup> {
    data().specs.get(spec)
}

/// Energy of a kg of a new thing of this spec; 0 without a row.
pub fn kcal_per_kg(spec: &str) -> f64 {
    let energy = &data().energy_kcal_kg;
    of(spec).map_or(0.0, |m| {
        m.of.iter()
            .map(|(kind, share)| share * energy.get(kind).copied().unwrap_or(0.0))
            .sum()
    })
}

/// Share of water of a new thing of this spec; 0 without a row.
pub fn water_share(spec: &str) -> f64 {
    of(spec)
        .and_then(|m| m.of.get(crate::lump::WATER))
        .copied()
        .unwrap_or(0.0)
}

/// Grams of alcohol in kg of this spec; 0 without a row.
pub fn ethanol_g(spec: &str, kg: f64) -> f64 {
    of(spec).map_or(0.0, |m| m.ethanol_g_per_kg * kg.max(0.0))
}
