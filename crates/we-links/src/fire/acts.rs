//! Fire as actions (w2 3.4, link_fire_acts + fire_acts_scene + fire_acts_grass): place fires from the
//! world, the building / room fire and its CO dose, kindle, feed, set fire, torch, quench, flee, the
//! grass grid and the heating ports.

use super::{
    power_of, CellState, FireBody, FireCell, FireLabel, PlaceFire, CONTINUOUS_SAFE_KW_M2,
    DEFAULT_STACK, HEARTH_LOAD_KG,
};
use crate::error::LinkResult;
use crate::geom;
use crate::ids::{ActionId, FireId, LinkId, PortFail, PortId, Target};
use crate::registry::{ActionDecl, Link, LinkWorld, PortCall, PortFn, PortReply, Primitive};
use crate::scene::{
    ActionResult, FireLine, FireOutCause, Intent, Moves, Scene, SceneEvent, SceneEventKind,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::Effect;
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
/// Lamp burn time of a fill, min.
pub use we_sim::lights::LAMP_BURN_MIN;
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
        self.building
            .rooms
            .get(&self.here)
            .map_or(RoomPhase::Unlit, |r| r.phase)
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
    100.0
        * parts
            .iter()
            .map(|(w, k)| w.max(0.0) * k.max(0.0))
            .sum::<f64>()
        / kg
}

/// Cooling power of water thrown on a fire, W, boiling at 'boil_c': kg (c (T_boil - T) + L) / dt.
pub fn water_cooling_at_w(kg: f64, dt: f64, t_c: f64, boil_c: f64) -> f64 {
    if dt <= 0.0 {
        return 0.0;
    }
    kg.max(0.0) * (WATER_C * (boil_c - t_c).max(0.0) + L_VAP) / dt
}

/// Boiling point of water at the scene's air pressure, C (Clausius-Clapeyron, we-planet
/// `boiling_k`); unknown pressure: None with the gap `fire.no_air_pressure`.
pub fn boil_c(s: &mut Scene) -> Option<f64> {
    let Some(p) = s.air_bar.filter(|p| p.is_finite() && *p > 0.0) else {
        s.gap(LinkId::FireActs, "fire.no_air_pressure", s.place);
        return None;
    };
    Some(we_planet::atmosphere::boiling_k(p) - 273.15)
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
            Some(st)
                if src.kind == SourceKind::Campfire && st.stack_h_m > 0.0 && st.log_d_m > 0.0 =>
            {
                let solid = st.log_d_m / (st.log_d_m + st.gap_m.max(0.0));
                let bulk = we_environ::fire::sources::CRIB_RHO * solid;
                (src.fuel_kg.max(0.0) / (bulk * st.stack_h_m))
                    .max(math::PI * math::powi(f.radius_m, 2))
            }
            _ => math::PI * math::powi(f.radius_m.max(0.3), 2),
        },
    }
}

/// Open flame possible, the actor able, and his kind makes fire.
pub fn can_fire(s: &Scene, a: ActorId) -> bool {
    s.fire.fire_ok && s.actor(a).is_some_and(|x| x.able() && x.makes_fire())
}

/// Why he cannot.
pub(super) fn no_fire_reason(s: &Scene, a: ActorId) -> PortFail {
    if s.actor(a).is_some_and(|x| !x.makes_fire()) {
        PortFail::Species
    } else {
        PortFail::NoAir
    }
}

/// Reach to a fire edge: fist reach + body radius.
pub fn reach_m(s: &Scene, a: ActorId) -> f64 {
    geom::FIST_REACH_M + s.actor(a).map_or(0.2, |x| x.r_body())
}

fn in_reach(s: &Scene, a: ActorId, f: &PlaceFire) -> bool {
    s.pos(a)
        .is_some_and(|p| p.dist(f.at) - f.radius_m <= reach_m(s, a))
}

/// A flame at hand: a lit item in a hand or a lit fire in reach.
pub fn flame_at_hand(s: &Scene, a: ActorId) -> bool {
    s.held_items(a)
        .iter()
        .any(|i| s.items.get(i).is_some_and(|x| x.lit() && !x.closed_light))
        || s.fire.fires.values().any(|f| f.lit() && in_reach(s, a, f))
}

fn wood_held(s: &Scene, a: ActorId) -> Vec<ItemId> {
    s.held_items(a)
        .into_iter()
        .filter(|i| s.items.get(i).is_some_and(|x| x.firewood))
        .collect()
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
    ffuel::fine_moisture_pct(
        e.air_c,
        e.humidity,
        e.rain_mm > 0.0 || e.snow_mm > 0.0,
        s.indoors,
    )
}

// ------------------------------------------------------------------ scene start: place fires

/// Place fires of the world (w2 3.4 step 1): hearth role, cook, cold, dark, awake -> derive. A place whose
/// people make no fire has none.
pub fn place_fires_from_world(s: &mut Scene) {
    let kind = s.place_kind;
    let outdoor = !s.indoors;
    let is_room = matches!(kind, Some(PlaceKind::Room) | Some(PlaceKind::Hall));
    let is_kitchen = s.place_tags.contains("kitchen");
    let role = hearths::room_role(
        outdoor,
        s.in_transit,
        is_room,
        is_kitchen,
        s.dwelling_kitchen,
    );
    let cook = s
        .local_min
        .is_some_and(|m| MEALS_MIN.iter().any(|t| (m - t).abs() <= MEAL_MIN));
    let t_out = s.outside.as_ref().or(s.env.as_ref()).map(|e| e.air_c);
    let Some(t_out) = t_out else {
        if role.is_some() {
            s.gap(
                LinkId::FireActs,
                "fire.hearth_air",
                "no outdoor air temperature",
            );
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
    if s.tech == we_contracts::genesis::TechTier::Modern
        && matches!(
            role,
            Some(hearths::FireRole::Kitchen) | Some(hearths::FireRole::RoomHearth)
        )
    {
        s.gap(
            LinkId::FireActs,
            "fire.gas_burner",
            "modern hearth not modelled",
        );
    }
    let people = || s.actors.values().filter(|a| a.alive && a.beast.is_none());
    let nobody_makes_fire = people().next().is_some() && !people().any(|a| a.makes_fire());
    for pf in hearths::derive(role, s.tech, needs, s.fire.fire_ok && !nobody_makes_fire) {
        let (fuel, label) = match pf.role {
            PlaceFireRole::Camp => (HEARTH_LOAD_KG, FireLabel::Campfire),
            PlaceFireRole::Hearth(_) => (HEARTH_LOAD_KG, FireLabel::Hearth),
            PlaceFireRole::Light(_) => match pf.kind {
                SourceKind::Candle => (CANDLE_KG, FireLabel::Candle),
                // lamp oil = 5.46 g/h x burn time (QUT 7780)
                _ => (
                    we_environ::fire::sources::OIL_LAMP_BURN_G_H / 1000.0 * LAMP_BURN_MIN / 60.0,
                    FireLabel::Lamp,
                ),
            },
        };
        let n = s.fire.next_n();
        let at = Xy::new(
            pf.at.0.clamp(0.0, 1.0) * s.side_m,
            pf.at.1.clamp(0.0, 1.0) * s.side_m,
        );
        let moisture = if pf.kind == SourceKind::Campfire {
            hearths::FIREWOOD_MC_PCT
        } else {
            0.0
        };
        s.fire.fires.insert(
            FireId::World(n),
            PlaceFire {
                body: FireBody::Source(new_source(pf.kind, fuel, moisture, pf.lit)),
                at,
                label,
                radius_m: 0.0,
            },
        );
    }
}

/// The building of the scene place (w2 3.4 step 2): this room plus siblings with a known area.
pub fn build_room_fire(s: &mut Scene) {
    let Some(kind) = s.place_kind else { return };
    let Some(use_) = comp::use_of_place(kind) else {
        return;
    };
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
        let Some(u) = comp::use_of_place(k) else {
            continue;
        };
        let Some(area) = area else {
            s.gap(LinkId::FireActs, "fire.sibling_area", pid.0);
            continue;
        };
        let rid = RoomId(i as u32 + 1);
        if b.add_room(rid, area, h, u).is_ok()
            && b.join(here, rid, we_contracts::scales::LinkKind::Door, Some(open))
                .is_ok()
        {
            rooms.insert(pid, rid);
        }
    }
    s.fire.room = Some(RoomFire {
        building: b,
        here,
        rooms,
        lit_told: false,
    });
}

/// \[NEW\] The rooms beside the scene room as the world has them now. A door that changed is told to the building
/// fire; an unchanged one is not, so a door the fire burnt through stays open.
pub fn set_siblings(s: &mut Scene, now: Vec<(PlaceId, PlaceKind, Option<f64>, bool)>) {
    for (pid, _, _, open) in &now {
        let was = s.siblings.iter().find(|x| x.0 == *pid).map(|x| x.3);
        if let (Some(rf), true) = (s.fire.room.as_mut(), was.is_some_and(|w| w != *open)) {
            if let Some(rid) = rf.rooms.get(pid).copied() {
                rf.building.set_door(rf.here, rid, *open);
            }
        }
    }
    s.siblings = now;
}

/// Ignites the room of the scene place; true if it caught.
pub fn ignite_room(s: &mut Scene, at: Option<Xy>) -> bool {
    let Some(rf) = s.fire.room.as_mut() else {
        return false;
    };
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
    let label = if fuel == Fuel::Grass {
        FireLabel::BurningGrass
    } else {
        FireLabel::RoomFire
    };
    for i in 0..n {
        for j in 0..n {
            let c = Xy::new((f64::from(i) + 0.5) * step, (f64::from(j) + 0.5) * step);
            let under = burning_at.is_some_and(|p| {
                (p.x - c.x).abs() <= step / 2.0 + 1e-9 && (p.y - c.y).abs() <= step / 2.0 + 1e-9
            });
            let burning = under && moisture < fuel.mx_pct();
            let cell = FireCell {
                fuel,
                moisture_pct: moisture,
                area_m2: step * step,
                sheltered,
                state: if burning {
                    CellState::Burning
                } else {
                    CellState::Unlit
                },
                burn_s: 0.0,
            };
            s.fire.fires.insert(
                FireId::Grass(i, j),
                PlaceFire {
                    body: FireBody::Cell(cell),
                    at: c,
                    label,
                    radius_m: math::sqrt(step * step / math::PI),
                },
            );
            if i + 1 < n {
                s.fire
                    .cell_links
                    .push((FireId::Grass(i, j), FireId::Grass(i + 1, j), 90.0, step));
            }
            if j + 1 < n {
                s.fire
                    .cell_links
                    .push((FireId::Grass(i, j), FireId::Grass(i, j + 1), 0.0, step));
            }
        }
    }
    if burning_at.is_none() {
        // a hazard fire: the cell nearest the arena centre burns
        let mid = (n / 2, n / 2);
        if let Some(PlaceFire {
            body: FireBody::Cell(c),
            ..
        }) = s.fire.fires.get_mut(&FireId::Grass(mid.0, mid.1))
        {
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
    let Some(st) = w.state.sites.get(site) else {
        return;
    };
    // The hazards link starts after this one, so `hazards::window` has no ledger offset yet: the
    // start is converted here.
    let at = st.ledger_minute(w.state.epoch, s.start);
    // A fire that has burnt out before the scene starts is not lit again (not listed).
    let fires = crate::hazards::place_fires(w, site, at);
    let Some(bp) = fires.get(&s.place) else {
        return;
    };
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
        let Some(af) = s.fire.aflame.get_mut(&a) else {
            continue;
        };
        af.left_s -= dt;
        let fid = af.fire;
        let left = af.left_s;
        let lit = s.fire.fires.get(&fid).is_some_and(|f| f.lit());
        if left <= 0.0 || !lit {
            s.fire.aflame.remove(&a);
            s.fire.carried.remove(&fid);
            if let Some(PlaceFire {
                body: FireBody::Source(src),
                ..
            }) = s.fire.fires.get_mut(&fid)
            {
                if src.lit {
                    src.lit = false;
                    out.push(
                        SceneEvent::new(
                            SceneEventKind::FireOut {
                                fire: fid,
                                cause: FireOutCause::BurntOut,
                            },
                            Some(a),
                            moment,
                        )
                        .on(Target::Fire(fid)),
                    );
                }
            }
        }
    }
    out
}

/// Lit things burn down (w2 3.4 resolve 3), in a hand, on the ground or in a bag: torches and candles are used
/// up, a lamp goes out and is filled again (gap `fire.lamp_refilled`: nobody counts the oil).
fn burn_down(s: &mut Scene) -> Vec<SceneEvent> {
    let dt = s.step_s;
    let moment = s.moment;
    let mut out = Vec::new();
    let ids: Vec<ItemId> = s
        .items
        .values()
        .filter(|i| i.lit() && i.burn_min.is_some())
        .map(|i| i.id)
        .collect();
    for i in ids {
        let Some(x) = s.items.get_mut(&i) else {
            continue;
        };
        x.burnt_s += dt;
        if !x.burnt_out() {
            continue;
        }
        let holder = x.holder;
        if x.torch || x.spec == "candle" {
            s.effects.push(Effect::ItemState {
                item: i,
                from: None,
                to: ItemState::Broken,
            });
            s.consume(i);
        } else {
            x.state = ItemState::Whole;
            x.burnt_s = 0.0;
            let spec = x.spec.clone();
            s.effects.push(Effect::ItemState {
                item: i,
                from: None,
                to: ItemState::Whole,
            });
            s.gap(LinkId::FireActs, "fire.lamp_refilled", spec);
        }
        out.push(
            SceneEvent::new(
                SceneEventKind::FireOut {
                    fire: FireId::Hand(i),
                    cause: FireOutCause::BurntOut,
                },
                holder,
                moment,
            )
            .on(Target::Item(i)),
        );
    }
    out
}

fn say_once(s: &mut Scene, line: FireLine, out: &mut Vec<SceneEvent>) {
    if s.fire.said.insert(line) {
        out.push(SceneEvent::new(
            SceneEventKind::FireLine(line),
            None,
            s.moment,
        ));
    }
}

/// Building step, room source and smoke / CO (w2 3.4 resolve 4-6, bug 7.7 fixed).
fn room_step(s: &mut Scene) -> Vec<SceneEvent> {
    let dt = s.step_s;
    let mut out = Vec::new();
    let air = s.air_c().zip(s.air_bar.map(|p| 1000.0 * p));
    let Some(rf) = s.fire.room.as_mut() else {
        return out;
    };
    let before: BTreeMap<RoomId, RoomPhase> = rf
        .building
        .rooms
        .iter()
        .map(|(k, r)| (*k, r.phase))
        .collect();
    let stepped = if rf.any_burning() {
        rf.building.step(dt).err()
    } else {
        None
    };
    let here = rf.here;
    let mut lines = Vec::new();
    for (id, r) in &rf.building.rooms {
        let was = before.get(id).copied().unwrap_or(RoomPhase::Unlit);
        if !was.burning() && r.phase.burning() {
            lines.push(if *id == here {
                FireLine::FromBehindDoor
            } else {
                FireLine::BehindWall
            });
        }
        if *id == here && r.phase == RoomPhase::Full && was != RoomPhase::Full {
            lines.push(FireLine::Flashover);
        }
    }
    // the room as a fire source of the scene
    let room = rf.building.rooms.get(&here).cloned();
    let released = rf.released();
    let smoke_here = air.and_then(|(air_c, hpa)| rf.building.smoke_of(here, air_c, hpa).ok());
    if released && air.is_none() {
        // how much gas the smoke is in depends on the air: no smoke is invented
        s.gap(LinkId::FireActs, "fire.smoke_no_air", s.place);
    }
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
            let mut src = FireSource::new(
                SourceKind::Campfire,
                ((r.e_total_j - r.e_rel_j).max(0.0) / ncv).max(1e-6),
            );
            src.power_w = Some(q);
            src.burn_kg_h = Some(q / ncv * 3600.0);
            src.lit = q > 0.0;
            let at = s
                .fire
                .ign_at
                .unwrap_or(Xy::new(s.side_m / 2.0, s.side_m / 2.0));
            let radius = math::sqrt(r.burning_area_m2().max(0.0) / math::PI);
            let was_lit = s.fire.fires.get(&FireId::Room).is_some_and(|f| f.lit());
            s.fire.fires.insert(
                FireId::Room,
                PlaceFire {
                    body: FireBody::Source(src),
                    at,
                    label: FireLabel::RoomFire,
                    radius_m: radius,
                },
            );
            if !was_lit && q > 0.0 {
                let told = s
                    .fire
                    .room
                    .as_mut()
                    .is_some_and(|rf| std::mem::take(&mut rf.lit_told));
                if !told {
                    out.push(
                        SceneEvent::new(
                            SceneEventKind::FireLit { fire: FireId::Room },
                            None,
                            s.moment,
                        )
                        .on(Target::House),
                    );
                }
            }
        } else {
            // A fire that went out before it gave heat: the next ignition is a new one.
            if let Some(rf) = s.fire.room.as_mut() {
                rf.lit_told = false;
            }
            if let Some(PlaceFire {
                body: FireBody::Source(src),
                ..
            }) = s.fire.fires.get_mut(&FireId::Room)
            {
                if src.lit {
                    src.lit = false;
                    out.push(
                        SceneEvent::new(
                            SceneEventKind::FireOut {
                                fire: FireId::Room,
                                cause: FireOutCause::BurntOut,
                            },
                            None,
                            s.moment,
                        )
                        .on(Target::House),
                    );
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
            (Some(sm), true) => {
                *fed += smoke::fed_rate_per_min(sm.co_ppm.unwrap_or(0.0)) * dt / 60.0
            }
            _ => *fed *= decay,
        }
        let f = *fed;
        if f >= 1.0 && alive && on && !s.fire.down.contains(&a) {
            s.fire.down.insert(a);
            if let Some(x) = s.actor_mut(a) {
                x.unconscious = true;
                if !in_water && matches!(x.posture, Posture::Stand | Posture::Kneel | Posture::Sit)
                {
                    x.posture = Posture::LieDown;
                }
            }
            out.push(SceneEvent::new(SceneEventKind::CoDown, Some(a), s.moment));
        } else if f < 1.0 && !s.fire.down.is_empty() {
            // The CO faint of a body that came below FED 1 is over: a later smoke episode can fell him again.
            s.fire.down.remove(&a);
        }
    }
    out
}

/// \[NEW\] Items on the ground inside a burning cell or above the piloted-ignition flux catch (w2 8).
fn ground_items_catch(s: &mut Scene) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let q_ig = s.config.item_ignition_kw_m2;
    let ids: Vec<ItemId> = s
        .items
        .values()
        .filter(|i| i.holder.is_none() && i.at.is_some() && !i.lit())
        .map(|i| i.id)
        .collect();
    if ids.is_empty() {
        return out;
    }
    let Some(air) = s.air_c() else {
        s.gap(LinkId::FireActs, "fire.items.air_c", s.place);
        return out;
    };
    for i in ids {
        let Some(it) = s.items.get(&i).cloned() else {
            continue;
        };
        let Some(p) = it.at else { continue };
        let Some(mat) = it.material.clone() else {
            continue;
        };
        let Some(model) = ffuel::burn_model(we_environ::materials::table(), &mat) else {
            continue;
        };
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
        if !inside && q < q_ig {
            continue;
        }
        // unknown pressure: how long the water in it takes to boil off is not known, nothing catches
        let Some(boil) = boil_c(s) else { return out };
        if ffuel::catches(
            &model,
            s.step_s,
            o2_pct(s),
            air,
            it.water_share().unwrap_or(1.0),
            boil,
        ) {
            let n = s.fire.next_n();
            let fid = FireId::Thing(n);
            let mut src = new_source(
                SourceKind::Campfire,
                it.mass_kg,
                100.0 * it.water_share().unwrap_or(0.0),
                true,
            );
            src.stack = Some(DEFAULT_STACK);
            s.fire.fires.insert(
                fid,
                PlaceFire {
                    body: FireBody::Source(src),
                    at: p,
                    label: FireLabel::BurningThing,
                    radius_m: 0.0,
                },
            );
            s.consume(i);
            out.push(
                SceneEvent::new(SceneEventKind::FireLit { fire: fid }, None, s.moment)
                    .on(Target::Item(i)),
            );
        }
    }
    out
}

/// The fire-acts link.
pub struct FireActsLink;

#[cfg(test)]
mod tests;

mod lighting_fires;
use lighting_fires::*;

mod quench_flee_ports;
pub use quench_flee_ports::*;
