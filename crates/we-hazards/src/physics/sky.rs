//! Weather hazards (s10 3.5): fuel moisture, fire spread, lightning, wind damage, river floods,
//! drowning and drought crop loss. Fuel tables and Rothermel/Schroeder physics are owned by
//! `we_environ::fire::fuel` and reused here.

use we_core::math::{exp, ln, norm_cdf, powf, sqrt, PI};
use we_environ::fire::fuel::wood_ncv_dry_j_kg;
pub use we_environ::fire::fuel::{emc_pct, ignition_probability, ros_m_s, Fuel, IgnitionTool};
use we_environ::fire::radiant::RADIATIVE_FRACTION;
use we_planet::ChannelLaw;

/// Saturated dead-fuel moisture after rain, % (Fosberg & Deeming 1971; NFDRS 1978).
pub const M_SAT: f64 = 35.0;
/// Cloud-to-ground share of flashes (Latham & Williams 2001).
pub const LCC_SHARE: f64 = 0.2;
/// \[NEW\] Share of the flames a long-continuing-current flash lights that become a spreading fire; the rest
/// burn out in the struck tree or a patch of duff, or are put out by the rain of the same storm (DECISIONS 65).
/// Calibrated: about 4e-5 spreading fires (4 ha or more) per ground flash (contiguous US: about 25 million
/// ground flashes and 10 000 lightning fires a year, a tenth of which reach 4 ha), a mean Schroeder ignition
/// probability of 0.07 in the thunder hours, 4e-5 / (0.2 x 0.07) = 0.003 \[unverified\].
pub const LCC_SPREAD_SHARE: f64 = 0.003;
/// Ground flash density per thunder hour, flashes/km2 (MacGorman et al. 1984; IEEE Std 1410, linearised
/// per thunder hour, s10 9.4 calibration) [unverified].
pub const FLASH_PER_THUNDER_HOUR: f64 = 0.054;
/// \[NEW\] Lightning collection area of one modelled building, km2 (s10 9.4 calibration): IEC 62305-2
/// Annex A, A_d = L·W + 6H(L + W) + 9πH² for a 10 x 7 m house 4 m high (~930 m2), times the
/// location factor C_d = 0.5 of a structure among others of the same height \[unverified\].
/// The roof-strike roll of each thunder hour (at most one strike an hour) uses the disc passed as
/// `settle_km` (in we-sim and we-links the footprint of the simulated residents, DECISIONS 29); a
/// strike lands on one given modelled building with probability
/// min(ROOF_COLLECT_KM2 / disc, 1 / buildings), the rest fall on unmodelled roofs.
pub const ROOF_COLLECT_KM2: f64 = 4.65e-4;
/// Share of people struck by lightning who die (~90 % survive, Holle et al.).
pub const STRIKE_DEATH: f64 = 0.1;
/// mph to m/s.
pub const MPH: f64 = 0.44704;
/// EF-scale (rev. 2006, TTU WSEC) FR12 one/two family house damage thresholds, 3-s gust mph:
/// 65 -> 1, 122 -> 2 (roof sections), 132 -> 3 (exterior walls), 152 -> 4 (most walls).
pub const WIND_DAMAGE_MPH: [(f64, u8); 4] = [(65.0, 1), (122.0, 2), (132.0, 3), (152.0, 4)];
/// Bankfull flood ramp of fast floods: rise >= 0.5 m/h and depth >= 2.1 m (Jonkman et al. 2008, Nat.
/// Hazards 46:353, eq 16-17).
pub const FAST_RISE_M_H: f64 = 0.5;
pub const FAST_DEPTH_M: f64 = 2.1;
/// Crop yield response factor of grain (Doorenbos & Kassam 1979, FAO-33).
pub const KY_GRAIN: f64 = 1.05;

/// Time lag of a dead-fuel class, hours (Deeming et al. 1977, GTR INT-39).
pub fn time_lag_h(f: Fuel) -> f64 {
    match f {
        Fuel::Grass | Fuel::Brush => 1.0,
        Fuel::Litter => 10.0,
        Fuel::Timber => 100.0,
    }
}

/// One hour of dead-fuel moisture response: target 35 % with rain, else EMC (Simard 1968);
/// m + (target - m)(1 - exp(-1/TL)).
pub fn step_fuel(m: f64, air_c: f64, rh_pct: f64, rain_mm: f64, f: Fuel) -> f64 {
    let target = if rain_mm > 0.0 {
        M_SAT
    } else {
        emc_pct(air_c, rh_pct)
    };
    m + (target - m) * (1.0 - exp(-1.0 / time_lag_h(f)))
}

/// Head-fire spread rate with no fuel = 0 (s10 3.5 `fire_danger`).
pub fn fire_danger(fuel: Option<Fuel>, m: f64, wind_ms: f64) -> f64 {
    match fuel {
        Some(f) => ros_m_s(f, m, wind_ms, 1.0, false),
        None => 0.0,
    }
}

/// Ground flashes per km2 for `th` thunder hours: 0.054 max(0, TH) (default) or the [NEW] power form
/// 0.054 TH^exponent (s10 9.4).
pub fn flashes_per_km2(th: f64, exponent: Option<f64>) -> f64 {
    match exponent {
        Some(e) => FLASH_PER_THUNDER_HOUR * powf(th.max(0.0), e),
        None => FLASH_PER_THUNDER_HOUR * th.max(0.0),
    }
}
/// Lightning ignition probability of a fuel bed: LCC share x flame ignition.
pub fn lightning_ignition_p(fuel: Option<Fuel>, m: f64, air_c: f64) -> f64 {
    match fuel {
        Some(f) => LCC_SHARE * ignition_probability(air_c, m, IgnitionTool::Flame, f),
        None => 0.0,
    }
}
/// \[NEW\] Probability that a ground flash starts a fire that spreads (DECISIONS 65): a long continuing current
/// (`lightning_ignition_p`) x the Schroeder probability that the fuel takes a brand x `LCC_SPREAD_SHARE`.
pub fn lightning_fire_p(fuel: Fuel, m: f64, air_c: f64) -> f64 {
    lightning_ignition_p(Some(fuel), m, air_c)
        * ignition_probability(air_c, m, IgnitionTool::Ember, fuel)
        * LCC_SPREAD_SHARE
}
/// \[NEW\] Height the smoke of a fire of `burn_kg_s` rises to, m: final rise of a buoyant plume in neutral air
/// (Briggs 1971 in Hanna, Briggs & Hosker 1982): F = g Q_c / (pi c_p rho T) = g Q_c / (pi (c_p/R) p), m4/s3,
/// with the convective heat Q_c in W, the gravity `g` m/s2, the pressure p and c_p/R of the air (`cp_over_r`);
/// 8.8e-6 Q_c on the Earth. Without air nothing rises; 21.425 F^0.75 / u below F = 55, 38.71 F^0.6 / u from there on, wind at least 1 m/s.
pub fn smoke_rise_m(
    burn_kg_s: f64,
    moisture_pct: f64,
    wind_ms: f64,
    g: f64,
    pressure_hpa: f64,
    cp_over_r: f64,
) -> f64 {
    if !(pressure_hpa > 0.0) || !(cp_over_r > 0.0) {
        return 0.0;
    }
    let q_c = burn_kg_s.max(0.0) * wood_ncv_dry_j_kg(moisture_pct) * (1.0 - RADIATIVE_FRACTION);
    let f = g * q_c / (PI * cp_over_r * pressure_hpa * 100.0);
    let u = wind_ms.max(1.0);
    if f < 55.0 {
        21.425 * powf(f, 0.75) / u
    } else {
        38.71 * powf(f, 0.6) / u
    }
}
/// Strike attraction radius, m (Eriksson 1987, median 30 kA): 0.84 30^0.74 max(0.5, h)^0.6.
pub fn strike_radius_m(height_m: f64) -> f64 {
    0.84 * powf(30.0, 0.74) * powf(height_m.max(0.5), 0.6)
}
/// Strike attraction area, km2.
pub fn strike_area_km2(height_m: f64) -> f64 {
    let r = strike_radius_m(height_m);
    PI * r * r / 1e6
}
/// Fire ellipse length/breadth (Anderson 1983, GTR INT-305): u = wind WAF mph;
/// max(1, 0.936 e^(0.2566 u) + 0.461 e^(-0.1548 u) - 0.397).
pub fn length_breadth(wind_ms: f64, fuel: Fuel) -> f64 {
    let u = wind_ms.max(0.0) * fuel.model().waf * 2.23694;
    (0.936 * exp(0.2566 * u) + 0.461 * exp(-0.1548 * u) - 0.397).max(1.0)
}
/// Mass burn rate of a fire front, kg/s: ros front load (kg/m2 of dry fuel on the ground).
pub fn fire_burn_kg_s(ros: f64, front_m: f64, load: f64) -> f64 {
    ros.max(0.0) * front_m.max(0.0) * load.max(0.0)
}
/// Air density the wind damage curves were measured in, kg/m3 (Earth, sea level, 15 C). Reference only:
/// [`equal_pressure_gust`] brings the wind of another air to it.
pub const WIND_REF_RHO: f64 = 1.225;
/// Density of dry air, kg/m3: p / (R_dry T); 0 without air.
pub fn air_density(pressure_hpa: f64, temp_c: f64, r_dry: f64) -> f64 {
    let t = temp_c + we_core::units::ZERO_CELSIUS_K;
    if !(pressure_hpa > 0.0) || !(t > 0.0) || !(r_dry > 0.0) {
        return 0.0;
    }
    pressure_hpa * 100.0 / (r_dry * t)
}
/// The gust in air of [`WIND_REF_RHO`] that presses as hard as `gust_ms` in air of density `rho`, m/s:
/// gust sqrt(rho/1.225). [`wind_damage`], [`tree_down_share`] and [`wind_fragility`] take this one.
pub fn equal_pressure_gust(gust_ms: f64, rho: f64) -> f64 {
    gust_ms * sqrt(rho.max(0.0) / WIND_REF_RHO)
}
/// House damage level 0..4 of a 3-s gust, m/s, at the reference density ([`equal_pressure_gust`]).
pub fn wind_damage(gust_ms: f64) -> u8 {
    let mut lvl = 0;
    for (mph, l) in WIND_DAMAGE_MPH {
        if gust_ms >= mph * MPH {
            lvl = l;
        }
    }
    lvl
}

/// Tree damage profile (s10 9.2).
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TreeProfile {
    /// Python constants: ramp 74 -> 110 mph for every forest.
    Legacy,
    /// [NEW] EF-scale DOD 27 hardwood (60/74/94/107/143 mph): ramp from large branches (74) to trunks
    /// snapped (107).
    Hardwood,
    /// [NEW] EF-scale DOD 28 softwood (60/75/87/104/131 mph): ramp 75 -> 104.
    Softwood,
}

impl TreeProfile {
    /// (start, full) of the ramp, m/s.
    pub fn ramp_ms(self) -> (f64, f64) {
        match self {
            // Exact mph conversions as in the Python reference (74 and 110 mph); the spec's
            // 33.08 / 49.17 m/s are these values rounded.
            TreeProfile::Legacy => (74.0 * MPH, 110.0 * MPH),
            TreeProfile::Hardwood => (74.0 * MPH, 107.0 * MPH),
            TreeProfile::Softwood => (75.0 * MPH, 104.0 * MPH),
        }
    }
}

/// Share of trees down at a gust of the reference density ([`equal_pressure_gust`]):
/// clamp((g - start)/(full - start), 0, 1).
pub fn tree_down_share(gust_ms: f64, profile: TreeProfile) -> f64 {
    let (a, b) = profile.ramp_ms();
    ((gust_ms - a) / (b - a)).clamp(0.0, 1.0)
}

/// [NEW] Lognormal wind fragility Phi(ln(g/median)/beta) of a building (s10 9.8). The curve of each
/// class is `local::BuildingClass::wind_curve`; the gust is that of the reference density ([`equal_pressure_gust`]).
pub fn wind_fragility(gust_ms: f64, median_ms: f64, beta: f64) -> f64 {
    if !(gust_ms > 0.0) {
        return 0.0;
    }
    norm_cdf(ln(gust_ms / median_ms) / beta)
}
/// Python wind collapse shares {level 3: 0.5, level 4: 1.0}.
pub fn wind_collapse_legacy(level: u8) -> f64 {
    match level {
        3 => 0.5,
        l if l >= 4 => 1.0,
        _ => 0.0,
    }
}

/// River stage of a water input over 3 days: m = max(P, 1)/year_days; bank = 3 m ratio; returns
/// (input3 / bank, ratio). `year_days` counts the days of that input in the year of `precip_yr_mm`; the
/// ratio is that of the planet's channel law.
pub fn flood_stage(
    input3_mm: f64,
    precip_yr_mm: f64,
    year_days: f64,
    law: &ChannelLaw,
) -> (f64, f64) {
    let m = precip_yr_mm.max(1.0) / year_days;
    let ratio = law.ratio;
    let bank = 3.0 * m * ratio;
    (input3_mm / bank, ratio)
}
/// Depth above bankfull of a river at a stage: depth(q_bf stage) - depth(q_bf); 0 at stage <= 1.
pub fn overbank_depth_m(q_mean: Option<f64>, stage: f64, ratio: f64, law: &ChannelLaw) -> f64 {
    let Some(q) = q_mean else { return 0.0 };
    if !(stage > 1.0) || !(q > 0.0) {
        return 0.0;
    }
    let qbf = q * ratio;
    law.geometry(qbf * stage).depth_m - law.geometry(qbf).depth_m
}
/// Flow speed at a discharge, m/s: v_bf (q/q_bf)^0.34 (at-a-station exponent, Leopold & Maddock 1953).
pub fn river_speed_ms(q: f64, q_bf: f64, law: &ChannelLaw) -> f64 {
    if !(q > 0.0) || !(q_bf > 0.0) {
        return 0.0;
    }
    let g = law.geometry(q_bf);
    if !(g.width_m * g.depth_m > 0.0) {
        return 0.0;
    }
    q_bf / (g.width_m * g.depth_m) * powf(q / q_bf, we_planet::channel::STATION_SPEED_EXP)
}
/// Fast flood (Jonkman et al. 2008): rise >= 0.5 m/h and depth >= 2.1 m.
pub fn flood_fast(rise_m_h: f64, depth_m: f64) -> bool {
    rise_m_h >= FAST_RISE_M_H && depth_m >= FAST_DEPTH_M
}
/// Drowning share at a flood depth (Jonkman et al. 2008): Phi((ln h - mu)/sigma), fast (1.46, 0.28),
/// slow (7.60, 2.75); 0 for h <= 0.
pub fn drown_share(depth_m: f64, fast: bool) -> f64 {
    if !(depth_m > 0.0) {
        return 0.0;
    }
    let (mu, s) = if fast { (1.46, 0.28) } else { (7.60, 2.75) };
    norm_cdf((ln(depth_m) - mu) / s)
}
/// Flood depth profile over the day's hours (no routing, upper bound): running total from the two
/// previous days, one value per hour boundary (n_h + 1 values).
pub fn flood_depths(
    q: Option<f64>,
    in_prev: f64,
    inputs: &[f64],
    precip_yr_mm: f64,
    above_m: f64,
    year_days: f64,
    law: &ChannelLaw,
) -> Vec<f64> {
    let mut total = in_prev;
    let mut out = Vec::with_capacity(inputs.len() + 1);
    for w in std::iter::once(0.0).chain(inputs.iter().copied()) {
        total += w;
        let (stage, ratio) = flood_stage(total, precip_yr_mm, year_days, law);
        out.push((overbank_depth_m(q, stage, ratio, law) - above_m).max(0.0));
    }
    out
}
/// Largest adjacent increment of a depth profile (0 if none).
pub fn max_rise(depths: &[f64]) -> f64 {
    depths.windows(2).map(|w| w[1] - w[0]).fold(0.0, f64::max)
}
/// [NEW] (s10 9.5) Linear-reservoir routing of hourly inputs with lag k hours: out_i = out_{i-1} +
/// (in_i - out_{i-1}) (1 - exp(-1/k)). Total volume is conserved over a long enough tail.
pub fn route_linear(inputs: &[f64], lag_h: f64, carry: f64) -> (Vec<f64>, f64) {
    let a = if lag_h > 0.0 {
        1.0 - exp(-1.0 / lag_h)
    } else {
        1.0
    };
    let mut store = carry;
    let mut out = Vec::with_capacity(inputs.len());
    for &w in inputs {
        store += w;
        let q = store * a;
        store -= q;
        out.push(q);
    }
    (out, store)
}
/// Grain yield loss of a lack of rain (Doorenbos & Kassam 1979; Ky 1.05). The crop lacks only what falls short of
/// its need: rain above `need_mm` was no use to it, so losing that costs nothing. Where the usual rain is under the
/// need, the crops are those of the usual rain. All three for the same span, mm.
pub fn crop_loss(precip_mm: f64, norm_mm: f64, need_mm: f64) -> f64 {
    let base = norm_mm.min(need_mm);
    if !(base > 0.0) {
        return 0.0;
    }
    (KY_GRAIN * (1.0 - precip_mm / base).clamp(0.0, 1.0)).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next_down(x: f64) -> f64 {
        f64::from_bits(x.to_bits() - 1)
    }

    #[test]
    fn fuel_moisture() {
        assert!(emc_pct(30.0, 15.0) < emc_pct(15.0, 90.0));
        assert!(step_fuel(30.0, 35.0, 10.0, 0.0, Fuel::Grass) < 30.0);
        assert!(step_fuel(5.0, 20.0, 50.0, 2.0, Fuel::Grass) > 5.0);
    }

    #[test]
    fn fire() {
        assert_eq!(fire_danger(Some(Fuel::Grass), 13.0, 10.0), 0.0);
        assert!(
            fire_danger(Some(Fuel::Grass), 4.0, 10.0) > fire_danger(Some(Fuel::Grass), 4.0, 0.0)
        );
        assert_eq!(lightning_ignition_p(Some(Fuel::Grass), 40.0, 30.0), 0.0);
        assert_eq!(lightning_ignition_p(None, 4.0, 30.0), 0.0);
        // Few flashes on dry litter start a spreading fire, none on wet litter.
        let dry = lightning_fire_p(Fuel::Litter, 8.0, 25.0);
        assert!((1e-5..1e-3).contains(&dry), "{dry}");
        assert!(lightning_fire_p(Fuel::Litter, 16.0, 25.0) < dry);
        assert_eq!(lightning_fire_p(Fuel::Litter, 30.0, 25.0), 0.0);
    }

    #[test]
    fn smoke_rises_with_the_heat_and_leans_in_the_wind() {
        let rise =
            |burn: f64, wind: f64| smoke_rise_m(burn, 8.0, wind, we_core::units::G0, 1013.25, 3.5);
        assert_eq!(rise(0.0, 3.0), 0.0);
        let campfire = rise(0.002, 3.0);
        assert!((1.0..30.0).contains(&campfire), "{campfire} m");
        let front = rise(500.0, 3.0);
        assert!(front > 1000.0, "{front} m");
        assert!(rise(500.0, 6.0) < front);
        // the same fire: a sixteenth of the pressure gives 8 times the rise (F^0.75), a weaker gravity less
        let at = |g: f64, p: f64| smoke_rise_m(0.002, 8.0, 3.0, g, p, 3.5);
        assert!((at(we_core::units::G0, 1013.25 / 16.0) / campfire - 8.0).abs() < 1e-9);
        assert!(at(3.71, 1013.25) < campfire);
        assert_eq!(at(1.62, 0.0), 0.0);
    }

    #[test]
    fn a_gust_presses_with_the_density_of_the_air() {
        let rho = air_density(1013.25, 15.0, 287.05);
        assert!((rho - WIND_REF_RHO).abs() < 1e-4, "{rho}");
        assert_eq!(equal_pressure_gust(40.0, WIND_REF_RHO), 40.0);
        assert!((equal_pressure_gust(40.0, 4.0 * WIND_REF_RHO) - 80.0).abs() < 1e-12);
        // 70 m/s razes a house on the Earth and nothing in the air of Mars
        let mars = equal_pressure_gust(70.0, air_density(6.0, -60.0, 188.9));
        assert_eq!((wind_damage(70.0), wind_damage(mars)), (4, 0));
        assert_eq!(air_density(0.0, 15.0, 287.05), 0.0);
    }

    #[test]
    fn flood() {
        let yd = 365.25;
        let law = &ChannelLaw::earth();
        assert_eq!(flood_stage(0.0, 600.0, yd, law).0, 0.0);
        let r = we_planet::bankfull_ratio(yd);
        let s = flood_stage(3.0 * 600.0 / yd * r, 600.0, yd, law).0;
        assert!((s - 1.0).abs() < 1e-6);
        assert_eq!(overbank_depth_m(Some(50.0), 0.9, r, law), 0.0);
        assert!(overbank_depth_m(Some(50.0), 2.0, r, law) > 0.0);
        assert!(drown_share(0.5, true) < drown_share(4.0, true));
        assert!(drown_share(3.0, false) < drown_share(3.0, true));
        for q in [0.5, 50.0, 2000.0] {
            for st in [1.001, 2.0, 5.0] {
                let d = overbank_depth_m(Some(q), st, r, law);
                let e = law.geometry(q * r * st).depth_m - law.geometry(q * r).depth_m;
                assert!((d - e).abs() < 1e-12);
            }
            assert_eq!(overbank_depth_m(Some(q), 1.0, r, law), 0.0);
        }
        assert_eq!(overbank_depth_m(None, 3.0, r, law), 0.0);
        let g = law.geometry(80.0);
        assert!((river_speed_ms(80.0, 80.0, law) - 80.0 / (g.width_m * g.depth_m)).abs() < 1e-12);
        let ratio = river_speed_ms(160.0, 80.0, law) / river_speed_ms(80.0, 80.0, law);
        assert!((ratio - powf(2.0, 0.34)).abs() < 1e-9);
        assert_eq!(river_speed_ms(0.0, 80.0, law), 0.0);
        assert!((0.26 + 0.40 + we_planet::channel::STATION_SPEED_EXP - 1.0).abs() < 1e-15);
        // a year of 60 days: a lower bank in the same rain, a wider and slower channel of its own
        let short = &ChannelLaw::for_year(60.0);
        assert!(flood_stage(50.0, 600.0, yd, short).0 > flood_stage(50.0, 600.0, yd, law).0);
        assert!(river_speed_ms(80.0, 80.0, short) < river_speed_ms(80.0, 80.0, law));
        assert!(
            overbank_depth_m(Some(50.0), 2.0, short.ratio, short)
                < overbank_depth_m(Some(50.0), 2.0, r, law)
        );
    }

    #[test]
    fn fast_bounds() {
        assert!(flood_fast(0.5, 2.1));
        assert!(!flood_fast(next_down(0.5), 2.1));
        assert!(!flood_fast(0.5, next_down(2.1)));
    }

    #[test]
    fn wind() {
        assert_eq!(wind_damage(10.0), 0);
        assert_eq!(wind_damage(70.0), 4);
        assert_eq!(tree_down_share(10.0, TreeProfile::Legacy), 0.0);
        assert_eq!(tree_down_share(60.0, TreeProfile::Legacy), 1.0);
        let mut prev = 0;
        for (mph, l) in WIND_DAMAGE_MPH {
            let lim = mph * MPH;
            assert_eq!(wind_damage(next_down(lim)), prev);
            assert_eq!(wind_damage(lim), l);
            prev = l;
        }
        assert_eq!(wind_damage(97.0 * MPH), 1);
        // the light-timber curve: half the houses at the EF level-3 threshold, nearly all at level 4
        let (median, beta) = crate::local::BuildingClass::Timber.wind_curve();
        assert!((wind_fragility(132.0 * MPH, median, beta) - 0.5).abs() < 1e-12);
        assert!(wind_fragility(152.0 * MPH, median, beta) > 0.95);
    }

    #[test]
    fn routing_conserves() {
        let (out, carry) = route_linear(&[10.0, 0.0, 0.0, 0.0], 2.0, 0.0);
        let tot: f64 = out.iter().sum::<f64>() + carry;
        assert!((tot - 10.0).abs() < 1e-12);
        assert!(out[0] < 10.0);
    }

    #[test]
    fn crops() {
        assert_eq!(crop_loss(100.0, 0.0, f64::INFINITY), 0.0);
        assert!(crop_loss(20.0, 100.0, f64::INFINITY) > 0.8);
        assert_eq!(crop_loss(200.0, 100.0, f64::INFINITY), 0.0);
        assert_eq!(crop_loss(567.0, 900.0, 400.0), 0.0);
    }
}
