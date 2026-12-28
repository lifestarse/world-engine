//! Compartment fire in a building (s09 2.8, 3.17; `fire_spread.py`): EN 1991-1-2 annex E heat release curve,
//! spread between rooms through openings, stairs, open doors and burnt-through doors, smoke per open group,
//! water cooling and smothering.

use super::smoke::smoke_in_room;
use super::fuel::wood_ncv_mj_kg;
use super::{FireEvent, FireEventKind, FireTarget, RoomId};
use crate::error::{fin, positive, EnvResult, EnvironError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::env::SmokeAt;
use we_contracts::keys::PlaceId;
use we_contracts::scales::{DoorState, LinkKind, PlaceKind};
use we_contracts::space::PlaceGraph;

/// Combustion factor m (EN 1991-1-2 E.3).
pub const COMBUSTION_M: f64 = 0.8;
/// Share of the energy released before decay (EN 1991-1-2 E.4).
pub const DECAY_SHARE: f64 = 0.7;
/// Burn-through of a closed 40 mm wooden door, s: 0.040 m / (0.65 mm/min) (DIN 18101; EN 1995-1-2 beta0) = 3692 s.
pub const DOOR_BURN_S: f64 = 0.040 / (0.65e-3 / 60.0);
/// Room ceiling per stature: 2.5 m at 1.71 m.
/// \[NEW\] The decay tail is exponential and never ends exactly: a room is out when less than this share of its
/// fire energy is left (the Python port waits for 1e-6 J).
pub const OUT_SHARE: f64 = 1e-3;
pub const CEILING_PER_STATURE: f64 = 2.5 / 1.71;
pub const WATER_C_J_KG: f64 = 4186.0;
pub const WATER_LATENT_J_KG: f64 = 2.257e6;

/// Use of a room (EN 1991-1-2 tables E.4, E.5).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomUse {
    Dwelling,
    Hospital,
    Hotel,
    Library,
    Office,
    School,
    Shop,
    Theatre,
    Transport,
}

impl RoomUse {
    /// (fire load J/m2, t_alpha s, RHR_f W/m2).
    pub fn params(self) -> (f64, f64, f64) {
        match self {
            RoomUse::Dwelling => (780e6, 300.0, 250e3),
            RoomUse::Hospital => (230e6, 300.0, 250e3),
            RoomUse::Hotel => (310e6, 300.0, 250e3),
            RoomUse::Library => (1500e6, 150.0, 500e3),
            RoomUse::Office => (420e6, 300.0, 250e3),
            RoomUse::School => (285e6, 300.0, 250e3),
            RoomUse::Shop => (600e6, 150.0, 250e3),
            RoomUse::Theatre => (300e6, 150.0, 500e3),
            RoomUse::Transport => (100e6, 600.0, 250e3),
        }
    }
}

/// Use of a place kind: room and hall dwelling, stairs and station transport, shop and market shop, clinic
/// hospital, work office; others are not fire rooms.
pub fn use_of_place(k: PlaceKind) -> Option<RoomUse> {
    match k {
        PlaceKind::Room | PlaceKind::Hall => Some(RoomUse::Dwelling),
        PlaceKind::Stairs | PlaceKind::Station => Some(RoomUse::Transport),
        PlaceKind::Shop | PlaceKind::Market => Some(RoomUse::Shop),
        PlaceKind::Clinic => Some(RoomUse::Hospital),
        PlaceKind::Work => Some(RoomUse::Office),
        _ => None,
    }
}

/// Phase of a room fire.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomPhase {
    Unlit,
    Growing,
    Full,
    Decay,
    Out,
}

impl RoomPhase {
    pub fn burning(self) -> bool {
        matches!(self, RoomPhase::Growing | RoomPhase::Full | RoomPhase::Decay)
    }
}

/// One room.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FireRoom {
    pub area_m2: f64,
    pub height_m: f64,
    pub use_: RoomUse,
    pub e_total_j: f64,
    pub e_rel_j: f64,
    pub t_s: f64,
    pub phase: RoomPhase,
    pub full_s: f64,
    pub q_w: f64,
}

impl FireRoom {
    pub fn q_max_w(&self) -> f64 {
        self.use_.params().2 * self.area_m2
    }
    /// Burning area, m2: Q / RHR_f, at most the floor.
    pub fn burning_area_m2(&self) -> f64 {
        self.area_m2.min(self.q_w / self.use_.params().2)
    }
    /// Fuel left to burn: more than OUT_SHARE of the fire energy remains. A room that burnt out on its own
    /// (released >= (1 - OUT_SHARE) E_total) is spent and cannot be relit or caught again.
    pub fn has_fuel(&self) -> bool {
        self.e_rel_j < self.e_total_j * (1.0 - OUT_SHARE)
    }
}

/// A link between rooms.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoomLink {
    pub a: RoomId,
    pub b: RoomId,
    pub kind: LinkKind,
    /// Doors: open or closed.
    pub door_open: Option<bool>,
}

impl RoomLink {
    fn open(&self) -> bool {
        matches!(self.kind, LinkKind::Opening | LinkKind::Stairs) || self.door_open == Some(true)
    }
    fn spreads(&self) -> bool {
        matches!(self.kind, LinkKind::Opening | LinkKind::Stairs | LinkKind::Door)
    }
}

/// A building on fire.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct BuildingFire {
    pub t_s: f64,
    pub rooms: BTreeMap<RoomId, FireRoom>,
    pub links: Vec<RoomLink>,
}

fn room_ev(t: f64, kind: FireEventKind, r: RoomId) -> FireEvent {
    FireEvent { t_s: t, kind, target: FireTarget::Room(r), from: None }
}

impl BuildingFire {
    pub fn new() -> BuildingFire {
        BuildingFire::default()
    }

    pub fn add_room(&mut self, id: RoomId, area_m2: f64, height_m: f64, use_: RoomUse) -> EnvResult<()> {
        positive(area_m2, "room.area_m2")?;
        positive(height_m, "room.height_m")?;
        if self.rooms.contains_key(&id) {
            return Err(EnvironError::Refused { what: "add_room", why: "duplicate room" });
        }
        let e_total = COMBUSTION_M * use_.params().0 * area_m2;
        self.rooms.insert(id, FireRoom { area_m2, height_m, use_, e_total_j: e_total, e_rel_j: 0.0, t_s: 0.0, phase: RoomPhase::Unlit, full_s: 0.0, q_w: 0.0 });
        Ok(())
    }

    pub fn join(&mut self, a: RoomId, b: RoomId, kind: LinkKind, door_open: Option<bool>) -> EnvResult<()> {
        if a == b {
            return Err(EnvironError::Refused { what: "join", why: "a room cannot join itself" });
        }
        self.links.push(RoomLink { a, b, kind, door_open });
        Ok(())
    }

    /// Open or close the doors between two rooms.
    pub fn set_door(&mut self, a: RoomId, b: RoomId, open: bool) {
        for l in &mut self.links {
            if l.kind == LinkKind::Door && ((l.a == a && l.b == b) || (l.a == b && l.b == a)) {
                l.door_open = Some(open);
            }
        }
    }

    /// Fire starts in a room (growth from zero). Burning or spent rooms are unchanged; true if it started.
    pub fn ignite(&mut self, id: RoomId) -> EnvResult<bool> {
        let r = self.rooms.get_mut(&id).ok_or(EnvironError::Unknown { what: "room", id: id.0.to_string() })?;
        if matches!(r.phase, RoomPhase::Unlit | RoomPhase::Out) && r.has_fuel() {
            r.phase = RoomPhase::Growing;
            r.t_s = 0.0;
            return Ok(true);
        }
        Ok(false)
    }

    fn advance(r: &mut FireRoom, dt: f64) -> Option<FireEventKind> {
        if !r.phase.burning() {
            r.q_w = 0.0;
            return None;
        }
        let (_, t_alpha, _) = r.use_.params();
        let qmax = r.q_max_w();
        r.t_s += dt;
        let mut became = None;
        let mut q = match r.phase {
            RoomPhase::Growing => {
                let q = 1e6 * (r.t_s / t_alpha) * (r.t_s / t_alpha);
                if q >= qmax {
                    r.phase = RoomPhase::Full;
                    became = Some(FireEventKind::RoomFull);
                    qmax
                } else {
                    q
                }
            }
            RoomPhase::Full => {
                r.full_s += dt;
                qmax
            }
            _ => {
                let rest = r.e_total_j * (1.0 - DECAY_SHARE);
                if rest > 0.0 {
                    qmax * ((r.e_total_j - r.e_rel_j) / rest).max(0.0)
                } else {
                    0.0
                }
            }
        };
        r.e_rel_j = r.e_total_j.min(r.e_rel_j + q * dt);
        if matches!(r.phase, RoomPhase::Growing | RoomPhase::Full) && r.e_rel_j >= DECAY_SHARE * r.e_total_j {
            r.phase = RoomPhase::Decay;
            became = Some(FireEventKind::RoomDecay);
        }
        if r.e_rel_j >= r.e_total_j * (1.0 - OUT_SHARE) {
            r.phase = RoomPhase::Out;
            q = 0.0;
            became = Some(FireEventKind::RoomOut);
        }
        r.q_w = q;
        became
    }

    fn link_burns(&self, l: &RoomLink, src: RoomId) -> bool {
        let Some(s) = self.rooms.get(&src) else { return false };
        if !l.spreads() || !matches!(s.phase, RoomPhase::Full | RoomPhase::Decay) {
            return false;
        }
        l.open() || s.full_s >= DOOR_BURN_S
    }

    /// Advance dt seconds.
    pub fn step(&mut self, dt_s: f64) -> EnvResult<Vec<FireEvent>> {
        positive(dt_s, "dt_s")?;
        let t_end = self.t_s + dt_s;
        let mut events = Vec::new();
        for (id, r) in self.rooms.iter_mut() {
            if let Some(k) = BuildingFire::advance(r, dt_s) {
                events.push(room_ev(t_end, k, *id));
            }
        }
        let mut caught = Vec::new();
        for l in &self.links {
            for (a, b) in [(l.a, l.b), (l.b, l.a)] {
                let (Some(_), Some(rb)) = (self.rooms.get(&a), self.rooms.get(&b)) else { continue };
                if matches!(rb.phase, RoomPhase::Unlit | RoomPhase::Out) && rb.has_fuel() && self.link_burns(l, a) {
                    caught.push((b, a));
                }
            }
        }
        caught.sort();
        caught.dedup_by_key(|x| x.0);
        for (b, a) in caught {
            if let Some(r) = self.rooms.get_mut(&b) {
                if matches!(r.phase, RoomPhase::Unlit | RoomPhase::Out) {
                    r.phase = RoomPhase::Growing;
                    r.t_s = 0.0;
                    events.push(FireEvent { t_s: t_end, kind: FireEventKind::RoomSpread, target: FireTarget::Room(b), from: Some(FireTarget::Room(a)) });
                }
            }
        }
        self.t_s = t_end;
        Ok(events)
    }

    /// Open-connected groups (union-find over openings, stairs and open doors): room -> group root (lowest id).
    pub fn groups(&self) -> BTreeMap<RoomId, RoomId> {
        let mut parent: BTreeMap<RoomId, RoomId> = self.rooms.keys().map(|k| (*k, *k)).collect();
        fn find(p: &mut BTreeMap<RoomId, RoomId>, mut x: RoomId) -> RoomId {
            while let Some(&up) = p.get(&x) {
                if up == x {
                    break;
                }
                let grand = p.get(&up).copied().unwrap_or(up);
                p.insert(x, grand);
                x = up;
            }
            x
        }
        for l in &self.links {
            if parent.contains_key(&l.a) && parent.contains_key(&l.b) && l.open() {
                let (ra, rb) = (find(&mut parent, l.a), find(&mut parent, l.b));
                if ra != rb {
                    parent.insert(ra.max(rb), ra.min(rb));
                }
            }
        }
        let keys: Vec<RoomId> = parent.keys().copied().collect();
        keys.into_iter().map(|k| (k, find(&mut parent, k))).collect()
    }

    /// Smoke and CO in a room: everything burnt in its open group (energy / wood NCV(0)) over the group volume,
    /// in air of 'air_c' and 'pressure_hpa'.
    pub fn smoke_of(&self, id: RoomId, air_c: f64, pressure_hpa: f64) -> EnvResult<SmokeAt> {
        let g = self.groups();
        let root = *g.get(&id).ok_or(EnvironError::Unknown { what: "room", id: id.0.to_string() })?;
        let (mut e, mut vol) = (0.0, 0.0);
        for (r, gr) in &g {
            if *gr == root {
                if let Some(x) = self.rooms.get(r) {
                    e += x.e_rel_j;
                    vol += x.area_m2 * x.height_m;
                }
            }
        }
        Ok(smoke_in_room(e / (wood_ncv_mj_kg(0.0) * 1e6), vol, air_c, pressure_hpa))
    }

    /// Put a room out: water cooling power >= Q, or a covered area >= the burning area. True if put out.
    pub fn extinguish(&mut self, id: RoomId, cooling_w: f64, cover_m2: f64) -> EnvResult<bool> {
        let r = self.rooms.get_mut(&id).ok_or(EnvironError::Unknown { what: "room", id: id.0.to_string() })?;
        if !r.phase.burning() {
            return Ok(false);
        }
        let ok = (cooling_w > 0.0 && cooling_w >= r.q_w) || (cover_m2 > 0.0 && cover_m2 >= r.burning_area_m2());
        if ok {
            r.phase = RoomPhase::Out;
            r.q_w = 0.0;
            r.t_s = 0.0;
            r.full_s = 0.0;
        }
        Ok(ok)
    }

    /// Throw water on a room: cooling P = m (4186 (T_boil - T_w) + 2.257e6) / s, T_boil of the place's pressure.
    pub fn apply_water(&mut self, id: RoomId, water_kg: f64, water_c: f64, seconds: f64, t_boil_c: f64) -> EnvResult<bool> {
        let s = positive(seconds, "seconds")?;
        let t = fin(water_c, "water_c")?;
        let boil = fin(t_boil_c, "t_boil_c")?;
        let p = water_kg.max(0.0) * (WATER_C_J_KG * (boil - t).max(0.0) + WATER_LATENT_J_KG) / s;
        self.extinguish(id, p, 0.0)
    }

    pub fn burning_rooms(&self) -> Vec<RoomId> {
        self.rooms.iter().filter(|(_, r)| r.phase.burning()).map(|(k, _)| *k).collect()
    }

    /// \[NEW\] A building fire from a place graph (s09 8): every place with an area and a fire use becomes a room
    /// (ceiling from the stature), links become spread links, door links take their door state.
    pub fn from_place_graph(g: &PlaceGraph, stature_m: f64) -> EnvResult<(BuildingFire, BTreeMap<PlaceId, RoomId>)> {
        let mut f = BuildingFire::new();
        let mut map = BTreeMap::new();
        let h = CEILING_PER_STATURE * positive(stature_m, "stature_m")?;
        let mut places: Vec<_> = g.places.iter().collect();
        places.sort_by_key(|p| p.id);
        for p in places {
            if let (Some(a), Some(u)) = (p.area_m2, use_of_place(p.kind)) {
                if a > 0.0 {
                    let rid = RoomId(map.len() as u32);
                    f.add_room(rid, a, h, u)?;
                    map.insert(p.id, rid);
                }
            }
        }
        for l in &g.links {
            let (Some(a), Some(b)) = (map.get(&l.a), map.get(&l.b)) else { continue };
            let open = l.door_id.and_then(|d| g.doors.iter().find(|x| x.id == d)).map(|d| d.state == DoorState::Open);
            f.join(*a, *b, l.kind, if l.kind == LinkKind::Door { Some(open.unwrap_or(false)) } else { None })?;
        }
        Ok((f, map))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_rooms(kind: LinkKind, open: Option<bool>) -> BuildingFire {
        let mut b = BuildingFire::new();
        b.add_room(RoomId(0), 12.0, 2.5, RoomUse::Dwelling).unwrap();
        b.add_room(RoomId(1), 12.0, 2.5, RoomUse::Dwelling).unwrap();
        b.join(RoomId(0), RoomId(1), kind, open).unwrap();
        b
    }

    #[test]
    fn curve_and_energy_bound() {
        let mut b = two_rooms(LinkKind::Opening, None);
        assert!(b.ignite(RoomId(0)).unwrap());
        let mut saw_full = false;
        let mut saw_spread = false;
        for _ in 0..4000 {
            for e in b.step(10.0).unwrap() {
                saw_full |= e.kind == FireEventKind::RoomFull;
                saw_spread |= e.kind == FireEventKind::RoomSpread;
            }
            for r in b.rooms.values() {
                assert!(r.e_rel_j <= r.e_total_j + 1e-6, "I9: released <= total");
            }
        }
        assert!(saw_full && saw_spread);
        assert!(b.rooms.values().all(|r| r.phase == RoomPhase::Out));
        // flashover time of a dwelling of 12 m2: Q_max = 3 MW -> t = 300 sqrt(3) = 520 s
        let mut c = two_rooms(LinkKind::Opening, None);
        c.ignite(RoomId(0)).unwrap();
        let mut t_full = None;
        for i in 1..=100 {
            if c.step(10.0).unwrap().iter().any(|e| e.kind == FireEventKind::RoomFull) {
                t_full = Some(i as f64 * 10.0);
                break;
            }
        }
        assert!((t_full.unwrap() - 520.0).abs() <= 10.0);
    }

    #[test]
    fn spent_room_is_not_relit() {
        let mut b = two_rooms(LinkKind::Opening, None);
        b.ignite(RoomId(0)).unwrap();
        let mut spreads: BTreeMap<RoomId, u32> = BTreeMap::new();
        let mut outs: BTreeMap<RoomId, u32> = BTreeMap::new();
        for _ in 0..4000 {
            for e in b.step(10.0).unwrap() {
                let FireTarget::Room(r) = e.target else { continue };
                match e.kind {
                    FireEventKind::RoomSpread => *spreads.entry(r).or_default() += 1,
                    FireEventKind::RoomOut => *outs.entry(r).or_default() += 1,
                    _ => {}
                }
            }
        }
        assert_eq!(spreads.get(&RoomId(0)), None, "the first room was lit by hand, never caught again");
        assert_eq!(spreads.get(&RoomId(1)), Some(&1));
        assert_eq!(outs.get(&RoomId(0)), Some(&1));
        assert_eq!(outs.get(&RoomId(1)), Some(&1));
        assert!(b.rooms.values().all(|r| !r.has_fuel() && r.phase == RoomPhase::Out));
        assert!(!b.ignite(RoomId(0)).unwrap(), "a spent room cannot be relit");
    }

    #[test]
    fn closed_door_holds_until_burnt_through() {
        assert!((DOOR_BURN_S - 3692.3).abs() < 0.1);
        // EN 1991-1-2 full phase of a dwelling lasts 0.56 q_f / RHR_f ~ 1750 s < 3692 s: a closed door holds
        let mut b = two_rooms(LinkKind::Door, Some(false));
        b.ignite(RoomId(0)).unwrap();
        for _ in 0..2000 {
            assert!(!b.step(5.0).unwrap().iter().any(|e| e.kind == FireEventKind::RoomSpread));
        }
        assert_eq!(b.rooms[&RoomId(1)].phase, RoomPhase::Unlit);
        // a forced long full phase burns through
        let mut c = two_rooms(LinkKind::Door, Some(false));
        c.ignite(RoomId(0)).unwrap();
        if let Some(r) = c.rooms.get_mut(&RoomId(0)) {
            r.phase = RoomPhase::Full;
            r.full_s = DOOR_BURN_S;
        }
        assert!(c.step(1.0).unwrap().iter().any(|e| e.kind == FireEventKind::RoomSpread));
        let g = b.groups();
        assert_ne!(g[&RoomId(0)], g[&RoomId(1)], "a closed door separates smoke groups");
        b.set_door(RoomId(0), RoomId(1), true);
        let g = b.groups();
        assert_eq!(g[&RoomId(0)], g[&RoomId(1)]);
        assert!(b.smoke_of(RoomId(1), 20.0, 1013.25).unwrap().g_m3 > 0.0);
    }

    #[test]
    fn water_puts_out_small_fire() {
        let mut b = two_rooms(LinkKind::Door, Some(false));
        b.ignite(RoomId(0)).unwrap();
        b.step(30.0).unwrap();
        // 10 kW at 30 s; 1 kg of water in 10 s absorbs ~0.26 MW
        assert!(b.apply_water(RoomId(0), 1.0, 15.0, 10.0, 100.0).unwrap());
        assert!(b.burning_rooms().is_empty());
        assert!(!b.extinguish(RoomId(0), 1e9, 0.0).unwrap(), "already out");
        assert!(b.ignite(RoomId(0)).unwrap(), "fuel left: can be relit");
        assert_eq!(use_of_place(PlaceKind::Street), None);
        assert_eq!(use_of_place(PlaceKind::Market), Some(RoomUse::Shop));
    }
}
