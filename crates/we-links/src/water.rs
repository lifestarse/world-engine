//! Water and earth (w2 3.5, link_water_acts): draw, carry, pour, timed earthworks, wallow, dry by sun,
//! shelter (bug 7.1 fixed: building finishes, taking cover is a state).

use crate::error::LinkResult;
use crate::ids::{FireId, LinkId, PortFail, PortId, Target};
use crate::registry::{Feature, Link, LinkWorld, PortCall, PortFn, PortReply, Primitive};
use crate::scene::{Intent, Scene};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, TraceKind};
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
/// Solar constant, W/m2.
pub const SOLAR_CONSTANT: f64 = 1361.0;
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
    /// Seconds burnt per lit item (mirror of the world data; the fire-acts link owns the bookkeeping).
    pub lit_s: BTreeMap<ItemId, f64>,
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

/// Direct sun on a horizontal surface, W/m2: S0 sin(elev) T, times the Kasten-Czeplak cloud factor
/// (1 - 0.75 n^3.4) (Kasten & Czeplak 1980).
pub fn solar_w_m2(sun_elev_deg: f64, cloud: f64) -> f64 {
    let s = math::sin(math::to_rad(sun_elev_deg));
    if s <= 0.0 {
        return 0.0;
    }
    SOLAR_CONSTANT * s * CLEAR_SKY_T * (1.0 - 0.75 * math::powf(cloud.clamp(0.0, 1.0), 3.4))
}

/// \[NEW\] Evaporation of a wet item, kg over 'seconds': absorbed sun plus a dry-air convective term
/// (15 W/m2 per K above -5 C times the humidity deficit), over the latent heat. // [unverified]
pub fn dry_kg(solar_w_m2: f64, air_c: f64, rh: f64, area_m2: f64, seconds: f64) -> f64 {
    let w = 0.5 * solar_w_m2.max(0.0) + 15.0 * (1.0 - rh.clamp(0.0, 1.0)) * (air_c + 5.0).max(0.0);
    w * area_m2.max(0.0) * seconds.max(0.0) / we_environ::fire::fuel::WATER_LV_J_KG
}

fn container(s: &Scene, a: ActorId) -> Option<ItemId> {
    s.held_items(a).into_iter().find(|i| s.items.get(i).is_some_and(|x| x.cap_l.is_some_and(|c| c > 0.0)))
}

fn water_items(s: &Scene, a: ActorId) -> Vec<ItemId> {
    s.held_items(a).into_iter().filter(|i| s.items.get(i).is_some_and(|x| x.water_units > 0)).collect()
}

/// Open water at the scene: env water, a water place, a well tag, or a finished own ice hole here.
pub fn open_water(s: &Scene, a: ActorId) -> bool {
    s.env.as_ref().and_then(|e| e.water.as_ref()).is_some_and(|w| w.depth_m > 0.0)
        || matches!(s.place_kind, Some(PlaceKind::Water) | Some(PlaceKind::Pier))
        || s.place_tags.contains("well")
        || s.place_tags.contains("water")
        || s.water.features.iter().chain(s.water.made.iter()).any(|f| f.kind == "ice_hole" && f.by == a && f.frac >= 1.0)
}

/// water.draw: rain into a container per moment, or fill it at once from open water.
fn port_draw(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let Some(pot) = container(s, a) else { return PortReply::fail(PortFail::NoContainer) };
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
        return PortReply { ok: true, finished: now >= full, ..Default::default() }.with("units", f64::from(now));
    }
    if !open_water(s, a) {
        return PortReply::fail(PortFail::NoWater);
    }
    if let Some(x) = s.items.get_mut(&pot) {
        x.water_units = full;
        x.temp_c = s.env.as_ref().and_then(|e| e.water.as_ref()).and_then(|w| w.temp_c).or(x.temp_c);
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

/// water.pour: onto a fire (quench), onto a body (clothes soak), or onto the ground.
fn port_pour(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let items = water_items(s, a);
    let have: u32 = items.iter().filter_map(|i| s.items.get(i)).map(|x| x.water_units).sum();
    if have == 0 {
        return PortReply::fail(PortFail::NoWater);
    }
    let dest = if c.destination != Target::None { c.destination.clone() } else { c.patient.clone() };
    if matches!(dest, Target::Fire(_) | Target::House) || c.method.as_deref() == Some("fire") {
        let target = match dest {
            Target::Fire(_) | Target::House => dest,
            // the nearest lit fire the quench can reach (ties by id), else the nearest lit one
            _ => {
                let offered = crate::fire::acts::quench_targets(s, a);
                let me = s.pos(a);
                let mut lit: Vec<(f64, FireId)> = s.fire.fires.iter().filter(|(_, f)| f.lit()).map(|(id, f)| (me.map_or(f64::MAX, |p| p.dist(f.at) - f.radius_m), *id)).collect();
                lit.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
                lit.iter().find(|(_, id)| offered.contains(&Target::Fire(*id))).or(lit.first()).map_or(Target::None, |(_, id)| Target::Fire(*id))
            }
        };
        let r = crate::registry::standard().apply(s, a, &Intent::new(crate::ids::ActionId::FireQuench, target));
        return match r {
            Ok(r) => PortReply { ok: r.done, reason: r.reason, finished: true, ..Default::default() },
            Err(_) => PortReply::fail(PortFail::NoFire),
        };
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

/// The trace a finished job leaves: coarse kind (w2 3.5), exact key and life. Key and life are the row
/// of the s12 3.5 trace table (its `fade_h`), so a work done here reads the same as one done through the
/// material family. The job kind is the w2 3.5 feature name; where the table names the trace otherwise the
/// table wins: a `shelter` leaves `shelter_made`, a `drained` place `ditch_partial` (s12 el.drain, full).
/// None: not a kind of job.
fn trace_of(kind: &str) -> Option<(TraceKind, TraceKey, Span)> {
    let (coarse, key, hours) = match kind {
        "ditch" => (TraceKind::Dug, "ditch", 8760),
        "drained" => (TraceKind::Dug, "ditch_partial", 4380),
        "pit" => (TraceKind::Hole, "pit", 8760),
        "dam" => (TraceKind::Debris, "dam", 720),
        "ice_hole" => (TraceKind::Debris, "ice_hole", 12),
        "shelter" => (TraceKind::Debris, "shelter_made", 2160),
        _ => return None,
    };
    Some((coarse, TraceKey::new(key).ok()?, Span::hours(hours)))
}

/// A timed earthwork: need_s from the family cost; partial work persists on stop.
fn timed(s: &mut Scene, a: ActorId, c: &PortCall, port: PortId, kind: &str) -> PortReply {
    let step = s.step_s;
    let minute = s.minute;
    match c.primitive {
        Primitive::Stop => {
            if let Some(j) = s.water.jobs.remove(&a) {
                let frac = if j.need_s > 0.0 { (j.done_s / j.need_s).clamp(0.0, 1.0) } else { 1.0 };
                s.water.made.push(Feature { kind: j.kind, by: a, frac, minute });
            }
            PortReply::done()
        }
        _ => {
            let restart = c.primitive == Primitive::Plan || s.water.jobs.get(&a).is_none_or(|j| j.port != port || j.kind != kind);
            if restart {
                let Some(need) = c.seconds.filter(|x| *x > 0.0) else { return PortReply::fail(PortFail::NoVerb) };
                s.water.jobs.insert(a, Job { kind: kind.to_string(), need_s: need, done_s: 0.0, port });
            }
            let Some(j) = s.water.jobs.get_mut(&a) else { return PortReply::fail(PortFail::NoVerb) };
            j.done_s += step;
            if j.done_s >= j.need_s {
                let j = j.clone();
                // a kind without a trace of its own is refused, not given a made-up one
                let Some((trace, key, life)) = trace_of(&j.kind) else { return PortReply::fail(PortFail::NoVerb) };
                s.water.jobs.remove(&a);
                s.water.made.push(Feature { kind: j.kind.clone(), by: a, frac: 1.0, minute });
                // every row of that table for these keys is seen
                s.effects.push(Effect::Trace { place: s.place, kind: trace, key, channel: Channel::Sight, by: a, life });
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
    let depth = s.env.as_ref().and_then(|e| e.water.as_ref()).map_or(0.0, |w| w.depth_m);
    let surface = s.env.as_ref().map(|e| e.ground.surface);
    let step = s.step_s;
    let Some(x) = s.actor_mut(a) else { return PortReply::fail(PortFail::NoBody) };
    if depth > 0.0 || matches!(surface, Some(Surface::Mud) | Some(Surface::ShallowWater)) {
        x.clothing.water_kg = x.clothing.hold_kg;
        return PortReply::done();
    }
    if surface == Some(Surface::Snow) {
        let bsa = crate::fire::bsa_m2(x.sheet.mass_kg, x.height_m());
        let kg = we_space::items::snow_melt_on_clothing_kg(SKIN_C, x.clothing.clo, (bsa / 2.0).max(0.1), step);
        x.clothing.water_kg = (x.clothing.water_kg + kg).min(x.clothing.hold_kg);
        return PortReply::done().with("kg", kg);
    }
    PortReply::fail(PortFail::NoMedium)
}

/// water.dry: dry a loose item or the worn clothes in the sun (0 indoors).
fn port_dry(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let Some(e) = s.env.clone() else { return PortReply::fail(PortFail::NoEnv) };
    let Some(rh) = e.humidity else {
        s.gap(LinkId::WaterActs, "water.dry_rh", "no humidity");
        return PortReply::fail(PortFail::NoEnv);
    };
    let sun = if s.indoors { 0.0 } else { solar_w_m2(e.sun_elev_deg.unwrap_or(-90.0), e.cloud) };
    let step = s.step_s;
    if let Some(i) = c.patient.item() {
        let Some(it) = s.items.get_mut(&i) else { return PortReply::fail(PortFail::NoItem) };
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
    let Some(x) = s.actor_mut(a) else { return PortReply::fail(PortFail::NoBody) };
    // worn clothes: only the extra drying of the sun (the body step dries by ambient air already)
    let area = x.clothing.area_m2.unwrap_or(0.9);
    let extra = (dry_kg(sun, e.air_c, rh, area, step) - dry_kg(0.0, e.air_c, rh, area, step)).max(0.0);
    x.clothing.water_kg = (x.clothing.water_kg - extra).max(0.0);
    let done = x.clothing.water_kg <= DRY_KG;
    PortReply { ok: true, finished: done, ..Default::default() }.with("kg", x.clothing.water_kg)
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
    let Some(x) = s.actor_mut(a) else { return PortReply::fail(PortFail::NoBody) };
    x.shelter = Some(x.shelter.unwrap_or(0.0).max(TAKE_COVER));
    PortReply::done().with("cover", TAKE_COVER)
}

/// \[NEW\] Body environment of an actor under shelter: wind x (1 - cover), rain 0 (w2 8).
pub fn sheltered_env(s: &Scene, a: ActorId) -> Option<we_contracts::env::EnvPoint> {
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
    fn scene_end(&self, s: &mut Scene, w: &mut LinkWorld<'_>, _log: Option<&we_contracts::scene::SceneLog>) -> LinkResult<()> {
        // jobs still open leave their partial work
        let minute = s.minute;
        for (a, j) in std::mem::take(&mut s.water.jobs) {
            let frac = if j.need_s > 0.0 { (j.done_s / j.need_s).clamp(0.0, 1.0) } else { 1.0 };
            s.water.made.push(Feature { kind: j.kind, by: a, frac, minute });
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

    #[test]
    fn rain_and_sun() {
        assert!((rain_kg(1.0, 1.0, 3600.0) - 1.0).abs() < 1e-12);
        assert!(pot_area(0.002) > 0.0);
        assert_eq!(solar_w_m2(-5.0, 0.0), 0.0);
        assert!(solar_w_m2(60.0, 0.0) > solar_w_m2(60.0, 1.0));
        assert!(dry_kg(500.0, 20.0, 0.3, 1.0, 60.0) > dry_kg(0.0, 20.0, 0.3, 1.0, 60.0));
    }

    /// Every timed job, finished through its port, leaves one trace with the key and life of the s12 3.5
    /// trace table: an ice hole freezes over in 12 h, a ditch stays a year, a shelter is `shelter_made`, a
    /// drain is `ditch_partial`. The feature keeps its w2 3.5 name.
    #[test]
    fn a_finished_job_leaves_the_trace_of_the_s12_table() {
        let jobs = [
            (PortId::WaterDig, None, "ditch", TraceKind::Dug, "ditch", 8760),
            (PortId::WaterDig, Some("pit"), "pit", TraceKind::Hole, "pit", 8760),
            (PortId::WaterDam, None, "dam", TraceKind::Debris, "dam", 720),
            (PortId::WaterDrain, None, "drained", TraceKind::Dug, "ditch_partial", 4380),
            (PortId::WaterBreakIce, None, "ice_hole", TraceKind::Debris, "ice_hole", 12),
            (PortId::HazardShelter, Some("build"), "shelter", TraceKind::Debris, "shelter_made", 2160),
        ];
        for (port, method, feature, kind, key, hours) in jobs {
            let mut s = crate::fixtures::scene("job_trace");
            let a = crate::fixtures::add(&mut s, 1, 5.0, 5.0);
            // one 6 s moment is the whole job
            let call = PortCall { method: method.map(String::from), seconds: Some(6.0), ..Default::default() };
            let r = crate::registry::standard().call_port(&mut s, a, port, &call);
            assert!(r.ok && r.finished, "{key}: {r:?}");
            let laid: Vec<_> = s
                .effects
                .iter()
                .filter_map(|e| match e {
                    Effect::Trace { place, kind, key, channel: Channel::Sight, by, life } => Some((*place, *kind, key.as_str(), *by, *life)),
                    _ => None,
                })
                .collect();
            assert_eq!(laid, [(s.place, kind, key, a, Span::hours(hours))]);
            let made: Vec<_> = s.water.made.iter().map(|f| (f.kind.as_str(), f.by, f.frac)).collect();
            assert_eq!(made, [(feature, a, 1.0)]);
        }
    }
}
