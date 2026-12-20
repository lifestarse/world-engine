//! Daylight indoors (s09 3.16, `daylight.py`): BRE average daylight factor (Littlefair BR209 / BS 8206-2).

use crate::dwelling::{AreaKey, Build, WallMat, WindowCover};
use crate::materials;
use we_contracts::space::Materials;
use we_core::math;

/// Glass transmittance; an open (shuttered) hole transmits 1.0 [unverified].
pub const T_GLASS: f64 = 0.85;
/// Maintenance factor of glass; an open hole 1.0 [unverified].
pub const M_GLASS: f64 = 0.9;
/// Visible sky angle of a vertical unobstructed window, deg.
pub const THETA_DEG: f64 = 90.0;
/// Floor and ceiling reflectance [unverified].
pub const R_FLOOR: f64 = 0.2;
pub const R_CEILING: f64 = 0.4;

/// Wall reflectance: from the materials table ("refl") or log 0.3, wattle 0.4, adobe 0.35, turf 0.1, stone 0.35,
/// brick 0.25, concrete 0.4; unknown 0.3 [all unverified].
pub fn wall_refl(m: &dyn Materials, wall: Option<WallMat>) -> f64 {
    let Some(w) = wall else { return 0.3 };
    if let Some(r) = materials::mid(m, w.key(), "refl") {
        return r;
    }
    match w {
        WallMat::Log => 0.3,
        WallMat::Wattle => 0.4,
        WallMat::Adobe => 0.35,
        WallMat::Turf => 0.1,
        WallMat::Stone => 0.35,
        WallMat::Brick => 0.25,
        WallMat::Concrete => 0.4,
    }
}

/// Average daylight factor of a room as a fraction 0..1: DF% = T Aw theta M / (A (1 - R^2)), A = 2 floor +
/// 4 sqrt(floor) ceiling, R area-weighted. No window or no floor -> 0.
pub fn daylight_factor(floor_m2: f64, ceiling_m: f64, window_m2: f64, cover: WindowCover, wall: Option<WallMat>) -> f64 {
    if !(floor_m2 > 0.0 && window_m2 > 0.0 && ceiling_m > 0.0) {
        return 0.0;
    }
    let (t, m) = match cover {
        WindowCover::Glass => (T_GLASS, M_GLASS),
        WindowCover::Shutter => (1.0, 1.0),
    };
    let walls = 4.0 * math::sqrt(floor_m2) * ceiling_m;
    let a = 2.0 * floor_m2 + walls;
    let r = (floor_m2 * R_FLOOR + floor_m2 * R_CEILING + walls * wall_refl(materials::table(), wall)) / a;
    let df_pct = t * window_m2 * THETA_DEG * m / (a * (1.0 - r * r));
    (df_pct / 100.0).clamp(0.0, 1.0)
}

/// Daylight factor of a room of a build: rooms with windows by their window; hall, stairs and yard 0
/// (no window / not a room).
pub fn of_build(b: &Build, key: AreaKey) -> Option<f64> {
    match key {
        AreaKey::Hall | AreaKey::Stairs | AreaKey::Yard | AreaKey::DormHall => Some(0.0),
        AreaKey::Room | AreaKey::Kitchen | AreaKey::DormRoom => {
            let w = b.windows.get(&key)?;
            Some(daylight_factor(b.area(key)?, b.ceiling_m, w.area_m2, w.cover, Some(b.walls.material)))
        }
    }
}

/// Typical room: 7 m2, ceiling 2.5 m, 0.56 m2 shuttered window, unknown walls (= 0.01369).
pub fn typical() -> f64 {
    daylight_factor(7.0, 2.5, 0.56, WindowCover::Shutter, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dwelling::{build_dwelling, DwellingClimate, HousingClass};
    use we_contracts::genesis::TechTier;

    #[test]
    fn typical_room() {
        assert!((typical() - 0.01369).abs() < 1e-5, "{}", typical());
        assert_eq!(daylight_factor(10.0, 2.5, 0.0, WindowCover::Glass, None), 0.0);
        assert_eq!(daylight_factor(0.0, 2.5, 1.0, WindowCover::Glass, None), 0.0);
        assert!(daylight_factor(10.0, 2.5, 2.0, WindowCover::Glass, None) > daylight_factor(10.0, 2.5, 1.0, WindowCover::Glass, None));
    }

    #[test]
    fn build_rooms() {
        let b = build_dwelling(HousingClass::Flat, TechTier::Modern, &DwellingClimate::default(), 1, Some(20_000), 1.71);
        let room = of_build(&b, AreaKey::Room).unwrap();
        assert!(room > 0.0 && room < 0.2, "{room}");
        assert_eq!(of_build(&b, AreaKey::Hall), Some(0.0));
        assert_eq!(of_build(&b, AreaKey::Stairs), Some(0.0));
    }
}
