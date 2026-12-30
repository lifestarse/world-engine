//! Mean motions, periods, positions and velocities of bodies, orbit stability, star luminosity, obliquity and climate forcing.

use super::*;

impl StarSystem {
    /// \[NEW\] Mean motion of a planet's mean longitude at t, rad/yr (catalogue/Kepler n plus
    /// the secular and calibrated corrections).
    pub fn mean_motion_rad_yr(&self, name: &str, t_yr: f64) -> AstroResult<f64> {
        let p = self.planet(name)?;
        let mut n = (p.n_deg_yr + p.n_calibration_deg_yr) * DEG;
        if p.rates_per_yr.is_none() {
            let m = self.secular_at(t_yr);
            n += m
                .names
                .iter()
                .position(|x| *x == p.name)
                .and_then(|i| m.dn_rad_yr.get(i))
                .copied()
                .unwrap_or(0.0);
        }
        Ok(n)
    }

    /// \[NEW\] (p2 7.12) Feed an N-body mean-motion calibration back into the analytic model.
    ///
    /// `scales` are the initial a-scales of [`calibrate_mean_motions`](super::nbody) (feature
    /// "nbody"): an unscaled N-body run drifts against the model at d(lambda)/dt = (3/2) n (scale - 1)
    /// (inverse of scale *= 1 + (2/3) slope / n, p2 3.18), so that rate is added to the planet's
    /// mean longitude. A scale that is not finite and > 0 is an error, as in `NBodyOpts::a_scale`.
    /// Pure: returns a new system.
    pub fn with_mean_motion_calibration(
        &self,
        scales: &BTreeMap<String, f64>,
    ) -> AstroResult<StarSystem> {
        let mut new = self.clone();
        for (name, &scale) in scales {
            let n = self.mean_motion_rad_yr(name, 0.0)?;
            let scale = positive("a_scale", scale)?;
            let i = new.planet_index(name)?;
            new.planets[i].n_calibration_deg_yr += 1.5 * n * (scale - 1.0) / DEG;
        }
        new.check_finite()?;
        Ok(new)
    }

    pub(super) fn moon_rate_rad(&self, m: &Moon) -> AstroResult<f64> {
        Ok(match m.n_deg_yr {
            Some(n) => n * DEG,
            None => {
                let parent = self.planet(&m.parent)?;
                let a_m = m.a_km * 1000.0;
                let gm = G_SI * (parent.mass_kg + m.mass_kg);
                YEAR_S * math::sqrt(gm / (a_m * a_m * a_m))
            }
        })
    }

    /// Moon position (and velocity) relative to its planet, AU and AU/yr (p2 3.9).
    pub fn moon_relative_state(
        &self,
        m: &Moon,
        t_yr: f64,
    ) -> AstroResult<super::super::kepler::StateVec> {
        let n = self.moon_rate_rad(m)?;
        let dt = t_yr - m.born_yr.unwrap_or(0.0);
        let a_au = (m.a_km + m.a_dot_km_per_yr * dt).max(1e-3) / AU_KM;
        let l = m.l_deg * DEG + n * dt;
        let varpi = (m.varpi_deg + m.varpi_rate_deg_yr * dt) * DEG;
        let node = (m.node_deg + m.node_rate_deg_yr * dt) * DEG;
        let mu = n * n * a_au * a_au * a_au;
        Ok(state_raw(
            a_au,
            m.e,
            m.i_deg * DEG,
            node,
            varpi - node,
            l - varpi,
            mu,
        ))
    }

    pub fn moon_relative(&self, m: &Moon, t_yr: f64) -> AstroResult<[f64; 3]> {
        let n = self.moon_rate_rad(m)?;
        let dt = t_yr - m.born_yr.unwrap_or(0.0);
        let a_au = (m.a_km + m.a_dot_km_per_yr * dt).max(1e-3) / AU_KM;
        let l = m.l_deg * DEG + n * dt;
        let varpi = (m.varpi_deg + m.varpi_rate_deg_yr * dt) * DEG;
        let node = (m.node_deg + m.node_rate_deg_yr * dt) * DEG;
        Ok(position_raw(
            a_au,
            m.e,
            m.i_deg * DEG,
            node,
            varpi - node,
            l - varpi,
            1e-13,
        ))
    }

    pub(super) fn moon_alive_checked<'a>(
        &'a self,
        name: &str,
        t: f64,
    ) -> AstroResult<Option<&'a Moon>> {
        match self.moon(name) {
            Some(m) if m.born_yr.is_some_and(|b| t < b) => Err(AstroError::NotYetBorn {
                name: name.to_string(),
                t,
            }),
            other => Ok(other),
        }
    }

    /// Heliocentric position, AU, ecliptic J2000.
    pub fn position(&self, name: &str, t_yr: f64, detail: Detail) -> AstroResult<[f64; 3]> {
        let t = check_time(t_yr)?;
        if let Some(m) = self.moon_alive_checked(name, t)? {
            let base = self.position(&m.parent, t, detail)?;
            return Ok(v3::add(base, self.moon_relative(m, t)?));
        }
        let p = self.planet(name)?;
        let el = self.planet_elements(name, t, detail)?;
        let mut x = position_raw(el.a, el.e, el.inc, el.node, el.argp, el.mean_anomaly, 1e-13);
        if p.barycenter {
            for m in self
                .moons
                .iter()
                .filter(|m| m.parent == p.name && !m.born_yr.is_some_and(|b| t < b))
            {
                let f = m.mass_kg / (p.mass_kg + m.mass_kg);
                x = v3::sub(x, v3::scale(self.moon_relative(m, t)?, f));
            }
        }
        Ok(x)
    }

    /// \[NEW\] Heliocentric velocity, AU/yr: analytic Kepler velocity of the mean orbit (element drift
    /// neglected) plus the moon terms.
    pub fn velocity(&self, name: &str, t_yr: f64) -> AstroResult<[f64; 3]> {
        let t = check_time(t_yr)?;
        if let Some(m) = self.moon_alive_checked(name, t)? {
            return Ok(v3::add(
                self.velocity(&m.parent, t)?,
                self.moon_relative_state(m, t)?.v,
            ));
        }
        let p = self.planet(name)?;
        let el = self.planet_elements(name, t, Detail::Fine)?;
        let n = self.mean_motion_rad_yr(name, t)?;
        let mu = n * n * el.a * el.a * el.a;
        let mut v = state_raw(el.a, el.e, el.inc, el.node, el.argp, el.mean_anomaly, mu).v;
        if p.barycenter {
            for m in self
                .moons
                .iter()
                .filter(|m| m.parent == p.name && !m.born_yr.is_some_and(|b| t < b))
            {
                let f = m.mass_kg / (p.mass_kg + m.mass_kg);
                v = v3::sub(v, v3::scale(self.moon_relative_state(m, t)?.v, f));
            }
        }
        Ok(v)
    }

    /// Positions: the focus planet (or the parent of a focus moon) and its moons fine, others coarse.
    pub fn snapshot(&self, t_yr: f64, focus: Option<&str>) -> AstroResult<Snapshot> {
        let focus = focus.unwrap_or(&self.home).to_string();
        let parent = match self.moon(&focus) {
            Some(m) => m.parent.clone(),
            None => self.planet(&focus)?.name.clone(),
        };
        let mut bodies = BTreeMap::new();
        for p in &self.planets {
            if !self.alive(&p.name, t_yr) {
                continue;
            }
            let detail = if p.name == parent {
                Detail::Fine
            } else {
                Detail::Coarse
            };
            bodies.insert(
                p.name.clone(),
                SnapshotBody {
                    xyz_au: self.position(&p.name, t_yr, detail)?,
                    detail,
                },
            );
        }
        for m in self
            .moons
            .iter()
            .filter(|m| m.parent == parent && self.alive(&m.name, t_yr))
        {
            bodies.insert(
                m.name.clone(),
                SnapshotBody {
                    xyz_au: self.position(&m.name, t_yr, Detail::Fine)?,
                    detail: Detail::Fine,
                },
            );
        }
        Ok(Snapshot {
            t_yr,
            focus,
            bodies,
        })
    }

    /// Spacing of planets i and i+1 in mutual Hill radii.
    pub fn hill_spacing(&self, i: usize) -> f64 {
        let (p1, p2) = (&self.planets[i], &self.planets[i + 1]);
        (p2.a_au - p1.a_au)
            / mutual_hill(
                p1.a_au,
                p1.mass_msun,
                p2.a_au,
                p2.mass_msun,
                self.star.mass_msun,
            )
    }

    pub fn secular_e_bounds(&self) -> Vec<f64> {
        self.secular.e_bounds()
    }

    /// No overlap of neighbouring orbits at the secular maximum of e (with a Hill margin).
    pub fn secular_stable(&self) -> bool {
        let b = self.secular_e_bounds();
        let ps = &self.planets;
        // A long orbit of its own, as a throw leaves it, is no danger; what the others add must stay small.
        if (b.iter().zip(ps)).any(|(x, p)| x - p.e > SECULAR_E_LIMIT) {
            return false;
        }
        (0..ps.len().saturating_sub(1)).all(|i| {
            let hill = mutual_hill(
                ps[i].a_au,
                ps[i].mass_msun,
                ps[i + 1].a_au,
                ps[i + 1].mass_msun,
                self.star.mass_msun,
            );
            ps[i].a_au * (1.0 + b[i]) + SECULAR_HILL_MARGIN * hill
                < ps[i + 1].a_au * (1.0 - b[i + 1])
        })
    }

    /// Obliquity of the spin planet at t, rad, continued across secular segments.
    pub fn obliquity_rad(&self, t_yr: f64) -> AstroResult<f64> {
        let name = &self.spin.planet;
        let mut eps_at = self.spin.obliquity_deg * DEG;
        let mut t_at = 0.0;
        let mut model = &self.secular;
        for seg in self.segments.iter().filter(|s| s.epoch_yr <= t_yr) {
            let idx = model
                .names
                .iter()
                .position(|n| n == name)
                .ok_or(AstroError::BadParam("spin planet destroyed"))?;
            eps_at = secular::obliquity_from(model, idx, &self.spin, eps_at, t_at, seg.epoch_yr);
            t_at = seg.epoch_yr;
            model = seg;
        }
        let idx = model
            .names
            .iter()
            .position(|n| n == name)
            .ok_or(AstroError::BadParam("spin planet destroyed"))?;
        Ok(secular::obliquity_from(
            model, idx, &self.spin, eps_at, t_at, t_yr,
        ))
    }

    /// Orbital forcing of the ice-age cycles for the spin planet (p2 3.10).
    pub fn climate_forcing(
        &self,
        t_yr: f64,
        latitude_deg: f64,
        solar_constant: Option<f64>,
    ) -> AstroResult<ClimateForcing> {
        let t = check_time(t_yr)?;
        let lat = crate::error::in_range("latitude_deg", latitude_deg, -90.0, 90.0)?;
        let p = self.planet(&self.spin.planet)?;
        let s = match solar_constant {
            Some(s) => crate::error::positive("solar_constant", s)?,
            None => {
                super::super::consts::SOLAR_CONSTANT_W_M2 * self.luminosity_at(t)
                    / (p.a_au * p.a_au)
            }
        };
        let model = self.secular_at(t);
        let idx = model
            .names
            .iter()
            .position(|n| *n == p.name)
            .ok_or(AstroError::BadParam("spin planet destroyed"))?;
        let (z, _) = model.state(idx, t);
        let eps = self.obliquity_rad(t)?;
        let reliable = secular::obliquity_resonances(model, idx, &self.spin).is_empty();
        Ok(secular::forcing_from(
            z, eps, &self.spin, t, lat, s, reliable,
        ))
    }

    pub fn forcing_series(
        &self,
        t0: f64,
        t1: f64,
        step: f64,
        latitude_deg: f64,
    ) -> AstroResult<Vec<ClimateForcing>> {
        if !(step > 0.0 && step.is_finite()) {
            return Err(AstroError::BadParam("step must be positive"));
        }
        let span = number("t1", t1)? - number("t0", t0)?;
        let count = (f64::floor(span / step + 1e-9) as i64 + 1).max(0) as usize;
        (0..count)
            .map(|i| self.climate_forcing(t0 + i as f64 * step, latitude_deg, None))
            .collect()
    }

    pub fn cycle_periods(&self, top: usize) -> AstroResult<CyclePeriods> {
        Ok(secular::cycle_periods(
            &self.secular,
            self.planet_index(&self.spin.planet)?,
            &self.spin,
            top,
        ))
    }

    pub fn obliquity_resonances(&self) -> AstroResult<Vec<ObliquityResonance>> {
        Ok(secular::obliquity_resonances(
            &self.secular,
            self.planet_index(&self.spin.planet)?,
            &self.spin,
        ))
    }

    /// Luminosity of the star at t (years from the system epoch), Lsun: from the evolving host star
    /// of `stars` when the system has one, else the stored epoch value.
    pub fn luminosity_at(&self, t_yr: f64) -> f64 {
        match (&self.star.host, self.star.epoch_cosmic_yr) {
            (Some(h), Some(e0)) => {
                let at = |h: &HostStar| h.state_at(e0 + t_yr).map(|s| s.luminosity_lsun);
                let second = (self.star.partner.as_ref())
                    .filter(|p| p.near)
                    .map_or(Ok(0.0), |p| at(&p.host));
                at(h)
                    .and_then(|l| Ok(l + second?))
                    .unwrap_or(self.star.luminosity_lsun)
            }
            _ => self.star.luminosity_lsun,
        }
    }

    /// Instantaneous gravitational parameter of a planet's orbit around the star, AU^3/yr^2.
    pub fn mu_planet(&self, name: &str) -> AstroResult<f64> {
        Ok(MU_SUN * (self.star.mass_msun + self.planet(name)?.mass_msun))
    }

    /// Mean motion check helper: period of a planet's mean longitude, yr.
    pub fn planet_period_yr(&self, name: &str) -> AstroResult<f64> {
        Ok(360.0 / self.planet(name)?.n_deg_yr.abs())
    }

    /// Period of a moon around its planet, yr.
    pub fn moon_period_yr(&self, name: &str) -> AstroResult<f64> {
        let m = self
            .moon(name)
            .ok_or_else(|| AstroError::UnknownBody(name.to_string()))?;
        Ok(TWO_PI / self.moon_rate_rad(m)?)
    }
}
