//! Plane geometry of the square arena and the anthropometry the links need.

use we_core::geo::Xy;
use we_core::math;
use we_core::units::Compass;

/// Shoulder width / stature (Drillis & Contini 1966): 0.259.
pub const SHOULDER_SHARE: f64 = 0.259;
/// Default stature, m (adult median used by physics).
pub const DEFAULT_HEIGHT_M: f64 = 1.71;
/// Fist reach, m (w2 3.8 FIST_REACH_M).
pub const FIST_REACH_M: f64 = 0.7;
/// Personal distance, m (Hall 1966).
pub const HALL_PERSONAL_M: f64 = 1.22;
/// Social distance, m (Hall 1966).
pub const HALL_SOCIAL_M: f64 = 3.66;
/// Centre of mass height / stature (Winter 2009).
pub const COM_SHARE: f64 = 0.55;

/// Body radius: half the shoulder width, 0.259 h / 2.
pub fn body_radius_m(height_m: f64) -> f64 {
    SHOULDER_SHARE * height_m / 2.0
}

/// Shoulder width.
pub fn shoulder_m(height_m: f64) -> f64 {
    SHOULDER_SHARE * height_m
}

/// Clamp a point into the square [0, side].
pub fn clamp_arena(p: Xy, side: f64) -> Xy {
    Xy::new(p.x.clamp(0.0, side.max(0.0)), p.y.clamp(0.0, side.max(0.0)))
}

/// Unit vector from a to b; +x when they coincide.
pub fn unit(a: Xy, b: Xy) -> (f64, f64) {
    let d = a.dist(b);
    if d < 1e-12 {
        (1.0, 0.0)
    } else {
        ((b.x - a.x) / d, (b.y - a.y) / d)
    }
}

/// Move from 'from' toward 'to' by at most 'step', never past 'to'.
pub fn toward(from: Xy, to: Xy, step: f64) -> Xy {
    let d = from.dist(to);
    if d <= step || d < 1e-12 {
        return to;
    }
    let (ux, uy) = unit(from, to);
    Xy::new(from.x + ux * step, from.y + uy * step)
}

/// Move from 'from' directly away from 'src' by 'step'.
pub fn away(from: Xy, src: Xy, step: f64) -> Xy {
    let (ux, uy) = unit(src, from);
    Xy::new(from.x + ux * step, from.y + uy * step)
}

/// Relative bearing of 'other' seen from 'me' facing 'facing', degrees in (-180, 180].
pub fn rel_deg(me: Xy, facing: Compass, other: Xy) -> Option<f64> {
    let b = me.bearing_to(other)?;
    Some(math::wrap_pm180(b.deg() - facing.deg()))
}

/// Sector of a relative bearing (Spector 1990 sectors): front |a| <= 45, rear |a| >= 135, else left/right.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sector {
    Near,
    Front,
    Left,
    Right,
    Rear,
}

pub fn sector(me: Xy, facing: Compass, other: Xy) -> Sector {
    if me.dist(other) <= HALL_PERSONAL_M {
        return Sector::Near;
    }
    match rel_deg(me, facing, other) {
        None => Sector::Near,
        Some(a) if a.abs() <= 45.0 => Sector::Front,
        Some(a) if a.abs() >= 135.0 => Sector::Rear,
        Some(a) if a < 0.0 => Sector::Left,
        Some(_) => Sector::Right,
    }
}

/// Distance from point p to segment ab.
pub fn seg_dist(p: Xy, a: Xy, b: Xy) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let l2 = dx * dx + dy * dy;
    if l2 < 1e-18 {
        return p.dist(a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / l2).clamp(0.0, 1.0);
    p.dist(Xy::new(a.x + t * dx, a.y + t * dy))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves() {
        let a = Xy::new(0.0, 0.0);
        let b = Xy::new(10.0, 0.0);
        assert_eq!(toward(a, b, 3.0), Xy::new(3.0, 0.0));
        assert_eq!(toward(a, b, 30.0), b);
        let p = away(Xy::new(1.0, 0.0), a, 2.0);
        assert!((p.x - 3.0).abs() < 1e-12);
        assert_eq!(clamp_arena(Xy::new(-1.0, 12.0), 10.0), Xy::new(0.0, 10.0));
        assert!((body_radius_m(1.71) - 0.2214).abs() < 1e-3);
    }

    #[test]
    fn sectors() {
        let me = Xy::new(0.0, 0.0);
        let north = Compass::new(0.0);
        assert_eq!(sector(me, north, Xy::new(0.0, 5.0)), Sector::Front);
        assert_eq!(sector(me, north, Xy::new(0.0, -5.0)), Sector::Rear);
        assert_eq!(sector(me, north, Xy::new(-5.0, 0.0)), Sector::Left);
        assert_eq!(sector(me, north, Xy::new(5.0, 0.0)), Sector::Right);
        assert_eq!(sector(me, north, Xy::new(0.5, 0.5)), Sector::Near);
        assert!((seg_dist(Xy::new(5.0, 1.0), me, Xy::new(10.0, 0.0)) - 1.0).abs() < 1e-12);
    }
}
