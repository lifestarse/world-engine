//! Collisions and removed bodies, canonical event order, JSON saves, subsystems, body queries by id, barycentre and rocky radius rules.

use super::*;

impl StarSystem {
    /// Canonical order of events and moons, chained masses, and secular segments rebuilt from
    /// the full event set: the result does not depend on the order events were applied.
    pub(super) fn normalise(&mut self) -> AstroResult<()> {
        self.events.sort_by(|a, b| a.t_yr.total_cmp(&b.t_yr).then_with(|| a.target.cmp(&b.target)).then_with(|| a.id.cmp(&b.id)));
        self.events.dedup_by(|a, b| a.id == b.id);
        let originals: Vec<Moon> = self.moons.iter().filter(|m| m.born_yr.is_none()).cloned().collect();
        let mut born: Vec<Moon> = self.moons.iter().filter(|m| m.born_yr.is_some()).cloned().collect();
        born.sort_by(|a, b| a.born_yr.unwrap_or(0.0).total_cmp(&b.born_yr.unwrap_or(0.0)).then_with(|| a.name.cmp(&b.name)));
        born.dedup_by(|a, b| a.name == b.name);
        let mut ids: Vec<BodyId> = born.iter().map(|m| StarSystem::born_moon_id(&m.name)).collect();
        ids.sort();
        if ids.windows(2).any(|w| w[0] == w[1]) {
            return Err(AstroError::BadParam("two impact-born moons share a body id"));
        }
        self.moons = originals.into_iter().chain(born).collect();
        let mut running: BTreeMap<String, f64> = BTreeMap::new();
        for i in 0..self.events.len() {
            let name = self.events[i].target.clone();
            let base = match self.moon(&name) {
                Some(m) => m.mass_kg,
                None => self.planet(&name)?.mass_kg,
            };
            let f = running.entry(name).or_insert(1.0);
            *f *= self.events[i].mass_factor;
            self.events[i].mass_after_kg = base * *f;
        }
        // Secular segments: one per distinct time of a planet-changing event.
        let mut times: Vec<f64> = self.events.iter().filter(|e| self.planet_index(&e.target).is_ok()).map(|e| e.t_yr).collect();
        times.dedup();
        self.segments.clear();
        for t in times {
            let mut inputs = Vec::new();
            for p in &self.planets {
                let m = self.mass_at(&p.name, t)?;
                if m <= 0.0 {
                    continue;
                }
                // Elements just before the event, from the model in force then.
                let el = self.planet_elements_before(&p.name, t)?;
                inputs.push(SecularInput {
                    name: p.name.clone(),
                    mass_msun: p.mass_msun * m / p.mass_kg,
                    a_au: el.a,
                    e: el.e,
                    i_deg: el.inc / DEG,
                    varpi_deg: el.varpi / DEG,
                    node_deg: el.node / DEG,
                });
            }
            let ov: (Vec<f64>, Vec<f64>) = match self.secular.override_pair() {
                Some(o) if inputs.len() == self.planets.len() => o,
                _ => (Vec::new(), Vec::new()),
            };
            let over = if ov.0.is_empty() { None } else { Some((ov.0.as_slice(), ov.1.as_slice())) };
            let seg = SecularModel::build(&inputs, self.star.mass_msun, over, t);
            self.segments.push(seg);
        }
        Ok(())
    }

    pub(super) fn planet_elements_before(&self, name: &str, t: f64) -> AstroResult<Elements> {
        let model = self.segments.iter().rev().find(|s| s.epoch_yr < t).unwrap_or(&self.secular);
        let idx = model.names.iter().position(|n| n == name).ok_or(AstroError::BadParam("planet missing from segment"))?;
        let (z, zeta) = model.state(idx, t);
        let p = self.planet(name)?;
        let varpi = math::atan2(z.im, z.re);
        let node = math::atan2(zeta.im, zeta.re);
        Ok(Elements { a: p.a_au, e: z.abs().min(0.95), inc: 2.0 * math::asin(zeta.abs().min(1.0)), node, argp: varpi - node, mean_anomaly: 0.0, varpi })
    }

    /// JSON text of the system (keys sorted, stable). Refuses NaN/Inf.
    ///
    /// \[NEW\] (p2 8 persistence) Compact form: the derived secular theory is not stored. The
    /// `secular` key holds only `{"derived": true}` plus the frequency override when there is one,
    /// and `segments` are left out. [`StarSystem::from_json`] rebuilds both from the planets and
    /// the events, bit for bit. [`StarSystem::to_json_full`] writes the full model.
    pub fn to_json(&self) -> AstroResult<String> {
        self.check_finite()?;
        let mut v = serde_json::to_value(self).map_err(|e| AstroError::Schema(e.to_string()))?;
        let obj = v.as_object_mut().ok_or_else(|| AstroError::Schema("system is not an object".into()))?;
        obj.remove("segments");
        let mut spec = serde_json::Map::new();
        spec.insert("derived".into(), serde_json::Value::Bool(true));
        if let Some((g, s)) = self.secular.override_pair() {
            spec.insert("override_g_arcsec".into(), serde_json::to_value(g).map_err(|e| AstroError::Schema(e.to_string()))?);
            spec.insert("override_s_arcsec".into(), serde_json::to_value(s).map_err(|e| AstroError::Schema(e.to_string()))?);
        }
        obj.insert("secular".into(), serde_json::Value::Object(spec));
        serde_json::to_string(&v).map_err(|e| AstroError::Schema(e.to_string()))
    }

    /// JSON text with the full derived secular model and segments (field order of the struct).
    pub fn to_json_full(&self) -> AstroResult<String> {
        self.check_finite()?;
        serde_json::to_string(self).map_err(|e| AstroError::Schema(e.to_string()))
    }

    /// Parse a saved system; accepts schema 1 and 2, the compact form of [`StarSystem::to_json`]
    /// and the full form; NaN/Infinity tokens are rejected by the parser.
    pub fn from_json(text: &str) -> AstroResult<StarSystem> {
        let mut v: serde_json::Value = serde_json::from_str(text).map_err(|e| AstroError::Schema(e.to_string()))?;
        let compact = match v.get("secular") {
            Some(serde_json::Value::Object(m)) if m.get("derived") == Some(&serde_json::Value::Bool(true)) => {
                let read = |k: &str| -> AstroResult<Option<Vec<f64>>> {
                    m.get(k).map(|x| serde_json::from_value::<Vec<f64>>(x.clone()).map_err(|e| AstroError::Schema(e.to_string()))).transpose()
                };
                if m.keys().any(|k| !matches!(k.as_str(), "derived" | "override_g_arcsec" | "override_s_arcsec")) {
                    return Err(AstroError::Schema("unknown field in derived secular spec".into()));
                }
                let over = match (read("override_g_arcsec")?, read("override_s_arcsec")?) {
                    (Some(g), Some(s)) => Some((g, s)),
                    (None, None) => None,
                    _ => return Err(AstroError::Schema("secular override needs both g and s".into())),
                };
                Some(over)
            }
            _ => None,
        };
        if compact.is_some() {
            if v.get("segments").is_some() {
                return Err(AstroError::Schema("compact save carries segments".into()));
            }
            let placeholder = serde_json::to_value(SecularModel::build(&[], 1.0, None, 0.0)).map_err(|e| AstroError::Schema(e.to_string()))?;
            if let Some(obj) = v.as_object_mut() {
                obj.insert("secular".into(), placeholder);
            }
        }
        let mut sys: StarSystem = serde_json::from_value(v).map_err(|e| AstroError::Schema(e.to_string()))?;
        if sys.schema != 1 && sys.schema != SCHEMA {
            return Err(AstroError::UnsupportedVersion(sys.schema));
        }
        if let Some(over) = compact {
            let o = over.as_ref().map(|(g, s)| (g.as_slice(), s.as_slice()));
            sys.secular = SecularModel::build(&secular_inputs(&sys.planets), sys.star.mass_msun, o, 0.0);
            sys.segments.clear();
            if !sys.events.is_empty() {
                sys.normalise()?;
            }
            sys.check_finite()?;
            return Ok(sys);
        }
        sys.check_finite()?;
        // Saves from before p2 7.12: derive the mean-longitude corrections from the stored inputs.
        if sys.secular.dn_rad_yr.is_empty() && !sys.planets.is_empty() {
            let alive: Vec<Planet> = sys.planets.clone();
            sys.secular.dn_rad_yr = secular::mean_motion_corrections(&secular_inputs(&alive), sys.star.mass_msun);
            if !sys.events.is_empty() {
                sys.normalise()?;
            }
        }
        Ok(sys)
    }

    pub(super) fn check_finite(&self) -> AstroResult<()> {
        let mut xs: Vec<f64> = vec![self.star.mass_msun, self.star.radius_km, self.star.luminosity_lsun];
        for p in &self.planets {
            xs.extend([p.mass_msun, p.mass_kg, p.radius_km, p.a_au, p.e, p.i_deg, p.l_deg, p.varpi_deg, p.node_deg, p.n_deg_yr, p.n_calibration_deg_yr]);
        }
        for m in &self.moons {
            xs.extend([m.a_km, m.e, m.i_deg, m.l_deg, m.varpi_deg, m.node_deg, m.mass_kg, m.radius_km, m.varpi_rate_deg_yr, m.node_rate_deg_yr, m.a_dot_km_per_yr]);
            xs.extend(m.n_deg_yr);
            xs.extend(m.born_yr);
        }
        for e in &self.events {
            xs.extend([e.t_yr, e.mass_after_kg, e.mass_factor]);
        }
        for s in std::iter::once(&self.secular).chain(&self.segments) {
            xs.extend(s.g.iter().chain(&s.s).chain(&s.dn_rad_yr).copied());
            for row in s.e_amp.iter().chain(&s.i_amp) {
                xs.extend(row.iter().flat_map(|c| [c.re, c.im]));
            }
        }
        xs.extend([self.spin.obliquity_deg, self.spin.precession_arcsec_yr, self.spin.pole_longitude_deg, self.spin.rotation_h]);
        if xs.iter().all(|x| x.is_finite()) {
            Ok(())
        } else {
            Err(AstroError::Schema("non-finite number in system".into()))
        }
    }

    /// \[NEW\] The same system with only the named planets (and their moons), secular theory
    /// rebuilt by raw Laplace-Lagrange (frequency overrides dropped). For validation runs, e.g. the
    /// giant planets alone; refuses systems with events. The home becomes the first kept planet
    /// when the old home is dropped.
    pub fn subsystem(&self, keep: &[&str]) -> AstroResult<StarSystem> {
        if !self.events.is_empty() {
            return Err(AstroError::BadParam("subsystem of a system with events"));
        }
        for k in keep {
            self.planet(k)?;
        }
        let mut new = self.clone();
        new.planets.retain(|p| keep.contains(&p.name.as_str()));
        if new.planets.is_empty() {
            return Err(AstroError::BadParam("subsystem without planets"));
        }
        new.moons.retain(|m| keep.contains(&m.parent.as_str()));
        if !keep.contains(&self.home.as_str()) {
            new.home = new.planets[0].name.clone();
        }
        new.secular = SecularModel::build(&secular_inputs(&new.planets), new.star.mass_msun, None, 0.0);
        new.segments.clear();
        Ok(new)
    }
}

/// \[NEW\] (p2 8) Body handles and typed-unit queries. String lookups stay for the JSON-facing
/// API; these are the API-boundary forms (`BodyId` in, `Au`/`Yr`/`Kg`/`Km` out).
impl StarSystem {
    /// Id of an impact-born moon: a 31-bit keyed hash of its name with the born flag.
    pub(super) fn born_moon_id(name: &str) -> BodyId {
        let h = Stream::root(WorldSeed(0)).domain(domains::ORBITS_BODY_ID).sub(name).u64_at(0);
        BodyId(BodyId::BORN_FLAG | (h as u32 & !BodyId::BORN_FLAG))
    }

    pub(super) fn moon_id_at(&self, index: usize) -> BodyId {
        let m = &self.moons[index];
        if m.born_yr.is_some() {
            StarSystem::born_moon_id(&m.name)
        } else {
            // Original moons come first, so the index is their stable place.
            BodyId::original_moon(index)
        }
    }

    /// Id of a body by name (the star answers to the system's name and to "star").
    pub fn body_id(&self, name: &str) -> AstroResult<BodyId> {
        if name == "star" || name == self.name {
            return Ok(BodyId::STAR);
        }
        if let Ok(i) = self.planet_index(name) {
            return Ok(BodyId::planet(i));
        }
        match self.moons.iter().position(|m| m.name == name) {
            Some(i) => Ok(self.moon_id_at(i)),
            None => Err(AstroError::UnknownBody(name.to_string())),
        }
    }

    /// Every body id: the star, planets, then moons (canonical order).
    pub fn body_ids(&self) -> Vec<BodyId> {
        let mut out = vec![BodyId::STAR];
        out.extend((0..self.planets.len()).map(BodyId::planet));
        out.extend((0..self.moons.len()).map(|i| self.moon_id_at(i)));
        out
    }

    /// Resolve an id.
    pub fn body(&self, id: BodyId) -> AstroResult<BodyRef<'_>> {
        let unknown = || AstroError::UnknownBody(id.to_string());
        match id.kind() {
            BodyKind::Star => Ok(BodyRef::Star(&self.star)),
            BodyKind::Planet => self.planets.get(id.0 as usize - 1).map(BodyRef::Planet).ok_or_else(unknown),
            BodyKind::Moon => {
                if id.0 & BodyId::BORN_FLAG != 0 {
                    self.moons.iter().find(|m| m.born_yr.is_some() && StarSystem::born_moon_id(&m.name) == id).map(BodyRef::Moon).ok_or_else(unknown)
                } else {
                    let i = (id.0 - BodyId::MOON_BASE) as usize;
                    self.moons.get(i).filter(|m| m.born_yr.is_none()).map(BodyRef::Moon).ok_or_else(unknown)
                }
            }
        }
    }

    /// Name of a body (the star: the system's name).
    pub fn body_name(&self, id: BodyId) -> AstroResult<&str> {
        Ok(match self.body(id)? {
            BodyRef::Star(_) => self.name.as_str(),
            BodyRef::Planet(p) => p.name.as_str(),
            BodyRef::Moon(m) => m.name.as_str(),
        })
    }

    /// The body a body orbits: planets orbit the star, moons their planet; the star has none.
    pub fn parent_id(&self, id: BodyId) -> AstroResult<Option<BodyId>> {
        Ok(match self.body(id)? {
            BodyRef::Star(_) => None,
            BodyRef::Planet(_) => Some(BodyId::STAR),
            BodyRef::Moon(m) => Some(self.body_id(&m.parent)?),
        })
    }

    /// Moons of a planet (canonical order).
    pub fn moons_of(&self, id: BodyId) -> AstroResult<Vec<BodyId>> {
        let name = self.body_name(id)?.to_string();
        Ok((0..self.moons.len()).filter(|&i| self.moons[i].parent == name).map(|i| self.moon_id_at(i)).collect())
    }

    /// Whether the body exists at t (the star always does).
    pub fn alive_id(&self, id: BodyId, t: Yr) -> bool {
        match self.body_name(id) {
            Ok(_) if id == BodyId::STAR => true,
            Ok(n) => self.alive(n, t.0),
            Err(_) => false,
        }
    }

    /// Mean elements of a planet at t.
    pub fn elements_of(&self, id: BodyId, t: Yr, detail: Detail) -> AstroResult<Elements> {
        match self.body(id)? {
            BodyRef::Planet(p) => self.planet_elements(&p.name, t.0, detail),
            _ => Err(AstroError::BadParam("elements_of: not a planet")),
        }
    }

    /// Heliocentric position (the star sits at the origin), AU.
    pub fn position_of(&self, id: BodyId, t: Yr, detail: Detail) -> AstroResult<AuVec> {
        if id == BodyId::STAR {
            return Ok([Au(0.0); 3]);
        }
        let name = self.body_name(id)?;
        Ok(super::super::units::au_vec(self.position(name, t.0, detail)?))
    }

    /// Distance between two bodies at t, AU (fine detail).
    pub fn distance_between(&self, a: BodyId, b: BodyId, t: Yr) -> AstroResult<Au> {
        let pa = super::super::units::raw_vec(self.position_of(a, t, Detail::Fine)?);
        let pb = super::super::units::raw_vec(self.position_of(b, t, Detail::Fine)?);
        Ok(Au(v3::norm(v3::sub(pa, pb))))
    }

    /// Mass at t (events applied; 0 before birth or after destruction).
    pub fn mass_of(&self, id: BodyId, t: Yr) -> AstroResult<Kg> {
        if id == BodyId::STAR {
            return Ok(Kg(self.star.mass_msun * super::super::consts::MSUN_KG));
        }
        Ok(Kg(self.mass_at(self.body_name(id)?, t.0)?))
    }

    pub(super) fn event_id(t: f64, target: &str, o: &CollisionOutcome) -> String {
        let h = Stream::root(WorldSeed(0))
            .domain(domains::ORBITS_EVENT_ID)
            .sub((F64Bits(t), target, o.regime.name()))
            .sub((F64Bits(o.largest_mass_kg), F64Bits(o.second_mass_kg), F64Bits(o.new_moon_mass_kg), F64Bits(o.ring_mass_kg)))
            .sub((F64Bits(o.target_mass_after_kg), F64Bits(o.impactor_mass_after_kg)))
            .u64_at(0);
        format!("{h:016x}")[..12].to_string()
    }

    /// Record a collision (p2 3.17, improved per 7.4/7.10): the target's mass changes by the
    /// outcome's ratio of masses (so events chain), destroyed impactors stop existing from t, an
    /// impact-born moon is added, and planet changes start a new secular segment. Pure function.
    pub fn apply_collision(&self, target: &str, outcome: &CollisionOutcome, t_yr: f64, impactor: Option<&str>) -> AstroResult<(StarSystem, Vec<OrbitEvent>)> {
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
        let repeats = self.events.iter().filter(|e| !e.id.ends_with("-i") && (e.id == base || e.id.starts_with(&prefix))).count();
        let id = if repeats == 0 { base } else { format!("{base}~{repeats}") };
        let factor = if outcome.target_mass_before_kg > 0.0 { outcome.target_mass_after_kg / outcome.target_mass_before_kg } else { 1.0 };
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
            let mut r = self.stream().domain(domains::ORBITS_IMPACT_MOON).sub((target, id.as_str())).seq();
            let mass = outcome.new_moon_mass_kg;
            let radius = math::cbrt(3.0 * mass / (4.0 * math::PI * 3300.0)) / 1000.0;
            let name = format!("{target}-impact-{}", &id[..8]);
            let r_target = self.radius_at(target, t)?;
            let a_km = outcome.new_moon_a_km.unwrap_or(3.8 * r_target);
            let (e, i_deg) = (0.05 * r.unit(), 3.0 * r.unit());
            let (l, w, n) = (r.range_f64(0.0, 360.0), r.range_f64(0.0, 360.0), r.range_f64(0.0, 360.0));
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
            let f = if outcome.impactor_mass_before_kg > 0.0 { outcome.impactor_mass_after_kg / outcome.impactor_mass_before_kg } else { 0.0 };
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
            new.removed_small_bodies.push(SmallBodyRemoval { id: id.to_string(), t_yr: t });
        }
        new.removed_small_bodies.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(new)
    }

    /// Whether a catalogue small body still exists at t.
    pub fn small_body_alive(&self, id: &str, t_yr: f64) -> bool {
        !self.removed_small_bodies.iter().any(|r| r.id == id && t_yr >= r.t_yr)
    }

    /// Radius at t.
    pub fn radius_of(&self, id: BodyId, t: Yr) -> AstroResult<Km> {
        if id == BodyId::STAR {
            return Ok(Km(self.star.radius_km));
        }
        Ok(Km(self.radius_at(self.body_name(id)?, t.0)?))
    }

    /// Orbital period around the parent (mean longitude), yr.
    pub fn period_of(&self, id: BodyId) -> AstroResult<Yr> {
        match self.body(id)? {
            BodyRef::Star(_) => Err(AstroError::BadParam("the star has no orbit")),
            BodyRef::Planet(p) => Ok(Yr(self.planet_period_yr(&p.name)?)),
            BodyRef::Moon(m) => Ok(Yr(self.moon_period_yr(&m.name)?)),
        }
    }
}

/// \[NEW\] The world-facing name of the barycentre rule (p2 7.9).
pub fn needs_barycenter(planet_mass_kg: f64, moons_mass_kg: f64) -> bool {
    moons_mass_kg > BARYCENTER_MASS_FRACTION * planet_mass_kg
}

/// Rocky radius law of the generator (km).
pub fn rocky_radius(mass_kg: f64) -> f64 {
    rocky_radius_km(mass_kg)
}
