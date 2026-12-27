use super::*;

impl WeatherEngine {
    pub(in super::super) fn sun_elevation(&self, s: &Site, t: f64) -> f64 {
        let pl = &self.input.planet;
        if self.cal.locked {
            let v = unit(0.0, pl.substellar_lon_deg);
            return math::to_deg(math::asin(crate::astro::dot(s.x, v).clamp(-1.0, 1.0)));
        }
        let frac = self.phase_at(s, t);
        ph::sun_elevation_deg(s.lat, self.declination(t), TAU * (frac - 0.5))
    }

    pub(in super::super) fn hours_of(&self, s: &Site, day: i64) -> Arc<Vec<HourWeather>> {
        let key = (Self::key_of(s), day);
        if let Some(v) = self.lock().hours.get(&key) {
            return Arc::clone(v);
        }
        let v = Arc::new(self.build_hours(s, day));
        self.lock().hours.insert(key, Arc::clone(&v));
        v
    }

    pub(in super::super) fn build_hours(&self, s: &Site, day: i64) -> Vec<HourWeather> {
        let fd = self.fields(s, day);
        let prev = self.fields(s, day - 1);
        let next = self.fields(s, day + 1);
        let d = self.cal.day_h as usize;
        let dh = f64::from(self.cal.day_h);
        let reach = MOIST_H;
        let mut line = Vec::with_capacity(d + 2 * reach);
        for j in 0..reach {
            let idx = d as i64 - reach as i64 + j as i64;
            line.push(if idx >= 0 {
                prev.rain[idx as usize]
            } else {
                0.0
            });
        }
        line.extend_from_slice(&fd.rain);
        for j in 0..reach {
            line.push(next.rain.get(j).copied().unwrap_or(0.0));
        }
        let mut rows = Vec::with_capacity(d);
        for h in 0..d {
            let t = day * i64::from(self.cal.day_h) + h as i64;
            let pr = fd.rain[h];
            let x = (h as f64 + 0.5) / dh - 0.5;
            let p_h = (s.p_s_hpa + fd.dps[h]).max(0.5 * s.p_s_hpa);
            let tc = fd.temps[h] - 273.15;
            let es = ph::es_hpa(tc);
            let mut e = Self::across(&fd, 0, x).min(es);
            let gaps = (0..=2 * reach)
                .filter(|&k| line[h + k] > 0.0)
                .map(|k| (k as i64 - reach as i64).unsigned_abs())
                .min();
            let moist = gaps.map_or(0.0, |g| 1.0 - g as f64 / (reach as f64 + 1.0));
            // p4 3.12: air near rain is moistened toward RAIN_RH of saturation at its own temperature.
            if self.cmap.wet && RAIN_RH * es > e {
                e += moist * (RAIN_RH * es - e);
            }
            e = e.min(0.5 * p_h);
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
            let mut cl = (Self::across(&fd, 1, x) + fd.cls[h] + 0.3 * moist)
                .clamp(0.0, 1.0)
                .max(0.7 * moist);
            if !self.cmap.wet {
                cl = 0.0;
            }
            let fog = rh >= 94.0 && speed < 4.0 && pr <= 0.0 && self.cmap.wet && tc > -30.0;
            let conv_share = if fd.rate[h] > 0.0 {
                fd.conv / (fd.rate[h] + 1e-9)
            } else {
                0.0
            };
            let thunder = pr >= 0.6
                && tc >= 10.0
                && e >= 9.0
                && (conv_share > 0.15 || fd.kinds[h] == Some(StormKind::Tropical));
            let storm = speed >= 24.5;
            let sun = self.sun_elevation(s, t as f64 + 0.5);
            let kind = crate::weather::extras::precip_kind(pr, sf, tc, tw, thunder, conv_share);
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

    pub(in super::super) fn index(v: f64, field: &'static str) -> SkyResult<i64> {
        let v = fin(v, field)?;
        if v.fract() != 0.0 || v.abs() > 9.0e15 {
            return Err(crate::error::invalid(field, "must be a whole number"));
        }
        Ok(v as i64)
    }

    /// Weather of the hour containing t_h.
    pub fn hour(&self, p: WeatherPoint, t_h: f64) -> SkyResult<HourWeather> {
        let t = fin(t_h, "t_h")?;
        let s = self.site(p)?;
        let hour = t.floor() as i64;
        let dh = i64::from(self.cal.day_h);
        let day = hour.div_euclid(dh);
        Ok(self.hours_of(&s, day)[(hour - day * dh) as usize])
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
                let day_rows = self.hours_of(s, day);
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

    pub(in super::super) fn day_temp_anom(&self, s: &Site, day: i64) -> f64 {
        let mc = self.month_core(s, self.cal.month_of_day(day));
        let a = day as f64 * f64::from(self.cal.day_h);
        mc.tbar[(day - mc.d0) as usize] - self.norm_mean(s, a, a + f64::from(self.cal.day_h))
    }

    pub(in super::super) fn wave_flags(&self, s: &Site, day: i64) -> (bool, bool, f64) {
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
        let rows = self.hours_of(&s, day);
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

    pub(in super::super) fn month_fast(&self, s: &Site, month: i64) -> MonthWeather {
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
