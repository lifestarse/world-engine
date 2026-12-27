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

    pub(in super::super) fn moon_rate_rad(&self, m: &Moon) -> AstroResult<f64> {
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

    pub(in super::super) fn moon_alive_checked<'a>(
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
        if b.iter().any(|&x| x > SECULAR_E_LIMIT) {
            return false;
        }
        let ps = &self.planets;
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
            None => 1361.0 * self.luminosity_at(t) / (p.a_au * p.a_au),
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

    pub(in super::super) fn event_id(t: f64, target: &str, o: &CollisionOutcome) -> String {
        let h = Stream::root(WorldSeed(0))
            .domain(domains::ORBITS_EVENT_ID)
            .sub((F64Bits(t), target, o.regime.name()))
            .sub((
                F64Bits(o.largest_mass_kg),
                F64Bits(o.second_mass_kg),
                F64Bits(o.new_moon_mass_kg),
                F64Bits(o.ring_mass_kg),
            ))
            .sub((
                F64Bits(o.target_mass_after_kg),
                F64Bits(o.impactor_mass_after_kg),
            ))
            .u64_at(0);
        format!("{h:016x}")[..12].to_string()
    }

    /// Record a collision (p2 3.17, improved per 7.4/7.10): the target's mass changes by the
    /// outcome's ratio of masses (so events chain), destroyed impactors stop existing from t, an
    /// impact-born moon is added, and planet changes start a new secular segment. Pure function.
    pub fn apply_collision(
        &self,
        target: &str,
        outcome: &CollisionOutcome,
        t_yr: f64,
        impactor: Option<&str>,
    ) -> AstroResult<(StarSystem, Vec<OrbitEvent>)> {
        let t = check_time(t_yr)?;
        if !self.alive(target, t) {
            return Err(AstroError::UnknownBody(target.to_string()));
        }
        if let Some(i) = impactor {
            if i == target || !self.alive(i, t) {
                return Err(AstroError::UnknownBody(i.to_string()));
            }
        }
        let mut new = self.clone();
        // Identical repeats (same time, target and outcome) get an ordinal suffix so a second
        // application is recorded rather than deduplicated away (review fix). The ordinal counts
        // prior identical events, so it does not depend on the order distinct events arrive.
        let base = StarSystem::event_id(t, target, outcome);
        let prefix = format!("{base}~");
        let repeats = self
            .events
            .iter()
            .filter(|e| !e.id.ends_with("-i") && (e.id == base || e.id.starts_with(&prefix)))
            .count();
        let id = if repeats == 0 {
            base
        } else {
            format!("{base}~{repeats}")
        };
        let factor = if outcome.target_mass_before_kg > 0.0 {
            outcome.target_mass_after_kg / outcome.target_mass_before_kg
        } else {
            1.0
        };
        let mut written = Vec::new();
        let mut ev = OrbitEvent {
            id: id.clone(),
            t_yr: t,
            target: target.to_string(),
            regime: outcome.regime,
            mass_after_kg: 0.0,
            mass_factor: factor,
            new_moon: None,
            ring_mass_kg: None,
            destroyed: None,
            impact_on: None,
        };
        if outcome.new_moon_mass_kg > 0.0 {
            let mut r = self
                .stream()
                .domain(domains::ORBITS_IMPACT_MOON)
                .sub((target, id.as_str()))
                .seq();
            let mass = outcome.new_moon_mass_kg;
            let radius = math::cbrt(3.0 * mass / (4.0 * math::PI * 3300.0)) / 1000.0;
            let name = format!("{target}-impact-{}", &id[..8]);
            let r_target = self.radius_at(target, t)?;
            let a_km = outcome.new_moon_a_km.unwrap_or(3.8 * r_target);
            let (e, i_deg) = (0.05 * r.unit(), 3.0 * r.unit());
            let (l, w, n) = (
                r.range_f64(0.0, 360.0),
                r.range_f64(0.0, 360.0),
                r.range_f64(0.0, 360.0),
            );
            new.moons.push(Moon {
                name: name.clone(),
                parent: target.to_string(),
                a_km,
                e,
                i_deg,
                l_deg: l,
                varpi_deg: w,
                node_deg: n,
                mass_kg: mass,
                radius_km: radius,
                varpi_rate_deg_yr: 0.0,
                node_rate_deg_yr: 0.0,
                n_deg_yr: None,
                born_yr: Some(t),
                phase_nominal: false,
                a_dot_km_per_yr: 0.0,
            });
            ev.new_moon = Some(name);
        }
        if outcome.ring_mass_kg > 0.0 {
            ev.ring_mass_kg = Some(outcome.ring_mass_kg);
        }
        written.push(ev.clone());
        new.events.push(ev);
        if let Some(imp) = impactor {
            let f = if outcome.impactor_mass_before_kg > 0.0 {
                outcome.impactor_mass_after_kg / outcome.impactor_mass_before_kg
            } else {
                0.0
            };
            let ie = OrbitEvent {
                id: format!("{id}-i"),
                t_yr: t,
                target: imp.to_string(),
                regime: outcome.regime,
                mass_after_kg: 0.0,
                mass_factor: f,
                new_moon: None,
                ring_mass_kg: None,
                destroyed: Some(f <= 0.0),
                impact_on: Some(target.to_string()),
            };
            written.push(ie.clone());
            new.events.push(ie);
        }
        new.normalise()?;
        for w in written.iter_mut() {
            if let Some(e) = new.events.iter().find(|e| e.id == w.id) {
                w.mass_after_kg = e.mass_after_kg;
            }
        }
        Ok((new, written))
    }

    /// \[NEW\] Tombstone a catalogue small body from t on (it hit something).
    pub fn remove_small_body(&self, id: &str, t_yr: f64) -> AstroResult<StarSystem> {
        let t = check_time(t_yr)?;
        let mut new = self.clone();
        if let Some(r) = new.removed_small_bodies.iter_mut().find(|r| r.id == id) {
            r.t_yr = r.t_yr.min(t);
        } else {
            new.removed_small_bodies.push(SmallBodyRemoval {
                id: id.to_string(),
                t_yr: t,
            });
        }
        new.removed_small_bodies.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(new)
    }

    /// Whether a catalogue small body still exists at t.
    pub fn small_body_alive(&self, id: &str, t_yr: f64) -> bool {
        !self
            .removed_small_bodies
            .iter()
            .any(|r| r.id == id && t_yr >= r.t_yr)
    }
}
