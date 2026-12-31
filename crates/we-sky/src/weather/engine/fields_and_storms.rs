//! Site parameters, mean temperature and precipitation, storms, and the month and day fields that hourly weather is built from.

use super::*;

impl WeatherEngine {
    pub(super) fn build_site(&self, lat: f64, lon: f64, elev: Option<f64>) -> Site {
        let pl = &self.input.planet;
        let c = self.cmap.sample(lat, lon);
        let locked = self.cal.locked;
        let (mut a, mut b) = season_terms(&c, lat, pl, locked);
        let press = pl.pressure_bar.max(1e-4);
        let mut h = c.h;
        let mut tm = c.tm;
        let lapse = pl.lapse_k_per_km;
        if let Some(e) = elev {
            tm = (tm - lapse * (e - h) / 1000.0).max(tm.min(0.72 * c.tm));
            h = e;
            let (a2, b2) = limit_season(a, b, tm);
            a = a2;
            b = b2;
        }
        let t_floor = (0.25 * tm).max(3.0);
        let (pr, lr) = (math::to_rad(lat), math::to_rad(lon));
        let sinl = math::sin(pr);
        let sea = c.sea;
        let coarse = self.cmap.land_share(lat, lon);
        let p = c.precip;
        let mut sigma_t = (0.45 + 2.6 * sinl * sinl)
            * if sea { 0.55 } else { 1.0 }
            * math::powf(press, -0.25).clamp(0.3, 1.6);
        sigma_t = sigma_t.min(0.2 * tm / ANOMALY_BOUND);
        let sigma_p = 0.30 + 0.45 * math::exp(-p / 500.0);
        // Reference: the tropical cell of a 24 h day reaches 30 degrees; the planet's own rotation scales it.
        let hadley = (30.0 * math::powf(pl.rotation_h.abs() / 24.0, 0.33)).clamp(20.0, 85.0);
        let (mut mon, mut med) = (0.0, 0.0);
        if !locked && pl.obliquity_deg > 3.0 {
            mon = 0.80 * math::exp(-math::powi((lat.abs() - 0.6 * hadley) / (0.4 * hadley), 2));
            mon *= (4.0 * coarse * (1.0 - coarse) + 0.25 * coarse).clamp(0.0, 1.0);
            mon *= (pl.obliquity_deg / 15.0).clamp(0.0, 1.0);
            if !sea || coarse > 0.2 {
                med = 0.55
                    * math::exp(-math::powi((lat.abs() - 1.2 * hadley) / (0.2 * hadley), 2))
                    * (1.0 - coarse);
            }
        }
        let sgn = if lat >= 0.0 { 1.0 } else { -1.0 };
        let a_p = if locked {
            0.0
        } else {
            (sgn * (mon + 0.12 - med)).clamp(-0.9, 0.9)
        };
        let p_wet = if p > 0.0 {
            0.03 + 0.55 * (1.0 - math::exp(-p / 900.0))
        } else {
            0.0
        };
        let rh = if p <= 0.0 {
            (0.05f64 + 0.1 * if sea { 1.0 } else { 0.0 }).clamp(0.01, 0.2)
        } else {
            (0.32 + 0.42 * (1.0 - math::exp(-p / 700.0)) + if sea { 0.14 } else { 0.0 })
                .clamp(0.08, 0.92)
        };
        // Reference: day-night amplitudes are given for a 24 h day. Without a solar day (locked) a_d is 0 below.
        let rot_f = math::sqrt(self.cal.solar_h.unwrap_or(24.0) / 24.0).clamp(0.4, 5.0);
        let mut a_d =
            if sea { 0.6 } else { 6.0 } * rot_f * math::powf(press, -0.37).clamp(0.05, 25.0);
        if locked {
            a_d = 0.0;
        }
        a_d = a_d.min(150.0).min(0.45 * tm);
        let a_slow = a_d.min(0.15 * tm) * math::cos(pr);
        let (u, v) = self.prevailing(&c, lat, lon, hadley);
        let lapse_m = (lapse * 1e-3).max(1e-5);
        let t_sea = (c.tm + lapse_m * c.h).max(30.0);
        let p_s = ph::pressure_at_height_hpa(
            ph::HPA_PER_BAR * pl.pressure_bar,
            h,
            pl.gravity_g,
            t_sea,
            lapse_m,
            Some(0.72 * t_sea),
            pl.r_dry,
        );
        let t_limit = ph::saturation_temp_k(p_s);
        let ecc_k = if locked {
            0.0
        } else {
            tm * pl.eccentricity / 2.0 * if sea { ECC_SEA_DAMPING } else { 1.0 }
        };
        let t_top = tm + a.abs() + b.abs() + ecc_k.abs() + ANOMALY_BOUND * sigma_t + a_slow;
        Site {
            lat,
            lon,
            x: unit(lat, lon),
            east: [-math::sin(lr), math::cos(lr), 0.0],
            north: [-sinl * math::cos(lr), -sinl * math::sin(lr), math::cos(pr)],
            sea,
            h_m: h,
            tm_k: tm,
            a_k: a,
            b_k: b,
            lag_rad: season_lag(sea, self.cal.month_h, self.cal.year_h, locked),
            precip_y: p,
            sigma_t,
            sigma_p,
            a_p,
            monsoon: mon,
            p_wet,
            rh,
            a_d,
            a_slow,
            t_floor_k: t_floor,
            t_limit_k: t_limit,
            // Two suns can stand nearer than their mean: their heat is looked at hour by hour.
            phase_free: pl.pair.is_none() && t_top + PHASE_BAND_K < t_limit,
            liquid: p_s >= ph::TRIPLE_HPA,
            u,
            v,
            p_s_hpa: p_s,
            ecc_k,
        }
    }

    pub(super) fn prevailing(
        &self,
        c: &crate::weather::climate::CellSample,
        lat: f64,
        lon: f64,
        hadley: f64,
    ) -> (f64, f64) {
        let pl = &self.input.planet;
        let press = pl.pressure_bar.clamp(0.01, 5.0);
        let base = if c.sea { 5.5 } else { 3.5 } * math::powf(press, -0.2);
        if let (Some(u), Some(v)) = (c.wind_u, c.wind_v) {
            return (u, v);
        }
        if self.cal.locked {
            let x = unit(lat, lon - pl.substellar_lon_deg);
            // p4 7.1 fixed: both components vanish at the substellar point.
            if x[0] >= 0.999 {
                return (0.0, 0.0);
            }
            let (pr, lr) = (math::to_rad(lat), math::to_rad(lon - pl.substellar_lon_deg));
            let e = -math::sin(lr);
            let n = -math::sin(pr) * math::cos(lr);
            let mut m = math::hypot(e, n);
            if m == 0.0 {
                m = 1.0;
            }
            return (base * e / m, base * n / m);
        }
        let al = lat.abs();
        let sgn = if lat >= 0.0 { 1.0 } else { -1.0 };
        let rot = if pl.rotation_h > 0.0 { 1.0 } else { -1.0 };
        if al < hadley {
            (-base * rot, -0.45 * base * sgn)
        } else if al < 88.0f64.min(hadley * 2.0) {
            (base * rot, 0.35 * base * sgn)
        } else {
            (-0.7 * base * rot, -0.3 * base * sgn)
        }
    }

    // ------------------------------------------------------------------------------------ temperature

    pub(super) fn theta(&self, t: f64, lag: f64) -> f64 {
        2.0 * PI * (t / self.cal.year_h - 0.25) - lag
    }

    /// Mean anomaly of the orbit at weather hour t ([NEW] eccentric term).
    pub(super) fn mean_anomaly(&self, t: f64) -> f64 {
        self.m_eq + TAU * t / self.cal.year_h
    }

    pub(super) fn norm_mean(&self, s: &Site, t0: f64, t1: f64) -> f64 {
        let mid = 0.5 * (t0 + t1);
        let half = 0.5 * (t1 - t0);
        let w = TAU / self.cal.year_h;
        let th = self.theta(mid, s.lag_rad);
        let mut val = s.tm_k;
        if s.a_k != 0.0 {
            val += s.a_k * sinc(w * half) * math::cos(th);
        }
        if s.b_k != 0.0 {
            val += s.b_k * sinc(2.0 * w * half) * math::cos(2.0 * th);
        }
        if s.ecc_k != 0.0 {
            val += s.ecc_k * sinc(w * half) * math::cos(self.mean_anomaly(mid) - s.lag_rad);
        }
        if let Some(pair) = &self.input.planet.pair {
            let now = s.a_k * sinc(w * half) * math::cos(th)
                + s.b_k * sinc(2.0 * w * half) * math::cos(2.0 * th);
            val += pair.far_warmth_k(mid, s.tm_k, now, |x| {
                s.a_k * x + s.b_k * (2.0 * x * x - 1.0)
            });
        }
        val
    }

    pub(super) fn slow_diurnal(&self, s: &Site, t0: f64, t1: f64) -> f64 {
        let Some(sh) = self.cal.solar_h else {
            return 0.0;
        };
        if self.cal.fast_day || s.a_slow == 0.0 {
            return 0.0;
        }
        let w = TAU / sh;
        let half = 0.5 * (t1 - t0);
        if let Some(pair) = &self.input.planet.pair {
            let mid = 0.5 * (t0 + t1);
            return s.a_slow * sinc(w * half) * pair.day_course(s.lat, s.lon, mid, |_| 1.0);
        }
        let phase = TAU * (self.cal.spin * s.lon / 360.0 + self.cal.solar_phase0 - 0.625);
        s.a_slow * sinc(w * half) * math::cos(w * 0.5 * (t0 + t1) + phase)
    }

    pub(super) fn anomaly_mean(&self, s: &Site, t0: f64, t1: f64) -> f64 {
        s.sigma_t
            * (0.92 * self.f_temp.mean(s.x, t0, t1) - 0.40 * self.f_precip.mean(s.x, t0, t1)
                + 1.25 * self.f_block.mean(s.x, t0, t1))
    }

    pub(super) fn temp_mean_k(&self, s: &Site, t0: f64, t1: f64) -> f64 {
        self.norm_mean(s, t0, t1) + self.anomaly_mean(s, t0, t1) + self.slow_diurnal(s, t0, t1)
    }

    // ------------------------------------------------------------------------------------ precipitation

    pub(super) fn precip_norm(&self, s: &Site, t0: f64, t1: f64) -> f64 {
        if s.precip_y <= 0.0 {
            return 0.0;
        }
        let mid = 0.5 * (t0 + t1);
        let half = 0.5 * (t1 - t0);
        let w = TAU / self.cal.year_h;
        let cosv = sinc(w * half) * math::cos(self.theta(mid, s.lag_rad));
        s.precip_y / JULIAN_YEAR_H * (t1 - t0) * (1.0 + s.a_p * cosv)
    }

    pub(super) fn precip_month(&self, s: &Site, t0: f64, t1: f64) -> f64 {
        let norm = self.precip_norm(s, t0, t1);
        if norm <= 0.0 {
            return 0.0;
        }
        let z = self.f_precip.mean(s.x, t0, t1);
        // p4 7.2 fixed: the normaliser uses the real month length.
        let log_norm = self.f_precip.log_norm(s.sigma_p, t1 - t0);
        let mut total = norm * math::exp(s.sigma_p * z - log_norm);
        if !s.phase_free {
            total *= ((s.t_limit_k - self.temp_mean_k(s, t0, t1)) / PHASE_BAND_K).clamp(0.0, 1.0);
        }
        total
    }

    pub(super) fn spi3(&self, s: &Site, t1: f64) -> f64 {
        self.f_precip.mean(s.x, t1 - 3.0 * self.cal.month_h, t1) / math::sqrt(self.v3)
    }

    // ------------------------------------------------------------------------------------ storms

    pub(super) fn born_on(&self, day: i64) -> Arc<Vec<Storm>> {
        if let Some(v) = self.lock().born.get(&day) {
            return Arc::clone(v);
        }
        let v = Arc::new(self.storms.generate(day, self.cal.month_h, self.cal.locked));
        self.lock().born.insert(day, Arc::clone(&v));
        v
    }

    pub(super) fn active_at(&self, t: f64) -> Vec<(ActiveStorm, Arc<Vec<Storm>>, usize)> {
        let mut out = Vec::new();
        for day in self.storms.birth_days_for(t) {
            let born = self.born_on(day);
            for i in 0..born.len() {
                if let Some(a) = storms::prepare(&born[i], t, self.storms.radius_km(), (day, i)) {
                    out.push((a, Arc::clone(&born), i));
                }
            }
        }
        out
    }

    /// Active storms at storm sample index k, shared across sites. Identical to active_at(k * sample_h).
    pub(super) fn active_sample(&self, k: i64) -> ActiveSet {
        if let Some(v) = self.lock().active.get(&k) {
            return Arc::clone(v);
        }
        let v = Arc::new(self.active_at(k as f64 * self.cal.sample_h));
        self.lock().active.insert(k, Arc::clone(&v));
        v
    }

    pub(super) fn sample(&self, s: &Site, k: i64) -> StormEffect {
        let key = (Self::key_of(s), k);
        if let Some(v) = self.lock().samples.get(&key) {
            return *v;
        }
        let act = self.active_sample(k);
        let pairs: Vec<(ActiveStorm, &Storm)> =
            act.iter().map(|(a, v, i)| (a.clone(), &v[*i])).collect();
        let v = storms::effect(&pairs, s.x, s.east, s.north);
        self.lock().samples.insert(key, v);
        v
    }

    /// Storms born on a weather day.
    pub fn storms_born_on(&self, day: i64) -> Arc<Vec<Storm>> {
        self.born_on(day)
    }

    /// Storms active at weather hour t, sorted by id.
    pub fn storms_at(&self, t_h: f64) -> SkyResult<Vec<StormListing>> {
        let t = fin(t_h, "t_h")?;
        let mut rows: Vec<StormListing> = self
            .active_at(t)
            .iter()
            .map(|(a, v, i)| storms::listing_row(a, &v[*i]))
            .collect();
        rows.sort_by_key(|r| r.id);
        Ok(rows)
    }

    // ------------------------------------------------------------------------------------ month core

    pub(super) fn month_core(&self, s: &Site, month: i64) -> Arc<MonthCore> {
        let key = (Self::key_of(s), month);
        if let Some(v) = self.lock().months.get(&key) {
            return Arc::clone(v);
        }
        let v = Arc::new(self.build_month_core(s, month));
        self.lock().months.insert(key, Arc::clone(&v));
        v
    }

    pub(super) fn build_month_core(&self, s: &Site, month: i64) -> MonthCore {
        let d0 = self.cal.month_start(month);
        let d1 = self.cal.month_start(month + 1);
        let n = (d1 - d0).max(1) as usize;
        let dh = f64::from(self.cal.day_h);
        let ns = i64::from(self.cal.samples_per_day);
        let (t0, t1) = (d0 as f64 * dh, d1 as f64 * dh);
        let mut temps = Vec::with_capacity(n);
        let mut raw = Vec::with_capacity(n);
        let mut rains = Vec::with_capacity(n);
        let mut gs = Vec::with_capacity(n);
        for i in 0..n {
            let day = d0 + i as i64;
            let a = day as f64 * dh;
            temps.push(self.temp_mean_k(s, a, a + dh));
            let smp: Vec<StormEffect> = (0..=ns).map(|j| self.sample(s, day * ns + j)).collect();
            let nsf = ns as f64;
            let sum_t: f64 = smp.iter().map(|v| v.d_t).sum();
            let sum_r: f64 = smp.iter().map(|v| v.rain_mm_h).sum();
            raw.push((sum_t - 0.5 * (smp[0].d_t + smp[ns as usize].d_t)) / nsf);
            rains.push(
                ((sum_r - 0.5 * (smp[0].rain_mm_h + smp[ns as usize].rain_mm_h)) / nsf - 0.22)
                    .max(0.0),
            );
            gs.push(self.f_wet.value(s.x, a + 0.5 * dh));
        }
        let mean_raw = mean(&raw);
        let bumps: Vec<f64> = (0..n)
            .map(|i| math::sin(PI * (i as f64 + 0.5) / n as f64))
            .collect();
        let bm = mean(&bumps);
        let mut smooth: Vec<f64> = (0..n)
            .map(|i| temps[i] - mean_raw * bumps[i] / bm)
            .collect();
        let mut tbar: Vec<f64> = (0..n).map(|i| smooth[i] + raw[i]).collect();
        let low = tbar.iter().copied().fold(f64::INFINITY, f64::min);
        if low < s.t_floor_k {
            let mt = mean(&tbar);
            tbar = floor_block(&tbar, mt, low, s.t_floor_k);
            smooth = (0..n).map(|i| tbar[i] - raw[i]).collect();
        }
        let total = self.precip_month(s, t0, t1);
        let p_norm = self.precip_norm(s, t0, t1);
        let ratio = if p_norm > 0.0 { total / p_norm } else { 0.0 };
        let pw = if p_norm > 0.0 {
            (s.p_wet
                * math::sqrt(ratio.max(0.0))
                * (p_norm / (s.precip_y / JULIAN_YEAR_H * (t1 - t0)).max(1e-12)))
            .clamp(0.005, 0.92)
        } else {
            0.0
        };
        let thr = if pw > 0.0 {
            math::norm_inv(1.0 - pw)
        } else {
            9.0
        };
        let mut conv: Vec<f64> = gs.iter().map(|g| (g - thr).max(0.0)).collect();
        let allowed: Vec<bool> = (0..n)
            .map(|i| s.phase_free || tbar[i] < s.t_limit_k)
            .collect();
        let mut weights: Vec<f64> = (0..n)
            .map(|i| {
                if allowed[i] {
                    conv[i] + 1.2 * rains[i]
                } else {
                    0.0
                }
            })
            .collect();
        let mut sw: f64 = weights.iter().sum();
        if total > 0.0 && sw <= 0.0 {
            let best = (0..n)
                .filter(|&i| allowed[i])
                .max_by(|&i, &j| gs[i].total_cmp(&gs[j]).then(j.cmp(&i)));
            if let Some(b) = best {
                weights[b] = 1.0;
                conv[b] = 1.0;
                sw = 1.0;
            }
        }
        let precip: Vec<f64> = weights
            .iter()
            .map(|w| if sw > 0.0 { total * w / sw } else { 0.0 })
            .collect();
        // Air that is moister than the climate's was cooled by the water it took up. The mean of the month already holds its wet days, so the other days are warmer.
        if self.cmap.wet {
            let air = self.moist_air();
            let cooled: Vec<f64> = (0..n)
                .map(|i| {
                    let tc = tbar[i] - 273.15;
                    let has = self.vapour_left(s, d0 + i as i64, tbar[i]);
                    let e = (s.rh * has * ph::es_hpa(tc)).min(0.5 * s.p_s_hpa);
                    tc - air
                        .moisten(tc, e, s.p_s_hpa, RAIN_RH, Self::wet_part(precip[i]))
                        .0
                })
                .collect();
            let back = mean(&cooled);
            for i in 0..n {
                tbar[i] += back - cooled[i];
                smooth[i] += back - cooled[i];
            }
            let low = tbar.iter().copied().fold(f64::INFINITY, f64::min);
            if low < s.t_floor_k {
                tbar = floor_block(&tbar, mean(&tbar), low, s.t_floor_k);
                smooth = (0..n).map(|i| tbar[i] - raw[i]).collect();
            }
        }
        MonthCore {
            d0,
            tbar,
            smooth,
            precip,
            conv,
        }
    }

    // ------------------------------------------------------------------------------------ days and hours

    pub(super) fn smooth_day(&self, s: &Site, day: i64) -> f64 {
        let mc = self.month_core(s, self.cal.month_of_day(day));
        mc.smooth[(day - mc.d0) as usize]
    }

    /// \[NEW\] What is left of the relative humidity of the climate on a day of the mean `t_k`, 0..=1. Air that is warmer than
    /// its season has found no more water for it: the vapour stays and only the saturation rises.
    pub(super) fn vapour_left(&self, s: &Site, day: i64, t_k: f64) -> f64 {
        let dh = f64::from(self.cal.day_h);
        let a = day as f64 * dh;
        ph::same_vapour(self.norm_mean(s, a, a + dh) - 273.15, t_k - 273.15)
    }

    /// How much of a day with so many mm of rain is wet, 0..=1.
    pub(super) fn wet_part(p_day: f64) -> f64 {
        if p_day > 0.0 {
            p_day / (p_day + 3.0)
        } else {
            0.0
        }
    }

    /// (mean storm cloud, relative humidity) of a day with p_day mm of rain (p4 3.10). `has` is the part of the humidity of
    /// the climate its air came with ([`Self::vapour_left`]); rain gives it the rest.
    pub(super) fn day_moisture(&self, s: &Site, day: i64, p_day: f64, has: f64) -> (f64, f64) {
        let ns = i64::from(self.cal.samples_per_day);
        let mean_cl = (0..ns)
            .map(|j| self.sample(s, day * ns + j).cloud)
            .sum::<f64>()
            / ns as f64;
        let wet = Self::wet_part(p_day);
        let rained = s.rh + 0.12 * wet + 0.25 * mean_cl - 0.04;
        (
            mean_cl,
            (rained - s.rh * (1.0 - has) * (1.0 - wet)).clamp(0.03, 0.97),
        )
    }

    pub(super) fn day_base(&self, s: &Site, day: i64) -> (f64, f64, f64) {
        let key = (Self::key_of(s), day);
        if let Some(v) = self.lock().bases.get(&key) {
            return *v;
        }
        let mc = self.month_core(s, self.cal.month_of_day(day));
        let i = (day - mc.d0) as usize;
        let (mean_cl, rh_day) =
            self.day_moisture(s, day, mc.precip[i], self.vapour_left(s, day, mc.tbar[i]));
        let cloud0 = (0.12 + 0.75 * s.rh * s.rh + 0.10 * mc.conv[i].min(2.0)).clamp(0.02, 0.95);
        let es = ph::es_hpa(mc.tbar[i] - 273.15);
        let e_day = if self.cmap.wet {
            rh_day * es
        } else {
            0.15 * es
        };
        let amp = 1.0 - 0.6 * (cloud0 + mean_cl).clamp(0.0, 1.0);
        let v = (e_day, cloud0, amp);
        self.lock().bases.insert(key, v);
        v
    }

    pub(super) fn phase_at(&self, s: &Site, moment: f64) -> f64 {
        match self.cal.solar_phase(moment, s.lon) {
            Some(p) => p,
            None => pymod(moment / f64::from(self.cal.day_h) + s.lon / 360.0, 1.0),
        }
    }

    /// Declination at weather hour t (shared astronomy; eccentric orbits use the true longitude).
    pub(super) fn declination(&self, t: f64) -> f64 {
        let pl = &self.input.planet;
        let frac = pymod(t / self.cal.year_h, 1.0);
        let (lam, _) = crate::astro::solar_longitude_at_year_fraction(
            frac,
            pl.eccentricity,
            math::to_rad(pl.perihelion_deg),
        );
        crate::astro::declination(math::to_rad(pl.obliquity_deg), lam)
    }

    pub(super) fn across(f: &DayFields, n: usize, x: f64) -> f64 {
        let pick = |b: &(f64, f64, f64)| match n {
            0 => b.0,
            1 => b.1,
            _ => b.2,
        };
        let base = pick(&f.base);
        let other = if x < 0.0 {
            pick(&f.before)
        } else {
            pick(&f.after)
        };
        base + x.abs() * (other - base)
    }

    pub(super) fn fields(&self, s: &Site, day: i64) -> Arc<DayFields> {
        let key = (Self::key_of(s), day);
        if let Some(v) = self.lock().fields.get(&key) {
            return Arc::clone(v);
        }
        let v = Arc::new(self.build_fields(s, day));
        self.lock().fields.insert(key, Arc::clone(&v));
        v
    }

    pub(super) fn build_fields(&self, s: &Site, day: i64) -> DayFields {
        let month = self.cal.month_of_day(day);
        let mc = self.month_core(s, month);
        let i = (day - mc.d0) as usize;
        let tbar = mc.tbar[i];
        let p_day = mc.precip[i];
        let conv = mc.conv[i];
        let d = self.cal.day_h as usize;
        let dh = f64::from(self.cal.day_h);
        let ns = i64::from(self.cal.samples_per_day);
        let smp: Vec<StormEffect> = (0..=ns).map(|j| self.sample(s, day * ns + j)).collect();
        let mut f = DayFields {
            month,
            temps: Vec::with_capacity(d),
            rain: Vec::new(),
            rate: Vec::with_capacity(d),
            shower: Vec::with_capacity(d),
            us: Vec::with_capacity(d),
            vs: Vec::with_capacity(d),
            dps: Vec::with_capacity(d),
            cls: Vec::with_capacity(d),
            fronts: Vec::with_capacity(d),
            kinds: Vec::with_capacity(d),
            winds: Vec::with_capacity(d),
            base: self.day_base(s, day),
            before: self.day_base(s, day - 1),
            after: self.day_base(s, day + 1),
        };
        let mid_t = mc.smooth[i];
        let left = 0.5 * (self.smooth_day(s, day - 1) + mid_t);
        let right = 0.5 * (mid_t + self.smooth_day(s, day + 1));
        let delta = right - left;
        let curve = 6.0 * (mid_t - 0.5 * (left + right));
        let mut shape = Vec::with_capacity(d);
        let drag = if s.sea { 1.0 } else { 0.72 };
        for h in 0..d {
            let t = day as f64 * dh + h as f64 + 0.5;
            let pos = (t - day as f64 * dh) / self.cal.sample_h;
            let j = (pos.floor() as usize).min(ns as usize - 1);
            let fr = pos - j as f64;
            let (a, b) = (&smp[j], &smp[j + 1]);
            let mix = |x: f64, y: f64| x + fr * (y - x);
            let frac = self.phase_at(s, t);
            let xi = (h as f64 + 0.5) / dh;
            let mut val = mix(a.d_t, b.d_t) + left + xi * (delta + curve * (1.0 - xi)) - mid_t;
            if self.cal.fast_day && !self.cal.locked {
                let force = |decl: f64| (ph::diurnal_forcing(s.lat, decl) / DIURNAL_REF).min(1.25);
                let size = s.a_d * Self::across(&f, 2, xi - 0.5);
                val += match &self.input.planet.pair {
                    Some(pair) => {
                        size * self.cal.hour_avg
                            * pair.day_course(s.lat, s.lon, t, |sun| force(sun.decl_rad))
                    }
                    None => {
                        size * force(self.declination(t))
                            * self.cal.hour_avg
                            * math::cos(TAU * (frac - 0.625))
                    }
                };
            } else if !self.cal.locked {
                val += self.slow_diurnal(s, t - 0.5, t + 0.5);
            }
            shape.push(val);
            let after = if s.sea {
                math::exp(0.7 * math::cos(TAU * (frac - 0.2)))
            } else {
                math::exp(1.6 * math::cos(TAU * (frac - 0.67)))
            };
            let steady = mix(a.rain_mm_h, b.rain_mm_h);
            let rate = steady + conv * after;
            f.rate.push(rate);
            f.us.push(s.u + drag * mix(a.du, b.du));
            f.vs.push(s.v + drag * mix(a.dv, b.dv));
            f.dps.push(mix(a.d_p, b.d_p));
            f.cls.push(mix(a.cloud, b.cloud));
            let near = if fr < 0.5 { a } else { b };
            f.shower.push(if near.kind == Some(StormKind::Tropical) {
                1.0
            } else if rate > 0.0 {
                conv * after / rate
            } else {
                0.0
            });
            f.fronts.push(near.front);
            f.kinds.push(near.kind);
            f.winds.push(mix(a.best_wind, b.best_wind));
        }
        let ms = mean(&shape);
        let mut temps: Vec<f64> = shape.iter().map(|v| tbar + v - ms).collect();
        let low = temps.iter().copied().fold(f64::INFINITY, f64::min);
        if low < s.t_floor_k {
            temps = floor_block(&temps, tbar, low, s.t_floor_k);
        }
        if !s.phase_free {
            for h in 0..d {
                if temps[h] >= s.t_limit_k {
                    f.rate[h] = 0.0;
                }
            }
        }
        let top = f.rate.iter().copied().fold(0.0, f64::max);
        let kept: Vec<f64> = f
            .rate
            .iter()
            .map(|&r| {
                if top > 0.0 && r >= 0.4 * top {
                    (r / top) * (r / top)
                } else {
                    0.0
                }
            })
            .collect();
        let sr: f64 = kept.iter().sum();
        let mut rain: Vec<f64> = kept
            .iter()
            .map(|r| if sr > 0.0 { p_day * r / sr } else { 0.0 })
            .collect();
        if p_day > 0.0 && sr <= 0.0 {
            if s.phase_free {
                rain = vec![p_day / dh; d];
            } else {
                let cold = (0..d)
                    .min_by(|&x, &y| temps[x].total_cmp(&temps[y]).then(x.cmp(&y)))
                    .unwrap_or(0);
                rain = (0..d)
                    .map(|n| if n == cold { p_day } else { 0.0 })
                    .collect();
            }
        }
        f.temps = temps;
        f.rain = rain;
        f
    }
}
