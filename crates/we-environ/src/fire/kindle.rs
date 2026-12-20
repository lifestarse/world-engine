//! Kindling a fire (s09 2.8): tinder takes a spark or ember with the Schroeder probability at the tinder moisture;
//! a held flame catches below the moisture of extinction. Rolls are d10000 keyed by (actor key, attempt).

use super::fuel::{fine_moisture_pct, ignition_probability, Fuel, IgnitionTool};
use super::sources::FireSource;
use super::DOMAIN_KINDLE;
use crate::error::{EnvResult, EnvironError};
use serde::{Deserialize, Serialize};
use we_core::math;
use we_core::rng::{KeyPart, Stream};

/// Result of one attempt.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KindleRoll {
    pub p: f64,
    pub roll: u32,
    pub lit: bool,
}

/// Tinder is treated as fuel model 1 (fine dead grass, Mx 12 %).
pub const TINDER: Fuel = Fuel::Grass;

/// One kindling attempt at air temperature and tinder moisture.
pub fn kindle_roll(air_c: f64, tinder_moisture_pct: f64, tool: IgnitionTool, rng: Stream, key: impl KeyPart) -> KindleRoll {
    let p = ignition_probability(air_c, tinder_moisture_pct, tool, TINDER);
    let roll = rng.domain(DOMAIN_KINDLE).die(key, 10_000);
    KindleRoll { p, roll, lit: p > 0.0 && f64::from(roll) <= math::round_half_even(p * 10_000.0) }
}

/// Kindle a source from the weather at the point: tinder moisture from EMC (35 % in rain or snow outdoors).
/// On success the source is lit; a campfire also needs burnable fuel.
#[allow(clippy::too_many_arguments)]
pub fn kindle_source(
    src: &mut FireSource,
    air_c: f64,
    rh_01: Option<f64>,
    precipitating: bool,
    indoors: bool,
    tool: IgnitionTool,
    rng: Stream,
    key: impl KeyPart,
) -> EnvResult<KindleRoll> {
    let m = fine_moisture_pct(air_c, rh_01, precipitating, indoors).ok_or(EnvironError::Invalid { field: "rh", why: "tinder moisture needs humidity" })?;
    let mut r = kindle_roll(air_c, m, tool, rng, key);
    r.lit = r.lit && src.can_burn() && src.fuel_kg > 0.0;
    if r.lit {
        src.lit = true;
    }
    Ok(r)
}

/// A way to kindle (s09 3.17 fire_kindle).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KindleMethod {
    /// From a flame nearby (candle, lamp, torch, a fire): no skill needed.
    Flame,
    /// Flint and steel: a spark.
    Flint,
    /// Bow drill or a carried ember: an ember.
    Friction,
}

impl KindleMethod {
    pub fn tool(self) -> IgnitionTool {
        match self {
            KindleMethod::Flame => IgnitionTool::Flame,
            KindleMethod::Flint => IgnitionTool::Spark,
            KindleMethod::Friction => IgnitionTool::Ember,
        }
    }
    /// Non-flame methods need a craft skill check.
    pub fn needs_skill(self) -> bool {
        self != KindleMethod::Flame
    }
}

/// Methods available, easiest first: Flame if a flame is near, Flint if flint and steel is held, Friction always
/// (any era that has fire knows it); none if fire is impossible here.
pub fn methods(flame_near: bool, holds_flint_steel: bool, fire_ok: bool) -> Vec<KindleMethod> {
    if !fire_ok {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(3);
    if flame_near {
        out.push(KindleMethod::Flame);
    }
    if holds_flint_steel {
        out.push(KindleMethod::Flint);
    }
    out.push(KindleMethod::Friction);
    out
}

/// Result of a kindling attempt by a person.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KindleOutcome {
    pub method: KindleMethod,
    pub lit: bool,
    pub p: f64,
    /// d100 craft roll (None for Flame).
    pub skill_roll: Option<u32>,
    pub skill_ok: bool,
    pub tinder: KindleRoll,
}

/// One attempt by a person: non-flame methods first need a d100 craft check (roll <= skill, skill 0..100),
/// then the tinder takes with the Schroeder probability of the method's tool. Rolls: domain environ.fire.kindle,
/// keys (key, "skill") and (key, "tinder").
pub fn kindle(method: KindleMethod, tinder_moisture_pct: f64, air_c: f64, craft_skill: u32, rng: Stream, key: impl KeyPart + Copy) -> EnvResult<KindleOutcome> {
    if !tinder_moisture_pct.is_finite() || !air_c.is_finite() {
        return Err(EnvironError::Invalid { field: "kindle", why: "tinder moisture and air temperature must be finite" });
    }
    let skill_roll = method.needs_skill().then(|| rng.domain(DOMAIN_KINDLE).die((key, "skill"), 100));
    let skill_ok = skill_roll.is_none_or(|r| r <= craft_skill);
    let tinder = kindle_roll(air_c, tinder_moisture_pct, method.tool(), rng, (key, "tinder"));
    Ok(KindleOutcome { method, lit: skill_ok && tinder.lit, p: tinder.p, skill_roll, skill_ok, tinder })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn methods_and_skill() {
        assert_eq!(methods(true, true, true), vec![KindleMethod::Flame, KindleMethod::Flint, KindleMethod::Friction]);
        assert_eq!(methods(false, false, true), vec![KindleMethod::Friction]);
        assert!(methods(true, true, false).is_empty());
        let rng = Stream::root(WorldSeed(9));
        let f = kindle(KindleMethod::Flame, 6.0, 20.0, 0, rng, 1u32).unwrap();
        assert!(f.lit && f.skill_roll.is_none(), "a flame needs no skill");
        // skill 0 never passes a d100 (rolls are 1..=100), skill 100 always does
        for i in 0..50u32 {
            let a = kindle(KindleMethod::Flint, 4.0, 30.0, 0, rng, i).unwrap();
            assert!(!a.skill_ok && !a.lit);
            let b = kindle(KindleMethod::Flint, 4.0, 30.0, 100, rng, i).unwrap();
            assert!(b.skill_ok && b.lit == b.tinder.lit);
        }
        assert_eq!(kindle(KindleMethod::Friction, 5.0, 25.0, 60, rng, 7u32).unwrap(), kindle(KindleMethod::Friction, 5.0, 25.0, 60, rng, 7u32).unwrap());
        assert!(kindle(KindleMethod::Flint, f64::NAN, 20.0, 50, rng, 0u32).is_err());
    }
    use crate::fire::sources::SourceKind;
    use we_core::id::WorldSeed;

    #[test]
    fn kindling() {
        let rng = Stream::root(WorldSeed(3));
        let a = kindle_roll(20.0, 6.0, IgnitionTool::Spark, rng, (1u32, 0u32));
        let b = kindle_roll(20.0, 6.0, IgnitionTool::Spark, rng, (1u32, 0u32));
        assert_eq!(a, b, "same key, same roll");
        assert!(!kindle_roll(20.0, 40.0, IgnitionTool::Flame, rng, 0u32).lit);
        assert!(kindle_roll(20.0, 6.0, IgnitionTool::Flame, rng, 0u32).lit);
        let mut s = FireSource::new(SourceKind::Candle, 0.05);
        let r = kindle_source(&mut s, 15.0, Some(0.5), true, false, IgnitionTool::Flame, rng, 0u32).unwrap();
        assert!(!r.lit && !s.lit, "rain soaks tinder to 35 %");
        let r = kindle_source(&mut s, 15.0, Some(0.5), true, true, IgnitionTool::Flame, rng, 0u32).unwrap();
        assert!(r.lit && s.lit);
        assert!(kindle_source(&mut s, 15.0, None, false, false, IgnitionTool::Flame, rng, 0u32).is_err());
        // a spark in dry heat succeeds at least sometimes over many attempts
        let lit = (0..200u32).filter(|i| kindle_roll(30.0, 4.0, IgnitionTool::Spark, rng, *i).lit).count();
        assert!(lit > 0 && lit < 200);
    }
}
