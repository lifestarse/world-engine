//! One perception pass (s08 3.9-3.12, core.py): for one moment and one place, what each observer
//! perceives on the five channels. Pure functions; outputs sorted (critic C7 channel order).

use crate::config::PerceptionConfig;
use crate::error::PResult;
use crate::senses::appearance::{feature_key, seen_state, visible_traits};
use crate::senses::bearing::{bearing, in_cone, relative_deg};
use crate::senses::channels::{smell_level, touch_level, touched_unseen, vibration_level};
use crate::senses::light::{self, lux_at, sight_level, sight_strength, smoke_contrast, visibility_contrast, COLOR_LUX, WATER_SIGHT_M};
use crate::senses::observer::{wakes, WakeRule};
use crate::senses::sound::{self, background_db, energy_sum, hear_level, identified, level_at, medium_loss, snr};
use std::collections::BTreeMap;
use we_contracts::perception::{sort_percepts, Barrier, BgSound, Geometry, Observer, Percept, PerceptSource, PerceptionEnv, PerceptionField, Pos3, Source, Utterance, WhatKey};
use we_contracts::scales::*;
use we_core::id::ActorId;
use we_core::math;

/// Everything a pass reads about the scene.
#[derive(Clone, Copy)]
pub struct SenseCtx<'a> {
    pub env: &'a PerceptionEnv,
    pub geo: &'a dyn Geometry,
    pub field: &'a dyn PerceptionField,
    pub cfg: &'a PerceptionConfig,
    /// \[NEW\] (s08 8.7) Meteorological visibility of fog or haze, m, combined with the rain and snow
    /// extinction. Starts as `PerceptionEnv.visibility_m`; `with_visibility` overrides it.
    pub fog_visibility_m: Option<f64>,
}

impl<'a> SenseCtx<'a> {
    pub fn new(env: &'a PerceptionEnv, geo: &'a dyn Geometry, field: &'a dyn PerceptionField, cfg: &'a PerceptionConfig) -> SenseCtx<'a> {
        SenseCtx { env, geo, field, cfg, fog_visibility_m: env.visibility_m.filter(|x| x.is_finite() && *x > 0.0) }
    }
    /// \[NEW\] (s08 8.7) The same scene in fog or haze of meteorological visibility `v` m
    /// (see `light::Haze` for named grades). Non-positive or non-finite values mean clear air.
    pub fn with_visibility(mut self, v: Option<f64>) -> SenseCtx<'a> {
        self.fog_visibility_m = v.filter(|x| x.is_finite() && *x > 0.0);
        self
    }
    fn barrier(&self, a: Pos3, b: Pos3) -> Option<Barrier> {
        self.geo.barrier(a, b).or_else(|| self.field.barrier(a, b))
    }
    /// Meteorological visibility from the weather (s08 8.7 \[NEW\]); None when off or clear.
    /// Extinctions add: 1/V = 1/V_precip + 1/V_fog (Koschmieder, beta = 3.912 / V).
    pub fn visibility_m(&self) -> Option<f64> {
        if !self.cfg.weather {
            return None;
        }
        light::combine_visibility(light::precip_visibility_m(self.env.rain_mm_h, self.env.snow_mm_h), self.fog_visibility_m)
    }
    /// Background sources with the weather noise added (s08 8.7 \[NEW\]).
    pub fn backgrounds(&self) -> Vec<BgSound> {
        let mut v = self.env.bg_sources.clone();
        if self.cfg.weather {
            v.extend(self.env.rain_mm_h.and_then(sound::rain_bg).map(|k| k.diffuse()));
            v.extend(self.env.wind_ms.and_then(sound::wind_bg).map(|k| k.diffuse()));
        }
        v
    }
    /// Absorption of sound by the air of the place, dB/m. An unknown one is the reference air: a gap, which
    /// `absorption_known` tells to whoever reports gaps.
    pub fn absorption_db_m(&self) -> f64 {
        self.env.sound_absorption_db_m.unwrap_or(sound::AIR_ABSORPTION_DB_M)
    }
    /// False = `absorption_db_m` is the reference, not the air of the place.
    pub fn absorption_known(&self) -> bool {
        self.env.sound_absorption_db_m.is_some()
    }
    fn base_bg(&self, at: Pos3) -> f64 {
        let bgs = self.backgrounds();
        background_db(&bgs, at, None, &|p| self.barrier(p, at).map_or(0.0, |b| b.sound_loss_db), self.absorption_db_m())
    }
}

fn wk(s: impl Into<String>) -> Option<WhatKey> {
    WhatKey::new(s).ok()
}

fn head_medium(o: &Observer) -> Medium {
    if o.senses.medium == Medium::Water || o.medium == Medium::Water {
        Medium::Water
    } else {
        o.medium
    }
}

fn is_speech(s: &Source) -> bool {
    s.kind == SourceKind::Voice || s.sound.as_ref().is_some_and(|x| x.speech)
}

/// What one observer perceives of the sources (s08 3.9-3.12). `wake` is the observer's wake rule
/// (needed only when asleep and hearing). `near_m` None uses `PerceptionConfig::near_m` (Hall 1966).
pub fn perceive_one(obs: &Observer, srcs: &[Source], ctx: &SenseCtx<'_>, near_m: Option<f64>, wake: Option<&dyn WakeRule>) -> PResult<Vec<Percept>> {
    let me = PerceptSource::Actor(obs.id);
    let near_m = Some(near_m.unwrap_or(ctx.cfg.near_m));
    let lights: Vec<(Pos3, f64)> = srcs.iter().filter_map(|s| s.light_cd.map(|cd| (s.pos, cd))).collect();
    let hm = head_medium(obs);
    let vis = ctx.visibility_m();
    // levels of every other sounding source at the observer (masking)
    let sounding: Vec<(usize, f64)> = srcs
        .iter()
        .enumerate()
        .filter(|(_, s)| s.id != me)
        .filter_map(|(i, s)| {
            let snd = s.sound.as_ref()?;
            let d = ctx.geo.dist(obs.pos, s.pos);
            let loss = ctx.barrier(obs.pos, s.pos).map_or(0.0, |b| b.sound_loss_db) + medium_loss(hm, s.medium);
            Some((i, level_at(snd.db_1m, d, loss, ctx.absorption_db_m())))
        })
        .collect();
    let base_bg = ctx.base_bg(obs.pos);
    // s08 8.8 [NEW]: skip sources out of every channel's reach (masking above still uses all of them)
    let reach = if ctx.cfg.prefilter { Some(reach_mask(obs, srcs, ctx, &lights, base_bg)) } else { None };
    let mut out = Vec::new();
    for (i, s) in srcs.iter().enumerate() {
        if s.id == me || reach.as_ref().is_some_and(|m| !m[i]) {
            continue;
        }
        let d = ctx.geo.dist(obs.pos, s.pos);
        let barrier = ctx.barrier(obs.pos, s.pos);
        let b = bearing(ctx.geo, obs.pos, obs.facing, s.pos, barrier.as_ref(), near_m).key();
        let rel = relative_deg(ctx.geo, obs.pos, obs.facing, s.pos);
        let threat = s.threat_to.contains(&obs.id);
        let mut flags = Vec::new();
        if s.moving {
            flags.push(PerceptFlag::Moving);
        }
        if threat {
            flags.push(PerceptFlag::Threat);
        }
        // sight
        let mut seen = SightLevel::None;
        let water_edge = (hm == Medium::Water || s.medium == Medium::Water) && d > WATER_SIGHT_M;
        if obs.senses.sight > 0.0 && !barrier.as_ref().is_some_and(|x| x.sight_blocked) && in_cone(rel, obs.senses.cone_deg) && !water_edge {
            let lux = lux_at(s.pos, ctx.env.lux, &lights) * obs.senses.lux_factor;
            let contrast = smoke_contrast(ctx.field.smoke_g_m3(s.pos.xy(), obs.pos.xy()), d) * visibility_contrast(d, vis);
            let has_face = matches!(s.kind, SourceKind::Person | SourceKind::Animal);
            let lvl = light::forest_level(sight_level(d, s.size_m, lux, contrast, obs.senses.sight, s.moving, has_face), d, ctx.env.sight_path_m, s.moving);
            if lvl > SightLevel::None {
                seen = lvl;
                let traits = visible_traits(&s.traits, lvl, lux >= COLOR_LUX);
                let mut what: Vec<WhatKey> = Vec::new();
                let head = match lvl {
                    SightLevel::Motion => wk("motion"),
                    SightLevel::Silhouette => wk("silhouette"),
                    _ => traits.iter().find(|(k, _)| k.as_str() == "species").and_then(|(_, v)| wk(format!("species.{}", v.as_str()))).or_else(|| wk(format!("kind.{}", s.kind.key()))),
                };
                what.extend(head);
                what.extend(seen_state(&s.signs, s.posture, &s.gear, s.moving, lvl).iter().filter_map(feature_key));
                out.push(Percept { src: s.id, level: PerceptLevel::Sight(lvl), bearing: b, what, traits, flags: flags.clone(), strength: math::round_to(sight_strength(d, s.size_m, lux, contrast, obs.senses.sight), 3), dist_m: Some(math::round_to(d, 3)), place: None });
            }
        }
        // hearing
        if let (Some(snd), true) = (&s.sound, obs.senses.hearing > 0.0) {
            if let Some(loss) = obs.senses.hearing_loss_db {
                let path = barrier.as_ref().map_or(0.0, |x| x.sound_loss_db) + medium_loss(hm, s.medium);
                let sig = level_at(snd.db_1m, d, path, ctx.absorption_db_m());
                let mut masks = vec![base_bg];
                masks.extend(sounding.iter().filter(|(j, _)| *j != i).map(|(_, l)| *l));
                let bg = energy_sum(&masks);
                let speech = is_speech(s);
                let mut lvl = hear_level(sig, bg, loss, speech);
                let mut hflags = flags.clone();
                if lvl > HearLevel::None && obs.senses.asleep {
                    if wakes(&obs.senses, sig, bg, wake)? {
                        lvl = HearLevel::Noise;
                        hflags.push(PerceptFlag::Woke);
                    } else {
                        lvl = HearLevel::None;
                    }
                }
                if lvl > HearLevel::None {
                    let what: Vec<WhatKey> = match lvl {
                        HearLevel::Words => [wk("voice"), wk("words")].into_iter().flatten().collect(),
                        HearLevel::Voice => wk("voice").into_iter().collect(),
                        _ => {
                            if !speech && identified(sig, bg, loss) {
                                wk(format!("sound.{}", snd.kind.key())).into_iter().collect()
                            } else {
                                wk("unidentified").into_iter().collect()
                            }
                        }
                    };
                    out.push(Percept { src: s.id, level: PerceptLevel::Hearing(lvl), bearing: b, what, traits: Vec::new(), flags: hflags, strength: math::round_to(snr(sig, bg, loss), 2), dist_m: None, place: None });
                }
            }
        }
        // smell
        if let Some(em) = &s.smell {
            let strength = match em {
                we_contracts::perception::SmellEmission::Field { .. } => ctx.field.smell(s.pos.xy(), obs.pos.xy()),
                _ => None,
            };
            let lvl = smell_level(em, &obs.senses, barrier.as_ref(), d, strength, ctx.cfg.smell_clear_ratio);
            if lvl > SmellLevel::None {
                let kind = match em {
                    we_contracts::perception::SmellEmission::Field { kind } | we_contracts::perception::SmellEmission::MixedIndoor { kind, .. } => *kind,
                };
                out.push(Percept { src: s.id, level: PerceptLevel::Smell(lvl), bearing: b, what: wk(format!("smell.{}", kind.key())).into_iter().collect(), traits: Vec::new(), flags: flags.clone(), strength: 0.0, dist_m: None, place: None });
            }
        }
        // touch
        if touch_level(s.kind, &obs.senses, d, barrier.as_ref(), ctx.cfg.touch_needs_open_path) == TouchLevel::Touch {
            let what = if touched_unseen(hm, seen) { "touch.unseen" } else { "touch" };
            out.push(Percept { src: s.id, level: PerceptLevel::Touch(TouchLevel::Touch), bearing: b, what: wk(what).into_iter().collect(), traits: Vec::new(), flags: flags.clone(), strength: 0.0, dist_m: Some(math::round_to(d, 3)), place: None });
        }
        // vibration
        if vibration_level(s.vibration_m, d, hm) == VibrationLevel::Felt {
            out.push(Percept { src: s.id, level: PerceptLevel::Vibration(VibrationLevel::Felt), bearing: b, what: wk("vibration").into_iter().collect(), traits: Vec::new(), flags, strength: 0.0, dist_m: None, place: None });
        }
    }
    sort_percepts(&mut out);
    Ok(out)
}

/// Wake rules of observers (the body's sleep phase).
pub trait WakeOracle {
    fn rule(&self, who: ActorId) -> Option<&dyn WakeRule>;
}

/// No observer has a rule (fine when nobody sleeps).
pub struct NoWake;
impl WakeOracle for NoWake {
    fn rule(&self, _: ActorId) -> Option<&dyn WakeRule> {
        None
    }
}

/// Every observer by id order.
pub fn perceive_all(obs: &[Observer], srcs: &[Source], ctx: &SenseCtx<'_>, near_m: &dyn Fn(ActorId) -> Option<f64>, wake: &dyn WakeOracle) -> PResult<BTreeMap<ActorId, Vec<Percept>>> {
    let mut sorted: Vec<&Observer> = obs.iter().collect();
    sorted.sort_by_key(|o| o.id);
    let mut out = BTreeMap::new();
    for o in sorted {
        out.insert(o.id, perceive_one(o, srcs, ctx, near_m(o.id), wake.rule(o.id))?);
    }
    Ok(out)
}

/// Who hears an utterance at which level (s08 3.11 `who_hears`). Rival utterances overlapping in time
/// mask it, except one spoken by the listener himself (turn-taking inside a moment \[unverified\]).
pub fn who_hears(u: &Utterance, obs: &[Observer], ctx: &SenseCtx<'_>, others: &[Utterance], wake: &dyn WakeOracle) -> PResult<BTreeMap<ActorId, HearLevel>> {
    let rivals: Vec<&Utterance> = others.iter().filter(|o| o.speaker != u.speaker && u.overlaps(o)).collect();
    let mut sorted: Vec<&Observer> = obs.iter().filter(|o| o.id != u.speaker).collect();
    sorted.sort_by_key(|o| o.id);
    let mut out = BTreeMap::new();
    for o in sorted {
        let (Some(loss), true) = (o.senses.hearing_loss_db, o.senses.hearing > 0.0) else {
            out.insert(o.id, HearLevel::None);
            continue;
        };
        let hm = head_medium(o);
        let lvl_of = |x: &Utterance| {
            let path = ctx.barrier(o.pos, x.pos).map_or(0.0, |b| b.sound_loss_db) + medium_loss(hm, x.medium);
            level_at(x.db_1m, ctx.geo.dist(o.pos, x.pos), path, ctx.absorption_db_m())
        };
        let mut masks = vec![ctx.base_bg(o.pos)];
        masks.extend(rivals.iter().filter(|r| r.speaker != o.id).map(|r| lvl_of(r)));
        let bg = energy_sum(&masks);
        let sig = lvl_of(u);
        let mut lvl = hear_level(sig, bg, loss, true);
        if lvl > HearLevel::None && o.senses.asleep {
            lvl = if wakes(&o.senses, sig, bg, wake.rule(o.id))? { HearLevel::Noise } else { HearLevel::None };
        }
        out.insert(o.id, lvl);
    }
    Ok(out)
}

/// Sorted ids that heard at least `need`.
pub fn heard_ids(levels: &BTreeMap<ActorId, HearLevel>, need: HearLevel) -> Vec<ActorId> {
    levels.iter().filter(|(_, l)| **l >= need).map(|(a, _)| *a).collect()
}

/// \[NEW\] (s08 8.8) Spatial pre-filter: the sources an observer could perceive at all (silhouette
/// range at the current light, audible range, smell / touch / vibration reach). Never changes results.
/// `perceive_one` uses it when `PerceptionConfig::prefilter` is on.
pub fn candidates<'s>(obs: &Observer, srcs: &'s [Source], ctx: &SenseCtx<'_>) -> Vec<&'s Source> {
    let lights: Vec<(Pos3, f64)> = srcs.iter().filter_map(|s| s.light_cd.map(|cd| (s.pos, cd))).collect();
    let mask = reach_mask(obs, srcs, ctx, &lights, ctx.base_bg(obs.pos));
    srcs.iter().zip(mask).filter(|(_, m)| *m).map(|(s, _)| s).collect()
}

/// One flag per source: true when some channel could reach the observer. Bounds are conservative:
/// full contrast, motion threshold, the quietest of the ambient and scene backgrounds (and silence),
/// no barrier loss.
fn reach_mask(obs: &Observer, srcs: &[Source], ctx: &SenseCtx<'_>, lights: &[(Pos3, f64)], base_bg: f64) -> Vec<bool> {
    let quiet_bg = sound::AMBIENT_DEFAULT_DB.min(base_bg);
    srcs.iter()
        .map(|s| {
            let d = ctx.geo.dist(obs.pos, s.pos);
            let lux = lux_at(s.pos, ctx.env.lux, lights) * obs.senses.lux_factor;
            let sight_r = light::acuity(lux, obs.senses.sight, 1.0).map_or(0.0, |mar| light::range_for(light::N_MOTION, s.size_m, mar));
            let hear_r = match (&s.sound, obs.senses.hearing_loss_db) {
                (Some(snd), Some(loss)) if obs.senses.hearing > 0.0 => sound::max_range(snd.db_1m, quiet_bg, HearLevel::Noise, loss, 0.0, false, ctx.absorption_db_m()).max(sound::max_range(snd.db_1m, 0.0, HearLevel::Noise, loss, 0.0, false, ctx.absorption_db_m())).max(1.0),
                _ => 0.0,
            };
            let smell_r = match &s.smell {
                Some(we_contracts::perception::SmellEmission::MixedIndoor { range_m, .. }) => range_m * obs.senses.smell,
                Some(_) => f64::INFINITY,
                None => 0.0,
            };
            let r = sight_r.max(hear_r).max(smell_r).max(s.vibration_m).max(crate::senses::channels::TOUCH_M);
            // relative slack covers the bisection and round-off at the exact edge
            d <= r * (1.0 + 1e-6) + 1e-6
        })
        .collect()
}
