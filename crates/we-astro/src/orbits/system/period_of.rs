use super::*;

impl StarSystem {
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
