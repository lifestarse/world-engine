//! \[NEW\] The water a river brings: what fell on all the land above a place, gathered over days, and the ground its floods leave dry.
//!
//! The land above keeps snow until it melts and wets its soil before anything runs off; what runs off comes down through the
//! streams in days and out of the ground in months. The bed is as deep as the floods of common years have made it, and people
//! build above the highest flood that anybody remembers.

use crate::climate::pet_mm_y;
use crate::records::WaterBody;
use crate::rng::{names, stream};
use crate::{Planet, KM3Y_TO_M3S};
use serde::{Deserialize, Serialize};
use we_core::id::CellId;
use we_core::math::{self, clamp, exp, sqrt};

/// Days of a Julian year.
const YEAR_DAYS: f64 = 365.25;
/// \[A\] Water that soil keeps back from the streams, mm.
const SOIL_MM: f64 = 120.0;
/// \[A\] Snow that a day melts for each kelvin above frost, mm.
const MELTS_MM: f64 = 3.5;
/// \[A\] Days from the slopes to the nearest stream and through the flats beside the river.
const SLOPES_DAYS: f64 = 3.0;
/// \[A\] Land that one weather covers, km2: a wider land is never wet all over at once.
const ONE_WEATHER_KM2: f64 = 1.0e6;
/// \[A\] The way of a river over the straight one.
const WINDS: f64 = 1.3;
/// A flood runs down faster than its water: Kleitz and Seddon with the friction of Manning.
const WAVE_OVER_WATER: f64 = 5.0 / 3.0;
/// \[A\] The ground and the grandparents tell of the floods of a hundred years. So many years are lived to know them, after so many
/// that fill the ground: the highest floods of the years scatter as Gumbel found, and that of a hundred years stands so many of
/// their spreads over the mean one, that of two years out of three so many under it.
const LIVED_YEARS: f64 = 30.0;
const FILL_YEARS: f64 = 3.0;
const HUNDRED: f64 = 3.137;
const COMMON: f64 = -0.523;
/// \[A\] No bed is so small that the remembered flood brings more than this times what it holds: such a flood makes it wider
/// (Rosgen 1994: about twice as deep as the full bed).
const BED_KEEPS_UP: f64 = 5.0;
/// How the weather of the made worlds scatters around its months (`we-sky`): kelvin by day, days a warm spell holds, and how
/// much of a wet day passes on to the next.
const WARMER_K: f64 = 4.0;
const SPELL_KEEPS: f64 = 0.8;
const WET_KEEPS: f64 = 0.45;
const MONTH_KEEPS: f64 = 0.97;

/// The land that feeds a river down to one place, and how its water comes.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RiverWater {
    /// The middle of the land that feeds it: its weather is that of the river.
    pub lat: f64,
    pub lon: f64,
    /// Mean flow, m3/s.
    pub q_m3s: f64,
    /// Days in which its water comes down.
    pub lag_days: f64,
    /// Part of what runs off that sinks in first, and the days in which the springs give it back.
    pub sinks: f64,
    pub springs_days: f64,
    /// What falls on a mean day, mm, and how much of the weather of the middle is that of all the land: the scatter of a mean of
    /// so many weathers.
    pub fall_mm: f64,
    pub alike: f64,
    /// How the sun dries its soil, times what the heat alone would do: as much as leaves the runoff of the land.
    pub dries: f64,
    /// What runs off on a mean day, mm.
    pub mean_mm: f64,
    /// Flow that fills the bed, times the mean one: that of two years out of three.
    pub bank: f64,
    /// The highest flood remembered, times the flow that fills the bed.
    pub most: f64,
    pub year_days: f64,
}

/// What lies in the land above a place now, mm of water.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Basin {
    pub snow_mm: f64,
    pub soil_mm: f64,
    pub streams_mm: f64,
    pub springs_mm: f64,
}

/// A store that gives an e-th part of itself in `lag` days is fed `comes` over `days`; what it gives a day at their end.
fn gives(store: &mut f64, comes: f64, days: f64, lag: f64) -> f64 {
    let left = exp(-days / lag);
    *store = *store * left + comes * lag / days * (1.0 - left);
    *store / lag
}

impl Basin {
    /// Wet soil and the river at its mean.
    pub fn usual(r: &RiverWater) -> Basin {
        Basin {
            snow_mm: 0.0,
            soil_mm: 0.7 * SOIL_MM,
            streams_mm: (1.0 - r.sinks) * r.mean_mm * r.lag_days,
            springs_mm: r.sinks * r.mean_mm * r.springs_days,
        }
    }
    /// So many days of 24 h with their mean heat, C, and all that falls in them, mm. The flow at their end, mm a day.
    pub fn pass(&mut self, days: f64, t_c: f64, falls_mm: f64, r: &RiverWater) -> f64 {
        let falls_mm = r.alike * falls_mm + (1.0 - r.alike) * r.fall_mm * days;
        let snow = clamp((1.5 - t_c) / 3.0, 0.0, 1.0) * falls_mm;
        self.snow_mm += snow;
        let melts = self.snow_mm.min(MELTS_MM * t_c.max(0.0) * days);
        self.snow_mm -= melts;
        self.soil_mm += falls_mm - snow + melts;
        let part = (self.soil_mm / SOIL_MM).min(1.0);
        self.soil_mm -= (r.dries * pet_mm_y(t_c) / YEAR_DAYS * days * part).min(self.soil_mm);
        let over = (self.soil_mm - SOIL_MM).max(0.0);
        self.soil_mm -= over;
        gives(
            &mut self.streams_mm,
            over * (1.0 - r.sinks),
            days,
            r.lag_days,
        ) + gives(&mut self.springs_mm, over * r.sinks, days, r.springs_days)
    }
}

/// The scatter of one day: wetness, heat and the wetness of its weeks, all as normal deviates.
pub(crate) type Scatter = [f32; 3];

impl RiverWater {
    /// Its flow over the one that fills the bed.
    pub fn stage(&self, flow_mm: f64) -> f64 {
        flow_mm / (self.mean_mm * self.bank)
    }
    /// Lives years of the climate of the middle of its land, after those that fill the ground: the mean flow and the highest one of
    /// each year, mm a day.
    fn lives(
        &self,
        falls_mm_y: &[f64; 12],
        t_c: &[f64; 12],
        days: &[Scatter],
        years: f64,
    ) -> (f64, Vec<f64>) {
        let year = self.year_days;
        let p: f64 = falls_mm_y.iter().sum::<f64>() / 12.0;
        // The odds of a wet day and the spread of the months are those of `we_sky::weather`.
        let wet = clamp(0.03 + 0.55 * (1.0 - exp(-p / 900.0)), 0.005, 0.92);
        let from = math::norm_inv(1.0 - wet);
        let mean_over =
            exp(-0.5 * from * from) / sqrt(2.0 * math::PI) - from * (1.0 - math::norm_cdf(from));
        let spread = 0.30 + 0.45 * exp(-p / 500.0);
        let mut b = Basin::usual(self);
        let (mut sum, mut n) = (0.0, 0.0);
        let mut tops = vec![0.0f64; years.ceil() as usize];
        let fills = FILL_YEARS * year;
        let whole = (((FILL_YEARS + years) * year) as usize).min(days.len());
        for (d, s) in days[..whole].iter().enumerate() {
            let at = (d as f64 / year).fract() * 12.0 - 0.5;
            let (m, f) = (at.floor(), at - at.floor());
            let (m0, m1) = (
                m.rem_euclid(12.0) as usize,
                (m + 1.0).rem_euclid(12.0) as usize,
            );
            let mix = |x: &[f64; 12]| x[m0] * (1.0 - f) + x[m1] * f;
            let over = f64::from(s[0]) - from;
            let falls = if over > 0.0 {
                mix(falls_mm_y) / YEAR_DAYS * over / mean_over
                    * exp(spread * f64::from(s[2]) - 0.5 * spread * spread)
            } else {
                0.0
            };
            let flow = b.pass(1.0, mix(t_c) + WARMER_K * f64::from(s[1]), falls, self);
            if d as f64 >= fills {
                sum += flow;
                n += 1.0;
                let y = (((d as f64 - fills) / year) as usize).min(tops.len() - 1);
                tops[y] = tops[y].max(flow);
            }
        }
        (sum / f64::max(n, 1.0), tops)
    }

    /// Its floods, from the climate of the middle of its land; None where nothing runs off.
    fn remembers(
        mut self,
        falls_mm_y: &[f64; 12],
        t_c: &[f64; 12],
        days: &[Scatter],
    ) -> Option<Self> {
        // The sun takes so much that the runoff of the land is left.
        let want = self.mean_mm;
        let (mut low, mut high) = (0.0, 2.0);
        for _ in 0..5 {
            self.dries = 0.5 * (low + high);
            if self.lives(falls_mm_y, t_c, days, FILL_YEARS).0 > want {
                low = self.dries;
            } else {
                high = self.dries;
            }
        }
        self.dries = 0.5 * (low + high);
        let (mean, tops) = self.lives(falls_mm_y, t_c, days, LIVED_YEARS);
        if !(mean > 0.0) {
            return None;
        }
        let n = tops.len() as f64;
        let mid = tops.iter().sum::<f64>() / n;
        let spread = sqrt(tops.iter().map(|x| (x - mid) * (x - mid)).sum::<f64>() / n);
        let most = mid + HUNDRED * spread;
        self.mean_mm = mean;
        let bed = (mid + COMMON * spread).max(most / BED_KEEPS_UP).max(mean);
        self.bank = bed / mean;
        self.most = (most / bed).max(1.0);
        Some(self)
    }
}

/// The river nearest to a point.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RiverNear {
    pub dist_km: f64,
    /// The river leaves this cell.
    pub cell: u32,
    /// Height of its banks, m.
    pub bank_m: f64,
    pub width_m: f64,
    /// Its nearest point.
    pub lat: f64,
    pub lon: f64,
}

impl RiverNear {
    /// Its floods can come here: land farther off than half the way to the next stream has a stream of its own.
    pub fn floods_reach(&self) -> bool {
        self.dist_km - self.width_m / 2000.0 <= crate::relief::VALLEY_HALF_M / 1000.0
    }
}

impl Planet {
    /// The scatter of the days that `remembers` lives through: one weather for all rivers of a planet.
    pub(crate) fn scatter(&self) -> &[Scatter] {
        self.caches.scatter.get_or_init(|| {
            let mut rng = stream(self.seed, self.planet_id, names::REMEMBERED);
            let mut x = [0.0f64; 3];
            let keeps = [WET_KEEPS, SPELL_KEEPS, MONTH_KEEPS];
            let days = (FILL_YEARS + LIVED_YEARS) * self.body.year_days;
            (0..days.ceil() as usize)
                .map(|_| {
                    for k in 0..3 {
                        x[k] = keeps[k] * x[k] + sqrt(1.0 - keeps[k] * keeps[k]) * rng.normal();
                    }
                    x.map(|v| v as f32)
                })
                .collect()
        })
    }

    /// The cells whose water runs into each cell.
    fn feeders(&self) -> &[Vec<u32>] {
        self.caches.feeders.get_or_init(|| {
            let mut v = vec![Vec::new(); self.n_cells()];
            for (i, &to) in self.columns.next.as_slice().iter().enumerate() {
                if to >= 0 {
                    v[to as usize].push(i as u32);
                }
            }
            v
        })
    }

    /// The water of the river that leaves cell `a`; None where no river does, or its land gives no water or
    /// never thaws.
    pub fn river_water(&self, a: u32) -> Option<RiverWater> {
        let c = &self.columns;
        let g = self.grid();
        if a as usize >= g.n || c.river[CellId(a)] < 0 {
            return None;
        }
        let law = self.channel_law();
        let feeders = self.feeders();
        let r_km = self.body.radius_km;
        let day_km = |i: u32| {
            let q = c.flow_km3y[CellId(i)] * KM3Y_TO_M3S * law.ratio;
            (law.speed(q) * WAVE_OVER_WATER).max(0.3) * 86.4
        };
        let across = g.edge * r_km;
        let mut all = vec![(a, 0.5 * across * WINDS / day_km(a))];
        let mut k = 0;
        while k < all.len() {
            let (i, days) = all[k];
            for &j in &feeders[i as usize] {
                all.push((j, days + across * WINDS / day_km(j)));
            }
            k += 1;
        }
        let gives = |i: u32| c.runoff_mm[CellId(i)].max(0.0) * g.frac[i as usize];
        let total: f64 = all.iter().map(|x| gives(x.0)).sum();
        if !(total > 0.0) {
            return None;
        }
        let lag = all.iter().map(|x| gives(x.0) * x.1).sum::<f64>() / total;
        let mut mid = [0.0; 3];
        for &(i, _) in &all {
            for (m, x) in mid.iter_mut().zip(g.xyz[i as usize]) {
                *m += gives(i) * x;
            }
        }
        let near = |i: u32| {
            let x = g.xyz[i as usize];
            x[0] * mid[0] + x[1] * mid[1] + x[2] * mid[2]
        };
        let wet = all.iter().filter(|x| gives(x.0) > 0.0);
        let land = wet.map(|x| g.frac[x.0 as usize]).sum::<f64>();
        // Its weather is the river's, so it is a place that gives as much water as the others or more, and not only ice.
        let thaws = |i: u32| c.t_month_c[CellId(i)].iter().any(|t| *t > 0.0);
        let (heart, _) = *(all.iter())
            .filter(|x| thaws(x.0) && c.runoff_mm[CellId(x.0)] >= total / land * (1.0 - 1.0e-9))
            .max_by(|x, y| near(x.0).total_cmp(&near(y.0)).then(y.0.cmp(&x.0)))?;
        let h = CellId(heart);
        let under = self.ground_water(heart);
        let sinks = under.map_or(0.0, |u| u.sinks_mm / c.runoff_mm[h].max(1.0e-9));
        let fall: [f64; 12] = c.precip_share[h].map(|s| 12.0 * s * c.precip_mm[h]);
        let land_km2 = land * 4.0 * math::PI * r_km * r_km;
        RiverWater {
            lat: g.lat[heart as usize],
            lon: g.lon[heart as usize],
            q_m3s: c.flow_km3y[CellId(a)] * KM3Y_TO_M3S,
            lag_days: SLOPES_DAYS + lag,
            sinks: clamp(sinks, 0.0, 0.9),
            springs_days: under.map_or(60.0, |u| u.lasts_days),
            fall_mm: c.precip_mm[h] / YEAR_DAYS,
            alike: sqrt(ONE_WEATHER_KM2 / land_km2.max(ONE_WEATHER_KM2)),
            dries: 1.0,
            mean_mm: c.runoff_mm[h] / YEAR_DAYS,
            bank: law.ratio,
            most: 1.0,
            year_days: self.body.year_days,
        }
        .remembers(&fall, &c.t_month_c[h], self.scatter())
    }

    /// How high the highest remembered flood stands over the banks of a river, m.
    pub fn remembered_flood_m(&self, r: &RiverWater) -> f64 {
        self.channel_law().over_banks_m(r.q_m3s, r.bank, r.most)
    }

    /// Where people build beside the river of cell `a`: the ground nearest to the water that no remembered flood wets, or the
    /// highest there is within a walk. None: no river, or no dry land beside it.
    pub fn dry_ground(&self, a: u32) -> Option<(f64, f64)> {
        if self
            .columns
            .river
            .as_slice()
            .get(a as usize)
            .is_none_or(|r| *r < 0)
        {
            return None;
        }
        let r = self.river_water(a);
        let need = r.map_or(0.0, |r| self.remembered_flood_m(&r));
        let g = self.grid();
        let (lat, lon) = (g.lat[a as usize], g.lon[a as usize]);
        let half_km = self
            .channel_law()
            .width_of_flow(self.columns.flow_km3y[CellId(a)])
            / 2000.0;
        let mut best: Option<(f64, (f64, f64))> = None;
        for step in OUT_KM {
            let mut dry: Option<(f64, (f64, f64))> = None;
            for k in 0..8 {
                let turn = math::to_rad(45.0 * f64::from(k) + 11.0);
                let deg = math::to_deg((half_km + step) / self.body.radius_km);
                let at = (
                    lat + deg * math::cos(turn),
                    lon + deg * math::sin(turn) / math::cos(math::to_rad(lat)).max(0.05),
                );
                let s = self.sample(at.0, at.1);
                if !s.land || s.river || s.water == Some(WaterBody::Lake) || s.owner != a {
                    continue;
                }
                let Some(n) = self.river_beside(at.0, at.1) else {
                    continue;
                };
                let up = s.elev_m - n.bank_m;
                if up > need && dry.is_none_or(|b| n.dist_km < b.0) {
                    dry = Some((n.dist_km, at));
                }
                if best.is_none_or(|b| up > b.0) {
                    best = Some((up, at));
                }
            }
            if let Some(d) = dry {
                return Some(d.1);
            }
        }
        best.map(|b| b.1)
    }
}

/// How far from the water people look for ground, km: no farther than its floods reach (`RiverNear::floods_reach`), so nobody is
/// safe by the rule alone.
const OUT_KM: [f64; 11] = [0.05, 0.1, 0.2, 0.3, 0.45, 0.6, 0.8, 1.1, 1.5, 2.0, 2.4];

#[cfg(test)]
mod tests {
    use super::*;

    fn river(lag_days: f64) -> RiverWater {
        RiverWater {
            lat: 0.0,
            lon: 0.0,
            q_m3s: 1000.0,
            lag_days,
            sinks: 0.3,
            springs_days: 150.0,
            fall_mm: 3.0,
            alike: 1.0,
            dries: 1.0,
            mean_mm: 1.0,
            bank: 5.0,
            most: 1.5,
            year_days: 365.25,
        }
    }

    #[test]
    fn water_is_kept_and_a_long_river_rises_slowly() {
        let r = river(6.0);
        let mut b = Basin::usual(&r);
        let before = b.snow_mm + b.soil_mm + b.streams_mm + b.springs_mm;
        b.pass(1.0, -10.0, 30.0, &r);
        assert_eq!(b.snow_mm, 30.0, "frost keeps it all as snow");
        assert!(b.streams_mm + b.springs_mm + b.soil_mm < before);
        let rises = |lag: f64| {
            let r = river(lag);
            let mut b = Basin::usual(&r);
            b.pass(1.0, 5.0, 100.0, &r)
        };
        assert!(rises(20.0) < rises(2.0));
    }

    #[test]
    fn half_days_and_whole_days_bring_the_same() {
        let r = river(6.0);
        let (mut a, mut b) = (Basin::usual(&r), Basin::usual(&r));
        a.soil_mm = SOIL_MM;
        b.soil_mm = SOIL_MM;
        let whole = a.pass(1.0, 0.0, 0.0, &r);
        b.pass(0.5, 0.0, 0.0, &r);
        let halves = b.pass(0.5, 0.0, 0.0, &r);
        assert!((whole - halves).abs() < 1e-12);
    }

    #[test]
    fn towns_beside_rivers_stand_over_their_floods() {
        let p = crate::generate(11, 3, &crate::PlanetOverrides::earth_at(4)).unwrap();
        let mut seen = 0;
        for a in (0..p.n_cells() as u32).filter(|a| p.columns.river[CellId(*a)] >= 0) {
            let (Some(r), Some(at)) = (p.river_water(a), p.dry_ground(a)) else {
                continue;
            };
            assert!(r.bank >= 1.0 && r.most >= 1.0 && r.lag_days >= SLOPES_DAYS);
            let near = p.river_beside(at.0, at.1).unwrap();
            assert!(near.dist_km > 0.0);
            seen += 1;
        }
        assert!(seen > 0);
    }
}
