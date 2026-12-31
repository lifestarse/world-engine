//! Hourly weather, day, month, region and planet summaries, sums and means over time, coarse land lookup, and saved engine state.

use super::*;

impl WeatherEngine {
    /// Elevation of the sun, and the second sun of a pair.
    pub(super) fn suns(&self, s: &Site, t: f64) -> (f64, Option<SunLight>) {
        match &self.input.planet.pair {
            Some(pair) => pair.light(s.lat, s.lon, t),
            None => (self.sun_elevation(s, t), None),
        }
    }

    fn sun_elevation(&self, s: &Site, t: f64) -> f64 {
        let pl = &self.input.planet;
        if self.cal.locked {
            let v = unit(0.0, pl.substellar_lon_deg);
            return math::to_deg(math::asin(crate::astro::dot(s.x, v).clamp(-1.0, 1.0)));
        }
        let frac = self.phase_at(s, t);
        ph::sun_elevation_deg(s.lat, self.declination(t), TAU * (frac - 0.5))
    }

    /// The hours of a weather day in air that is `shift_k` warmer (below 0: colder) than the climate.
    pub(super) fn hours_of(&self, s: &Site, day: i64, shift_k: f64) -> Arc<Vec<HourWeather>> {
        let shift_k = shift_k + 0.0; // -0.0 is the same air as 0.0
        let key = (Self::key_of(s), day, shift_k.to_bits());
        if let Some(v) = self.lock().hours.get(&key) {
            return Arc::clone(v);
        }
        let v = Arc::new(self.build_hours(s, day, shift_k));
        self.lock().hours.insert(key, Arc::clone(&v));
        v
    }

    /// The air of the hours of a day, (temperature C, vapour hPa), after its rain has evaporated into it at constant energy; moist 0..=1 is how near the rain is.
    /// The mean of the day already holds its rain, so the air before the rain was warmer by m 6x(1-x) (0 at both midnights), with m such that the mean stays.
    fn rained_air(
        &self,
        s: &Site,
        dry: &[(f64, f64)],
        p_hpa: &[f64],
        moist: &[f64],
    ) -> Vec<(f64, f64)> {
        if !self.cmap.wet || moist.iter().all(|&m| m <= 0.0) {
            return dry.to_vec();
        }
        let n = dry.len() as f64;
        let air = self.moist_air();
        let day_c = dry.iter().map(|a| a.0).sum::<f64>() / n;
        let rained = |m: f64| -> Vec<(f64, f64)> {
            dry.iter()
                .enumerate()
                .map(|(h, &(tc, e))| {
                    let x = (h as f64 + 0.5) / n;
                    air.moisten(tc + m * 6.0 * x * (1.0 - x), e, p_hpa[h], RAIN_RH, moist[h])
                })
                .collect()
        };
        let off = |rows: &[(f64, f64)]| rows.iter().map(|a| a.0).sum::<f64>() / n - day_c;
        let mut rows = rained(0.0);
        let (mut m0, mut f0) = (0.0, off(&rows));
        let mut m1 = -f0;
        // The mean rises with m, by less than m: the secant finds it in 4 to 6 steps.
        for _ in 0..8 {
            if f0.abs() < 1e-11 {
                break;
            }
            rows = rained(m1);
            let f1 = off(&rows);
            let slope = (f1 - f0) / (m1 - m0);
            (m0, f0) = (m1, f1);
            if !(slope > 0.0) {
                break;
            }
            m1 = m0 - f0 / slope;
        }
        // What is left of the search is spread evenly, so the mean is exact: about 1e-10 K, but up to some 0.01 K on a day whose air passes 0 C, where the latent heat jumps and no m gives the mean.
        // The vapour goes with the saturation pressure, so the relative humidity stays.
        for (a, p) in rows.iter_mut().zip(p_hpa) {
            let t = a.0 - f0;
            a.1 = (a.1 * (ph::es_hpa(t) / ph::es_hpa(a.0).max(1e-9))).min(0.5 * p);
            a.0 = t;
        }
        let mut temps: Vec<f64> = rows.iter().map(|a| a.0).collect();
        let floor_c = s.t_floor_k - 273.15;
        let low = temps.iter().copied().fold(f64::INFINITY, f64::min);
        if low < floor_c {
            temps = floor_block(&temps, day_c, low, floor_c);
        }
        temps
            .into_iter()
            .zip(rows)
            .map(|(t, (_, e))| (t, e))
            .collect()
    }

    pub(super) fn build_hours(&self, s: &Site, day: i64, shift_k: f64) -> Vec<HourWeather> {
        let fd = self.fields(s, day);
        let prev = self.fields(s, day - 1);
        let next = self.fields(s, day + 1);
        let d = self.cal.day_h as usize;
        let dh = f64::from(self.cal.day_h);
        let reach = MOIST_H;
        let air_k = |f: &DayFields, h: usize| (f.temps[h] + shift_k).max(s.t_floor_k);
        // Air warmed past the boiling point of its pressure lets no rain fall. The climate itself has this rule already (`build_fields`).
        let fallen = |f: &DayFields, h: usize| {
            if shift_k > 0.0 && air_k(f, h) >= s.t_limit_k {
                0.0
            } else {
                f.rain[h]
            }
        };
        let mut line = Vec::with_capacity(d + 2 * reach);
        for j in 0..reach {
            let idx = d as i64 - reach as i64 + j as i64;
            line.push(if idx >= 0 {
                fallen(&prev, idx as usize)
            } else {
                0.0
            });
        }
        line.extend((0..d).map(|h| fallen(&fd, h)));
        for j in 0..reach {
            line.push(if j < next.rain.len() {
                fallen(&next, j)
            } else {
                0.0
            });
        }
        let air = self.moist_air();
        let gaps = |h: usize| {
            (0..=2 * reach)
                .filter(|&k| line[h + k] > 0.0)
                .map(|k| (k as i64 - reach as i64).unsigned_abs())
                .min()
        };
        // A drizzle has little water for the air: the hours ask the same law as the month.
        let wets = |h: usize| Self::wet_part(line[h..=h + 2 * reach].iter().sum());
        let moist: Vec<f64> = (0..d)
            .map(|h| gaps(h).map_or(0.0, |g| wets(h) * (1.0 - g as f64 / (reach as f64 + 1.0))))
            .collect();
        let p_air: Vec<f64> = (0..d)
            .map(|h| (s.p_s_hpa + fd.dps[h]).max(0.5 * s.p_s_hpa))
            .collect();
        // The air before the rain. The shift keeps the relative humidity: the vapour goes with the saturation pressure.
        let dry: Vec<(f64, f64)> = (0..d)
            .map(|h| {
                let x = (h as f64 + 0.5) / dh - 0.5;
                let tc = air_k(&fd, h) - 273.15;
                let es_climate = ph::es_hpa(fd.temps[h] - 273.15);
                let e = Self::across(&fd, 0, x).min(es_climate) * (ph::es_hpa(tc) / es_climate);
                (tc, e.min(0.5 * p_air[h]))
            })
            .collect();
        // p4 3.12: air near rain is moistened toward RAIN_RH and cooled by it.
        let wetted = self.rained_air(s, &dry, &p_air, &moist);
        // The mean air of the day, lifted: the column over the place is never colder. Made only when a shower asks.
        let mut day_column: Option<Vec<f64>> = None;
        let pl = &self.input.planet;
        let lapse_ln_p = pl.lapse_k_per_km * 1e-3 * pl.r_dry / (pl.gravity_g * ph::G0);
        let mut rows = Vec::with_capacity(d);
        for h in 0..d {
            let t = day * i64::from(self.cal.day_h) + h as i64;
            let pr = fallen(&fd, h);
            let x = (h as f64 + 0.5) / dh - 0.5;
            let p_h = p_air[h];
            let (tc, e) = wetted[h];
            let es = ph::es_hpa(tc);
            // Air compressed toward the floor of its temperature can hold less than it took up; and no air near the ground
            // has more heat and vapour together than that over the warmest sea, else it rises.
            let most = self
                .sea_c
                .map_or(es, |sea| air.most_vapour(tc, sea + shift_k, p_h));
            let e = e.min(es).min(most);
            let rh = 100.0 * (e / es.max(1e-9)).clamp(0.0, 1.0);
            let tw = ph::wet_bulb_c(tc, rh);
            let sf = if pr > 0.0 {
                if s.liquid {
                    ph::snow_fraction(tw)
                } else {
                    1.0
                }
            } else {
                0.0
            };
            let snow = pr * sf;
            let rain = pr - snow;
            let lst = self.phase_at(s, t as f64 + 0.5);
            let mixf = 1.0 + if s.sea { 0.05 } else { 0.22 } * math::cos(TAU * (lst - 0.6));
            let speed = (math::hypot(fd.us[h], fd.vs[h]) * mixf).max(0.2);
            let gust = speed * (1.45 + if pr > 1.0 { 0.35 } else { 0.0 });
            let wdir = pymod(math::to_deg(math::atan2(-fd.us[h], -fd.vs[h])), 360.0);
            let mut cl = (Self::across(&fd, 1, x) + fd.cls[h] + 0.3 * moist[h])
                .clamp(0.0, 1.0)
                .max(0.7 * moist[h]);
            if !self.cmap.wet {
                cl = 0.0;
            }
            let fog = rh >= 94.0 && speed < 4.0 && pr <= 0.0 && self.cmap.wet && tc > -30.0;
            let shower = if pr > 0.0 { fd.shower[h] } else { 0.0 };
            let thunder = pr * shower > 0.0 && {
                let column = day_column.get_or_insert_with(|| {
                    let day_c = dry.iter().map(|a| a.0).sum::<f64>() / dh;
                    let rh = fd.base.0 / ph::es_hpa(mean(&fd.temps) - 273.15);
                    air.lift(
                        day_c,
                        (rh * ph::es_hpa(day_c)).min(0.5 * s.p_s_hpa),
                        s.p_s_hpa,
                    )
                });
                // The parcel is the air before the rain cooled it.
                let up = air.lift(dry[h].0, dry[h].1, p_h);
                ph::thunder_heard(ph::ground_flashes_km2_h(
                    air.cape_j_kg(&up, column, lapse_ln_p),
                    pr * shower,
                    s.sea,
                ))
            };
            let storm = speed >= 24.5;
            let (sun, second_sun) = self.suns(s, t as f64 + 0.5);
            let kind = crate::weather::extras::precip_kind(pr, sf, tc, tw, thunder, shower);
            rows.push(HourWeather {
                t_h: t,
                day,
                hour_of_day: h as u32,
                month: fd.month,
                temp_c: tc,
                dew_point_c: if e > 1e-5 { ph::dew_point_c(e) } else { -100.0 },
                rh_pct: rh,
                vapor_hpa: e,
                pressure_hpa: p_h.max(1e-6),
                wind_ms: speed,
                wind_dir_deg: wdir,
                gust_ms: gust,
                beaufort: ph::beaufort(speed),
                cloud: cl,
                rain_mm: rain,
                snow_mm: snow,
                precip_mm: pr,
                fog,
                thunder,
                storm,
                front: fd.fronts[h],
                cyclone: if fd.winds[h] >= 8.0 {
                    fd.kinds[h]
                } else {
                    None
                },
                cyclone_wind_ms: fd.winds[h],
                feels_like_c: ph::feels_like_c(tc, rh, speed),
                wet_bulb_c: tw,
                sun_elevation_deg: sun,
                second_sun,
                solar_phase: if self.cal.solar_h.is_some() {
                    Some(lst)
                } else {
                    None
                },
                precip_kind: kind,
                visibility_m: crate::weather::extras::visibility_m(fog, kind, pr),
            });
        }
        rows
    }

    // ------------------------------------------------------------------------------------ public levels

    pub(super) fn index(v: f64, field: &'static str) -> SkyResult<i64> {
        let v = fin(v, field)?;
        if v.fract() != 0.0 || v.abs() > 9.0e15 {
            return Err(crate::error::invalid(field, "must be a whole number"));
        }
        Ok(v as i64)
    }

    /// Weather of the hour containing t_h.
    pub fn hour(&self, p: WeatherPoint, t_h: f64) -> SkyResult<HourWeather> {
        self.hour_shifted(p, t_h, 0.0)
    }

    /// The hour containing `t_h` in air that is `shift_k` warmer (below 0: colder) than the climate.
    /// `hour(p, t_h)` is `hour_shifted(p, t_h, 0.0)`, bit for bit.
    pub fn hour_shifted(&self, p: WeatherPoint, t_h: f64, shift_k: f64) -> SkyResult<HourWeather> {
        let t = fin(t_h, "t_h")?;
        let shift_k = fin(shift_k, "shift_k")?;
        let s = self.site(p)?;
        let hour = t.floor() as i64;
        let dh = i64::from(self.cal.day_h);
        let day = hour.div_euclid(dh);
        Ok(self.hours_of(&s, day, shift_k)[(hour - day * dh) as usize])
    }

    /// `count` consecutive hours from floor(t0_h), oldest first.
    pub fn hours(&self, p: WeatherPoint, t0_h: i64, count: usize) -> SkyResult<Vec<HourWeather>> {
        (0..count)
            .map(|i| self.hour(p, (t0_h + i as i64) as f64))
            .collect()
    }

    /// [NEW] (p4 8) Batch / tile evaluation: `count` hours from t0_h at every point (outer index = point,
    /// in input order). The tile is walked day-major, so each storm sample time is prepared once and
    /// shared by all points. Every row equals `hours(p, t0_h, count)` exactly.
    pub fn hours_tile(
        &self,
        points: &[WeatherPoint],
        t0_h: i64,
        count: usize,
    ) -> SkyResult<Vec<Vec<HourWeather>>> {
        let sites = points
            .iter()
            .map(|p| self.site(*p))
            .collect::<SkyResult<Vec<_>>>()?;
        let mut out: Vec<Vec<HourWeather>> =
            sites.iter().map(|_| Vec::with_capacity(count)).collect();
        if count == 0 {
            return Ok(out);
        }
        let t1 = t0_h + count as i64; // exclusive
        let dh = i64::from(self.cal.day_h);
        for day in t0_h.div_euclid(dh)..=(t1 - 1).div_euclid(dh) {
            for (s, rows) in sites.iter().zip(out.iter_mut()) {
                let day_rows = self.hours_of(s, day, 0.0);
                rows.extend(
                    day_rows
                        .iter()
                        .filter(|r| r.t_h >= t0_h && r.t_h < t1)
                        .copied(),
                );
            }
        }
        Ok(out)
    }

    pub(super) fn day_temp_anom(&self, s: &Site, day: i64) -> f64 {
        let mc = self.month_core(s, self.cal.month_of_day(day));
        let a = day as f64 * f64::from(self.cal.day_h);
        mc.tbar[(day - mc.d0) as usize] - self.norm_mean(s, a, a + f64::from(self.cal.day_h))
    }

    pub(super) fn wave_flags(&self, s: &Site, day: i64) -> (bool, bool, f64) {
        let limit =
            1.5 * math::sqrt(s.sigma_t * s.sigma_t * (0.92 * 0.92 + 0.4 * 0.4 + 1.25 * 1.25) + 2.0);
        let an: Vec<f64> = (-2..=2).map(|k| self.day_temp_anom(s, day + k)).collect();
        let heat = (0..3).any(|i| an[i..i + 3].iter().all(|&v| v >= limit));
        let cold = (0..3).any(|i| an[i..i + 3].iter().all(|&v| v <= -limit));
        (heat && an[2] >= limit, cold && an[2] <= -limit, an[2])
    }

    /// Daily aggregate.
    pub fn day(&self, p: WeatherPoint, day: f64) -> SkyResult<DayWeather> {
        let day = Self::index(day, "day")?;
        let s = self.site(p)?;
        let rows = self.hours_of(&s, day, 0.0);
        let n = rows.len() as f64;
        let (heat, cold, anom) = self.wave_flags(&s, day);
        let mo = self.cal.month_of_day(day);
        let spi = self.spi3(&s, (day + 1) as f64 * f64::from(self.cal.day_h));
        let avg = |f: &dyn Fn(&HourWeather) -> f64| rows.iter().map(f).sum::<f64>() / n;
        Ok(DayWeather {
            day,
            month: mo,
            lat: s.lat,
            lon: s.lon,
            temp_c: avg(&|r| r.temp_c),
            temp_min_c: rows.iter().map(|r| r.temp_c).fold(f64::INFINITY, f64::min),
            temp_max_c: rows
                .iter()
                .map(|r| r.temp_c)
                .fold(f64::NEG_INFINITY, f64::max),
            temp_anomaly_k: anom,
            rh_pct: avg(&|r| r.rh_pct),
            vapor_hpa: avg(&|r| r.vapor_hpa),
            pressure_hpa: avg(&|r| r.pressure_hpa),
            wind_ms: avg(&|r| r.wind_ms),
            gust_max_ms: rows.iter().map(|r| r.gust_ms).fold(0.0, f64::max),
            cloud: avg(&|r| r.cloud),
            rain_mm: rows.iter().map(|r| r.rain_mm).sum(),
            snow_mm: rows.iter().map(|r| r.snow_mm).sum(),
            precip_mm: rows.iter().map(|r| r.precip_mm).sum(),
            fog_hours: rows.iter().filter(|r| r.fog).count() as u32,
            thunder_hours: rows.iter().filter(|r| r.thunder).count() as u32,
            storm_hours: rows.iter().filter(|r| r.storm).count() as u32,
            fronts: rows.iter().filter_map(|r| r.front).collect(),
            cyclones: rows.iter().filter_map(|r| r.cyclone).collect(),
            heatwave: heat,
            coldwave: cold,
            drought: spi <= -1.0,
            spi3: spi,
        })
    }

    pub(super) fn month_fast(&self, s: &Site, month: i64) -> MonthWeather {
        let d0 = self.cal.month_start(month);
        let d1 = self.cal.month_start(month + 1);
        let dh = f64::from(self.cal.day_h);
        let (t0, t1) = (d0 as f64 * dh, d1 as f64 * dh);
        let temp = self.temp_mean_k(s, t0, t1);
        let norm_t = self.norm_mean(s, t0, t1);
        let precip = self.precip_month(s, t0, t1);
        let norm_p = self.precip_norm(s, t0, t1);
        let spi = self.spi3(s, t1);
        let spread = 2.2 + s.a_d * 0.6;
        let snow_est = precip * math::norm_cdf((273.15 + 0.8 - temp) / spread.max(0.5));
        let seasonal = 1.0
            + s.a_p
                * sinc(PI * (t1 - t0) / self.cal.year_h)
                * math::cos(self.theta(0.5 * (t0 + t1), s.lag_rad));
        MonthWeather {
            month,
            lat: s.lat,
            lon: s.lon,
            days: (d1 - d0) as u32,
            temp_c: temp - 273.15,
            norm_temp_c: norm_t - 273.15,
            temp_anomaly_k: temp - norm_t,
            precip_mm: precip,
            norm_precip_mm: norm_p,
            snow_mm_est: snow_est,
            spi3: spi,
            drought: spi <= -1.0,
            drought_class: if spi <= -2.0 {
                Some(DroughtClass::Extreme)
            } else if spi <= -1.5 {
                Some(DroughtClass::Severe)
            } else if spi <= -1.0 {
                Some(DroughtClass::Moderate)
            } else {
                None
            },
            monsoon: s.monsoon >= 0.2 && seasonal >= 1.15,
            detail: None,
        }
    }

    /// Monthly aggregate; `detail` adds sums over `day()`.
    pub fn month(&self, p: WeatherPoint, month: f64, detail: bool) -> SkyResult<MonthWeather> {
        let month = Self::index(month, "month")?;
        let s = self.site(p)?;
        let mut out = self.month_fast(&s, month);
        if detail {
            let d0 = self.cal.month_start(month);
            let d1 = self.cal.month_start(month + 1);
            let days: Vec<DayWeather> = (d0..d1)
                .map(|d| self.day(p, d as f64))
                .collect::<SkyResult<_>>()?;
            out.detail = Some(MonthDetail {
                rain_mm: days.iter().map(|d| d.rain_mm).sum(),
                snow_mm: days.iter().map(|d| d.snow_mm).sum(),
                temp_min_c: days
                    .iter()
                    .map(|d| d.temp_min_c)
                    .fold(f64::INFINITY, f64::min),
                temp_max_c: days
                    .iter()
                    .map(|d| d.temp_max_c)
                    .fold(f64::NEG_INFINITY, f64::max),
                wet_days: days.iter().filter(|d| d.precip_mm >= 1.0).count() as u32,
                heatwave_days: days.iter().filter(|d| d.heatwave).count() as u32,
                coldwave_days: days.iter().filter(|d| d.coldwave).count() as u32,
                storm_days: days.iter().filter(|d| d.storm_hours > 0).count() as u32,
                thunder_days: days.iter().filter(|d| d.thunder_hours > 0).count() as u32,
            });
        }
        Ok(out)
    }

    /// Climate normal of a month: (temperature C, precipitation mm), no anomalies.
    pub fn climate_normal(&self, p: WeatherPoint, month: f64) -> SkyResult<(f64, f64)> {
        let month = Self::index(month, "month")?;
        let s = self.site(p)?;
        let dh = f64::from(self.cal.day_h);
        let (t0, t1) = (
            self.cal.month_start(month) as f64 * dh,
            self.cal.month_start(month + 1) as f64 * dh,
        );
        Ok((
            self.norm_mean(&s, t0, t1) - 273.15,
            self.precip_norm(&s, t0, t1),
        ))
    }

    /// \[NEW\] The hottest (coldest) spell of `days` weather days that a point has once in `years` years: the normal of
    /// the season at its end, and beside it as much of the anomaly and of the warm (cold) side of the storms as that many
    /// spells of the season reach once. Rain is left out: it cools the hot end.
    pub fn spell(&self, p: WeatherPoint, end: SpellEnd, days: f64, years: f64) -> SkyResult<Spell> {
        /// Points of the year at which the normal is asked.
        const STEPS: u32 = 48;
        let s = self.site(p)?;
        let sign = match end {
            SpellEnd::Hot => 1.0,
            SpellEnd::Cold => -1.0,
        };
        let long = within(days, 1.0, 1.0e6, "days")? * f64::from(self.cal.day_h);
        let years = within(years, 0.0, 1.0e6, "years")?;
        let (normal, peak_h) = (0..STEPS)
            .map(|k| {
                let t = self.cal.year_h * f64::from(k) / f64::from(STEPS);
                (sign * self.norm_mean(&s, t, t + long), t)
            })
            .fold(
                (f64::NEG_INFINITY, 0.0),
                |a, x| if x.0 > a.0 { x } else { a },
            );
        // A day of many earthly days is a season of its own.
        let slow = match self.cal.solar_h {
            Some(sh) if !self.cal.fast_day => s.a_slow * sinc(PI * long / sh).abs(),
            _ => 0.0,
        };
        let var = 0.92 * 0.92 * self.f_temp.variance_of_mean(long)
            + 0.40 * 0.40 * self.f_precip.variance_of_mean(long)
            + 1.25 * 1.25 * self.f_block.variance_of_mean(long);
        // A quarter of the year is its season.
        let spells = (0.25 * self.cal.year_h * years / long).max(2.0);
        let once = math::norm_inv(1.0 - 1.0 / spells);
        let off = s.sigma_t * (once * math::sqrt(var)).min(ANOMALY_BOUND);
        // The two have nothing to do with each other, so their squares add.
        let off = math::hypot(off, once * self.storm_sd_k(&s, peak_h, long));
        let mean_k = (sign * (normal + slow + off)).max(s.t_floor_k);
        Ok(Spell {
            mean_c: fin(mean_k, "spell")? - 273.15,
            swing_k: if self.cal.fast_day && !self.cal.locked {
                s.a_d
            } else {
                0.0
            },
            rh: s.rh * ph::same_vapour(sign * normal - 273.15, mean_k - 273.15),
            wind_m_s: math::hypot(s.u, s.v),
            pressure_hpa: s.p_s_hpa,
        })
    }

    /// \[NEW\] How far the warmth and the cold that storms bring move the mean of `long` hours at a site, the standard
    /// deviation in the quarter of the first year around `peak_h`, K.
    fn storm_sd_k(&self, s: &Site, peak_h: f64, long: f64) -> f64 {
        /// Spans asked, and the most samples in each.
        const SPANS: u32 = 32;
        const EACH: f64 = 4.0;
        let season = 0.25 * self.cal.year_h;
        let each = (long / self.cal.sample_h).floor().clamp(1.0, EACH) as u32;
        let means: Vec<f64> = (0..SPANS)
            .map(|i| {
                let from = peak_h + season * (f64::from(i) / f64::from(SPANS) - 0.5);
                let sum: f64 = (0..each)
                    .map(|j| {
                        let t = from + long * (f64::from(j) + 0.5) / f64::from(each);
                        let act = self.active_sample((t / self.cal.sample_h).floor() as i64);
                        let pairs: Vec<_> = (act.iter())
                            .map(|(a, born, k)| (a.clone(), &born[*k]))
                            .collect();
                        storms::effect(&pairs, s.x, s.east, s.north).d_t
                    })
                    .sum();
                sum / f64::from(each)
            })
            .collect();
        let mean = means.iter().sum::<f64>() / f64::from(SPANS);
        math::sqrt(
            means.iter().map(|m| (m - mean) * (m - mean)).sum::<f64>() / f64::from(SPANS - 1),
        )
    }

    /// n x n grid of day() around a centre; nodes equal day() exactly.
    pub fn region_day(
        &self,
        center: WeatherPoint,
        day: f64,
        radius_km: f64,
        n: usize,
    ) -> SkyResult<RegionDay> {
        if n < 1 {
            return Err(crate::error::invalid("n", "must be >= 1"));
        }
        let day_i = Self::index(day, "day")?;
        let radius_km = fin(radius_km, "radius_km")?;
        let dlat = math::to_deg(radius_km / self.input.planet.radius_km);
        let mut points = Vec::with_capacity(n * n);
        for a in 0..n {
            let fy = if n == 1 {
                0.0
            } else {
                2.0 * a as f64 / (n - 1) as f64 - 1.0
            };
            let la = (center.lat_deg + fy * dlat).clamp(-89.9, 89.9);
            let dlon = dlat / math::cos(math::to_rad(la)).max(0.05);
            for o in 0..n {
                let fx = if n == 1 {
                    0.0
                } else {
                    2.0 * o as f64 / (n - 1) as f64 - 1.0
                };
                points.push(self.day(
                    WeatherPoint::new(la, center.lon_deg + fx * dlon),
                    day_i as f64,
                )?);
            }
        }
        let m = points.len() as f64;
        let avg = |f: &dyn Fn(&DayWeather) -> f64| points.iter().map(f).sum::<f64>() / m;
        Ok(RegionDay {
            day: day_i,
            center: (center.lat_deg, center.lon_deg),
            radius_km,
            mean: RegionMean {
                temp_c: avg(&|p| p.temp_c),
                precip_mm: avg(&|p| p.precip_mm),
                snow_mm: avg(&|p| p.snow_mm),
                wind_ms: avg(&|p| p.wind_ms),
                cloud: avg(&|p| p.cloud),
                rh_pct: avg(&|p| p.rh_pct),
                pressure_hpa: avg(&|p| p.pressure_hpa),
            },
            max_gust_ms: points.iter().map(|p| p.gust_max_ms).fold(0.0, f64::max),
            storm_share: points.iter().filter(|p| p.storm_hours > 0).count() as f64 / m,
            wet_share: points.iter().filter(|p| p.precip_mm >= 1.0).count() as f64 / m,
            points,
        })
    }

    /// month() at every stride-th map cell with cos-lat weighted means.
    pub fn planet_month(&self, month: f64, stride: usize) -> SkyResult<PlanetMonth> {
        if stride < 1 {
            return Err(crate::error::invalid("stride", "must be >= 1"));
        }
        let month_i = Self::index(month, "month")?;
        let mut cells = Vec::new();
        let (mut w_sum, mut t_sum, mut p_sum) = (0.0, 0.0, 0.0);
        for i in (0..self.cmap.n).step_by(stride) {
            let s = self.site(WeatherPoint::new(self.cmap.lat[i], self.cmap.lon[i]))?;
            let r = self.month_fast(&s, month_i);
            let w = math::cos(math::to_rad(self.cmap.lat[i])).max(1e-3);
            w_sum += w;
            t_sum += w * r.temp_c;
            p_sum += w * r.precip_mm;
            cells.push(r);
        }
        let drought_share = cells.iter().filter(|c| c.drought).count() as f64 / cells.len() as f64;
        let t_start = self.cal.month_start(month_i) as f64 * f64::from(self.cal.day_h);
        Ok(PlanetMonth {
            month: month_i,
            mean_temp_c: t_sum / w_sum,
            mean_precip_mm: p_sum / w_sum,
            drought_share,
            storms_active: self.storms_at(t_start)?.len(),
            cells,
        })
    }

    // ------------------------------------------------------------------------------------ state

    pub fn to_state(&self, include_climate: bool) -> WeatherState {
        WeatherState {
            version: STATE_VERSION,
            seed: self.seed,
            climate_hash: self.hash,
            climate: if include_climate {
                Some(self.input.clone())
            } else {
                None
            },
        }
    }

    pub fn from_state(
        state: &WeatherState,
        climate: Option<WeatherInput>,
    ) -> SkyResult<WeatherEngine> {
        if state.version != STATE_VERSION {
            return Err(SkyError::StateVersion);
        }
        let input = match climate {
            Some(c) => c,
            None => state.climate.clone().ok_or(SkyError::ClimateMissing)?,
        };
        if input.fingerprint() != state.climate_hash {
            return Err(SkyError::ClimateMismatch);
        }
        WeatherEngine::new(input.climate, input.planet, state.seed)
    }

    // ------------------------------------------------------------------------------------ helpers for extras

    /// Daily mean temperature, C, straight from the month core (exactly the mean of day()'s hours).
    pub fn day_mean_temp_c(&self, p: WeatherPoint, day: i64) -> SkyResult<f64> {
        let s = self.site(p)?;
        let mc = self.month_core(&s, self.cal.month_of_day(day));
        Ok(mc.tbar[(day - mc.d0) as usize] - 273.15)
    }

    /// Daily precipitation, mm, straight from the month core (exactly the sum of day()'s hours).
    pub fn day_precip_mm(&self, p: WeatherPoint, day: i64) -> SkyResult<f64> {
        let s = self.site(p)?;
        let mc = self.month_core(&s, self.cal.month_of_day(day));
        Ok(mc.precip[(day - mc.d0) as usize])
    }

    /// Growing/heating degree days over [day0, day1): sum of max(0, mean - base). [NEW] (p4 8)
    pub fn degree_days(
        &self,
        p: WeatherPoint,
        day0: i64,
        day1: i64,
        base_c: f64,
    ) -> SkyResult<f64> {
        let base = fin(base_c, "base_c")?;
        let mut acc = Vec::new();
        for d in day0..day1 {
            acc.push((self.day_mean_temp_c(p, d)? - base).max(0.0));
        }
        Ok(math::sum_neumaier(acc))
    }

    /// Precipitation sum over [day0, day1), mm. [NEW] (p4 8)
    pub fn precip_sum(&self, p: WeatherPoint, day0: i64, day1: i64) -> SkyResult<f64> {
        let mut acc = Vec::new();
        for d in day0..day1 {
            acc.push(self.day_precip_mm(p, d)?);
        }
        Ok(math::sum_neumaier(acc))
    }

    /// Whether the coarse storm grid counts (lat, lon) as land.
    pub fn coarse_land(&self, lat: f64, lon: f64) -> bool {
        self.storms.land_at(lat, lon)
    }

    /// Exact mean temperature over [t0, t1) hours at a point (no storms: the month/day/hour levels add
    /// storm temperature on top, mean-preserving over a month).
    pub fn temp_mean_c(&self, p: WeatherPoint, t0: f64, t1: f64) -> SkyResult<f64> {
        let s = self.site(p)?;
        Ok(self.temp_mean_k(&s, fin(t0, "t0")?, fin(t1, "t1")?) - 273.15)
    }
}
