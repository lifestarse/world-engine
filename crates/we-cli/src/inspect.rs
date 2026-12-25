//! The god view as JSON (ARCHITECTURE.md 10.3 `we inspect`, 10.4 god-only `inspect`).
//!
//! One [`Selector`] type serves both the command line and the protocol; its serde form is the
//! protocol request (`{"op":"inspect","select":"person","person":"p_..."}`). Every answer is a
//! pure read of the engine: inspecting never changes the fingerprint.
use crate::json::{de_lat_lon, de_opt_site, de_person, de_site, person_text, site_text, val};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use we_contracts::keys::PolityId;
use we_core::id::{ActorId, EventSeq, PersonId, SiteId};
use we_core::record::EventStore;
use we_core::time::{Instant, Span, MINUTES_PER_YEAR};
use we_world::Engine;

/// \[NEW\] Most hours one `weather` query returns (two standard weeks).
pub const MAX_WEATHER_HOURS: u32 = 336;
/// \[NEW\] Most events one `events` query returns unless a limit is given.
pub const DEFAULT_EVENT_LIMIT: usize = 10_000;

fn one() -> u32 {
    1
}

/// What to look at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "select", rename_all = "snake_case", deny_unknown_fields)]
pub enum Selector {
    /// Clock, seed, genesis facts, sites, counts, scenes, save points.
    World,
    /// The planet record of the model (absent in a bare world).
    Planet,
    /// What the sky can be told at a point now.
    Sky {
        #[serde(deserialize_with = "de_lat_lon")]
        at: (f64, f64),
    },
    /// Hourly weather samples at a point from the current hour.
    Weather {
        #[serde(deserialize_with = "de_lat_lon")]
        at: (f64, f64),
        #[serde(default = "one")]
        hours: u32,
    },
    Site {
        #[serde(deserialize_with = "de_site")]
        site: SiteId,
    },
    Polity {
        polity: u32,
    },
    Person {
        #[serde(deserialize_with = "de_person")]
        person: PersonId,
    },
    People {
        #[serde(default, deserialize_with = "de_opt_site")]
        site: Option<SiteId>,
    },
    Events {
        #[serde(default)]
        since: Option<u64>,
        /// Prefix of the event kind (`world.event`, `sim.`...).
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        limit: Option<usize>,
    },
    Gaps,
    Fingerprint,
    /// \[NEW\] The open scenes.
    Scenes,
}

impl Selector {
    /// The snake_case name of the selector.
    pub fn name(&self) -> &'static str {
        match self {
            Selector::World => "world",
            Selector::Planet => "planet",
            Selector::Sky { .. } => "sky",
            Selector::Weather { .. } => "weather",
            Selector::Site { .. } => "site",
            Selector::Polity { .. } => "polity",
            Selector::Person { .. } => "person",
            Selector::People { .. } => "people",
            Selector::Events { .. } => "events",
            Selector::Gaps => "gaps",
            Selector::Fingerprint => "fingerprint",
            Selector::Scenes => "scenes",
        }
    }
}

/// Why an inspection gave no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectError {
    pub code: &'static str,
    pub detail: String,
}

fn not_found(what: &str, id: impl std::fmt::Display) -> InspectError {
    InspectError {
        code: "not_found",
        detail: format!("no {what} {id}"),
    }
}

/// Age in standard years at `now` of someone born at `born`.
pub fn age_years(born: Instant, now: Instant) -> f64 {
    now.since(born).as_minutes_floor().max(0) as f64 / MINUTES_PER_YEAR as f64
}

/// \[NEW\] Coarse age band of the envelope [unverified]: child under 12, teen 12 to 17, adult 18
/// to 54, elder from 55 standard years: the s03 `stage(sp, age)` values of the template human.
/// Other species time their stages differently; the band is human-only until the facade exposes
/// the life stage (requests/we-cli.md).
pub fn age_band(years: f64) -> &'static str {
    if years < 12.0 {
        "child"
    } else if years < 18.0 {
        "teen"
    } else if years < 55.0 {
        "adult"
    } else {
        "elder"
    }
}

/// Answers one selector about the engine's whole record.
pub fn inspect<S: EventStore>(e: &Engine<S>, sel: &Selector) -> Result<Value, InspectError> {
    inspect_upto(e, sel, e.head())
}

/// Answers one selector, seeing the record only up to `head`: an engine opened on a fork of a
/// save has appended its own `Resumed` row, which is not part of the save.
pub fn inspect_upto<S: EventStore>(
    e: &Engine<S>,
    sel: &Selector,
    head: EventSeq,
) -> Result<Value, InspectError> {
    match sel {
        Selector::World => world(e, head),
        Selector::Planet => Ok(planet(e)),
        Selector::Sky { at } => Ok(sky(e, *at)),
        Selector::Weather { at, hours } => Ok(weather(e, *at, *hours)),
        Selector::Site { site } => site_view(e, *site),
        Selector::Polity { polity } => polity_view(e, *polity),
        Selector::Person { person } => person_view(e, *person),
        Selector::People { site } => Ok(people(e, *site)),
        Selector::Events { since, kind, limit } => events(e, *since, kind.as_deref(), *limit, head),
        Selector::Gaps => gaps(e, head),
        Selector::Fingerprint => Ok(json!({
            "fingerprint": val(&fingerprint(e)?),
            "now": val(&e.now()),
            "head": head.0,
        })),
        Selector::Scenes => Ok(scenes(e)),
    }
}

/// The fingerprint of the world, or why it has none.
fn fingerprint<S: EventStore>(e: &Engine<S>) -> Result<we_core::canon::Hash128, InspectError> {
    e.fingerprint().map_err(|err| InspectError {
        code: "snapshot",
        detail: err.to_string(),
    })
}

fn world<S: EventStore>(e: &Engine<S>, head: EventSeq) -> Result<Value, InspectError> {
    let g = e.god();
    let st = g.state();
    let now = e.now();
    let sites: Vec<Value> = st
        .sites
        .iter()
        .map(|(id, s)| {
            json!({
                "site": site_text(id),
                "name": s.name,
                "lod": val(&s.lod),
                "lat": s.lat,
                "lon": s.lon,
                "population": s.population,
                "polity": s.polity.map(|p| p.0),
            })
        })
        .collect();
    let alive = st.people.values().filter(|p| p.core.alive).count();
    let save_points: Vec<u64> = e
        .save_points()
        .map_err(|err| InspectError {
            code: "store",
            detail: err.to_string(),
        })?
        .iter()
        .map(|s| s.0)
        .collect();
    Ok(json!({
        "now": val(&now),
        "year": now.year(),
        "seed": e.seed().0,
        "head": head.0,
        "fingerprint": val(&fingerprint(e)?),
        "versions": val(&we_world::engine::versions()),
        "info": {
            "home_site": site_text(e.info().home_site),
            "head": e.info().head.map(person_text),
            "year": e.info().year,
            "attempts": e.info().attempts,
            "persons": e.info().persons,
        },
        "planet": g.oracles().model.is_some(),
        "genesis": val(&e.config().genesis),
        "sites": sites,
        "people": {"total": st.people.len(), "alive": alive, "creatures": st.creatures.len()},
        "open_scenes": g.open_scenes().iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        "watched": g.watched().into_iter().map(site_text).collect::<Vec<_>>(),
        "waiting": e.waiting().iter().map(|c| c.0).collect::<Vec<_>>(),
        "save_points": save_points,
        "pending_config": e.config().pending(),
    }))
}

fn planet<S: EventStore>(e: &Engine<S>) -> Value {
    match e.god().oracles().model.as_ref() {
        Some(m) => json!({
            "planet": val(&m.materialized()),
            "consistency": m.consistency(),
        }),
        None => json!({
            "planet": null,
            "gap": "cli.planet.none: a bare world has no planet model",
        }),
    }
}

/// The sky at a point now: season and calendar (`we_world::stage::calendar_view` with a kept
/// calendar) and the facade's sky query `GodView::sky_at` (the sun from the planet's ephemeris,
/// moons and eclipses, the weather oracle's cloud, the engine's outdoor light `lux` and the full
/// sky model's `lux_sky`). A bare world has no sun; it reports its constant light.
fn sky<S: EventStore>(e: &Engine<S>, (lat, lon): (f64, f64)) -> Value {
    let now = e.now();
    let (season, doy, year) = we_world::stage::calendar_view(now, Some(lat), true);
    let Some(s) = e.god().sky_at(lat, lon, now) else {
        return json!({"lat": lat, "lon": lon, "at": val(&now), "gap": "cli.sky.point: no sky for this point"});
    };
    let mut gaps: Vec<&str> = Vec::new();
    if s.lux.is_none() {
        gaps.push(if s.sun.is_some() { "cli.sky.cloud: no weather sample, so no outdoor light" } else { "cli.sky.bare: no light configured" });
    }
    let mut out = json!({
        "lat": lat,
        "lon": lon,
        "at": val(&now),
        "t_s": s.t_s,
        "season": val(&season),
        "day_of_year": doy,
        "year": year,
        "cloud": s.cloud,
        "sun": s.sun.map(|x| val(&x)),
        "moons": s.view.as_ref().map(|v| val(&v.moons)),
        "sun_obscured": s.view.as_ref().map(|v| v.sun_obscured),
        "lux": s.lux,
        "lux_sky": s.lux_sky,
        "light": s.lux.map(|l| val(&we_world::stage::light_view(l))),
        "is_day": s.lux.map(|l| l >= DAY_LUX),
    });
    if !gaps.is_empty() {
        out["gap"] = json!(gaps.join("; "));
        out["gaps"] = json!(gaps);
    }
    out
}

/// Light like day: no light penalty for vision (we-sky `DAY_LUX`, lux >= 100).
pub const DAY_LUX: f64 = 100.0;

fn weather<S: EventStore>(e: &Engine<S>, (lat, lon): (f64, f64), hours: u32) -> Value {
    let hours = hours.clamp(1, MAX_WEATHER_HOURS);
    let now = e.now();
    let start = Instant::at_minute(now.minute().0.div_euclid(60) * 60);
    let oracle = e.god().oracles().weather.clone();
    let rows: Vec<Value> = (0..hours)
        .map(|h| {
            let at = start.saturating_add(Span::hours(i64::from(h)));
            let s = oracle.as_ref().and_then(|w| w.at(lat, lon, at));
            json!({"at": val(&at), "sample": s.map(|s| val(&s))})
        })
        .collect();
    let mut out = json!({"lat": lat, "lon": lon, "hours": rows});
    if oracle.is_none() {
        out["gap"] = json!("cli.weather.none: this world has no weather oracle");
    }
    out
}

fn site_view<S: EventStore>(e: &Engine<S>, id: SiteId) -> Result<Value, InspectError> {
    let g = e.god();
    let s = g.site(id).ok_or_else(|| not_found("site", site_text(id)))?;
    let residents: Vec<String> = g
        .state()
        .people
        .iter()
        .filter(|(_, p)| p.core.site == id && p.core.alive)
        .map(|(pid, _)| person_text(pid))
        .collect();
    let places = g.places(id).map(|graph| {
        json!({
            "count": graph.graph.places.len(),
            "links": graph.graph.links.len(),
            "keys": graph.keys.iter().map(|(k, p)| (k.clone(), json!(p.to_string()))).collect::<Map<String, Value>>(),
            "street": graph.street.to_string(),
        })
    });
    Ok(json!({
        "site": site_text(id),
        "state": val(s),
        "residents": residents,
        "places": places,
        "watched": g.watched().contains(&id),
    }))
}

fn polity_view<S: EventStore>(e: &Engine<S>, id: u32) -> Result<Value, InspectError> {
    let g = e.god();
    let pid = PolityId(id);
    let year = e.now().year();
    let facts = g.oracles().polity.as_ref().and_then(|p| p.facts(pid, year));
    let sites: Vec<String> = g
        .state()
        .sites
        .iter()
        .filter(|(_, s)| s.polity == Some(pid))
        .map(|(sid, _)| site_text(sid))
        .collect();
    if facts.is_none() && sites.is_empty() {
        return Err(not_found("polity", id));
    }
    Ok(json!({
        "polity": id,
        "year": year,
        "facts": facts.map(|f| val(&f)),
        "sites": sites,
    }))
}

fn person_view<S: EventStore>(e: &Engine<S>, id: PersonId) -> Result<Value, InspectError> {
    let g = e.god();
    let p = g
        .person(id)
        .ok_or_else(|| not_found("person", person_text(id)))?;
    let age = age_years(p.core.born, e.now());
    let place = g
        .state()
        .whereabouts
        .place_of(ActorId::Person(id))
        .map(|pl| pl.to_string());
    Ok(json!({
        "person": person_text(id),
        "name": p.core.name,
        "alive": p.core.alive,
        "age_years": age,
        "age_band": g.life_stage(id).unwrap_or_else(|| age_band(age)),
        "site": site_text(p.core.site),
        "place": place,
        "state": val(p),
    }))
}

/// The row of one person in a listing.
pub fn person_row<S: EventStore>(e: &Engine<S>, id: PersonId) -> Option<Value> {
    let p = e.god().person(id)?;
    let age = age_years(p.core.born, e.now());
    Some(json!({
        "person": person_text(id),
        "name": p.core.name,
        "alive": p.core.alive,
        "age_years": age,
        "age_band": e.god().life_stage(id).unwrap_or_else(|| age_band(age)),
        "sex": val(&p.core.sex),
        "site": site_text(p.core.site),
        "occupation": p.core.occupation,
    }))
}

fn people<S: EventStore>(e: &Engine<S>, site: Option<SiteId>) -> Value {
    let rows: Vec<Value> = e
        .god()
        .state()
        .people
        .iter()
        .filter(|(_, p)| site.is_none_or(|s| p.core.site == s))
        .filter_map(|(id, _)| person_row(e, id))
        .collect();
    json!({"people": rows})
}

/// Committed events on the live line with seq in [`since`, `upto`] whose kind starts with `kind`.
pub fn event_rows<S: EventStore>(
    e: &Engine<S>,
    since: Option<u64>,
    kind: Option<&str>,
    limit: Option<usize>,
    upto: EventSeq,
) -> Result<Vec<Value>, InspectError> {
    let from = EventSeq(since.unwrap_or(1).max(1));
    let limit = limit.unwrap_or(DEFAULT_EVENT_LIMIT);
    let evs = e.god().events(from, upto).map_err(|err| InspectError {
        code: "store",
        detail: err.to_string(),
    })?;
    Ok(evs
        .into_iter()
        .filter(|(_, ev)| kind.is_none_or(|k| ev.kind.starts_with(k)))
        .take(limit)
        .map(|(seq, ev)| event_json(seq, &ev))
        .collect())
}

/// One event with its seq merged in.
pub fn event_json(seq: EventSeq, ev: &we_core::event::Event) -> Value {
    let mut v = val(ev);
    match v.as_object_mut() {
        Some(m) => {
            m.insert("seq".into(), json!(seq.0));
            v
        }
        None => json!({"seq": seq.0, "event": v}),
    }
}

fn events<S: EventStore>(
    e: &Engine<S>,
    since: Option<u64>,
    kind: Option<&str>,
    limit: Option<usize>,
    upto: EventSeq,
) -> Result<Value, InspectError> {
    let rows = event_rows(e, since, kind, limit, upto)?;
    Ok(json!({"events": rows}))
}

fn gaps<S: EventStore>(e: &Engine<S>, upto: EventSeq) -> Result<Value, InspectError> {
    let evs = e
        .god()
        .events(EventSeq(1), upto)
        .map_err(|err| InspectError {
            code: "store",
            detail: err.to_string(),
        })?;
    let mut by_kind: BTreeMap<String, u64> = BTreeMap::new();
    for (_, ev) in &evs {
        if ev.is_diagnostic() {
            *by_kind.entry(ev.kind.clone()).or_default() += 1;
        }
    }
    Ok(json!({
        "gaps": val(&e.god().state().gaps),
        "diagnostic_events": by_kind,
        "pending_config": e.config().pending(),
    }))
}

fn scenes<S: EventStore>(e: &Engine<S>) -> Value {
    let g = e.god();
    let rows: Vec<Value> = g
        .open_scenes()
        .into_iter()
        .filter_map(|id| {
            g.scene(id)
                .map(|s| json!({"scene": id.to_string(), "run": val(s)}))
        })
        .collect();
    json!({"scenes": rows})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors_read_their_protocol_form() {
        let s: Selector = serde_json::from_value(json!({"select": "world"})).unwrap();
        assert_eq!(s, Selector::World);
        let s: Selector =
            serde_json::from_value(json!({"select": "weather", "at": "45,10", "hours": 3}))
                .unwrap();
        assert_eq!(
            s,
            Selector::Weather {
                at: (45.0, 10.0),
                hours: 3
            }
        );
        let s: Selector = serde_json::from_value(json!({"select": "sky", "at": [10, 20]})).unwrap();
        assert_eq!(s, Selector::Sky { at: (10.0, 20.0) });
        let s: Selector =
            serde_json::from_value(json!({"select": "person", "person": "p_00000000000000ff"}))
                .unwrap();
        assert_eq!(
            s,
            Selector::Person {
                person: PersonId(255)
            }
        );
        let s: Selector =
            serde_json::from_value(json!({"select": "site", "site": "s_1_0"})).unwrap();
        assert_eq!(s.name(), "site");
        let s: Selector = serde_json::from_value(json!({"select": "people"})).unwrap();
        assert_eq!(s, Selector::People { site: None });
        assert!(serde_json::from_value::<Selector>(json!({"select": "nothing"})).is_err());
        assert!(serde_json::from_value::<Selector>(
            json!({"select": "weather", "at": "1,2", "extra": 1})
        )
        .is_err());
    }

    #[test]
    fn unreadable_save_points_are_a_store_error_not_an_empty_list() {
        let spec = we_contracts::genesis::GenesisSpec {
            persons: 2,
            ..Default::default()
        };
        let mut e = Engine::genesis(
            we_core::id::WorldSeed(9),
            &spec,
            we_world::EngineConfig::bare(),
            crate::unreadable::Unreadable::default(),
        )
        .unwrap();
        let sp = e.save_point().unwrap();
        let v = inspect(&e, &Selector::World).unwrap();
        assert_eq!(v["save_points"], json!([sp.0]));
        e.record().store().broken.set(true);
        let err = inspect(&e, &Selector::World).unwrap_err();
        assert_eq!(err.code, "store", "{}", err.detail);
        // On the command line that is a runtime failure, not a mistake of the user.
        let err = crate::error::CliError::from(err);
        assert_eq!(err.exit, crate::error::EXIT_RUNTIME, "{err}");
        let err = crate::error::CliError::from(not_found("site", "s_1_0"));
        assert_eq!(
            (err.exit, err.code),
            (crate::error::EXIT_USAGE, "not_found")
        );
    }

    #[test]
    fn age_bands_cover_the_line() {
        assert_eq!(age_band(0.0), "child");
        assert_eq!(age_band(15.0), "teen");
        assert_eq!(age_band(12.0), "teen");
        assert_eq!(age_band(54.9), "adult");
        assert_eq!(age_band(55.0), "elder");
        assert_eq!(age_band(30.0), "adult");
        assert_eq!(age_band(75.0), "elder");
        assert_eq!(
            age_years(
                Instant::at_minute(0),
                Instant::at_minute(MINUTES_PER_YEAR * 2)
            ),
            2.0
        );
    }
}
