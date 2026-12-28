//! Water at a point (s09 3.16, `environment.water_at`): depth, flow, temperature and wade level from the cell,
//! the point hydrology and the river channel law.

use crate::water_temp::WaterTempState;
use serde::{Deserialize, Serialize};
use we_contracts::actions::CodeKey;
use we_contracts::env::{wade_level, WaterAt};
use we_contracts::keys::PropKey;
use we_contracts::scales::WadeLevel;
use we_core::math;
use we_core::units::Compass;
use we_planet::{ChannelLaw, WaterBody};

/// Kind of water at a point.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaterKind {
    Sea,
    Lake,
    River,
}

impl WaterKind {
    pub fn key(self) -> &'static str {
        match self {
            WaterKind::Sea => "sea",
            WaterKind::Lake => "lake",
            WaterKind::River => "river",
        }
    }
}

/// Parabolic river cross-section at a point (Andreadis et al. 2013 WRR 49:7164 bankfull geometry via the
/// planet channel law).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RiverProfile {
    pub depth_m: f64,
    pub flow_ms: f64,
    /// Mean depth D of the channel.
    pub mean_depth_m: f64,
    pub discharge_m3s: f64,
}

/// River profile: Q default from the width; D = geometry(Q).depth; dmax = 1.5 D (parabola mean 2/3 of max);
/// u = 2|offset|/W; depth = dmax (1 - u^2) inside the channel; v = Q/(W D) (depth/D)^(2/3) (Manning, common slope).
pub fn river_profile(
    width_m: f64,
    offset_m: f64,
    discharge_m3s: Option<f64>,
    law: &ChannelLaw,
) -> Option<RiverProfile> {
    if !(width_m > 0.0 && offset_m.is_finite()) {
        return None;
    }
    let q = discharge_m3s
        .filter(|q| *q > 0.0)
        .unwrap_or_else(|| law.discharge(width_m));
    let d = law.geometry(q).depth_m;
    if !(d > 0.0) {
        return None;
    }
    let u = 2.0 * offset_m.abs() / width_m;
    let depth = if u < 1.0 {
        1.5 * d * (1.0 - u * u)
    } else {
        0.0
    };
    let v_mean = q / (width_m * d);
    let flow = if depth > 0.0 {
        v_mean * math::powf(depth / d, 2.0 / 3.0)
    } else {
        0.0
    };
    Some(RiverProfile {
        depth_m: depth,
        flow_ms: flow,
        mean_depth_m: d,
        discharge_m3s: q,
    })
}

/// Hydrology of a point (from a planet sample or set by hand).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Hydro {
    pub kind: Option<WaterKind>,
    /// Depth at the point, if known directly (lake sample depth).
    pub depth_m: Option<f64>,
    pub river_width_m: Option<f64>,
    pub river_dist_km: Option<f64>,
    pub discharge_m3s: Option<f64>,
    /// Bed elevation (sea depth = -elev).
    pub elev_m: Option<f64>,
    /// Area-weighted mean lake depth.
    pub lake_depth_m: Option<f64>,
    /// Where the water flows TO. None = unknown (a planet sample does not say), never assumed.
    pub flow_to_deg: Option<f64>,
    pub bottom: Option<PropKey>,
}

impl Hydro {
    /// From a planet sample: sea or lake by the water body; a river when inside or beside the channel.
    pub fn from_sample(s: &we_planet::Sample) -> Hydro {
        let kind = match s.water {
            Some(WaterBody::Sea) => Some(WaterKind::Sea),
            Some(WaterBody::Lake) => Some(WaterKind::Lake),
            None if !s.land => Some(WaterKind::Sea),
            None if s.river
                || s.river_width_m > 0.0
                    && s.river_dist_km
                        .is_some_and(|d| d * 1000.0 < s.river_width_m / 2.0) =>
            {
                Some(WaterKind::River)
            }
            None => None,
        };
        Hydro {
            kind,
            depth_m: s.depth_m,
            river_width_m: if s.river_width_m > 0.0 {
                Some(s.river_width_m)
            } else {
                None
            },
            river_dist_km: s.river_dist_km,
            discharge_m3s: None,
            elev_m: Some(s.elev_m),
            lake_depth_m: s.lake_depth_m,
            flow_to_deg: None,
            bottom: None,
        }
    }
}

/// Water facts of a scene cell or place.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct WaterCell {
    pub depth_m: Option<f64>,
    /// Offset from the river centre line, m.
    pub offset_m: Option<f64>,
    pub bottom: Option<PropKey>,
}

/// Whole-body depth for the water temperature: lake mean depth, river mean depth; sea or unknown -> gap.
pub fn body_depth(h: &Hydro, law: &ChannelLaw) -> Result<f64, &'static str> {
    match h.kind {
        Some(WaterKind::Lake) => h
            .lake_depth_m
            .filter(|d| *d > 0.0)
            .ok_or("env.water.lake_depth"),
        Some(WaterKind::River) => {
            let w = h.river_width_m.ok_or("env.water.river_width")?;
            river_profile(w, 0.0, h.discharge_m3s, law)
                .map(|p| p.mean_depth_m)
                .ok_or("env.water.river_width")
        }
        Some(WaterKind::Sea) => Err("env.water.sea_depth"),
        None => Err("env.water.kind"),
    }
}

/// A property key from a literal of this crate (always valid).
pub(crate) fn pk(s: &'static str) -> PropKey {
    PropKey::new(s).expect("literal property keys are valid")
}

/// The water-temperature gap with its hours (s09 3.16): when the temperature is missing because the weather
/// history is too short ("env.water.window" or "env.water.no_history"), hours_needed = ceil(3 rho c h /
/// (K_min 3600)) for the whole-body depth h, and hours_left = hours_needed minus the hours already integrated.
/// `water_at` puts hours_needed into `WaterAt.temp_hours_needed`; this gives hours_left as well.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TempGapHours {
    pub code: &'static str,
    pub hours_needed: u32,
    pub hours_left: u32,
}

/// The hours a window gap still needs; None when there is no window gap (temperature known, or a depth gap). At the
/// reference pressure `weather::P0_HPA`; `temp_gap_hours_at` takes that of the place.
pub fn temp_gap_hours(
    h: &Hydro,
    temp: Option<&WaterTempState>,
    law: &ChannelLaw,
) -> Option<TempGapHours> {
    temp_gap_hours_at(h, temp, law, crate::weather::P0_HPA)
}

/// `temp_gap_hours` under the air pressure of the place.
pub fn temp_gap_hours_at(
    h: &Hydro,
    temp: Option<&WaterTempState>,
    law: &ChannelLaw,
    pressure_hpa: f64,
) -> Option<TempGapHours> {
    let d = body_depth(h, law).ok()?;
    let (code, done) = match temp {
        None => ("env.water.no_history", 0),
        Some(s) if !s.full() => ("env.water.window", s.hours),
        Some(_) => return None,
    };
    let need = crate::water_temp::hours_needed_at(d, pressure_hpa);
    Some(TempGapHours {
        code,
        hours_needed: need,
        hours_left: u64::from(need)
            .saturating_sub(done)
            .try_into()
            .unwrap_or(u32::MAX),
    })
}

/// Water at a point: None when dry. 'temp' is the incremental water temperature of the body (or None).
/// The direction of the current is the one the hydrology gives; without it `flow_to` stays None, also when
/// `flow_ms` > 0, and whoever needs the direction reports a gap. The hours of a temperature gap are those of the
/// reference pressure; `water_at_pressure` takes that of the place.
pub fn water_at(
    cell: &WaterCell,
    h: &Hydro,
    temp: Option<&WaterTempState>,
    height_m: f64,
    swim_frac: f64,
    law: &ChannelLaw,
) -> Option<WaterAt> {
    water_at_pressure(
        cell,
        h,
        temp,
        height_m,
        swim_frac,
        law,
        crate::weather::P0_HPA,
    )
}

/// `water_at` under the air pressure of the place.
pub fn water_at_pressure(
    cell: &WaterCell,
    h: &Hydro,
    temp: Option<&WaterTempState>,
    height_m: f64,
    swim_frac: f64,
    law: &ChannelLaw,
    pressure_hpa: f64,
) -> Option<WaterAt> {
    let mut depth = 0.0;
    let mut flow = 0.0;
    if let Some(d) = cell.depth_m {
        depth = d.max(0.0);
    } else if let Some(d) = h.depth_m {
        depth = d.max(0.0);
    } else if h.kind == Some(WaterKind::River) {
        let off = cell
            .offset_m
            .unwrap_or(h.river_dist_km.unwrap_or(0.0) * 1000.0);
        if let Some(p) = h
            .river_width_m
            .and_then(|w| river_profile(w, off, h.discharge_m3s, law))
        {
            depth = p.depth_m;
            flow = p.flow_ms;
        }
    } else if h.kind == Some(WaterKind::Sea) {
        depth = h.elev_m.map_or(0.0, |e| (-e).max(0.0));
    }
    if h.kind == Some(WaterKind::River) && cell.depth_m.is_some() {
        if let Some(p) = h
            .river_width_m
            .and_then(|w| river_profile(w, 0.0, h.discharge_m3s, law))
        {
            flow = p.flow_ms;
        }
    }
    if !(depth > 0.0) {
        return None;
    }
    let (mut t, mut full, mut gap) = (None, false, None);
    match body_depth(h, law) {
        Err(code) => gap = Some(code),
        Ok(_) => match temp {
            None => gap = Some("env.water.no_history"),
            Some(s) => {
                full = s.full();
                t = s.valid_c();
                if t.is_none() {
                    gap = Some("env.water.window");
                }
            }
        },
    }
    Some(WaterAt {
        depth_m: depth,
        flow_ms: flow,
        flow_to: h.flow_to_deg.map(Compass::new),
        temp_c: t,
        temp_gap: gap.and_then(|g| CodeKey::new(g).ok()),
        temp_hours_needed: if t.is_none() {
            temp_gap_hours_at(h, temp, law, pressure_hpa).map(|g| g.hours_needed)
        } else {
            None
        },
        bottom: cell
            .bottom
            .clone()
            .or_else(|| h.bottom.clone())
            .unwrap_or_else(|| pk("unknown")),
        kind: pk(h.kind.map_or("unknown", WaterKind::key)),
        wade: wade_level(depth, height_m, swim_frac).unwrap_or(WadeLevel::Swim),
        lake_depth_m: h.lake_depth_m.filter(|d| *d > 0.0),
        temp_window_full: full,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather::WeatherHour;
    use we_contracts::env::SWIM_DEPTH_FRAC;

    #[test]
    fn river_centre_is_one_and_a_half_mean_depth() {
        let law = ChannelLaw::earth();
        let p = river_profile(30.0, 0.0, None, &law).unwrap();
        assert!((p.depth_m - 1.5 * p.mean_depth_m).abs() < 1e-12);
        let q = river_profile(30.0, 15.0, None, &law).unwrap();
        assert_eq!(q.depth_m, 0.0);
        assert_eq!(q.flow_ms, 0.0);
        let mid = river_profile(30.0, 7.5, None, &law).unwrap();
        assert!(mid.depth_m < p.depth_m && mid.flow_ms < p.flow_ms);
        assert!(river_profile(0.0, 0.0, None, &law).is_none());
    }

    #[test]
    fn a_river_without_a_known_direction_flows_nowhere_in_particular() {
        let law = ChannelLaw::earth();
        let river = Hydro {
            kind: Some(WaterKind::River),
            river_width_m: Some(30.0),
            ..Default::default()
        };
        // the depth from the channel profile, and the depth of the cell
        for cell in [
            WaterCell::default(),
            WaterCell {
                depth_m: Some(1.0),
                ..Default::default()
            },
        ] {
            let at = |h: &Hydro| water_at(&cell, h, None, 1.71, SWIM_DEPTH_FRAC, &law).unwrap();
            let unknown = at(&river);
            assert!(unknown.flow_ms > 0.0, "{unknown:?}");
            assert_eq!(unknown.flow_to, None, "an unknown direction is not north");
            // north given is north, and the direction changes nothing else
            for deg in [0.0, 90.0] {
                let known = at(&Hydro {
                    flow_to_deg: Some(deg),
                    ..river.clone()
                });
                assert_eq!(known.flow_to, Some(Compass::new(deg)));
                assert_eq!(
                    WaterAt {
                        flow_to: None,
                        ..known
                    },
                    unknown
                );
            }
        }
    }

    #[test]
    fn window_gap_carries_hours() {
        let law = ChannelLaw::earth();
        let h = Hydro {
            kind: Some(WaterKind::Lake),
            lake_depth_m: Some(2.0),
            ..Default::default()
        };
        let need = crate::water_temp::hours_needed(2.0);
        let g = temp_gap_hours(&h, None, &law).unwrap();
        assert_eq!(
            (g.code, g.hours_needed, g.hours_left),
            ("env.water.no_history", need, need)
        );
        let cell = WaterCell {
            depth_m: Some(1.0),
            ..Default::default()
        };
        let at = water_at(&cell, &h, None, 1.7, 0.6, &law).unwrap();
        assert_eq!(
            (at.temp_c, at.temp_hours_needed),
            (None, Some(need)),
            "the contract record carries the hours"
        );
        let mut st = WaterTempState::default();
        let w = WeatherHour::calm(15.0, 30.0);
        for _ in 0..5 {
            st.step_hour(&w, 2.0, 1.0).unwrap();
        }
        let g = temp_gap_hours(&h, Some(&st), &law).unwrap();
        assert_eq!((g.code, g.hours_left), ("env.water.window", need - 5));
        while !st.full() {
            st.step_hour(&w, 2.0, 1.0).unwrap();
        }
        assert!(
            st.hours <= u64::from(need),
            "K >= K_min, so the window fills within hours_needed"
        );
        assert_eq!(temp_gap_hours(&h, Some(&st), &law), None);
        let sea = Hydro {
            kind: Some(WaterKind::Sea),
            ..Default::default()
        };
        assert_eq!(
            temp_gap_hours(&sea, None, &law),
            None,
            "a depth gap has no hours"
        );
    }

    #[test]
    fn lake_temperature_and_wade() {
        let law = ChannelLaw::earth();
        let h = Hydro {
            kind: Some(WaterKind::Lake),
            lake_depth_m: Some(0.5),
            ..Default::default()
        };
        let cell = WaterCell {
            depth_m: Some(0.6),
            ..Default::default()
        };
        let mut st = WaterTempState::default();
        let w = WeatherHour::calm(15.0, 30.0);
        for _ in 0..crate::water_temp::hours_needed(0.5) {
            st.step_hour(&w, 0.5, 1.0).unwrap();
        }
        let a = water_at(&cell, &h, Some(&st), 1.71, SWIM_DEPTH_FRAC, &law).unwrap();
        assert!(a.temp_c.is_some() && a.temp_gap.is_none() && a.temp_window_full);
        assert_eq!(a.wade, WadeLevel::Knee);
        assert_eq!(a.kind.as_str(), "lake");
        let sea = Hydro {
            kind: Some(WaterKind::Sea),
            elev_m: Some(-3.0),
            ..Default::default()
        };
        let s = water_at(
            &WaterCell::default(),
            &sea,
            None,
            1.71,
            SWIM_DEPTH_FRAC,
            &law,
        )
        .unwrap();
        assert_eq!(s.depth_m, 3.0);
        assert_eq!(s.wade, WadeLevel::Swim);
        assert_eq!(s.temp_c, None);
        assert_eq!(
            s.temp_gap.as_ref().map(|g| g.as_str()),
            Some("env.water.sea_depth")
        );
        assert!(water_at(
            &WaterCell::default(),
            &Hydro::default(),
            None,
            1.71,
            SWIM_DEPTH_FRAC,
            &law
        )
        .is_none());
    }
}
