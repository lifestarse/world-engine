//! Transport (s09 3.8): modes and when they exist, cart and bicycle physics, schedules, rides.

use crate::consts::SettlementKind;
use serde::{Deserialize, Serialize};
use we_contracts::config::{SpaceConfig, TransportMode as ModeCfg};
use we_contracts::genesis::TechTier;
use we_contracts::scales::TravelMode;
use we_core::math;
use we_core::units::Money;

/// Standard gravity, m/s2 (we_core::units::G0); the default for callers that pass no planet gravity.
pub const G: f64 = we_core::units::G0;
/// Walking speed of service trips, km/h (service_place WALK_KMH).
pub const WALK_KMH: f64 = 4.2;
/// Train speed, km/h [unverified].
pub const TRAIN_KMH: f64 = 120.0;
/// Step (draught animal walking) speed, m/s = 2.5 mph (Baker 1903 [OCR]).
pub const STEP_MS: f64 = 1.12;
/// Drivetrain efficiency of a bicycle (Martin et al. 1998).
pub const BIKE_EFF: f64 = 0.97698;
/// Bicycle mass added to the rider, kg [unverified].
pub const BIKE_KG: f64 = 15.0;

/// A transport mode (s09 3.8 table).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportMode {
    Walk,
    Bicycle,
    Boat,
    Cart,
    Bus,
    Train,
    Ferry,
}

/// Where a mode stops.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    None,
    Pier,
    Station,
}

impl TransportMode {
    pub const ALL: [TransportMode; 7] = [TransportMode::Walk, TransportMode::Bicycle, TransportMode::Boat, TransportMode::Cart, TransportMode::Bus, TransportMode::Train, TransportMode::Ferry];
    /// Earliest tech tier (Train: RAIL_TECHS[0] = industrial).
    pub fn earliest(self) -> TechTier {
        match self {
            TransportMode::Walk | TransportMode::Boat => TechTier::Neolithic,
            TransportMode::Cart => TechTier::Bronze,
            TransportMode::Ferry => TechTier::Medieval,
            TransportMode::Bicycle | TransportMode::Train => TechTier::Industrial,
            TransportMode::Bus => TechTier::Modern,
        }
    }
    pub fn water(self) -> bool {
        matches!(self, TransportMode::Boat | TransportMode::Ferry)
    }
    pub fn scheduled(self) -> bool {
        matches!(self, TransportMode::Bus | TransportMode::Train | TransportMode::Ferry)
    }
    /// Carried modes travel the whole day (the passenger does not walk).
    pub fn carried(self) -> bool {
        matches!(self, TransportMode::Cart | TransportMode::Bus | TransportMode::Train | TransportMode::Ferry)
    }
    pub fn stop(self) -> Stop {
        match self {
            TransportMode::Boat | TransportMode::Ferry => Stop::Pier,
            TransportMode::Bus | TransportMode::Train => Stop::Station,
            _ => Stop::None,
        }
    }
    /// Key in 'SpaceConfig.transport.modes'.
    pub fn key(self) -> &'static str {
        match self {
            TransportMode::Walk => "walk",
            TransportMode::Bicycle => "bicycle",
            TransportMode::Boat => "boat",
            TransportMode::Cart => "cart",
            TransportMode::Bus => "bus",
            TransportMode::Train => "train",
            TransportMode::Ferry => "ferry",
        }
    }
    /// Contract travel mode of a transit (Bicycle -> TravelMode::Bicycle; of_travel maps Bicycle and Mount back
    /// to Bicycle).
    pub fn travel(self) -> TravelMode {
        match self {
            TransportMode::Walk => TravelMode::Foot,
            TransportMode::Bicycle => TravelMode::Bicycle,
            TransportMode::Boat => TravelMode::Boat,
            TransportMode::Cart => TravelMode::Cart,
            TransportMode::Bus => TravelMode::Motor,
            TransportMode::Train => TravelMode::Rail,
            TransportMode::Ferry => TravelMode::Ship,
        }
    }
    /// The transport mode of a contract travel mode (inverse of `travel`; a mount has no mode of its
    /// own and rides at the bicycle row, a coach at the cart row).
    pub fn of_travel(m: TravelMode) -> TransportMode {
        match m {
            TravelMode::Foot => TransportMode::Walk,
            TravelMode::Bicycle | TravelMode::Mount => TransportMode::Bicycle,
            TravelMode::Boat => TransportMode::Boat,
            TravelMode::Cart | TravelMode::Coach => TransportMode::Cart,
            TravelMode::Motor => TransportMode::Bus,
            TravelMode::Rail => TransportMode::Train,
            TravelMode::Ship => TransportMode::Ferry,
        }
    }
    /// Seats; walk and bicycle 1, else config.
    pub fn seats(self, cfg: &SpaceConfig) -> Option<u32> {
        match self {
            TransportMode::Walk | TransportMode::Bicycle => Some(1),
            m => mode_cfg(m, cfg).and_then(|c| c.capacity),
        }
    }
}

fn mode_cfg(m: TransportMode, cfg: &SpaceConfig) -> Option<&ModeCfg> {
    cfg.transport.modes.get(m.key())
}

/// Modes available at a tech tier: era index >= earliest; water modes need water; Bus and Ferry need a town
/// or a big city (when the kind is known).
pub fn modes_at(tech: TechTier, kind: Option<SettlementKind>, water: bool) -> Vec<TransportMode> {
    TransportMode::ALL
        .iter()
        .copied()
        .filter(|m| tech >= m.earliest())
        .filter(|m| !m.water() || water)
        .filter(|m| !matches!(m, TransportMode::Bus | TransportMode::Ferry) || kind.is_none_or(|k| matches!(k, SettlementKind::Town | SettlementKind::BigCity)))
        .collect()
}

/// Cart speed, m/s (Baker 1903 *Treatise on Roads and Pavements* 24 [OCR]): F = (mu_r cos th + sin th) M g;
/// F <= 0 -> step speed; F > 0.25 M_beast g -> None (cannot pull); else min(step, 0.1 M_beast g 1.12 / F).
/// Standard gravity G0; see cart_speed_ms_g for a planet's own g.
pub fn cart_speed_ms(mass_total_kg: f64, beast_kg: f64, mu_r: f64, slope_rad: f64, step_ms: f64) -> Option<f64> {
    cart_speed_ms_g(mass_total_kg, beast_kg, mu_r, slope_rad, step_ms, G)
}

/// cart_speed_ms at surface gravity g_m_s2 (planet gravity_g * G0). Non-finite or non-positive g -> None.
pub fn cart_speed_ms_g(mass_total_kg: f64, beast_kg: f64, mu_r: f64, slope_rad: f64, step_ms: f64, g_m_s2: f64) -> Option<f64> {
    if ![mass_total_kg, beast_kg, mu_r, slope_rad, step_ms, g_m_s2].iter().all(|x| x.is_finite()) || beast_kg <= 0.0 || g_m_s2 <= 0.0 {
        return None;
    }
    let f = (mu_r * math::cos(slope_rad) + math::sin(slope_rad)) * mass_total_kg * g_m_s2;
    if f <= 0.0 {
        return Some(step_ms);
    }
    if f > 0.25 * beast_kg * g_m_s2 {
        return None;
    }
    Some(step_ms.min(0.1 * beast_kg * g_m_s2 * STEP_MS / f))
}

/// Bicycle speed, m/s (Martin et al. 1998): solve P eff = a V^3 + b V^2 + c V by bisection, a = 0.5 rho
/// (0.262 + 0.0044), b = 0.0087, c = 0.0032 m g + 0.091 + m g sin th, m = rider + 15 kg [unverified].
/// 150 W, 70 kg, rho 1.2, flat -> 9.106 m/s. Standard gravity G0; see bike_speed_ms_g for a planet's own g.
pub fn bike_speed_ms(power_w: f64, rider_kg: f64, rho: f64, slope_rad: f64) -> f64 {
    bike_speed_ms_g(power_w, rider_kg, rho, slope_rad, G)
}

/// bike_speed_ms at surface gravity g_m_s2 (planet gravity_g * G0). Non-finite or negative g -> 0.
pub fn bike_speed_ms_g(power_w: f64, rider_kg: f64, rho: f64, slope_rad: f64, g_m_s2: f64) -> f64 {
    if ![power_w, rider_kg, rho, slope_rad, g_m_s2].iter().all(|x| x.is_finite()) || g_m_s2 < 0.0 {
        return 0.0;
    }
    let m = rider_kg + BIKE_KG;
    let a = 0.5 * rho * (0.262 + 0.0044);
    let b = 0.0087;
    let c = 0.0032 * m * g_m_s2 + 0.091 + m * g_m_s2 * math::sin(slope_rad);
    let p = power_w.max(0.0) * BIKE_EFF;
    if p <= 0.0 && c >= 0.0 {
        return 0.0;
    }
    let f = |v: f64| a * v * v * v + b * v * v + c * v - p;
    // P = 0 and c < 0: coasting root of a V^2 + b V + c = 0.
    if p <= 0.0 {
        let disc = b * b - 4.0 * a * c;
        return ((-b + disc.max(0.0).sqrt()) / (2.0 * a)).max(0.0);
    }
    let lo = 0.0;
    let mut hi = 1.0;
    let mut n = 0;
    while f(hi) < 0.0 && n < 60 {
        hi *= 2.0;
        n += 1;
    }
    math::bisect(f, lo, hi, 80)
}

/// Speed of a mode on a road, m/s, when it has a fixed or configured speed (walk 4.2 km/h, train 120 km/h,
/// bus/ferry/boat from config, bicycle by physics at 150 W / 70 kg, cart by physics with a 500 kg ox
/// pulling 1000 kg on mu_r 0.05 [unverified]).
pub fn mode_speed_ms(m: TransportMode, cfg: &SpaceConfig) -> Option<f64> {
    match m {
        TransportMode::Walk => Some(WALK_KMH / 3.6),
        TransportMode::Train => Some(mode_cfg(m, cfg).and_then(|c| c.kmh).unwrap_or(TRAIN_KMH) / 3.6),
        TransportMode::Bicycle => Some(bike_speed_ms(150.0, 70.0, 1.2, 0.0)),
        TransportMode::Cart => mode_cfg(m, cfg).and_then(|c| c.kmh).map(|k| k / 3.6).or_else(|| cart_speed_ms(1000.0, 500.0, 0.05, 0.0, STEP_MS)),
        _ => mode_cfg(m, cfg).and_then(|c| c.kmh).map(|k| k / 3.6),
    }
}

/// Minutes to wait for the next departure; 0 for unscheduled modes. t = now mod day; t <= first -> first - t;
/// else next = first + ceil((t - first)/iv) iv; if next <= last -> next - t else day - t + first.
pub fn wait_minutes_with(interval: u32, first: u32, last: u32, now_min: i64, day_min: u32) -> u32 {
    let day = i64::from(day_min.max(1));
    let t = now_min.rem_euclid(day);
    let (iv, first, last) = (i64::from(interval.max(1)), i64::from(first), i64::from(last));
    let w = if t <= first {
        first - t
    } else {
        let next = first + ((t - first) + iv - 1) / iv * iv;
        if next <= last {
            next - t
        } else {
            day - t + first
        }
    };
    w.max(0) as u32
}

/// Wait for a mode by its configured schedule (None when a scheduled mode lacks a schedule).
pub fn wait_minutes(m: TransportMode, now_min: i64, day_min: u32, cfg: &SpaceConfig) -> Option<u32> {
    if !m.scheduled() {
        return Some(0);
    }
    let c = mode_cfg(m, cfg)?;
    Some(wait_minutes_with(c.interval_min?, c.first_min?, c.last_min?, now_min, day_min))
}

/// money.share(income, permille): income x permille / 1000, rounded down.
pub fn share(income: Money, permille: u32) -> Money {
    Money(income.0.saturating_mul(i64::from(permille)) / 1000)
}

/// A planned ride.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ride {
    pub mode: TransportMode,
    pub wait_min: u32,
    pub ride_min: f64,
    /// Fare for scheduled modes without a pass; None = free or unknown (see 'fare_gap').
    pub fare: Option<Money>,
    pub fare_gap: bool,
}

/// ride(mode, metres, now, monthly income, has_pass): ride_min = metres / v / 60; fare = share(income,
/// permille) for scheduled modes without a pass. None without a speed.
pub fn ride(m: TransportMode, metres: f64, now_min: i64, day_min: u32, income: Option<Money>, has_pass: bool, cfg: &SpaceConfig) -> Option<Ride> {
    let v = mode_speed_ms(m, cfg).filter(|v| *v > 0.0)?;
    let wait = wait_minutes(m, now_min, day_min, cfg)?;
    let (fare, gap) = if m.scheduled() && !has_pass {
        match (income, mode_cfg(m, cfg).and_then(|c| c.fare_permille)) {
            (Some(i), Some(p)) => (Some(share(i, p)), false),
            _ => (None, true),
        }
    } else {
        (None, false)
    };
    Some(Ride { mode: m, wait_min: wait, ride_min: metres.max(0.0) / v / 60.0, fare, fare_gap: gap })
}

/// Vehicles and passes a person has (s09 3.8 personal), from typed item spec keys: "bicycle", "cart",
/// "boat", "pass.bus", "pass.train", "pass.ferry".
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Personal {
    pub vehicles: Vec<TransportMode>,
    pub passes: Vec<TransportMode>,
}

pub fn personal<'a>(specs: impl IntoIterator<Item = &'a str>) -> Personal {
    let mut p = Personal::default();
    for s in specs {
        match s {
            "bicycle" => p.vehicles.push(TransportMode::Bicycle),
            "cart" => p.vehicles.push(TransportMode::Cart),
            "boat" => p.vehicles.push(TransportMode::Boat),
            "pass.bus" => p.passes.push(TransportMode::Bus),
            "pass.train" => p.passes.push(TransportMode::Train),
            "pass.ferry" => p.passes.push(TransportMode::Ferry),
            _ => {}
        }
    }
    p.vehicles.sort();
    p.vehicles.dedup();
    p.passes.sort();
    p.passes.dedup();
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SPEC5-07: cart and bicycle physics default to G0 and take a planet's own gravity.
    #[test]
    fn bike_and_cart_follow_planet_gravity() {
        let g0 = we_core::units::G0;
        assert_eq!(G, g0);
        assert_eq!(bike_speed_ms(150.0, 70.0, 1.2, 0.0), bike_speed_ms_g(150.0, 70.0, 1.2, 0.0, g0));
        assert_eq!(cart_speed_ms(1000.0, 500.0, 0.05, 0.1, STEP_MS), cart_speed_ms_g(1000.0, 500.0, 0.05, 0.1, STEP_MS, g0));
        // Default gravity is G0: the rolling term c = 0.0032 m g + 0.091 solved by hand at G0.
        let v = bike_speed_ms(150.0, 70.0, 1.2, 0.0);
        let (a, b, c) = (0.5 * 1.2 * (0.262 + 0.0044), 0.0087, 0.0032 * 85.0 * g0 + 0.091);
        assert!((a * v * v * v + b * v * v + c * v - 150.0 * BIKE_EFF).abs() < 1e-6, "{v}");
        // Uphill on a low-gravity world a bicycle is faster (rolling and grade terms scale with g).
        let moon = 0.1654 * g0;
        assert!(bike_speed_ms_g(150.0, 70.0, 1.2, 0.05, moon) > bike_speed_ms(150.0, 70.0, 1.2, 0.05));
        // Cart (Baker): the load F, the pull limit 0.25 M_beast g and the pull 0.1 M_beast g all scale
        // linearly with g, so the speed itself is g-free; a non-positive or non-finite g is rejected.
        assert_eq!(cart_speed_ms_g(1000.0, 500.0, 0.05, 0.0, STEP_MS, 0.0), None);
        assert_eq!(cart_speed_ms_g(1000.0, 500.0, 0.05, 0.0, STEP_MS, f64::NAN), None);
        assert_eq!(cart_speed_ms_g(1000.0, 500.0, 0.05, 0.0, STEP_MS, moon), cart_speed_ms(1000.0, 500.0, 0.05, 0.0, STEP_MS));
    }

    #[test]
    fn bike_and_cart() {
        assert!((bike_speed_ms(150.0, 70.0, 1.2, 0.0) - 9.106).abs() < 1e-3, "{}", bike_speed_ms(150.0, 70.0, 1.2, 0.0));
        assert_eq!(bike_speed_ms(0.0, 70.0, 1.2, 0.0), 0.0);
        assert!(bike_speed_ms(0.0, 70.0, 1.2, -0.1) > 0.0, "coasting downhill");
        assert!(cart_speed_ms(5000.0, 400.0, 0.05, 0.3, STEP_MS).is_none(), "over the pull limit");
        assert_eq!(cart_speed_ms(500.0, 400.0, 0.0, -0.1, STEP_MS), Some(STEP_MS));
        let v = cart_speed_ms(1000.0, 500.0, 0.05, 0.0, STEP_MS).unwrap();
        assert!(v > 0.0 && v <= STEP_MS);
    }

    #[test]
    fn waits() {
        assert_eq!(wait_minutes_with(15, 360, 1380, 300, 1440), 60);
        assert_eq!(wait_minutes_with(15, 360, 1380, 361, 1440), 14);
        assert_eq!(wait_minutes_with(15, 360, 1380, 1400, 1440), 1440 - 1400 + 360);
        let cfg = SpaceConfig::default();
        assert_eq!(wait_minutes(TransportMode::Walk, 5, 1440, &cfg), Some(0));
        assert_eq!(wait_minutes(TransportMode::Bus, 300, 1440, &cfg), Some(30));
    }

    #[test]
    fn eras_and_rides() {
        let m = modes_at(TechTier::Medieval, Some(SettlementKind::Village), true);
        assert_eq!(m, vec![TransportMode::Walk, TransportMode::Boat, TransportMode::Cart]);
        let t = modes_at(TechTier::Modern, Some(SettlementKind::Town), false);
        assert!(t.contains(&TransportMode::Bus) && t.contains(&TransportMode::Train) && !t.contains(&TransportMode::Ferry));
        let cfg = SpaceConfig::default();
        let r = ride(TransportMode::Bus, 2000.0, 360, 1440, Some(Money(100_000)), false, &cfg).unwrap();
        assert_eq!(r.fare, Some(Money(100)));
        assert!((r.ride_min - 6.0).abs() < 1e-9);
        let free = ride(TransportMode::Bus, 2000.0, 360, 1440, Some(Money(100_000)), true, &cfg).unwrap();
        assert_eq!(free.fare, None);
        let p = personal(["pass.bus", "bicycle", "knife", "bicycle"]);
        assert_eq!(p.vehicles, vec![TransportMode::Bicycle]);
        assert_eq!(p.passes, vec![TransportMode::Bus]);
    }
}
