//! `NpcPolicy`: a utility chooser over the menu of an observation (w3 3.9, 8.3).
//!
//! It is a `Controller` like any other: it reads only what the body perceives and returns one
//! menu choice, so a person can be handed between an external controller and this policy without
//! any special path. It has no randomness: equal observations give equal decisions; ties go to the
//! better-ranked row.
use crate::config::UrgeWeights;
use crate::stage::{act_line, speech_urge, UrgeIn};
use serde::{Deserialize, Serialize};
use we_contracts::body::VisibleSign;
use we_contracts::control::{
    Controller, Decision, EntityRef, Intent, MenuItem, Observation, SeenEntity, Speech, TickMode,
};
use we_contracts::perception::SpeechText;
use we_contracts::scales::{
    Band4, Breath, CostClass, DistBand, EntityKind, FearState, MoveClass, NeedKey, PainBand,
    PlaceKind, SpeechAct, TargetKind, Volume, WarmthView,
};
use we_core::time::Span;

/// Weights of the utility terms (\[NEW\], owner-tunable; all dimensionless).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PolicyWeights {
    /// An urgent row (the body demands it).
    pub urgent: f64,
    /// A row that answers a need, times the need band (0, 0.2, 0.6, 1).
    pub need: f64,
    /// Getting away when hurt or panicking.
    pub flee: f64,
    /// Acting against an enemy when able.
    pub fight: f64,
    /// Going under a roof from rain, snow or frost.
    pub shelter: f64,
    /// Baseline of waiting.
    pub wait: f64,
    /// Penalty of an action that takes hours; days cost four times as much.
    pub long_cost: f64,
    /// Urge at which the person speaks.
    pub speak_at: f64,
    /// Default wait of the daily mode, minutes (s07 3.10: 30-minute slots).
    pub wait_min: i64,
}

impl Default for PolicyWeights {
    fn default() -> Self {
        PolicyWeights {
            urgent: 1.0,
            need: 0.8,
            flee: 0.9,
            fight: 0.5,
            shelter: 0.4,
            wait: 0.1,
            long_cost: 0.05,
            speak_at: 0.2,
            wait_min: 30,
        }
    }
}

/// The utility chooser.
#[derive(Clone, Debug, PartialEq)]
pub struct NpcPolicy {
    pub weights: PolicyWeights,
    pub urge: UrgeWeights,
    /// Talkativeness of the person 0..1 (a trait; 0.5 = average).
    pub talkative: f64,
    /// Own decisions in a row that spoke (ping-pong damping, w3 8.3). The policy names no
    /// addressee, so every run of lines goes to the same (unnamed) one.
    spoke_run: u32,
}

impl Default for NpcPolicy {
    fn default() -> Self {
        NpcPolicy {
            weights: PolicyWeights::default(),
            urge: UrgeWeights::default(),
            talkative: 0.5,
            spoke_run: 0,
        }
    }
}

fn band(b: Option<&Band4>) -> f64 {
    match b {
        Some(Band4::Mild) => 0.2,
        Some(Band4::Strong) => 0.6,
        Some(Band4::Severe) => 1.0,
        _ => 0.0,
    }
}

/// Who is not starving leaves food alone that rots before his eyes or smells strongly. // [unverified]
const FOUL_FROM: u8 = 2;

/// The need a verb answers.
fn need_of(verb: &str) -> Option<&'static [NeedKey]> {
    match verb {
        "eat" | "cook" | "food.eat" | "food.cook" => Some(&[NeedKey::Hunger]),
        "drink" => Some(&[NeedKey::Thirst]),
        "sleep" => Some(&[NeedKey::Sleep]),
        "rest" => Some(&[NeedKey::Fatigue, NeedKey::Sleep]),
        "wash" => Some(&[NeedKey::Hygiene]),
        "warm" | "warm_up" => Some(&[NeedKey::Warmth]),
        "talk" | "chat" => Some(&[NeedKey::Social]),
        _ => None,
    }
}

/// Whether a row names food that rots, by what he sees and smells of it.
fn foul(item: &MenuItem, obs: &Observation) -> bool {
    let Some(EntityRef::Thing(h)) = item.target else {
        return false;
    };
    let held = obs.me.held.iter().filter(|x| x.thing == h);
    let stored = obs.stores.iter().filter(|x| x.thing == h);
    held.map(|x| (&x.signs, x.smell))
        .chain(stored.map(|x| (&x.signs, x.smell)))
        .any(|(signs, smell)| crate::observe::foulness(signs, smell) >= FOUL_FROM)
}

/// Somebody one can talk to: not lying still, not asleep.
fn company(s: &SeenEntity) -> bool {
    s.kind == EntityKind::Person
        && !s
            .signs
            .iter()
            .any(|v| matches!(v, VisibleSign::Still | VisibleSign::Asleep))
}

impl NpcPolicy {
    pub fn new(talkative: f64) -> NpcPolicy {
        NpcPolicy {
            talkative: if talkative.is_finite() {
                talkative.clamp(0.0, 1.0)
            } else {
                0.5
            },
            ..NpcPolicy::default()
        }
    }

    /// Utility of one menu row for the observed situation.
    pub fn utility(&self, item: &MenuItem, obs: &Observation) -> f64 {
        let w = &self.weights;
        let mut u = 0.0;
        if item.urgent || item.class == MoveClass::Urgent {
            u += w.urgent;
        }
        if let Some(keys) = need_of(item.verb.as_str()) {
            let level = keys
                .iter()
                .map(|k| band(obs.me.needs.get(k)))
                .fold(0.0, f64::max);
            if level >= 1.0 || !foul(item, obs) {
                u += w.need * level;
            }
        }
        let hurt = obs.me.pain >= PainBand::Severe || obs.me.fear == FearState::Panic;
        let in_fight = obs.menu.iter().any(|m| m.target_kind == TargetKind::Enemy);
        if in_fight {
            match item.class {
                MoveClass::Retreat | MoveClass::Leave if hurt => u += w.flee,
                MoveClass::Action if item.target_kind == TargetKind::Enemy && !hurt => {
                    let pain = match obs.me.pain {
                        PainBand::None => 0.0,
                        PainBand::Mild => 0.2,
                        PainBand::Moderate => 0.5,
                        PainBand::Severe => 1.0,
                    };
                    u += w.fight * (1.0 - pain);
                }
                _ => {}
            }
        } else if item.class == MoveClass::Leave {
            // Shelter: out of rain, snow or frost into a room.
            let exposed = !obs.place.indoors
                && (obs.place.precip.is_some() || obs.place.warmth == Some(WarmthView::Freezing));
            let to_room = obs.place.exits.iter().any(|x| {
                Some(&x.exit) == item.target.as_ref()
                    && matches!(
                        x.to,
                        Some(PlaceKind::Room | PlaceKind::Hall | PlaceKind::Work)
                    )
            });
            if exposed && to_room {
                u += w.shelter;
            }
        }
        if item.verb.as_str() == "wait" {
            u += w.wait;
        }
        u -= match item.cost {
            CostClass::Hours => w.long_cost,
            CostClass::Days => 4.0 * w.long_cost,
            _ => 0.0,
        };
        u
    }

    /// The best row: highest utility, ties to the lower rank.
    pub fn choose<'a>(&self, obs: &'a Observation) -> Option<&'a MenuItem> {
        let mut best: Option<(&MenuItem, f64)> = None;
        for m in &obs.menu {
            let u = self.utility(m, obs);
            if best.is_none_or(|(_, bu)| u > bu) {
                best = Some((m, u));
            }
        }
        best.map(|b| b.0)
    }

    /// The speech urge of the observed situation (w3 8.3).
    pub fn urge(&self, obs: &Observation) -> f64 {
        let near_known = obs.seen.iter().any(|s| {
            matches!(s.who, EntityRef::Known(_))
                && company(s)
                && s.distance.is_none_or(|d| d <= DistBand::FewSteps)
        });
        let input = UrgeIn {
            threat: if obs.menu.iter().any(|m| m.target_kind == TargetKind::Enemy) {
                1.0
            } else {
                0.0
            },
            goal: if obs.pending.is_empty() { 0.0 } else { 1.0 },
            rank: 0.0,
            relation: if near_known { 1.0 } else { 0.0 },
            talkative: self.talkative,
            breath_pain: if matches!(
                obs.me.breath,
                Breath::Heavy | Breath::Gasping | Breath::None
            ) || obs.me.pain >= PainBand::Moderate
            {
                1.0
            } else {
                0.0
            },
            exposure: if obs.me.fear == FearState::Steady {
                0.0
            } else {
                1.0
            },
            ping_pong: self.spoke_run,
        };
        speech_urge(&input, &self.urge)
    }
}

impl Controller for NpcPolicy {
    fn decide(&mut self, obs: &Observation) -> Decision {
        let pick = self.choose(obs);
        let speak = self.urge(obs) >= self.weights.speak_at
            && obs.me.speech_syllables.is_some_and(|n| n >= 2)
            && obs.seen.iter().any(company);
        self.spoke_run = if speak {
            self.spoke_run.saturating_add(1)
        } else {
            0
        };
        let waiting = pick.is_none_or(|m| m.verb.as_str() == "wait");
        if waiting && !speak && obs.tick.mode == TickMode::Daily {
            return Decision::Wait(Span::minutes(self.weights.wait_min.max(1)));
        }
        let mut intent = match pick {
            Some(m) if !waiting => Intent::pick(m.id),
            _ => Intent::wait(),
        };
        if speak {
            // The act and the volume are the policy's; the words are the act's fixed line
            // (stage::act_line), since the engine has no language model.
            let act = if obs.menu.iter().any(|m| m.target_kind == TargetKind::Enemy) {
                SpeechAct::Threat
            } else {
                SpeechAct::Greeting
            };
            intent.speech = Some(Speech {
                act,
                text: Some(SpeechText(act_line(act).to_string())),
                volume: obs
                    .me
                    .max_volume
                    .map_or(Volume::Normal, |v| v.min(Volume::Normal)),
                to: None,
                lang: None,
                about: None,
                content: None,
            });
        }
        intent.tick = Some(obs.tick.n);
        Decision::Act(intent)
    }
}
