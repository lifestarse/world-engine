//! The fire system (w2 3.3, link_fire): the scene fire store, place fires, hand-held flames, flux per
//! body, burn dose, the fire step, and the light / sound / smoke sources for perception.
//! Fire as actions, the room fire, CO and the grass grid are in `acts`.

pub mod acts;

use crate::error::LinkResult;
use crate::fear::{self, Threat};
use crate::geom;
use crate::ids::{ActionId, FireId, LinkId, PortFail, PortId, Target};
use crate::registry::{ActionDecl, Link, LinkWorld, PortCall, PortFn, PortReply, Primitive};
use crate::scene::{
    ActionResult, FireOutCause, Intent, Moves, Percepts, Scene, SceneEvent, SceneEventKind,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::body::Wound;
use we_contracts::keys::{ItemId, WoundId};
use we_contracts::perception::{Percept, PerceptSource, Pos3, WhatKey};
use we_contracts::scales::{
    BodyPart, Feel, HearLevel, PerceptLevel, Posture, Sense, SmellLevel, WoundKind,
};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::math;
use we_environ::fire::fuel::{self as ffuel, Fuel};
use we_environ::fire::radiant;
use we_environ::fire::smoke::{self, Plume};
use we_environ::fire::sources::{flame_height_m, FireSource, SourceKind, Stack};
use we_perception::senses::sound;

/// A point fire irradiates one side of the body.
pub const SIDE_SHARE: f64 = 0.5;
/// Radiative fraction of a flame's power (sim/space/fire).
pub const RADIATIVE_FRACTION: f64 = radiant::RADIATIVE_FRACTION;
/// Continuous safe flux, kW/m2 (API RP 521).
pub const CONTINUOUS_SAFE_KW_M2: f64 = radiant::PAIN_NONE_KW_M2;
/// Flame contact flux cap, kW/m2 (fire_fuel).
pub const FLAME_CONTACT_KW_M2: f64 = ffuel::FLAME_CONTACT_KW_M2;
/// Smoke smell threshold, g/m3 (EPA PM2.5 daily norm, approximation).
pub const SMOKE_SMELL_G_M3: f64 = smoke::SMELL_G_M3;
/// Plume wind floor, m/s (Turner 1970).
pub const MIN_PLUME_WIND: f64 = smoke::MIN_PLUME_WIND;
/// \[NEW\] Outdoor open flames go out in rain at or above this rate, mm/h. // [unverified]
pub const RAIN_OUT_MM_H: f64 = 4.0;
/// Default stack of a hearth or campfire (firewood catalogue) // [unverified]
pub const DEFAULT_STACK: Stack = Stack {
    log_d_m: 0.08,
    gap_m: 0.05,
    stack_h_m: 0.3,
};
/// Default firewood load of a hearth, kg (catalogue load_kg) // [unverified]
pub const HEARTH_LOAD_KG: f64 = 5.0;
/// Body area share exposed on one side, % (rule of nines: front trunk 18 %) // [unverified]
pub const EXPOSED_AREA_PCT: f64 = 18.0;

/// What a fire looks like to observers.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FireLabel {
    Hearth,
    Campfire,
    Lamp,
    Candle,
    Torch,
    BurningCloth,
    BurningThing,
    BurningGrass,
    RoomFire,
}

/// State of a fuel cell.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellState {
    Unlit,
    Burning,
    Burnt,
}

/// A wildland fuel cell (grass grid, hazard fires outdoors).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FireCell {
    pub fuel: Fuel,
    pub moisture_pct: f64,
    pub area_m2: f64,
    pub sheltered: bool,
    pub state: CellState,
    /// Seconds burning so far.
    pub burn_s: f64,
}

impl FireCell {
    /// Power of a burning cell, W: load x heat / residence time over the area (Anderson 1969, Byram).
    pub fn power_w(&self) -> f64 {
        if self.state != CellState::Burning {
            return 0.0;
        }
        let res = self.fuel.residence_s().max(1.0);
        self.fuel.load_kg_m2() * ffuel::wood_ncv_dry_j_kg(self.moisture_pct) * self.area_m2 / res
    }
}

/// The burning body of a place fire.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FireBody {
    Source(FireSource),
    Cell(FireCell),
}

/// A fire in the scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaceFire {
    pub body: FireBody,
    pub at: Xy,
    pub label: FireLabel,
    /// 0 for point sources; sqrt(area / pi) for cells.
    pub radius_m: f64,
}

impl PlaceFire {
    pub fn lit(&self) -> bool {
        match &self.body {
            FireBody::Source(s) => s.lit,
            FireBody::Cell(c) => c.state == CellState::Burning,
        }
    }
    pub fn wood(&self) -> bool {
        match &self.body {
            FireBody::Source(s) => matches!(s.kind, SourceKind::Campfire | SourceKind::Torch),
            FireBody::Cell(_) => true,
        }
    }
}

/// A lit item held in a hand (computed each moment).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeldFlame {
    pub item: ItemId,
    pub holder: ActorId,
    pub pos: Xy,
    pub lumen: f64,
    pub power_w: f64,
    pub reach_m: f64,
    pub closed: bool,
}

/// Burning clothes on a person.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Aflame {
    pub fire: FireId,
    pub left_s: f64,
}

/// A heating job of an actor (w2 3.4 fire.heat).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeatJob {
    pub item: ItemId,
    pub need_j: f64,
    pub j: f64,
    pub goal_c: f64,
    /// Snow kg to melt into water units.
    pub melt_kg: f64,
}

/// The scene fire store (w2 2.6, merged link_fire + link_fire_acts).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FireScene {
    #[serde(with = "we_contracts::validate::pairs")]
    pub fires: BTreeMap<FireId, PlaceFire>,
    /// Grass grid links (a, b, bearing a->b deg, distance m).
    pub cell_links: Vec<(FireId, FireId, f64, f64)>,
    /// Fire front progress along each link, m.
    #[serde(with = "we_contracts::validate::pairs")]
    pub front: BTreeMap<(FireId, FireId), f64>,
    pub held: Vec<HeldFlame>,
    /// Burn dose, (kW/m2)^(4/3) s.
    #[serde(with = "we_contracts::validate::pairs")]
    pub dose: BTreeMap<ActorId, f64>,
    #[serde(with = "we_contracts::validate::pairs")]
    pub degree: BTreeMap<ActorId, u8>,
    pub heated: BTreeSet<ActorId>,
    /// Id counters per tag.
    pub n: u32,
    /// CO fractional effective dose (ISO 13571).
    #[serde(with = "we_contracts::validate::pairs")]
    pub fed: BTreeMap<ActorId, f64>,
    #[serde(with = "we_contracts::validate::pairs")]
    pub aflame: BTreeMap<ActorId, Aflame>,
    /// Fires that follow a person.
    #[serde(with = "we_contracts::validate::pairs")]
    pub carried: BTreeMap<FireId, ActorId>,
    pub said: BTreeSet<crate::scene::FireLine>,
    pub ign_at: Option<Xy>,
    pub down: BTreeSet<ActorId>,
    /// O2 allows an open flame.
    pub fire_ok: bool,
    pub room: Option<acts::RoomFire>,
    #[serde(with = "we_contracts::validate::pairs")]
    pub heat_jobs: BTreeMap<ActorId, HeatJob>,
    /// Fires fanned this moment.
    pub fanned: BTreeSet<FireId>,
    /// \[NEW\] Who fanned (a fire or tinder in the hands) and at which moment: a kindle by the same
    /// actor in the next moment gets the fanned tinder's second chance (w2 7.9).
    #[serde(default, with = "we_contracts::validate::pairs")]
    pub fanners: BTreeMap<ActorId, u32>,
    /// Last flux per actor (kW/m2) and the nearest fire.
    #[serde(with = "we_contracts::validate::pairs")]
    pub flux: BTreeMap<ActorId, (f64, Option<FireId>)>,
    /// Smoke concentration in the scene room of the last fire step, g/m3 (0 = clear air): caps
    /// sight in the perception pass and the chase (w2 3.8).
    #[serde(default)]
    pub smoke_g_m3: f64,
}

impl Default for FireScene {
    fn default() -> Self {
        FireScene {
            fires: BTreeMap::new(),
            cell_links: vec![],
            front: BTreeMap::new(),
            held: vec![],
            dose: BTreeMap::new(),
            degree: BTreeMap::new(),
            heated: BTreeSet::new(),
            n: 0,
            fed: BTreeMap::new(),
            aflame: BTreeMap::new(),
            carried: BTreeMap::new(),
            said: BTreeSet::new(),
            ign_at: None,
            down: BTreeSet::new(),
            fire_ok: true,
            room: None,
            heat_jobs: BTreeMap::new(),
            fanned: BTreeSet::new(),
            fanners: BTreeMap::new(),
            flux: BTreeMap::new(),
            smoke_g_m3: 0.0,
        }
    }
}

impl FireScene {
    pub fn next_n(&mut self) -> u32 {
        self.n += 1;
        self.n
    }
}

/// Body surface area, m2 (Du Bois 1916): 0.007184 W^0.425 H^0.725 (kg, cm).
pub fn bsa_m2(mass_kg: f64, height_m: f64) -> f64 {
    0.007184 * math::powf(mass_kg.max(1.0), 0.425) * math::powf((height_m * 100.0).max(10.0), 0.725)
}

/// Point-source flux at distance d, kW/m2: 0.3 P / (4 pi d^2) / 1000, capped at flame contact.
pub fn point_flux_kw_m2(power_w: f64, d: f64) -> f64 {
    let d = d.max(1e-3);
    (RADIATIVE_FRACTION * power_w.max(0.0) / (4.0 * math::PI * d * d) / 1000.0)
        .min(FLAME_CONTACT_KW_M2)
}

/// Flame height of a fire of power P and diameter D in the air and gravity of the scene
/// (`flame_height_m`), floored by D and 1 mm. While the air is unknown only the floor is left
/// ([`sources`] records the gap).
pub fn flame_size_m(s: &Scene, power_w: f64, d: f64) -> f64 {
    let h = s.physics().zip(s.air_c()).map_or(0.0, |(air, air_c)| {
        flame_height_m(power_w.max(0.0), d, &air, air_c)
    });
    h.max(d).max(1e-3)
}

/// Power of a scene fire, W (0 unlit or unknown; a fanned campfire x (1 + fan_k), w2 7.9).
pub fn power_of(s: &Scene, id: FireId) -> f64 {
    if let FireId::Hand(item) = id {
        return s
            .fire
            .held
            .iter()
            .find(|h| h.item == item)
            .map_or(0.0, |h| h.power_w);
    }
    let Some(f) = s.fire.fires.get(&id) else {
        return 0.0;
    };
    if !f.lit() {
        return 0.0;
    }
    let p = match &f.body {
        FireBody::Source(src) => src.power_w().unwrap_or(0.0),
        FireBody::Cell(c) => c.power_w(),
    };
    let fan = if s.fire.fanned.contains(&id)
        && matches!(&f.body, FireBody::Source(src) if src.kind == SourceKind::Campfire)
    {
        1.0 + s.config.fan_k
    } else {
        1.0
    };
    p.max(0.0) * fan
}

/// What a held flame is seen as: a self-fuel torch; a candle; a lamp, lantern or other closed light;
/// else (an unknown burning thing in the hand) a torch.
pub fn held_label(it: &crate::scene::SceneItem) -> FireLabel {
    if it.torch {
        return FireLabel::Torch;
    }
    match it.spec.as_str() {
        "candle" => FireLabel::Candle,
        "lamp" | "oil_lamp" | "lantern" => FireLabel::Lamp,
        _ if it.closed_light => FireLabel::Lamp,
        _ => FireLabel::Torch,
    }
}

/// Power of a held lit item, W: 0 closed lights; torch by its self-fuel law; candle / lamp by kind.
pub fn held_power_w(it: &crate::scene::SceneItem) -> Option<f64> {
    if it.closed_light {
        return Some(0.0);
    }
    if it.torch {
        let src = torch_source(it)?;
        return src.power_w().ok();
    }
    match it.spec.as_str() {
        "candle" => FireSource::new(SourceKind::Candle, it.mass_kg)
            .power_w()
            .ok(),
        "lamp" | "oil_lamp" => FireSource::new(SourceKind::OilLamp, it.mass_kg)
            .power_w()
            .ok(),
        _ => Some(0.0),
    }
}

/// A self-fuel torch as a source: burn_kg_h = mass / (burn_min / 60), material from the item (timber).
/// Missing burn time -> None (no guessing).
pub fn torch_source(it: &crate::scene::SceneItem) -> Option<FireSource> {
    let burn_min = it.burn_min.filter(|b| *b > 0.0)?;
    let mut src = FireSource::new(SourceKind::Torch, it.mass_kg);
    src.burn_kg_h = Some(it.mass_kg / (burn_min / 60.0));
    let mat = it.material.clone().unwrap_or_else(|| "timber".to_string());
    src.mat = Some([(mat, it.mass_kg)].into_iter().collect());
    src.lit = true;
    Some(src)
}

/// Rebuilds the hand-held flames: every lit item not in a bag held by someone on the arena. A missing power
/// or lumen is a gap, and that flame gives no heat or no light.
pub fn collect_held(s: &mut Scene) {
    let mut out = Vec::new();
    let mut gaps = Vec::new();
    for it in s.items.values() {
        if !it.lit() || it.in_bag() {
            continue;
        }
        let Some(h) = it.holder else { continue };
        let Some(pos) = s.pos(h) else { continue };
        let power = match held_power_w(it) {
            Some(p) => p,
            None => {
                gaps.push(it.id);
                0.0
            }
        };
        if it.lumen.is_none() && !gaps.contains(&it.id) {
            gaps.push(it.id);
        }
        out.push(HeldFlame {
            item: it.id,
            holder: h,
            pos,
            lumen: it.lumen.unwrap_or(0.0),
            power_w: power,
            reach_m: it.length_m.unwrap_or(0.3),
            closed: it.closed_light,
        });
    }
    for g in gaps {
        s.gap(LinkId::Fire, "fire.torch_rate", g.0);
    }
    s.fire.held = out;
}

/// An emitter: (id, position, radius, power, holder).
fn emitters(s: &Scene) -> Vec<(FireId, Xy, f64, f64, Option<ActorId>)> {
    let mut out = Vec::new();
    for (id, f) in &s.fire.fires {
        if f.lit() {
            out.push((*id, f.at, f.radius_m, power_of(s, *id), None));
        }
    }
    for h in &s.fire.held {
        if h.power_w > 0.0 {
            out.push((FireId::Hand(h.item), h.pos, 0.0, h.power_w, Some(h.holder)));
        }
    }
    out
}

/// Flux on an actor, kW/m2, and the nearest (strongest) fire (w2 4 `flux_at`).
pub fn flux_at(s: &Scene, a: ActorId) -> (f64, Option<FireId>) {
    flux_filtered(s, a, false)
}

fn flux_filtered(s: &Scene, a: ActorId, others_only: bool) -> (f64, Option<FireId>) {
    let Some(act) = s.actor(a) else {
        return (0.0, None);
    };
    let Some(p) = act.pos else { return (0.0, None) };
    let r_body = act.r_body();
    let mut total = 0.0;
    let mut best: Option<(f64, FireId)> = None;
    for (id, at, rad, power, holder) in emitters(s) {
        let own = holder == Some(a) || s.fire.carried.get(&id) == Some(&a);
        if others_only && own {
            continue;
        }
        let d = if holder == Some(a) {
            let reach = s
                .fire
                .held
                .iter()
                .find(|h| FireId::Hand(h.item) == id)
                .map_or(0.3, |h| h.reach_m);
            reach.max(r_body)
        } else {
            (p.dist(at) - rad).max(r_body)
        };
        let q = point_flux_kw_m2(power, d);
        total += q;
        if best.is_none_or(|(bq, bid)| q > bq || (q == bq && id < bid)) {
            best = Some((q, id));
        }
    }
    (total, best.map(|b| b.1))
}

/// Heat into a body from every emitter, W (flux x BSA x view factors x absorptivity).
pub fn heat_w(s: &Scene, a: ActorId) -> f64 {
    let Some(act) = s.actor(a) else { return 0.0 };
    let bsa = bsa_m2(act.sheet.mass_kg, act.height_m());
    radiant::heat_absorbed_w(flux_at(s, a).0, bsa)
}

/// Deterministic wound id of a burn of an actor (replaces the same wound when it deepens).
pub fn burn_wound_id(a: ActorId) -> WoundId {
    WoundId(
        we_core::rng::Stream::root(we_core::id::WorldSeed(0))
            .sub(("burn", a))
            .u64("id")
            >> 1,
    )
}

/// Burn dose step of one actor (w2 3.3 `_burn`); returns the events.
pub fn burn_step(s: &mut Scene, a: ActorId, q: f64) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let step = s.step_s;
    let moment = s.moment;
    let minute = s.minute;
    let Some(act) = s.actors.get_mut(&a) else {
        return out;
    };
    if !act.alive {
        return out;
    }
    if q <= CONTINUOUS_SAFE_KW_M2 {
        act.heat_pain = 0.0;
        return out;
    }
    let rate = math::powf(q, 4.0 / 3.0);
    let dose = s.fire.dose.entry(a).or_insert(0.0);
    *dose += rate * step;
    let t_eq = *dose / rate;
    // w2 7.10: pain as the API RP 521 pain-time ratio, not 0/1.
    act.heat_pain =
        radiant::pain_seconds(q).map_or(0.0, |tp| (t_eq / tp.max(1e-9)).clamp(0.0, 1.0));
    let degree = radiant::burn_degree(*dose).unwrap_or(0);
    let applied = s.fire.degree.get(&a).copied().unwrap_or(0);
    if degree > applied {
        s.fire.degree.insert(a, degree);
        let sev = radiant::aba_severity(degree, EXPOSED_AREA_PCT).max(1);
        let id = burn_wound_id(a);
        let mut w = Wound::new(
            id,
            Some(BodyPart::Chest),
            WoundKind::Burn,
            sev.min(5),
            we_core::time::Instant::at_minute(minute),
        );
        w.extra.insert(
            "degree".to_string(),
            we_contracts::simple::SimpleValue::int(i64::from(degree)),
        );
        act.sheet.wounds.retain(|x| x.id != id);
        act.sheet.wounds.push(w);
        out.push(SceneEvent::new(
            SceneEventKind::Burned { degree },
            Some(a),
            moment,
        ));
        if degree >= 2 {
            if let Some(e) = fear::check(s, a, &Threat::Fire { degree }, 0.0, (a, "fire", moment)) {
                out.push(e);
            }
        }
    }
    out
}

/// Steps the fires one moment (w2 3.3 fire step): fuel burns down, rain puts open flames out
/// outdoors, soaked stacks die, grass cells burn and spread. The room fire is not stepped here.
pub fn step_fires(s: &mut Scene) -> Vec<SceneEvent> {
    let dt = s.step_s;
    let moment = s.moment;
    let (rain, wind, wind_from) = match (&s.env, s.indoors) {
        (Some(e), false) => (e.rain_mm, e.wind_ms, e.wind_from.deg()),
        (Some(_), true) => (0.0, 0.0, 0.0),
        (None, _) => (0.0, 0.0, 0.0),
    };
    let mut out = Vec::new();
    let ids: Vec<FireId> = s.fire.fires.keys().copied().collect();
    for id in &ids {
        if *id == FireId::Room {
            continue;
        }
        let Some(f) = s.fire.fires.get_mut(id) else {
            continue;
        };
        match &mut f.body {
            FireBody::Source(src) => {
                if !src.lit {
                    continue;
                }
                if rain >= RAIN_OUT_MM_H {
                    src.lit = false;
                    out.push(
                        SceneEvent::new(
                            SceneEventKind::FireOut {
                                fire: *id,
                                cause: FireOutCause::OutRain,
                            },
                            None,
                            moment,
                        )
                        .on(Target::Fire(*id)),
                    );
                    continue;
                }
                if !src.can_burn() {
                    src.lit = false;
                    out.push(
                        SceneEvent::new(
                            SceneEventKind::FireOut {
                                fire: *id,
                                cause: FireOutCause::SourceOut,
                            },
                            None,
                            moment,
                        )
                        .on(Target::Fire(*id)),
                    );
                    continue;
                }
                let kg_h = src.burn_kg_h().unwrap_or(0.0);
                src.fuel_kg -= kg_h / 3600.0 * dt;
                if src.fuel_kg <= 0.0 {
                    src.fuel_kg = 0.0;
                    src.lit = false;
                    out.push(
                        SceneEvent::new(
                            SceneEventKind::FireOut {
                                fire: *id,
                                cause: FireOutCause::BurntOut,
                            },
                            None,
                            moment,
                        )
                        .on(Target::Fire(*id)),
                    );
                }
            }
            FireBody::Cell(c) => {
                if c.state != CellState::Burning {
                    continue;
                }
                c.burn_s += dt;
                if c.burn_s >= c.fuel.residence_s() * 4.0 {
                    c.state = CellState::Burnt;
                    out.push(
                        SceneEvent::new(
                            SceneEventKind::FireOut {
                                fire: *id,
                                cause: FireOutCause::BurntOut,
                            },
                            None,
                            moment,
                        )
                        .on(Target::Fire(*id)),
                    );
                }
            }
        }
    }
    // grass spread along links: the front runs at ros(wind along the link) and ignites the neighbour
    let links = s.fire.cell_links.clone();
    let mut ignite = Vec::new();
    for (a, b, bearing, dist) in links {
        for (from, to, brg) in [(a, b, bearing), (b, a, math::wrap_deg(bearing + 180.0))] {
            let burning = matches!(s.fire.fires.get(&from).map(|f| &f.body), Some(FireBody::Cell(c)) if c.state == CellState::Burning);
            let target_ok = matches!(s.fire.fires.get(&to).map(|f| &f.body), Some(FireBody::Cell(c)) if c.state == CellState::Unlit && c.moisture_pct < c.fuel.mx_pct());
            if !burning || !target_ok {
                continue;
            }
            let Some(FireBody::Cell(c)) = s.fire.fires.get(&from).map(|f| &f.body) else {
                continue;
            };
            let wind_to = math::wrap_deg(wind_from + 180.0);
            let along = math::cos(math::to_rad(brg - wind_to));
            let ros = ffuel::ros_m_s(c.fuel, c.moisture_pct, wind, along, c.sheltered);
            let fr = s.fire.front.entry((from, to)).or_insert(0.0);
            *fr += ros * dt;
            if *fr >= dist {
                ignite.push((from, to));
            }
        }
    }
    for (from, to) in ignite {
        if let Some(FireBody::Cell(c)) = s.fire.fires.get_mut(&to).map(|f| &mut f.body) {
            if c.state == CellState::Unlit {
                c.state = CellState::Burning;
                out.push(
                    SceneEvent::new(SceneEventKind::FireSpread { fire: to }, None, moment)
                        .on(Target::Fire(from)),
                );
            }
        }
    }
    out
}

/// The open flames of the moment: where each is and its luminous intensity, cd. Read from the scene itself,
/// not from `FireScene.held`: a torch that lies on the ground gives light too, and the held positions are
/// those of the last resolve. A light of unknown lumen gives none ([`collect_held`] tells the gap).
fn flames(s: &Scene) -> Vec<(Pos3, f64)> {
    let ground = |p: Xy| Pos3::new(p.x, p.y, 0.0);
    let mut out: Vec<(Pos3, f64)> = s
        .fire
        .fires
        .iter()
        .filter(|(_, f)| f.lit())
        .map(|(id, f)| {
            (
                ground(f.at),
                radiant::FLAME_LM_PER_W * power_of(s, *id) / (4.0 * math::PI),
            )
        })
        .collect();
    for it in s.items.values().filter(|i| i.lit() && !i.in_bag()) {
        let at = match it.holder {
            Some(h) => s.pos(h),
            None => it.at,
        };
        if let (Some(p), Some(lm)) = (at, it.lumen) {
            out.push((ground(p), lm / (4.0 * math::PI)));
        }
    }
    out
}

/// Light the flames of the scene give at a point, lx (inverse square, no nearer than 0.5 m); a wall between
/// the flame and the point keeps it out.
pub fn flame_lux_at(s: &Scene, at: Xy) -> f64 {
    let open: Vec<(Pos3, f64)> = flames(s)
        .into_iter()
        .filter(|(p, _)| {
            !crate::perception::barrier(s, p.xy(), at).is_some_and(|b| b.sight_blocked)
        })
        .collect();
    we_perception::senses::light::lux_at(Pos3::new(at.x, at.y, 0.0), 0.0, &open)
}

/// Light at a point of the scene, lx: that of the environment and of the flames. None = the environment is unknown.
pub fn lux_at(s: &Scene, at: Xy) -> Option<f64> {
    s.lux().map(|l| l + flame_lux_at(s, at))
}

/// First transient percept source id of the fires (one id per emission of the moment).
pub const FIRE_SRC_BASE: u32 = 2000;

/// The crackle and the smoke of the fires as percepts of everybody awake on the arena. The smell is told as
/// faint only: nobody gives a threshold for a clear one. A sleeper gets none (smoke that wakes belongs to the
/// air of rooms).
pub fn percepts(s: &mut Scene, p: &mut Percepts) {
    use crate::perception::{absorption_db_m, background_at, barrier, bearing};
    collect_held(s);
    let em = sources(s);
    let s = &*s;
    for a in s.actors.values().filter(|a| a.able()) {
        let Some(pos) = a.pos else { continue };
        for (n, e) in (0u32..).zip(&em) {
            let wall = barrier(s, e.pos, pos);
            let src = PerceptSource::Transient(FIRE_SRC_BASE + n);
            let mut tell = |level: PerceptLevel, what: &str, strength: f64| {
                let what = WhatKey::new(what).into_iter().collect();
                p.entry(a.id).or_default().push(Percept {
                    src: src.clone(),
                    level,
                    bearing: bearing(a, e.pos),
                    what,
                    traits: vec![],
                    flags: vec![],
                    strength,
                    dist_m: None,
                    place: None,
                });
            };
            if let Some(db) = e.crackle_db_1m {
                let sig = sound::level_at(
                    db,
                    pos.dist(e.pos),
                    wall.as_ref().map_or(0.0, |b| b.sound_loss_db),
                    absorption_db_m(s),
                );
                let bg = background_at(s, pos);
                let heard = sound::hear_level(sig, bg, a.hearing_loss_db, false);
                if heard != HearLevel::None && a.reach_m(Sense::Hearing) > 0.0 {
                    tell(
                        PerceptLevel::Hearing(heard),
                        "fire",
                        sound::snr(sig, bg, a.hearing_loss_db),
                    );
                }
            }
            let k = smell_strength(s, e, pos);
            if k >= 1.0
                && a.reach_m(Sense::Smell) > 0.0
                && !wall.as_ref().is_some_and(|b| b.smell_blocked)
            {
                tell(PerceptLevel::Smell(SmellLevel::Faint), "smoke", k);
            }
        }
    }
}

/// A light / sound / smell emission of a fire for perception (w2 3.3 `sources`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Emission {
    pub fire: FireId,
    pub pos: Xy,
    pub label: FireLabel,
    /// Luminous intensity, cd.
    pub light_cd: f64,
    pub size_m: f64,
    /// Crackle at 1 m, dB (wood fires, when configured).
    pub crackle_db_1m: Option<f64>,
    /// Smell: indoor mixed range, or outdoor plume burn rate (kg/s) and flame length.
    pub smell: Option<SmellOf>,
}

/// How the smoke of an emission is smelled.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmellOf {
    /// Full mixing indoors: perceived within range_m (= side sqrt 2).
    Indoor { range_m: f64 },
    /// Outdoor plume: strength S(xy) = smoke_at(...) / 35e-6.
    Plume { burn_kg_s: f64, flame_m: f64 },
}

/// The emissions of every lit fire and held flame. Calm or unknown wind outdoors -> no smell + gap.
pub fn sources(s: &mut Scene) -> Vec<Emission> {
    let crackle = s.config.crackle_db_1m;
    if crackle.is_none() && s.fire.fires.values().any(|f| f.lit() && f.wood()) {
        s.gap(LinkId::Fire, "fire.crackle_db_1m", "config");
    }
    if (s.physics().is_none() || s.air_c().is_none())
        && (!s.fire.held.is_empty() || s.fire.fires.values().any(|f| f.lit()))
    {
        // flame height and the smell of smoke need the air of the place
        s.gap(LinkId::Fire, "fire.flame_no_air", s.place);
    }
    let wind = s.env.as_ref().map(|e| (e.wind_ms, e.wind_from));
    let mut out = Vec::new();
    let mut calm = false;
    let ids: Vec<FireId> = s
        .fire
        .fires
        .iter()
        .filter(|(_, f)| f.lit())
        .map(|(id, _)| *id)
        .collect();
    for id in ids {
        let p = power_of(s, id);
        let Some(f) = s.fire.fires.get(&id) else {
            continue;
        };
        let moisture = match &f.body {
            FireBody::Source(src) => src.moisture_pct,
            FireBody::Cell(c) => c.moisture_pct,
        };
        let size = flame_size_m(s, p, 2.0 * f.radius_m);
        let smell = if s.indoors {
            Some(SmellOf::Indoor {
                range_m: s.side_m * std::f64::consts::SQRT_2,
            })
        } else {
            match wind {
                Some((w, _)) if w >= MIN_PLUME_WIND => {
                    let h = ffuel::wood_ncv_dry_j_kg(moisture).max(1.0);
                    Some(SmellOf::Plume {
                        burn_kg_s: p / h,
                        flame_m: size,
                    })
                }
                _ => {
                    calm = true;
                    None
                }
            }
        };
        out.push(Emission {
            fire: id,
            pos: f.at,
            label: f.label,
            light_cd: radiant::FLAME_LM_PER_W * p / (4.0 * math::PI),
            size_m: size,
            crackle_db_1m: if f.wood() { crackle } else { None },
            smell,
        });
    }
    for h in s.fire.held.clone() {
        let size = flame_size_m(s, h.power_w, 0.0).max(h.reach_m);
        let smell = if h.closed {
            None
        } else if s.indoors {
            Some(SmellOf::Indoor {
                range_m: s.side_m * std::f64::consts::SQRT_2,
            })
        } else {
            match wind {
                Some((w, _)) if w >= MIN_PLUME_WIND => Some(SmellOf::Plume {
                    burn_kg_s: h.power_w / ffuel::wood_ncv_dry_j_kg(0.0),
                    flame_m: size,
                }),
                _ => {
                    calm = h.power_w > 0.0 || calm;
                    None
                }
            }
        };
        let label = s.items.get(&h.item).map_or(FireLabel::Torch, held_label);
        out.push(Emission {
            fire: FireId::Hand(h.item),
            pos: h.pos,
            label,
            light_cd: h.lumen / (4.0 * math::PI),
            size_m: size,
            crackle_db_1m: None,
            smell,
        });
    }
    if calm {
        s.gap(
            LinkId::Fire,
            "fire.smell_calm",
            "wind below 1 m/s or unknown",
        );
    }
    out
}

/// Smell strength of an emission at a point: S = C / 35e-6 (outdoor plume) or 1 inside the indoor range.
pub fn smell_strength(s: &Scene, e: &Emission, at: Xy) -> f64 {
    match &e.smell {
        None => 0.0,
        Some(SmellOf::Indoor { range_m }) => {
            if e.pos.dist(at) <= *range_m {
                1.0
            } else {
                0.0
            }
        }
        Some(SmellOf::Plume { burn_kg_s, flame_m }) => {
            let (Some(env), Some(air_bar)) = (&s.env, s.air_bar) else {
                return 0.0;
            };
            let pl = Plume::of_burn((e.pos.x, e.pos.y), *burn_kg_s, *flame_m);
            smoke::smoke_at(
                &[pl],
                (at.x, at.y),
                env.wind_ms,
                env.wind_from.deg(),
                env.air_c,
                1000.0 * air_bar,
            )
            .g_m3
                / SMOKE_SMELL_G_M3
        }
    }
}

/// Exposure of every actor this moment: flux, heat into the body, burns (w2 3.3; w2 7.15: every body,
/// beasts included).
pub fn exposure(s: &mut Scene) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let ids: Vec<ActorId> = s.actors.keys().copied().collect();
    for a in ids {
        let on = s.pos(a).is_some();
        if !on {
            if s.fire.heated.remove(&a) {
                if let Some(x) = s.actor_mut(a) {
                    x.extra_heat_w = 0.0;
                    x.heat_pain = 0.0;
                }
            }
            continue;
        }
        let (q, nearest) = flux_at(s, a);
        s.fire.flux.insert(a, (q, nearest));
        let hw = heat_w(s, a);
        if let Some(x) = s.actor_mut(a) {
            x.extra_heat_w = hw;
        }
        if hw > 0.0 {
            s.fire.heated.insert(a);
        } else {
            s.fire.heated.remove(&a);
        }
        out.extend(burn_step(s, a, q));
    }
    out
}

/// Offer of "step away": able, a known walk speed above 0 (a leg that carries nobody takes no step) and
/// the flux of others' fires above the continuous-safe level.
fn offer_step_away(s: &Scene, a: ActorId) -> Vec<Target> {
    let able = s
        .actor(a)
        .is_some_and(|x| x.able() && x.walk_ms.is_some_and(|v| v > 0.0));
    if able && flux_filtered(s, a, true).0 > CONTINUOUS_SAFE_KW_M2 {
        vec![Target::None]
    } else {
        vec![]
    }
}

/// Step away from the nearest fire by one walk step along the ray fire -> actor (+x when on it).
fn apply_step_away(s: &mut Scene, a: ActorId, _i: &Intent) -> ActionResult {
    let (_, nearest) = flux_filtered(s, a, true);
    let Some(fid) = nearest else {
        return ActionResult::refused(PortFail::NoFire);
    };
    let Some(me) = s.actor(a).cloned() else {
        return ActionResult::refused(PortFail::NoBody);
    };
    let (Some(p), Some(v)) = (me.pos, me.walk_ms) else {
        return ActionResult::refused(PortFail::NoBody);
    };
    let at = emitters(s)
        .into_iter()
        .find(|e| e.0 == fid)
        .map_or(p, |e| e.1);
    let np = geom::away(p, at, v * s.step_s);
    s.set_pos(a, np);
    let moved = s.pos(a).is_some_and(|q| q.dist(p) > 1e-9);
    ActionResult {
        done: moved,
        feel: Some(if moved { Feel::Done } else { Feel::Refused }),
        target: Target::Fire(fid),
        ..Default::default()
    }
}

/// Port fire.warm: walk toward the distance where the flux equals the safe level, then sit.
fn port_warm(s: &mut Scene, a: ActorId, call: &PortCall) -> PortReply {
    if call.primitive == Primitive::Stop {
        return PortReply::done();
    }
    let fid = call.patient.fire().or_else(|| flux_at(s, a).1);
    let Some(fid) = fid else {
        return PortReply::fail(PortFail::NoFire);
    };
    let p_fire = power_of(s, fid);
    if p_fire <= 0.0 {
        return PortReply::fail(PortFail::NoFire);
    }
    let Some(f) = s.fire.fires.get(&fid).cloned() else {
        return PortReply::fail(PortFail::NoFire);
    };
    let Some(me) = s.actor(a).cloned() else {
        return PortReply::fail(PortFail::NoBody);
    };
    let (Some(p), Some(v)) = (me.pos, me.walk_ms) else {
        return PortReply::fail(PortFail::NoBody);
    };
    // d* = sqrt(flux(P, 1 m) / 1.58) + r_fire, at least r_fire + r_body
    let d_star = (math::sqrt(point_flux_kw_m2(p_fire, 1.0) / CONTINUOUS_SAFE_KW_M2) + f.radius_m)
        .max(f.radius_m + me.r_body());
    let d = p.dist(f.at);
    let goal = if d > d_star {
        geom::toward(p, f.at, d - d_star)
    } else {
        geom::away(p, f.at, d_star - d)
    };
    let np = geom::toward(p, goal, v * s.step_s);
    s.set_pos(a, np);
    if let Some(x) = s.actor_mut(a) {
        x.posture = Posture::Sit;
    }
    PortReply::ok()
        .with("dist_m", np.dist(f.at))
        .with("goal_m", d_star)
}

/// Port fire.light: ok while a lit item is in hand.
fn port_light(s: &mut Scene, a: ActorId, _c: &PortCall) -> PortReply {
    let lit = s
        .held_items(a)
        .iter()
        .any(|i| s.items.get(i).is_some_and(|x| x.lit()));
    if lit {
        PortReply::ok()
    } else {
        PortReply::fail(PortFail::NoLight)
    }
}

/// The fire link.
pub struct FireLink;

impl Link for FireLink {
    fn id(&self) -> LinkId {
        LinkId::Fire
    }
    fn scene_start(&self, s: &mut Scene, _w: &mut LinkWorld<'_>) -> LinkResult<()> {
        s.fire = FireScene::default();
        s.fire.fire_ok = match s.o2_bar {
            Some(o2) => o2 >= acts::FIRE_MIN_O2_BAR,
            None => {
                s.gap(LinkId::Fire, "fire.o2", "unknown O2: open flame allowed");
                true
            }
        };
        collect_held(s);
        Ok(())
    }
    fn resolve(&self, s: &mut Scene, _moves: &Moves) -> LinkResult<Vec<SceneEvent>> {
        collect_held(s);
        let mut out = exposure(s);
        out.extend(step_fires(s));
        s.fire.fanned.clear();
        Ok(out)
    }
    fn actions(&self) -> Vec<ActionDecl> {
        vec![ActionDecl {
            id: ActionId::FireStepAway,
            offer: Some(offer_step_away),
            apply: apply_step_away,
            hidden: false,
        }]
    }
    fn ports(&self) -> Vec<(PortId, PortFn)> {
        vec![
            (PortId::FireWarm, port_warm as PortFn),
            (PortId::FireLight, port_light as PortFn),
        ]
    }
}
