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
use we_contracts::scales::{
    BearingKey, Channel, FearState, HearLevel, Light, PerceptFlag, PerceptLevel, SightLevel,
    SmellLevel, VibrationLevel,
};
use we_core::id::{ActorId, PersonId};
use we_core::time::{DayClock, Instant, LocalDay, Span};
use we_hazards::local::{
    self as hz, CueBearing, CueKind, DayHours, HarmOutcome, HazardCue, HazardEvent, HazardHour,
    HazardKind, HazardLedger, MonthClimate, OutsideWeather, PlaceInfo, PlaceView, SettlementCtx,
    WeatherSource, WorldDay,
};
use we_mind::events::MindEvent;
use we_sim::oracles::{hours_between, WeatherOracle};
use we_sim::{WorldOracles, WorldState};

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
    /// Clock of the scene's site, which turns its moments into ledger minutes. None = the scene has no site: its
    /// world minutes are the ledger's. Always written; an open scene saved without it is refused.
    #[serde(deserialize_with = "Option::deserialize")]
    pub clock: Option<DayClock>,
    /// \[NEW\] Ledger minute from which the scene answers for each person of it.
    pub since: BTreeMap<PersonId, i64>,
    /// \[NEW\] World minute at which the ledger was last taken over from the world.
    pub seen_min: i64,
    /// Events already announced by a public Hazard event.
    pub fired: BTreeSet<String>,
    /// People this scene settled each event for, hurt or not (the fold-back set): they were here when
    /// it struck, so the daily step does not strike them again at their home.
    pub applied: BTreeMap<String, BTreeSet<PersonId>>,
    /// \[NEW\] (spec-mind-perc:F4) People threatened or hurt in this scene, by a hazard, a wound, a weapon,
    /// water or a fight, folded into their stored fear (`mind.fear`) when they leave ([`leave`]) or at the end.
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
    /// The settlement context of the daily step (same disc), copied at scene start.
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

/// \[NEW\] The threat something in the scene was to one person (spec-mind-perc:F4): a hazard, a wound, a
/// weapon, water or a fight.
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
}

/// One local day of hourly hazard weather of the scene's settlement (weather oracle rows).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneWeather {
    pub day: WorldDay,
    /// The hour under way at midnight; it belongs to the day before. None = an hour begins at midnight.
    pub eve: Option<HazardHour>,
    pub hours: DayHours,
    pub month: MonthClimate,
}

impl WeatherSource for SceneWeather {
    /// The rows of the scene's day; another day has none here (the scene never steps days).
    fn hours(&self, day: WorldDay) -> DayHours {
        if day == self.day {
            self.hours.clone()
        } else {
            DayHours::default()
        }
    }
    fn month(&self, _day: WorldDay) -> MonthClimate {
        self.month
    }
}

/// The hours of the local day `day` for a scene, from the oracle. None = not known.
pub fn scene_weather(
    wx: &dyn WeatherOracle,
    lat: f64,
    lon: f64,
    clock: &DayClock,
    day: LocalDay,
) -> Option<SceneWeather> {
    let (start, end) = (clock.day_start(day), clock.day_start(LocalDay(day.0 + 1)));
    let hours = hours_between(wx, lat, lon, start, end).filter(|h| !h.is_empty())?;
    let eve = if hours.first_min > 0 {
        Some(wx.hazard_hours(lat, lon, start, 1)?.into_iter().next()?)
    } else {
        None
    };
    Some(SceneWeather {
        day: day.0,
        eve,
        hours,
        month: wx.month_climate(lat, lon, start)?,
    })
}

/// The instant the current moment begins.
fn moment_at(s: &Scene) -> Instant {
    s.start
        .saturating_add(Span::minutes(s.minute - s.start.minute().0))
}

/// Length of a moment in whole minutes, at least one.
fn moment_min(s: &Scene) -> i64 {
    ((s.step_s / 60.0).ceil() as i64).max(1)
}

/// The first minute of the scene at or after the ledger minute m.
fn scene_minute(s: &Scene, m: i64) -> i64 {
    let Some(c) = s.hazards.clock else { return m };
    let t = c
        .ledger_instant(m)
        .saturating_add(Span::ms(-i64::from(s.start.ms_in_minute())));
    t.minute().0 + i64::from(t.ms_in_minute() > 0)
}

/// The window of the current moment in ledger minutes, at least one. The windows of moments that follow each
/// other meet, so a nominal minute that is passed over at a midnight lies in the window before it.
pub fn window(s: &Scene) -> (i64, i64) {
    let (t, n) = (moment_at(s), moment_min(s));
    match s.hazards.clock {
        None => (s.minute, s.minute + n),
        Some(c) => {
            let m = c.ledger_minute(t);
            (
                m,
                c.ledger_minute(t.saturating_add(Span::minutes(n)))
                    .max(m + 1),
            )
        }
    }
}

/// Is the scene place outdoors (w2 3.6: place kind or outdoor light).
pub fn outdoor(s: &Scene) -> bool {
    !s.indoors || s.light == Light::Outdoor
}

fn place_view(s: &Scene) -> PlaceView {
    PlaceView {
        place: Some(s.place),
        indoor: !outdoor(s),
        window: s.light == Light::Window,
    }
}

/// Does it thunder in an hour the current moment touches (w2 3.6 "thunder this hour"): the hourly
/// rows of the scene's local day, on the clock of the site. A minute outside that day has no row.
fn thunder_now(s: &Scene) -> bool {
    let (Some(x), Some(c)) = (&s.hazards.weather, s.hazards.clock) else {
        return false;
    };
    let from = moment_at(s).since(c.day_start(LocalDay(x.day)));
    let (a, b) = (
        from.as_minutes_floor(),
        (from + Span::minutes(moment_min(s))).as_minutes_ceil(),
    );
    let hit = |h: i64| h < b && h + 60 > a;
    x.eve
        .as_ref()
        .is_some_and(|e| e.thunder && hit(x.hours.first_min - 60))
        || (0i64..)
            .zip(&x.hours.rows)
            .any(|(k, r)| r.thunder && hit(x.hours.first_min + 60 * k))
}

fn outside_weather(s: &Scene) -> OutsideWeather {
    let e = s.outside.as_ref().or(s.env.as_ref());
    OutsideWeather {
        thunder: thunder_now(s),
        wind_ms: e.map_or(0.0, |e| e.wind_ms),
        wind_from_deg: e.map_or(0.0, |e| e.wind_from.deg()),
        daylight: e.is_none_or(|e| e.is_day),
    }
}

/// Events of the scene's ledger overlapping the ledger minutes [m0, m1) (w2 4 hazards::events_between).
pub fn events_between(s: &Scene, m0: i64, m1: i64) -> Vec<HazardEvent> {
    s.hazards
        .ledger
        .as_ref()
        .map(|l| hz::events_between(l, m0, m1).into_iter().cloned().collect())
        .unwrap_or_default()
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
        CueKind::Blast => "hazard_blast",
    }
}

/// The cues of the current moment (w2 3.6 perceive) plus the \[NEW\] precursors of the lead window.
/// A quake vibration is a threat while it shakes; standing damage is shown at moment 0 only.
pub fn cues(s: &Scene) -> Vec<HazardCue> {
    let Some(l) = s.hazards.ledger.as_ref() else {
        return vec![];
    };
    let w = window(s);
    let mut out = hz::scene_cues(l, w, &place_view(s), &outside_weather(s));
    for c in out.iter_mut() {
        if matches!(
            c.cue,
            CueKind::Quake
                | CueKind::Landslide
                | CueKind::Avalanche
                | CueKind::Mudflow
                | CueKind::Eruption
        ) {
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
            let channel = if k == CueKind::SmokeSmell {
                Channel::Smell
            } else {
                Channel::Hearing
            };
            out.push(HazardCue {
                cue: k,
                channel,
                level: hz::CueLevel::Noise,
                bearing: CueBearing::Ahead,
                threat: false,
                event: Some(e.id.clone()),
                strength: None,
                damage: None,
            });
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
    for a in s
        .actors
        .values()
        .filter(|a| a.alive && !a.unconscious && a.pos.is_some())
    {
        for c in &list {
            if a.asleep && !(c.threat || c.channel == Channel::Vibration) {
                continue;
            }
            let Ok(w) = WhatKey::new(cue_code(c.cue)) else {
                continue;
            };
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
            p.entry(a.id).or_default().push(Percept {
                src: PerceptSource::Transient(CUE_SRC_BASE + c.cue as u32),
                level: level_of(c),
                bearing: bearing_of(c.bearing),
                what,
                traits: vec![],
                flags,
                strength: 1.0,
                dist_m: None,
                place: None,
            });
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
        hz::DeathCause::Fire => DeathCause::Fire,
        hz::DeathCause::Blast => DeathCause::Blast,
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
        DeathCause::Fire => hz::DeathCause::Fire,
        DeathCause::Blast => hz::DeathCause::Blast,
        DeathCause::Wounds | DeathCause::Other(_) => return None,
    })
}

/// Notes that something frightened `who` in this minute; the strongest fright of a minute stands.
pub(crate) fn note_fright(s: &mut Scene, who: ActorId, fear: f64, panic: bool) {
    let Some(person) = who.person() else { return };
    let minute = s.minute;
    match s
        .hazards
        .frights
        .iter_mut()
        .find(|f| f.person == person && f.minute == minute)
    {
        Some(f) => {
            f.fear = f.fear.max(fear);
            f.panic |= panic;
        }
        None => s.hazards.frights.push(HazardFright {
            person,
            minute,
            fear,
            panic,
        }),
    }
}

/// In panic by the morale of the fight, which the actor's own fear state does not show.
pub(crate) fn fight_panic(s: &Scene, who: ActorId) -> bool {
    s.fight
        .as_ref()
        .is_some_and(|f| f.has_status(who, we_contracts::scales::FightStatus::Panic))
}

/// \[NEW\] (spec-mind-perc:F4) Records the people burnt in a scene that opened in a hazard fire (the
/// ledger has the place burning at scene start, so `fire::acts::hazard_fires` lit it). The fire link
/// deals the burn and rolls its fear check from the second degree on; the same burns count here,
/// each degree once.
fn fire_frights(s: &mut Scene) {
    let start = s
        .hazards
        .clock
        .map_or(s.start.minute().0, |c| c.ledger_minute(s.start));
    let lit = s.fire.fire_ok
        && s.hazards
            .ledger
            .as_ref()
            .is_some_and(|l| hz::burning_at(l, s.place, start));
    if !lit {
        return;
    }
    let minute = s.minute;
    let mut worse: Vec<(u8, HazardFright)> = Vec::new();
    for (a, degree) in s.fire.degree.iter().filter(|(_, d)| **d >= 2) {
        let (Some(person), Some(x)) = (a.person(), s.actor(*a)) else {
            continue;
        };
        if s.hazards.burnt.get(&person).is_none_or(|d| d < degree) {
            let fear = fear::intensity(&Threat::Fire { degree: *degree }, x.height_m());
            worse.push((
                *degree,
                HazardFright {
                    person,
                    minute,
                    fear,
                    panic: x.fear == FearState::Panic,
                },
            ));
        }
    }
    for (degree, f) in worse {
        s.hazards.burnt.insert(f.person, degree);
        s.hazards.frights.push(f);
    }
}

/// Resolve (w2 3.6): every near event since the scene has the person that is not settled for him strikes him:
/// those starting in the window, and those the world drew after their moment was played. One not yet fired is
/// announced once (a fire in a house across the town is no public line of this scene);
/// then every living person on the arena gets fear (flood: water threat; else the expected
/// lethality as a strike threat, key "fear:{actor}:hazard:{eid}:{moment}") and harm (the daily
/// rules with the scene place); deaths become Death events; everybody the event was settled for is
/// recorded in 'applied', the threatened in 'frights', once per person and event: an event that was
/// already going on when he came frightens nobody anew. \[NEW\] A person a wildfire drives
/// out (`Fled`) is not recorded in 'applied': the scene plays the threat and the running, while
/// losing a home to the fire is settled by the daily step, at the person's home.
pub fn harm_step(s: &mut Scene) -> Vec<SceneEvent> {
    fire_frights(s);
    let mut out = Vec::new();
    let Some(mut ledger) = s.hazards.ledger.take() else {
        return out;
    };
    let w = window(s);
    let from = s
        .hazards
        .since
        .values()
        .copied()
        .min()
        .map_or(w.0, |m| m.min(w.0));
    let own_home = s
        .hazards
        .homes
        .iter()
        .find(|p| p.id == s.place)
        .and_then(|p| p.home);
    let drawn: Vec<HazardEvent> = hz::events_between(&ledger, from, w.1)
        .into_iter()
        .filter(|e| e.start >= from && e.start < w.1)
        .cloned()
        .collect();
    let starting: Vec<HazardEvent> = drawn
        .iter()
        .filter(|e| {
            hz::meets_people(e)
                && !matches!(e.data, HazardKind::Thunder { .. })
                && !s.hazards.fired.contains(&e.id)
        })
        .filter(|e| match e.data {
            HazardKind::HouseFire { place } => place == s.place || Some(place) == own_home,
            _ => true,
        })
        .cloned()
        .collect();
    let mut actors: Vec<hz::SceneActor> = Vec::new();
    let mut no_person = 0usize;
    for a in s.actors.values().filter(|a| a.alive && a.pos.is_some()) {
        match a.id.person() {
            Some(p) => actors.push(hz::SceneActor {
                person: p,
                place: Some(s.place),
                height_m: a.height_m(),
                mass_kg: a.sheet.mass_kg,
                alive: true,
                // a person the host added without `join` counts from this moment
                since: s.hazards.since.get(&p).copied().unwrap_or(w.0),
                threat: 0.0,
            }),
            None => no_person += 1,
        }
    }
    // One event at a time, in the order of the ledger: `SceneActor.threat` is the highest threat of
    // the events it is resolved for, and each event frightens by its own (w2 3.6), from its own start.
    // Who was settled (`applied`) and who is dead carries over from one to the next. An event that
    // started before this moment strikes only whom it still has to be settled for.
    let events: Vec<HazardEvent> = drawn
        .into_iter()
        .filter(|e| {
            let open = |a: &hz::SceneActor| {
                a.since <= e.start
                    && !ledger
                        .applied
                        .get(&e.id)
                        .is_some_and(|x| x.contains(&a.person))
            };
            e.start >= w.0 || (hz::meets_people(e) && actors.iter().any(open))
        })
        .collect();
    // thunder harms without a public line; nothing else starts
    if starting.is_empty()
        && !events
            .iter()
            .any(|e| e.near && (e.start < w.0 || matches!(e.data, HazardKind::Thunder { .. })))
    {
        s.hazards.ledger = Some(ledger);
        return out;
    }
    for e in &starting {
        s.hazards.fired.insert(e.id.clone());
        out.push(SceneEvent::new(
            SceneEventKind::Hazard {
                kind: e.data.code().to_string(),
                event: e.id.clone(),
            },
            None,
            s.moment,
        ));
    }
    if no_person > 0 {
        s.gap(LinkId::Hazards, "hazards.creature_not_modelled", no_person);
    }
    // The settlement context of the daily step (we-sim hazards::local_day): the site's own facts,
    // the site-scoped hazard dice (so the scene draws what the day would have drawn for the same
    // event, place and person), the simulated settlement disc and the local day length.
    let (Some(site_id), Some(site)) = (s.site, s.hazards.site.clone()) else {
        // the subject of the gap of scene start, so one missing input is one row
        let about = s
            .site
            .map_or_else(|| "None".to_string(), |x| format!("{x:?}"));
        s.gap(LinkId::Hazards, "hazards.no_site", about);
        s.hazards.ledger = Some(ledger);
        return out;
    };
    if s.hazards.settle.is_none() || s.hazards.clock.is_none() {
        // a site set by the host without the settlement figures: neither its disc nor its day is known
        s.gap(LinkId::Hazards, "hazards.no_settle", format!("{site_id:?}"));
    }
    if s.hazards.building.is_none() {
        // the site's facts were set by the host without the building: no class to resolve with
        s.gap(
            LinkId::Hazards,
            "hazards.no_building",
            format!("{:?}", s.place),
        );
    }
    let (Some(settle), Some(clock), Some((class, roof))) =
        (s.hazards.settle, s.hazards.clock, s.hazards.building)
    else {
        s.hazards.ledger = Some(ledger);
        return out;
    };
    let day_min = i64::from(clock.day_minutes());
    let tables = hz::tables_for(&site, day_min as f64);
    let dice = we_sim::hazards::site_dice(s.seed, site_id);
    let params = hz::HazardParams::default();
    // The settlement graph of the daily step with the scene place as it is now: a slide or a strike
    // that lands on another place does nothing here. The scene place stays in the building the graph has
    // it in, since a roof strike picks buildings. A place the graph does not know is one more place.
    let home = s
        .hazards
        .homes
        .iter()
        .find(|p| p.id == s.place)
        .and_then(|p| p.home);
    let ground_burns = match s.place_kind {
        Some(kind) => hz::ground_burns(kind),
        None => {
            // a scene set by the host without its place kind; only a wildfire front outdoors reads the ground
            if outdoor(s)
                && starting
                    .iter()
                    .any(|e| matches!(e.data, HazardKind::WildfireReach { .. }))
            {
                s.gap(
                    LinkId::Hazards,
                    "hazards.no_place_kind",
                    format!("{:?}", s.place),
                );
            }
            false
        }
    };
    let here = PlaceInfo {
        id: s.place,
        indoor: !outdoor(s),
        home,
        ground_burns,
        class,
        roof,
    };
    let places: Vec<PlaceInfo> = s
        .hazards
        .homes
        .iter()
        .copied()
        .filter(|p| p.id != s.place)
        .chain([here])
        .collect();
    let none = SceneWeather {
        day: 0,
        eve: None,
        hours: DayHours::default(),
        month: MonthClimate::default(),
    };
    let weather = s.hazards.weather.clone().unwrap_or(none);
    let ctx = SettlementCtx {
        site: &site,
        tables: &tables,
        weather: &weather,
        day_min,
        settle_km: settle.settle_km,
        tech: s.tech,
        places: &places,
        people: &[],
        hearths: &[],
        dice: &dice,
        params: &params,
    };
    let kept = std::mem::take(&mut ledger.events);
    let mut fx = Vec::new();
    let mut threats: BTreeMap<(&str, PersonId), f64> = BTreeMap::new();
    // everybody threatened or hurt and the world minute it struck, with the daily pass's intensity
    // (100 x expected lethality, or the threat level of the wound received, whichever is higher)
    let mut caught: BTreeMap<(PersonId, i64), f64> = BTreeMap::new();
    for e in &events {
        ledger.events = vec![e.clone()];
        for a in actors.iter_mut() {
            a.threat = 0.0;
        }
        let struck = scene_minute(s, e.start);
        let settled = hz::scene_resolve(&mut ledger, &ctx, (e.start.min(w.0), w.1), &mut actors);
        for a in &actors {
            threats.insert((e.id.as_str(), a.person), a.threat);
        }
        // only who the event is settled for now: a later moment of the same minute, or a person the
        // event was settled for before, has the threat again but not a second fright
        for f in &settled {
            let x = we_mind::mind::morale::round3(100.0 * threats[&(e.id.as_str(), f.person)]);
            if x > 0.0 {
                let felt = caught.entry((f.person, struck)).or_insert(0.0);
                *felt = felt.max(x);
            }
        }
        fx.extend(settled);
    }
    ledger.events = kept;
    // fear first (w2 3.6: fear, then harm), for each newly started event
    for a in &actors {
        let who = ActorId::from(a.person);
        for e in starting.iter().filter(|e| a.since <= e.start) {
            // nobody was left to settle an event the world drew late: it frightens nobody now
            let Some(&lethality) = threats.get(&(e.id.as_str(), a.person)) else {
                continue;
            };
            let threat = match e.data {
                HazardKind::Flood { flow_ms, .. } => {
                    let depth_m = hz::flood_depth_at(
                        e,
                        hz::WaterSpot::of(Some(&here), a.person),
                        &site,
                        settle.settle_km,
                        &dice,
                    );
                    // the water does not come here
                    if depth_m <= 0.0 {
                        continue;
                    }
                    Threat::Water { depth_m, flow_ms }
                }
                _ => Threat::Strike { lethality },
            };
            if let Some(ev) = fear::check(
                s,
                who,
                &threat,
                0.0,
                ("fear", who, "hazard", e.id.as_str(), u64::from(s.moment)),
            ) {
                out.push(ev);
                caught
                    .entry((a.person, scene_minute(s, e.start)))
                    .or_insert(0.0);
            }
        }
    }
    for f in fx {
        let who = ActorId::from(f.person);
        if f.outcome != HarmOutcome::Fled {
            s.hazards
                .applied
                .entry(f.event.clone())
                .or_default()
                .insert(f.person);
        }
        match f.outcome {
            HarmOutcome::Death(c) => {
                if let Some(x) = s.actor_mut(who) {
                    x.alive = false;
                }
                out.push(SceneEvent::new(
                    SceneEventKind::Death {
                        cause: death_cause(c),
                    },
                    Some(who),
                    s.moment,
                ));
            }
            HarmOutcome::Wounds(ws) => {
                let felt = caught
                    .entry((f.person, scene_minute(s, f.minute)))
                    .or_insert(0.0);
                for (k, wound) in ws.into_iter().enumerate() {
                    if put_wound(s, who, f.event.as_str(), k as u64, &wound) {
                        *felt = felt.max(wound_fear(s, who, &wound));
                    }
                    // the body takes the id of the sheet's row, so an aid of the wound reaches it there
                    let id = Some(hazard_wound_id(who, f.event.as_str(), k as u64));
                    s.effects.push(Effect::Wound {
                        who,
                        wound: WoundSpec { id, ..wound },
                    });
                }
            }
            // A flight costs nothing here and is left to the daily step (see above), which decides from the
            // damage of the home itself whether it is lost: running from a burning field never costs it.
            HarmOutcome::Fled | HarmOutcome::None => {}
        }
    }
    for ((person, minute), fear) in caught {
        let panic = s
            .actor(ActorId::from(person))
            .is_some_and(|a| a.fear == FearState::Panic);
        s.hazards.frights.push(HazardFright {
            person,
            minute,
            fear,
            panic,
        });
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
        s.hazards.since.remove(&p);
    }
}

/// \[NEW\] `who` came into a scene that goes on: from `now` on the scene answers for what strikes him; what
/// struck before met him in the world. Without a site there is nothing to answer for.
pub fn join(s: &mut Scene, who: ActorId, now: Instant) {
    if let (Some(p), Some(c)) = (who.person(), s.hazards.clock) {
        s.hazards.since.insert(p, c.ledger_minute(now));
    }
}

/// \[NEW\] Takes the hazards of the site over from the world, once the clock has moved on: the events drawn and the
/// damage done since, with a new day its weather, and the buildings as they stand now. What the scene settled
/// for its people stays settled. The host calls it before a moment that is due.
pub fn refresh(s: &mut Scene, st: &WorldState, or: &WorldOracles, at: Instant) {
    let m = at.minute().0;
    let (Some(site), Some(clock)) = (s.site, s.hazards.clock) else {
        return;
    };
    let Some(x) = st.sites.get(site) else { return };
    // The world's ledger changes only when the clock moves on.
    if m <= s.hazards.seen_min {
        return;
    }
    let before = clock.local(Instant::at_minute(s.hazards.seen_min)).day;
    s.hazards.seen_min = m;
    let Some(l) = s.hazards.ledger.as_mut() else {
        return;
    };
    let moved = l.events.last().map(|e| &e.id) != x.hazards.events.last().map(|e| &e.id)
        || l.damage != x.hazards.damage;
    let mine = std::mem::replace(l, x.hazards.clone()).applied;
    for (id, who) in mine {
        l.applied.entry(id).or_default().extend(who);
    }
    let day = clock.local(at).day;
    if day != before {
        load_weather(s, x, Some(or), &clock, day);
    }
    if moved || day != before {
        load_settlement(s, st, Some(or), x);
    }
}

/// The hours of the local day `day` of the scene's site. None = the gap 'hazards.no_weather'.
fn load_weather(
    s: &mut Scene,
    x: &we_sim::SiteState,
    or: Option<&WorldOracles>,
    clock: &DayClock,
    day: LocalDay,
) {
    s.hazards.weather = or
        .and_then(|o| o.weather.as_deref())
        .and_then(|wx| scene_weather(wx, x.lat, x.lon, clock, day));
    if s.hazards.weather.is_none() {
        s.gap(LinkId::Hazards, "hazards.no_weather", format!("{:?}", x.id));
    }
}

/// The settlement as the daily step sees it now: its disc, its places with their buildings, and the building
/// of the scene place (its row of the graph; a place that is nobody's home has the housing of the site).
fn load_settlement(
    s: &mut Scene,
    st: &WorldState,
    or: Option<&WorldOracles>,
    x: &we_sim::SiteState,
) {
    s.hazards.settle = Some(SceneSettle {
        settle_km: we_sim::hazards::sim_footprint_km(st.residents(x.id).len()),
    });
    let Some(f) = s.hazards.site.clone() else {
        return;
    };
    let homes =
        we_sim::hazards::home_places(st, or.and_then(|o| o.place_graph(x.id)), x.id, x.tech, &f);
    let own = homes
        .iter()
        .find(|p| p.id == s.place)
        .map(|p| (p.class, p.roof));
    s.hazards.building =
        Some(own.unwrap_or_else(|| we_sim::hazards::building_class(x.tech, &f, x.town())));
    s.hazards.homes = homes;
}

/// Moves the record of the events this scene settled for `who` (None = for everybody) into the ledger
/// of the site, where the daily step skips them. The scene's own ledger keeps it, so who comes back
/// into the scene is not struck again either.
fn fold_applied(s: &mut Scene, w: &mut LinkWorld<'_>, who: Option<PersonId>) {
    let Some(st) = s.site.and_then(|site| w.state.sites.get_mut(site)) else {
        return;
    };
    for (id, people) in s.hazards.applied.iter_mut() {
        let settled: BTreeSet<PersonId> = match who {
            Some(p) => people.take(&p).into_iter().collect(),
            None => std::mem::take(people),
        };
        if !settled.is_empty() {
            st.hazards
                .applied
                .entry(id.clone())
                .or_default()
                .extend(settled);
        }
    }
    s.hazards.applied.retain(|_, people| !people.is_empty());
}

/// \[NEW\] (spec-mind-perc:F4, s07 8.5) Folds the scene's threats to `who` (None = to everybody)
/// into the stored fear of the living, as the daily pass does for people outside scenes
/// (`we_sim::hazards::frighten`): the intensity of the threat, or the panic arousal floor
/// (`arousal_fear_level`, 0.9 = 90) for a person the scene leaves in panic, calmed for the minutes
/// since the threat. Someone who is no longer in the scene keeps the state the threat put them in.
/// The scene has already rolled the fear save and logged it (FearShaken, FearPanic), so nothing is
/// rolled here. Fear no stronger than what the person still has changes nothing; a raise is
/// reported in `HazardScene.raised`.
fn store_fear(s: &mut Scene, w: &mut LinkWorld<'_>, who: Option<PersonId>) {
    let (frights, stay): (Vec<HazardFright>, Vec<HazardFright>) =
        std::mem::take(&mut s.hazards.frights)
            .into_iter()
            .partition(|f| who.is_none_or(|p| p == f.person));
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
        let id = ActorId::from(f.person);
        let in_fight = fight_panic(s, id);
        let (alive, panicked) = s.actor(id).map_or((true, f.panic), |a| {
            (a.alive, a.fear == FearState::Panic || in_fight)
        });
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
        let Some(p) = w.state.people.get_mut(pid).filter(|p| p.core.alive) else {
            continue;
        };
        if x > p.mind.fear.at(now, morale) {
            s.hazards.raised.push(we_mind::effects::raise_fear(
                &mut p.mind,
                pid,
                now,
                x,
                &or.mind,
            ));
        }
    }
}

/// Deterministic id of the k-th hazard wound of an actor from one event (the same harm gives the
/// same id, so a repeated resolve never doubles it). The scene's sheet and the wound effect for the
/// world's body both use it.
pub fn hazard_wound_id(a: ActorId, event: &str, k: u64) -> we_contracts::keys::WoundId {
    we_contracts::keys::WoundId(
        we_core::rng::Stream::root(we_core::id::WorldSeed(0))
            .sub(("hazard_wound", a, event, k))
            .u64("id")
            >> 1,
    )
}

/// \[NEW\] A hazard wound also lands on the scene's sheet at once (w2 3.6 says only "harm with the
/// daily rules"; the effect still goes to the host for the world body): so touch (press), fear of
/// new wounds and the fight see it within the same scene. A wound with an invalid severity
/// (above SEVERITY_MAX) or a non-finite / negative bleeding is skipped with the gap
/// 'hazards.wound_invalid' (w2 6: "schema-invalid wound skipped").
pub fn put_wound(
    s: &mut Scene,
    who: ActorId,
    event: &str,
    k: u64,
    w: &we_contracts::effect::WoundSpec,
) -> bool {
    if w.severity > we_contracts::body::SEVERITY_MAX
        || !w.bleed_ml_min.is_finite()
        || w.bleed_ml_min < 0.0
    {
        s.gap(LinkId::Hazards, "hazards.wound_invalid", event);
        return false;
    }
    let id = hazard_wound_id(who, event, k);
    let minute = s.minute;
    let Some(x) = s.actor_mut(who) else {
        return false;
    };
    if x.sheet.wounds.iter().any(|o| o.id == id) {
        return false;
    }
    let mut wound = we_contracts::body::Wound::new(
        id,
        w.part,
        w.kind,
        w.severity,
        we_core::time::Instant::at_minute(minute),
    );
    wound.bleed_ml_min = w.bleed_ml_min;
    wound.dirty_water = w.dirty_water;
    wound.extra.insert(
        "hazard".to_string(),
        we_contracts::simple::SimpleValue::text(event),
    );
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
    let row = we_body::types::Wound::new(
        we_contracts::keys::WoundId(0),
        part,
        w.kind,
        w.severity,
        w.bleed_ml_min,
        we_core::time::Instant::at_minute(s.minute),
    );
    let lethality =
        we_body::bleeding::wound_lethality(&row, we_checks::body_ref::blood_volume_l(&body));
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
        r = r.with(
            "burning",
            if hz::burning_at(l, s.place, w.0) {
                1.0
            } else {
                0.0
            },
        );
        r = r.with(
            "damage",
            hz::damage_of(l, s.place).map_or(0.0, |d| f64::from(d.level)),
        );
    }
    r.with("active", n)
}

/// World queries of w2 4 over the world state.
pub fn damage_of(
    w: &LinkWorld<'_>,
    site: we_core::id::SiteId,
    place: we_core::id::PlaceId,
) -> Option<hz::PlaceDamage> {
    hz::damage_of(&w.state.sites.get(site)?.hazards, place)
}
/// Places of a settlement on fire at ledger minute `at` (`SiteState::ledger_minute` of the instant
/// asked about; a burnt-out row is not listed).
pub fn place_fires(
    w: &LinkWorld<'_>,
    site: we_core::id::SiteId,
    at: i64,
) -> BTreeMap<we_core::id::PlaceId, hz::BurningPlace> {
    w.state
        .sites
        .get(site)
        .map(|s| hz::place_fires(&s.hazards, at))
        .unwrap_or_default()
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
        let (lat, lon) = (st.lat, st.lon);
        let clock = st.clock(w.state.epoch);
        s.hazards.clock = Some(clock);
        s.hazards.seen_min = s.start.minute().0;
        let opened = clock.ledger_minute(s.start);
        s.hazards.since = s
            .actors
            .keys()
            .filter_map(|a| a.person())
            .map(|p| (p, opened))
            .collect();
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
        s.hazards.site = site_facts;
        load_settlement(s, w.state, w.oracles, st);
        load_weather(s, st, w.oracles, &clock, clock.local(s.start).day);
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
    fn scene_end(
        &self,
        s: &mut Scene,
        w: &mut LinkWorld<'_>,
        _l: Option<&we_contracts::scene::SceneLog>,
    ) -> LinkResult<()> {
        store_fear(s, w, None);
        fold_applied(s, w, None);
        Ok(())
    }
    fn ports(&self) -> Vec<(PortId, PortFn)> {
        vec![(PortId::HazardAt, port_at as PortFn)]
    }
}

#[cfg(test)]
mod tests;
