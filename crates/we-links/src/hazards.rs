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
use we_contracts::scales::{BearingKey, Channel, HearLevel, Light, PerceptFlag, PerceptLevel, SightLevel, SmellLevel, VibrationLevel};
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
    /// Events already announced by a public Hazard event.
    pub fired: BTreeSet<String>,
    /// People harmed in this scene per event (the fold-back set).
    pub applied: BTreeMap<String, BTreeSet<PersonId>>,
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

/// The window of the current moment in world minutes: [minute, minute + ceil(step_s / 60)).
pub fn window(s: &Scene) -> (i64, i64) {
    let n = (s.step_s / 60.0).ceil() as i64;
    (s.minute, s.minute + n.max(1))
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

/// Events of the scene's ledger overlapping [m0, m1) (w2 4 hazards::events_between).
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
/// rules with the scene place); deaths become Death events; the harmed are recorded in 'applied'.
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
        if !starting.is_empty() {
            s.gap(LinkId::Hazards, "hazards.no_site", format!("{:?}", s.site));
        }
        s.hazards.ledger = Some(ledger);
        return out;
    };
    let settle = match s.hazards.settle {
        Some(x) => x,
        None => {
            // a site set by the host without the settlement figures: one-resident disc, 24 h day
            if !starting.is_empty() {
                s.gap(LinkId::Hazards, "hazards.no_settle", format!("{site_id:?}"));
            }
            SceneSettle { settle_km: we_sim::hazards::sim_footprint_km(1), day_min: 1440 }
        }
    };
    let tables = hz::tables_for(&site, settle.day_min as f64);
    let dice = we_sim::hazards::site_dice(s.seed, site_id);
    let params = hz::HazardParams::default();
    let Some((class, roof)) = s.hazards.building else {
        // the site's facts were set by the host without the building: no class to resolve with
        if !starting.is_empty() {
            s.gap(LinkId::Hazards, "hazards.no_building", format!("{:?}", s.place));
        }
        s.hazards.ledger = Some(ledger);
        return out;
    };
    let places = [PlaceInfo { id: s.place, indoor: !outdoor(s), home: None, class, roof }];
    let none = SceneWeather { day: 0, hours: vec![], month: MonthClimate::default() };
    let weather = s.hazards.weather.clone().unwrap_or(none);
    let ctx = SettlementCtx { site: &site, tables: &tables, weather: &weather, day_min: settle.day_min, settle_km: settle.settle_km, tech: s.tech, places: &places, people: &[], hearths: &[], dice: &dice, params: &params };
    let fx = hz::scene_resolve(&mut ledger, &ctx, w, &mut actors);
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
            }
        }
    }
    for f in fx {
        let who = ActorId::from(f.person);
        s.hazards.applied.entry(f.event.clone()).or_default().insert(f.person);
        match f.outcome {
            HarmOutcome::Death(c) => {
                if let Some(x) = s.actor_mut(who) {
                    x.alive = false;
                }
                out.push(SceneEvent::new(SceneEventKind::Death { cause: death_cause(c) }, Some(who), s.moment));
            }
            HarmOutcome::Wounds(ws) => {
                for (k, wound) in ws.into_iter().enumerate() {
                    put_wound(s, who, f.event.as_str(), k as u64, &wound);
                    s.effects.push(Effect::Wound { who, wound });
                }
            }
            HarmOutcome::Fled | HarmOutcome::None => {}
        }
    }
    s.hazards.ledger = Some(ledger);
    out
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
/// Places of a settlement on fire at ledger minute `at` (a burnt-out row is not listed).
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
        let (lat, lon, day_min) = (st.lat, st.lon, st.day_min);
        let clock = st.clock(w.state.epoch);
        let site_facts = match (&st.hazard_site, w.oracles.and_then(|o| o.model.as_ref())) {
            (Some(x), _) => Some(x.clone()),
            (None, Some(m)) => hz::site_of(&m.planet, lat, lon).ok(),
            (None, None) => None,
        };
        if site_facts.is_none() {
            s.gap(LinkId::Hazards, "hazards.no_site", format!("{site:?}"));
        }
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
    /// The harmed of this scene go back into the world's ledger (the daily step skips them).
    fn scene_end(&self, s: &mut Scene, w: &mut LinkWorld<'_>, _l: Option<&we_contracts::scene::SceneLog>) -> LinkResult<()> {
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
