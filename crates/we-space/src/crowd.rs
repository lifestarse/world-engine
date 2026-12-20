//! Crowds (s09 3.13): density levels, Weidmann flow, crush force and breathing, crowd events, free area and
//! local density, who sees whom flee.

use crate::arena::{dist_xy, line_clear, ArenaView};
use crate::consts::anthro::{body_radius_m, chest_depth_m, shoulder_width_m, ADULT_HEIGHT_M};
use crate::consts::EPS;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::arena::{Arena, Rect};
use we_core::id::ActorId;
use we_core::math;
use we_core::rng::{Domain, Stream};

/// RNG domain of crowd knock-down instants.
pub const DOMAIN_CROWD: Domain = Domain("space.crowd");

/// Weidmann 1993 (ETH IVT 90): free speed v0, m/s.
pub const WEIDMANN_V0: f64 = 1.34;
/// Weidmann gamma, p/m2.
pub const WEIDMANN_GAMMA: f64 = 1.913;
/// Weidmann jam density, p/m2.
pub const WEIDMANN_RHO_MAX: f64 = 5.4;
/// Touch threshold: 0.28 m2 per person (Fruin 1971).
pub const FRUIN_TOUCH_M2: f64 = 0.28;
/// Danger density, p/m2 (Still 2000/2014).
pub const STILL_DANGER: f64 = 5.0;
/// Crush density, p/m2 (Fruin 1993).
pub const STILL_CRUSH: f64 = 6.0;
/// Shoe-floor friction (Gronqvist et al. 2001 Ergonomics 44:1102).
pub const SHOE_MU: f64 = 0.5;
/// Maximal inspiratory pressure, Pa (ATS/ERS 2002: ~75-105 cmH2O).
pub const MIP_PA: f64 = 9800.0;
/// Adult mass, kg (physics body median).
pub const ADULT_MASS_KG: f64 = 65.0;
/// Chest height share of stature (Drillis & Contini).
pub const CHEST_HEIGHT_SHARE: f64 = 0.2;
/// Radius of the local density disc, m (Still).
pub const LOCAL_R_M: f64 = 1.0;
/// Standard gravity used when no planet gravity is passed (we_core::units::G0).
const G: f64 = we_core::units::G0;

/// Level of a crowd density.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrowdLevel {
    Free,
    Touch,
    Dense,
    Danger,
    Crush,
}

/// level(rho): < 0.5 free; < 1/0.28 touch; < 5 dense; < 6 danger; else crush.
pub fn crowd_level(rho: f64) -> CrowdLevel {
    if rho < 0.5 {
        CrowdLevel::Free
    } else if rho < 1.0 / FRUIN_TOUCH_M2 {
        CrowdLevel::Touch
    } else if rho < STILL_DANGER {
        CrowdLevel::Dense
    } else if rho < STILL_CRUSH {
        CrowdLevel::Danger
    } else {
        CrowdLevel::Crush
    }
}

/// Weidmann speed: v0 at rho ~ 0; 0 at rho >= 5.4; else max(0, v0 (1 - exp(-1.913 (1/rho - 1/5.4)))).
pub fn flow_speed(rho: f64, v0: f64) -> f64 {
    if !(rho > EPS) {
        return v0;
    }
    if rho >= WEIDMANN_RHO_MAX {
        return 0.0;
    }
    (v0 * (1.0 - math::exp(-WEIDMANN_GAMMA * (1.0 / rho - 1.0 / WEIDMANN_RHO_MAX)))).max(0.0)
}

/// Flow through a width, persons/s = rho v width.
pub fn flow_rate(rho: f64, width_m: f64, v0: f64) -> f64 {
    rho * flow_speed(rho, v0) * width_m
}

/// Packing density = 1 / (pi/4 shoulder chest_depth): 11.594 p/m2 at 1.71 m.
pub fn packing_density(h: f64) -> f64 {
    1.0 / (math::PI / 4.0 * shoulder_width_m(h) * chest_depth_m(h))
}

/// Force transmission: 0 below the touch density, 1 at packing, linear between.
pub fn transmission(rho: f64) -> f64 {
    let lo = 1.0 / FRUIN_TOUCH_M2;
    let hi = packing_density(ADULT_HEIGHT_M);
    if rho <= lo {
        0.0
    } else if rho >= hi {
        1.0
    } else {
        (rho - lo) / (hi - lo)
    }
}

/// Crush force, N = max(1, depth sqrt(rho)) mu m g transmission(rho), at standard gravity G0
/// (crush_force_g for a planet's own g).
pub fn crush_force(rho: f64, depth_m: f64) -> f64 {
    crush_force_g(rho, depth_m, G)
}

/// crush_force at surface gravity g_m_s2 (planet gravity_g * G0).
pub fn crush_force_g(rho: f64, depth_m: f64, g_m_s2: f64) -> f64 {
    (depth_m * rho.max(0.0).sqrt()).max(1.0) * SHOE_MU * ADULT_MASS_KG * g_m_s2 * transmission(rho)
}

/// Share of ventilation left under a chest force: max(0, 1 - (F / (shoulder 0.2 h)) / MIP).
pub fn ventilation_share(force_n: f64, h: f64) -> f64 {
    let area = shoulder_width_m(h) * CHEST_HEIGHT_SHARE * h;
    (1.0 - (force_n / area) / MIP_PA).max(0.0)
}

/// An event of a crowd crush.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrowdEvent {
    ChestCompression { force_n: f64, ventilation: f64, seconds: f64, level: CrowdLevel },
    KnockedDown { at_s: f64, force_n: f64 },
}

/// Events of 'seconds' at density rho with 'depth_m' of crowd behind: chest compression while ventilation <
/// 1; knocked down when F > mu m g, at an instant drawn U(0, seconds) from the keyed stream (the only draw).
/// Standard gravity G0; crush_events_g for a planet's own g.
pub fn crush_events(rho: f64, seconds: f64, depth_m: f64, rng: Stream, h: f64) -> Vec<CrowdEvent> {
    crush_events_g(rho, seconds, depth_m, rng, h, G)
}

/// crush_events at surface gravity g_m_s2: both the pushing force and the shoe-friction hold mu m g scale
/// with g (planet gravity_g * G0).
pub fn crush_events_g(rho: f64, seconds: f64, depth_m: f64, rng: Stream, h: f64, g_m_s2: f64) -> Vec<CrowdEvent> {
    let f = crush_force_g(rho, depth_m, g_m_s2);
    let mut out = Vec::new();
    let vent = ventilation_share(f, h);
    if transmission(rho) > 0.0 && vent < 1.0 {
        out.push(CrowdEvent::ChestCompression { force_n: f, ventilation: vent, seconds, level: crowd_level(rho) });
    }
    if f > SHOE_MU * ADULT_MASS_KG * g_m_s2 {
        out.push(CrowdEvent::KnockedDown { at_s: rng.domain(DOMAIN_CROWD).unit("knock") * seconds.max(0.0), force_n: f });
    }
    out
}

/// Union area of rectangles clipped to 'clip', m2 (coordinate sweep; overlapping obstacles are counted once,
/// fixing s09 7.12).
pub fn union_area(rects: &[Rect], clip: &Rect) -> f64 {
    let rs: Vec<Rect> = rects
        .iter()
        .map(|r| Rect::new(r.x0.max(clip.x0), r.y0.max(clip.y0), r.x1.min(clip.x1), r.y1.min(clip.y1)))
        .filter(|r| r.x1 > r.x0 && r.y1 > r.y0)
        .collect();
    let mut xs: Vec<f64> = rs.iter().flat_map(|r| [r.x0, r.x1]).collect();
    xs.sort_by(f64::total_cmp);
    xs.dedup();
    let mut area = 0.0;
    for w in xs.windows(2) {
        let (a, b) = (w[0], w[1]);
        let mut ys: Vec<(f64, f64)> = rs.iter().filter(|r| r.x0 <= a && r.x1 >= b).map(|r| (r.y0, r.y1)).collect();
        ys.sort_by(|p, q| p.0.total_cmp(&q.0));
        let mut cover = 0.0;
        let mut cur: Option<(f64, f64)> = None;
        for (y0, y1) in ys {
            match cur {
                Some((c0, c1)) if y0 <= c1 => cur = Some((c0, c1.max(y1))),
                Some((c0, c1)) => {
                    cover += c1 - c0;
                    cur = Some((y0, y1));
                }
                None => cur = Some((y0, y1)),
            }
        }
        if let Some((c0, c1)) = cur {
            cover += c1 - c0;
        }
        area += cover * (b - a);
    }
    area
}

/// Free floor of an arena: bounds minus the union of obstacles.
pub fn area_of(a: &Arena) -> f64 {
    (a.bounds.width() * a.bounds.height() - union_area(&a.obstacles, &a.bounds)).max(0.0)
}

/// Local density around an actor: (1 + others of the same place within r) / (pi r^2).
pub fn local_density(a: &Arena, id: ActorId, r: f64) -> Option<f64> {
    let v = ArenaView::new(a);
    let me = v.pos(id)?;
    let place = v.place_of(id);
    if crate::spatial::use_index(a) {
        let n = crate::spatial::SpatialIndex::build(a).near(me.xy(), r, place).into_iter().filter(|(o, _)| *o != id).count();
        return Some((1.0 + n as f64) / (math::PI * r * r));
    }
    let n = a.actors.iter().filter(|(o, p)| *o != id && v.place_of(*o) == place && dist_xy(me.xy(), p.xy()) <= r + EPS).count();
    Some((1.0 + n as f64) / (math::PI * r * r))
}

/// Who sees whom flee: observer -> fleeing actors it can see (default: clear line of sight), sorted.
pub fn flight_neighbors(a: &Arena, fleeing: &[ActorId], radius: f64, sees: Option<&dyn Fn(ActorId, ActorId) -> bool>) -> BTreeMap<ActorId, Vec<ActorId>> {
    let v = ArenaView::new(a);
    let mut out: BTreeMap<ActorId, Vec<ActorId>> = BTreeMap::new();
    for (obs, p) in &a.actors {
        let mut seen: Vec<ActorId> = fleeing
            .iter()
            .copied()
            .filter(|f| f != obs && v.place_of(*f) == v.place_of(*obs))
            .filter(|f| v.pos(*f).is_some_and(|q| dist_xy(p.xy(), q.xy()) <= radius))
            .filter(|f| match sees {
                Some(s) => s(*obs, *f),
                None => v.pos(*f).is_some_and(|q| line_clear(a, p.xy(), q.xy(), true, &[*obs, *f], &BTreeMap::new())),
            })
            .collect();
        seen.sort();
        if !seen.is_empty() {
            out.insert(*obs, seen);
        }
    }
    out
}

/// Body radius of the default adult (re-export for crowd users).
pub fn adult_radius() -> f64 {
    body_radius_m(ADULT_HEIGHT_M)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_and_flow() {
        assert_eq!(crowd_level(0.4), CrowdLevel::Free);
        assert_eq!(crowd_level(4.0), CrowdLevel::Dense);
        assert_eq!(crowd_level(5.5), CrowdLevel::Danger);
        assert_eq!(crowd_level(6.0), CrowdLevel::Crush);
        assert_eq!(flow_speed(5.4, WEIDMANN_V0), 0.0);
        assert_eq!(flow_speed(0.0, WEIDMANN_V0), WEIDMANN_V0);
        assert!(flow_speed(2.0, WEIDMANN_V0) < WEIDMANN_V0);
        assert!((packing_density(1.71) - 11.594).abs() < 1e-3, "{}", packing_density(1.71));
        assert_eq!(crush_force(2.0, 10.0), 0.0);
        assert!(crush_force(7.0, 6.0) > 1000.0);
        let s = Stream::root(we_core::id::WorldSeed(1));
        assert!(crush_events(1.0, 10.0, 5.0, s, 1.71).is_empty());
        let ev = crush_events(9.0, 10.0, 6.0, s, 1.71);
        assert!(ev.iter().any(|e| matches!(e, CrowdEvent::KnockedDown { .. })));
        assert_eq!(ev, crush_events(9.0, 10.0, 6.0, s, 1.71), "same seed same output");
    }

    /// SPEC5-07: crowd forces use the workspace G0 by default and scale with a planet's own gravity.
    #[test]
    fn crowd_forces_follow_planet_gravity() {
        let g0 = we_core::units::G0;
        assert_eq!(crush_force(7.0, 6.0), crush_force_g(7.0, 6.0, g0));
        let expect = (6.0 * 7.0f64.sqrt()) * SHOE_MU * ADULT_MASS_KG * g0 * transmission(7.0);
        assert!((crush_force(7.0, 6.0) - expect).abs() < 1e-9, "default gravity is G0, not 9.81");
        let mars = 0.3794 * g0;
        assert!((crush_force_g(7.0, 6.0, mars) / crush_force(7.0, 6.0) - 0.3794).abs() < 1e-12);
        let s = Stream::root(we_core::id::WorldSeed(1));
        assert_eq!(crush_events(9.0, 10.0, 6.0, s, 1.71), crush_events_g(9.0, 10.0, 6.0, s, 1.71, g0));
        let ev = crush_events_g(9.0, 10.0, 6.0, s, 1.71, mars);
        match ev.iter().find(|e| matches!(e, CrowdEvent::ChestCompression { .. })) {
            Some(CrowdEvent::ChestCompression { force_n, .. }) => assert!((*force_n - crush_force_g(9.0, 6.0, mars)).abs() < 1e-9),
            _ => panic!("chest compression expected: {ev:?}"),
        }
    }

    #[test]
    fn union() {
        let clip = Rect::new(0.0, 0.0, 10.0, 10.0);
        let a = Rect::new(0.0, 0.0, 2.0, 2.0);
        let b = Rect::new(1.0, 1.0, 3.0, 3.0);
        assert!((union_area(&[a, b], &clip) - 7.0).abs() < 1e-12);
        assert!((union_area(&[Rect::new(-5.0, -5.0, 1.0, 1.0)], &clip) - 1.0).abs() < 1e-12);
    }
}
