//! Doors (s09 3.4): the state machine, keys, action times (MTM-1), break-in strength, sound insulation,
//! door sound levels \[NEW\] and sound propagation across the place graph \[NEW\].

use crate::graph::SiteMap;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_body::timing::{DOOR_CLOSE_S, DOOR_OPEN_S, KEY_IN_LOCK_S, RING_S};
use we_contracts::genesis::TechTier;
use we_contracts::keys::DoorId;
use we_contracts::scales::{DoorKind, DoorState, FastenerKind, LinkKind};
use we_contracts::space::{Door, Link, PlaceGraph};
use we_core::gap::{Gap, Known};
use we_core::id::{ActorId, ItemId, PlaceId};
use we_core::math;
use we_environ::dwelling::{Build, WallMat};

/// One attempt to break a door costs a round, s (ROUND_S).
pub const BREAK_S: f64 = 3.0;
/// Fine-hands floor of manual actions [unverified].
pub const MANUAL_FLOOR: f64 = 0.1;
/// Fine-hand factor of the default adult (body_ref fine_motor at 30 y).
pub const ADULT_FINE: f64 = 0.99;

/// A verb on a door.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoorVerb {
    Open,
    Close,
    Slam,
    Lock,
    Unlock,
    Knock,
    Ring,
    LookOut,
    Break,
}

/// Why a door verb failed.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoorFail {
    Locked,
    AlreadyOpen,
    AlreadyClosed,
    NoLock,
    Open,
    AlreadyLocked,
    NoKey,
    NotLocked,
    NoBell,
    Blind,
    StrengthUnset,
    Held,
    NoForce,
}

/// Kind of a door sound.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoorSoundKind {
    Knock,
    Slam,
    Ring,
    Break,
}

/// What a door verb needs to know of the actor.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct DoorActor {
    pub actor: Option<ActorId>,
    /// Doors the actor holds keys for (from held items 'key:<door id>', see 'keys_from_specs').
    pub keys: Vec<DoorId>,
    pub force_n: Option<f64>,
    /// Inside the locked space (bolts need no key).
    pub inside: bool,
    /// Fine-hand factor 0..1; None = no body view (gap "space.door.body_view").
    pub fine_hands: Option<f64>,
}

impl DoorActor {
    /// The default adult inside with no keys.
    pub fn adult() -> DoorActor {
        DoorActor {
            actor: None,
            keys: vec![],
            force_n: None,
            inside: true,
            fine_hands: Some(ADULT_FINE),
        }
    }
    pub fn has_key(&self, d: DoorId) -> bool {
        self.keys.contains(&d)
    }
}

/// Door ids named by key items: spec "key:<door id text>".
pub fn keys_from_specs<'a>(specs: impl IntoIterator<Item = &'a str>) -> Vec<DoorId> {
    let mut v: Vec<DoorId> = specs
        .into_iter()
        .filter_map(|s| s.strip_prefix("key:"))
        .filter_map(|t| t.parse::<DoorId>().ok())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// \[NEW\] Items (chests) named by key items: spec "key:<item id text>".
pub fn item_keys_from_specs<'a>(specs: impl IntoIterator<Item = &'a str>) -> Vec<ItemId> {
    let mut v: Vec<ItemId> = specs
        .into_iter()
        .filter_map(|s| s.strip_prefix("key:"))
        .filter_map(|t| t.parse::<ItemId>().ok())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Outcome of a door verb.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DoorOutcome {
    pub ok: bool,
    pub reason: Option<DoorFail>,
    pub from: DoorState,
    pub state: DoorState,
    pub sound: Option<(DoorSoundKind, Option<f64>)>,
    pub cost_s: Known<f64>,
    pub gaps: Vec<Gap>,
    /// Break only: the force and the strength it met.
    pub strength_n: Option<f64>,
}

/// Seconds of a door verb by MTM-1 (we_body timing) divided by the fine-hand factor; 'by_key' for a lock
/// worked with a key from outside. Knock and look-out have no time data (gap).
pub fn door_seconds(verb: DoorVerb, fine_hands: Option<f64>, by_key: bool) -> Known<f64> {
    if verb == DoorVerb::Break {
        return Known::Value(BREAK_S);
    }
    let base = match verb {
        DoorVerb::Open => DOOR_OPEN_S,
        DoorVerb::Close | DoorVerb::Slam => DOOR_CLOSE_S,
        DoorVerb::Lock | DoorVerb::Unlock => {
            if by_key {
                KEY_IN_LOCK_S
            } else {
                DOOR_CLOSE_S
            }
        }
        DoorVerb::Ring => RING_S,
        DoorVerb::Knock | DoorVerb::LookOut => return Known::Gap(Gap::new("space.door.no_time")),
        DoorVerb::Break => BREAK_S,
    };
    match fine_hands {
        None => Known::Gap(Gap::new("space.door.body_view")),
        Some(f) if f.is_finite() => Known::Value(base / f.max(MANUAL_FLOOR)),
        Some(_) => Known::Gap(Gap::new("space.door.hand_function")),
    }
}

/// Withdrawal strength of the door fastening, N. Screws: F = n 108.24 G^2 D_mm L_mm (Wood Handbook
/// FPL-GTR-190/282 ch. 8 eq. 8-10a, k = 15 700 lbf/in2 x 4.448/645.16); nails and spikes: F = n 54.12
/// G^2.5 D_mm L_mm (eq. 8-1, SI); pegs and straps are treated as nails [unverified]. An upper estimate
/// (bolt timber, leaf not modelled). Windows -> gap (glass strength unknown). The legacy 'screws' field is
/// used when no fastener is set.
pub fn door_strength_n(d: &Door, g_wood: Option<f64>) -> Known<f64> {
    if d.kind == DoorKind::Window {
        return Known::Gap(Gap::new("space.door.strength.glass").about(d.id));
    }
    if let Some(s) = d.strength_n {
        return Known::Value(s);
    }
    let Some(g) = g_wood.or(d.wood_g).filter(|g| g.is_finite() && *g > 0.0) else {
        return Known::Gap(Gap::new("space.door.strength.wood_g").about(d.id));
    };
    let (kind, n, dm, lm) = match (&d.fastener, &d.screws) {
        (Some(f), _) => (f.kind, f.n, f.d_m, f.l_m),
        (None, Some(s)) => (FastenerKind::Screw, s.0, s.1, s.2),
        (None, None) => return Known::Gap(Gap::new("space.door.strength.fastener").about(d.id)),
    };
    let (dmm, lmm) = (dm * 1000.0, lm * 1000.0);
    let per = match kind {
        FastenerKind::Screw => 108.24 * g * g * dmm * lmm,
        FastenerKind::Nail | FastenerKind::Spike | FastenerKind::Peg | FastenerKind::Strap => {
            54.12 * math::powf(g, 2.5) * dmm * lmm
        }
    };
    let f = f64::from(n) * per;
    if !f.is_finite() {
        return Known::Gap(Gap::new("space.door.strength.inputs").about(d.id));
    }
    Known::Value(f)
}

/// Apply a verb to a door (state machine of s09 3.4). The graph is changed only on success.
pub fn door_act(
    g: &mut PlaceGraph,
    d: DoorId,
    verb: DoorVerb,
    a: &DoorActor,
) -> Option<DoorOutcome> {
    let door = g.doors.iter_mut().find(|x| x.id == d)?;
    Some(door_act_on(door, verb, a))
}

/// Break a door with a force, N, against its own strength (s09 3.4 "break"), without a place graph: the door
/// is not changed; `DoorOutcome.state` is the state it would take (the caller applies it, e.g. through
/// the Door effect).
pub fn door_break(d: &Door, force_n: f64) -> DoorOutcome {
    let mut door = d.clone();
    door_act_on(
        &mut door,
        DoorVerb::Break,
        &DoorActor {
            force_n: Some(force_n),
            inside: false,
            ..DoorActor::adult()
        },
    )
}

/// The state machine of s09 3.4 on one door; the door is changed only on success.
pub fn door_act_on(door: &mut Door, verb: DoorVerb, a: &DoorActor) -> DoorOutcome {
    let d = door.id;
    let from = door.state;
    let mut gaps = Vec::new();
    let by_key = !a.inside && a.has_key(d);
    let fail = |r: DoorFail| DoorOutcome {
        ok: false,
        reason: Some(r),
        from,
        state: from,
        sound: None,
        cost_s: Known::Value(0.0),
        gaps: vec![],
        strength_n: None,
    };
    let (to, sound) = match verb {
        DoorVerb::Open => match from {
            DoorState::Closed => (DoorState::Open, None),
            DoorState::Locked => return fail(DoorFail::Locked),
            DoorState::Open => return fail(DoorFail::AlreadyOpen),
        },
        DoorVerb::Close | DoorVerb::Slam => match from {
            DoorState::Open => (
                DoorState::Closed,
                (verb == DoorVerb::Slam).then_some(DoorSoundKind::Slam),
            ),
            _ => return fail(DoorFail::AlreadyClosed),
        },
        DoorVerb::Lock => {
            if !door.lockable {
                return fail(DoorFail::NoLock);
            }
            match from {
                DoorState::Open => return fail(DoorFail::Open),
                DoorState::Locked => return fail(DoorFail::AlreadyLocked),
                DoorState::Closed if !(a.inside || a.has_key(d)) => return fail(DoorFail::NoKey),
                DoorState::Closed => (DoorState::Locked, None),
            }
        }
        DoorVerb::Unlock => match from {
            DoorState::Locked if a.inside || a.has_key(d) => (DoorState::Closed, None),
            DoorState::Locked => return fail(DoorFail::NoKey),
            _ => return fail(DoorFail::NotLocked),
        },
        DoorVerb::Knock => (from, Some(DoorSoundKind::Knock)),
        DoorVerb::Ring => {
            if !door.bell {
                return fail(DoorFail::NoBell);
            }
            (from, Some(DoorSoundKind::Ring))
        }
        DoorVerb::LookOut => {
            if door.see_through || door.peephole || from == DoorState::Open {
                (from, None)
            } else {
                return fail(DoorFail::Blind);
            }
        }
        DoorVerb::Break => {
            if from == DoorState::Open {
                return fail(DoorFail::AlreadyOpen);
            }
            let Some(force) = a.force_n.filter(|f| f.is_finite() && *f >= 0.0) else {
                return fail(DoorFail::NoForce);
            };
            let strength = door_strength_n(door, None);
            let level = door_sound_db(door, DoorSoundKind::Break).value();
            match strength {
                Known::Gap(gp) => {
                    let mut o = fail(DoorFail::StrengthUnset);
                    o.cost_s = Known::Value(BREAK_S);
                    o.gaps = vec![gp];
                    o.sound = Some((DoorSoundKind::Break, level));
                    return o;
                }
                Known::Value(s) if force < s => {
                    return DoorOutcome {
                        ok: false,
                        reason: Some(DoorFail::Held),
                        from,
                        state: from,
                        sound: Some((DoorSoundKind::Break, level)),
                        cost_s: Known::Value(BREAK_S),
                        gaps,
                        strength_n: Some(s),
                    };
                }
                Known::Value(s) => {
                    door.state = DoorState::Open;
                    return DoorOutcome {
                        ok: true,
                        reason: None,
                        from,
                        state: DoorState::Open,
                        sound: Some((DoorSoundKind::Break, level)),
                        cost_s: Known::Value(BREAK_S),
                        gaps,
                        strength_n: Some(s),
                    };
                }
            }
        }
    };
    let cost = door_seconds(verb, a.fine_hands, by_key);
    if let Some(gp) = cost.gap() {
        gaps.push(gp.clone());
    }
    let sound = sound.map(|k| (k, door_sound_db(door, k).value()));
    door.state = to;
    DoorOutcome {
        ok: true,
        reason: None,
        from,
        state: to,
        sound,
        cost_s: cost,
        gaps,
        strength_n: None,
    }
}

/// Whether a link can be passed (an opening or an open door).
pub fn can_pass(door: Option<&Door>) -> bool {
    door.is_none_or(Door::passable)
}

// ---------------------------------------------------------------- sound insulation

/// Rw of a single glass pane, dB, by thickness (National Glass tables 1B/1D: 4 mm -> 30 dB, 5 mm -> 31 dB),
/// linear inside the table within 1e-6 m of its edges, else None.
pub fn glass_rw_db(glass_m: f64) -> Option<f64> {
    let (t0, r0, t1, r1) = (0.004, 30.0, 0.005, 31.0);
    if glass_m < t0 - 1e-6 || glass_m > t1 + 1e-6 {
        return None;
    }
    let t = glass_m.clamp(t0, t1);
    Some(r0 + (r1 - r0) * (t - t0) / (t1 - t0))
}

/// Frame loss of a glazed window, dB.
pub const FRAME_LOSS_DB: f64 = 3.0;
/// Norm of a dwelling entrance door, dB (modern dwelling door norm).
pub const DWELLING_DOOR_DB: f64 = 30.0;

/// Sound reduction of a link, dB, with the gap if a fallback was used: an opening or open door 0; a glazed
/// window Rw(glass) - 3; a modern dwelling entrance 30; else the door's drawn fallback (gap "no seal data").
pub fn sound_loss_db(
    link: &Link,
    door: Option<&Door>,
    entrance: bool,
    build: Option<&Build>,
) -> (f64, Option<Gap>) {
    let Some(d) = door else { return (0.0, None) };
    if link.kind == LinkKind::Opening || d.state == DoorState::Open {
        return (0.0, None);
    }
    if d.kind == DoorKind::Window {
        if let Some(r) = d.glass_m.and_then(glass_rw_db) {
            return (r - FRAME_LOSS_DB, None);
        }
    }
    if entrance && d.kind == DoorKind::Door && build.is_some_and(|b| b.tech == TechTier::Modern) {
        return (DWELLING_DOOR_DB, None);
    }
    (
        d.sound_loss_db,
        Some(Gap::new("space.door.sound.no_seal").about(d.id)),
    )
}

/// Test frequency of the mass law, Hz [unverified].
pub const MASS_LAW_HZ: f64 = 500.0;

/// Mass law R = max(0, 20 log10(m'' f) - 48) dB (NRC CBD-239; Warnock 1985 eq. 1), m'' in kg/m2.
pub fn mass_law_db(surface_kg_m2: f64, f_hz: f64) -> f64 {
    if !(surface_kg_m2 > 0.0 && f_hz > 0.0) {
        return 0.0;
    }
    (20.0 * math::log10(surface_kg_m2 * f_hz) - 48.0).max(0.0)
}

/// Wall loss of a build, dB: mass law at 500 Hz for log (500 kg/m3, COMPF2) and stone (2700, granite); other
/// materials drawn in [45, 50] dB with a gap.
pub fn wall_loss_db(build: &Build, k: &crate::ids::Keyer) -> (f64, Option<Gap>) {
    let rho = match build.walls.material {
        WallMat::Log => Some(500.0),
        WallMat::Stone => Some(2700.0),
        _ => None,
    };
    match rho {
        Some(r) => (mass_law_db(r * build.walls.thickness_m, MASS_LAW_HZ), None),
        None => (
            k.pick_range(("wall_db", build.walls.material.key()), 45.0, 50.0),
            Some(Gap::new("space.wall.sound.rho")),
        ),
    }
}

// ---------------------------------------------------------------- door sound levels [NEW]

/// \[NEW\] Energy of one knuckle knock, J [unverified, to be calibrated].
pub const KNOCK_J: f64 = 0.5;
/// \[NEW\] Radiation efficiency of a struck leaf [unverified].
pub const KNOCK_ETA: f64 = 1e-3;
/// \[NEW\] Slam speed of a leaf edge, m/s [unverified].
pub const SLAM_MS: f64 = 1.5;
/// \[NEW\] Radiation efficiency of a slam or a blow [unverified].
pub const SLAM_ETA: f64 = 1e-4;
/// \[NEW\] Energy of a shoulder blow on a door, J [unverified].
pub const BREAK_J: f64 = 100.0;
/// \[NEW\] Door bell level at 1 m, dB [unverified].
pub const BELL_DB_1M: f64 = 75.0;
/// \[NEW\] Default leaf mass, kg [unverified].
pub const LEAF_KG: f64 = 25.0;

/// \[NEW\] Level at 1 m of radiated energy E eta spread over one second: L = 10 log10(E eta / (4 pi 1e-12)).
pub fn impact_db_1m(energy_j: f64, eta: f64) -> f64 {
    let w = (energy_j * eta).max(1e-30);
    10.0 * math::log10(w / (4.0 * math::PI * 1e-12))
}

/// \[NEW\] Sound level of a door event at 1 m, dB (s09 8 impact model replacing the always-unknown Python
/// levels): knock 0.5 J, slam 0.5 m v^2 of the leaf, break 100 J blow, ring a fixed bell level.
pub fn door_sound_db(d: &Door, kind: DoorSoundKind) -> Known<f64> {
    match kind {
        DoorSoundKind::Knock => Known::Value(impact_db_1m(KNOCK_J, KNOCK_ETA)),
        DoorSoundKind::Slam => {
            let kg = d.leaf_kg.unwrap_or(LEAF_KG);
            Known::Value(impact_db_1m(0.5 * kg * SLAM_MS * SLAM_MS, SLAM_ETA))
        }
        DoorSoundKind::Break => Known::Value(impact_db_1m(BREAK_J, SLAM_ETA)),
        DoorSoundKind::Ring => {
            if d.bell {
                Known::Value(BELL_DB_1M)
            } else {
                Known::Gap(Gap::new("space.door.sound.bell_kind").about(d.id))
            }
        }
    }
}

/// \[NEW\] Sound propagation over the place graph: from a source of 'db_1m' at 'from', the level in every
/// reachable place = db_1m - sum of link losses - 20 log10(max(1, metres)). Paths minimise the loss, then the
/// metres; places below 'floor_db' are dropped. Window links count (sound leaks through glass).
pub fn sound_spread(
    m: &SiteMap,
    from: PlaceId,
    db_1m: f64,
    floor_db: f64,
    build: Option<&Build>,
) -> BTreeMap<PlaceId, f64> {
    let g = &m.graph;
    let mut best: BTreeMap<PlaceId, (f64, f64)> = BTreeMap::new();
    best.insert(from, (0.0, 0.0));
    let mut done = BTreeSet::new();
    let opts = m.path_opts(true);
    loop {
        let cur = best
            .iter()
            .filter(|(p, _)| !done.contains(*p))
            .min_by(|a, b| {
                a.1 .0
                    .total_cmp(&b.1 .0)
                    .then(a.1 .1.total_cmp(&b.1 .1))
                    .then(a.0.cmp(b.0))
            })
            .map(|(p, v)| (*p, *v));
        let Some((p, (loss, metres))) = cur else {
            break;
        };
        done.insert(p);
        for l in g.links.iter().filter(|l| l.a == p || l.b == p) {
            let Some(q) = l.other(p) else { continue };
            if done.contains(&q) {
                continue;
            }
            let door = l.door_id.and_then(|d| g.doors.iter().find(|x| x.id == d));
            let entrance = l.door_id.is_some_and(|d| m.sealed_entrances.contains(&d));
            let (dl, _) = sound_loss_db(l, door, entrance, build);
            let cand = (loss + dl, metres + opts.weight(l));
            let better = best
                .get(&q)
                .is_none_or(|old| cand.0 < old.0 || (cand.0 == old.0 && cand.1 < old.1));
            if better {
                best.insert(q, cand);
            }
        }
    }
    best.into_iter()
        .map(|(p, (loss, metres))| (p, db_1m - loss - 20.0 * math::log10(metres.max(1.0))))
        .filter(|(_, l)| *l >= floor_db)
        .collect()
}

/// Is the link a dwelling entrance? Read from the entrance set dwelling() filled from the real housing class.
fn entrance_of(m: &SiteMap, l: &Link) -> bool {
    l.door_id.is_some_and(|d| m.entrances.contains(&d))
}

/// The door of a scene place: a dwelling entrance first, else the first door or gate, else the first window.
pub fn scene_link(m: &SiteMap, here: PlaceId) -> Option<DoorId> {
    let g = &m.graph;
    let links: Vec<&Link> = g
        .links
        .iter()
        .filter(|l| (l.a == here || l.b == here) && l.door_id.is_some())
        .collect();
    let door = |l: &&Link| l.door_id.and_then(|d| g.doors.iter().find(|x| x.id == d));
    if let Some(l) = links.iter().find(|l| entrance_of(m, l)) {
        return l.door_id;
    }
    if let Some(l) = links
        .iter()
        .find(|l| door(l).is_some_and(|d| d.kind != DoorKind::Window))
    {
        return l.door_id;
    }
    links
        .iter()
        .find(|l| door(l).is_some_and(|d| d.kind == DoorKind::Window))
        .and_then(|l| l.door_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::space::{Fastener, Screws};
    use we_environ::dwelling::HousingClass;

    fn door() -> Door {
        let mut d = Door::new(DoorId(1), DoorKind::Door, DoorState::Closed);
        d.wood_g = Some(0.45);
        d.screws = Some(Screws(2, 0.00417, 0.019));
        d
    }

    #[test]
    fn strength() {
        let s = door_strength_n(&door(), None).value().unwrap();
        assert!((s - 3473.3).abs() < 0.1, "{s}");
        let mut d = door();
        d.fastener = Some(Fastener {
            kind: FastenerKind::Screw,
            n: 2,
            d_m: 0.00417,
            l_m: 0.019,
        });
        assert!((door_strength_n(&d, None).value().unwrap() - 3473.3).abs() < 0.1);
        let w = Door::new(DoorId(2), DoorKind::Window, DoorState::Closed);
        assert!(door_strength_n(&w, None).gap().is_some());
        let mut bare = Door::new(DoorId(3), DoorKind::Door, DoorState::Closed);
        bare.wood_g = Some(0.45);
        assert!(door_strength_n(&bare, None).gap().is_some());
    }

    fn graph_with(d: Door) -> PlaceGraph {
        PlaceGraph {
            seed: we_core::id::WorldSeed(1),
            settlement: we_core::id::SiteId {
                cell: we_core::id::CellId(0),
                nth: 0,
            },
            places: vec![],
            links: vec![],
            doors: vec![d],
            home: None,
            work: None,
        }
    }

    #[test]
    fn state_machine() {
        let mut g = graph_with(door());
        let out = DoorActor {
            inside: false,
            ..DoorActor::adult()
        };
        let r = door_act(&mut g, DoorId(1), DoorVerb::Lock, &out).unwrap();
        assert_eq!(r.reason, Some(DoorFail::NoKey));
        let r = door_act(&mut g, DoorId(1), DoorVerb::Lock, &DoorActor::adult()).unwrap();
        assert!(r.ok && r.state == DoorState::Locked, "inside needs no key");
        assert_eq!(
            door_act(&mut g, DoorId(1), DoorVerb::Open, &DoorActor::adult())
                .unwrap()
                .reason,
            Some(DoorFail::Locked)
        );
        let keyed = DoorActor {
            inside: false,
            keys: vec![DoorId(1)],
            ..DoorActor::adult()
        };
        let r = door_act(&mut g, DoorId(1), DoorVerb::Unlock, &keyed).unwrap();
        assert!(r.ok);
        assert!((r.cost_s.value().unwrap() - 3.417).abs() < 1e-3);
        let r = door_act(&mut g, DoorId(1), DoorVerb::Open, &DoorActor::adult()).unwrap();
        assert!((r.cost_s.value().unwrap() - 1.298).abs() < 1e-3);
        assert_eq!(
            door_act(&mut g, DoorId(1), DoorVerb::Open, &DoorActor::adult())
                .unwrap()
                .reason,
            Some(DoorFail::AlreadyOpen)
        );
        let r = door_act(&mut g, DoorId(1), DoorVerb::Slam, &DoorActor::adult()).unwrap();
        assert!(r.ok && r.sound.unwrap().0 == DoorSoundKind::Slam && r.sound.unwrap().1.is_some());
        assert!((r.cost_s.value().unwrap() - 1.102).abs() < 1e-3);
        let weak = DoorActor {
            force_n: Some(1000.0),
            ..DoorActor::adult()
        };
        let r = door_act(&mut g, DoorId(1), DoorVerb::Break, &weak).unwrap();
        assert_eq!(r.reason, Some(DoorFail::Held));
        assert_eq!(r.cost_s.value(), Some(3.0));
        let strong = DoorActor {
            force_n: Some(5000.0),
            ..DoorActor::adult()
        };
        // the pure form decides the same and leaves the door as it is
        let closed = g.doors[0].clone();
        assert_eq!(door_break(&closed, 1000.0).reason, Some(DoorFail::Held));
        let pure = door_break(&closed, 5000.0);
        assert!(pure.ok && pure.state == DoorState::Open && closed.state != DoorState::Open);
        assert!(
            door_act(&mut g, DoorId(1), DoorVerb::Break, &strong)
                .unwrap()
                .ok
        );
        assert_eq!(g.doors[0].state, DoorState::Open);
        assert_eq!(
            door_act(&mut g, DoorId(1), DoorVerb::Ring, &DoorActor::adult())
                .unwrap()
                .reason,
            Some(DoorFail::NoBell)
        );
        assert!(
            door_act(&mut g, DoorId(1), DoorVerb::LookOut, &DoorActor::adult())
                .unwrap()
                .ok,
            "open door"
        );
        assert!(
            door_act(&mut g, DoorId(1), DoorVerb::Knock, &DoorActor::adult())
                .unwrap()
                .cost_s
                .gap()
                .is_some()
        );
        assert!(door_act(&mut g, DoorId(9), DoorVerb::Open, &DoorActor::adult()).is_none());
        assert_eq!(
            door_seconds(DoorVerb::Ring, Some(ADULT_FINE), false)
                .value()
                .map(|x| (x * 1000.0).round()),
            Some(855.0)
        );
        assert!(door_seconds(DoorVerb::Open, None, false).gap().is_some());
    }

    #[test]
    fn insulation() {
        let l = Link {
            a: PlaceId(1),
            b: PlaceId(2),
            kind: LinkKind::Window,
            length_m: Some(0.0),
            door_id: Some(DoorId(2)),
        };
        let mut w = Door::new(DoorId(2), DoorKind::Window, DoorState::Closed);
        w.glass_m = Some(0.004);
        assert_eq!(sound_loss_db(&l, Some(&w), false, None), (27.0, None));
        w.glass_m = Some(0.01);
        w.sound_loss_db = 26.0;
        let (db, gap) = sound_loss_db(&l, Some(&w), false, None);
        assert_eq!(db, 26.0);
        assert!(gap.is_some());
        let b = crate::graph::tests_support::build(HousingClass::Flat, TechTier::Modern);
        let dl = Link {
            kind: LinkKind::Stairs,
            ..l.clone()
        };
        assert_eq!(sound_loss_db(&dl, Some(&door()), true, Some(&b)).0, 30.0);
        assert_eq!(sound_loss_db(&dl, None, true, Some(&b)).0, 0.0);
        assert!((mass_law_db(19.0, 500.0) - 31.55).abs() < 0.1);
        assert!(impact_db_1m(KNOCK_J, KNOCK_ETA) > 60.0 && impact_db_1m(KNOCK_J, KNOCK_ETA) < 90.0);
        assert_eq!(
            keys_from_specs(["key:dr_0000000000000002", "knife", "key:bad"]),
            vec![DoorId(2)]
        );
    }

    #[test]
    fn a_key_of_a_chest_is_no_key_of_a_door() {
        let (door, chest) = (format!("key:{}", DoorId(2)), format!("key:{}", ItemId(2)));
        let specs = [
            door.as_str(),
            chest.as_str(),
            "knife",
            "key:bad",
            chest.as_str(),
        ];
        assert_eq!(keys_from_specs(specs), vec![DoorId(2)]);
        assert_eq!(item_keys_from_specs(specs), vec![ItemId(2)]);
    }
}
