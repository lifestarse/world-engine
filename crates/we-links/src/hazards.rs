//! Hazards in the scene (w2 3.6, link_hazards): the hazard events of the scene's settlement become
//! signs (perceive: the sign table of s10 3.10a through 'we_hazards::local::scene_cues'), harm and
//! fear (resolve: 'we_hazards::local::scene_resolve', the same keyed draws as the daily step, so a
//! person harmed in a scene is never harmed again by the day), and the hazard.at port.
//!
//! Fixes of w2 7: the "harmed in scene" record lives only in the ledger's 'applied' map (7.3, no
//! global cache); the places hit are sampled without replacement upstream (7.11); \[NEW\] precursor
//! percepts appear 'hazard_lead_min' before the onset of storms, floods and a reaching wildfire (w2 8).

use crate::error::LinkResult;
use crate::fear::{self, Threat};
use crate::ids::{LinkId, PortId};
use crate::registry::{Link, LinkWorld, PortCall, PortFn, PortReply};
use crate::scene::{DeathCause, Moves, Percepts, Scene, SceneEvent, SceneEventKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::Effect;
use we_contracts::perception::{Percept, PerceptSource, WhatKey};
use we_contracts::scales::{BearingKey, Channel, FearState, HearLevel, Light, PerceptFlag, PerceptLevel, SightLevel, SmellLevel, VibrationLevel};
use we_core::id::{ActorId, PersonId};
use we_hazards::local::{self as hz, CueBearing, CueKind, HarmOutcome, HazardCue, HazardEvent, HazardHour, HazardKind, HazardLedger, MonthClimate, OutsideWeather, PlaceInfo, PlaceView, SettlementCtx, WeatherSource, WorldDay};

/// Days a catch-up covers at most (w2 3.6).
pub const CATCHUP_DAYS: i64 = 366;
/// Days the ledger keeps events (w2 3.6).
pub const KEEP_DAYS: i64 = 30;
/// Outdoor place kinds (w2 3.6); a place with outdoor light counts too.
pub const OUTDOOR_KINDS: [&str; 6] = ["street", "yard", "market", "field", "pier", "water"];
/// First transient percept source id of hazard cues (one id per cue kind).
pub const CUE_SRC_BASE: u32 = 1000;

/// Hazard state of the scene.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct HazardScene {
    /// The settlement's hazard ledger as the scene works on it (events, damage, burning, applied);
    /// 'applied' is folded back at the end. None = the scene has no settlement (no hazards).
    pub ledger: Option<HazardLedger>,
    /// \[NEW\] Ledger minute minus world minute of the scene: the ledger counts minutes of the site's
    /// local days (epoch and longitude offset, see [`ledger_minute`]), the scene clock world minutes.
    /// Set with the ledger at scene start. No serde default: an open scene saved without it cannot
    /// be read against its ledger, so it is refused instead of running on the wrong clock.
    pub ledger_off_min: i64,
    /// Events already announced by a public Hazard event.
    pub fired: BTreeSet<String>,
    /// People harmed in this scene per event (the fold-back set).
    pub applied: BTreeMap<String, BTreeSet<PersonId>>,
    /// \[NEW\] (spec-mind-perc:F4) People a hazard threatened or hurt in this scene, folded into their
    /// stored fear (`mind.fear`) at the end.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frights: Vec<HazardFright>,
    /// Thunder in the current hour (the weather flag of the outside env) // set by the host or from env.
    pub thunder: bool,
    /// The settlement's own hazard facts (we-sim `SiteState.hazard_site`, else derived from the
    /// planet model like the daily step), copied at scene start. None = unknown: harm is skipped
    /// with the gap 'hazards.no_site' (never a substituted site, as in the daily step).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<hz::Site>,
    /// The settlement context of the daily step (same disc, same day length) copied at scene start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settle: Option<SceneSettle>,
    /// Hourly weather of the scene's local day from the weather oracle. None = no oracle rows (gap
    /// 'hazards.no_weather'); the scene harm rules read no weather, so harm still resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weather: Option<SceneWeather>,
    /// \[NEW\] (s10 9.8) Structural and roof class of the scene's building, as the daily step gives
    /// it (`we_sim::hazards::building_class` of the place), copied at scene start with the site.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub building: Option<(hz::BuildingClass, we_hazards::physics::volcano::RoofClass)>,
}

/// \[NEW\] The threat a hazard of the scene was to one person (spec-mind-perc:F4).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HazardFright {
    pub person: PersonId,
    /// World minute of the threat: the fear calms from here on (s07 8.5).
    pub minute: i64,
    /// Fear intensity 0..100 on the scale of the daily pass: 100 x expected lethality. 0 for a
    /// person hurt by an event that is not expected to kill; a panic still counts at the end.
    pub fear: f64,
}

/// The settlement figures the daily hazard step uses (we-sim `hazards::local_day`), so the scene
/// resolves the same event with the same context.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneSettle {
    /// Radius of the simulated settlement disc, km (`we_sim::hazards::sim_footprint_km` of the
    /// residents): the lightning roof-strike area.
    pub settle_km: f64,
    /// Length of the local day, min (`SiteState.day_min`).
    pub day_min: i64,
}

/// One local day of hourly hazard weather of the scene's settlement (weather oracle rows).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneWeather {
    pub day: WorldDay,
    pub hours: Vec<HazardHour>,
    pub month: MonthClimate,
}

impl WeatherSource for SceneWeather {
    /// The rows of the scene's day; another day has none here (the scene never steps days).
    fn hours(&self, day: WorldDay) -> Vec<HazardHour> {
        if day == self.day {
            self.hours.clone()
        } else {
            vec![]
        }
    }
    fn month(&self, _day: WorldDay) -> MonthClimate {
        self.month
    }
}

/// The instant `at` on the minute scale of the site's hazard ledger (`HazardEvent.start`,
/// `BurningPlace.until`): `local day * day length + minute of the local day` on the site's own clock,
/// as the daily step stamps its events. Never the world minute: they differ by the epoch and the
/// longitude offset.
pub fn ledger_minute(site: &we_sim::state::SiteState, epoch: we_core::time::Epoch, at: we_core::time::Instant) -> i64 {
    let l = site.clock(epoch).local(at);
    l.day.0 * i64::from(l.day_minutes) + i64::from(l.minute)
}

/// The window of the current moment in ledger minutes: [minute, minute + ceil(step_s / 60)).
pub fn window(s: &Scene) -> (i64, i64) {
    let n = (s.step_s / 60.0).ceil() as i64;
    let m = s.minute + s.hazards.ledger_off_min;
    (m, m + n.max(1))
}

/// Is the scene place outdoors (w2 3.6: place kind or outdoor light).
pub fn outdoor(s: &Scene) -> bool {
    !s.indoors || s.light == Light::Outdoor
}

fn place_view(s: &Scene) -> PlaceView {
    PlaceView { place: Some(s.place), indoor: !outdoor(s), window: s.light == Light::Window }
}

fn outside_weather(s: &Scene) -> OutsideWeather {
    let e = s.outside.as_ref().or(s.env.as_ref());
    OutsideWeather { thunder: s.hazards.thunder, wind_ms: e.map_or(0.0, |e| e.wind_ms), wind_from_deg: e.map_or(0.0, |e| e.wind_from.deg()), daylight: e.is_none_or(|e| e.is_day) }
}

/// Events of the scene's ledger overlapping the ledger minutes [m0, m1) (w2 4 hazards::events_between).
pub fn events_between(s: &Scene, m0: i64, m1: i64) -> Vec<HazardEvent> {
    s.hazards.ledger.as_ref().map(|l| hz::events_between(l, m0, m1).into_iter().cloned().collect()).unwrap_or_default()
}

fn level_of(c: &HazardCue) -> PerceptLevel {
    match c.channel {
        Channel::Vibration => PerceptLevel::Vibration(VibrationLevel::Felt),
        Channel::Hearing => PerceptLevel::Hearing(HearLevel::Noise),
        Channel::Sight => PerceptLevel::Sight(SightLevel::Figure),
        Channel::Smell => PerceptLevel::Smell(SmellLevel::Clear),
        Channel::Touch => PerceptLevel::Touch(we_contracts::scales::TouchLevel::Touch),
    }
}

fn bearing_of(b: CueBearing) -> BearingKey {
    match b {
        CueBearing::Below => BearingKey::Below,
        CueBearing::Above => BearingKey::Above,
        CueBearing::Ahead => BearingKey::Ahead,
        CueBearing::Near => BearingKey::Near,
    }
}

/// Stable code of a cue kind (the 'what' key of its percept).
pub fn cue_code(k: CueKind) -> &'static str {
    match k {
        CueKind::Quake => "hazard_quake",
        CueKind::QuakeSound => "hazard_rumble",
        CueKind::Tsunami => "hazard_tsunami",
        CueKind::Eruption => "hazard_eruption",
        CueKind::Ash => "hazard_ash",
        CueKind::VolcanoSigns => "hazard_tremor",
        CueKind::Landslide => "hazard_landslide",
        CueKind::Avalanche => "hazard_avalanche",
        CueKind::Mudflow => "hazard_mudflow",
        CueKind::StormWind => "hazard_wind",
        CueKind::StormTrees => "hazard_trees",
        CueKind::Thunder => "hazard_thunder",
        CueKind::Flood => "hazard_water_noise",
        CueKind::FloodSee => "hazard_flood",
        CueKind::SmokeSmell => "hazard_smoke",
        CueKind::FireNear => "hazard_fire_near",
        CueKind::SmokeFar => "hazard_smoke_far",
        CueKind::GlowFar => "hazard_glow_far",
        CueKind::Damage => "hazard_damage",
    }
}

/// The cues of the current moment (w2 3.6 perceive) plus the \[NEW\] precursors of the lead window.
/// A quake vibration is a threat while it shakes; standing damage is shown at moment 0 only.
pub fn cues(s: &Scene) -> Vec<HazardCue> {
    let Some(l) = s.hazards.ledger.as_ref() else { return vec![] };
    let w = window(s);
    let mut out = hz::scene_cues(l, w, &place_view(s), &outside_weather(s));
    for c in out.iter_mut() {
        if matches!(c.cue, CueKind::Quake | CueKind::Landslide | CueKind::Avalanche | CueKind::Mudflow | CueKind::Eruption) {
            c.threat = true;
        }
    }
    if s.moment != 0 {
        out.retain(|c| !matches!(c.cue, CueKind::Damage | CueKind::VolcanoSigns));
    }
    let lead = s.config.hazard_lead_min;
    if lead > 0 {
        for e in hz::events_between(l, w.1, w.1 + lead) {
            if !e.near || e.start < w.1 {
                continue;
            }
            let k = match e.data {
                HazardKind::Storm { .. } => CueKind::StormWind,
                HazardKind::Flood { .. } => CueKind::Flood,
                HazardKind::WildfireReach { .. } => CueKind::SmokeSmell,
                _ => continue,
            };
            let channel = if k == CueKind::SmokeSmell { Channel::Smell } else { Channel::Hearing };
            out.push(HazardCue { cue: k, channel, level: hz::CueLevel::Noise, bearing: CueBearing::Ahead, threat: false, event: Some(e.id.clone()), strength: None, damage: None });
        }
    }
    out
}

/// Perceive: every living, conscious actor on the arena gets the cues of the moment. A sleeper gets
/// only vibration and threat cues, flagged 'woke'. Percepts are added; attention selects later.
pub fn signs(s: &Scene, p: &mut Percepts) {
    let list = cues(s);
    if list.is_empty() {
        return;
    }
    for a in s.actors.values().filter(|a| a.alive && !a.unconscious && a.pos.is_some()) {
        for c in &list {
            if a.asleep && !(c.threat || c.channel == Channel::Vibration) {
                continue;
            }
            let Ok(w) = WhatKey::new(cue_code(c.cue)) else { continue };
            let mut flags = Vec::new();
            if c.threat {
                flags.push(PerceptFlag::Threat);
            }
            if a.asleep {
                flags.push(PerceptFlag::Woke);
            }
            let mut what = vec![w];
            if let Some(d) = c.damage {
                if let Ok(lv) = WhatKey::new(format!("damage_level_{}", d.level)) {
                    what.push(lv);
                }
            }
            p.entry(a.id).or_default().push(Percept { src: PerceptSource::Transient(CUE_SRC_BASE + c.cue as u32), level: level_of(c), bearing: bearing_of(c.bearing), what, traits: vec![], flags, strength: 1.0 });
        }
    }
}

fn death_cause(c: hz::DeathCause) -> DeathCause {
    match c {
        hz::DeathCause::CrushedInCollapse => DeathCause::Rubble,
        hz::DeathCause::Drowned => DeathCause::Drowned,
        hz::DeathCause::SweptByWave => DeathCause::CarriedAway,
        hz::DeathCause::PyroclasticFlow => DeathCause::Pyroclastic,
        hz::DeathCause::Buried => DeathCause::Buried,
        hz::DeathCause::Lightning => DeathCause::Lightning,
    }
}

/// Resolve (w2 3.6): every near event starting in the window and not yet fired is announced once;
/// then every living person on the arena gets fear (flood: water threat; else the expected
/// lethality as a strike threat, key "fear:{actor}:hazard:{eid}:{moment}") and harm (the daily
/// rules with the scene place); deaths become Death events; the harmed are recorded in 'applied',
/// the threatened in 'frights'. \[NEW\] A person a wildfire drives out (`Fled`) is not recorded in
/// 'applied': the scene plays the threat and the running, while losing a home to the fire is settled
/// by the daily step, at the person's home.
pub fn harm_step(s: &mut Scene) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let Some(mut ledger) = s.hazards.ledger.take() else { return out };
    let w = window(s);
    let starting: Vec<HazardEvent> = hz::events_between(&ledger, w.0, w.1)
        .into_iter()
        .filter(|e| e.near && e.start >= w.0 && e.start < w.1 && !s.hazards.fired.contains(&e.id))
        .filter(|e| !matches!(e.data, HazardKind::Thunder { .. } | HazardKind::Drought { .. } | HazardKind::DroughtEnd { .. } | HazardKind::Wildfire { .. } | HazardKind::VolcanoSigns { .. }))
        .cloned()
        .collect();
    if starting.is_empty() {
        // thunder harms without a public line; nothing else starts
        let thunder = hz::events_between(&ledger, w.0, w.1).into_iter().any(|e| e.near && e.start >= w.0 && matches!(e.data, HazardKind::Thunder { .. }));
        if !thunder {
            s.hazards.ledger = Some(ledger);
            return out;
        }
    }
    for e in &starting {
        s.hazards.fired.insert(e.id.clone());
        out.push(SceneEvent::new(SceneEventKind::Hazard { kind: e.data.code().to_string(), event: e.id.clone() }, None, s.moment));
    }
    let mut actors: Vec<hz::SceneActor> = Vec::new();
    let mut no_person = 0usize;
    for a in s.actors.values().filter(|a| a.alive && a.pos.is_some()) {
        match a.id.person() {
            Some(p) => actors.push(hz::SceneActor { person: p, place: Some(s.place), height_m: a.height_m(), mass_kg: a.sheet.mass_kg, alive: true, threat: 0.0 }),
            None => no_person += 1,
        }
    }
    if no_person > 0 {
        s.gap(LinkId::Hazards, "hazards.creature_not_modelled", no_person);
    }
    // The settlement context of the daily step (we-sim hazards::local_day): the site's own facts,
    // the site-scoped hazard dice (so the scene draws what the day would have drawn for the same
    // event, place and person), the simulated settlement disc and the local day length.
    let (Some(site_id), Some(site)) = (s.site, s.hazards.site.clone()) else {
        s.gap(LinkId::Hazards, "hazards.no_site", format!("{:?}", s.site));
        s.hazards.ledger = Some(ledger);
        return out;
    };
    let settle = match s.hazards.settle {
        Some(x) => x,
        None => {
            // a site set by the host without the settlement figures: one-resident disc, 24 h day
            s.gap(LinkId::Hazards, "hazards.no_settle", format!("{site_id:?}"));
            SceneSettle { settle_km: we_sim::hazards::sim_footprint_km(1), day_min: 1440 }
        }
    };
    let tables = hz::tables_for(&site, settle.day_min as f64);
    let dice = we_sim::hazards::site_dice(s.seed, site_id);
    let params = hz::HazardParams::default();
    let Some((class, roof)) = s.hazards.building else {
        // the site's facts were set by the host without the building: no class to resolve with
        s.gap(LinkId::Hazards, "hazards.no_building", format!("{:?}", s.place));
        s.hazards.ledger = Some(ledger);
        return out;
    };
    let places = [PlaceInfo { id: s.place, indoor: !outdoor(s), home: None, class, roof }];
    let none = SceneWeather { day: 0, hours: vec![], month: MonthClimate::default() };
    let weather = s.hazards.weather.clone().unwrap_or(none);
    let ctx = SettlementCtx { site: &site, tables: &tables, weather: &weather, day_min: settle.day_min, settle_km: settle.settle_km, tech: s.tech, places: &places, people: &[], hearths: &[], dice: &dice, params: &params };
    let fx = hz::scene_resolve(&mut ledger, &ctx, w, &mut actors);
    // everybody threatened or hurt, with the daily pass's intensity (100 x expected lethality)
    let mut caught: BTreeMap<PersonId, f64> = actors.iter().map(|a| (a.person, we_mind::mind::morale::round3(100.0 * a.threat))).filter(|(_, x)| *x > 0.0).collect();
    // fear first (w2 3.6: fear, then harm), for each newly started event
    for a in &actors {
        let who = ActorId::from(a.person);
        for e in &starting {
            let threat = match e.data {
                HazardKind::Flood { depth_m, flow_ms, .. } => Threat::Water { depth_m, flow_ms },
                _ => Threat::Strike { lethality: a.threat },
            };
            if let Some(ev) = fear::check(s, who, &threat, 0.0, ("fear", who, "hazard", e.id.as_str(), u64::from(s.moment))) {
                out.push(ev);
                caught.entry(a.person).or_insert(0.0);
            }
        }
    }
    for f in fx {
        let who = ActorId::from(f.person);
        if f.outcome != HarmOutcome::Fled {
            s.hazards.applied.entry(f.event.clone()).or_default().insert(f.person);
        }
        match f.outcome {
            HarmOutcome::Death(c) => {
                if let Some(x) = s.actor_mut(who) {
                    x.alive = false;
                }
                out.push(SceneEvent::new(SceneEventKind::Death { cause: death_cause(c) }, Some(who), s.moment));
            }
            HarmOutcome::Wounds(ws) => {
                caught.entry(f.person).or_insert(0.0);
                for (k, wound) in ws.into_iter().enumerate() {
                    put_wound(s, who, f.event.as_str(), k as u64, &wound);
                    s.effects.push(Effect::Wound { who, wound });
                }
            }
            // driven out by the fire: left to the daily step (see above)
            HarmOutcome::Fled => {}
            HarmOutcome::None => {}
        }
    }
    let minute = s.minute;
    s.hazards.frights.extend(caught.into_iter().map(|(person, fear)| HazardFright { person, minute, fear }));
    s.hazards.ledger = Some(ledger);
    out
}

/// \[NEW\] (spec-mind-perc:F4, s07 8.5) Folds the scene's hazard threats into the stored fear of the
/// living, as the daily pass does for people outside scenes (`we_sim::hazards::frighten`): the
/// intensity of the threat, or the panic arousal floor (`arousal_fear_level`, 0.9 = 90) for a person
/// the scene leaves in panic, calmed for the minutes since the threat. The scene has already rolled
/// the fear save and logged it (FearShaken, FearPanic), so nothing is rolled here. Fear no stronger
/// than what the person still has changes nothing.
fn store_fear(s: &mut Scene, w: &mut LinkWorld<'_>) {
    let frights = std::mem::take(&mut s.hazards.frights);
    if frights.is_empty() {
        return;
    }
    let Some(or) = w.oracles else {
        s.gap(LinkId::Hazards, "hazards.no_mind_config", frights.len());
        return;
    };
    let morale = &or.mind.morale;
    let panic = or.body.cfg.arousal_fear_level.get(&FearState::Panic).map(|l| 100.0 * l);
    let now = s.minute;
    for f in frights {
        let Some(a) = s.actor(ActorId::from(f.person)).filter(|a| a.alive) else { continue };
        let felt = match panic {
            Some(floor) if a.fear == FearState::Panic => f.fear.max(floor),
            _ => f.fear,
        };
        let left = we_mind::mind::morale::calm(felt, now - f.minute, morale);
        let Some(p) = w.state.people.get_mut(f.person).filter(|p| p.core.alive) else { continue };
        if left > p.mind.fear.at(now, morale) {
            p.mind.fear = p.mind.fear.raise(now, left, morale);
        }
    }
}

/// Deterministic id of the k-th hazard wound of an actor from one event (the same harm gives the
/// same id, so a repeated resolve never doubles it).
pub fn hazard_wound_id(a: ActorId, event: &str, k: u64) -> we_contracts::keys::WoundId {
    we_contracts::keys::WoundId(we_core::rng::Stream::root(we_core::id::WorldSeed(0)).sub(("hazard_wound", a, event, k)).u64("id") >> 1)
}

/// \[NEW\] A hazard wound also lands on the scene's sheet at once (w2 3.6 says only "harm with the
/// daily rules"; the effect still goes to the host for the world body): so touch (press), fear of
/// new wounds and the fight see it within the same scene. A wound with an invalid severity
/// (above SEVERITY_MAX) or a non-finite / negative bleeding is skipped with the gap
/// 'hazards.wound_invalid' (w2 6: "schema-invalid wound skipped").
pub fn put_wound(s: &mut Scene, who: ActorId, event: &str, k: u64, w: &we_contracts::effect::WoundSpec) -> bool {
    if w.severity > we_contracts::body::SEVERITY_MAX || !w.bleed_ml_min.is_finite() || w.bleed_ml_min < 0.0 {
        s.gap(LinkId::Hazards, "hazards.wound_invalid", event);
        return false;
    }
    let id = hazard_wound_id(who, event, k);
    let minute = s.minute;
    let Some(x) = s.actor_mut(who) else { return false };
    if x.sheet.wounds.iter().any(|o| o.id == id) {
        return false;
    }
    let mut wound = we_contracts::body::Wound::new(id, w.part, w.kind, w.severity, we_core::time::Instant::at_minute(minute));
    wound.bleed_ml_min = w.bleed_ml_min;
    wound.dirty_water = w.dirty_water;
    wound.extra.insert("hazard".to_string(), we_contracts::simple::SimpleValue::text(event));
    x.sheet.wounds.push(wound);
    true
}

/// hazard.at (w2 3.6): kinds in effect now (1.0 each), 'burning', 'damage' (level) and 'outdoor'.
fn port_at(s: &mut Scene, _a: ActorId, _c: &PortCall) -> PortReply {
    let w = window(s);
    let mut r = PortReply::done().with("outdoor", if outdoor(s) { 1.0 } else { 0.0 });
    let mut n = 0.0;
    for e in events_between(s, w.0, w.1) {
        n += 1.0;
        r = r.with(e.data.code(), 1.0);
    }
    if let Some(l) = s.hazards.ledger.as_ref() {
        // A row whose fire is out before the window is not burning (spec-body-env:SPEC5-02).
        r = r.with("burning", if hz::burning_at(l, s.place, w.0) { 1.0 } else { 0.0 });
        r = r.with("damage", hz::damage_of(l, s.place).map_or(0.0, |d| f64::from(d.level)));
    }
    r.with("active", n)
}

/// World queries of w2 4 over the world state.
pub fn damage_of(w: &LinkWorld<'_>, site: we_core::id::SiteId, place: we_core::id::PlaceId) -> Option<hz::PlaceDamage> {
    hz::damage_of(&w.state.sites.get(site)?.hazards, place)
}
/// Places of a settlement on fire at ledger minute `at` ([`ledger_minute`] of the instant asked
/// about; a burnt-out row is not listed).
pub fn place_fires(w: &LinkWorld<'_>, site: we_core::id::SiteId, at: i64) -> BTreeMap<we_core::id::PlaceId, hz::BurningPlace> {
    w.state.sites.get(site).map(|s| hz::place_fires(&s.hazards, at)).unwrap_or_default()
}
/// Price factor of a good at a settlement (1.0 without a shock).
pub fn price_factor(w: &LinkWorld<'_>, site: we_core::id::SiteId, good: hz::Good) -> f64 {
    w.state.sites.get(site).map_or(1.0, |s| hz::price_factor(&s.hazards, good))
}

/// The hazards link.
pub struct HazardsLink;

impl Link for HazardsLink {
    fn id(&self) -> LinkId {
        LinkId::Hazards
    }
    /// Daily: the hazard day step itself is a system of the daily pipeline (we-sim); the link trims
    /// the scene-harm records of events the ledger no longer keeps.
    fn daily(&self, w: &mut LinkWorld<'_>, _day: i64) -> LinkResult<()> {
        let mut alive: BTreeSet<String> = BTreeSet::new();
        for (_, st) in w.state.sites.iter() {
            alive.extend(st.hazards.events.iter().map(|e| e.id.clone()));
        }
        w.data.hazards_applied.retain(|id, _| alive.contains(id));
        Ok(())
    }
    fn scene_start(&self, s: &mut Scene, w: &mut LinkWorld<'_>) -> LinkResult<()> {
        s.hazards = HazardScene::default();
        let Some(site) = s.site else { return Ok(()) };
        let Some(st) = w.state.sites.get(site) else {
            s.gap(LinkId::Hazards, "hazards.no_site", format!("{site:?}"));
            return Ok(());
        };
        s.hazards.ledger = Some(st.hazards.clone());
        s.hazards.ledger_off_min = ledger_minute(st, w.state.epoch, s.start) - s.start.minute().0;
        let (lat, lon, day_min) = (st.lat, st.lon, st.day_min);
        let clock = st.clock(w.state.epoch);
        let site_facts = match (&st.hazard_site, w.oracles.and_then(|o| o.model.as_ref())) {
            (Some(x), _) => Some(x.clone()),
            (None, Some(m)) => match hz::site_of(&m.planet, lat, lon) {
                Ok(x) => Some(x),
                Err(e) => {
                    s.gap(LinkId::Hazards, "hazards.site", format!("{site:?}:{e}"));
                    None
                }
            },
            (None, None) => {
                s.gap(LinkId::Hazards, "hazards.no_site", format!("{site:?}"));
                None
            }
        };
        s.hazards.building = site_facts.as_ref().map(|f| we_sim::hazards::building_class(st.tech, f, we_sim::hazards::is_flat(w.state, site, s.place)));
        s.hazards.site = site_facts;
        s.hazards.settle = Some(SceneSettle { settle_km: we_sim::hazards::sim_footprint_km(w.state.residents(site).len()), day_min: i64::from(day_min) });
        let day = clock.local(s.start).day;
        let hours = day_min.div_ceil(60).max(1);
        let start = clock.day_start(day);
        let wx = w.oracles.and_then(|o| o.weather.as_ref());
        let rows = wx.and_then(|x| Some((x.hazard_hours(lat, lon, start, hours)?, x.month_climate(lat, lon, start)?)));
        match rows {
            Some((h, month)) if !h.is_empty() => s.hazards.weather = Some(SceneWeather { day: day.0, hours: h, month }),
            _ => s.gap(LinkId::Hazards, "hazards.no_weather", format!("{site:?}")),
        }
        Ok(())
    }
    fn sense(&self, s: &mut Scene, p: &mut Percepts) -> LinkResult<()> {
        signs(s, p);
        Ok(())
    }
    fn resolve(&self, s: &mut Scene, _m: &Moves) -> LinkResult<Vec<SceneEvent>> {
        Ok(harm_step(s))
    }
    /// The harmed of this scene go back into the world's ledger (the daily step skips them), the
    /// fear of the threatened into their minds.
    fn scene_end(&self, s: &mut Scene, w: &mut LinkWorld<'_>, _l: Option<&we_contracts::scene::SceneLog>) -> LinkResult<()> {
        store_fear(s, w);
        let applied = std::mem::take(&mut s.hazards.applied);
        if applied.is_empty() {
            return Ok(());
        }
        if let Some(st) = s.site.and_then(|site| w.state.sites.get_mut(site)) {
            for (id, people) in &applied {
                st.hazards.applied.entry(id.clone()).or_default().extend(people.iter().copied());
            }
        }
        for (id, people) in applied {
            let row = w.data.hazards_applied.entry(id).or_default();
            for p in people {
                let a = ActorId::from(p);
                if !row.contains(&a) {
                    row.push(a);
                }
            }
        }
        Ok(())
    }
    fn ports(&self) -> Vec<(PortId, PortFn)> {
        vec![(PortId::HazardAt, port_at as PortFn)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{add, begin, pid, room, scene, start, world, SEED};
    use we_core::id::{CellId, SiteId};
    use we_core::time::{Instant, MINUTES_PER_YEAR};
    use we_sim::state::SiteState;
    use we_sim::WorldState;

    /// spec-body-env:SPEC5-02: the ledger is on the site's local-day scale, so a scene of a world
    /// that starts in year 1200, at a site far from longitude 0, must be converted before it asks
    /// what burns or starts now.
    #[test]
    fn the_scene_reads_the_ledger_on_the_local_clock_of_the_site() {
        let site = SiteId { cell: CellId(0), nth: 0 };
        let origin = 1200 * MINUTES_PER_YEAR;
        // the scene opens 3 days and 10 h (4920 min) after the epoch
        let at = Instant::at_minute(origin + 4920);
        // (longitude, day length, ledger minute): the offset is lon / 360 of a day
        for (lon, day_min, now) in [(150.0, 1440, 5520), (-150.0, 1440, 4320), (150.0, 1800, 5670)] {
            let run = |until: i64| {
                let mut st = WorldState::new(SEED, Instant::at_minute(origin));
                st.now = at;
                let mut ss = SiteState::new(site, 45.0, lon, at);
                ss.day_min = day_min;
                let mut s = scene("local_clock");
                s.start = at;
                s.minute = at.minute().0;
                s.site = Some(site);
                add(&mut s, 1, 5.0, 5.0);
                let day = now / i64::from(day_min);
                let data = HazardKind::Quake { mw: 6.5, dist_km: 20.0, mmi: 8.0, collapse: 0.0, main: true, level: 2 };
                ss.hazards.events.push(HazardEvent { id: "quake.now".to_string(), day, minute: now - day * i64::from(day_min), dur_min: 1, near: true, start: now, data });
                ss.hazards.burning.insert(s.place, hz::BurningPlace { fuel: we_hazards::physics::sky::Fuel::Timber, area_m2: None, moisture_pct: 10.0, day, until: Some(until) });
                st.sites.insert(site, ss);
                let mut link = crate::registry::LinkWorldData::default();
                begin(&mut s, &mut st, &mut link);
                assert_eq!(window(&s), (now, now + 1), "lon {lon}, day {day_min}");
                let w = LinkWorld::new(&mut st, &mut link);
                let world = place_fires(&w, site, window(&s).0).contains_key(&s.place);
                let port = port_at(&mut s, pid(1), &PortCall::default());
                assert_eq!(port.data["quake"], 1.0, "the quake of this minute is in effect");
                let quakes = harm_step(&mut s).iter().filter(|e| matches!(e.kind, SceneEventKind::Hazard { .. })).count();
                assert_eq!(quakes, 1, "the quake of this minute is announced");
                // the window moves with the scene clock
                s.minute += 61;
                let later = port_at(&mut s, pid(1), &PortCall::default()).data["burning"];
                (port.data["burning"], world, later)
            };
            assert_eq!(run(now + 60), (1.0, true, 0.0), "lon {lon}, day {day_min}: burns for another hour");
            assert_eq!(run(now - 180), (0.0, false, 0.0), "lon {lon}, day {day_min}: out for three hours");
        }
    }

    const SITE: SiteId = SiteId { cell: CellId(0), nth: 0 };

    /// A world whose only site has known hazard facts, at longitude 0: the scene of the fixtures
    /// starts at ledger minute 0.
    fn world_at_site(events: Vec<HazardEvent>) -> (WorldState, crate::registry::LinkWorldData) {
        let (mut st, link) = world();
        let mut ss = SiteState::new(SITE, 45.0, 0.0, start());
        ss.hazard_site = Some(hz::Site::flat(we_planet::Biome::Grassland));
        ss.hazards.events = events;
        st.sites.insert(SITE, ss);
        (st, link)
    }

    fn now_event(id: &str, data: HazardKind) -> HazardEvent {
        HazardEvent { id: id.to_string(), day: 0, minute: 0, dur_min: 1, near: true, start: 0, data }
    }

    /// spec-mind-perc:F4: who survives a collapse in a scene leaves it frightened: the daily pass
    /// skips them, so the scene itself has to store the fear.
    #[test]
    fn a_quake_in_a_scene_leaves_stored_fear() {
        let or = we_sim::WorldOracles::bare();
        let morale = &or.mind.morale;
        let (mut calm, mut panicked, mut dead) = (0, 0, 0);
        for k in 0..80 {
            let quake = HazardKind::Quake { mw: 7.5, dist_km: 5.0, mmi: 10.0, collapse: 1.0, main: true, level: 4 };
            let (mut st, mut link) = world_at_site(vec![now_event(&format!("quake.d0.{k}"), quake)]);
            let who = st.add_person(&or, we_sim::PersonInit::new(format!("caught.{k}"), SITE)).unwrap().0;
            let mut s = room(&format!("caught_{k}"));
            s.site = Some(SITE);
            let a = add(&mut s, who.0, 3.0, 3.0);
            begin(&mut s, &mut st, &mut link);
            harm_step(&mut s);
            if k % 2 == 0 {
                s.actor_mut(a).unwrap().fear = FearState::Panic;
            }
            let (alive, state) = (s.actors[&a].alive, s.actors[&a].fear);
            // the scene goes on for one half-life of fear
            s.minute += 10;
            let mut w = LinkWorld::new(&mut st, &mut link).with_oracles(&or);
            HazardsLink.scene_end(&mut s, &mut w, None).unwrap();
            let got = st.people.get(who).unwrap().mind.fear.at(s.minute, morale);
            let want = match (alive, state) {
                (false, _) => {
                    dead += 1;
                    0.0
                }
                (true, FearState::Panic) => {
                    panicked += 1;
                    90.0
                }
                // a collapsed house: lethality 0.1
                (true, _) => {
                    calm += 1;
                    10.0
                }
            };
            assert_eq!(got, we_mind::mind::morale::calm(want, 10, morale), "{k}: alive {alive}, {state:?}");
            assert!(s.hazards.frights.is_empty());
        }
        assert!(calm > 0 && panicked > 0 && dead > 0, "calm {calm}, panicked {panicked}, dead {dead}");
    }

    /// Without the world's mind configuration the fear cannot be stored: a gap, not a silent loss.
    #[test]
    fn fear_that_cannot_be_stored_is_a_gap() {
        let (mut st, mut link) = world_at_site(vec![]);
        let mut s = scene("no_mind_config");
        s.hazards.frights.push(HazardFright { person: PersonId(1), minute: s.minute, fear: 10.0 });
        store_fear(&mut s, &mut LinkWorld::new(&mut st, &mut link));
        assert!(s.has_gap("hazards.no_mind_config"));
    }

    /// A wildfire that sets the scene place burning is announced, harms nobody and stays open for
    /// the daily step, which settles whether the person loses a home to it.
    #[test]
    fn a_wildfire_at_the_scene_is_left_to_the_daily_step() {
        let fire = HazardKind::WildfireReach { fire: "f1".to_string(), fuel: we_hazards::physics::sky::Fuel::Grass, moisture: 5.0, ros: 0.5, bearing: 0.0, bldg_p: 1.0 };
        let (mut st, mut link) = world_at_site(vec![now_event("wildfire_reach.d0.f1", fire)]);
        let mut s = scene("wildfire");
        s.site = Some(SITE);
        let a = add(&mut s, 1, 5.0, 5.0);
        begin(&mut s, &mut st, &mut link);
        let evs = harm_step(&mut s);
        assert!(evs.iter().any(|e| matches!(&e.kind, SceneEventKind::Hazard { kind, .. } if kind == "wildfire_reach")));
        assert!(s.actors[&a].alive);
        let or = we_sim::WorldOracles::bare();
        HazardsLink.scene_end(&mut s, &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or), None).unwrap();
        let applied = &st.sites.get(SITE).unwrap().hazards.applied;
        assert!(!applied.contains_key("wildfire_reach.d0.f1"), "{applied:?}");
    }

    /// Thunder starts no public event, but its lightning harm needs the site: a missing one is a gap.
    #[test]
    fn thunder_without_a_site_is_a_gap() {
        let mut s = scene("thunder_no_site");
        add(&mut s, 1, 5.0, 5.0);
        let at = window(&s).0;
        let thunder = HazardEvent { id: "thunder.d0.all".to_string(), day: 0, minute: at, dur_min: 60, near: true, start: at, data: HazardKind::Thunder { hours: 1, ng: 0.054 } };
        s.hazards.ledger = Some(HazardLedger { events: vec![thunder], ..HazardLedger::default() });
        assert!(harm_step(&mut s).is_empty());
        assert!(s.has_gap("hazards.no_site"));
        assert!(s.hazards.ledger.is_some(), "the ledger is put back");
    }

    /// spec-body-env:SPEC5-05: the address of who lives at the place decides house or flat, before
    /// the housing of the settlement.
    #[test]
    fn the_address_of_the_residents_decides_the_building_class() {
        use hz::BuildingClass;
        use we_hazards::physics::volcano::RoofClass;
        let or = we_sim::WorldOracles::bare();
        let built = |urban: bool, flat: Option<u16>| {
            let (mut st, mut link) = world_at_site(vec![]);
            let ss = st.sites.get_mut(SITE).unwrap();
            ss.tech = we_contracts::genesis::TechTier::Modern;
            ss.urban = urban;
            let who = st.add_person(&or, we_sim::PersonInit::new("tenant", SITE)).unwrap().0;
            let mut s = room("address");
            s.site = Some(SITE);
            let p = st.people.get_mut(who).unwrap();
            p.ext.home = Some(s.place);
            p.ext.address = Some(we_sim::homes::Address { street: 1, house: 2, flat });
            begin(&mut s, &mut st, &mut link);
            s.hazards.building
        };
        assert_eq!(built(false, Some(3)), Some((BuildingClass::Concrete, RoofClass::RcOld)), "a flat in a village");
        assert_eq!(built(true, None), Some((BuildingClass::Masonry, RoofClass::Timber)), "a house in a town");
    }

    /// An open scene saved before the ledger offset was kept is refused, not run on offset 0.
    #[test]
    fn a_saved_scene_without_the_ledger_offset_is_refused() {
        let mut v = serde_json::to_value(HazardScene::default()).unwrap();
        assert!(serde_json::from_value::<HazardScene>(v.clone()).is_ok());
        v.as_object_mut().unwrap().remove("ledger_off_min").expect("the offset is always written");
        let e = serde_json::from_value::<HazardScene>(v).unwrap_err();
        assert!(e.to_string().contains("ledger_off_min"), "{e}");
    }
}
