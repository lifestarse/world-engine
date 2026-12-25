//! `GodView`: read-only access to everything, for tools, tests and the CLI (ARCHITECTURE.md 9.3).
//! Nothing here is ever given to a controller.
use crate::engine::Engine;
use crate::places::SiteGraph;
use crate::scene::SceneRun;
use we_core::event::Event;
use we_core::id::{EventSeq, PersonId, SceneId, SiteId};
use we_core::record::{EventStore, RowBody, StoreError};
use we_sim::state::{Person, SiteState};
use we_sim::{WorldOracles, WorldState};

/// The sky over a point at an instant (`GodView::sky_at`): the sun of the planet's ephemeris, the
/// moons and eclipses as light sources, the weather oracle's cloud and the outdoor light.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct SkySample {
    /// Seconds since the world epoch.
    pub t_s: f64,
    /// The sun (altitude, azimuth, declination, hour angle, light state, flux); None in a bare world.
    pub sun: Option<we_sky::sky::SunState>,
    /// Moons (phase, elevation, size, eclipse shadow) and the share of the sun hidden by moons.
    pub view: Option<we_sky::light::SkyView>,
    /// Cloud cover 0..1 of the weather oracle; None without weather.
    pub cloud: Option<f64>,
    /// Outdoor light the engine gives people (w1 3.27 `we_sim::sky::lux_outdoor`: sun under cloud);
    /// in a bare world the constant `EngineConfig.bare_lux`.
    pub lux: Option<f64>,
    /// Outdoor light of the full sky model (we-sky p6 3.17: sun, moons and starlight under cloud).
    pub lux_sky: Option<f64>,
}

/// The all-seeing read view.
pub struct GodView<'a, S: EventStore> {
    engine: &'a Engine<S>,
}

impl<S: EventStore> Engine<S> {
    pub fn god(&self) -> GodView<'_, S> {
        GodView { engine: self }
    }
}

impl<'a, S: EventStore> GodView<'a, S> {
    pub fn state(&self) -> &'a WorldState {
        &self.engine.st
    }
    pub fn person(&self, id: PersonId) -> Option<&'a Person> {
        self.engine.st.people.get(id)
    }
    pub fn site(&self, id: SiteId) -> Option<&'a SiteState> {
        self.engine.st.sites.get(id)
    }
    pub fn oracles(&self) -> &'a WorldOracles {
        &self.engine.or
    }
    /// The world data of the scene links (w2 3.13), with the links daily cursor `last_daily`.
    pub fn links(&self) -> &'a we_links::LinkWorldData {
        &self.engine.link
    }
    /// Life stage of a person now (`child` / `teen` / `adult` / `elder`), on the timing of the person
    /// model that gave its age (`control::life_stage`).
    pub fn life_stage(&self, id: PersonId) -> Option<&'static str> {
        let p = self.engine.st.people.get(id)?;
        let age = self.engine.st.now.since(p.core.born).as_minutes_floor().max(0) as f64 / we_core::time::MINUTES_PER_YEAR as f64;
        Some(crate::control::life_stage(age))
    }
    /// \[NEW\] True when genesis found no settlement that passes the livability test
    /// (`we_sim::daily::livable`) and the home is the untested choice.
    pub fn harsh_home(&self) -> bool {
        self.engine.derived.harsh_home
    }
    /// The sky at (lat, lon) degrees at `at` (requests/we-cli.md 1). None for a point out of range.
    pub fn sky_at(&self, lat: f64, lon: f64, at: we_core::time::Instant) -> Option<SkySample> {
        if !(lat.is_finite() && lon.is_finite()) || !(-90.0..=90.0).contains(&lat) || !(-360.0..=360.0).contains(&lon) {
            return None;
        }
        let st = &self.engine.st;
        let or = &self.engine.or;
        let t_s = st.epoch.seconds(at);
        let cloud = or.weather.as_ref().and_then(|w| w.at(lat, lon, at)).map(|w| w.cloud);
        let Some(m) = or.model.as_ref() else {
            let lux = self.engine.cfg.bare_lux.filter(|l| l.is_finite() && *l >= 0.0);
            return Some(SkySample { t_s, sun: None, view: None, cloud, lux, lux_sky: None });
        };
        let sun = we_sky::sky::sun_at(&m.sky, lat, lon, t_s).ok()?;
        let view = we_sky::light::sky_view(&m.sky, lat, lon, t_s).ok();
        let lux = cloud.map(|c| we_sim::sky::lux_outdoor(sun.altitude_deg, c));
        let lux_sky = match (&view, cloud) {
            (Some(v), Some(c)) => we_sky::light::lux_outdoor(v, c, false).ok(),
            _ => None,
        };
        Some(SkySample { t_s, sun: Some(sun), view, cloud, lux, lux_sky })
    }
    /// The derived place graph of a site.
    pub fn places(&self, site: SiteId) -> Option<&'a SiteGraph> {
        self.engine.graphs.get(&site)
    }
    pub fn scene(&self, id: SceneId) -> Option<&'a SceneRun> {
        self.engine.scenes.get(&id)
    }
    /// Ids of the open scenes, in id order.
    pub fn open_scenes(&self) -> Vec<SceneId> {
        self.engine.scenes.keys().copied().collect()
    }
    /// Watch points in id order.
    pub fn watched(&self) -> Vec<SiteId> {
        self.engine.watch.iter().copied().collect()
    }
    /// Committed events with seq in `[from, to]` on the live line, with their seq.
    pub fn events(
        &self,
        from: EventSeq,
        to: EventSeq,
    ) -> Result<Vec<(EventSeq, Event)>, StoreError> {
        let rows = self.engine.record.live_rows(from)?;
        Ok(rows
            .into_iter()
            .filter(|r| r.seq <= to)
            .filter_map(|r| match r.body {
                RowBody::Event(e) => Some((r.seq, e)),
                _ => None,
            })
            .collect())
    }
    /// Decoded events of one payload type on the live line.
    pub fn events_of<E: we_core::event::EventPayload>(&self) -> Result<Vec<E>, StoreError> {
        Ok(self
            .events(EventSeq(1), EventSeq(u64::MAX))?
            .into_iter()
            .filter_map(|(_, e)| e.decode::<E>().ok().flatten())
            .collect())
    }
    /// People who died (`sim.person_died`) in committed events with seq in `[from, to]`, in record
    /// order, controlled or not. A `sim.event` row whose body does not decode is `Corrupt`.
    pub fn deaths(&self, from: EventSeq, to: EventSeq) -> Result<Vec<PersonId>, StoreError> {
        let mut out = Vec::new();
        for (seq, e) in self.events(from, to)? {
            match e.decode::<we_sim::SimEvent>() {
                Ok(Some(we_sim::SimEvent::PersonDied { who, .. })) => out.push(who),
                Ok(_) => {}
                Err(err) => return Err(StoreError::Corrupt(format!("event {}: {err}", seq.0))),
            }
        }
        Ok(out)
    }
}
