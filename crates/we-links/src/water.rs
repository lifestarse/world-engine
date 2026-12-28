//! Water and earth (w2 3.5, link_water_acts): draw, carry, pour, timed earthworks, wallow, dry by sun,
//! shelter (bug 7.1 fixed: building finishes, taking cover is a state).

use crate::error::LinkResult;
use crate::ids::{LinkId, PortFail, PortId, Target};
use crate::registry::{
    Feature, Link, LinkRegistry, LinkWorld, PortCall, PortFn, PortReply, Primitive,
};
use crate::scene::Scene;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, TraceKind};
use we_contracts::env::EnvPoint;
use we_contracts::keys::{ItemId, TraceKey};
use we_contracts::scales::{Channel, PlaceKind, Surface};
use we_core::id::ActorId;
use we_core::math;
use we_core::time::Span;

/// A water unit is 1 kg (1 L) of water.
pub const UNIT_KG: f64 = 1.0;
/// An item is dry at or below this much water, kg (DRY_KG).
pub const DRY_KG: f64 = 1e-3;
/// Skin temperature for melting snow on clothes, C.
pub const SKIN_C: f64 = 33.0;
/// Clear-sky transmittance of the atmosphere (broadband, mid-latitude) // [unverified]
pub const CLEAR_SKY_T: f64 = 0.7;
/// Cover of a built shelter (wind cut share) // [unverified]
pub const SHELTER_COVER: f64 = 0.8;
/// Cover of improvised cover (behind a wall, under a tree) // [unverified]
pub const TAKE_COVER: f64 = 0.5;

/// A timed earthwork or building job.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub kind: String,
    pub need_s: f64,
    pub done_s: f64,
    pub port: PortId,
}

/// Water and earth state of a scene.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct WaterScene {
    #[serde(with = "we_contracts::validate::pairs")]
    pub jobs: BTreeMap<ActorId, Job>,
    /// Rain collected but not yet a whole unit, kg.
    #[serde(with = "we_contracts::validate::pairs")]
    pub rain_acc: BTreeMap<ActorId, f64>,
    /// Features at the scene place (from the world, plus new ones).
    pub features: Vec<Feature>,
    /// Features made during the scene (folded back at scene end).
    pub made: Vec<Feature>,
}

/// Rain caught on an area, kg: mm/h x m2 x h (1 mm on 1 m2 = 1 kg).
pub fn rain_kg(rain_mm_h: f64, area_m2: f64, seconds: f64) -> f64 {
    rain_mm_h.max(0.0) * area_m2.max(0.0) * seconds.max(0.0) / 3600.0
}

/// Opening of a pot of volume V (m3), shaped as a cylinder of height = diameter: pi r^2, r = (V / 2 pi)^(1/3).
pub fn pot_area(v_m3: f64) -> f64 {
    let r = math::cbrt(v_m3.max(0.0) / (2.0 * math::PI));
    math::PI * r * r
}

/// Direct sun on a horizontal surface, W/m2: the planet's sunlight above the air x sin(elev) T, times the Kasten-Czeplak cloud factor
/// (1 - 0.75 n^3.4) (Kasten & Czeplak 1980).
pub fn solar_w_m2(sun_w_m2: f64, sun_elev_deg: f64, cloud: f64) -> f64 {
    let s = math::sin(math::to_rad(sun_elev_deg));
    if s <= 0.0 {
        return 0.0;
    }
    sun_w_m2.max(0.0) * s * CLEAR_SKY_T * (1.0 - 0.75 * math::powf(cloud.clamp(0.0, 1.0), 3.4))
}

/// \[NEW\] Evaporation of a wet item, kg over 'seconds': absorbed sun plus a dry-air convective term
/// (15 W/m2 per K above -5 C times the humidity deficit), over the latent heat. // [unverified]
pub fn dry_kg(solar_w_m2: f64, air_c: f64, rh: f64, area_m2: f64, seconds: f64) -> f64 {
    let w = 0.5 * solar_w_m2.max(0.0) + 15.0 * (1.0 - rh.clamp(0.0, 1.0)) * (air_c + 5.0).max(0.0);
    w * area_m2.max(0.0) * seconds.max(0.0) / we_environ::fire::fuel::WATER_LV_J_KG
}

fn container(s: &Scene, a: ActorId) -> Option<ItemId> {
    s.held_items(a).into_iter().find(|i| {
        s.items
            .get(i)
            .is_some_and(|x| x.cap_l.is_some_and(|c| c > 0.0))
    })
}

fn water_items(s: &Scene, a: ActorId) -> Vec<ItemId> {
    s.held_items(a)
        .into_iter()
        .filter(|i| s.items.get(i).is_some_and(|x| x.water_units > 0))
        .collect()
}

/// Open water at the scene: env water, a water place, a well tag, or a finished own ice hole here.
pub fn open_water(s: &Scene, a: ActorId) -> bool {
    s.env
        .as_ref()
        .and_then(|e| e.water.as_ref())
        .is_some_and(|w| w.depth_m > 0.0)
        || matches!(s.place_kind, Some(PlaceKind::Water) | Some(PlaceKind::Pier))
        || s.place_tags.contains("well")
        || s.place_tags.contains("water")
        || s.water
            .features
            .iter()
            .chain(s.water.made.iter())
            .any(|f| f.kind == "ice_hole" && f.by == a && f.frac >= 1.0)
}

/// water.draw: rain into a container per moment, or fill it at once from open water.
fn port_draw(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let Some(pot) = container(s, a) else {
        return PortReply::fail(PortFail::NoContainer);
    };
    let cap = s.items.get(&pot).and_then(|x| x.cap_l).unwrap_or(1.0);
    let full = (cap.round() as u32).max(1);
    if c.method.as_deref() == Some("rain") {
        let rain = s.env.as_ref().map_or(0.0, |e| e.rain_mm);
        if s.indoors || rain <= 0.0 {
            return PortReply::fail(PortFail::NoRain);
        }
        let got = s.items.get(&pot).map_or(0, |x| x.water_units);
        let acc = s.water.rain_acc.entry(a).or_insert(0.0);
        *acc += rain_kg(rain, pot_area(cap / 1000.0), s.step_s);
        let add = (acc.floor() as u32).min(full.saturating_sub(got));
        *acc -= f64::from(add);
        if let Some(x) = s.items.get_mut(&pot) {
            x.water_units += add;
        }
        let now = got + add;
        return PortReply {
            ok: true,
            finished: now >= full,
            ..Default::default()
        }
        .with("units", f64::from(now));
    }
    if !open_water(s, a) {
        return PortReply::fail(PortFail::NoWater);
    }
    if let Some(x) = s.items.get_mut(&pot) {
        x.water_units = full;
        x.temp_c = s
            .env
            .as_ref()
            .and_then(|e| e.water.as_ref())
            .and_then(|w| w.temp_c)
            .or(x.temp_c);
    }
    PortReply::done().with("units", f64::from(full))
}

fn port_carry(s: &mut Scene, a: ActorId, _c: &PortCall) -> PortReply {
    if water_items(s, a).is_empty() {
        PortReply::fail(PortFail::NoWater)
    } else {
        PortReply::ok()
    }
}

/// Water on a fire is the fire.quench port. A registry without that executor is a wiring fault, not a
/// missing fire: the refusal stays NoPort and is noted in `Scene.diag`.
fn quench(reg: &LinkRegistry, s: &mut Scene, a: ActorId, target: Target) -> PortReply {
    let reply = reg.call_port(
        s,
        a,
        PortId::FireQuench,
        &PortCall {
            patient: target,
            ..Default::default()
        },
    );
    if reply.reason == Some(PortFail::NoPort) {
        s.gap(
            LinkId::WaterActs,
            "water.pour_no_quench",
            "fire.quench has no executor",
        );
    }
    reply
}

/// water.pour: onto a fire (quench), onto a body (clothes soak), or onto the ground.
fn port_pour(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let items = water_items(s, a);
    let have: u32 = items
        .iter()
        .filter_map(|i| s.items.get(i))
        .map(|x| x.water_units)
        .sum();
    if have == 0 {
        return PortReply::fail(PortFail::NoWater);
    }
    let dest = if c.destination != Target::None {
        c.destination.clone()
    } else {
        c.patient.clone()
    };
    if matches!(dest, Target::Fire(_) | Target::House) || c.method.as_deref() == Some("fire") {
        // no fire named: fire.quench itself picks the nearest one it can put out
        let target = if matches!(dest, Target::Fire(_) | Target::House) {
            dest
        } else {
            Target::None
        };
        return quench(crate::registry::standard(), s, a, target);
    }
    let n = have.min((c.amount.unwrap_or(f64::from(have)).round() as u32).max(1));
    let mut left = n;
    for i in items {
        if let Some(x) = s.items.get_mut(&i) {
            let take = x.water_units.min(left);
            x.water_units -= take;
            left -= take;
        }
    }
    if let Target::Actor(v) = dest {
        if let Some(x) = s.actor_mut(v) {
            let room = (x.clothing.hold_kg - x.clothing.water_kg).max(0.0);
            x.clothing.water_kg += (f64::from(n) * UNIT_KG).min(room);
        }
    }
    PortReply::done().with("units", f64::from(n))
}

/// Rain that shortens a trace, mm/h (s12 3.5.2).
const TRACE_RAIN_MM_H: f64 = 0.1;
/// Wind that shortens a trace, m/s (s12 3.5.2).
const TRACE_WIND_MS: f64 = 5.5;
/// Life of a trace that falling snow covers, h (s12 3.5.2).
const TRACE_SNOW_H: f64 = 6.0;

/// A row of the s12 3.5 trace table, with the coarse kind of w2 3.5.
struct TraceRow {
    coarse: TraceKind,
    key: &'static str,
    /// Life in calm, dry weather, h.
    fade_h: f64,
    rain_mult: f64,
    wind_mult: f64,
    snow_covers: bool,
}

impl TraceRow {
    /// The life of the trace, h: trace_fade_h of s12 3.5.2. `weather` is the open-air weather at the place
    /// (None indoors, where nothing shortens it). No row here has the rain_mult 0 of a puddle.
    fn life_h(&self, weather: Option<&EnvPoint>) -> f64 {
        let mut h = self.fade_h;
        if let Some(e) = weather {
            if e.rain_mm >= TRACE_RAIN_MM_H {
                h /= self.rain_mult;
            }
            if e.wind_ms >= TRACE_WIND_MS {
                h /= self.wind_mult;
            }
            if e.snow_mm > 0.0 && self.snow_covers {
                h = h.min(TRACE_SNOW_H);
            }
        }
        h
    }
}

/// The trace a finished job leaves: the row of the s12 3.5 trace table, so a work done here reads the same
/// and, in the same weather, lasts as long as one done through the material family. The job kind is the
/// w2 3.5 feature name; where the table names the trace otherwise the table wins: a `shelter` leaves
/// `shelter_made`, a `drained` place `ditch_partial` (s12 el.drain, full). None: not a kind of job.
fn trace_of(kind: &str) -> Option<TraceRow> {
    let (coarse, key, fade_h, rain_mult, wind_mult, snow_covers) = match kind {
        "ditch" => (TraceKind::Dug, "ditch", 8760.0, 1.5, 1.0, true),
        "drained" => (TraceKind::Dug, "ditch_partial", 4380.0, 2.0, 1.0, true),
        "pit" => (TraceKind::Hole, "pit", 8760.0, 1.5, 1.0, true),
        "dam" => (TraceKind::Debris, "dam", 720.0, 3.0, 1.0, false),
        "ice_hole" => (TraceKind::Debris, "ice_hole", 12.0, 1.0, 1.0, true),
        "shelter" => (TraceKind::Debris, "shelter_made", 2160.0, 1.5, 2.0, false),
        _ => return None,
    };
    Some(TraceRow {
        coarse,
        key,
        fade_h,
        rain_mult,
        wind_mult,
        snow_covers,
    })
}

/// The effect of a finished job: its trace at the scene place, with the life the weather there gives it.
/// Outdoors without an environment the weather is unknown: the calm, dry life is used and a gap is recorded.
fn job_trace(s: &mut Scene, a: ActorId, kind: &str) -> Option<Effect> {
    let row = trace_of(kind)?;
    let key = TraceKey::new(row.key).ok()?;
    if !s.indoors && s.env.is_none() {
        s.gap(LinkId::WaterActs, "water.trace_weather", s.place);
    }
    let weather = if s.indoors { None } else { s.env.as_ref() };
    let life = Span::from_seconds_f64(row.life_h(weather) * 3600.0).ok()?;
    // every row of that table for these keys is seen
    Some(Effect::Trace {
        place: s.place,
        kind: row.coarse,
        key,
        channel: Channel::Sight,
        by: a,
        life,
    })
}

/// A timed earthwork: need_s from the family cost; partial work persists on stop.
fn timed(s: &mut Scene, a: ActorId, c: &PortCall, port: PortId, kind: &str) -> PortReply {
    let step = s.step_s;
    let minute = s.minute;
    match c.primitive {
        Primitive::Stop => {
            if let Some(j) = s.water.jobs.remove(&a) {
                let frac = if j.need_s > 0.0 {
                    (j.done_s / j.need_s).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                s.water.made.push(Feature {
                    kind: j.kind,
                    by: a,
                    frac,
                    minute,
                });
            }
            PortReply::done()
        }
        _ => {
            let restart = c.primitive == Primitive::Plan
                || s.water
                    .jobs
                    .get(&a)
                    .is_none_or(|j| j.port != port || j.kind != kind);
            if restart {
                let Some(need) = c.seconds.filter(|x| *x > 0.0) else {
                    return PortReply::fail(PortFail::NoVerb);
                };
                s.water.jobs.insert(
                    a,
                    Job {
                        kind: kind.to_string(),
                        need_s: need,
                        done_s: 0.0,
                        port,
                    },
                );
            }
            let Some(j) = s.water.jobs.get_mut(&a) else {
                return PortReply::fail(PortFail::NoVerb);
            };
            j.done_s += step;
            if j.done_s >= j.need_s {
                let j = j.clone();
                // a kind without a trace of its own is refused, not given a made-up one
                let Some(trace) = job_trace(s, a, &j.kind) else {
                    return PortReply::fail(PortFail::NoVerb);
                };
                s.water.jobs.remove(&a);
                s.water.made.push(Feature {
                    kind: j.kind.clone(),
                    by: a,
                    frac: 1.0,
                    minute,
                });
                s.effects.push(trace);
                return PortReply::done().with("frac", 1.0);
            }
            let frac = j.done_s / j.need_s;
            PortReply::ok().with("frac", frac)
        }
    }
}

fn port_dig(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let kind = match c.method.as_deref() {
        Some("pit") => "pit",
        _ => "ditch",
    };
    timed(s, a, c, PortId::WaterDig, kind)
}
fn port_dam(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    timed(s, a, c, PortId::WaterDam, "dam")
}
fn port_drain(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    timed(s, a, c, PortId::WaterDrain, "drained")
}
fn port_break_ice(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    timed(s, a, c, PortId::WaterBreakIce, "ice_hole")
}

/// water.wallow: soak the clothes in water or mud; snow melts on the body into the clothes.
fn port_wallow(s: &mut Scene, a: ActorId, _c: &PortCall) -> PortReply {
    let depth = s
        .env
        .as_ref()
        .and_then(|e| e.water.as_ref())
        .map_or(0.0, |w| w.depth_m);
    let surface = s.env.as_ref().map(|e| e.ground.surface);
    let step = s.step_s;
    let Some(x) = s.actor_mut(a) else {
        return PortReply::fail(PortFail::NoBody);
    };
    if depth > 0.0 || matches!(surface, Some(Surface::Mud) | Some(Surface::ShallowWater)) {
        x.clothing.water_kg = x.clothing.hold_kg;
        return PortReply::done();
    }
    if surface == Some(Surface::Snow) {
        let bsa = crate::fire::bsa_m2(x.sheet.mass_kg, x.height_m());
        let kg = we_space::items::snow_melt_on_clothing_kg(
            SKIN_C,
            x.clothing.clo,
            (bsa / 2.0).max(0.1),
            step,
        );
        x.clothing.water_kg = (x.clothing.water_kg + kg).min(x.clothing.hold_kg);
        return PortReply::done().with("kg", kg);
    }
    PortReply::fail(PortFail::NoMedium)
}

/// water.dry: dry a loose item or the worn clothes in the sun (0 indoors).
fn port_dry(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let Some(e) = s.env.clone() else {
        return PortReply::fail(PortFail::NoEnv);
    };
    let Some(rh) = e.humidity else {
        s.gap(LinkId::WaterActs, "water.dry_rh", "no humidity");
        return PortReply::fail(PortFail::NoEnv);
    };
    let sun = if s.indoors {
        0.0
    } else {
        solar_w_m2(s.sun_w_m2, e.sun_elev_deg.unwrap_or(-90.0), e.cloud)
    };
    let step = s.step_s;
    if let Some(i) = c.patient.item() {
        let Some(it) = s.items.get_mut(&i) else {
            return PortReply::fail(PortFail::NoItem);
        };
        let soak = it.soak_kg.unwrap_or(0.0);
        let area = (it.mass_kg * 2.0).max(0.05);
        let left = (soak - dry_kg(sun, e.air_c, rh, area, step)).max(0.0);
        it.soak_kg = Some(left);
        if left <= DRY_KG {
            it.wet = false;
            it.soak_kg = None;
            return PortReply::done();
        }
        return PortReply::ok().with("kg", left);
    }
    let Some(x) = s.actor_mut(a) else {
        return PortReply::fail(PortFail::NoBody);
    };
    // worn clothes: only the extra drying of the sun (the body step dries by ambient air already)
    let area = x.clothing.area_m2.unwrap_or(0.9);
    let extra =
        (dry_kg(sun, e.air_c, rh, area, step) - dry_kg(0.0, e.air_c, rh, area, step)).max(0.0);
    x.clothing.water_kg = (x.clothing.water_kg - extra).max(0.0);
    let done = x.clothing.water_kg <= DRY_KG;
    PortReply {
        ok: true,
        finished: done,
        ..Default::default()
    }
    .with("kg", x.clothing.water_kg)
}

/// hazard.shelter: building a shelter is a timed job that finishes (fix 7.1); "take cover" is a state.
fn port_shelter(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    if c.method.as_deref() == Some("build") {
        let r = timed(s, a, c, PortId::HazardShelter, "shelter");
        if r.finished && r.ok {
            if let Some(x) = s.actor_mut(a) {
                x.shelter = Some(SHELTER_COVER);
            }
        }
        return r;
    }
    if c.primitive == Primitive::Stop {
        if let Some(x) = s.actor_mut(a) {
            x.shelter = None;
        }
        return PortReply::done();
    }
    let Some(x) = s.actor_mut(a) else {
        return PortReply::fail(PortFail::NoBody);
    };
    x.shelter = Some(x.shelter.unwrap_or(0.0).max(TAKE_COVER));
    PortReply::done().with("cover", TAKE_COVER)
}

/// \[NEW\] Body environment of an actor under shelter: wind x (1 - cover), rain 0 (w2 8).
pub fn sheltered_env(s: &Scene, a: ActorId) -> Option<EnvPoint> {
    let mut e = s.env.clone()?;
    if let Some(c) = s.actor(a).and_then(|x| x.shelter) {
        e.wind_ms *= 1.0 - c.clamp(0.0, 1.0);
        e.gust_ms *= 1.0 - c.clamp(0.0, 1.0);
        e.rain_mm = 0.0;
        e.snow_mm = 0.0;
    }
    Some(e)
}

/// Features of a place in the world data.
pub fn features_at(w: &LinkWorld<'_>, p: we_contracts::keys::PlaceId) -> Vec<Feature> {
    w.data.features.get(&p).cloned().unwrap_or_default()
}

/// The water link.
pub struct WaterLink;

impl Link for WaterLink {
    fn id(&self) -> LinkId {
        LinkId::WaterActs
    }
    fn scene_start(&self, s: &mut Scene, w: &mut LinkWorld<'_>) -> LinkResult<()> {
        s.water.features = features_at(w, s.place);
        s.water.made.clear();
        Ok(())
    }
    fn scene_end(
        &self,
        s: &mut Scene,
        w: &mut LinkWorld<'_>,
        _log: Option<&we_contracts::scene::SceneLog>,
    ) -> LinkResult<()> {
        // jobs still open leave their partial work
        let minute = s.minute;
        for (a, j) in std::mem::take(&mut s.water.jobs) {
            let frac = if j.need_s > 0.0 {
                (j.done_s / j.need_s).clamp(0.0, 1.0)
            } else {
                1.0
            };
            s.water.made.push(Feature {
                kind: j.kind,
                by: a,
                frac,
                minute,
            });
        }
        let made = std::mem::take(&mut s.water.made);
        w.data.features.entry(s.place).or_default().extend(made);
        Ok(())
    }
    fn ports(&self) -> Vec<(PortId, PortFn)> {
        vec![
            (PortId::WaterDraw, port_draw as PortFn),
            (PortId::WaterCarry, port_carry as PortFn),
            (PortId::WaterPour, port_pour as PortFn),
            (PortId::WaterDig, port_dig as PortFn),
            (PortId::WaterDam, port_dam as PortFn),
            (PortId::WaterDrain, port_drain as PortFn),
            (PortId::WaterBreakIce, port_break_ice as PortFn),
            (PortId::WaterWallow, port_wallow as PortFn),
            (PortId::WaterDry, port_dry as PortFn),
            (PortId::HazardShelter, port_shelter as PortFn),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fire::{acts::new_source, FireBody, FireLabel, PlaceFire};
    use crate::fixtures::{add, give, scene};
    use crate::ids::FireId;
    use we_contracts::scales::ItemKind;
    use we_core::geo::Xy;
    use we_environ::fire::sources::SourceKind;

    #[test]
    fn a_missing_quench_executor_is_no_port_and_recorded_not_no_fire() {
        let mut s = scene("pour-wiring");
        let a = add(&mut s, 1, 5.0, 5.0);
        let fire = FireId::Kindled(1);
        let mut src = new_source(SourceKind::Campfire, 0.1, 0.0, true);
        src.power_w = Some(500.0);
        s.fire.fires.insert(
            fire,
            PlaceFire {
                body: FireBody::Source(src),
                at: Xy::new(5.5, 5.0),
                label: FireLabel::Campfire,
                radius_m: 0.0,
            },
        );
        let flask = give(&mut s, 1, "flask", ItemKind::Container, 1.0, a);
        s.items.get_mut(&flask).unwrap().water_units = 2;

        let unwired = LinkRegistry::build(vec![]).unwrap();
        let r = quench(&unwired, &mut s, a, Target::Fire(fire));
        assert_eq!((r.ok, r.reason), (false, Some(PortFail::NoPort)));
        assert!(s.has_gap("water.pour_no_quench"));
        assert!(s.fire.fires[&fire].lit());
        assert_eq!(s.items[&flask].water_units, 2);

        // wired: the same pour puts the fire out and records nothing
        s.diag.clear();
        let r = port_pour(
            &mut s,
            a,
            &PortCall {
                destination: Target::Fire(fire),
                ..Default::default()
            },
        );
        assert!(r.ok && r.finished, "{r:?}");
        assert!(!s.fire.fires[&fire].lit());
        assert!(!s.has_gap("water.pour_no_quench"));
    }

    /// A lit 500 W flame (small: it goes out without a water test) x metres along the arena.
    fn small_fire(s: &mut Scene, id: FireId, x: f64, label: FireLabel) {
        let mut src = new_source(SourceKind::Campfire, 0.1, 0.0, true);
        src.power_w = Some(500.0);
        s.fire.fires.insert(
            id,
            PlaceFire {
                body: FireBody::Source(src),
                at: Xy::new(x, 5.0),
                label,
                radius_m: 0.0,
            },
        );
    }

    /// A pour on "fire" with no fire named, and the lit fires that remain.
    fn pour_on_fire(s: &mut Scene, a: ActorId) -> (PortReply, Vec<FireId>) {
        let flask = give(s, 1, "flask", ItemKind::Container, 1.0, a);
        s.items.get_mut(&flask).unwrap().water_units = 2;
        let r = port_pour(
            s,
            a,
            &PortCall {
                method: Some("fire".into()),
                ..Default::default()
            },
        );
        let lit = s
            .fire
            .fires
            .iter()
            .filter(|(_, f)| f.lit())
            .map(|(id, _)| *id)
            .collect();
        (r, lit)
    }

    #[test]
    fn a_pour_on_fire_quenches_the_nearest_fire_not_the_lowest_id() {
        let mut s = scene("pour-nearest");
        let a = add(&mut s, 1, 5.0, 5.0);
        small_fire(&mut s, FireId::Kindled(1), 5.6, FireLabel::Campfire);
        small_fire(&mut s, FireId::Kindled(2), 5.3, FireLabel::Campfire);
        let (r, lit) = pour_on_fire(&mut s, a);
        assert!(r.ok, "{r:?}");
        assert_eq!(lit, vec![FireId::Kindled(1)]);
    }

    #[test]
    fn a_pour_on_fire_skips_burning_clothes_which_are_quenched_by_person() {
        let mut s = scene("pour-cloth");
        let a = add(&mut s, 1, 5.0, 5.0);
        small_fire(&mut s, FireId::Cloth(1), 5.1, FireLabel::BurningCloth);
        small_fire(&mut s, FireId::Thing(1), 5.4, FireLabel::BurningThing);
        let (r, lit) = pour_on_fire(&mut s, a);
        assert!(r.ok, "{r:?}");
        assert_eq!(lit, vec![FireId::Cloth(1)]);
    }

    #[test]
    fn a_pour_on_fire_out_of_reach_is_refused_and_keeps_the_water() {
        let mut s = scene("pour-far");
        let a = add(&mut s, 1, 5.0, 5.0);
        small_fire(&mut s, FireId::Kindled(1), 15.0, FireLabel::Campfire);
        let (r, lit) = pour_on_fire(&mut s, a);
        assert_eq!((r.ok, r.reason), (false, Some(PortFail::NoReach)));
        assert_eq!(lit, vec![FireId::Kindled(1)]);
        assert_eq!(s.items.values().map(|x| x.water_units).sum::<u32>(), 2);
    }

    #[test]
    fn rain_and_sun() {
        assert!((rain_kg(1.0, 1.0, 3600.0) - 1.0).abs() < 1e-12);
        assert!(pot_area(0.002) > 0.0);
        let sun = crate::fixtures::place().1;
        assert_eq!(solar_w_m2(sun, -5.0, 0.0), 0.0);
        assert!(solar_w_m2(sun, 60.0, 0.0) > solar_w_m2(sun, 60.0, 1.0));
        assert!(
            (solar_w_m2(0.5 * sun, 60.0, 0.0) - 0.5 * solar_w_m2(sun, 60.0, 0.0)).abs() < 1e-9,
            "half the sunlight, half the power"
        );
        assert!(dry_kg(500.0, 20.0, 0.3, 1.0, 60.0) > dry_kg(0.0, 20.0, 0.3, 1.0, 60.0));
    }

    /// Every timed job, finished through its port in calm, dry weather, leaves one trace with the key and
    /// life of the s12 3.5 trace table: an ice hole freezes over in 12 h, a ditch stays a year, a shelter is `shelter_made`, a
    /// drain is `ditch_partial`. The feature keeps its w2 3.5 name.
    #[test]
    fn a_finished_job_leaves_the_trace_of_the_s12_table() {
        let jobs = [
            (
                PortId::WaterDig,
                None,
                "ditch",
                TraceKind::Dug,
                "ditch",
                8760,
            ),
            (
                PortId::WaterDig,
                Some("pit"),
                "pit",
                TraceKind::Hole,
                "pit",
                8760,
            ),
            (PortId::WaterDam, None, "dam", TraceKind::Debris, "dam", 720),
            (
                PortId::WaterDrain,
                None,
                "drained",
                TraceKind::Dug,
                "ditch_partial",
                4380,
            ),
            (
                PortId::WaterBreakIce,
                None,
                "ice_hole",
                TraceKind::Debris,
                "ice_hole",
                12,
            ),
            (
                PortId::HazardShelter,
                Some("build"),
                "shelter",
                TraceKind::Debris,
                "shelter_made",
                2160,
            ),
        ];
        for (port, method, feature, kind, key, hours) in jobs {
            let mut s = crate::fixtures::scene("job_trace");
            let a = crate::fixtures::add(&mut s, 1, 5.0, 5.0);
            // one 6 s moment is the whole job
            let call = PortCall {
                method: method.map(String::from),
                seconds: Some(6.0),
                ..Default::default()
            };
            let r = crate::registry::standard().call_port(&mut s, a, port, &call);
            assert!(r.ok && r.finished, "{key}: {r:?}");
            let laid: Vec<_> = s
                .effects
                .iter()
                .filter_map(|e| match e {
                    Effect::Trace {
                        place,
                        kind,
                        key,
                        channel: Channel::Sight,
                        by,
                        life,
                    } => Some((*place, *kind, key.as_str(), *by, *life)),
                    _ => None,
                })
                .collect();
            assert_eq!(laid, [(s.place, kind, key, a, Span::hours(hours))]);
            let made: Vec<_> = s
                .water
                .made
                .iter()
                .map(|f| (f.kind.as_str(), f.by, f.frac))
                .collect();
            assert_eq!(made, [(feature, a, 1.0)]);
        }
    }

    /// The life of the one trace a job of 6 s leaves, h.
    fn life_h(s: &mut Scene, port: PortId, method: Option<&str>) -> f64 {
        let a = crate::fixtures::add(s, 1, 5.0, 5.0);
        let call = PortCall {
            method: method.map(String::from),
            seconds: Some(6.0),
            ..Default::default()
        };
        let r = crate::registry::standard().call_port(s, a, port, &call);
        assert!(r.ok && r.finished, "{port:?}: {r:?}");
        let lives: Vec<Span> = s
            .effects
            .iter()
            .filter_map(|e| {
                if let Effect::Trace { life, .. } = e {
                    Some(*life)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(lives.len(), 1, "{port:?}");
        lives[0].0 as f64 / 3_600_000.0
    }

    /// s12 3.5.2 trace_fade_h: outdoors rain from 0.1 mm/h and wind from 5.5 m/s divide the life by the
    /// multipliers of the row, and falling snow caps it at 6 h where the row says snow covers it.
    #[test]
    fn the_weather_shortens_the_trace_of_a_job() {
        // port, method, life in: rain, wind, rain and wind, snow
        let jobs = [
            (PortId::WaterDig, None, [5840.0, 8760.0, 5840.0, 6.0]),
            (PortId::WaterDig, Some("pit"), [5840.0, 8760.0, 5840.0, 6.0]),
            (PortId::WaterDam, None, [240.0, 720.0, 240.0, 720.0]),
            (PortId::WaterDrain, None, [2190.0, 4380.0, 2190.0, 6.0]),
            (PortId::WaterBreakIce, None, [12.0, 12.0, 12.0, 6.0]),
            (
                PortId::HazardShelter,
                Some("build"),
                [1440.0, 1080.0, 720.0, 2160.0],
            ),
        ];
        // the thresholds themselves count
        let weathers = [
            (0.1, 0.0, 0.0),
            (0.0, 5.5, 0.0),
            (1.0, 8.0, 0.0),
            (0.0, 0.0, 0.5),
        ];
        for (port, method, want) in jobs {
            for ((rain, wind, snow), h) in weathers.into_iter().zip(want) {
                let mut s = crate::fixtures::scene("job_weather");
                let e = s.env.as_mut().unwrap();
                (e.rain_mm, e.wind_ms, e.snow_mm) = (rain, wind, snow);
                assert_eq!(
                    life_h(&mut s, port, method),
                    h,
                    "{port:?} {method:?}: rain {rain}, wind {wind}, snow {snow}"
                );
                assert!(!s.has_gap("water.trace_weather"));
            }
        }
    }

    /// Below the thresholds, and indoors in any weather, the life is the plain one of the table. Outdoors
    /// without an environment it is too, but the missing weather is recorded.
    #[test]
    fn a_trace_out_of_the_weather_keeps_its_life() {
        let mut calm = crate::fixtures::scene("job_calm");
        let e = calm.env.as_mut().unwrap();
        (e.rain_mm, e.wind_ms) = (0.09, 5.4);
        assert_eq!(
            life_h(&mut calm, PortId::HazardShelter, Some("build")),
            2160.0
        );

        let mut room = crate::fixtures::room("job_room");
        let e = room.env.as_mut().unwrap();
        (e.rain_mm, e.wind_ms, e.snow_mm) = (1.0, 8.0, 1.0);
        assert_eq!(life_h(&mut room, PortId::WaterDig, None), 8760.0);
        assert!(!room.has_gap("water.trace_weather"));

        let mut unknown = crate::fixtures::scene("job_no_env");
        unknown.env = None;
        assert_eq!(life_h(&mut unknown, PortId::WaterDam, None), 720.0);
        assert!(unknown.has_gap("water.trace_weather"));
    }
}
