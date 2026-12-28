//! Ground footing at a point (s09 3.16, `environment.ground_at`): water, snow, ice, mud and slope.

use crate::cell::CellClimate;
use crate::snow::L_MELT_KJ_KG;
use serde::{Deserialize, Serialize};
use we_contracts::env::{wade_level, GroundAt};
use we_contracts::scales::{Footing, Surface, WadeLevel};
use we_core::math;

/// Heat conductivity of frozen earth, W/m/K \[unverified\].
const FROZEN_EARTH_K: f64 = 1.7;
/// Water that freezes in a m3 of earth, kg \[unverified\].
const EARTH_WATER_KG_M3: f64 = 300.0;
const S_PER_DAY: f64 = 86400.0;

/// How deep the ground is frozen, m, after so many freezing degree-days (Stefan): the frost goes down as fast as the
/// heat of the freezing water gets out through what is frozen already.
pub fn frost_depth_m(freeze_deg_days: f64) -> f64 {
    let latent_j_m3 = L_MELT_KJ_KG * 1000.0 * EARTH_WATER_KG_M3;
    math::sqrt(2.0 * FROZEN_EARTH_K * freeze_deg_days.max(0.0) * S_PER_DAY / latent_j_m3)
}

/// Ground material of a cell or place.
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum GroundKind {
    #[default]
    Earth,
    Clay,
    Field,
    Path,
    Rock,
    Paved,
    Sand,
    Floor,
}

impl GroundKind {
    /// Grounds that turn to mud (earth, clay, field, path); rock, paved, sand and floors do not.
    pub fn muddy(self) -> bool {
        matches!(
            self,
            GroundKind::Earth | GroundKind::Clay | GroundKind::Field | GroundKind::Path
        )
    }
}

/// Why the footing is not good.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FootingReason {
    Cramped,
    Water(WadeLevel),
    Snow,
    Ice,
    Mud,
    /// Wet earth but no configured mud threshold.
    MudUnknown,
    Slope,
}

/// Check penalty of a footing (physics checks rule): Good 0, Poor -10, Cramped -15, Ice -25.
pub fn footing_penalty(f: Footing) -> i32 {
    match f {
        Footing::Good => 0,
        Footing::Poor => -10,
        Footing::Cramped => -15,
        Footing::Ice => -25,
    }
}

/// The worse of two footings by penalty.
pub fn worst(a: Footing, b: Footing) -> Footing {
    if footing_penalty(b) < footing_penalty(a) {
        b
    } else {
        a
    }
}

/// Gait of the friction rule.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gait {
    Walk,
    Run,
    Sprint,
}

/// Required friction on level ground: walk 0.2 (Redfern 2001, 0.17-0.20), run 0.35, sprint 0.5 [unverified].
pub fn required_cof(g: Gait) -> f64 {
    match g {
        Gait::Walk => 0.2,
        Gait::Run => 0.35,
        Gait::Sprint => 0.5,
    }
}

/// Required friction on a slope of tangent t: (mu + t)/(1 - mu t), infinite when 1 - mu t <= 0 [calc].
pub fn required_friction(tan_slope: f64, g: Gait) -> f64 {
    let t = tan_slope.abs();
    let mu = required_cof(g);
    let left = 1.0 - mu * t;
    if left <= 0.0 {
        f64::INFINITY
    } else {
        (mu + t) / left
    }
}

/// Available friction of a surface (Gao & Abeysekera 2004 orientation values; no primary table except ice):
/// dry earth 0.5, floor 0.5, mud 0.2, snow 0.25, ice 0.1, river or lake bottom 0.3. \[NEW\] dry paved 0.6,
/// dry rock 0.45 (the Python asphalt and stones rows).
pub fn available_cof(s: Surface, ground: GroundKind, indoors: bool) -> f64 {
    match s {
        Surface::Dry if indoors => 0.5,
        Surface::Dry => match ground {
            GroundKind::Paved => 0.6,
            GroundKind::Rock => 0.45,
            _ => 0.5,
        },
        Surface::Mud => 0.2,
        Surface::Snow => 0.25,
        Surface::Ice => 0.1,
        Surface::ShallowWater => 0.3,
    }
}

/// Whether walking slips on a slope.
pub fn slope_slips(slope_deg: f64, s: Surface, ground: GroundKind, indoors: bool) -> bool {
    let a = slope_deg.abs();
    if a >= 90.0 {
        return true;
    }
    required_friction(math::tan(math::to_rad(a)), Gait::Walk) > available_cof(s, ground, indoors)
}

/// Ground facts of a cell or place.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct GroundCell {
    pub ground: GroundKind,
    pub slope_deg: Option<f64>,
    pub cramped: bool,
}

/// Ground at a point with the reasons of its footing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroundReport {
    pub at: GroundAt,
    /// Rain in the last MOIST_H hours.
    pub wet: bool,
    pub reasons: Vec<FootingReason>,
}

/// Inputs of ground_at besides the cell.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GroundCtx {
    pub water_depth_m: f64,
    pub height_m: f64,
    pub swim_frac: f64,
    pub air_c: Option<f64>,
    pub indoors: bool,
    /// Rain in the moist window that makes earth mud, mm (config env.mud_rain_mm); None = undecided.
    pub mud_rain_mm: Option<f64>,
}

/// Ground footing (s09 3.16): cramped; water deeper than the ankle; outdoors snow, ice (wet below 0 deg C
/// without water) or mud (wet muddy ground with rain >= threshold); slope against friction. Worst by penalty.
pub fn ground_at(cell: &GroundCell, climate: &CellClimate, ctx: &GroundCtx) -> GroundReport {
    let mut reasons = Vec::new();
    let mut footing = Footing::Good;
    let mut surface = Surface::Dry;
    let mut snow = 0.0;
    let mut wet = false;
    if cell.cramped {
        footing = worst(footing, Footing::Cramped);
        reasons.push(FootingReason::Cramped);
    }
    let depth = ctx.water_depth_m.max(0.0);
    if depth > 0.0 {
        surface = Surface::ShallowWater;
        let w = wade_level(depth, ctx.height_m, ctx.swim_frac).unwrap_or(WadeLevel::Swim);
        if !matches!(w, WadeLevel::Dry | WadeLevel::Ankle) {
            footing = worst(footing, Footing::Poor);
            reasons.push(FootingReason::Water(w));
        }
    }
    if !ctx.indoors {
        snow = climate.snow.swe_mm;
        let rain = climate.rain_window_mm();
        wet = rain > 0.0;
        let t = ctx.air_c.or(climate.last_temp_c);
        if snow > 0.0 && surface == Surface::Dry {
            surface = Surface::Snow;
            footing = worst(footing, Footing::Poor);
            reasons.push(FootingReason::Snow);
        }
        if wet && t.is_some_and(|t| t < 0.0) && depth <= 0.0 {
            surface = Surface::Ice;
            footing = worst(footing, Footing::Ice);
            reasons.push(FootingReason::Ice);
        } else if wet && surface == Surface::Dry && cell.ground.muddy() {
            match ctx.mud_rain_mm {
                None => reasons.push(FootingReason::MudUnknown),
                Some(th) if rain >= th => {
                    surface = Surface::Mud;
                    footing = worst(footing, Footing::Poor);
                    reasons.push(FootingReason::Mud);
                }
                Some(_) => {}
            }
        }
    }
    let slope = cell.slope_deg.unwrap_or(0.0);
    if slope != 0.0 && slope_slips(slope, surface, cell.ground, ctx.indoors) {
        footing = worst(footing, Footing::Poor);
        reasons.push(FootingReason::Slope);
    }
    GroundReport {
        at: GroundAt {
            footing,
            slope_deg: slope.abs().min(90.0),
            surface,
            snow_we_mm: snow,
        },
        wet,
        reasons,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather::WeatherHour;
    use we_contracts::env::SWIM_DEPTH_FRAC;

    fn ctx() -> GroundCtx {
        GroundCtx {
            water_depth_m: 0.0,
            height_m: 1.71,
            swim_frac: SWIM_DEPTH_FRAC,
            air_c: None,
            indoors: false,
            mud_rain_mm: Some(5.0),
        }
    }

    #[test]
    fn ice_when_wet_and_freezing() {
        let mut c = CellClimate::default();
        let mut w = WeatherHour::calm(-2.0, -10.0);
        w.rain_mm = 1.0;
        c.step_hour(&w, 1.0).unwrap();
        let g = ground_at(&GroundCell::default(), &c, &ctx());
        assert_eq!(g.at.footing, Footing::Ice);
        assert_eq!(g.at.surface, Surface::Ice);
        assert!(g.wet);
    }

    #[test]
    fn mud_threshold_and_unknown() {
        let mut c = CellClimate::default();
        let mut w = WeatherHour::calm(10.0, 20.0);
        w.rain_mm = 6.0;
        c.step_hour(&w, 1.0).unwrap();
        let g = ground_at(&GroundCell::default(), &c, &ctx());
        assert_eq!(g.at.surface, Surface::Mud);
        assert_eq!(g.at.footing, Footing::Poor);
        let g = ground_at(
            &GroundCell::default(),
            &c,
            &GroundCtx {
                mud_rain_mm: None,
                ..ctx()
            },
        );
        assert_eq!(g.at.surface, Surface::Dry);
        assert!(g.reasons.contains(&FootingReason::MudUnknown));
        let paved = GroundCell {
            ground: GroundKind::Paved,
            ..Default::default()
        };
        assert_eq!(ground_at(&paved, &c, &ctx()).at.surface, Surface::Dry);
        // the window is MOIST_H hours: three dry hours later it is dry again
        let dry = WeatherHour::calm(10.0, 20.0);
        for _ in 0..crate::weather::MOIST_H {
            c.step_hour(&dry, 1.0).unwrap();
        }
        assert!(!ground_at(&GroundCell::default(), &c, &ctx()).wet);
    }

    #[test]
    fn water_cramped_slope() {
        let c = CellClimate::default();
        let g = ground_at(
            &GroundCell::default(),
            &c,
            &GroundCtx {
                water_depth_m: 0.6,
                ..ctx()
            },
        );
        assert_eq!(g.at.surface, Surface::ShallowWater);
        assert_eq!(g.at.footing, Footing::Poor);
        assert!(g.reasons.contains(&FootingReason::Water(WadeLevel::Knee)));
        let ankle = ground_at(
            &GroundCell::default(),
            &c,
            &GroundCtx {
                water_depth_m: 0.05,
                ..ctx()
            },
        );
        assert_eq!(ankle.at.footing, Footing::Good);
        let cr = ground_at(
            &GroundCell {
                cramped: true,
                ..Default::default()
            },
            &c,
            &ctx(),
        );
        assert_eq!(cr.at.footing, Footing::Cramped);
        // dry earth 0.5 holds up to ~15.3 deg
        assert_eq!(
            ground_at(
                &GroundCell {
                    slope_deg: Some(15.0),
                    ..Default::default()
                },
                &c,
                &ctx()
            )
            .at
            .footing,
            Footing::Good
        );
        assert_eq!(
            ground_at(
                &GroundCell {
                    slope_deg: Some(16.0),
                    ..Default::default()
                },
                &c,
                &ctx()
            )
            .at
            .footing,
            Footing::Poor
        );
        assert!(required_friction(10.0, Gait::Walk).is_infinite());
        assert_eq!(worst(Footing::Poor, Footing::Ice), Footing::Ice);
        assert_eq!(worst(Footing::Cramped, Footing::Poor), Footing::Cramped);
    }
}
