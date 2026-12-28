//! What things are made of, as data (data/makeup.json): the make-up and form of a thing by its spec, the make-up of a
//! dead body, the parts it is cut into, the media of cooking, how people read the germs in a lump, what a nose notices,
//! the numbers of fires, and the course of an illness by food.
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

/// The keys of the course of an illness by food.
const MILD: &str = "mild";
const SEVERE: &str = "severe";
const RAW: &str = "raw";
const SPOILED: &str = "spoiled";
const TOXIC: &str = "toxic";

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
    /// kg of one piece, as people sell and serve it.
    #[serde(default)]
    pub unit_kg: Option<f64>,
    /// Thickness in m of a stick of it when it lies in a stack.
    #[serde(default)]
    pub stick_m: Option<f64>,
    /// People count it as food.
    #[serde(default)]
    pub food: bool,
    /// It can be eaten as it is.
    #[serde(default)]
    pub ready: bool,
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

/// The numbers of fires that no law gives.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FireData {
    /// Share of a stack that is air between its pieces.
    pub gap: f64,
    /// Share of the skin of a stack that does not see its own pieces.
    pub view: f64,
    /// Time in which a flame spreads over e times as much skin, s.
    pub kindles_s: f64,
    /// Share of the skin that burns where somebody has just lit it.
    pub kindled: f64,
    /// The same for a pyre, which is lit on all sides.
    pub laid_alight: f64,
    /// Time in which the gases of a fire mix with its air, s.
    pub mixes_s: f64,
    /// Time in which the air in a fire is renewed, s.
    pub breath_s: f64,
    /// Temperature in a burning room.
    pub room_k: f64,
    /// Share of oxygen in the air of a burning room.
    pub room_o2: f64,
    /// How long a room burns, min.
    pub room_min: f64,
    /// How long an unwatched pyre is worked out, h.
    pub pyre_h: f64,
    /// kg of fuel that people lay under a kg of a dead body.
    pub fuel_kg_per_kg: f64,
    /// The spec of that fuel.
    pub stack_spec: String,
    /// The substances that carry the tag `burnable` in the book of laws.
    pub burnable: BTreeSet<String>,
}

/// The course of an illness by food.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoisonData {
    /// "mild", "severe": the highest roll of 1..=100 for each.
    pub severity_cut: BTreeMap<String, f64>,
    /// By so much the cut of "mild" is lower for rotten food.
    pub rotten_shift: f64,
    /// "raw", "spoiled", "toxic": the shortest and the longest time to the onset.
    pub onset_min: BTreeMap<String, (f64, f64)>,
    /// By severity.
    pub duration_min: BTreeMap<String, f64>,
    /// By severity, of an adult.
    pub fluid_loss_ml: BTreeMap<String, f64>,
    /// Risk of a meal of a poisonous thing.
    pub poisonous_permille: f64,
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
    /// kg of a gas in a m3 of air at which a nose notices it.
    pub smells: BTreeMap<String, f64>,
    pub fire: FireData,
    pub poison: PoisonData,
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
            ask(m.unit_kg.is_none_or(above_zero), &row("unit_kg"))?;
            ask(!m.food || m.unit_kg.is_some(), &row("unit_kg of a food"))?;
            ask(m.stick_m.is_none_or(above_zero), &row("stick_m"))?;
            ask(m.food || !m.ready, &row("ready"))?;
        }
        // A row is named by its number of 16 bits.
        ask(
            u16::try_from(self.specs.len()).is_ok(),
            "specs: the number of rows",
        )?;
        for (gas, least) in &self.smells {
            ask(above_zero(*least), &format!("smells.{gas}"))?;
        }
        self.fire.check(&self.specs)?;
        self.poison.check()
    }
}

impl FireData {
    fn check(&self, specs: &BTreeMap<String, Makeup>) -> Result<(), String> {
        for (x, what) in [
            (self.gap, "fire.gap"),
            (self.view, "fire.view"),
            (self.kindled, "fire.kindled"),
            (self.laid_alight, "fire.laid_alight"),
            (self.room_o2, "fire.room_o2"),
        ] {
            ask(is_share(x), what)?;
        }
        for (x, what) in [
            (self.kindles_s, "fire.kindles_s"),
            (self.mixes_s, "fire.mixes_s"),
            (self.breath_s, "fire.breath_s"),
            (self.room_k, "fire.room_k"),
            (self.room_min, "fire.room_min"),
            (self.pyre_h, "fire.pyre_h"),
            (self.fuel_kg_per_kg, "fire.fuel_kg_per_kg"),
        ] {
            ask(above_zero(x), what)?;
        }
        let stack = specs.get(&self.stack_spec);
        ask(
            stack.is_some_and(|m| m.stick_m.is_some()),
            "fire.stack_spec: its row in specs with stick_m",
        )?;
        ask(!self.burnable.is_empty(), "fire.burnable")
    }
}

impl PoisonData {
    fn check(&self) -> Result<(), String> {
        for severity in [MILD, SEVERE] {
            for (rows, what) in [
                (&self.severity_cut, "severity_cut"),
                (&self.duration_min, "duration_min"),
                (&self.fluid_loss_ml, "fluid_loss_ml"),
            ] {
                ask(
                    rows.get(severity).copied().is_some_and(not_below_zero),
                    &format!("poison.{what}.{severity}"),
                )?;
            }
        }
        for cause in [RAW, SPOILED, TOXIC] {
            let row = self.onset_min.get(cause);
            ask(
                row.is_some_and(|(lo, hi)| not_below_zero(*lo) && hi.is_finite() && lo <= hi),
                &format!("poison.onset_min.{cause}"),
            )?;
        }
        ask(not_below_zero(self.rotten_shift), "poison.rotten_shift")?;
        ask(
            (0.0..=1000.0).contains(&self.poisonous_permille),
            "poison.poisonous_permille",
        )?;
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

/// The place of a row in the sorted specs. Stable within a build; the hash of the data guards saves.
pub fn spec_no(spec: &str) -> Option<u16> {
    let no = data().specs.keys().position(|key| key == spec)?;
    u16::try_from(no).ok()
}

/// The spec of the row at this place.
pub fn spec_at(no: u16) -> Option<&'static str> {
    data().specs.keys().nth(usize::from(no)).map(String::as_str)
}

/// Whether the row of a spec says that it is food.
pub fn is_food(spec: &str) -> bool {
    of(spec).is_some_and(|m| m.food)
}

/// The numbers of fires.
pub fn fire() -> &'static FireData {
    &data().fire
}

/// kg of a gas in a m3 of air at which a nose notices it.
pub fn smells() -> &'static BTreeMap<String, f64> {
    &data().smells
}

/// The numbers of illness by food.
pub fn poison() -> &'static PoisonData {
    &data().poison
}

/// The course of one illness by food; the fluid is that of an adult.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Poisoning {
    pub severe: bool,
    pub onset_min: i64,
    pub duration_min: i64,
    pub fluid_ml: f64,
}

/// Whether a meal makes ill, and how. `rolls`: of 1..=1000 for the illness, of 1..=100 for the severity, of 1..=100 for
/// the onset. None when the first is over the risk.
pub fn poisoning(
    d: &PoisonData,
    toxic: bool,
    rot: Rot,
    risk_permille: u16,
    rolls: [u32; 3],
) -> Option<Poisoning> {
    let [ill, how, when] = rolls;
    if ill > u32::from(risk_permille) {
        return None;
    }
    let cause = if toxic {
        TOXIC
    } else if rot >= Rot::Spoiled {
        SPOILED
    } else {
        RAW
    };
    let shift = if rot == Rot::Rotten {
        d.rotten_shift
    } else {
        0.0
    };
    let severe = f64::from(how) > d.severity_cut.get(MILD)? - shift;
    let severity = if severe { SEVERE } else { MILD };
    let (lo, hi) = *d.onset_min.get(cause)?;
    Some(Poisoning {
        severe,
        onset_min: (lo + (hi - lo) * f64::from(when.max(1) - 1) / 99.0) as i64,
        duration_min: *d.duration_min.get(severity)? as i64,
        fluid_ml: *d.fluid_loss_ml.get(severity)?,
    })
}

/// Risk to fall ill by so many kg of living germs swallowed, per mille.
pub fn risk_permille(germs_kg: f64) -> u16 {
    let well = we_core::math::exp(-germs_kg.max(0.0) / data().dose_kg);
    ((1.0 - well) * 1000.0).round().clamp(0.0, 1000.0) as u16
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
