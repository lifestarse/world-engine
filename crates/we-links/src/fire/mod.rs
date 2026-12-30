//! The fire system (w2 3.3, link_fire): the scene fire store, place fires, hand-held flames, flux per
//! body, burn dose, the fire step, and the light / sound / smoke sources for perception.
//! Fire as actions, the room fire, CO and the grass grid are in `acts`.

pub mod acts;

use crate::error::LinkResult;
use crate::fear::Threat;
use crate::geom;
use crate::ids::{ActionId, FireId, LinkId, PortFail, Target};
use crate::registry::{ActionDecl, Link, LinkWorld};
use crate::scene::{
    ActionResult, FireOutCause, Intent, Moves, Percepts, Scene, SceneEvent, SceneEventKind,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::body::Wound;
use we_contracts::effect::{Effect, WoundSpec};
use we_contracts::keys::{ItemId, WoundId};
use we_contracts::perception::{Percept, PerceptSource, Pos3, WhatKey};
use we_contracts::scales::{BodyPart, Feel, HearLevel, PerceptLevel, Sense, SmellLevel, WoundKind};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::math;
use we_environ::fire::fuel::{self as ffuel};
use we_environ::fire::radiant;
use we_environ::fire::smoke::{self, Plume};
use we_environ::fire::sources::{flame_height_m, FireSource, SourceKind, Stack};
use we_environ::fire::wild::{CellFireState, FireCell, FireEnv, FireLink as CellLink, WildFire};
use we_environ::fire::{hearths, FireCellId, FireEventKind, FireTarget};
use we_perception::senses::sound;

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
/// \[NEW\] The fire of the place in the world (`WorldState::fires`): the scene looks at it (`refresh`) and tells the host
/// what is done to it (`FireChange`). Its laws run in the world.
pub const STACK: FireId = FireId::World(0);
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
            FireBody::Cell(c) => c.state == CellFireState::Burning,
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

/// \[NEW\] What a moment did to the fire of the place in the world, for the host, in the order it was done.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FireChange {
    /// This thing is fuel in it now; a new fire stands at `at`.
    Fuel { item: ItemId, by: ActorId, at: Xy },
    /// A flame was held to it and it took.
    Lit { by: ActorId },
    /// Its flames are out.
    Out,
}

/// The scene fire store (w2 2.6, merged link_fire + link_fire_acts).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FireScene {
    #[serde(with = "we_contracts::validate::pairs")]
    pub fires: BTreeMap<FireId, PlaceFire>,
    /// Links of the grass grid (`WildFire::links`).
    #[serde(with = "we_contracts::validate::pairs")]
    pub cell_links: BTreeMap<FireCellId, Vec<CellLink>>,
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
    /// Last flux per actor (kW/m2) and the nearest fire.
    #[serde(with = "we_contracts::validate::pairs")]
    pub flux: BTreeMap<ActorId, (f64, Option<FireId>)>,
    /// Smoke concentration in the scene room of the last fire step, g/m3 (0 = clear air): caps
    /// sight in the perception pass (w2 3.8).
    #[serde(default)]
    pub smoke_g_m3: f64,
    /// \[NEW\] What was done to the fire of the place (`STACK`) and the world does not know yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<FireChange>,
    /// \[NEW\] The rooms that burn by what happened here and that the world does not know of yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub burnt: Vec<we_sim::hazards::RoomBurn>,
    /// \[NEW\] The fire of the place went out in the world since the last moment.
    #[serde(default)]
    pub stack_out: bool,
}

impl Default for FireScene {
    fn default() -> Self {
        FireScene {
            fires: BTreeMap::new(),
            cell_links: BTreeMap::new(),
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
            flux: BTreeMap::new(),
            smoke_g_m3: 0.0,
            changes: Vec::new(),
            burnt: Vec::new(),
            stack_out: false,
        }
    }
}

impl FireScene {
    pub fn next_n(&mut self) -> u32 {
        self.n += 1;
        self.n
    }
}

/// \[NEW\] Takes the fire of the place over from the world as it burns now. The host calls it before a moment that is due,
/// after it has taken the changes.
pub fn refresh(s: &mut Scene, st: &we_sim::WorldState) {
    if !s.fire.changes.is_empty() {
        return;
    }
    let old = s.fire.fires.remove(&STACK);
    let was_lit = old.as_ref().is_some_and(PlaceFire::lit);
    if let Some(f) = we_sim::fires::fire_at(st, s.place) {
        let (x, y) = if f.hearth.is_some() {
            hearths::HEARTH_AT
        } else {
            hearths::CAMP_AT
        };
        let at = f.pos.or(old.map(|o| o.at));
        let at = at.unwrap_or(Xy::new(x * s.side_m, y * s.side_m));
        let mut src = FireSource::new(SourceKind::Campfire, f.fuel.dry_kg());
        src.moisture_pct = 100.0 * f.fuel.moisture();
        src.stack = Some(Stack {
            log_d_m: f.fuel.shape.thick_m,
            ..DEFAULT_STACK
        });
        // Not known before it has burnt for a piece of its time: then the stack says it.
        src.power_w = Some(f.watts).filter(|w| *w > 0.0);
        src.lit = f.lit();
        let label = if f.hearth.is_some() {
            FireLabel::Hearth
        } else {
            FireLabel::Campfire
        };
        let row = PlaceFire {
            body: FireBody::Source(src),
            at,
            label,
            radius_m: 0.0,
        };
        s.fire.fires.insert(STACK, row);
    }
    let burns = s.fire.fires.get(&STACK).is_some_and(PlaceFire::lit);
    s.fire.stack_out |= was_lit && !burns;
}

/// The wind over the ground of the scene, m/s; none in a room.
fn wind_ms(s: &Scene) -> f64 {
    s.env
        .as_ref()
        .filter(|_| !s.indoors)
        .map_or(0.0, |e| e.wind_ms)
}

/// The cell of a fire of the grass grid.
pub(crate) fn cell_of(i: u16, j: u16) -> FireCellId {
    FireCellId(u32::from(i) << 16 | u32::from(j))
}

fn fire_of(cell: FireCellId) -> FireId {
    FireId::Grass((cell.0 >> 16) as u16, cell.0 as u16)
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

/// Power of a scene fire, W (0 unlit or unknown).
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
        FireBody::Cell(c) => WildFire::cell_power_w(c, wind_ms(s)),
    };
    p.max(0.0)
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

/// Deterministic id of the burn an actor gets in a scene (a deeper one replaces it, on the sheet and in the body).
pub fn burn_wound_id(s: &Scene, a: ActorId) -> WoundId {
    WoundId(
        we_core::rng::Stream::root(we_core::id::WorldSeed(0))
            .sub(("burn", s.key.as_str(), a))
            .u64("id")
            >> 1,
    )
}

/// Burn dose step of one actor (w2 3.3 `_burn`); returns the events. The burn goes to the body as an effect; the sheet
/// has it at once.
pub fn burn_step(s: &mut Scene, a: ActorId, q: f64) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let step = s.step_s;
    let moment = s.moment;
    let minute = s.minute;
    let id = burn_wound_id(s, a);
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
        s.effects.push(Effect::Wound {
            who: a,
            wound: WoundSpec {
                id: Some(id),
                part: Some(BodyPart::Chest),
                kind: WoundKind::Burn,
                severity: sev.min(5),
                bleed_ml_min: 0.0,
                dirty_water: false,
            },
        });
        out.push(SceneEvent::new(
            SceneEventKind::Burned { degree },
            Some(a),
            moment,
        ));
        if degree >= 2 {
            let fire = Threat::Fire { degree };
            if let Some(e) = crate::body::threaten(s, a, &fire, (a, "fire", moment)) {
                out.push(e);
            }
        }
    }
    out
}

/// Steps the fires one moment (w2 3.3 fire step): fuel burns down, rain puts open flames out
/// outdoors, soaked stacks die, the grass burns by its own laws (`WildFire::step`). The room fire and the fire of the
/// place, which burns in the world, are not stepped here.
pub fn step_fires(s: &mut Scene) -> Vec<SceneEvent> {
    let dt = s.step_s;
    let moment = s.moment;
    let env = match (&s.env, s.indoors) {
        (Some(e), false) => FireEnv {
            wind_ms: e.wind_ms,
            wind_from_deg: e.wind_from.deg(),
            rain_mm_h: e.rain_mm,
            air_c: e.air_c,
        },
        _ => FireEnv::calm(s.air_c().unwrap_or(0.0)),
    };
    let out_ev = |fire: FireId, cause: FireOutCause| {
        SceneEvent::new(SceneEventKind::FireOut { fire, cause }, None, moment)
            .on(Target::Fire(fire))
    };
    let mut out = Vec::new();
    if std::mem::take(&mut s.fire.stack_out) {
        out.push(out_ev(STACK, FireOutCause::BurntOut));
    }
    for (id, f) in s.fire.fires.iter_mut() {
        let FireBody::Source(src) = &mut f.body else {
            continue;
        };
        if matches!(*id, FireId::Room | STACK) || !src.lit {
            continue;
        }
        if env.rain_mm_h >= RAIN_OUT_MM_H {
            src.lit = false;
            out.push(out_ev(*id, FireOutCause::OutRain));
            continue;
        }
        if !src.can_burn() {
            src.lit = false;
            out.push(out_ev(*id, FireOutCause::SourceOut));
            continue;
        }
        let kg_h = src.burn_kg_h().unwrap_or(0.0);
        src.fuel_kg -= kg_h / 3600.0 * dt;
        if src.fuel_kg <= 0.0 {
            src.fuel_kg = 0.0;
            src.lit = false;
            out.push(out_ev(*id, FireOutCause::BurntOut));
        }
    }
    out.extend(step_cells(s, &env));
    out
}

/// The grass grid of the scene burns, spreads and gets wet as any wildfire does.
fn step_cells(s: &mut Scene, env: &FireEnv) -> Vec<SceneEvent> {
    let mut wild = WildFire {
        links: std::mem::take(&mut s.fire.cell_links),
        ..WildFire::new()
    };
    for (id, f) in &s.fire.fires {
        if let (FireId::Grass(i, j), FireBody::Cell(c)) = (id, &f.body) {
            wild.cells.insert(cell_of(*i, *j), c.clone());
        }
    }
    let stepped = if wild.cells.is_empty() {
        Ok(Vec::new())
    } else {
        wild.step(s.step_s, env)
    };
    for (id, c) in wild.cells {
        if let Some(f) = s.fire.fires.get_mut(&fire_of(id)) {
            f.body = FireBody::Cell(c);
        }
    }
    s.fire.cell_links = wild.links;
    let told = match stepped {
        Ok(rows) => rows,
        Err(e) => {
            s.gap(LinkId::Fire, "fire.cells", e.to_string());
            return Vec::new();
        }
    };
    let tell = |e: we_environ::fire::FireEvent| {
        let FireTarget::Cell(cell) = e.target else {
            return None;
        };
        let fire = fire_of(cell);
        let kind = match e.kind {
            FireEventKind::BurntOut => SceneEventKind::FireOut {
                fire,
                cause: FireOutCause::BurntOut,
            },
            FireEventKind::OutRain => SceneEventKind::FireOut {
                fire,
                cause: FireOutCause::OutRain,
            },
            FireEventKind::Spread => SceneEventKind::FireSpread { fire },
            _ => return None,
        };
        Some(SceneEvent::new(kind, None, s.moment).on(Target::Fire(fire)))
    };
    told.into_iter().filter_map(tell).collect()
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

/// The fire link.
pub struct FireLink;

impl Link for FireLink {
    fn id(&self) -> LinkId {
        LinkId::Fire
    }
    fn scene_start(&self, s: &mut Scene, _w: &mut LinkWorld<'_>) -> LinkResult<()> {
        s.fire = FireScene::default();
        s.fire.fire_ok = match (s.o2_bar, s.air_bar) {
            (Some(o2), Some(whole)) => we_core::air::open_fire_lives(o2, whole),
            _ => {
                s.gap(LinkId::Fire, "fire.o2", "unknown air: open flame allowed");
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
}
