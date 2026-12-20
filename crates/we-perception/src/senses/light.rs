//! Sight physics (s08 3.10: light.py, tables.py, core._sight): acuity vs illuminance, Johnson
//! criteria, forest occlusion, smoke and weather contrast, point lights, the water edge.

use serde::{Deserialize, Serialize};
use we_contracts::perception::Pos3;
use we_contracts::scales::SightLevel;
use we_core::math;

/// At or below this illuminance nothing is seen, lx. \[unverified; Hecht, Shlaer & Pirenne 1942 to be checked\]
pub const MIN_LUX: f64 = 0.0005;
/// Minimum angle of resolution (arcmin) vs illuminance (lx), interpolated in log10(lux), clamped.
/// Shlaer S. (1937) J Gen Physiol 21:165; scotopic ~10' and worse (Hecht 1928; Kalloniatis & Luu, Webvision).
pub const ACUITY_BY_LUX: [(f64, f64); 7] = [(0.0005, 30.0), (0.001, 20.0), (0.01, 10.0), (0.1, 5.0), (1.0, 2.5), (10.0, 1.3), (100.0, 1.0)];
/// Colours need about 1-3 lx (mesopic limit, Webvision).
pub const COLOR_LUX: f64 = 3.0;
/// Johnson criteria (Johnson 1958): thresholds across the critical size.
pub const N_MOTION: f64 = 1.0;
pub const N_SILHOUETTE: f64 = 2.0;
pub const N_FIGURE: f64 = 8.0;
/// Face: 16 thresholds across 0.15 m (Costen, Parker & Craw 1996, Percept Psychophys 58:602).
pub const N_FACE: f64 = 16.0;
pub const FACE_W_M: f64 = 0.15;
/// Detail: 5 mm needing 2 thresholds \[REG\].
pub const DETAIL_M: f64 = 0.005;
pub const N_DETAIL: f64 = 2.0;
/// Forest free-path multiples (Poisson free path; q = e^-1, e^-2) \[q unverified\].
pub const FOREST_DETAIL_L: f64 = 1.0;
pub const FOREST_HIDE_L: f64 = 2.0;
/// Specific extinction of smoke, m2/g (Mulholland & Croarkin 2000, Fire Mater 24:227) \[unverified\].
pub const SMOKE_EXTINCTION_M2_G: f64 = we_contracts::perception::SMOKE_EXTINCTION_M2_G;
/// Underwater sight edge, m \[unverified; y = 4.8/c, Zaneveld & Pegau 2003; 10 m <=> c = 0.48 /m\].
pub const WATER_SIGHT_M: f64 = 10.0;
/// Fallback scene light, lx: day; end of civil twilight (Schlyter; IES Lighting Handbook); night \[REG\].
pub const LUX_DAY: f64 = 10_000.0;
pub const LUX_TWILIGHT: f64 = 3.4;
pub const LUX_NIGHT_DEFAULT: f64 = 0.05;
/// Lit streets, lx (EN 13201-2 class P, 2-15 lx).
pub const LUX_STREET: f64 = 10.0;
/// Starlight, lx (sky_light.STARLIGHT_LUX).
pub const STARLIGHT_LUX: f64 = 0.001;
/// Koschmieder constant for 2 % contrast threshold: V = 3.912 / beta.
pub const KOSCHMIEDER: f64 = 3.912;

/// Visual angle of a size at a distance, arcmin.
pub fn visual_angle_arcmin(size_m: f64, d_m: f64) -> f64 {
    2.0 * math::atan(size_m / (2.0 * d_m.max(1e-6))) / (math::PI / 10_800.0)
}

/// Check modifier of light-dependent skills: 0 at >= 100 lx, -60 at 0, 15 log10(lux/100) between.
pub fn light_modifier(lux: f64) -> f64 {
    if lux >= 100.0 {
        0.0
    } else if lux <= 0.0 {
        -60.0
    } else {
        (15.0 * math::log10(lux / 100.0)).max(-60.0)
    }
}

/// Minimum angle of resolution, arcmin; None when nothing can be seen.
pub fn acuity(lux: f64, sight: f64, contrast: f64) -> Option<f64> {
    if !(sight > 0.0) || !(contrast > 0.0) || !(lux > MIN_LUX) {
        return None;
    }
    let xs: Vec<f64> = ACUITY_BY_LUX.iter().map(|p| math::log10(p.0)).collect();
    let ys: Vec<f64> = ACUITY_BY_LUX.iter().map(|p| p.1).collect();
    Some(math::interp_linear(&xs, &ys, math::log10(lux)) / (sight * contrast.min(1.0)))
}

/// Johnson-criteria sight level of a target (s08 3.10 `sight_level`).
#[allow(clippy::too_many_arguments)]
pub fn sight_level(d: f64, size: f64, lux: f64, contrast: f64, sight: f64, moving: bool, has_face: bool) -> SightLevel {
    let Some(mar) = acuity(lux, sight, contrast) else { return SightLevel::None };
    if !(size > 0.0) {
        return SightLevel::None;
    }
    let n = visual_angle_arcmin(size, d) / mar;
    if n < N_MOTION {
        return SightLevel::None;
    }
    if n < N_SILHOUETTE {
        return if moving { SightLevel::Motion } else { SightLevel::None };
    }
    if n < N_FIGURE {
        return SightLevel::Silhouette;
    }
    let detail = visual_angle_arcmin(DETAIL_M, d) / mar >= N_DETAIL;
    if has_face {
        if visual_angle_arcmin(FACE_W_M, d) / mar < N_FACE {
            SightLevel::Figure
        } else if detail {
            SightLevel::Detail
        } else {
            SightLevel::Face
        }
    } else if detail {
        SightLevel::Detail
    } else {
        SightLevel::Figure
    }
}

/// Angular size in thresholds (attention strength); 0 if not visible.
pub fn sight_strength(d: f64, size: f64, lux: f64, contrast: f64, sight: f64) -> f64 {
    acuity(lux, sight, contrast).map_or(0.0, |mar| visual_angle_arcmin(size, d) / mar)
}

/// Distance at which `size` spans `n` thresholds of `mar`.
pub fn range_for(n: f64, size: f64, mar: f64) -> f64 {
    size / (2.0 * math::tan(n * mar * math::PI / 10_800.0 / 2.0))
}

/// Ranges of the sight levels for a target.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ranges {
    pub silhouette: f64,
    pub figure: f64,
    pub face: f64,
    pub detail: f64,
    /// = figure if lux >= 3 lx, else 0.
    pub color: f64,
}

/// Level ranges at a light level (size 1.7 m for a person). Lux 10 000 -> 2922 / 730.5 / 32.2 / 8.59 m.
pub fn ranges(lux: f64, sight: f64, size: f64) -> Ranges {
    match acuity(lux, sight, 1.0) {
        None => Ranges { silhouette: 0.0, figure: 0.0, face: 0.0, detail: 0.0, color: 0.0 },
        Some(mar) => {
            let figure = range_for(N_FIGURE, size, mar);
            Ranges {
                silhouette: range_for(N_SILHOUETTE, size, mar),
                figure,
                face: range_for(N_FACE, FACE_W_M, mar),
                detail: range_for(N_DETAIL, DETAIL_M, mar),
                color: if lux >= COLOR_LUX { figure } else { 0.0 },
            }
        }
    }
}

/// Forest occlusion: beyond 2 L hidden; beyond L only motion of a moving target. Size and strength
/// are not reduced.
pub fn forest_level(level: SightLevel, d: f64, path_m: Option<f64>, moving: bool) -> SightLevel {
    let Some(l) = path_m.filter(|l| *l > 0.0) else { return level };
    if level == SightLevel::None {
        return level;
    }
    let r = d / l;
    if r > FOREST_HIDE_L {
        return SightLevel::None;
    }
    if r > FOREST_DETAIL_L && level > SightLevel::Motion {
        return if moving { SightLevel::Motion } else { SightLevel::None };
    }
    level
}

/// Koschmieder smoke contrast exp(-k c d); below the smallest positive float it is 0 (invisible).
pub fn smoke_contrast(c_g_m3: f64, d: f64) -> f64 {
    if !(c_g_m3 > 0.0) {
        return 1.0;
    }
    let x = math::exp(-SMOKE_EXTINCTION_M2_G * c_g_m3 * d.max(0.0));
    if x < f64::MIN_POSITIVE {
        0.0
    } else {
        x
    }
}

/// \[NEW\] (s08 8.7) Meteorological visibility of precipitation, m: extinction
/// beta = 0.21 R^0.74 /km for rain R mm/h and 1.3 S^0.7 /km for snow S mm/h water equivalent;
/// V = 3.912 / beta. None when neither falls. \[unverified\]
pub fn precip_visibility_m(rain_mm_h: Option<f64>, snow_mm_h: Option<f64>) -> Option<f64> {
    let rain = rain_mm_h.filter(|r| *r > 0.0).map_or(0.0, |r| 0.21 * math::powf(r, 0.74));
    let snow = snow_mm_h.filter(|s| *s > 0.0).map_or(0.0, |s| 1.3 * math::powf(s, 0.7));
    let beta_km = rain + snow;
    (beta_km > 0.0).then(|| KOSCHMIEDER / beta_km * 1000.0)
}

/// \[NEW\] (s08 8.7) Two visibilities in series: extinctions add, 1/V = 1/V1 + 1/V2.
/// None when both are None (clear air); non-positive or non-finite inputs count as clear.
pub fn combine_visibility(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    let inv = |v: Option<f64>| v.filter(|x| x.is_finite() && *x > 0.0).map_or(0.0, |x| 1.0 / x);
    let s = inv(a) + inv(b);
    (s > 0.0).then(|| 1.0 / s)
}

/// \[NEW\] (s08 8.7) Named grades of fog and haze, by the upper bound of the international
/// visibility code (WMO-No. 8 / the old international visibility scale): dense fog < 50 m,
/// thick 200 m, moderate 500 m, light (mist) 1 km, thin 2 km, haze 4 km. \[unverified\]
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Haze {
    DenseFog,
    ThickFog,
    ModerateFog,
    LightFog,
    ThinFog,
    Haze,
}

impl Haze {
    /// Meteorological visibility of the grade, m. \[unverified\]
    pub fn visibility_m(self) -> f64 {
        match self {
            Haze::DenseFog => 50.0,
            Haze::ThickFog => 200.0,
            Haze::ModerateFog => 500.0,
            Haze::LightFog => 1_000.0,
            Haze::ThinFog => 2_000.0,
            Haze::Haze => 4_000.0,
        }
    }
    /// The grade of a visibility (the worst grade whose bound it does not exceed); None above 4 km.
    pub fn of(visibility_m: f64) -> Option<Haze> {
        [Haze::DenseFog, Haze::ThickFog, Haze::ModerateFog, Haze::LightFog, Haze::ThinFog, Haze::Haze].into_iter().find(|h| visibility_m <= h.visibility_m())
    }
}

/// \[NEW\] (s08 8.7) Contrast left after a distance in air of meteorological visibility V:
/// exp(-3.912 d / V).
pub fn visibility_contrast(d: f64, visibility_m: Option<f64>) -> f64 {
    match visibility_m.filter(|v| *v > 0.0) {
        None => 1.0,
        Some(v) => math::exp(-KOSCHMIEDER * d.max(0.0) / v),
    }
}

/// Illuminance at a point: ambient plus inverse-square point lights (cd / max(0.5, r)^2).
pub fn lux_at(pos: Pos3, base: f64, lights: &[(Pos3, f64)]) -> f64 {
    let mut s = base.max(0.0);
    for (p, cd) in lights {
        let r = pos.dist(*p).max(0.5);
        s += cd.max(0.0) / (r * r);
    }
    s
}

/// Day phase of the fallback scene light.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DayPhase {
    Day,
    Twilight,
    Night,
}

/// A given lux wins over the phase word (0.0 included); lit places get at least 10 lx.
pub fn phase_lux(phase: DayPhase, lit: bool, lux: Option<f64>) -> f64 {
    let base = lux.unwrap_or(match phase {
        DayPhase::Day => LUX_DAY,
        DayPhase::Twilight => LUX_TWILIGHT,
        DayPhase::Night => LUX_NIGHT_DEFAULT,
    });
    if lit {
        base.max(LUX_STREET)
    } else {
        base
    }
}

/// Inputs of `detect_range_m` beyond light and level.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DetectTarget {
    pub size_m: f64,
    pub contrast: f64,
    pub moving: bool,
    pub has_face: bool,
    pub path_m: Option<f64>,
}

impl Default for DetectTarget {
    fn default() -> Self {
        DetectTarget { size_m: we_contracts::perception::DEFAULT_SOURCE_SIZE_M, contrast: 1.0, moving: false, has_face: true, path_m: None }
    }
}

/// Largest distance at which the target is still perceived at `level` or better (60 bisection steps).
pub fn detect_range_m(lux: f64, level: SightLevel, sight: f64, t: &DetectTarget) -> f64 {
    let Some(mar) = acuity(lux, sight, t.contrast) else { return 0.0 };
    let hi = range_for(N_MOTION, t.size_m, mar);
    if !(hi > 0.0) {
        return 0.0;
    }
    let ok = |d: f64| forest_level(sight_level(d, t.size_m, lux, t.contrast, sight, t.moving, t.has_face), d, t.path_m, t.moving) >= level;
    if ok(hi) {
        return hi;
    }
    let (mut lo, mut up) = (0.0, hi);
    for _ in 0..60 {
        let mid = 0.5 * (lo + up);
        if ok(mid) {
            lo = mid;
        } else {
            up = mid;
        }
    }
    lo
}

/// Size of a gesture (GESTURE_SIZE_M).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GestureSize {
    /// Whole arm, 0.7 m.
    Big,
    /// 0.2 m.
    Hand,
    /// 0.05 m.
    Finger,
}

impl GestureSize {
    pub fn metres(self) -> f64 {
        match self {
            GestureSize::Big => 0.7,
            GestureSize::Hand => 0.2,
            GestureSize::Finger => 0.05,
        }
    }
}

/// Gesture seen when not blocked, inside the cone and at Figure or Detail as a moving faceless object.
pub fn gesture_seen(d: f64, size: GestureSize, lux: f64, sight: f64, blocked: bool, in_cone: bool) -> bool {
    gesture_seen_in(d, size, lux, 1.0, sight, blocked, in_cone)
}

/// `gesture_seen` through smoke, fog or haze: `contrast` is the same factor the core sight percept
/// uses (smoke x visibility); `lux` is the scene light at the gesture already times the observer's
/// `lux_factor`.
pub fn gesture_seen_in(d: f64, size: GestureSize, lux: f64, contrast: f64, sight: f64, blocked: bool, in_cone: bool) -> bool {
    if blocked || !in_cone {
        return false;
    }
    matches!(sight_level(d, size.metres(), lux, contrast, sight, true, false), SightLevel::Figure | SightLevel::Detail)
}
