//! Fire as actions (w2 3.4, link_fire_acts + fire_acts_scene + fire_acts_grass): place fires from the
//! world, the building / room fire and its CO dose, kindle, feed, set fire, torch, quench, flee, the
//! grass grid and the heating ports.

use super::{power_of, CellState, FireBody, FireCell, FireLabel, PlaceFire, CONTINUOUS_SAFE_KW_M2, DEFAULT_STACK, HEARTH_LOAD_KG};
use crate::error::LinkResult;
use crate::geom;
use crate::ids::{ActionId, FireId, LinkId, PortFail, PortId, Target};
use crate::registry::{ActionDecl, Link, LinkWorld, PortCall, PortFn, PortReply, Primitive};
use crate::scene::{ActionResult, FireLine, FireOutCause, Intent, Moves, Scene, SceneEvent, SceneEventKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::keys::{ItemId, PlaceId};
use we_contracts::scales::{Feel, ItemState, PlaceKind, Posture};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::math;
use we_core::scale::SkillId;
use we_environ::fire::compartment::{self as comp, BuildingFire, RoomPhase};
use we_environ::fire::fuel::{self as ffuel, Fuel};
use we_environ::fire::hearths::{self, FireNeeds, PlaceFireRole};
use we_environ::fire::kindle as fkindle;
use we_environ::fire::smoke;
use we_environ::fire::sources::{FireSource, SourceKind};
use we_environ::fire::RoomId;

/// Minimum O2 partial pressure for an open flame, bar (polity_base FIRE_MIN_O2_BAR).
pub const FIRE_MIN_O2_BAR: f64 = 0.10;
/// Meal window half-width, min (schedule MEAL_MIN).
pub const MEAL_MIN: f64 = 60.0;
/// Meal times of the free schedule, local min (WAKE_FREE, LUNCH_FREE, SUPPER_FREE) // [unverified]
pub const MEALS_MIN: [f64; 3] = [7.0 * 60.0, 13.0 * 60.0, 19.0 * 60.0];
/// Heating base temperature, C (CIBSE TM41).
pub const HEATING_BASE_C: f64 = 15.5;
/// Civil twilight, deg (Astronomical Almanac).
pub const CIVIL_TWILIGHT_DEG: f64 = hearths::CIVIL_TWILIGHT_DEG;
/// Reheat goal of warmed food, C (REHEAT_C).
pub const REHEAT_C: f64 = 74.0;
/// Default craft skill when the sheet has none // [unverified]
pub const KINDLE_SKILL_DEFAULT: u32 = 25;
/// Candle mass, kg (catalogue) // [unverified]
pub const CANDLE_KG: f64 = 0.1;
/// Lamp burn time of a fill, min (catalogue) // [unverified]
pub const LAMP_BURN_MIN: f64 = 600.0;
/// Pot area for heating, m2 (a 20 cm pot) // [unverified]
pub const POT_AREA_M2: f64 = 0.0314;
/// Specific heat of water / ice, J/kgK, and latent heats (fuel tables).
pub const WATER_C: f64 = ffuel::WATER_C_J_KG_K;
pub const ICE_C: f64 = ffuel::ICE_C_J_KG_K;
pub const L_FUSION: f64 = ffuel::L_FUSION_J_KG;
pub const L_VAP: f64 = ffuel::WATER_LV_J_KG;

/// The building fire of the scene (fire_spread): rooms, the scene room and the place of each room.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoomFire {
    pub building: BuildingFire,
    pub here: RoomId,
    pub rooms: BTreeMap<PlaceId, RoomId>,
    /// The ignition of `here` was already reported by the action that lit it (`apply_set`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lit_told: bool,
}

impl RoomFire {
    pub fn here_phase(&self) -> RoomPhase {
        self.building.rooms.get(&self.here).map_or(RoomPhase::Unlit, |r| r.phase)
    }
    pub fn any_burning(&self) -> bool {
        self.building.rooms.values().any(|r| r.phase.burning())
    }
    pub fn released(&self) -> bool {
        self.building.rooms.values().any(|r| r.e_rel_j > 0.0)
    }
}

/// Mixture moisture by mass: 100 x sum(share x kg) / sum(kg) (water per dry kg, %).
pub fn wood_moisture_pct(parts: &[(f64, f64)]) -> f64 {
    let kg: f64 = parts.iter().map(|p| p.1.max(0.0)).sum();
    if kg <= 0.0 {
        return 0.0;
    }
    100.0 * parts.iter().map(|(w, k)| w.max(0.0) * k.max(0.0)).sum::<f64>() / kg
}

/// Cooling power of water thrown on a fire, W: kg (c (T_boil - T) + L) / dt, with the boiling point
/// at 100 C (sea-level air).
pub fn water_cooling_w(kg: f64, dt: f64, t_c: f64) -> f64 {
    water_cooling_at_w(kg, dt, t_c, 100.0)
}

/// Cooling power of water thrown on a fire, W, boiling at 'boil_c': kg (c (T_boil - T) + L) / dt.
pub fn water_cooling_at_w(kg: f64, dt: f64, t_c: f64, boil_c: f64) -> f64 {
    if dt <= 0.0 {
        return 0.0;
    }
    kg.max(0.0) * (WATER_C * (boil_c - t_c).max(0.0) + L_VAP) / dt
}

/// Boiling point of water at the scene's air pressure, C (Clausius-Clapeyron, we-planet
/// `boiling_k`); unknown pressure: 100 C with the gap `fire.no_air_pressure`.
pub fn boil_c(s: &mut Scene) -> f64 {
    match s.air_bar.filter(|p| p.is_finite() && *p > 0.0) {
        Some(p) => we_planet::atmosphere::boiling_k(p) - 273.15,
        None => {
            s.gap(LinkId::FireActs, "fire.no_air_pressure", s.place);
            100.0
        }
    }
}

/// \[NEW\] Water a burning fuel bed needs to be drowned, kg per m2 of bed (about a 5 mm layer:
/// the char and the gaps of the stack soak before the surface stays wet) // [unverified]
pub const DROWN_KG_M2: f64 = 5.0;
/// \[NEW\] Time the water must hold a large source below pyrolysis, s: water that only matches
/// the flame for one short moment leaves glowing embers that rekindle within about a minute
/// // [unverified]
pub const QUENCH_HOLD_S: f64 = 60.0;

/// \[NEW\] Area of the fuel bed of a source, m2. A campfire stack: the dry fuel over the stack's
/// bulk density (wood density CRIB_RHO x solid share d / (d + gap)) and height; any other source
/// (burning thing, explicit power): its radius floored at 0.3 m.
pub fn source_area_m2(f: &PlaceFire) -> f64 {
    match &f.body {
        FireBody::Cell(c) => c.area_m2,
        FireBody::Source(src) => match src.stack {
            Some(st) if src.kind == SourceKind::Campfire && st.stack_h_m > 0.0 && st.log_d_m > 0.0 => {
                let solid = st.log_d_m / (st.log_d_m + st.gap_m.max(0.0));
                let bulk = we_environ::fire::sources::CRIB_RHO * solid;
                (src.fuel_kg.max(0.0) / (bulk * st.stack_h_m)).max(math::PI * math::powi(f.radius_m, 2))
            }
            _ => math::PI * math::powi(f.radius_m.max(0.3), 2),
        },
    }
}

/// Open flame possible and the actor able.
pub fn can_fire(s: &Scene, a: ActorId) -> bool {
    s.fire.fire_ok && s.actor(a).is_some_and(|x| x.able())
}

/// Reach to a fire edge: fist reach + body radius.
pub fn reach_m(s: &Scene, a: ActorId) -> f64 {
    geom::FIST_REACH_M + s.actor(a).map_or(0.2, |x| x.r_body())
}

fn in_reach(s: &Scene, a: ActorId, f: &PlaceFire) -> bool {
    s.pos(a).is_some_and(|p| p.dist(f.at) - f.radius_m <= reach_m(s, a))
}

/// A flame at hand: a lit item in a hand or a lit fire in reach.
pub fn flame_at_hand(s: &Scene, a: ActorId) -> bool {
    s.held_items(a).iter().any(|i| s.items.get(i).is_some_and(|x| x.lit() && !x.closed_light)) || s.fire.fires.values().any(|f| f.lit() && in_reach(s, a, f))
}

fn wood_held(s: &Scene, a: ActorId) -> Vec<ItemId> {
    s.held_items(a).into_iter().filter(|i| s.items.get(i).is_some_and(|x| x.firewood)).collect()
}

fn fuelable(id: &FireId) -> bool {
    matches!(id, FireId::World(_) | FireId::Kindled(_))
}

pub fn new_source(kind: SourceKind, fuel_kg: f64, moisture: f64, lit: bool) -> FireSource {
    let mut src = FireSource::new(kind, fuel_kg);
    src.moisture_pct = moisture;
    if kind == SourceKind::Campfire {
        src.stack = Some(DEFAULT_STACK);
    }
    src.lit = lit;
    src
}

/// Tinder moisture at the scene: fine_moisture_pct(air, rh, precipitating, indoors); None without data.
pub fn tinder_moisture(s: &Scene) -> Option<f64> {
    let e = s.env.as_ref()?;
    ffuel::fine_moisture_pct(e.air_c, e.humidity, e.rain_mm > 0.0 || e.snow_mm > 0.0, s.indoors)
}

// ------------------------------------------------------------------ scene start: place fires

/// Place fires of the world (w2 3.4 step 1): hearth role, cook, cold, dark, awake -> derive.
pub fn place_fires_from_world(s: &mut Scene) {
    let kind = s.place_kind;
    let outdoor = !s.indoors;
    let is_room = matches!(kind, Some(PlaceKind::Room) | Some(PlaceKind::Hall));
    let is_kitchen = s.place_tags.contains("kitchen");
    let role = hearths::room_role(outdoor, s.in_transit, is_room, is_kitchen, s.dwelling_kitchen);
    let cook = s.local_min.is_some_and(|m| MEALS_MIN.iter().any(|t| (m - t).abs() <= MEAL_MIN));
    let t_out = s.outside.as_ref().or(s.env.as_ref()).map(|e| e.air_c);
    let Some(t_out) = t_out else {
        if role.is_some() {
            s.gap(LinkId::FireActs, "fire.hearth_air", "no outdoor air temperature");
        }
        return;
    };
    let env = s.outside.as_ref().or(s.env.as_ref());
    let dark = match env.and_then(|e| e.sun_elev_deg) {
        Some(el) => el < CIVIL_TWILIGHT_DEG,
        None => !env.is_some_and(|e| e.is_day),
    };
    let awake = s.actors.values().any(|a| a.alive && !a.asleep);
    let mut needs = FireNeeds::of(cook, t_out, if dark { -90.0 } else { 90.0 }, awake);
    needs.dark = dark;
    if s.tech == we_contracts::genesis::TechTier::Modern && matches!(role, Some(hearths::FireRole::Kitchen) | Some(hearths::FireRole::RoomHearth)) {
        s.gap(LinkId::FireActs, "fire.gas_burner", "modern hearth not modelled");
    }
    for pf in hearths::derive(role, s.tech, needs, s.fire.fire_ok) {
        let (fuel, label) = match pf.role {
            PlaceFireRole::Camp => (HEARTH_LOAD_KG, FireLabel::Campfire),
            PlaceFireRole::Hearth(_) => (HEARTH_LOAD_KG, FireLabel::Hearth),
            PlaceFireRole::Light(_) => match pf.kind {
                SourceKind::Candle => (CANDLE_KG, FireLabel::Candle),
                // lamp oil = 5.46 g/h x burn time (QUT 7780)
                _ => (we_environ::fire::sources::OIL_LAMP_BURN_G_H / 1000.0 * LAMP_BURN_MIN / 60.0, FireLabel::Lamp),
            },
        };
        let n = s.fire.next_n();
        let at = Xy::new(pf.at.0.clamp(0.0, 1.0) * s.side_m, pf.at.1.clamp(0.0, 1.0) * s.side_m);
        let moisture = if pf.kind == SourceKind::Campfire { hearths::FIREWOOD_MC_PCT } else { 0.0 };
        s.fire.fires.insert(FireId::World(n), PlaceFire { body: FireBody::Source(new_source(pf.kind, fuel, moisture, pf.lit)), at, label, radius_m: 0.0 });
    }
}

/// The building of the scene place (w2 3.4 step 2): this room plus siblings with a known area.
pub fn build_room_fire(s: &mut Scene) {
    let Some(kind) = s.place_kind else { return };
    let Some(use_) = comp::use_of_place(kind) else { return };
    let h = comp::CEILING_PER_STATURE * crate::geom::DEFAULT_HEIGHT_M;
    let mut b = BuildingFire::new();
    let here = RoomId(0);
    if b.add_room(here, s.side_m * s.side_m, h, use_).is_err() {
        s.gap(LinkId::FireActs, "fire.room", "scene room refused");
        return;
    }
    let mut rooms = BTreeMap::new();
    rooms.insert(s.place, here);
    let sibs = s.siblings.clone();
    for (i, (pid, k, area, open)) in sibs.into_iter().enumerate() {
        let Some(u) = comp::use_of_place(k) else { continue };
        let Some(area) = area else {
            s.gap(LinkId::FireActs, "fire.sibling_area", pid.0);
            continue;
        };
        let rid = RoomId(i as u32 + 1);
        if b.add_room(rid, area, h, u).is_ok() && b.join(here, rid, we_contracts::scales::LinkKind::Door, Some(open)).is_ok() {
            rooms.insert(pid, rid);
        }
    }
    s.fire.room = Some(RoomFire { building: b, here, rooms, lit_told: false });
}

/// Ignites the room of the scene place; true if it caught.
pub fn ignite_room(s: &mut Scene, at: Option<Xy>) -> bool {
    let Some(rf) = s.fire.room.as_mut() else { return false };
    let here = rf.here;
    let ok = rf.building.ignite(here).unwrap_or(false);
    if ok {
        s.fire.ign_at = at.or(s.fire.ign_at);
    }
    ok
}

/// Lays grass / fuel cells over an area (hazard fires outdoors, the set-fire grass grid).
pub fn add_cells(s: &mut Scene, fuel: Fuel, moisture: f64, area_m2: f64, burning_at: Option<Xy>) {
    let reach = geom::FIST_REACH_M + geom::body_radius_m(geom::DEFAULT_HEIGHT_M);
    let edge = math::sqrt(math::PI * reach * reach);
    let side = area_m2.max(1.0).sqrt().min(s.side_m.max(1.0));
    let n = (side / edge).ceil().max(1.0) as u16;
    let step = side / f64::from(n);
    let sheltered = s.indoors;
    let label = if fuel == Fuel::Grass { FireLabel::BurningGrass } else { FireLabel::RoomFire };
    for i in 0..n {
        for j in 0..n {
            let c = Xy::new((f64::from(i) + 0.5) * step, (f64::from(j) + 0.5) * step);
            let under = burning_at.is_some_and(|p| (p.x - c.x).abs() <= step / 2.0 + 1e-9 && (p.y - c.y).abs() <= step / 2.0 + 1e-9);
            let burning = under && moisture < fuel.mx_pct();
            let cell = FireCell { fuel, moisture_pct: moisture, area_m2: step * step, sheltered, state: if burning { CellState::Burning } else { CellState::Unlit }, burn_s: 0.0 };
            s.fire.fires.insert(FireId::Grass(i, j), PlaceFire { body: FireBody::Cell(cell), at: c, label, radius_m: math::sqrt(step * step / math::PI) });
            if i + 1 < n {
                s.fire.cell_links.push((FireId::Grass(i, j), FireId::Grass(i + 1, j), 90.0, step));
            }
            if j + 1 < n {
                s.fire.cell_links.push((FireId::Grass(i, j), FireId::Grass(i, j + 1), 0.0, step));
            }
        }
    }
    if burning_at.is_none() {
        // a hazard fire: the cell nearest the arena centre burns
        let mid = (n / 2, n / 2);
        if let Some(PlaceFire { body: FireBody::Cell(c), .. }) = s.fire.fires.get_mut(&FireId::Grass(mid.0, mid.1)) {
            if c.moisture_pct < c.fuel.mx_pct() {
                c.state = CellState::Burning;
            }
        }
    }
}

/// Hazard fires of the world at the scene place (w2 3.4 step 3).
pub fn hazard_fires(s: &mut Scene, w: &LinkWorld<'_>) {
    if !s.fire.fire_ok {
        return;
    }
    let Some(site) = s.site else { return };
    let Some(st) = w.state.sites.get(site) else { return };
    // The hazards link starts after this one, so `hazards::window` has no ledger offset yet: the
    // start is converted here.
    let at = st.ledger_minute(w.state.epoch, s.start);
    // A fire that has burnt out before the scene starts is not lit again (not listed).
    let fires = crate::hazards::place_fires(w, site, at);
    let Some(bp) = fires.get(&s.place) else { return };
    if s.fire.room.is_some() && s.indoors {
        ignite_room(s, None);
    } else {
        let area = bp.area_m2.unwrap_or(s.side_m * s.side_m);
        add_cells(s, bp.fuel, bp.moisture_pct, area, None);
    }
}

// ------------------------------------------------------------------ resolve

/// Carried fires follow their person; burning clothes run down (w2 3.4 resolve 1-2).
fn follow_and_aflame(s: &mut Scene) -> Vec<SceneEvent> {
    let dt = s.step_s;
    let moment = s.moment;
    let carried: Vec<(FireId, ActorId)> = s.fire.carried.iter().map(|(f, a)| (*f, *a)).collect();
    for (f, a) in &carried {
        if let Some(p) = s.pos(*a) {
            if let Some(pf) = s.fire.fires.get_mut(f) {
                pf.at = p;
            }
        }
    }
    let mut out = Vec::new();
    let ids: Vec<ActorId> = s.fire.aflame.keys().copied().collect();
    for a in ids {
        let Some(af) = s.fire.aflame.get_mut(&a) else { continue };
        af.left_s -= dt;
        let fid = af.fire;
        let left = af.left_s;
        let lit = s.fire.fires.get(&fid).is_some_and(|f| f.lit());
        if left <= 0.0 || !lit {
            s.fire.aflame.remove(&a);
            s.fire.carried.remove(&fid);
            if let Some(PlaceFire { body: FireBody::Source(src), .. }) = s.fire.fires.get_mut(&fid) {
                if src.lit {
                    src.lit = false;
                    out.push(SceneEvent::new(SceneEventKind::FireOut { fire: fid, cause: FireOutCause::BurntOut }, Some(a), moment).on(Target::Fire(fid)));
                }
            }
        }
    }
    out
}

/// Lit held items burn down (w2 3.4 resolve 3): torches and candles are consumed, lamps go out.
fn burn_down(s: &mut Scene, w_lit: &mut BTreeMap<ItemId, f64>) -> Vec<SceneEvent> {
    let dt = s.step_s;
    let moment = s.moment;
    let mut out = Vec::new();
    let ids: Vec<ItemId> = s.items.values().filter(|i| i.lit() && !i.in_bag() && i.holder.is_some() && i.burn_min.is_some()).map(|i| i.id).collect();
    for i in ids {
        let Some(it) = s.items.get(&i).cloned() else { continue };
        let t = w_lit.entry(i).or_insert(0.0);
        *t += dt;
        if *t >= it.burn_min.unwrap_or(f64::INFINITY) * 60.0 {
            w_lit.remove(&i);
            let consumable = it.torch || it.spec == "candle";
            if consumable {
                s.consume(i);
            } else if let Some(x) = s.items.get_mut(&i) {
                x.state = ItemState::Whole;
            }
            out.push(SceneEvent::new(SceneEventKind::FireOut { fire: FireId::Hand(i), cause: FireOutCause::BurntOut }, it.holder, moment).on(Target::Item(i)));
        }
    }
    out
}

fn say_once(s: &mut Scene, line: FireLine, out: &mut Vec<SceneEvent>) {
    if s.fire.said.insert(line) {
        out.push(SceneEvent::new(SceneEventKind::FireLine(line), None, s.moment));
    }
}

/// Building step, room source and smoke / CO (w2 3.4 resolve 4-6, bug 7.7 fixed).
fn room_step(s: &mut Scene) -> Vec<SceneEvent> {
    let dt = s.step_s;
    let mut out = Vec::new();
    let Some(rf) = s.fire.room.as_mut() else { return out };
    let before: BTreeMap<RoomId, RoomPhase> = rf.building.rooms.iter().map(|(k, r)| (*k, r.phase)).collect();
    let stepped = if rf.any_burning() { rf.building.step(dt).err() } else { None };
    let here = rf.here;
    let mut lines = Vec::new();
    for (id, r) in &rf.building.rooms {
        let was = before.get(id).copied().unwrap_or(RoomPhase::Unlit);
        if !was.burning() && r.phase.burning() {
            lines.push(if *id == here { FireLine::FromBehindDoor } else { FireLine::BehindWall });
        }
        if *id == here && r.phase == RoomPhase::Full && was != RoomPhase::Full {
            lines.push(FireLine::Flashover);
        }
    }
    // the room as a fire source of the scene
    let room = rf.building.rooms.get(&here).cloned();
    let released = rf.released();
    let smoke_here = rf.building.smoke_of(here).ok();
    if let Some(e) = stepped {
        // the building did not advance this moment (w2 6: an error is a gap, never silent)
        s.gap(LinkId::FireActs, "fire.room_step", e.to_string());
    }
    for l in lines {
        say_once(s, l, &mut out);
    }
    if let Some(r) = room {
        if r.phase.burning() {
            let q = r.q_w.max(0.0);
            let ncv = ffuel::wood_ncv_dry_j_kg(0.0).max(1.0);
            let mut src = FireSource::new(SourceKind::Campfire, ((r.e_total_j - r.e_rel_j).max(0.0) / ncv).max(1e-6));
            src.power_w = Some(q);
            src.burn_kg_h = Some(q / ncv * 3600.0);
            src.lit = q > 0.0;
            let at = s.fire.ign_at.unwrap_or(Xy::new(s.side_m / 2.0, s.side_m / 2.0));
            let radius = math::sqrt(r.burning_area_m2().max(0.0) / math::PI);
            let was_lit = s.fire.fires.get(&FireId::Room).is_some_and(|f| f.lit());
            s.fire.fires.insert(FireId::Room, PlaceFire { body: FireBody::Source(src), at, label: FireLabel::RoomFire, radius_m: radius });
            if !was_lit && q > 0.0 {
                let told = s.fire.room.as_mut().is_some_and(|rf| std::mem::take(&mut rf.lit_told));
                if !told {
                    out.push(SceneEvent::new(SceneEventKind::FireLit { fire: FireId::Room }, None, s.moment).on(Target::House));
                }
            }
        } else {
            // A fire that went out before it gave heat: the next ignition is a new one.
            if let Some(rf) = s.fire.room.as_mut() {
                rf.lit_told = false;
            }
            if let Some(PlaceFire { body: FireBody::Source(src), .. }) = s.fire.fires.get_mut(&FireId::Room) {
                if src.lit {
                    src.lit = false;
                    out.push(SceneEvent::new(SceneEventKind::FireOut { fire: FireId::Room, cause: FireOutCause::BurntOut }, None, s.moment).on(Target::House));
                }
            }
        }
    }
    // smoke and CO: only bodies on the arena inside the smoke accumulate FED; the rest decay [NEW]
    let half = s.config.cohb_half_life_s.max(1.0);
    let decay = math::powf(0.5, dt / half);
    let ids: Vec<ActorId> = s.actors.keys().copied().collect();
    let sm = if released { smoke_here } else { None };
    s.fire.smoke_g_m3 = sm.as_ref().map_or(0.0, |x| x.g_m3.max(0.0));
    if let Some(sm) = &sm {
        if smoke::visibility_m(sm.g_m3).is_some_and(|v| v < s.side_m) {
            say_once(s, FireLine::SmokeFills, &mut out);
        }
    }
    for a in ids {
        let (on, alive, in_water) = match s.actor(a) {
            Some(x) => (x.pos.is_some(), x.alive, x.posture == Posture::Swim),
            None => continue,
        };
        let fed = s.fire.fed.entry(a).or_insert(0.0);
        match (&sm, on && alive) {
            (Some(sm), true) => *fed += smoke::fed_rate_per_min(sm.co_ppm.unwrap_or(0.0)) * dt / 60.0,
            _ => *fed *= decay,
        }
        let f = *fed;
        if f >= 1.0 && alive && on && !s.fire.down.contains(&a) {
            s.fire.down.insert(a);
            if let Some(x) = s.actor_mut(a) {
                x.unconscious = true;
                if !in_water && matches!(x.posture, Posture::Stand | Posture::Kneel | Posture::Sit) {
                    x.posture = Posture::LieDown;
                }
            }
            out.push(SceneEvent::new(SceneEventKind::CoDown, Some(a), s.moment));
        }
    }
    out
}

/// \[NEW\] Items on the ground inside a burning cell or above the piloted-ignition flux catch (w2 8).
fn ground_items_catch(s: &mut Scene) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let q_ig = s.config.item_ignition_kw_m2;
    let ids: Vec<ItemId> = s.items.values().filter(|i| i.holder.is_none() && i.at.is_some() && !i.lit()).map(|i| i.id).collect();
    if ids.is_empty() {
        return out;
    }
    let Some(air) = s.air_c() else {
        s.gap(LinkId::FireActs, "fire.items.air_c", s.place);
        return out;
    };
    for i in ids {
        let Some(it) = s.items.get(&i).cloned() else { continue };
        let Some(p) = it.at else { continue };
        let Some(mat) = it.material.clone() else { continue };
        let Some(model) = ffuel::burn_model(we_environ::materials::table(), &mat) else { continue };
        let mut q = 0.0;
        let mut inside = false;
        for (fid, f) in &s.fire.fires {
            if !f.lit() {
                continue;
            }
            if matches!(f.body, FireBody::Cell(_)) && p.dist(f.at) <= f.radius_m {
                inside = true;
            }
            q += super::point_flux_kw_m2(power_of(s, *fid), (p.dist(f.at) - f.radius_m).max(0.05));
        }
        let o2 = s.o2_bar.map(|o| 100.0 * o / 1.01325);
        if (inside || q >= q_ig) && ffuel::catches(&model, s.step_s, o2, air, it.water_share().unwrap_or(1.0)) {
            let n = s.fire.next_n();
            let fid = FireId::Thing(n);
            let mut src = new_source(SourceKind::Campfire, it.mass_kg, 100.0 * it.water_share().unwrap_or(0.0), true);
            src.stack = Some(DEFAULT_STACK);
            s.fire.fires.insert(fid, PlaceFire { body: FireBody::Source(src), at: p, label: FireLabel::BurningThing, radius_m: 0.0 });
            s.consume(i);
            out.push(SceneEvent::new(SceneEventKind::FireLit { fire: fid }, None, s.moment).on(Target::Item(i)));
        }
    }
    out
}

/// \[NEW\] Bodies standing in a burning cell catch their clothes through the same catches() check (w2 8).
fn bodies_in_cells(s: &mut Scene) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let ids: Vec<ActorId> = s.actors.values().filter(|a| a.alive && a.pos.is_some() && !s.fire.aflame.contains_key(&a.id)).map(|a| a.id).collect();
    for a in ids {
        let Some(p) = s.pos(a) else { continue };
        let inside = s.fire.fires.values().any(|f| f.lit() && matches!(f.body, FireBody::Cell(_)) && p.dist(f.at) <= f.radius_m);
        if inside {
            if let Some(e) = catch_clothes(s, a) {
                out.push(e);
            }
        }
    }
    out
}

// ------------------------------------------------------------------ actions

fn dead_fires_in_reach(s: &Scene, a: ActorId) -> Vec<FireId> {
    s.fire
        .fires
        .iter()
        .filter(|(id, f)| fuelable(id) && !f.lit() && !s.fire.carried.contains_key(id) && matches!(&f.body, FireBody::Source(src) if src.kind == SourceKind::Campfire && src.fuel_kg > 0.0) && in_reach(s, a, f))
        .map(|(id, _)| *id)
        .collect()
}

fn lit_fuelable_in_reach(s: &Scene, a: ActorId) -> Vec<FireId> {
    s.fire
        .fires
        .iter()
        .filter(|(id, f)| fuelable(id) && f.lit() && !s.fire.carried.contains_key(id) && matches!(&f.body, FireBody::Source(src) if src.kind == SourceKind::Campfire) && in_reach(s, a, f))
        .map(|(id, _)| *id)
        .collect()
}

fn offer_kindle(s: &Scene, a: ActorId) -> Vec<Target> {
    if !can_fire(s, a) {
        return vec![];
    }
    let mut out: Vec<Target> = dead_fires_in_reach(s, a).into_iter().map(Target::Fire).collect();
    if !wood_held(s, a).is_empty() {
        out.push(Target::None);
    }
    out
}

/// Kindle (w2 3.4): relight a dead hearth or start a new fire from held wood. Wet checks come before
/// the roll; an unknown water share refuses the whole stack.
fn apply_kindle(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    if !can_fire(s, a) {
        return ActionResult::refused(PortFail::NoAir);
    }
    let Some(tinder) = tinder_moisture(s) else {
        s.gap(LinkId::FireActs, "fire.tinder", "no humidity");
        return ActionResult::refused(PortFail::NoEnv);
    };
    let Some(air) = s.air_c() else {
        s.gap(LinkId::FireActs, "fire.air", "no air temperature");
        return ActionResult::refused(PortFail::NoEnv);
    };
    let relight = i.target.fire().filter(|f| dead_fires_in_reach(s, a).contains(f));
    let (wood, moisture) = if let Some(fid) = relight {
        let m = match s.fire.fires.get(&fid).map(|f| &f.body) {
            Some(FireBody::Source(src)) => src.moisture_pct,
            _ => 0.0,
        };
        (vec![], m)
    } else {
        let wood = wood_held(s, a);
        if wood.is_empty() {
            return ActionResult::refused(PortFail::NoItem);
        }
        let mut parts = Vec::new();
        for w in &wood {
            let Some(it) = s.items.get(w) else { continue };
            match it.water_share() {
                Some(sh) => parts.push((sh, it.mass_kg)),
                None => return ActionResult::refused(PortFail::Wet),
            }
        }
        (wood, wood_moisture_pct(&parts))
    };
    if !new_source(SourceKind::Campfire, 1.0, moisture, false).can_burn() {
        return ActionResult { done: false, feel: Some(Feel::Refused), reason: Some(PortFail::Wet), ..Default::default() };
    }
    let flame = flame_at_hand(s, a);
    let flint = s.held_items(a).iter().any(|i| s.items.get(i).is_some_and(|x| x.spec == "flint_steel"));
    let Some(method) = fkindle::methods(flame, flint, s.fire.fire_ok).first().copied() else { return ActionResult::refused(PortFail::NoAir) };
    let skill = s.actor(a).and_then(|x| x.sheet.skills.get(&SkillId::CRAFT).copied()).map_or(KINDLE_SKILL_DEFAULT, u32::from);
    let key = ("fire_acts:kindle", a, s.seconds as i64);
    let Ok(mut outcome) = fkindle::kindle(method, tinder, air, skill, s.rng, key) else { return ActionResult::refused(PortFail::NoEnv) };
    if !outcome.lit && outcome.skill_ok && (fanned_by(s, a) || relight.is_some_and(|f| s.fire.fanned.contains(&f))) {
        // the fanned tinder: one more tinder roll on its own key
        if let Ok(again) = fkindle::kindle(method, tinder, air, skill, s.rng, (key, "fan")) {
            outcome.lit = again.tinder.lit;
        }
    }
    if !outcome.lit {
        return ActionResult { done: false, feel: Some(Feel::Partial), ..Default::default() };
    }
    let fid = if let Some(fid) = relight {
        if let Some(PlaceFire { body: FireBody::Source(src), .. }) = s.fire.fires.get_mut(&fid) {
            src.lit = true;
        }
        fid
    } else {
        let kg: f64 = wood.iter().filter_map(|w| s.items.get(w)).map(|x| x.mass_kg).sum();
        let n = s.fire.next_n();
        let fid = FireId::Kindled(n);
        let at = s.pos(a).unwrap_or_default();
        s.fire.fires.insert(fid, PlaceFire { body: FireBody::Source(new_source(SourceKind::Campfire, kg, moisture, true)), at, label: FireLabel::Campfire, radius_m: 0.0 });
        for w in wood {
            s.consume(w);
        }
        fid
    };
    ActionResult { done: true, feel: Some(Feel::Done), public: Some(SceneEventKind::FireLit { fire: fid }), target: Target::Fire(fid), ..Default::default() }
}

fn offer_feed(s: &Scene, a: ActorId) -> Vec<Target> {
    if !can_fire(s, a) || wood_held(s, a).is_empty() {
        return vec![];
    }
    lit_fuelable_in_reach(s, a).into_iter().map(Target::Fire).collect()
}

/// Feed: the first wood item into a lit fire in reach; moisture mixed by mass; M0 grows.
fn apply_feed(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let fires = lit_fuelable_in_reach(s, a);
    let Some(fid) = i.target.fire().filter(|f| fires.contains(f)).or(fires.first().copied()) else { return ActionResult::refused(PortFail::NoFire) };
    let Some(w) = wood_held(s, a).first().copied() else { return ActionResult::refused(PortFail::NoItem) };
    let Some(it) = s.items.get(&w).cloned() else { return ActionResult::refused(PortFail::NoItem) };
    let Some(share) = it.water_share() else { return ActionResult::refused(PortFail::Wet) };
    if let Some(PlaceFire { body: FireBody::Source(src), .. }) = s.fire.fires.get_mut(&fid) {
        src.moisture_pct = wood_moisture_pct(&[(src.moisture_pct / 100.0, src.fuel_kg), (share, it.mass_kg)]);
        src.fuel_kg += it.mass_kg;
        src.fuel0_kg += it.mass_kg;
    }
    s.consume(w);
    ActionResult::done(Feel::Done).on(Target::Fire(fid))
}

fn o2_pct(s: &Scene) -> Option<f64> {
    s.o2_bar.map(|o| 100.0 * o / 1.01325)
}

fn burnable(s: &Scene, mat: &Option<String>) -> Option<ffuel::BurnModel> {
    let m = ffuel::burn_model(we_environ::materials::table(), mat.as_deref()?)?;
    ffuel::sustains(&m, o2_pct(s)).then_some(m)
}

fn worn_burnable(s: &Scene, a: ActorId) -> Vec<ItemId> {
    s.items.values().filter(|i| i.holder == Some(a) && i.worn && burnable(s, &i.material).is_some()).map(|i| i.id).collect()
}

fn offer_set(s: &Scene, a: ActorId) -> Vec<Target> {
    if !can_fire(s, a) || !flame_at_hand(s, a) {
        return vec![];
    }
    let mut out = Vec::new();
    for it in s.items.values() {
        if it.holder == Some(a) && !it.worn && !it.lit() && burnable(s, &it.material).is_some() {
            out.push(Target::Item(it.id));
        }
    }
    let me = s.pos(a);
    for o in s.actors.values() {
        if o.id != a && o.alive && me.zip(o.pos).is_some_and(|(p, q)| p.dist(q) <= reach_m(s, a)) && !worn_burnable(s, o.id).is_empty() && !s.fire.aflame.contains_key(&o.id) {
            out.push(Target::Actor(o.id));
        }
    }
    if s.fire.room.as_ref().is_some_and(|r| matches!(r.here_phase(), RoomPhase::Unlit | RoomPhase::Out)) {
        out.push(Target::House);
    }
    if s.place_kind == Some(PlaceKind::Field) && !s.fire.fires.keys().any(|k| matches!(k, FireId::Grass(..))) {
        out.push(Target::Grass);
    }
    out
}

/// Catches the worn burnable clothes of a person: a cloth fire carried by the victim.
fn catch_clothes(s: &mut Scene, v: ActorId) -> Option<SceneEvent> {
    let Some(air) = s.air_c() else {
        s.gap(LinkId::FireActs, "fire.clothes.air_c", v);
        return None;
    };
    let hold = s.step_s;
    let stature = s.actor(v)?.height_m();
    let mut caught = Vec::new();
    for i in worn_burnable(s, v) {
        let it = s.items.get(&i)?;
        let model = burnable(s, &it.material)?;
        let Some(share) = it.water_share() else { continue };
        if ffuel::catches(&model, hold, o2_pct(s), air, share) {
            caught.push((i, it.mass_kg, model));
        }
    }
    if caught.is_empty() {
        return None;
    }
    let mass: f64 = caught.iter().map(|c| c.1).sum();
    let power: f64 = caught.iter().map(|c| ffuel::garment_power_w(c.1, &c.2, stature)).sum();
    let burn_s = ffuel::garment_burn_s(stature);
    let mut src = new_source(SourceKind::Campfire, mass, 0.0, true);
    src.stack = None;
    src.power_w = Some(power);
    src.burn_kg_h = Some(mass / burn_s.max(1.0) * 3600.0);
    let n = s.fire.next_n();
    let fid = FireId::Cloth(n);
    let at = s.pos(v)?;
    s.fire.fires.insert(fid, PlaceFire { body: FireBody::Source(src), at, label: FireLabel::BurningCloth, radius_m: 0.0 });
    s.fire.carried.insert(fid, v);
    s.fire.aflame.insert(v, super::Aflame { fire: fid, left_s: burn_s });
    for (i, _, _) in caught {
        s.consume(i);
    }
    Some(SceneEvent::new(SceneEventKind::FireLit { fire: fid }, Some(v), s.moment).on(Target::Actor(v)))
}

/// Set fire to an own item, a person in reach, the house or the grass of a field.
fn apply_set(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    if !offer_set(s, a).contains(&i.target) {
        return ActionResult::refused(PortFail::NoReach);
    }
    match &i.target {
        Target::House => {
            let at = s.pos(a);
            if ignite_room(s, at) {
                if let Some(rf) = s.fire.room.as_mut() {
                    rf.lit_told = true;
                }
                ActionResult { done: true, feel: Some(Feel::Done), public: Some(SceneEventKind::FireLit { fire: FireId::Room }), target: Target::House, ..Default::default() }
            } else {
                ActionResult::refused(PortFail::NoFire)
            }
        }
        Target::Grass => {
            let Some(e) = s.env.as_ref() else { return ActionResult::refused(PortFail::NoEnv) };
            let Some(m) = ffuel::fine_moisture_pct(e.air_c, e.humidity, e.rain_mm > 0.0, s.indoors) else {
                s.gap(LinkId::FireActs, "fire.grass_moisture", "no humidity");
                return ActionResult::refused(PortFail::NoEnv);
            };
            let area = s.side_m * s.side_m;
            let at = s.pos(a);
            add_cells(s, Fuel::Grass, m, area, at);
            let lit = s.fire.fires.values().any(|f| f.label == FireLabel::BurningGrass && f.lit());
            ActionResult { done: lit, feel: Some(if lit { Feel::Done } else { Feel::Partial }), target: Target::Grass, ..Default::default() }
        }
        Target::Actor(v) => match catch_clothes(s, *v) {
            Some(e) => ActionResult { done: true, feel: Some(Feel::Done), public: Some(e.kind), target: Target::Actor(*v), ..Default::default() },
            None => ActionResult { done: false, feel: Some(Feel::Partial), target: Target::Actor(*v), ..Default::default() },
        },
        Target::Item(it) => {
            let Some(item) = s.items.get(it).cloned() else { return ActionResult::refused(PortFail::NoItem) };
            let Some(model) = burnable(s, &item.material) else { return ActionResult::refused(PortFail::NoItem) };
            let share = item.water_share().unwrap_or(1.0);
            let Some(air) = s.air_c() else {
                s.gap(LinkId::FireActs, "fire.set.air_c", it.0);
                return ActionResult::refused(PortFail::NoEnv);
            };
            if !ffuel::catches(&model, s.step_s, o2_pct(s), air, share) {
                return ActionResult { done: false, feel: Some(Feel::Partial), target: Target::Item(*it), ..Default::default() };
            }
            let src = new_source(SourceKind::Campfire, item.mass_kg, 100.0 * share, true);
            if !src.can_burn() {
                return ActionResult { done: false, feel: Some(Feel::Partial), target: Target::Item(*it), ..Default::default() };
            }
            let n = s.fire.next_n();
            let fid = FireId::Thing(n);
            let at = s.pos(a).unwrap_or_default();
            s.fire.fires.insert(fid, PlaceFire { body: FireBody::Source(src), at, label: FireLabel::BurningThing, radius_m: 0.0 });
            s.consume(*it);
            ActionResult { done: true, feel: Some(Feel::Done), public: Some(SceneEventKind::FireLit { fire: fid }), target: Target::Fire(fid), ..Default::default() }
        }
        _ => ActionResult::refused(PortFail::NoItem),
    }
}

fn offer_torch(s: &Scene, a: ActorId) -> Vec<Target> {
    if !can_fire(s, a) || !flame_at_hand(s, a) {
        return vec![];
    }
    s.held_items(a).into_iter().filter(|i| s.items.get(i).is_some_and(|x| x.torch && !x.lit())).map(Target::Item).collect()
}

/// Light a torch in hand from a flame at hand (the flame is then a held flame).
fn apply_torch(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let ok = offer_torch(s, a);
    let Some(item) = i.target.item().filter(|x| ok.contains(&Target::Item(*x))).or_else(|| ok.first().and_then(|t| t.item())) else { return ActionResult::refused(PortFail::NoItem) };
    if let Some(x) = s.items.get_mut(&item) {
        x.state = ItemState::Lit;
    }
    super::collect_held(s);
    ActionResult::done(Feel::Done).on(Target::Item(item))
}

fn water_held(s: &Scene, a: ActorId) -> Vec<ItemId> {
    s.held_items(a).into_iter().filter(|i| s.items.get(i).is_some_and(|x| x.water_units > 0)).collect()
}

/// What the actor can quench now (the quench offer rows).
fn offer_quench(s: &Scene, a: ActorId) -> Vec<Target> {
    if !s.actor(a).is_some_and(|x| x.able()) {
        return vec![];
    }
    let mut out = Vec::new();
    let me = s.pos(a);
    let r = reach_m(s, a);
    for v in s.fire.aflame.keys() {
        if *v == a || me.zip(s.pos(*v)).is_some_and(|(p, q)| p.dist(q) <= r) {
            out.push(Target::Actor(*v));
        }
    }
    for it in s.items.values() {
        if it.holder == Some(a) && it.lit() && !it.in_bag() {
            out.push(Target::Item(it.id));
        }
    }
    for (id, f) in &s.fire.fires {
        if !f.lit() || s.fire.carried.contains_key(id) {
            continue;
        }
        match id {
            FireId::Room => {}
            FireId::Cloth(_) => {}
            _ if in_reach(s, a, f) => out.push(Target::Fire(*id)),
            _ => {}
        }
    }
    if s.fire.room.as_ref().is_some_and(|r| r.here_phase().burning()) {
        out.push(Target::House);
    }
    out
}

/// Quench (w2 3.4, bug 7.8 fixed): people and items go out at once; a small flame always; a big
/// source, the room and cells by the cover-or-cooling criterion with the water held.
fn apply_quench(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let offered = offer_quench(s, a);
    if !offered.contains(&i.target) {
        return ActionResult::refused(PortFail::NoReach);
    }
    let dt = s.step_s;
    let water = water_held(s, a);
    let kg: f64 = water.iter().filter_map(|w| s.items.get(w)).map(|x| f64::from(x.water_units)).sum();
    let t_w = water.first().and_then(|w| s.items.get(w)).and_then(|x| x.temp_c).or(s.air_c());
    let boil = boil_c(s);
    let r = reach_m(s, a);
    let cover = math::PI * r * r;
    let use_water = |s: &mut Scene| {
        for w in &water {
            if let Some(x) = s.items.get_mut(w) {
                x.water_units = 0;
            }
        }
    };
    match i.target.clone() {
        Target::Actor(v) => {
            if let Some(af) = s.fire.aflame.remove(&v) {
                s.fire.carried.remove(&af.fire);
                if let Some(PlaceFire { body: FireBody::Source(src), .. }) = s.fire.fires.get_mut(&af.fire) {
                    src.lit = false;
                }
            }
            ActionResult::done(Feel::Done).on(Target::Actor(v))
        }
        Target::Item(it) => {
            if let Some(x) = s.items.get_mut(&it) {
                x.state = ItemState::Whole;
            }
            ActionResult::done(Feel::Done).on(Target::Item(it))
        }
        Target::Fire(fid) => {
            let p = power_of(s, fid);
            let is_cell = matches!(s.fire.fires.get(&fid).map(|f| &f.body), Some(FireBody::Cell(_)));
            let area = s.fire.fires.get(&fid).map_or(0.0, source_area_m2);
            let small = !is_cell && p <= s.config.small_flame_w;
            if !small && kg <= 0.0 {
                return ActionResult { done: false, feel: Some(Feel::Partial), reason: Some(PortFail::NoWater), target: Target::Fire(fid), ..Default::default() };
            }
            let Some(t) = t_w else {
                if small {
                    return quench_fire(s, fid);
                }
                s.gap(LinkId::FireActs, "fire.quench_temp", "no water temperature");
                return ActionResult::refused(PortFail::NoEnv);
            };
            // a cell: the spec criterion (the cells in reach are drowned, or the moment's cooling beats
            // the cell's power). A large source (bug 8): its bed lies within reach, so it must be
            // drowned by enough water (DROWN_KG_M2 over the bed) or the water must hold it below
            // pyrolysis for QUENCH_HOLD_S \[NEW\]
            let ok = if is_cell {
                area <= cover || water_cooling_at_w(kg, dt, t, boil) >= p
            } else {
                let drowned = area <= cover && kg >= DROWN_KG_M2 * area;
                drowned || water_cooling_at_w(kg, dt.max(QUENCH_HOLD_S), t, boil) >= p
            };
            if small || ok {
                if !small {
                    use_water(s);
                }
                quench_fire(s, fid)
            } else {
                ActionResult { done: false, feel: Some(Feel::Partial), reason: Some(PortFail::NoWater), target: Target::Fire(fid), ..Default::default() }
            }
        }
        Target::House => {
            let Some(t) = t_w else { return ActionResult::refused(PortFail::NoEnv) };
            if kg <= 0.0 {
                return ActionResult::refused(PortFail::NoWater);
            }
            let cooling = water_cooling_at_w(kg, dt, t, boil);
            let ok = s.fire.room.as_mut().is_some_and(|rf| {
                let here = rf.here;
                rf.building.extinguish(here, cooling, cover).unwrap_or(false)
            });
            if ok {
                use_water(s);
                if let Some(PlaceFire { body: FireBody::Source(src), .. }) = s.fire.fires.get_mut(&FireId::Room) {
                    src.lit = false;
                }
                ActionResult { done: true, feel: Some(Feel::Done), public: Some(SceneEventKind::FireOut { fire: FireId::Room, cause: FireOutCause::Quenched }), target: Target::House, ..Default::default() }
            } else {
                ActionResult { done: false, feel: Some(Feel::Partial), target: Target::House, ..Default::default() }
            }
        }
        _ => ActionResult::refused(PortFail::NoFire),
    }
}

fn quench_fire(s: &mut Scene, fid: FireId) -> ActionResult {
    match s.fire.fires.get_mut(&fid).map(|f| &mut f.body) {
        Some(FireBody::Source(src)) => src.lit = false,
        Some(FireBody::Cell(c)) => c.state = CellState::Burnt,
        None => return ActionResult::refused(PortFail::NoFire),
    }
    ActionResult { done: true, feel: Some(Feel::Done), public: Some(SceneEventKind::FireOut { fire: fid, cause: FireOutCause::Quenched }), target: Target::Fire(fid), ..Default::default() }
}

fn danger(s: &Scene, a: ActorId) -> bool {
    s.fire.room.as_ref().is_some_and(|r| r.any_burning()) || s.fire.fed.get(&a).is_some_and(|f| *f > 0.0) || s.fire.fires.values().any(|f| f.lit() && matches!(f.body, FireBody::Cell(_)))
}

/// Offer of "flee the fire": able, a known run speed above 0 (a leg that carries nobody gives a known
/// speed of 0: no flight to offer) and a fire that endangers him.
fn offer_flee(s: &Scene, a: ActorId) -> Vec<Target> {
    if s.actor(a).is_some_and(|x| x.able() && x.run_ms.is_some_and(|v| v > 0.0)) && danger(s, a) {
        vec![Target::None]
    } else {
        vec![]
    }
}

/// Flee the fire: run toward the door indoors, else away from the nearest lit fire.
fn apply_flee(s: &mut Scene, a: ActorId, _i: &Intent) -> ActionResult {
    let Some(me) = s.actor(a).cloned() else { return ActionResult::refused(PortFail::NoBody) };
    let (Some(p), Some(v)) = (me.pos, me.run_ms) else { return ActionResult::refused(PortFail::NoBody) };
    let step = v * s.step_s;
    let np = match (s.indoors, s.door_xy) {
        (true, Some(d)) => geom::toward(p, d, step),
        _ => {
            let (_, nearest) = super::flux_at(s, a);
            let src = nearest.and_then(|f| s.fire.fires.get(&f).map(|x| x.at)).unwrap_or(Xy::new(s.side_m / 2.0, s.side_m / 2.0));
            geom::away(p, src, step)
        }
    };
    s.set_pos(a, np);
    let moved = s.pos(a).is_some_and(|q| q.dist(p) > 1e-9);
    ActionResult { done: moved, feel: Some(if moved { Feel::Done } else { Feel::Refused }), ..Default::default() }
}

// ------------------------------------------------------------------ ports

/// The fire of `ids` whose edge is nearest to the actor (ties by id).
fn nearest_fire(s: &Scene, a: ActorId, ids: impl Iterator<Item = FireId>) -> Option<FireId> {
    let p = s.pos(a)?;
    ids.filter_map(|id| s.fire.fires.get(&id).map(|f| (p.dist(f.at) - f.radius_m, id))).min_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1))).map(|(_, id)| id)
}

fn nearest_lit_in_reach(s: &Scene, a: ActorId) -> Option<FireId> {
    nearest_fire(s, a, s.fire.fires.iter().filter(|(_, f)| f.lit() && in_reach(s, a, f)).map(|(id, _)| *id))
}

/// The nearest fire the actor is offered to quench. Burning clothes and the burning room are fires of
/// their own, quenched as a person and as the house, so they are never picked here.
fn nearest_quenchable(s: &Scene, a: ActorId) -> Option<FireId> {
    nearest_fire(s, a, offer_quench(s, a).into_iter().filter_map(|t| if let Target::Fire(id) = t { Some(id) } else { None }))
}

/// fire.heat: query "is a lit fire in reach?" or heat an item in a pot (boil, melt, warm).
fn port_heat(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let fire = nearest_lit_in_reach(s, a);
    if c.primitive == Primitive::Query {
        return match fire {
            Some(f) => PortReply::ok().with("lit", 1.0).with("power_w", power_of(s, f)),
            None => PortReply::ok().with("lit", 0.0),
        };
    }
    if c.primitive == Primitive::Stop {
        s.fire.heat_jobs.remove(&a);
        return PortReply::done();
    }
    let Some(fid) = fire else { return PortReply::fail(PortFail::NoFire) };
    if !s.fire.heat_jobs.contains_key(&a) {
        let Some(item) = c.patient.item().or_else(|| s.held_items(a).first().copied()) else { return PortReply::fail(PortFail::NoItem) };
        let Some(it) = s.items.get(&item).cloned() else { return PortReply::fail(PortFail::NoItem) };
        let air = s.air_c().unwrap_or(20.0);
        let method = c.method.as_deref().unwrap_or("warm");
        let (need, goal, melt) = match method {
            "boil" => {
                let m = f64::from(it.water_units).max(it.cap_l.unwrap_or(1.0).round());
                // boiling point at sea level (the world boil point needs the pressure: 100 C at 1 atm)
                let t0 = it.temp_c.unwrap_or(air);
                (m * WATER_C * (100.0 - t0).max(0.0), 100.0, 0.0)
            }
            "melt" => {
                let m = c.amount.unwrap_or(it.mass_kg).max(0.0);
                let t0 = air.min(0.0);
                (m * (ICE_C * (0.0 - t0) + L_FUSION), 0.0, m)
            }
            _ => {
                let t0 = it.temp_c.unwrap_or(air);
                (it.mass_kg * WATER_C * (REHEAT_C - t0).max(0.0), REHEAT_C, 0.0)
            }
        };
        s.fire.heat_jobs.insert(a, super::HeatJob { item, need_j: need, j: 0.0, goal_c: goal, melt_kg: melt });
    }
    let p = power_of(s, fid);
    let dt = s.step_s;
    let Some(job) = s.fire.heat_jobs.get_mut(&a) else { return PortReply::fail(PortFail::NoItem) };
    // absorbed power: contact flux 50 kW/m2 over the pot area, capped by the fire's power
    let absorbed = (super::FLAME_CONTACT_KW_M2 * 1000.0 * POT_AREA_M2).min(p);
    job.j += absorbed * dt;
    if job.j >= job.need_j {
        let job = job.clone();
        s.fire.heat_jobs.remove(&a);
        if let Some(x) = s.items.get_mut(&job.item) {
            x.temp_c = Some(job.goal_c);
            x.water_units += job.melt_kg.round() as u32;
        }
        return PortReply::done().with("c", job.goal_c);
    }
    PortReply::ok().with("j", job.j).with("need_j", job.need_j)
}

/// \[NEW\] fire.fan (w2 7.9): fanning a campfire in reach multiplies its power by (1 + fan_k) this moment.
/// Fanning embers or tinder in the hands also raises the next kindle's success: a failed tinder roll
/// of a kindle by the fanner in this or the next moment gets one more roll (the fanned air)
/// \[NEW\] (w2 7.9 "and raises kindle success": p becomes 1 - (1 - p)^2).
fn port_fan(s: &mut Scene, a: ActorId, _c: &PortCall) -> PortReply {
    let target = lit_fuelable_in_reach(s, a).into_iter().next().or_else(|| dead_fires_in_reach(s, a).into_iter().next());
    match target {
        Some(f) => {
            s.fire.fanned.insert(f);
            s.fire.fanners.insert(a, s.moment);
            PortReply::ok().with("k", s.config.fan_k)
        }
        None if !wood_held(s, a).is_empty() => {
            s.fire.fanners.insert(a, s.moment);
            PortReply::ok().with("k", s.config.fan_k)
        }
        None => PortReply::fail(PortFail::NoFire),
    }
}

/// The actor fanned in this or the last moment.
pub fn fanned_by(s: &Scene, a: ActorId) -> bool {
    s.fire.fanners.get(&a).is_some_and(|m| m + 1 >= s.moment)
}

/// fire.dry: flux at the actor x 1000 W/m2 evaporates water held in the clothes.
fn port_dry(s: &mut Scene, a: ActorId, _c: &PortCall) -> PortReply {
    let q = super::flux_at(s, a).0;
    if q <= 0.0 {
        return PortReply::fail(PortFail::NoFire);
    }
    let dt = s.step_s;
    let Some(x) = s.actor_mut(a) else { return PortReply::fail(PortFail::NoBody) };
    let area = x.clothing.area_m2.unwrap_or(0.9);
    let kg = (q.min(CONTINUOUS_SAFE_KW_M2 * 2.0) * 1000.0 * area * dt / L_VAP).min(x.clothing.water_kg);
    x.clothing.water_kg -= kg;
    let done = x.clothing.water_kg <= 1e-3;
    PortReply { ok: true, finished: done, ..Default::default() }.with("dried_kg", kg)
}

fn via(f: fn(&mut Scene, ActorId, &Intent) -> ActionResult, action: ActionId, s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let target = if c.patient != Target::None { c.patient.clone() } else { c.destination.clone() };
    let r = f(s, a, &Intent::new(action, target));
    PortReply { ok: r.done, reason: r.reason, finished: true, ..Default::default() }
}

fn port_kindle(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    via(apply_kindle, ActionId::FireKindle, s, a, c)
}
fn port_feed(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    via(apply_feed, ActionId::FireFeed, s, a, c)
}
fn port_set(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    via(apply_set, ActionId::FireSet, s, a, c)
}
/// fire.quench: the fire, person, thing or house named as patient or destination; with neither, the
/// nearest fire the actor can quench (none: refused, nothing in reach).
fn port_quench(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    let mut c2 = c.clone();
    if c2.patient == Target::None && c2.destination == Target::None {
        if let Some(f) = nearest_quenchable(s, a) {
            c2.patient = Target::Fire(f);
        }
    }
    via(apply_quench, ActionId::FireQuench, s, a, &c2)
}
fn port_ignite(s: &mut Scene, a: ActorId, c: &PortCall) -> PortReply {
    if c.patient.item().is_some_and(|i| s.items.get(&i).is_some_and(|x| x.torch)) {
        return via(apply_torch, ActionId::FireTorch, s, a, c);
    }
    via(apply_set, ActionId::FireSet, s, a, c)
}
fn port_carry(s: &mut Scene, a: ActorId, _c: &PortCall) -> PortReply {
    if s.held_items(a).iter().any(|i| s.items.get(i).is_some_and(|x| x.lit())) {
        PortReply::ok()
    } else {
        PortReply::fail(PortFail::NoFire)
    }
}

/// The fire-acts link.
pub struct FireActsLink;

impl Link for FireActsLink {
    fn id(&self) -> LinkId {
        LinkId::FireActs
    }
    fn scene_start(&self, s: &mut Scene, w: &mut LinkWorld<'_>) -> LinkResult<()> {
        s.water.lit_s = w.data.lit_s.clone();
        place_fires_from_world(s);
        build_room_fire(s);
        hazard_fires(s, w);
        Ok(())
    }
    fn resolve(&self, s: &mut Scene, _moves: &Moves) -> LinkResult<Vec<SceneEvent>> {
        let mut out = follow_and_aflame(s);
        let mut lit = std::mem::take(&mut s.water.lit_s);
        out.extend(burn_down(s, &mut lit));
        s.water.lit_s = lit;
        out.extend(room_step(s));
        out.extend(ground_items_catch(s));
        out.extend(bodies_in_cells(s));
        Ok(out)
    }
    fn scene_end(&self, s: &mut Scene, w: &mut LinkWorld<'_>, _log: Option<&we_contracts::scene::SceneLog>) -> LinkResult<()> {
        for (k, v) in std::mem::take(&mut s.water.lit_s) {
            w.data.lit_s.insert(k, v);
        }
        Ok(())
    }
    fn actions(&self) -> Vec<ActionDecl> {
        vec![
            ActionDecl { id: ActionId::FireKindle, offer: Some(offer_kindle), apply: apply_kindle, hidden: false },
            ActionDecl { id: ActionId::FireFeed, offer: Some(offer_feed), apply: apply_feed, hidden: false },
            ActionDecl { id: ActionId::FireSet, offer: Some(offer_set), apply: apply_set, hidden: false },
            ActionDecl { id: ActionId::FireTorch, offer: Some(offer_torch), apply: apply_torch, hidden: false },
            ActionDecl { id: ActionId::FireQuench, offer: Some(offer_quench), apply: apply_quench, hidden: false },
            ActionDecl { id: ActionId::FireFlee, offer: Some(offer_flee), apply: apply_flee, hidden: false },
        ]
    }
    fn ports(&self) -> Vec<(PortId, PortFn)> {
        vec![
            (PortId::FireHeat, port_heat as PortFn),
            (PortId::FireFan, port_fan as PortFn),
            (PortId::FireDry, port_dry as PortFn),
            (PortId::FireKindle, port_kindle as PortFn),
            (PortId::FireFeed, port_feed as PortFn),
            (PortId::FireSet, port_set as PortFn),
            (PortId::FireQuench, port_quench as PortFn),
            (PortId::FireExtinguish, port_quench as PortFn),
            (PortId::FireIgnite, port_ignite as PortFn),
            (PortId::FireCarry, port_carry as PortFn),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attend::utility_policy;
    use crate::fixtures::{add, begin, room, scene, world};
    use we_contracts::effect::WoundSpec;
    use we_contracts::scales::{FearState, WoundKind};
    use we_core::id::{CellId, SiteId};
    use we_core::scale::BodyPart;
    use we_core::time::{Epoch, Instant};
    use we_hazards::local::{self as hz, HazardEvent, HazardKind, PlaceInfo};
    use we_sim::state::SiteState;

    /// The ledger after the daily step of local day 10, when the place caught fire at 23:00 for
    /// `dur_min` minutes.
    fn burnt_at_night(place: PlaceId, indoor: bool, dur_min: i64) -> hz::HazardLedger {
        let site = hz::Site::flat(we_planet::Biome::Grassland);
        let tables = hz::tables_for(&site, 1440.0);
        let weather = crate::hazards::SceneWeather { day: 10, hours: vec![], month: hz::MonthClimate::default() };
        let dice = we_sim::hazards::site_dice(crate::fixtures::SEED, SiteId { cell: CellId(0), nth: 0 });
        let params = hz::HazardParams::default();
        let places = [PlaceInfo { id: place, indoor, home: None, ground_burns: false, class: hz::BuildingClass::Timber, roof: we_hazards::physics::volcano::RoofClass::Timber }];
        let ctx = hz::SettlementCtx {
            site: &site,
            tables: &tables,
            weather: &weather,
            day_min: 1440,
            settle_km: 1.0,
            tech: we_contracts::genesis::TechTier::DEFAULT,
            places: &places,
            people: &[],
            hearths: &[],
            dice: &dice,
            params: &params,
        };
        let mut l = hz::HazardLedger::new();
        // dry enough for the cells of an outdoor place to burn
        l.state.fuel.insert(Fuel::Timber, 10.0);
        l.events.push(HazardEvent { id: "house_fire.d10.0".into(), day: 10, minute: 1380, dur_min, near: true, start: 10 * 1440 + 1380, data: HazardKind::HouseFire { place } });
        hz::daily(&mut l, &ctx, 10);
        assert_eq!(l.burning.get(&place).map(|b| b.until), Some(10 * 1440 + 1380 + dur_min), "the daily step wrote the row");
        l
    }

    /// Starts the scene at 00:10 local time of local day 11, at longitude 120 E of a world whose
    /// epoch is year 1400, after its place caught fire at 23:00 for `dur_min` minutes. Returns
    /// (lit cells, burning room).
    fn started(mut s: Scene, dur_min: i64) -> (bool, bool) {
        const EPOCH_MIN: i64 = 1400 * 525_600;
        // 120 E is 8 h ahead: local day 11 00:10 is 16:10 of day 10 at longitude 0
        let start = Instant::at_minute(EPOCH_MIN + 10 * 1440 + 16 * 60 + 10);
        let site = SiteId { cell: CellId(0), nth: 0 };
        let (mut st, mut data) = world();
        st.epoch = Epoch::new(Instant::at_minute(EPOCH_MIN));
        let mut ss = SiteState::new(site, 45.0, 120.0, start);
        ss.hazards = burnt_at_night(s.place, s.indoors, dur_min);
        st.sites.insert(site, ss);
        s.site = Some(site);
        s.start = start;
        s.minute = start.minute().0;
        begin(&mut s, &mut st, &mut data);
        let cells = s.fire.fires.values().any(|f| f.lit() && matches!(f.body, FireBody::Cell(_)));
        (cells, s.fire.room.as_ref().is_some_and(|r| r.any_burning()))
    }

    /// Review fix (spec-body-env:SPEC5-02): the row's end is a ledger minute (local solar time since
    /// the epoch). Read with the world minute no fire ever burns; read without the longitude the
    /// fire that went out at midnight is lit again.
    #[test]
    fn hazard_fires_are_read_on_the_ledger_clock_of_the_site() {
        assert_eq!(started(scene("ledger_clock"), 90), (true, false), "burns until 00:30");
        assert_eq!(started(scene("ledger_clock"), 60), (false, false), "out at 00:00");
        assert_eq!(started(room("ledger_clock_room"), 90), (false, true), "the room burns until 00:30");
        assert_eq!(started(room("ledger_clock_room"), 60), (false, false), "the room is out at 00:00");
    }

    /// The leg carries nobody (run and walk speed 0): in panic near a burning cell he has no flight to
    /// take, so he presses his wound. With a leg that runs he flees first.
    #[test]
    fn who_cannot_run_is_offered_no_flight_and_presses_his_wound() {
        let mut s = scene("flee-lame");
        let a = add(&mut s, 1, 15.0, 15.0);
        add_cells(&mut s, Fuel::Grass, 5.0, 1.0, Some(Xy::new(0.5, 0.5)));
        assert!(danger(&s, a), "a cell burns");
        assert!(crate::fire::flux_at(&s, a).0 < CONTINUOUS_SAFE_KW_M2, "too far for the step away from heat");
        let leg = WoundSpec { id: None, part: Some(BodyPart::LeftLeg), kind: WoundKind::Blunt, severity: 5, bleed_ml_min: 40.0, dirty_water: false };
        assert!(crate::hazards::put_wound(&mut s, a, "test.leg", 0, &leg));
        let reg = crate::registry::standard();
        let x = s.actor_mut(a).unwrap();
        x.fear = FearState::Panic;
        x.run_ms = Some(4.0);
        assert_eq!(utility_policy(reg, &mut s, a).map(|i| i.action), Some(ActionId::FireFlee));
        let x = s.actor_mut(a).unwrap();
        (x.walk_ms, x.run_ms) = (Some(0.0), Some(0.0));
        assert_eq!(offer_flee(&s, a), vec![]);
        assert_eq!(utility_policy(reg, &mut s, a).map(|i| (i.action, i.target)), Some((ActionId::PressWound, Target::Myself)));
    }
}
