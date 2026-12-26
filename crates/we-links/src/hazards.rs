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
use we_contracts::effect::{Effect, WoundSpec};
use we_contracts::perception::{Percept, PerceptSource, WhatKey};
use we_contracts::scales::{BearingKey, Channel, FearState, HearLevel, Light, PerceptFlag, PerceptLevel, SightLevel, SmellLevel, VibrationLevel};
use we_core::id::{ActorId, PersonId};
use we_hazards::local::{self as hz, CueBearing, CueKind, HarmOutcome, HazardCue, HazardEvent, HazardHour, HazardKind, HazardLedger, MonthClimate, OutsideWeather, PlaceInfo, PlaceView, SettlementCtx, WeatherSource, WorldDay};
use we_mind::events::MindEvent;

/// Outdoor place kinds (w2 3.6); a place with outdoor light counts too.
pub const OUTDOOR_KINDS: [&str; 6] = ["street", "yard", "market", "field", "pier", "water"];
/// First transient percept source id of hazard cues (one id per cue kind).
pub const CUE_SRC_BASE: u32 = 1000;

/// Hazard state of the scene.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct HazardScene {
    /// The settlement's hazard ledger as the scene works on it (events, damage, burning, applied);
    /// 'applied' is folded back when a person leaves and at the end. None = the scene has no
    /// settlement (no hazards).
    pub ledger: Option<HazardLedger>,
    /// \[NEW\] Ledger minute minus world minute of the scene: the ledger counts minutes of the site's
    /// local days (epoch and longitude offset, see `we_sim::state::SiteState::ledger_minute`), the
    /// scene clock world minutes.
    /// Set with the ledger at scene start. No serde default: an open scene saved without it cannot
    /// be read against its ledger, so it is refused instead of running on the wrong clock.
    pub ledger_off_min: i64,
    /// Events already announced by a public Hazard event.
    pub fired: BTreeSet<String>,
    /// People this scene settled each event for, hurt or not (the fold-back set): they were here when
    /// it struck, so the daily step does not strike them again at their home.
    pub applied: BTreeMap<String, BTreeSet<PersonId>>,
    /// \[NEW\] (spec-mind-perc:F4) People a hazard threatened or hurt in this scene, folded into their
    /// stored fear (`mind.fear`) when they leave ([`leave`]) or at the end.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frights: Vec<HazardFright>,
    /// \[NEW\] (spec-mind-perc:F4) The `FearChanged` events of the fear stored so far. The host takes
    /// them after the point that stored it, logs them, and breaks off the old action of the people
    /// they name (`we_sim::hazards::break_off`) once it has released them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raised: Vec<MindEvent>,
    /// \[NEW\] (spec-mind-perc:F4) Worst burn degree already counted in 'frights' per person burnt in
    /// a scene that opened in a hazard fire.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub burnt: BTreeMap<PersonId, u8>,
    /// The settlement's own hazard facts (we-sim `SiteState.hazard_site`, else derived from the
    /// planet model like the daily step), copied at scene start. None = unknown (the planet model
    /// failed, gap 'hazards.site', or there is none): harm is skipped with the gap
    /// 'hazards.no_site' (never a substituted site, as in the daily step).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<hz::Site>,
    /// The settlement context of the daily step (same disc, same day length) copied at scene start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settle: Option<SceneSettle>,
    /// Hourly weather of the scene's local day from the weather oracle. None = no oracle rows (gap
    /// 'hazards.no_weather'); the scene harm rules read no weather, so harm still resolves. The
    /// thunder sign comes from the row of the current hour (`thunder_now`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weather: Option<SceneWeather>,
    /// \[NEW\] (s10 9.8) Structural and roof class of the scene's building, as the daily step gives
    /// it (`we_sim::hazards::building_class` of the place), copied at scene start with the site.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub building: Option<(hz::BuildingClass, we_hazards::physics::volcano::RoofClass)>,
    /// \[NEW\] The places of the daily step (`we_sim::hazards::home_places`: the homes and every other place
    /// of the settlement graph), copied at scene start with the site: a slide or a roof strike picks the
    /// places it hits from the whole settlement, not from the scene place alone. No serde default:
    /// without it every slide would hit the scene.
    pub homes: Vec<PlaceInfo>,
}

/// \[NEW\] The threat a hazard of the scene was to one person (spec-mind-perc:F4).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HazardFright {
    pub person: PersonId,
    /// World minute the threat struck: the fear calms from here on (s07 8.5). An event can start
    /// minutes after its moment (a sleep scene has moments of 30 min), so this is the start of the
    /// event.
    pub minute: i64,
    /// Fear intensity 0..100 on the scale of the daily pass: 100 x expected lethality of the event,
    /// or the s06 3.18 threat level of the wound it dealt if that is graver. 0 for a person with
    /// only a wound that does not bleed; a panic still counts at the end. A burn
    /// in a hazard fire has the intensity of its own fear check (`Threat::Fire`).
    pub fear: f64,
    /// The person was in panic when the threat struck. Counts for someone who is no longer in the
    /// scene when the fear is stored; for who is still here their present state does.
    pub panic: bool,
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

/// Does it thunder in an hour the current moment touches (w2 3.6 "thunder this hour"): the hourly
/// rows of the scene's local day, on the ledger clock. A minute outside that day has no row.
fn thunder_now(s: &Scene) -> bool {
    let (Some(x), Some(settle)) = (&s.hazards.weather, s.hazards.settle) else { return false };
    let (m0, m1) = window(s);
    let midnight = x.day * settle.day_min;
    let (from, to) = ((m0 - midnight).max(0), (m1 - midnight).min(settle.day_min));
    from < to && (0i64..).step_by(60).zip(&x.hours).any(|(h, row)| row.thunder && h < to && h + 60 > from)
}

fn outside_weather(s: &Scene) -> OutsideWeather {
    let e = s.outside.as_ref().or(s.env.as_ref());
    OutsideWeather { thunder: thunder_now(s), wind_ms: e.map_or(0.0, |e| e.wind_ms), wind_from_deg: e.map_or(0.0, |e| e.wind_from.deg()), daylight: e.is_none_or(|e| e.is_day) }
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
            p.entry(a.id).or_default().push(Percept { src: PerceptSource::Transient(CUE_SRC_BASE + c.cue as u32), level: level_of(c), bearing: bearing_of(c.bearing), what, traits: vec![], flags, strength: 1.0, dist_m: None, place: None });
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

/// The hazard behind a death cause of a scene, the inverse of `death_cause`; None for a cause that no
/// hazard event has.
pub fn hazard_cause(c: &DeathCause) -> Option<hz::DeathCause> {
    Some(match c {
        DeathCause::Rubble => hz::DeathCause::CrushedInCollapse,
        DeathCause::Drowned => hz::DeathCause::Drowned,
        DeathCause::CarriedAway => hz::DeathCause::SweptByWave,
        DeathCause::Pyroclastic => hz::DeathCause::PyroclasticFlow,
        DeathCause::Buried => hz::DeathCause::Buried,
        DeathCause::Lightning => hz::DeathCause::Lightning,
        DeathCause::Fire | DeathCause::Wounds | DeathCause::Other(_) => return None,
    })
}

/// \[NEW\] (spec-mind-perc:F4) Records the people burnt in a scene that opened in a hazard fire (the
/// ledger has the place burning at scene start, so `fire::acts::hazard_fires` lit it). The fire link
/// deals the burn and rolls its fear check from the second degree on; the same burns count here,
/// each degree once.
fn fire_frights(s: &mut Scene) {
    let start = s.start.minute().0 + s.hazards.ledger_off_min;
    let lit = s.fire.fire_ok && s.hazards.ledger.as_ref().is_some_and(|l| hz::burning_at(l, s.place, start));
    if !lit {
        return;
    }
    let minute = s.minute;
    let mut worse: Vec<(u8, HazardFright)> = Vec::new();
    for (a, degree) in s.fire.degree.iter().filter(|(_, d)| **d >= 2) {
        let (Some(person), Some(x)) = (a.person(), s.actor(*a)) else { continue };
        if s.hazards.burnt.get(&person).is_none_or(|d| d < degree) {
            let fear = fear::intensity(&Threat::Fire { degree: *degree }, x.height_m());
            worse.push((*degree, HazardFright { person, minute, fear, panic: x.fear == FearState::Panic }));
        }
    }
    for (degree, f) in worse {
        s.hazards.burnt.insert(f.person, degree);
        s.hazards.frights.push(f);
    }
}

/// Resolve (w2 3.6): every near event starting in the window and not yet fired is announced once;
/// then every living person on the arena gets fear (flood: water threat; else the expected
/// lethality as a strike threat, key "fear:{actor}:hazard:{eid}:{moment}") and harm (the daily
/// rules with the scene place); deaths become Death events; everybody the event was settled for is
/// recorded in 'applied', the threatened in 'frights', once per person and event: an event that was
/// already going on when the moment began frightens nobody anew. \[NEW\] A person a wildfire drives
/// out (`Fled`) is not recorded in 'applied': the scene plays the threat and the running, while
/// losing a home to the fire is settled by the daily step, at the person's home.
pub fn harm_step(s: &mut Scene) -> Vec<SceneEvent> {
    fire_frights(s);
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
        // the subject of the gap of scene start, so one missing input is one row
        let about = s.site.map_or_else(|| "None".to_string(), |x| format!("{x:?}"));
        s.gap(LinkId::Hazards, "hazards.no_site", about);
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
    // The settlement graph of the daily step with the scene place as it is now: a slide or a strike
    // that lands on another place does nothing here. The scene place stays in the building the graph has
    // it in, since a roof strike picks buildings. A place the graph does not know is one more place.
    let home = s.hazards.homes.iter().find(|p| p.id == s.place).and_then(|p| p.home);
    let ground_burns = match s.place_kind {
        Some(kind) => hz::ground_burns(kind),
        None => {
            // a scene set by the host without its place kind; only a wildfire front outdoors reads the ground
            if outdoor(s) && starting.iter().any(|e| matches!(e.data, HazardKind::WildfireReach { .. })) {
                s.gap(LinkId::Hazards, "hazards.no_place_kind", format!("{:?}", s.place));
            }
            false
        }
    };
    let here = PlaceInfo { id: s.place, indoor: !outdoor(s), home, ground_burns, class, roof };
    let places: Vec<PlaceInfo> = s.hazards.homes.iter().copied().filter(|p| p.id != s.place).chain([here]).collect();
    let none = SceneWeather { day: 0, hours: vec![], month: MonthClimate::default() };
    let weather = s.hazards.weather.clone().unwrap_or(none);
    let ctx = SettlementCtx { site: &site, tables: &tables, weather: &weather, day_min: settle.day_min, settle_km: settle.settle_km, tech: s.tech, places: &places, people: &[], hearths: &[], dice: &dice, params: &params };
    // One event at a time, in the order of the ledger: `SceneActor.threat` is the highest threat of
    // the events it is resolved for, and each event frightens by its own (w2 3.6), from its own start.
    // Who was settled (`applied`) and who is dead carries over from one to the next. An event that
    // started before this moment strikes nobody now, so it is no threat of this moment either.
    let events: Vec<HazardEvent> = hz::events_between(&ledger, w.0, w.1).into_iter().filter(|e| e.start >= w.0).cloned().collect();
    let kept = std::mem::take(&mut ledger.events);
    let mut fx = Vec::new();
    let mut threats: BTreeMap<(&str, PersonId), f64> = BTreeMap::new();
    let off = s.hazards.ledger_off_min;
    let struck = |start: i64| start - off;
    // everybody threatened or hurt and the world minute it struck, with the daily pass's intensity
    // (100 x expected lethality, or the threat level of the wound received, whichever is higher)
    let mut caught: BTreeMap<(PersonId, i64), f64> = BTreeMap::new();
    for e in &events {
        ledger.events = vec![e.clone()];
        for a in actors.iter_mut() {
            a.threat = 0.0;
        }
        let settled = hz::scene_resolve(&mut ledger, &ctx, w, &mut actors);
        for a in &actors {
            threats.insert((e.id.as_str(), a.person), a.threat);
        }
        // only who the event is settled for now: a later moment of the same minute, or a person the
        // event was settled for before, has the threat again but not a second fright
        for f in &settled {
            let x = we_mind::mind::morale::round3(100.0 * threats[&(e.id.as_str(), f.person)]);
            if x > 0.0 {
                let felt = caught.entry((f.person, struck(e.start))).or_insert(0.0);
                *felt = felt.max(x);
            }
        }
        fx.extend(settled);
    }
    ledger.events = kept;
    // fear first (w2 3.6: fear, then harm), for each newly started event
    for a in &actors {
        let who = ActorId::from(a.person);
        for e in &starting {
            let threat = match e.data {
                HazardKind::Flood { depth_m, flow_ms, .. } => Threat::Water { depth_m, flow_ms },
                _ => Threat::Strike { lethality: threats[&(e.id.as_str(), a.person)] },
            };
            if let Some(ev) = fear::check(s, who, &threat, 0.0, ("fear", who, "hazard", e.id.as_str(), u64::from(s.moment))) {
                out.push(ev);
                caught.entry((a.person, struck(e.start))).or_insert(0.0);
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
                let felt = caught.entry((f.person, struck(f.minute))).or_insert(0.0);
                for (k, wound) in ws.into_iter().enumerate() {
                    if put_wound(s, who, f.event.as_str(), k as u64, &wound) {
                        *felt = felt.max(wound_fear(s, who, &wound));
                    }
                    // the body takes the id of the sheet's row, so an aid of the wound reaches it there
                    let id = Some(hazard_wound_id(who, f.event.as_str(), k as u64));
                    s.effects.push(Effect::Wound { who, wound: WoundSpec { id, ..wound } });
                }
            }
            // A flight costs nothing here and is left to the daily step (see above), which decides from the
            // damage of the home itself whether it is lost: running from a burning field never costs it.
            HarmOutcome::Fled | HarmOutcome::None => {}
        }
    }
    for ((person, minute), fear) in caught {
        let panic = s.actor(ActorId::from(person)).is_some_and(|a| a.fear == FearState::Panic);
        s.hazards.frights.push(HazardFright { person, minute, fear, panic });
    }
    s.hazards.ledger = Some(ledger);
    out
}

/// \[NEW\] (spec-mind-perc:F4) `who` leaves a scene that goes on: their hazard fear goes into their
/// mind now, since it halves every 10 minutes and the world acts for them from here on, and the
/// events settled for them into the world's ledger, since a daily pass before the end of the scene
/// settles them as everybody else. The host calls this before it takes the actor out of the scene,
/// then takes `HazardScene.raised`.
pub fn leave(s: &mut Scene, w: &mut LinkWorld<'_>, who: ActorId) {
    if let Some(p) = who.person() {
        store_fear(s, w, Some(p));
        fold_applied(s, w, Some(p));
    }
}

/// Moves the record of the events this scene settled for `who` (None = for everybody) into the ledger
/// of the site, where the daily step skips them. The scene's own ledger keeps it, so who comes back
/// into the scene is not struck again either.
fn fold_applied(s: &mut Scene, w: &mut LinkWorld<'_>, who: Option<PersonId>) {
    let Some(st) = s.site.and_then(|site| w.state.sites.get_mut(site)) else { return };
    for (id, people) in s.hazards.applied.iter_mut() {
        let settled: BTreeSet<PersonId> = match who {
            Some(p) => people.take(&p).into_iter().collect(),
            None => std::mem::take(people),
        };
        if !settled.is_empty() {
            st.hazards.applied.entry(id.clone()).or_default().extend(settled);
        }
    }
    s.hazards.applied.retain(|_, people| !people.is_empty());
}

/// \[NEW\] (spec-mind-perc:F4, s07 8.5) Folds the scene's hazard threats to `who` (None = to everybody)
/// into the stored fear of the living, as the daily pass does for people outside scenes
/// (`we_sim::hazards::frighten`): the intensity of the threat, or the panic arousal floor
/// (`arousal_fear_level`, 0.9 = 90) for a person the scene leaves in panic, calmed for the minutes
/// since the threat. Someone who is no longer in the scene keeps the state the threat put them in.
/// The scene has already rolled the fear save and logged it (FearShaken, FearPanic), so nothing is
/// rolled here. Fear no stronger than what the person still has changes nothing; a raise is
/// reported in `HazardScene.raised`.
fn store_fear(s: &mut Scene, w: &mut LinkWorld<'_>, who: Option<PersonId>) {
    let (frights, stay): (Vec<HazardFright>, Vec<HazardFright>) = std::mem::take(&mut s.hazards.frights).into_iter().partition(|f| who.is_none_or(|p| p == f.person));
    s.hazards.frights = stay;
    if frights.is_empty() {
        return;
    }
    let Some(or) = w.oracles else {
        s.gap(LinkId::Hazards, "hazards.no_mind_config", frights.len());
        return;
    };
    let morale = &or.mind.morale;
    let floor = we_sim::hazards::panic_fear(or);
    let now = s.minute;
    let mut left: BTreeMap<PersonId, f64> = BTreeMap::new();
    for f in frights {
        let (alive, panicked) = s.actor(ActorId::from(f.person)).map_or((true, f.panic), |a| (a.alive, a.fear == FearState::Panic));
        if !alive {
            continue;
        }
        let mut felt = f.fear;
        if panicked {
            match floor {
                Some(x) => felt = felt.max(x),
                None => s.gap(LinkId::Hazards, "hazards.fear_level", "panic"),
            }
        }
        let x = left.entry(f.person).or_insert(0.0);
        *x = x.max(we_mind::mind::morale::calm(felt, now - f.minute, morale));
    }
    for (pid, x) in left {
        let Some(p) = w.state.people.get_mut(pid).filter(|p| p.core.alive) else { continue };
        if x > p.mind.fear.at(now, morale) {
            s.hazards.raised.push(we_mind::effects::raise_fear(&mut p.mind, pid, now, x, &or.mind));
        }
    }
}

/// Deterministic id of the k-th hazard wound of an actor from one event (the same harm gives the
/// same id, so a repeated resolve never doubles it). The scene's sheet and the wound effect for the
/// world's body both use it.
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

/// \[NEW\] (spec-mind-perc:F4) Fear intensity 0..100 of a hazard wound by the rule of the daily pass
/// (`we_sim::hazards::apply_world_effects`): its s06 3.18 threat level, 100 x the chance of dying of
/// it, so 0 for a wound that does not bleed. The blood volume is that of the sheet's body. A sheet
/// that gives no body is the gap 'hazards.wound_fear'. Nothing is rolled here: the body link makes the
/// fear save of a new wound (`body::fear_step`).
fn wound_fear(s: &mut Scene, who: ActorId, w: &we_contracts::effect::WoundSpec) -> f64 {
    let Some(x) = s.actor(who) else { return 0.0 };
    let height_m = x.height_m();
    let body = match we_fight::kernel::actor_of(&x.sheet) {
        Ok(a) => a.body,
        Err(e) => {
            s.gap(LinkId::Hazards, "hazards.wound_fear", format!("{who}:{e}"));
            return 0.0;
        }
    };
    // a wound without a part lands on the chest, as in the world body (`we_sim::daily::wound_body`)
    let part = w.part.unwrap_or(we_core::scale::BodyPart::Chest);
    let row = we_body::types::Wound::new(we_contracts::keys::WoundId(0), part, w.kind, w.severity, w.bleed_ml_min, we_core::time::Instant::at_minute(s.minute));
    let lethality = we_body::bleeding::wound_lethality(&row, we_checks::body_ref::blood_volume_l(&body));
    we_mind::mind::morale::round3(fear::intensity(&Threat::Strike { lethality }, height_m))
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
/// Places of a settlement on fire at ledger minute `at` (`SiteState::ledger_minute` of the instant
/// asked about; a burnt-out row is not listed).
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
    fn scene_start(&self, s: &mut Scene, w: &mut LinkWorld<'_>) -> LinkResult<()> {
        s.hazards = HazardScene::default();
        let Some(site) = s.site else { return Ok(()) };
        let Some(st) = w.state.sites.get(site) else {
            s.gap(LinkId::Hazards, "hazards.no_site", format!("{site:?}"));
            return Ok(());
        };
        s.hazards.ledger = Some(st.hazards.clone());
        s.hazards.ledger_off_min = st.ledger_minute(w.state.epoch, s.start) - s.start.minute().0;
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
        if let Some(f) = &site_facts {
            // the building of the scene place is its row of the graph; a place that is nobody's home
            // has the housing of the site
            let homes = we_sim::hazards::home_places(w.state, w.oracles.and_then(|o| o.place_graph(site)), site, st.tech, f);
            let own = homes.iter().find(|p| p.id == s.place).map(|p| (p.class, p.roof));
            s.hazards.building = Some(own.unwrap_or_else(|| we_sim::hazards::building_class(st.tech, f, st.urban)));
            s.hazards.homes = homes;
        }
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
    /// Who this scene settled an event for goes back into the world's ledger (the daily step skips
    /// them), the fear of the threatened into their minds.
    fn scene_end(&self, s: &mut Scene, w: &mut LinkWorld<'_>, _l: Option<&we_contracts::scene::SceneLog>) -> LinkResult<()> {
        store_fear(s, w, None);
        fold_applied(s, w, None);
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
    use we_core::id::{CellId, PlaceId, SiteId};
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
                ss.hazards.burning.insert(s.place, hz::BurningPlace { fuel: we_hazards::physics::sky::Fuel::Timber, area_m2: None, moisture_pct: 10.0, day, until });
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

    /// The fear events the scene hands to its host: (person, fear).
    fn raised(s: &Scene) -> Vec<(PersonId, f64)> {
        s.hazards
            .raised
            .iter()
            .map(|e| match e {
                MindEvent::FearChanged(f) => (f.pid, f.fear),
                other => panic!("not a fear event: {other:?}"),
            })
            .collect()
    }

    /// The fear of the wounds on an actor's sheet as the daily pass counts it: the s06 threat level of
    /// the gravest one.
    fn wound_level(s: &Scene, a: ActorId) -> f64 {
        let sheet = &s.actors[&a].sheet;
        let phys = we_fight::kernel::actor_of(sheet).unwrap().body;
        let (v, params) = (we_checks::body_ref::blood_volume_l(&phys), we_body::params::BodyParams::default());
        let level = |w: &we_contracts::body::Wound| {
            let row = we_body::types::Wound::new(w.id, w.part.expect("part"), w.kind, w.severity, w.bleed_ml_min, w.since);
            we_mind::mind::morale::round3(we_body::arousal::threat_level(&we_body::arousal::ThreatKind::Strike(&row), &phys, v, &params))
        };
        sheet.wounds.iter().map(level).fold(0.0, f64::max)
    }

    /// Review pass 3 (spec-mind-perc:F4): a tree that crushes a person frightens by the wound when the
    /// wound is graver than the storm, as in the daily pass; who is missed keeps the fear of the storm.
    #[test]
    fn a_wound_graver_than_its_event_frightens_by_itself() {
        let or = we_sim::WorldOracles::bare();
        let morale = &or.mind.morale;
        let (mut crushed, mut missed) = (0, 0);
        for k in 0..200 {
            let storm = HazardKind::Storm { gust_ms: 30.0, level: 2, trees: 0.06, cover: 1.0 };
            let (mut st, mut link) = world_at_site(vec![now_event(&format!("storm.d0.{k}"), storm)]);
            let who = st.add_person(&or, we_sim::PersonInit::new(format!("crushed.{k}"), SITE)).unwrap().0;
            let mut s = scene(&format!("storm_{k}"));
            s.site = Some(SITE);
            let a = add(&mut s, who.0, 5.0, 5.0);
            begin(&mut s, &mut st, &mut link);
            harm_step(&mut s);
            let want = if s.actors[&a].sheet.wounds.is_empty() {
                missed += 1;
                6.0
            } else {
                crushed += 1;
                let level = wound_level(&s, a);
                assert!(level > 7.0, "{k}: {level} is graver than the storm");
                level
            };
            assert_eq!(s.hazards.frights, vec![HazardFright { person: who, minute: s.minute, fear: want, panic: s.actors[&a].fear == FearState::Panic }], "{k}");
            s.actor_mut(a).unwrap().fear = FearState::Steady;
            HazardsLink.scene_end(&mut s, &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or), None).unwrap();
            assert_eq!(st.people.get(who).unwrap().mind.fear.at(s.minute, morale), want, "{k}");
            assert_eq!(raised(&s), vec![(who, want)], "{k}");
        }
        assert!(crushed > 0 && missed > 0, "crushed {crushed}, missed {missed}");
    }

    /// The threat level of a wound needs the body of the sheet: a sheet that gives none is a gap, and
    /// the threat of the event still counts.
    #[test]
    fn a_wound_on_a_sheet_without_a_body_is_a_gap() {
        let storm = HazardKind::Storm { gust_ms: 30.0, level: 2, trees: 1.0, cover: 1.0 };
        let (mut st, mut link) = world_at_site(vec![now_event("storm.d0.0", storm)]);
        let mut s = scene("no_body");
        s.site = Some(SITE);
        let a = add(&mut s, 1, 5.0, 5.0);
        begin(&mut s, &mut st, &mut link);
        s.actor_mut(a).unwrap().sheet.mass_kg = 0.0;
        harm_step(&mut s);
        assert_eq!(s.actors[&a].sheet.wounds.len(), 1);
        assert!(s.has_gap("hazards.wound_fear"), "{:?}", s.diag);
        assert_eq!(s.hazards.frights.iter().map(|f| f.fear).collect::<Vec<_>>(), vec![100.0]);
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
                // a collapsed house: lethality 0.1, or a graver wound (a crushed neck)
                (true, _) => {
                    calm += 1;
                    wound_level(&s, a).max(10.0)
                }
            };
            assert_eq!(got, we_mind::mind::morale::calm(want, 10, morale), "{k}: alive {alive}, {state:?}");
            assert!(s.hazards.frights.is_empty());
            let told = if alive { vec![(who, got)] } else { vec![] };
            assert_eq!(raised(&s), told, "{k}: the host is told of the fear, as in the daily pass");
        }
        assert!(calm > 0 && panicked > 0 && dead > 0, "calm {calm}, panicked {panicked}, dead {dead}");
    }

    /// Review pass 2 (spec-mind-perc:F4): in a moment of 30 min the fear calms from the minute the
    /// event struck, not from the start of the moment, so a panic of the last minutes still calls for
    /// flight at the end. An event of the same moment that threatens nobody here (a fire in another
    /// house) moves nothing.
    #[test]
    fn a_fright_of_a_long_moment_counts_from_the_strike() {
        let or = we_sim::WorldOracles::bare();
        let morale = &or.mind.morale;
        let mut survived = 0;
        for k in 0..40 {
            let quake = HazardKind::Quake { mw: 7.5, dist_km: 5.0, mmi: 10.0, collapse: 1.0, main: true, level: 4 };
            let quake = HazardEvent { minute: 25, start: 25, ..now_event(&format!("quake.d0.{k}"), quake) };
            let elsewhere = HazardKind::HouseFire { place: PlaceId(9) };
            let elsewhere = HazardEvent { minute: 28, start: 28, ..now_event(&format!("house_fire.d0.{k}"), elsewhere) };
            let (mut st, mut link) = world_at_site(vec![quake, elsewhere]);
            let who = st.add_person(&or, we_sim::PersonInit::new(format!("asleep.{k}"), SITE)).unwrap().0;
            let mut s = room(&format!("long_{k}"));
            s.site = Some(SITE);
            s.step_s = 1800.0;
            let a = add(&mut s, who.0, 3.0, 3.0);
            begin(&mut s, &mut st, &mut link);
            let opened = s.minute;
            assert_eq!(harm_step(&mut s).iter().filter(|e| matches!(e.kind, SceneEventKind::Hazard { .. })).count(), 2, "{k}: both start in the moment");
            if !s.actors[&a].alive {
                continue;
            }
            survived += 1;
            let rows: Vec<(i64, f64)> = s.hazards.frights.iter().map(|f| (f.minute - opened, f.fear)).collect();
            assert_eq!(rows, vec![(25, wound_level(&s, a).max(10.0))], "{k}");
            s.actor_mut(a).unwrap().fear = FearState::Panic;
            s.advance_clock();
            assert_eq!(s.minute, opened + 30);
            HazardsLink.scene_end(&mut s, &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or), None).unwrap();
            let fear = st.people.get(who).unwrap().mind.fear.at(s.minute, morale);
            assert_eq!(fear, we_mind::mind::morale::calm(90.0, 5, morale), "{k}");
            assert!(fear >= morale.flee_threshold, "{k}: {fear}");
        }
        assert!(survived > 0);
    }

    /// Two strikes of one long moment are two threats, each with its own minute and strength: the
    /// later, weaker one does not take over the strength of the first, nor the first its minute.
    #[test]
    fn two_strikes_of_a_long_moment_keep_their_own_minutes() {
        let or = we_sim::WorldOracles::bare();
        let morale = &or.mind.morale;
        let mut survived = 0;
        for k in 0..40 {
            let shock = |start: i64, collapse: f64| {
                let data = HazardKind::Quake { mw: 7.0, dist_km: 5.0, mmi: 7.5, collapse, main: start == 2, level: 2 };
                HazardEvent { minute: start, start, ..now_event(&format!("quake.d0.{k}.{start}"), data) }
            };
            let (mut st, mut link) = world_at_site(vec![shock(2, 1.0), shock(25, 0.0001)]);
            let who = st.add_person(&or, we_sim::PersonInit::new(format!("shaken.{k}"), SITE)).unwrap().0;
            let mut s = room(&format!("twice_{k}"));
            s.site = Some(SITE);
            s.step_s = 1800.0;
            let a = add(&mut s, who.0, 3.0, 3.0);
            begin(&mut s, &mut st, &mut link);
            let opened = s.minute;
            harm_step(&mut s);
            if !s.actors[&a].alive {
                continue;
            }
            survived += 1;
            assert_eq!(s.hazards.ledger.as_ref().map(|l| l.events.len()), Some(2), "{k}: the events are kept");
            let rows: Vec<(i64, f64)> = s.hazards.frights.iter().map(|f| (f.minute - opened, f.fear)).collect();
            let first = wound_level(&s, a).max(10.0);
            assert_eq!(rows, vec![(2, first), (25, 0.001)], "{k}");
            s.actor_mut(a).unwrap().fear = FearState::Steady;
            s.advance_clock();
            HazardsLink.scene_end(&mut s, &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or), None).unwrap();
            let fear = st.people.get(who).unwrap().mind.fear.at(s.minute, morale);
            assert_eq!(fear, we_mind::mind::morale::calm(first, 28, morale), "{k}");
        }
        assert!(survived > 0);
    }

    /// Review pass 2 (w2 3.6): what a scene settled for a person is in the world's ledger as soon as
    /// they leave, for the daily pass of a midnight before the scene ends; for the others at the end.
    #[test]
    fn who_leaves_the_scene_takes_the_settled_events_along() {
        let or = we_sim::WorldOracles::bare();
        let id = "tsunami.d0.0";
        let wave = HazardKind::Tsunami { wave_m: 0.1, death: 0.0, mw: 7.0 };
        let (mut st, mut link) = world_at_site(vec![now_event(id, wave)]);
        let mut s = scene("leaves_settled");
        s.site = Some(SITE);
        add(&mut s, 1, 5.0, 5.0);
        add(&mut s, 2, 6.0, 5.0);
        begin(&mut s, &mut st, &mut link);
        harm_step(&mut s);
        let mut w = LinkWorld::new(&mut st, &mut link).with_oracles(&or);
        let settled = |w: &LinkWorld<'_>| w.state.sites.get(SITE).unwrap().hazards.applied.clone();
        assert!(settled(&w).is_empty(), "nobody left yet");
        leave(&mut s, &mut w, pid(1));
        assert_eq!(settled(&w), BTreeMap::from([(id.to_string(), BTreeSet::from([PersonId(1)]))]));
        s.actors.remove(&pid(1));
        HazardsLink.scene_end(&mut s, &mut w, None).unwrap();
        assert_eq!(settled(&w), BTreeMap::from([(id.to_string(), BTreeSet::from([PersonId(1), PersonId(2)]))]));
        assert!(s.hazards.applied.is_empty());
    }

    /// Who runs from the hazard and is out of the scene before it ends is frightened too: at once
    /// when the host reports the leaver, else at the end. Who died after leaving is not.
    #[test]
    fn a_person_who_left_the_scene_keeps_the_fear() {
        let or = we_sim::WorldOracles::bare();
        let morale = &or.mind.morale;
        let (mut calm, mut panicked) = (0, 0);
        for k in 0..60 {
            let quake = HazardKind::Quake { mw: 7.5, dist_km: 5.0, mmi: 10.0, collapse: 1.0, main: true, level: 4 };
            let (mut st, mut link) = world_at_site(vec![now_event(&format!("quake.d0.{k}"), quake)]);
            let [told, untold, dies] = ["told", "untold", "dies"].map(|n| st.add_person(&or, we_sim::PersonInit::new(format!("{n}.{k}"), SITE)).unwrap().0);
            let mut s = room(&format!("left_{k}"));
            s.site = Some(SITE);
            for (n, who) in [told, untold, dies].into_iter().enumerate() {
                let a = add(&mut s, who.0, 1.0 + n as f64, 3.0);
                if k % 2 == 0 {
                    s.actor_mut(a).unwrap().fear = FearState::Panic;
                }
            }
            begin(&mut s, &mut st, &mut link);
            harm_step(&mut s);
            // what each survivor takes along: the panic floor, or a collapsed house (0.1) or a graver wound
            let felt: BTreeMap<PersonId, f64> = [told, untold, dies]
                .into_iter()
                .filter_map(|p| s.actor(ActorId::from(p)).filter(|a| a.alive).map(|a| (p, if a.fear == FearState::Panic { 90.0 } else { wound_level(&s, a.id).max(10.0) })))
                .collect();
            if felt.len() < 3 {
                continue;
            }
            let mut w = LinkWorld::new(&mut st, &mut link).with_oracles(&or);
            leave(&mut s, &mut w, ActorId::from(told));
            assert_eq!(raised(&s), vec![(told, felt[&told])], "{k}: in full and at once");
            assert_eq!(s.hazards.frights.len(), 2, "{k}: the others are still in the scene");
            s.actors.clear();
            w.state.people.get_mut(dies).unwrap().core.alive = false;
            s.minute += 10;
            HazardsLink.scene_end(&mut s, &mut w, None).unwrap();
            let after = we_mind::mind::morale::calm(felt[&untold], 10, morale);
            assert_eq!(raised(&s), vec![(told, felt[&told]), (untold, after)], "{k}");
            assert_eq!(st.people.get(untold).unwrap().mind.fear.at(s.minute, morale), after, "{k}");
            assert_eq!(st.people.get(dies).unwrap().mind.fear.at(s.minute, morale), 0.0, "{k}");
            if felt[&untold] >= 90.0 {
                panicked += 1;
            } else {
                calm += 1;
            }
        }
        assert!(calm > 0 && panicked > 0, "calm {calm}, panicked {panicked}");
    }

    /// The scene's counterpart of the daily pass's gap: a body config without the panic level gives
    /// no floor, and says so.
    #[test]
    fn a_missing_panic_level_is_a_gap_in_the_scene() {
        let run = |or: &we_sim::WorldOracles| {
            let (mut st, mut link) = world_at_site(vec![]);
            let who = st.add_person(or, we_sim::PersonInit::new("panicked", SITE)).unwrap().0;
            let mut s = scene("no_panic_level");
            s.hazards.frights.push(HazardFright { person: who, minute: s.minute, fear: 10.0, panic: true });
            store_fear(&mut s, &mut LinkWorld::new(&mut st, &mut link).with_oracles(or), None);
            (raised(&s) == vec![(who, 90.0)], raised(&s) == vec![(who, 10.0)], s.has_gap_for("hazards.fear_level", "panic"))
        };
        let mut or = we_sim::WorldOracles::bare();
        assert_eq!(run(&or), (true, false, false));
        or.body.cfg.arousal_fear_level.remove(&FearState::Panic);
        assert_eq!(run(&or), (false, true, true));
    }

    /// A slide takes the same home in the scene as in the daily pass: the people of a scene in
    /// another home are not hurt, threatened or frightened by it.
    #[test]
    fn a_slide_on_another_home_spares_the_scene() {
        let or = we_sim::WorldOracles::bare();
        let (mut hit, mut spared) = (0, 0);
        for k in 0..80 {
            let id = format!("landslide.d0.{k}");
            let (mut st, mut link) = world_at_site(vec![now_event(&id, HazardKind::Landslide { n: 1, roll: 0.0 })]);
            let folk: Vec<PersonId> = (1..=6)
                .map(|n| {
                    let who = st.add_person(&or, we_sim::PersonInit::new(format!("neighbour.{n}"), SITE)).unwrap().0;
                    st.people.get_mut(who).unwrap().ext.home = Some(PlaceId(n));
                    who
                })
                .collect();
            let mut s = room(&format!("slide_{k}"));
            assert_eq!(s.place, PlaceId(1), "the scene is in the first home");
            s.site = Some(SITE);
            let a = add(&mut s, folk[0].0, 3.0, 3.0);
            begin(&mut s, &mut st, &mut link);
            // the homes the daily pass brings down for the same event
            let ss = st.sites.get(SITE).unwrap();
            let site = ss.hazard_site.clone().unwrap();
            let homes = we_sim::hazards::home_places(&st, None, SITE, ss.tech, &site);
            assert_eq!(homes.len(), 6);
            let calm = SceneWeather { day: 0, hours: vec![], month: MonthClimate::default() };
            let (tables, dice, params) = (hz::tables_for(&site, 1440.0), we_sim::hazards::site_dice(SEED, SITE), hz::HazardParams::default());
            let ctx = SettlementCtx { site: &site, tables: &tables, weather: &calm, day_min: 1440, settle_km: we_sim::hazards::sim_footprint_km(folk.len()), tech: ss.tech, places: &homes, people: &[], hearths: &[], dice: &dice, params: &params };
            let mut day = ss.hazards.clone();
            hz::daily(&mut day, &ctx, 0);
            assert_eq!(day.damage.len(), 1, "one home is hit");

            let evs = harm_step(&mut s);
            assert!(evs.iter().any(|e| matches!(e.kind, SceneEventKind::Hazard { .. })), "announced either way");
            // settled for the person in either case: they were here, not wherever the slide went
            assert!(s.hazards.applied[&id].contains(&folk[0]));
            if day.damage.contains_key(&s.place) {
                hit += 1;
                assert!(!s.actors[&a].alive || s.hazards.frights.iter().any(|f| f.person == folk[0]), "{k}: in the path");
            } else {
                spared += 1;
                assert!(s.actors[&a].alive && s.actors[&a].fear == FearState::Steady, "{k}");
                assert!(s.hazards.frights.is_empty(), "{k}: {:?}", s.hazards.frights);
                assert!(!s.effects.iter().any(|e| matches!(e, Effect::Wound { .. })), "{k}: {:?}", s.effects);
            }
        }
        assert!(hit > 0 && spared > hit, "hit {hit}, spared {spared}");
    }

    /// Review pass 1 (spec-mind-perc:F4): in the open a quake is not expected to kill, but it knocks
    /// people down. Who is hurt by it and leaves the scene in panic has the fear of the panic; who
    /// stays steady has that of the wound: its threat level if it bleeds (a split scalp), none for a
    /// bruise.
    #[test]
    fn a_wound_without_expected_lethality_counts_for_a_panic() {
        let or = we_sim::WorldOracles::bare();
        let morale = &or.mind.morale;
        let (mut bruised, mut bleeding, mut panicked) = (0, 0, 0);
        for k in 0..200 {
            let quake = HazardKind::Quake { mw: 7.0, dist_km: 10.0, mmi: 9.0, collapse: 0.0, main: true, level: 2 };
            let (mut st, mut link) = world_at_site(vec![now_event(&format!("quake.d0.{k}"), quake)]);
            let who = st.add_person(&or, we_sim::PersonInit::new(format!("knocked.{k}"), SITE)).unwrap().0;
            let mut s = scene(&format!("knocked_{k}"));
            s.site = Some(SITE);
            let a = add(&mut s, who.0, 5.0, 5.0);
            begin(&mut s, &mut st, &mut link);
            harm_step(&mut s);
            if !s.effects.iter().any(|e| matches!(e, Effect::Wound { .. })) {
                assert!(s.hazards.frights.is_empty(), "{k}: neither threatened nor hurt");
                continue;
            }
            // the body gets the wound under the id it has on the scene's sheet
            let sent: Vec<_> = s.effects.iter().filter_map(|e| if let Effect::Wound { wound, .. } = e { Some(wound.id) } else { None }).collect();
            assert_eq!(sent, s.actors[&a].sheet.wounds.iter().map(|w| Some(w.id)).collect::<Vec<_>>(), "{k}");
            let level = wound_level(&s, a);
            assert_eq!(s.hazards.frights, vec![HazardFright { person: who, minute: s.minute, fear: level, panic: false }], "{k}");
            let panics = k % 2 == 0;
            if panics {
                s.actor_mut(a).unwrap().fear = FearState::Panic;
                panicked += 1;
            } else if level > 0.0 {
                bleeding += 1;
            } else {
                bruised += 1;
            }
            s.minute += 10;
            HazardsLink.scene_end(&mut s, &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or), None).unwrap();
            let want = we_mind::mind::morale::calm(if panics { 90.0 } else { level }, 10, morale);
            assert_eq!(st.people.get(who).unwrap().mind.fear.at(s.minute, morale), want, "{k}: panics {panics}");
        }
        assert!(bruised > 0 && bleeding > 0 && panicked > 0, "bruised {bruised}, bleeding {bleeding}, panicked {panicked}");
    }

    /// Review pass 1 (spec-mind-perc:F4): a fast flood 1 m deep hardly ever drowns (its expected
    /// lethality rounds to 0) but is a grave threat to who stands in it: a failed fear check is
    /// recorded, so a panic counts at the end.
    #[test]
    fn a_failed_fear_check_without_expected_lethality_is_recorded() {
        let mut scared = 0;
        for k in 0..40 {
            let flood = HazardKind::Flood { depth_m: 1.0, rise_m_h: 1.0, fast: true, onset: true, flow_ms: 2.0 };
            let (mut st, mut link) = world_at_site(vec![now_event(&format!("flood.d0.{k}"), flood)]);
            let mut s = scene(&format!("flood_{k}"));
            s.site = Some(SITE);
            add(&mut s, 1, 5.0, 5.0);
            begin(&mut s, &mut st, &mut link);
            let failed = harm_step(&mut s).iter().any(|e| matches!(e.kind, SceneEventKind::FearShaken | SceneEventKind::FearPanic));
            let rows: Vec<(PersonId, f64)> = s.hazards.frights.iter().map(|f| (f.person, f.fear)).collect();
            assert_eq!(rows, if failed { vec![(PersonId(1), 0.0)] } else { vec![] }, "{k}");
            scared += usize::from(failed);
        }
        assert!(scared > 0);
    }

    /// w2 3.6: the fear check of a flood is that of the water (depth against the chest, raised by the
    /// flow), not of its small share of drowned; what is stored of a kept head is that small share,
    /// as in the daily pass.
    #[test]
    fn a_flood_frightens_in_a_scene_as_water_not_by_its_drowned() {
        let flood = || HazardKind::Flood { depth_m: 1.5, rise_m_h: 0.1, fast: false, onset: true, flow_ms: 1.0 };
        let share = we_mind::mind::morale::round3(100.0 * we_hazards::physics::sky::drown_share(1.5, false));
        assert!(share > 0.0 && share < 1.0, "{share}: hardly anybody would fail a check against this");
        let (mut alive, mut failed) = (0, 0);
        for k in 0..40 {
            let (mut st, mut link) = world_at_site(vec![now_event(&format!("flood.d0.{k}"), flood())]);
            let mut s = scene(&format!("deep_{k}"));
            s.site = Some(SITE);
            let a = add(&mut s, 1, 5.0, 5.0);
            begin(&mut s, &mut st, &mut link);
            let evs = harm_step(&mut s);
            if !s.actors[&a].alive {
                continue;
            }
            alive += 1;
            let rows: Vec<(PersonId, f64)> = s.hazards.frights.iter().map(|f| (f.person, f.fear)).collect();
            assert_eq!(rows, vec![(PersonId(1), share)], "{k}");
            failed += usize::from(evs.iter().any(|e| matches!(e.kind, SceneEventKind::FearShaken | SceneEventKind::FearPanic)));
        }
        assert!(alive > 30 && failed * 2 > alive, "{failed} of {alive} lose their head in deep water");
    }

    /// Every hazard death has a scene cause that leads back to it; the other scene causes have no hazard.
    #[test]
    fn a_hazard_death_cause_leads_back_to_its_hazard() {
        use hz::DeathCause as Hazard;
        for c in [Hazard::CrushedInCollapse, Hazard::Drowned, Hazard::SweptByWave, Hazard::PyroclasticFlow, Hazard::Buried, Hazard::Lightning] {
            assert_eq!(hazard_cause(&death_cause(c)), Some(c));
        }
        for c in [DeathCause::Fire, DeathCause::Wounds, DeathCause::Other("x".into())] {
            assert_eq!(hazard_cause(&c), None, "{c:?}");
        }
    }

    /// What `harm_step` does to the head of one person in a scene these events strike: None if they
    /// die of it, else the state of the failed fear save it reports (Steady without one). The actor
    /// is left in that very state.
    fn head_after(key: &str, indoors: bool, events: Vec<HazardEvent>) -> Option<FearState> {
        let (mut st, mut link) = world_at_site(events);
        let mut s = if indoors { room(key) } else { scene(key) };
        s.site = Some(SITE);
        let a = add(&mut s, 1, 3.0, 3.0);
        begin(&mut s, &mut st, &mut link);
        let evs = harm_step(&mut s);
        let failed: Vec<FearState> = evs
            .iter()
            .filter_map(|e| match e.kind {
                SceneEventKind::FearShaken => Some(FearState::Shaken),
                SceneEventKind::FearPanic => Some(FearState::Panic),
                _ => None,
            })
            .collect();
        if !s.actors[&a].alive {
            return None;
        }
        assert!(failed.len() <= 1, "{key}: one threat, one save: {failed:?}");
        let state = failed.first().copied().unwrap_or(FearState::Steady);
        assert_eq!(s.actors[&a].fear, state, "{key}: the reported state is that of the actor");
        Some(state)
    }

    /// Review pass 4 (w2 3.6): a quake, a storm, a wave or a slide makes people lose their head by its
    /// expected lethality: many do in a deadly one, more of them panic the deadlier it is, and the
    /// same event without lethality calls for no save at all.
    #[test]
    fn a_strike_frightens_in_a_scene_by_its_expected_lethality() {
        let quake = |mmi: f64, collapse: f64| HazardKind::Quake { mw: 7.5, dist_km: 5.0, mmi, collapse, main: true, level: 2 };
        let storm = |trees: f64| HazardKind::Storm { gust_ms: 30.0, level: 2, trees, cover: 1.0 };
        let wave = |death: f64| HazardKind::Tsunami { wave_m: 0.1, death, mw: 7.0 };
        // (survivors, shaken or panicked, panicked) of 60 scenes
        let run = |name: &str, indoors: bool, data: HazardKind| {
            let heads: Vec<FearState> = (0..60).filter_map(|k| head_after(&format!("{name}_{k}"), indoors, vec![now_event(&format!("{name}.d0.{k}"), data.clone())])).collect();
            let count = |least: FearState| heads.iter().filter(|x| **x >= least).count();
            (heads.len(), count(FearState::Shaken), count(FearState::Panic))
        };
        // lethality 0.1 in a fallen house, 1 under the trees, 0.5 in the wave, burial_death in the slide
        let (mild, grave) = (run("quake", true, quake(10.0, 1.0)), run("storm", false, storm(1.0)));
        for (name, (alive, failed, _)) in [("quake", mild), ("storm", grave), ("tsunami", run("tsunami", false, wave(0.5))), ("landslide", run("landslide", false, HazardKind::Landslide { n: 1, roll: 0.0 }))] {
            assert!(alive > 0 && failed * 4 > alive, "{name}: {failed} of {alive} lose their head");
        }
        assert!(grave.2 > mild.2, "panicked: {} in the deadly storm, {} in the quake", grave.2, mild.2);
        for (name, indoors, data) in [("quake", true, quake(4.0, 0.0)), ("storm", false, storm(0.0)), ("tsunami", false, wave(0.0))] {
            assert_eq!(run(name, indoors, data), (60, 0, 0), "{name} without lethality");
        }
    }

    /// Review pass 4 (w2 3.6, DECISIONS 29): each event of a moment frightens by its own lethality. A
    /// harmless storm before or after a deadly one in the ledger changes nothing in its fear save.
    #[test]
    fn a_harmless_event_of_the_moment_does_not_change_the_fear_of_a_deadly_one() {
        let storm = |id: &str, trees: f64| now_event(id, HazardKind::Storm { gust_ms: 30.0, level: 2, trees, cover: 1.0 });
        let mut failed = 0;
        for k in 0..40 {
            let run = |events: Vec<HazardEvent>| head_after(&format!("two_storms_{k}"), false, events).expect("a storm kills nobody at once");
            // events of one minute stand in the order of their ids
            let deadly = storm("storm.d0.b", 1.0);
            let alone = run(vec![deadly.clone()]);
            assert_eq!(run(vec![deadly.clone(), storm("storm.d0.c", 0.0)]), alone, "{k}: the harmless one comes last");
            assert_eq!(run(vec![storm("storm.d0.a", 0.0), deadly]), alone, "{k}: the harmless one comes first");
            failed += usize::from(alone > FearState::Steady);
        }
        assert!(failed * 2 > 40, "{failed} of 40 lose their head");
    }

    /// Review pass 3 (w2 3.6): an event that was already going on frightens nobody again because
    /// another one starts; the same flood starting now does.
    #[test]
    fn a_running_event_does_not_frighten_again_when_another_starts() {
        let rows = |start: i64| {
            let flood = HazardKind::Flood { depth_m: 1.5, rise_m_h: 0.1, fast: false, onset: true, flow_ms: 1.0 };
            let flood = HazardEvent { start, minute: start.rem_euclid(1440), day: start.div_euclid(1440), dur_min: 1440, ..now_event("flood.old", flood) };
            let wave = now_event("tsunami.d0.0", HazardKind::Tsunami { wave_m: 0.1, death: 0.0, mw: 7.0 });
            let (mut st, mut link) = world_at_site(vec![flood, wave]);
            let mut s = scene("running_flood");
            s.site = Some(SITE);
            add(&mut s, 1, 5.0, 5.0);
            begin(&mut s, &mut st, &mut link);
            let w = window(&s);
            assert_eq!(events_between(&s, w.0, w.1).len(), 2, "both are in effect");
            harm_step(&mut s);
            assert!(s.hazards.applied.contains_key("tsunami.d0.0"), "the wave is settled");
            assert_eq!(s.hazards.applied.contains_key("flood.old"), start >= w.0, "the flood strikes only at its start");
            s.hazards.frights.iter().map(|f| (f.person, f.minute - s.minute, f.fear)).collect::<Vec<_>>()
        };
        let old = rows(-60);
        assert!(old.is_empty(), "{old:?}");
        let share = we_mind::mind::morale::round3(100.0 * we_hazards::physics::sky::drown_share(1.5, false));
        assert_eq!(rows(0), vec![(PersonId(1), 0, share)]);
    }

    /// Ten moments of 6 s share one ledger minute. Thunder is no announced event, so each of them
    /// resolves it again: the person it was settled for is frightened once.
    #[test]
    fn a_strike_frightens_once_in_the_moments_of_its_minute() {
        let (mut st, mut link) = world_at_site(vec![now_event("thunder.d0.all", HazardKind::Thunder { hours: 1, ng: 10.0 })]);
        let mut s = scene("one_minute");
        s.site = Some(SITE);
        add(&mut s, 1, 5.0, 5.0);
        begin(&mut s, &mut st, &mut link);
        let first = window(&s);
        harm_step(&mut s);
        assert_eq!(s.hazards.frights.len(), 1, "{:?}", s.hazards.frights);
        assert!(s.hazards.frights[0].fear > 0.0);
        s.advance_clock();
        assert_eq!(window(&s), first, "still the same minute");
        harm_step(&mut s);
        assert_eq!(s.hazards.frights.len(), 1, "{:?}", s.hazards.frights);
    }

    /// Review pass 3 (w2 3.6): thunder is heard in the hours whose weather row has it, and only then.
    #[test]
    fn thunder_is_heard_in_its_hour() {
        let thunder = HazardEvent { dur_min: 1440, ..now_event("thunder.d0.all", HazardKind::Thunder { hours: 1, ng: 0.054 }) };
        let (mut st, mut link) = world_at_site(vec![thunder]);
        let mut s = scene("thunder_hour");
        s.site = Some(SITE);
        let a = add(&mut s, 1, 5.0, 5.0);
        begin(&mut s, &mut st, &mut link);
        let opened = s.minute;
        let mut hours = vec![HazardHour::calm(20.0, 60.0); 24];
        hours[2].thunder = true;
        s.hazards.weather = Some(SceneWeather { day: 0, hours, month: MonthClimate::default() });
        let code = WhatKey::new("hazard_thunder").unwrap();
        // (minute of the day, length of a moment in s, heard)
        for (at, step_s, heard) in [(0, 6.0, false), (119, 6.0, false), (120, 6.0, true), (179, 6.0, true), (180, 6.0, false), (100, 1800.0, true)] {
            s.minute = opened + at;
            s.step_s = step_s;
            let mut p = Percepts::new();
            signs(&s, &mut p);
            let got = p.get(&a).is_some_and(|v| v.iter().any(|x| x.what.contains(&code)));
            assert_eq!(got, heard, "minute {at}, moments of {step_s} s");
        }
    }

    /// Review pass 1 (spec-mind-perc:F4): a scene that opens in a house a hazard set on fire: its
    /// burns are recorded, each degree once with its own minute, and end in the stored fear, that of
    /// the worst one. A burn in a place whose hazard fire is already out comes from another fire and
    /// is not a hazard's.
    #[test]
    fn a_burn_in_a_hazard_fire_leaves_stored_fear() {
        let or = we_sim::WorldOracles::bare();
        let morale = &or.mind.morale;
        let run = |until: i64, state: FearState| {
            let (mut st, mut link) = world_at_site(vec![]);
            let who = st.add_person(&or, we_sim::PersonInit::new("visitor", SITE)).unwrap().0;
            let mut s = room("house_on_fire");
            s.site = Some(SITE);
            let a = add(&mut s, who.0, 3.0, 3.0);
            let row = hz::BurningPlace { fuel: we_hazards::physics::sky::Fuel::Timber, area_m2: None, moisture_pct: 10.0, day: 0, until };
            st.sites.get_mut(SITE).unwrap().hazards.burning.insert(s.place, row);
            begin(&mut s, &mut st, &mut link);
            harm_step(&mut s);
            assert!(s.hazards.frights.is_empty(), "nobody is burnt yet");
            let opened = s.minute;
            for degree in [2, 3] {
                for _ in 0..1000 {
                    if s.fire.degree.get(&a).is_some_and(|d| *d >= degree) {
                        break;
                    }
                    crate::fire::burn_step(&mut s, a, 10.0);
                }
                assert_eq!(s.fire.degree.get(&a), Some(&degree));
                harm_step(&mut s);
                harm_step(&mut s);
                // the burn gets worse 5 min later
                if degree == 2 {
                    s.minute += 5;
                }
            }
            let rows: Vec<(i64, f64)> = s.hazards.frights.iter().map(|f| (f.minute - opened, f.fear)).collect();
            s.actor_mut(a).unwrap().fear = state;
            s.minute += 10;
            HazardsLink.scene_end(&mut s, &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or), None).unwrap();
            (rows, st.people.get(who).unwrap().mind.fear.at(s.minute, morale))
        };
        let burn = |degree: u8| fear::intensity(&Threat::Fire { degree }, 1.7);
        assert!(burn(3) > burn(2));
        let rows = vec![(0, burn(2)), (5, burn(3))];
        // the scene ends 10 min after the third degree
        let calm = |x: f64| we_mind::mind::morale::calm(x, 10, morale);
        assert_eq!(run(60, FearState::Steady), (rows.clone(), calm(burn(3))));
        assert_eq!(run(60, FearState::Panic), (rows, calm(90.0)));
        assert_eq!(run(-60, FearState::Panic), (vec![], 0.0));
    }

    /// One missing input is one gap, whether scene start or the strike notes it.
    #[test]
    fn a_missing_site_is_noted_once() {
        let quake = HazardKind::Quake { mw: 6.5, dist_km: 20.0, mmi: 8.0, collapse: 0.0, main: true, level: 2 };
        let (mut st, mut link) = world_at_site(vec![now_event("quake.d0.0", quake)]);
        st.sites.get_mut(SITE).unwrap().hazard_site = None;
        let mut s = scene("no_site_once");
        s.site = Some(SITE);
        add(&mut s, 1, 5.0, 5.0);
        begin(&mut s, &mut st, &mut link);
        let rows = |s: &Scene| s.diag.iter().filter(|d| d.code == "hazards.no_site").count();
        assert_eq!(rows(&s), 1, "noted at scene start");
        assert_eq!(harm_step(&mut s).len(), 1, "the quake strikes");
        assert_eq!(rows(&s), 1, "{:?}", s.diag);
    }

    /// Review pass 2 (w2 3.6): a planet model that cannot give the facts of the site is its own gap,
    /// with the error, not the gap of a world without a planet; the scene then opens without a site
    /// or a building instead of substituted ones.
    #[test]
    fn a_failed_site_lookup_is_a_gap_with_its_error() {
        use we_contracts::genesis::{GenesisSpec, PlanetPreset};
        use we_cosmos::{assemble, CosmosConfig, PlanetCosmosService};
        let cosmos = PlanetCosmosService::new(CosmosConfig { subdiv: 2, planet_cache: 1, card_cache: 256, ..CosmosConfig::default() }).unwrap();
        let earth = GenesisSpec { planet_preset: PlanetPreset::Earth, ..GenesisSpec::default() };
        let planet = cosmos.try_genesis_world(we_core::id::WorldSeed(1), &earth).unwrap();
        let mut or = we_sim::WorldOracles::bare();
        or.model = Some(std::sync::Arc::new(assemble(&cosmos, &planet).unwrap()));
        let open = |lat: f64| {
            let (mut st, mut link) = world_at_site(vec![]);
            let ss = st.sites.get_mut(SITE).unwrap();
            ss.hazard_site = None;
            ss.lat = lat;
            let mut s = scene("site_lookup");
            s.site = Some(SITE);
            HazardsLink.scene_start(&mut s, &mut LinkWorld::new(&mut st, &mut link).with_oracles(&or)).unwrap();
            s
        };
        let s = open(45.0);
        assert!(s.hazards.site.is_some() && s.hazards.building.is_some(), "the planet knows the site");
        assert!(!s.has_gap("hazards.site") && !s.has_gap("hazards.no_site"), "{:?}", s.diag);
        // the planet refuses a coordinate that is not a number
        let s = open(f64::NAN);
        let rows: Vec<&str> = s.diag.iter().filter(|d| d.code == "hazards.site").map(|d| d.subject.as_str()).collect();
        let e = we_planet::PlanetError::BadCoordinate("refine");
        assert_eq!(rows, vec![format!("{SITE:?}:{e}")]);
        assert!(!s.has_gap("hazards.no_site"), "{:?}", s.diag);
        assert_eq!((s.hazards.site, s.hazards.building), (None, None));
    }

    /// Without the world's mind configuration the fear cannot be stored: a gap, not a silent loss.
    #[test]
    fn fear_that_cannot_be_stored_is_a_gap() {
        let (mut st, mut link) = world_at_site(vec![]);
        let mut s = scene("no_mind_config");
        s.hazards.frights.push(HazardFright { person: PersonId(1), minute: s.minute, fear: 10.0, panic: false });
        store_fear(&mut s, &mut LinkWorld::new(&mut st, &mut link), None);
        assert!(s.has_gap("hazards.no_mind_config"));
    }

    /// A wildfire that sets the scene place burning is announced, harms nobody and stays open for
    /// the daily step, which settles whether the person loses a home to it.
    #[test]
    fn a_wildfire_at_the_scene_is_left_to_the_daily_step() {
        let fire = HazardKind::WildfireReach { fire: "f1".to_string(), fuel: we_hazards::physics::sky::Fuel::Grass, moisture: 5.0, ros: 0.5, bearing: 0.0, bldg_p: 1.0 };
        let (mut st, mut link) = world_at_site(vec![now_event("wildfire_reach.d0.f1", fire)]);
        let mut s = scene("wildfire");
        // an outdoor place burns only if its ground does
        s.place_kind = Some(we_contracts::scales::PlaceKind::Field);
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

    /// Whether a front burns an outdoor scene depends on the kind of its place: a missing one is a gap,
    /// not ground that quietly does not burn. Indoors the ground is not read.
    #[test]
    fn a_wildfire_at_an_outdoor_scene_without_a_place_kind_is_a_gap() {
        use we_contracts::scales::PlaceKind;
        let id = "wildfire_reach.d0.f1";
        // (the gap is noted, the person is driven out and so left to the daily step)
        let run = |mut s: Scene, kind: Option<PlaceKind>| {
            let fire = HazardKind::WildfireReach { fire: "f1".to_string(), fuel: we_hazards::physics::sky::Fuel::Grass, moisture: 5.0, ros: 0.5, bearing: 0.0, bldg_p: 0.0 };
            let (mut st, mut link) = world_at_site(vec![now_event(id, fire)]);
            s.place_kind = kind;
            s.site = Some(SITE);
            add(&mut s, 1, 5.0, 5.0);
            begin(&mut s, &mut st, &mut link);
            let evs = harm_step(&mut s);
            assert!(evs.iter().any(|e| matches!(e.kind, SceneEventKind::Hazard { .. })), "the front is announced");
            (s.has_gap("hazards.no_place_kind"), !s.hazards.applied.contains_key(id))
        };
        assert_eq!(run(scene("front_unknown"), None), (true, false));
        assert_eq!(run(scene("front_field"), Some(PlaceKind::Field)), (false, true));
        assert_eq!(run(scene("front_street"), Some(PlaceKind::Street)), (false, false));
        assert_eq!(run(room("front_room"), None), (false, false));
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
        let built = |urban: bool, flat: Option<u32>| {
            let (mut st, mut link) = world_at_site(vec![]);
            let ss = st.sites.get_mut(SITE).unwrap();
            ss.tech = we_contracts::genesis::TechTier::Modern;
            ss.urban = urban;
            let who = st.add_person(&or, we_sim::PersonInit::new("tenant", SITE)).unwrap().0;
            // the install gives everybody the address of the settlement's housing, so it runs before
            // the tenant moves to the other kind; `begin` does not repeat it
            crate::registry::standard().install(&mut LinkWorld::new(&mut st, &mut link)).unwrap();
            let mut s = room("address");
            s.site = Some(SITE);
            let p = st.people.get_mut(who).unwrap();
            assert_eq!(p.ext.address.as_ref().map(|a| a.flat.is_some()), Some(urban), "the housing of the settlement");
            p.ext.home = Some(s.place);
            p.ext.address = Some(we_contracts::space::Address { street: 1, house: 2, flat });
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
