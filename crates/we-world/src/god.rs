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
    /// Outdoor light the engine gives people, in scenes and on roads (w1 3.27 `we_sim::sky::lux_under`:
    /// sun, moons and stars under cloud and fog); in a bare world the constant `EngineConfig.bare_lux`.
    pub lux: Option<f64>,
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
    /// \[NEW\] Where a person is now: who is on the way between two places is in the street, a traveller is nowhere.
    pub fn where_now(&self, id: PersonId) -> Option<we_core::id::PlaceId> {
        self.engine.here_now(id)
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
    /// Life stage of a person now, or at death for the dead (`child` / `teen` / `adult` / `elder`), on the timing
    /// of its own species (`control::life_stage`).
    pub fn life_stage(&self, id: PersonId) -> Option<&'static str> {
        let p = self.engine.st.people.get(id)?;
        let age = p.core.lived_years(self.engine.st.now);
        let kind = we_sim::life::kind_or_human(&self.engine.or, p.core.species);
        Some(crate::control::life_stage(&kind, age))
    }
    /// The sky at (lat, lon) degrees at `at` (requests/we-cli.md 1). None for a point out of range.
    pub fn sky_at(&self, lat: f64, lon: f64, at: we_core::time::Instant) -> Option<SkySample> {
        if !(lat.is_finite() && lon.is_finite())
            || !(-90.0..=90.0).contains(&lat)
            || !(-360.0..=360.0).contains(&lon)
        {
            return None;
        }
        let st = &self.engine.st;
        let or = &self.engine.or;
        let t_s = st.epoch.seconds(at);
        let w = or.weather.as_ref().and_then(|x| x.at(lat, lon, at));
        let cloud = w.map(|w| w.cloud);
        let lux = we_sim::sky::lux_under(st, or, lat, lon, at, w.as_ref());
        let Some(m) = or.model.as_ref() else {
            return Some(SkySample {
                t_s,
                sun: None,
                view: None,
                cloud,
                lux,
            });
        };
        let sun = we_sky::sky::sun_at(&m.sky, lat, lon, t_s).ok()?;
        let view = we_sky::light::sky_view(&m.sky, lat, lon, t_s).ok();
        Some(SkySample {
            t_s,
            sun: Some(sun),
            view,
            cloud,
            lux,
        })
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
        let mut out = Vec::new();
        self.each_event(from, to, |seq, e| {
            out.push((seq, e.clone()));
            Ok(())
        })?;
        Ok(out)
    }
    /// Shows every committed event with seq in `[from, to]` on the live line, in order. Nothing is copied: the log of a long life
    /// takes gigabytes.
    fn each_event(
        &self,
        from: EventSeq,
        to: EventSeq,
        mut see: impl FnMut(EventSeq, &Event) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let all = EventSeq(u64::MAX);
        self.engine
            .record
            .each_live_row_at(from, all, |r| match &r.body {
                RowBody::Event(e) if r.seq <= to => see(r.seq, e),
                _ => Ok(()),
            })
    }
    /// Decoded events of one payload type on the live line.
    pub fn events_of<E: we_core::event::EventPayload>(&self) -> Result<Vec<E>, StoreError> {
        let mut out = Vec::new();
        self.each_event(EventSeq(1), EventSeq(u64::MAX), |_, e| {
            out.extend(e.decode::<E>().ok().flatten());
            Ok(())
        })?;
        Ok(out)
    }
    /// People who died (`sim.person_died`) in committed events with seq in `[from, to]`, in record
    /// order, controlled or not. A `sim.event` row whose body does not decode is `Corrupt`.
    pub fn deaths(&self, from: EventSeq, to: EventSeq) -> Result<Vec<PersonId>, StoreError> {
        let mut out = Vec::new();
        self.each_event(from, to, |seq, e| {
            match e.decode::<we_sim::SimEvent>() {
                Ok(Some(we_sim::SimEvent::PersonDied { who, .. })) => out.push(who),
                Ok(_) => {}
                Err(err) => return Err(StoreError::Corrupt(format!("event {}: {err}", seq.0))),
            }
            Ok(())
        })?;
        Ok(out)
    }
}
