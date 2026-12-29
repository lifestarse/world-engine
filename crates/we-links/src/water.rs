//! Water and cover: the laws of rain, drying and shelter that the element acts of the world use, and the
//! weather on a body under shelter.

use crate::scene::Scene;
use we_contracts::env::EnvPoint;
use we_core::id::ActorId;
use we_core::math;

/// An item is dry at or below this much water, kg (DRY_KG).
pub const DRY_KG: f64 = 1e-3;
/// Cover of a built shelter (wind cut share) // [unverified]
pub const SHELTER_COVER: f64 = 0.8;
/// Cover of improvised cover (behind a wall, under a tree) // [unverified]
pub const TAKE_COVER: f64 = 0.5;

/// Rain caught on an area, kg: mm/h x m2 x h (1 mm on 1 m2 = 1 kg).
pub fn rain_kg(rain_mm_h: f64, area_m2: f64, seconds: f64) -> f64 {
    rain_mm_h.max(0.0) * area_m2.max(0.0) * seconds.max(0.0) / 3600.0
}

/// Opening of a pot of volume V (m3), shaped as a cylinder of height = diameter: pi r^2, r = (V / 2 pi)^(1/3).
pub fn pot_area(v_m3: f64) -> f64 {
    let r = math::cbrt(v_m3.max(0.0) / (2.0 * math::PI));
    math::PI * r * r
}

/// \[NEW\] Evaporation of a wet item, kg over 'seconds': absorbed sun plus a dry-air convective term
/// (15 W/m2 per K above -5 C times the humidity deficit), over the latent heat. // [unverified]
pub fn dry_kg(solar_w_m2: f64, air_c: f64, rh: f64, area_m2: f64, seconds: f64) -> f64 {
    let w = 0.5 * solar_w_m2.max(0.0) + 15.0 * (1.0 - rh.clamp(0.0, 1.0)) * (air_c + 5.0).max(0.0);
    w * area_m2.max(0.0) * seconds.max(0.0) / we_environ::fire::fuel::WATER_LV_J_KG
}

/// \[NEW\] Body environment of an actor under shelter: wind x (1 - cover), rain 0 (w2 8).
pub fn sheltered_env(s: &Scene, a: ActorId) -> Option<EnvPoint> {
    let mut e = s.env.clone()?;
    if let Some(c) = s.actor(a).and_then(|x| x.shelter) {
        e.wind_ms *= 1.0 - c.clamp(0.0, 1.0);
        e.gust_ms *= 1.0 - c.clamp(0.0, 1.0);
        e.rain_mm = 0.0;
        e.snow_mm = 0.0;
    }
    Some(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rain_and_sun() {
        assert!((rain_kg(1.0, 1.0, 3600.0) - 1.0).abs() < 1e-12);
        assert!(pot_area(0.002) > 0.0);
        assert!(dry_kg(500.0, 20.0, 0.3, 1.0, 60.0) > dry_kg(0.0, 20.0, 0.3, 1.0, 60.0));
    }
}
