//! [NEW] weather extensions of p4 8: precipitation type and visibility, a language-free percept for
//! agents, an honest in-world forecast (the oracle never leaks), overlays that let the world change the
//! weather without touching the base function, and a replayable weather event scanner.

use crate::error::{fin, invalid, SkyError, SkyResult};
use crate::weather::engine::{HourWeather, PrecipKind, WeatherEngine, WeatherPoint};
use crate::weather::storms::{StormId, StormKind};
use serde::{Deserialize, Serialize};
use we_core::geo::GeoPoint;
use we_core::math;
use we_core::rng::{Domain, F64Bits};

/// RNG domain of forecast errors.
pub const FORECAST_DOMAIN: Domain = Domain("sky.weather.forecast");

/// Snow share of an hour's precipitation from which the hour is snow (`precip_kind`).
pub const SNOW_KIND_SHARE: f64 = 0.9;

/// Precipitation type from amount (mm/h), snow fraction, air and wet-bulb temperatures (C); `conv_share` is
/// the share of the hour's rain that falls from showers.
/// Freezing rain: mostly liquid with Tc <= 0; hail: thunder, Tw in [-5, 15], rate > 5 mm/h.
pub fn precip_kind(
    pr: f64,
    snow_fraction: f64,
    tc: f64,
    tw: f64,
    thunder: bool,
    conv_share: f64,
) -> PrecipKind {
    if pr <= 0.0 {
        return PrecipKind::None;
    }
    if thunder && (-5.0..=15.0).contains(&tw) && pr > 5.0 {
        return PrecipKind::Hail;
    }
    if snow_fraction >= SNOW_KIND_SHARE {
        return PrecipKind::Snow;
    }
    if snow_fraction < 0.5 && tc <= 0.0 {
        return PrecipKind::FreezingRain;
    }
    if snow_fraction >= 0.5 {
        return PrecipKind::Sleet;
    }
    if conv_share > 0.5 {
        return PrecipKind::Showers;
    }
    if pr < 0.3 {
        return PrecipKind::Drizzle;
    }
    PrecipKind::Rain
}

/// Visibility, m: fog 200, heavy snow 500, snow 2000, rain 10 km / (1 + rate), else 20 km. [unverified]
pub fn visibility_m(fog: bool, kind: PrecipKind, pr: f64) -> f64 {
    if fog {
        return 200.0;
    }
    match kind {
        PrecipKind::Snow | PrecipKind::Sleet if pr > 1.0 => 500.0,
        PrecipKind::Snow | PrecipKind::Sleet => 2000.0,
        PrecipKind::None => 20_000.0,
        _ => 10_000.0 / (1.0 + pr),
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TempBand {
    Frigid,
    Freezing,
    Cold,
    Cool,
    Mild,
    Warm,
    Hot,
    Scorching,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Intensity {
    None,
    Light,
    Moderate,
    Heavy,
}

/// Discrete, language-free weather categories for agents (replaces prose weather words).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeatherPercept {
    pub temp_band: TempBand,
    pub wind_band: u8,
    pub precip_kind: PrecipKind,
    pub intensity: Intensity,
    /// 0..8.
    pub cloud_oktas: u8,
    pub visibility_m: u32,
    pub thunder: bool,
    /// Sun above civil twilight.
    pub sky_lit: bool,
}

/// What a person outdoors perceives of an hour (bands of the feels-like temperature).
pub fn perceive(h: &HourWeather) -> WeatherPercept {
    let f = h.feels_like_c;
    let temp_band = if f < -25.0 {
        TempBand::Frigid
    } else if f < -5.0 {
        TempBand::Freezing
    } else if f < 5.0 {
        TempBand::Cold
    } else if f < 12.0 {
        TempBand::Cool
    } else if f < 20.0 {
        TempBand::Mild
    } else if f < 28.0 {
        TempBand::Warm
    } else if f < 38.0 {
        TempBand::Hot
    } else {
        TempBand::Scorching
    };
    let intensity = if h.precip_mm <= 0.0 {
        Intensity::None
    } else if h.precip_mm < 1.0 {
        Intensity::Light
    } else if h.precip_mm < 4.0 {
        Intensity::Moderate
    } else {
        Intensity::Heavy
    };
    WeatherPercept {
        temp_band,
        wind_band: h.beaufort,
        precip_kind: h.precip_kind,
        intensity,
        cloud_oktas: math::round_half_even(h.cloud.clamp(0.0, 1.0) * 8.0) as u8,
        visibility_m: h.visibility_m.max(0.0).min(f64::from(u32::MAX)) as u32,
        thunder: h.thunder,
        sky_lit: crate::light::day_elevation_deg(h.sun_elevation_deg, h.second_sun) > -6.0,
    }
}

/// An in-world forecast: truth blurred by a seeded error that grows with lead time.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Forecast {
    pub target_h: i64,
    pub lead_h: f64,
    pub temp_c: f64,
    pub temp_sigma_k: f64,
    pub precip_prob: f64,
    pub wind_ms: f64,
    pub cloud: f64,
}

/// Forecast error growth of temperature: 1.0 K + 0.15 K per hour of lead, divided by skill. [unverified]
pub const FORECAST_SIGMA_K: (f64, f64) = (1.0, 0.15);

/// Forecast issued at `issue_h` for `issue_h + lead_h` with forecaster skill in (0, 10].
/// Same (seed, point, issue, lead) always gives the same forecast; the oracle is never returned bare.
pub fn forecast(
    w: &WeatherEngine,
    p: WeatherPoint,
    issue_h: f64,
    lead_h: f64,
    skill: f64,
) -> SkyResult<Forecast> {
    let issue = fin(issue_h, "issue_h")?.floor();
    let lead = fin(lead_h, "lead_h")?;
    let skill = fin(skill, "skill")?;
    if lead < 0.0 || !(skill > 0.0 && skill <= 10.0) {
        return Err(invalid("forecast", "lead >= 0 and skill in (0, 10]"));
    }
    let target = (issue + lead).floor() as i64;
    let truth = w.hour(p, target as f64)?;
    let sigma = (FORECAST_SIGMA_K.0 + FORECAST_SIGMA_K.1 * lead) / skill;
    let key = w.to_state(false).seed.domain(FORECAST_DOMAIN).sub((
        F64Bits(p.lat_deg),
        F64Bits(p.lon_deg),
        issue as i64,
        target,
    ));
    let z_t = key.normal("temp");
    let z_w = key.normal("wind");
    let z_c = key.normal("cloud");
    // Precipitation probability: share of wet hours within +-lead/8 of the target, nudged by error.
    let half = (lead / 8.0).floor() as i64;
    let mut wet = 0usize;
    let mut tot = 0usize;
    for k in -half..=half {
        let hw = w.hour(p, (target + k) as f64)?;
        tot += 1;
        if hw.precip_mm > 0.1 {
            wet += 1;
        }
    }
    let base = wet as f64 / tot as f64;
    let noise = 0.1 * key.normal("precip") * (lead / 24.0).min(1.0) / skill;
    Ok(Forecast {
        target_h: target,
        lead_h: lead,
        temp_c: truth.temp_c + sigma * z_t,
        temp_sigma_k: sigma,
        precip_prob: (base + noise).clamp(0.0, 1.0),
        wind_ms: (truth.wind_ms * (1.0 + 0.1 * sigma * z_w)).max(0.0),
        cloud: (truth.cloud + 0.05 * sigma * z_c).clamp(0.0, 1.0),
    })
}

/// What an overlay does inside its area and window.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum OverlayEffect {
    /// Add to the temperature (e.g. a city heat island, a volcanic winter).
    TempShift { delta_c: f64 },
    /// Add cloud cover (e.g. an ash cloud).
    CloudCover { add: f64 },
    /// Multiply precipitation (e.g. cloud seeding, drought magic).
    PrecipScale { factor: f64 },
    /// Multiply wind and gusts (e.g. shelter).
    WindScale { factor: f64 },
}

/// A world-owned change to the weather: logged, seeded, ordered by id. The base function never changes.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeatherOverlay {
    pub id: u64,
    pub center: GeoPoint,
    pub radius_km: f64,
    pub t0_h: f64,
    pub t1_h: f64,
    pub effect: OverlayEffect,
}

/// Custom overlays implement this; they run after the built-in ones, in id order.
pub trait OverlayFn {
    fn id(&self) -> u64;
    fn modify(&self, p: WeatherPoint, t_h: f64, h: &mut HourWeather);
}

/// Apply overlays (sorted by id) to an hour at point p. Strength fades linearly to the rim.
pub fn apply_overlays(
    overlays: &[WeatherOverlay],
    planet_radius_km: f64,
    p: WeatherPoint,
    h: &mut HourWeather,
) {
    let mut ov: Vec<&WeatherOverlay> = overlays.iter().collect();
    ov.sort_by_key(|o| o.id);
    let here = GeoPoint {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    };
    let t = h.t_h as f64;
    for o in ov {
        if t < o.t0_h || t >= o.t1_h || o.radius_km <= 0.0 {
            continue;
        }
        let d = here.distance_m(o.center, planet_radius_km * 1000.0) / 1000.0;
        if d >= o.radius_km {
            continue;
        }
        let k = 1.0 - d / o.radius_km;
        match o.effect {
            OverlayEffect::TempShift { delta_c } => {
                h.temp_c += k * delta_c;
                h.feels_like_c += k * delta_c;
            }
            OverlayEffect::CloudCover { add } => h.cloud = (h.cloud + k * add).clamp(0.0, 1.0),
            OverlayEffect::PrecipScale { factor } => {
                let f = 1.0 + k * (factor.max(0.0) - 1.0);
                h.rain_mm *= f;
                h.snow_mm *= f;
                h.precip_mm *= f;
            }
            OverlayEffect::WindScale { factor } => {
                let f = 1.0 + k * (factor.max(0.0) - 1.0);
                h.wind_ms *= f;
                h.gust_ms *= f;
                h.beaufort = crate::weather::physics::beaufort(h.wind_ms);
                h.storm = h.wind_ms >= 24.5;
            }
        }
    }
}

/// Apply custom overlays in id order.
pub fn apply_custom(overlays: &[&dyn OverlayFn], p: WeatherPoint, h: &mut HourWeather) {
    let mut ov: Vec<&&dyn OverlayFn> = overlays.iter().collect();
    ov.sort_by_key(|o| o.id());
    for o in ov {
        o.modify(p, h.t_h as f64, h);
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum WeatherEventKind {
    StormBorn { id: StormId },
    StormDissipated { id: StormId },
    StormLandfall { id: StormId },
    HeatwaveStart,
    HeatwaveEnd,
    ColdwaveStart,
    ColdwaveEnd,
    DroughtStart,
    DroughtEnd,
    FirstFrost,
    Thunderstorm,
    Fog,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeatherEvent {
    pub t_h: f64,
    pub event: WeatherEventKind,
}

/// Longest window the scanner accepts, hours (about 10 Earth years). [NEW]
pub const MAX_EVENT_WINDOW_H: f64 = 100_000.0;

/// Weather events at a point (and storms within `radius_km` of it) in [t0_h, t1_h), ordered by time.
pub fn events_between(
    w: &WeatherEngine,
    p: WeatherPoint,
    radius_km: f64,
    t0_h: f64,
    t1_h: f64,
) -> SkyResult<Vec<WeatherEvent>> {
    let t0 = fin(t0_h, "t0_h")?;
    let t1 = fin(t1_h, "t1_h")?;
    let radius = fin(radius_km, "radius_km")?;
    if t1 <= t0 {
        return Err(invalid("t1_h", "must be after t0_h"));
    }
    if t1 - t0 > MAX_EVENT_WINDOW_H {
        return Err(SkyError::ScanTooLong {
            steps: (t1 - t0) as u64,
        });
    }
    let r_planet = w.planet().radius_km * 1000.0;
    let here = GeoPoint {
        lat_deg: p.lat_deg,
        lon_deg: p.lon_deg,
    };
    let near = |lat: f64, lon: f64| {
        here.distance_m(
            GeoPoint {
                lat_deg: lat.clamp(-90.0, 90.0),
                lon_deg: crate::weather::climate::wrap_lon(lon),
            },
            r_planet,
        ) / 1000.0
            <= radius
    };
    let mut out = Vec::new();
    let dh = f64::from(w.day_h());
    let d_first = ((t0 - crate::weather::storms::MAX_LIFE_H) / dh).floor() as i64;
    let d_last = (t1 / dh).floor() as i64;
    for d in d_first..=d_last {
        for s in w.storms_born_on(d).iter() {
            let n0 = &s.nodes[0];
            if t0 <= s.born_h && s.born_h < t1 && near(n0.lat, n0.lon) {
                out.push(WeatherEvent {
                    t_h: s.born_h,
                    event: WeatherEventKind::StormBorn { id: s.id },
                });
            }
            if t0 <= s.end_h && s.end_h < t1 {
                if let Some((la, lo, ..)) = crate::weather::storms::position(s, s.end_h) {
                    if near(la, lo) {
                        out.push(WeatherEvent {
                            t_h: s.end_h,
                            event: WeatherEventKind::StormDissipated { id: s.id },
                        });
                    }
                }
            }
            if s.kind == StormKind::Tropical {
                for pair in s.nodes.windows(2) {
                    let (a, b) = (&pair[0], &pair[1]);
                    if !w.coarse_land(a.lat, a.lon)
                        && w.coarse_land(b.lat, b.lon)
                        && t0 <= b.t_h
                        && b.t_h < t1
                        && near(b.lat, b.lon)
                    {
                        out.push(WeatherEvent {
                            t_h: b.t_h,
                            event: WeatherEventKind::StormLandfall { id: s.id },
                        });
                        break;
                    }
                }
            }
        }
    }
    // Day-level flags at the point.
    let day0 = (t0 / dh).floor() as i64;
    let day1 = ((t1 - 1e-9) / dh).floor() as i64;
    let mut prev = w.day(p, (day0 - 1) as f64)?;
    let mut frost_free = 0i64;
    for back in 1..=30 {
        if w.day(p, (day0 - back) as f64)?.temp_min_c < 0.0 {
            break;
        }
        frost_free += 1;
    }
    for d in day0..=day1 {
        let cur = w.day(p, d as f64)?;
        let ts = d as f64 * dh;
        let in_win = |t: f64| t0 <= t && t < t1;
        let mut push = |e: WeatherEventKind| {
            if in_win(ts) {
                out.push(WeatherEvent { t_h: ts, event: e });
            }
        };
        if cur.heatwave && !prev.heatwave {
            push(WeatherEventKind::HeatwaveStart);
        }
        if !cur.heatwave && prev.heatwave {
            push(WeatherEventKind::HeatwaveEnd);
        }
        if cur.coldwave && !prev.coldwave {
            push(WeatherEventKind::ColdwaveStart);
        }
        if !cur.coldwave && prev.coldwave {
            push(WeatherEventKind::ColdwaveEnd);
        }
        if cur.drought && !prev.drought {
            push(WeatherEventKind::DroughtStart);
        }
        if !cur.drought && prev.drought {
            push(WeatherEventKind::DroughtEnd);
        }
        if cur.temp_min_c < 0.0 {
            if frost_free >= 30 {
                push(WeatherEventKind::FirstFrost);
            }
            frost_free = 0;
        } else {
            frost_free += 1;
        }
        prev = cur;
    }
    // Hour-level onsets.
    let h0 = t0.floor() as i64;
    let h1 = (t1 - 1e-9).floor() as i64;
    let mut last = w.hour(p, (h0 - 1) as f64)?;
    for h in h0..=h1 {
        let cur = w.hour(p, h as f64)?;
        let t = h as f64;
        if t >= t0 {
            if cur.thunder && !last.thunder {
                out.push(WeatherEvent {
                    t_h: t,
                    event: WeatherEventKind::Thunderstorm,
                });
            }
            if cur.fog && !last.fog {
                out.push(WeatherEvent {
                    t_h: t,
                    event: WeatherEventKind::Fog,
                });
            }
        }
        last = cur;
    }
    out.sort_by(|a, b| {
        a.t_h
            .total_cmp(&b.t_h)
            .then(rank(&a.event).cmp(&rank(&b.event)))
    });
    Ok(out)
}

fn rank(e: &WeatherEventKind) -> (u8, Option<StormId>) {
    match *e {
        WeatherEventKind::StormBorn { id } => (0, Some(id)),
        WeatherEventKind::StormLandfall { id } => (1, Some(id)),
        WeatherEventKind::StormDissipated { id } => (2, Some(id)),
        WeatherEventKind::HeatwaveStart => (3, None),
        WeatherEventKind::HeatwaveEnd => (4, None),
        WeatherEventKind::ColdwaveStart => (5, None),
        WeatherEventKind::ColdwaveEnd => (6, None),
        WeatherEventKind::DroughtStart => (7, None),
        WeatherEventKind::DroughtEnd => (8, None),
        WeatherEventKind::FirstFrost => (9, None),
        WeatherEventKind::Thunderstorm => (10, None),
        WeatherEventKind::Fog => (11, None),
    }
}
