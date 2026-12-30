//! Hazard cues for scene perception (s10 3.10a). Cues carry channel, level, bearing and typed data,
//! never words.

use super::consequence::{
    damage_of, events_between, strength_of, HazardLedger, PlaceDamage, Strength,
};
use super::types::*;
use crate::physics::sky::fire_burn_kg_s;
use serde::{Deserialize, Serialize};
use we_contracts::scales::Channel;
use we_core::id::PlaceId;
use we_core::math::{cos, sin, to_rad};
use we_environ::fire::smoke::{plume_g_m3, SMELL_G_M3, SMOKE_YIELD};

/// Ash thick enough to see, m.
pub const ASH_SEEN_M: f64 = 0.001;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CueKind {
    Quake,
    QuakeSound,
    Tsunami,
    Eruption,
    Ash,
    VolcanoSigns,
    Landslide,
    Avalanche,
    Mudflow,
    StormWind,
    StormTrees,
    Thunder,
    Flood,
    FloodSee,
    SmokeSmell,
    FireNear,
    SmokeFar,
    GlowFar,
    Damage,
    Blast,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CueLevel {
    Felt,
    Noise,
    Figure,
    Clear,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CueBearing {
    Below,
    Above,
    Ahead,
    Near,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DamageCue {
    pub level: u8,
    pub cause: HazardCause,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HazardCue {
    pub cue: CueKind,
    pub channel: Channel,
    pub level: CueLevel,
    pub bearing: CueBearing,
    pub threat: bool,
    /// Source event id (None for distant tracked fires and standing damage).
    pub event: Option<String>,
    pub strength: Option<Strength>,
    pub damage: Option<DamageCue>,
}

/// The scene's place.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaceView {
    pub place: Option<PlaceId>,
    pub indoor: bool,
    /// Indoors with a window to the outside.
    pub window: bool,
}

/// Current outside weather of the scene.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutsideWeather {
    pub thunder: bool,
    pub wind_ms: f64,
    pub wind_from_deg: f64,
    pub daylight: bool,
}

fn cue(
    cue: CueKind,
    channel: Channel,
    level: CueLevel,
    bearing: CueBearing,
    event: Option<&str>,
) -> HazardCue {
    HazardCue {
        cue,
        channel,
        level,
        bearing,
        threat: false,
        event: event.map(str::to_string),
        strength: None,
        damage: None,
    }
}

/// Cues of hazards overlapping the window [m0, m1).
pub fn scene_cues(
    ledger: &HazardLedger,
    window: (AbsMinute, AbsMinute),
    place: &PlaceView,
    outside: &OutsideWeather,
) -> Vec<HazardCue> {
    use CueBearing::*;
    use CueLevel::*;
    let sees_out = !place.indoor || place.window;
    // A row whose fire ended before the window is not a fire here (BurningPlace::burning_at).
    let burning_here = place
        .place
        .is_some_and(|p| super::consequence::burning_at(ledger, p, window.0));
    let mut out = Vec::new();
    for ev in events_between(ledger, window.0, window.1) {
        let id = Some(ev.id.as_str());
        let starting = ev.start >= window.0 && ev.start < window.1;
        let st = strength_of(&ev.data);
        match &ev.data {
            HazardKind::Quake { .. } => {
                out.push(HazardCue {
                    strength: st,
                    ..cue(CueKind::Quake, Channel::Vibration, Felt, Below, id)
                });
                out.push(cue(CueKind::QuakeSound, Channel::Hearing, Noise, Below, id));
            }
            HazardKind::Tsunami { .. } => out.push(HazardCue {
                threat: true,
                ..cue(CueKind::Tsunami, Channel::Hearing, Noise, Ahead, id)
            }),
            HazardKind::Eruption { ash_m, .. } => {
                out.push(cue(CueKind::Eruption, Channel::Hearing, Noise, Above, id));
                if sees_out && *ash_m >= ASH_SEEN_M {
                    out.push(cue(CueKind::Ash, Channel::Sight, Figure, Above, id));
                }
            }
            HazardKind::VolcanoSigns { .. } if ev.start >= window.0 || window.0 == ev.start => out
                .push(cue(
                    CueKind::VolcanoSigns,
                    Channel::Vibration,
                    Felt,
                    Below,
                    id,
                )),
            HazardKind::Landslide { .. } => {
                out.push(cue(CueKind::Landslide, Channel::Hearing, Noise, Above, id))
            }
            HazardKind::Avalanche { .. } => {
                out.push(cue(CueKind::Avalanche, Channel::Hearing, Noise, Above, id))
            }
            HazardKind::Mudflow { .. } => {
                out.push(cue(CueKind::Mudflow, Channel::Hearing, Noise, Ahead, id))
            }
            HazardKind::Storm { trees, cover, .. } => {
                out.push(HazardCue {
                    threat: starting,
                    strength: st,
                    ..cue(CueKind::StormWind, Channel::Hearing, Noise, Above, id)
                });
                if trees * cover > 0.0 {
                    out.push(cue(CueKind::StormTrees, Channel::Hearing, Noise, Ahead, id));
                }
            }
            HazardKind::Thunder { .. } if outside.thunder => {
                out.push(cue(CueKind::Thunder, Channel::Hearing, Noise, Above, id))
            }
            HazardKind::Flood { .. } => {
                out.push(HazardCue {
                    strength: st,
                    ..cue(CueKind::Flood, Channel::Hearing, Noise, Near, id)
                });
                if !place.indoor {
                    out.push(HazardCue {
                        threat: true,
                        strength: st,
                        ..cue(CueKind::FloodSee, Channel::Sight, Figure, Near, id)
                    });
                }
            }
            HazardKind::Blast { .. } => out.push(HazardCue {
                threat: true,
                strength: st,
                ..cue(CueKind::Blast, Channel::Hearing, Noise, Above, id)
            }),
            HazardKind::WildfireReach { .. } if !burning_here => {
                out.push(cue(CueKind::SmokeSmell, Channel::Smell, Clear, Near, id));
                out.push(cue(CueKind::FireNear, Channel::Hearing, Noise, Ahead, id));
            }
            HazardKind::HouseFire { .. } | HazardKind::LightningFire { .. } if burning_here => {
                out.push(HazardCue {
                    threat: starting,
                    ..cue(CueKind::SmokeSmell, Channel::Smell, Clear, Near, id)
                });
                out.push(HazardCue {
                    threat: starting,
                    ..cue(CueKind::FireNear, Channel::Hearing, Noise, Near, id)
                });
            }
            _ => {}
        }
    }
    for f in ledger.state.fires.iter().filter(|f| !f.at && !f.out) {
        if sees_out && f.seen {
            let k = if outside.daylight {
                CueKind::SmokeFar
            } else {
                CueKind::GlowFar
            };
            out.push(cue(
                k,
                Channel::Sight,
                CueLevel::Figure,
                CueBearing::Ahead,
                None,
            ));
        }
        let rel = to_rad(outside.wind_from_deg - f.bearing_deg);
        let down = f.dist_km * 1000.0 * cos(rel);
        if down > 0.0 {
            let cross = f.dist_km * 1000.0 * sin(rel);
            let q = fire_burn_kg_s(f.ros_m_s, f.front_m, ledger.state.load(f.fuel))
                * 1000.0
                * SMOKE_YIELD;
            if plume_g_m3(q, down, cross, outside.wind_ms) >= SMELL_G_M3 {
                out.push(cue(
                    CueKind::SmokeSmell,
                    Channel::Smell,
                    CueLevel::Clear,
                    CueBearing::Near,
                    None,
                ));
            }
        }
    }
    if let Some(p) = place.place {
        if let Some(PlaceDamage { level, cause, .. }) = damage_of(ledger, p) {
            out.push(HazardCue {
                damage: Some(DamageCue { level, cause }),
                ..cue(
                    CueKind::Damage,
                    Channel::Sight,
                    CueLevel::Figure,
                    CueBearing::Near,
                    None,
                )
            });
        }
    }
    out
}
