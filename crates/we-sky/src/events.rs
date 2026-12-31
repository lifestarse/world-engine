//! [NEW] (p3 8 "Event scheduler"): ordered sky, tide and calendar events in a time window, derived purely
//! from the closed forms (replayable). It is meant for schedules that subscribe instead of polling, but
//! nothing in the running world calls [`events_between`] yet (OPEN in requests/we-world.md).
//!
//! Output order is total: (t, kind rank, subject), so the same window always gives the same list, and
//! splitting a window gives the concatenation of the parts (events at the cut belong to the later part:
//! windows are half-open [t0, t1)).

use crate::astro::remainder;
use crate::calendar::Calendar;
use crate::error::{fin, invalid, SkyResult};
use crate::sky::{self, sun_events, sun_vector, EclipseKind, MoonPhaseName, SunEventKind};
use crate::system::PlanetSystem;
use crate::tides::{self, CoastResponse, SyzygyKind, WaterKind};
use serde::{Deserialize, Serialize};
use we_core::math::{PI, TAU};

/// What a subscriber wants to hear about.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Subscriptions {
    /// Sites (id, lat, lon) for sunrise/sunset, twilight changes and calendar rollovers.
    pub sites: Vec<(u64, f64, f64)>,
    /// Coasts (id, response) for high and low water.
    pub coasts: Vec<(u64, CoastResponse)>,
    /// Moon phases, spring/neap tides, falls and eclipses.
    pub moons: bool,
    /// Astronomical seasons (solar longitude quarters).
    pub seasons: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Twilight {
    Civil,
    Nautical,
    Astronomical,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum SkyEventKind {
    YearRollover { site: u64, year: i64 },
    MonthRollover { site: u64, month: u32 },
    DayRollover { site: u64, day_index: i64 },
    Sunrise { site: u64 },
    Sunset { site: u64 },
    /// The sun crosses a twilight limit: `rising` = getting lighter.
    TwilightChange { site: u64, limit: Twilight, rising: bool },
    HighWater { coast: u64, height_m: f64 },
    LowWater { coast: u64, height_m: f64 },
    Spring { moon: usize },
    Neap { moon: usize },
    MoonPhaseChange { moon: usize, phase: MoonPhaseName },
    MoonFell { moon: usize },
    SeasonChange { quarter: u8 },
    Eclipse {
        moon: usize,
        eclipse: EclipseKind,
        magnitude: f64,
        /// \[NEW\] Of the second sun of a pair.
        #[serde(default)]
        second: bool,
    },
}

impl SkyEventKind {
    fn rank(&self) -> (u8, u64) {
        match *self {
            SkyEventKind::YearRollover { site, .. } => (0, site),
            SkyEventKind::MonthRollover { site, .. } => (1, site),
            SkyEventKind::DayRollover { site, .. } => (2, site),
            SkyEventKind::SeasonChange { quarter } => (3, u64::from(quarter)),
            SkyEventKind::Sunrise { site } => (4, site),
            SkyEventKind::Sunset { site } => (5, site),
            SkyEventKind::TwilightChange { site, .. } => (6, site),
            SkyEventKind::HighWater { coast, .. } => (7, coast),
            SkyEventKind::LowWater { coast, .. } => (8, coast),
            SkyEventKind::Spring { moon } => (9, moon as u64),
            SkyEventKind::Neap { moon } => (10, moon as u64),
            SkyEventKind::MoonPhaseChange { moon, .. } => (11, moon as u64),
            SkyEventKind::Eclipse { moon, .. } => (12, moon as u64),
            SkyEventKind::MoonFell { moon } => (13, moon as u64),
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkyEvent {
    pub t_s: f64,
    pub event: SkyEventKind,
}

/// Times in [t0, t1) where a monotone-in-the-mean angle `f(t)` reaches `offset + k step`, found by
/// Newton steps on the mean rate (the spring/neap method of p3 3.9). A window of more than
/// MAX_TOTAL_SCAN_STEPS steps, or too far from the epoch, is refused.
fn angle_crossings(f: &dyn Fn(f64) -> f64, rate: f64, offset: f64, step: f64, t0: f64, t1: f64) -> SkyResult<Vec<(i64, f64)>> {
    let base = f(0.0);
    let lo = (t0 * rate + base).min(t1 * rate + base);
    let hi = (t0 * rate + base).max(t1 * rate + base);
    let ks = tides::lattice_indices(lo - offset, hi - offset, step, 2.0, crate::consts::MAX_TOTAL_SCAN_STEPS)?;
    let mut out = Vec::new();
    for k in ks {
        let target = offset + k as f64 * step;
        let mut t = (target - base) / rate;
        for _ in 0..8 {
            t -= remainder(f(t) - target, TAU) / rate;
        }
        if t0 <= t && t < t1 {
            out.push((k, t));
        }
    }
    Ok(out)
}

/// Every subscribed event in [t0, t1), in total order.
pub fn events_between(sys: &PlanetSystem, cal: &Calendar, subs: &Subscriptions, t0: f64, t1: f64) -> SkyResult<Vec<SkyEvent>> {
    fin(t0, "t0")?;
    fin(t1, "t1")?;
    if t1 <= t0 {
        return Err(invalid("t1", "must be after t0"));
    }
    let mut out = Vec::new();
    for &(site, lat, lon) in &subs.sites {
        // Calendar rollovers at the site's longitude.
        let (d0, _) = cal.day_index_at(t0, lon);
        let (d1, _) = cal.day_index_at(t1, lon);
        // The day index saturates at the ends of i64, so neither the count nor the last day may wrap.
        let days = d1.checked_sub(d0).map_or(u64::MAX, |n| n as u64);
        if days > crate::consts::MAX_TOTAL_SCAN_STEPS {
            return Err(crate::error::SkyError::ScanTooLong { steps: days });
        }
        let last = d1.checked_add(1).ok_or_else(|| invalid("t1", "window too far from the epoch to resolve the calendar day"))?;
        for d in d0..=last {
            let ts = d as f64 * cal.day_s - cal.lon_shift_s(lon);
            if !(t0 <= ts && ts < t1) {
                continue;
            }
            let probe = ts + 1e-3 * cal.day_s;
            let now = cal.date_at(probe, lon)?;
            let before = cal.date_at(ts - 1e-3 * cal.day_s, lon)?;
            if now.year != before.year {
                out.push(SkyEvent { t_s: ts, event: SkyEventKind::YearRollover { site, year: now.year } });
            }
            if now.month != before.month || now.year != before.year {
                out.push(SkyEvent { t_s: ts, event: SkyEventKind::MonthRollover { site, month: now.month } });
            }
            out.push(SkyEvent { t_s: ts, event: SkyEventKind::DayRollover { site, day_index: now.day_index } });
        }
        for e in sun_events(sys, lat, lon, t0, t1, None)? {
            if e.t_s < t1 {
                let ev = if e.kind == SunEventKind::Rise { SkyEventKind::Sunrise { site } } else { SkyEventKind::Sunset { site } };
                out.push(SkyEvent { t_s: e.t_s, event: ev });
            }
        }
        for (limit, alt) in [(Twilight::Civil, -6.0), (Twilight::Nautical, -12.0), (Twilight::Astronomical, -18.0)] {
            for e in sun_events(sys, lat, lon, t0, t1, Some(alt))? {
                if e.t_s < t1 {
                    out.push(SkyEvent {
                        t_s: e.t_s,
                        event: SkyEventKind::TwilightChange { site, limit, rising: e.kind == SunEventKind::Rise },
                    });
                }
            }
        }
    }
    for (coast, resp) in &subs.coasts {
        for x in tides::tide_extrema(sys, resp, t0, t1)? {
            if x.t_s >= t1 {
                continue;
            }
            let ev = match x.kind {
                WaterKind::High => SkyEventKind::HighWater { coast: *coast, height_m: x.height_m },
                WaterKind::Low => SkyEventKind::LowWater { coast: *coast, height_m: x.height_m },
            };
            out.push(SkyEvent { t_s: x.t_s, event: ev });
        }
    }
    if subs.moons {
        for m in &sys.moons {
            for e in tides::spring_neap(sys, m.index, t0, t1)? {
                if e.t_s < t1 {
                    let ev = match e.kind {
                        SyzygyKind::Spring => SkyEventKind::Spring { moon: m.index },
                        SyzygyKind::Neap => SkyEventKind::Neap { moon: m.index },
                    };
                    out.push(SkyEvent { t_s: e.t_s, event: ev });
                }
            }
            let rate = m.n_ecl - sys.orbit.n;
            if rate != 0.0 {
                // Phase names change where the folded elongation crosses (2k+1) pi/8.
                let sgn = if rate < 0.0 { -1.0 } else { 1.0 };
                let f = |t: f64| sgn * (sky::moon_vector(sys, m, t).lon - sun_vector(sys, t).lon);
                for (_, t) in angle_crossings(&f, rate.abs(), PI / 8.0, PI / 4.0, t0, t1)? {
                    if sys.moon_fallen(m, t) {
                        continue;
                    }
                    let ph = sky::moon_phase(sys, m.index, t + 1.0)?.phase;
                    out.push(SkyEvent { t_s: t, event: SkyEventKind::MoonPhaseChange { moon: m.index, phase: ph } });
                }
            }
            if let Some(f) = m.falls_at_s {
                if t0 <= f && f < t1 {
                    out.push(SkyEvent { t_s: f, event: SkyEventKind::MoonFell { moon: m.index } });
                }
            }
        }
        for e in sky::eclipses_between(sys, t0, t1)? {
            if e.t_s < t1 {
                out.push(SkyEvent { t_s: e.t_s, event: SkyEventKind::Eclipse { moon: e.moon_index, eclipse: e.kind, magnitude: e.magnitude, second: e.second } });
            }
        }
    }
    if subs.seasons {
        let f = |t: f64| sun_vector(sys, t).lon;
        for (k, t) in angle_crossings(&f, sys.orbit.n, 0.0, PI / 2.0, t0, t1)? {
            out.push(SkyEvent { t_s: t, event: SkyEventKind::SeasonChange { quarter: k.rem_euclid(4) as u8 } });
        }
    }
    out.sort_by(|a, b| a.t_s.total_cmp(&b.t_s).then(a.event.rank().cmp(&b.event.rank())));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::CalendarConfig;
    use crate::error::SkyError;
    use crate::system::{build_system, earth_spec};
    use we_core::id::WorldSeed;
    use we_core::rng::Stream;

    fn events(subs: &Subscriptions, t0: f64, t1: f64) -> SkyResult<Vec<SkyEvent>> {
        let sys = build_system(&earth_spec(), Stream::root(WorldSeed(1))).unwrap();
        let cal = Calendar::new(&sys, CalendarConfig::default());
        events_between(&sys, &cal, subs, t0, t1)
    }

    #[test]
    fn a_runaway_season_window_is_refused_not_overflowed() {
        let subs = Subscriptions { seasons: true, ..Subscriptions::default() };
        for (t0, t1) in [(0.0, 1e300), (-1e300, 0.0)] {
            let got = events(&subs, t0, t1);
            assert!(matches!(got, Err(SkyError::ScanTooLong { .. })), "[{t0}, {t1}]: {got:?}");
        }
        // Ten years still have their quarters, each once and in order.
        let quarters: Vec<u8> = events(&subs, 0.0, 3652.5 * 86_400.0)
            .unwrap()
            .iter()
            .map(|e| match e.event {
                SkyEventKind::SeasonChange { quarter } => quarter,
                ref other => panic!("{other:?}"),
            })
            .collect();
        assert!((39..=41).contains(&quarters.len()), "{quarters:?}");
        assert!(quarters.windows(2).all(|w| w[1] == (w[0] + 1) % 4), "{quarters:?}");
    }

    #[test]
    fn a_site_window_past_the_day_index_range_is_refused_not_overflowed() {
        let subs = Subscriptions { sites: vec![(1, 45.0, 10.0)], ..Subscriptions::default() };
        let got = events(&subs, -1e300, 1e300);
        assert_eq!(got, Err(SkyError::ScanTooLong { steps: u64::MAX }));
        // Both ends saturate to the same last index.
        let got = events(&subs, 1e300, 2e300);
        assert!(matches!(got, Err(SkyError::Invalid(_))), "{got:?}");
    }
}
