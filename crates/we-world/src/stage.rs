//! Pure rules of the stage (w3): distance bands, the where-view scales, seating, speech budget
//! and truncation, the speech urge, the resolve order, end rules and the day plan.
//! No state, no randomness: every function is a table or a formula with its source.
use crate::config::{SayOverMode, SceneConfig, UrgeWeights};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::scales::{
    CostClass, DayPart, DistBand, EndKind, LightView, PrecipView, SceneKind, SoundKind, SpeechAct,
    SpeechBand, WarmthView, WindView,
};
use we_contracts::scene::{EndRule, SceneSpec};
use we_contracts::simple::IntOrStr;
use we_core::geo::Xy;
use we_core::id::ActorId;

/// Reach of an arm, m (we-space view constant; w3 3.5).
pub const ARM_REACH_M: f64 = 0.7;
/// Conversation distance, m (w3 3.3 `TALK_M`; Hall 1966: personal distance 0.45-1.2 m).
pub const TALK_M: f64 = 1.2;
/// Mean step length, m (w3 3.5: 0.413 x 1.71 m stature, Grieve and Gear 1966) \[unverified\].
pub const STEP_M: f64 = 0.70965;
/// Positions closer than this are the same point (w3 3.3 `INSIDE`).
pub const INSIDE_M: f64 = 1e-3;
/// Shoulder breadth of the reference adult, m (0.259 x 1.71; w3 3.3).
pub const SHOULDER_M: f64 = 0.259 * 1.71;

/// Distance band of a viewer (w3 3.5): Close within reach plus half a shoulder (0.7 + 0.2214 m),
/// then 2, about 5, 10 and 20 steps of 0.70965 m.
pub fn dist_band(d: f64) -> DistBand {
    if !(d > ARM_REACH_M + 0.2214) {
        DistBand::Close
    } else if d <= 2.0 * STEP_M {
        DistBand::TwoSteps
    } else if d <= 3.66 {
        DistBand::FewSteps
    } else if d <= 10.0 * STEP_M {
        DistBand::TenSteps
    } else if d <= 20.0 * STEP_M {
        DistBand::TwentySteps
    } else {
        DistBand::Far
    }
}

/// Cost class of an action from its duration (\[NEW\] mapping onto the contract scale): nothing,
/// up to two minutes, up to an hour, up to a standard day, longer.
pub fn cost_class(minutes: f64) -> CostClass {
    if !(minutes > 0.0) {
        CostClass::Instant
    } else if minutes <= 2.0 {
        CostClass::Moments
    } else if minutes <= 60.0 {
        CostClass::Minutes
    } else if minutes <= 1440.0 {
        CostClass::Hours
    } else {
        CostClass::Days
    }
}

/// Light a person perceives from illuminance, lx (\[NEW\] thresholds, order of magnitude of
/// starlight / full moon 0.3 lx, twilight and interiors up to 50 lx, overcast day 1 000 lx,
/// full daylight 10 000 lx and more; IES Lighting Handbook) \[unverified\].
pub fn light_view(lux: f64) -> LightView {
    if !(lux >= 0.3) {
        LightView::Dark
    } else if lux < 50.0 {
        LightView::Dim
    } else if lux < 1_000.0 {
        LightView::HalfShade
    } else if lux < 10_000.0 {
        LightView::Light
    } else {
        LightView::Bright
    }
}

/// Canopy rule (w3 3.6): light under a canopy share: below 0.2 of the open sky is Dim, below 0.6 HalfShade.
pub fn canopy_light(open: LightView, sky_share: f64) -> LightView {
    if open == LightView::Dark {
        LightView::Dark
    } else if sky_share < 0.2 {
        LightView::Dim
    } else if sky_share < 0.6 {
        LightView::HalfShade.min(open)
    } else {
        open
    }
}

/// Felt warmth of the air, deg C (\[NEW\] bands) \[unverified\].
pub fn warmth_view(air_c: f64) -> WarmthView {
    if air_c < 0.0 {
        WarmthView::Freezing
    } else if air_c < 8.0 {
        WarmthView::Cold
    } else if air_c < 15.0 {
        WarmthView::Cool
    } else if air_c < 22.0 {
        WarmthView::Mild
    } else if air_c < 30.0 {
        WarmthView::Warm
    } else {
        WarmthView::Hot
    }
}

/// Wind by the Beaufort scale: calm below 1.6 m/s (force 0-1), breeze to 8 m/s (force 2-4),
/// wind to 17.2 m/s (force 5-7), gale from force 8.
pub fn wind_view(m_s: f64) -> WindView {
    if !(m_s >= 1.6) {
        WindView::Calm
    } else if m_s < 8.0 {
        WindView::Breeze
    } else if m_s < 17.2 {
        WindView::Wind
    } else {
        WindView::Gale
    }
}

/// Precipitation words (w3 3.7): `pr = snow + rain`; `pr <= 0` none; air at or below 0 C snow;
/// else sleet when `snow / pr >= 0.5`, else rain. Unknown air: snow when any snow fell, else rain
/// when any rain fell. (Physics splits snow from rain by wet bulb, so snow above 0 C happens:
/// hence the air rule.) Non-finite amounts count as none.
pub fn precip_view(snow_mm: f64, rain_mm: f64, air_c: Option<f64>) -> Option<PrecipView> {
    let f = |x: f64| if x.is_finite() { x.max(0.0) } else { 0.0 };
    let (snow, rain) = (f(snow_mm), f(rain_mm));
    let pr = snow + rain;
    if pr <= 0.0 {
        return None;
    }
    match air_c.filter(|a| a.is_finite()) {
        Some(a) if a <= 0.0 => Some(PrecipView::Snow),
        Some(_) if snow / pr >= 0.5 => Some(PrecipView::Sleet),
        Some(_) => Some(PrecipView::Rain),
        None if snow > 0.0 => Some(PrecipView::Snow),
        None => Some(PrecipView::Rain),
    }
}

/// Part of the local day from the local minute (quarters of the day starting at midnight).
pub fn day_part(minute: u32, day_minutes: u32) -> DayPart {
    let q = (u64::from(minute) * 4 / u64::from(day_minutes.max(1))).min(3);
    match q {
        0 => DayPart::Night,
        1 => DayPart::Morning,
        2 => DayPart::Day,
        _ => DayPart::Evening,
    }
}

// ---- seating (w3 3.3) -----------------------------------------------------------------------

/// How two cast members stand to each other at the start.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Same side or household: conversation distance.
    Own,
    /// Opposing sides: apart.
    Apart,
    Unknown,
}

/// One cast member to seat.
#[derive(Clone, Debug, PartialEq)]
pub struct Seat {
    pub actor: ActorId,
    /// Side label; None = unaligned.
    pub side: Option<u64>,
    /// A fixed point of the spec wins.
    pub fixed: Option<Xy>,
}

/// Distance between opposing sides at the start, m: half the arena, at most 10 steps and at
/// least two conversation distances (w3 3.3: sides start out of reach and inside detection).
pub fn apart_m(side_m: f64) -> f64 {
    (side_m * 0.5).clamp(2.0 * TALK_M, 10.0 * STEP_M)
}

/// Seats the cast on a square arena of `side_m` (w3 3.3). Fixed points stay (clamped to the
/// arena). The others stand in rows per side: the row of a side is centred, members
/// one conversation distance apart (never closer than a shoulder breadth), rows of different sides
/// `apart_m` from each other along y, unaligned members in the middle row. Order inside a row is by id.
/// Returns position and the facing in compass degrees (towards the arena centre).
pub fn seat(cast: &[Seat], side_m: f64) -> BTreeMap<ActorId, (Xy, f64)> {
    let side_m = if side_m.is_finite() && side_m > 0.0 {
        side_m
    } else {
        10.0
    };
    let c = Xy {
        x: side_m / 2.0,
        y: side_m / 2.0,
    };
    let mut rows: BTreeMap<Option<u64>, Vec<ActorId>> = BTreeMap::new();
    let mut out = BTreeMap::new();
    for s in cast {
        match s.fixed {
            Some(p) => {
                let q = Xy {
                    x: p.x.clamp(0.0, side_m),
                    y: p.y.clamp(0.0, side_m),
                };
                out.insert(s.actor, (q, facing(q, c)));
            }
            None => rows.entry(s.side).or_default().push(s.actor),
        }
    }
    let sides: Vec<Option<u64>> = rows.keys().copied().collect();
    let n_rows = sides.len();
    let gap = apart_m(side_m);
    for (ri, key) in sides.iter().enumerate() {
        let Some(row) = rows.get_mut(key) else {
            continue;
        };
        row.sort();
        let n = row.len();
        // Rows are spread around the centre line.
        let y = c.y + (ri as f64 - (n_rows as f64 - 1.0) / 2.0) * gap;
        let spacing = if n > 1 {
            TALK_M
                .min((side_m - 2.0 * SHOULDER_M) / (n as f64 - 1.0))
                .max(SHOULDER_M)
        } else {
            0.0
        };
        for (i, a) in row.iter().enumerate() {
            let x = c.x + (i as f64 - (n as f64 - 1.0) / 2.0) * spacing;
            let p = Xy {
                x: x.clamp(0.0, side_m),
                y: y.clamp(0.0, side_m),
            };
            let f = if n_rows > 1 {
                facing(p, c)
            } else if n > 1 {
                facing(
                    p,
                    Xy {
                        x: c.x,
                        y: p.y + 1.0,
                    },
                )
            } else {
                0.0
            };
            out.insert(*a, (p, f));
        }
    }
    out
}

/// Radius of a group ring of `n` people, m (w3 3.3): 0 alone, else at least half a conversation
/// distance and wide enough for `n` shoulder breadths on the circle.
pub fn ring_r(n: usize) -> f64 {
    if n <= 1 {
        0.0
    } else {
        (TALK_M / 2.0).max(n as f64 * SHOULDER_M / (2.0 * std::f64::consts::PI))
    }
}

/// Part of a sight range kept when seating, so that the pair stands just inside it (w3 3.3
/// `(1 - INSIDE)`).
pub const SEAT_INSIDE: f64 = 1e-3;

/// Result of the full seating rule.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Seating {
    /// Position and compass facing of every cast member.
    pub at: BTreeMap<ActorId, (Xy, f64)>,
    /// Groups of free members (connected over `Own` pairs), in order of first appearance.
    pub groups: Vec<Vec<ActorId>>,
    /// The legacy diagonal was used (every free pair Unknown).
    pub diagonal: bool,
    /// A detection range was unknown (no light of the place): groups stand across the arena
    /// (gap `seat.lux`).
    pub lux_gap: bool,
}

/// The full seating rule of w3 3.3 (`stage_seat.seat`).
///
/// * `rel(a, b)` is the relation of a pair without sides on both (society stance, both ways).
/// * `sees(a, b)` is the range at which `a` distinguishes `b` at Figure level (already shortened
///   by [`SEAT_INSIDE`]); None = no light of the place (a gap: the groups use the whole span).
///
/// Free members are seated first: all pairs Unknown -> the legacy diagonal; otherwise the groups
/// over `Own` pairs stand on rings, the group centres as far apart as both sides of the
/// closest pair still see each other (never outside the arena). Fixed points are placed after,
/// facing the centroid of the others.
#[allow(clippy::needless_range_loop)]
pub fn seat_full(
    cast: &[Seat],
    side_m: f64,
    rel: &dyn Fn(ActorId, ActorId) -> Standing,
    sees: &dyn Fn(ActorId, ActorId) -> Option<f64>,
) -> Seating {
    use std::f64::consts::PI;
    let side_m = if side_m.is_finite() && side_m > 0.0 {
        side_m
    } else {
        10.0
    };
    let clamp = |p: Xy| Xy {
        x: p.x.clamp(0.0, side_m),
        y: p.y.clamp(0.0, side_m),
    };
    let c = Xy {
        x: side_m / 2.0,
        y: side_m / 2.0,
    };
    let mut sorted: Vec<&Seat> = cast.iter().collect();
    sorted.sort_by_key(|s| s.actor);
    sorted.dedup_by_key(|s| s.actor);
    let free: Vec<&Seat> = sorted
        .iter()
        .copied()
        .filter(|s| s.fixed.is_none())
        .collect();
    let relation = |a: &Seat, b: &Seat| -> Standing {
        match (a.side, b.side) {
            (Some(x), Some(y)) => {
                if x == y {
                    Standing::Own
                } else {
                    Standing::Apart
                }
            }
            _ => rel(a.actor, b.actor),
        }
    };
    let mut out = Seating::default();
    let n = free.len();
    let mut rels: Vec<Vec<Standing>> = vec![vec![Standing::Unknown; n]; n];
    let mut any_known = false;
    for i in 0..n {
        for j in (i + 1)..n {
            let r = relation(free[i], free[j]);
            if r != Standing::Unknown {
                any_known = true;
            }
            rels[i][j] = r;
            rels[j][i] = r;
        }
    }
    if !any_known {
        // (c) The legacy diagonal.
        out.diagonal = true;
        for (k, s) in free.iter().enumerate() {
            let v = side_m * (k as f64 + 1.0) / (n as f64 + 1.0);
            let p = Xy { x: v, y: v };
            out.at.insert(s.actor, (p, facing(p, c)));
        }
        if n > 0 {
            out.groups = vec![free.iter().map(|s| s.actor).collect()];
        }
    } else {
        // (d) Groups: union-find over Own pairs, in order of first appearance.
        let mut parent: Vec<usize> = (0..n).collect();
        fn root(p: &mut [usize], mut i: usize) -> usize {
            while p[i] != i {
                p[i] = p[p[i]];
                i = p[i];
            }
            i
        }
        for i in 0..n {
            for j in (i + 1)..n {
                if rels[i][j] == Standing::Own {
                    let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                    if a != b {
                        parent[a.max(b)] = a.min(b);
                    }
                }
            }
        }
        let mut order: Vec<usize> = Vec::new();
        let mut members: BTreeMap<usize, Vec<ActorId>> = BTreeMap::new();
        for i in 0..n {
            let r = root(&mut parent, i);
            if !members.contains_key(&r) {
                order.push(r);
            }
            members.entry(r).or_default().push(free[i].actor);
        }
        let joined: Vec<Vec<ActorId>> = order
            .iter()
            .filter_map(|r| members.get(r).cloned())
            .collect();
        // B3 fixed: a component that holds an Apart pair is split greedily by id - each member
        // joins the first sub-group with no Apart pair to him, else opens a new one.
        let idx: BTreeMap<ActorId, usize> =
            free.iter().enumerate().map(|(i, s)| (s.actor, i)).collect();
        let mut groups: Vec<Vec<ActorId>> = Vec::new();
        for comp in joined {
            let mut subs: Vec<Vec<ActorId>> = Vec::new();
            let mut ids = comp.clone();
            ids.sort();
            for a in ids {
                let ia = idx[&a];
                match subs
                    .iter_mut()
                    .find(|s| s.iter().all(|b| rels[ia][idx[b]] != Standing::Apart))
                {
                    Some(s) => s.push(a),
                    None => subs.push(vec![a]),
                }
            }
            // Members keep the order of first appearance inside each sub-group.
            for s in &mut subs {
                s.sort_by_key(|a| idx[a]);
            }
            groups.extend(subs);
        }
        let g = groups.len();
        let pad = groups.iter().map(|m| ring_r(m.len())).fold(0.0, f64::max);
        let room = (side_m / 2.0 - pad).max(0.0);
        let mut gap = false;
        let mut detect_m = |ga: &[ActorId], gb: &[ActorId], span: f64| -> f64 {
            let mut best: f64 = 0.0;
            for a in ga {
                for b in gb {
                    match (sees(*a, *b), sees(*b, *a)) {
                        (Some(x), Some(y)) => best = best.max(x.min(y)),
                        _ => {
                            gap = true;
                            return span;
                        }
                    }
                }
            }
            if best <= 0.0 {
                span
            } else {
                best.min(span)
            }
        };
        let centres: Vec<Xy> = match g {
            0 => Vec::new(),
            1 => vec![c],
            2 => {
                let span = 2.0 * room * std::f64::consts::SQRT_2;
                let d = detect_m(&groups[0], &groups[1], span);
                let h = d / 2.0 / std::f64::consts::SQRT_2;
                vec![
                    Xy {
                        x: c.x - h,
                        y: c.y - h,
                    },
                    Xy {
                        x: c.x + h,
                        y: c.y + h,
                    },
                ]
            }
            _ => {
                let s = we_core::math::sin(PI / g as f64);
                let chord = 2.0 * room * s;
                let mut d = f64::INFINITY;
                for i in 0..g {
                    for j in (i + 1)..g {
                        d = d.min(detect_m(&groups[i], &groups[j], chord));
                    }
                }
                let r = d / (2.0 * s);
                (0..g)
                    .map(|i| {
                        let t = 2.0 * PI * i as f64 / g as f64 + PI / 4.0;
                        Xy {
                            x: c.x + r * we_core::math::cos(t),
                            y: c.y + r * we_core::math::sin(t),
                        }
                    })
                    .collect()
            }
        };
        out.lux_gap = gap;
        for (i, m) in groups.iter().enumerate() {
            let centre = centres[i];
            let look = if g <= 1 {
                centre
            } else {
                let (sx, sy) = centres
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .fold((0.0, 0.0), |(x, y), (_, p)| (x + p.x, y + p.y));
                Xy {
                    x: sx / (g as f64 - 1.0),
                    y: sy / (g as f64 - 1.0),
                }
            };
            let base = we_core::math::atan2(look.y - centre.y, look.x - centre.x) + PI / 2.0;
            let k_n = m.len();
            let rr = ring_r(k_n);
            for (k, a) in m.iter().enumerate() {
                let t = base + 2.0 * PI * k as f64 / k_n as f64;
                let p = clamp(Xy {
                    x: centre.x + rr * we_core::math::cos(t),
                    y: centre.y + rr * we_core::math::sin(t),
                });
                let f = if g <= 1 {
                    facing(p, c)
                } else {
                    facing(p, look)
                };
                out.at.insert(*a, (p, f));
            }
        }
        out.groups = groups;
    }
    // (a) Fixed points, after the free ones: facing the centroid of all other placed actors.
    let fixed: Vec<&Seat> = sorted
        .iter()
        .copied()
        .filter(|s| s.fixed.is_some())
        .collect();
    let mut fixed_at: Vec<(ActorId, Xy)> = Vec::new();
    for s in &fixed {
        if let Some(p) = s.fixed {
            fixed_at.push((s.actor, clamp(p)));
        }
    }
    for (a, p) in &fixed_at {
        let others: Vec<Xy> = out
            .at
            .values()
            .map(|v| v.0)
            .chain(fixed_at.iter().filter(|(b, _)| b != a).map(|(_, q)| *q))
            .collect();
        let target = if others.is_empty() {
            c
        } else {
            let k = others.len() as f64;
            Xy {
                x: others.iter().map(|q| q.x).sum::<f64>() / k,
                y: others.iter().map(|q| q.y).sum::<f64>() / k,
            }
        };
        out.at.insert(*a, (*p, facing(*p, target)));
    }
    // w3 8.4 (1)-(2): fixed actors are obstacles; overlaps are relaxed to SEAT_MIN_M.
    let pinned: BTreeSet<ActorId> = fixed.iter().map(|s| s.actor).collect();
    relax_overlaps(&mut out.at, &pinned, side_m);
    out
}

/// Least centre distance of two seated bodies (w3 8.4 (2)): two body radii, which is one shoulder
/// breadth of the reference body (we-links `geom::body_radius_m`).
pub const SEAT_MIN_M: f64 = SHOULDER_M;

/// Relaxes overlaps of seated bodies (w3 8.4 (2), \[NEW\]): every pair closer than
/// [`SEAT_MIN_M`] is pushed apart along the line between them (the later id along +x when they
/// share a point), the push shared by the members that may move (pinned ones never move),
/// clamped to the arena; at most 64 rounds, in id order, so the result is deterministic.
pub fn relax_overlaps(
    at: &mut BTreeMap<ActorId, (Xy, f64)>,
    pinned: &BTreeSet<ActorId>,
    side_m: f64,
) {
    let ids: Vec<ActorId> = at.keys().copied().collect();
    for _ in 0..64 {
        let mut moved = false;
        for i in 0..ids.len() {
            for j in (i + 1)..ids.len() {
                let (a, b) = (ids[i], ids[j]);
                let (pa, pb) = (at[&a].0, at[&b].0);
                let d = pa.dist(pb);
                if d >= SEAT_MIN_M - 1e-9 {
                    continue;
                }
                let (ma, mb) = (!pinned.contains(&a), !pinned.contains(&b));
                if !ma && !mb {
                    continue;
                }
                let (ux, uy) = if d > 1e-9 {
                    ((pb.x - pa.x) / d, (pb.y - pa.y) / d)
                } else if pb.x + SEAT_MIN_M <= side_m {
                    (1.0, 0.0)
                } else {
                    (-1.0, 0.0)
                };
                let push = SEAT_MIN_M - d;
                let (sa, sb) = match (ma, mb) {
                    (true, true) => (push / 2.0, push / 2.0),
                    (true, false) => (push, 0.0),
                    _ => (0.0, push),
                };
                let cl = |v: f64| v.clamp(0.0, side_m);
                if let Some(x) = at.get_mut(&a) {
                    x.0 = Xy {
                        x: cl(pa.x - ux * sa),
                        y: cl(pa.y - uy * sa),
                    };
                }
                if let Some(x) = at.get_mut(&b) {
                    x.0 = Xy {
                        x: cl(pb.x + ux * sb),
                        y: cl(pb.y + uy * sb),
                    };
                }
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
}

/// Where an arrival stands at the door (w3 8.4 (3), \[NEW\]): the door point when it is free,
/// else the nearest free point along the wall of the door, alternately on either side in steps of
/// [`SEAT_MIN_M`]. Falls back to the door point when the wall is full.
pub fn wall_spot(door: Xy, taken: &[Xy], side_m: f64) -> Xy {
    let along_y = door.x <= 1e-9 || door.x >= side_m - 1e-9;
    let free = |p: Xy| taken.iter().all(|q| q.dist(p) >= SEAT_MIN_M - 1e-9);
    let n = (side_m / SEAT_MIN_M).ceil() as i64 * 2 + 1;
    for k in 0..n {
        let step = ((k + 1) / 2) as f64 * SEAT_MIN_M * if k % 2 == 1 { 1.0 } else { -1.0 };
        let p = if along_y {
            Xy {
                x: door.x,
                y: door.y + step,
            }
        } else {
            Xy {
                x: door.x + step,
                y: door.y,
            }
        };
        if (0.0..=side_m).contains(&p.x) && (0.0..=side_m).contains(&p.y) && free(p) {
            return p;
        }
    }
    door
}

/// The timed body action of a verb or fight key (w3 3.12 step 1 `action_seconds(verb)`, s06 3.23
/// timing table) \[NEW\]: None = not a timed action (0 s in the resolve order).
pub fn action_kind(verb: &str) -> Option<we_body::timing::ActionKind> {
    use we_body::timing::ActionKind as K;
    Some(match verb {
        "strike" | "hit" | "punch" | "kick" => K::Strike,
        "thrust" | "stab" => K::Thrust,
        "defend" | "parry" | "dodge" | "cover" | "block" => K::Defend,
        "step" | "approach" | "retreat" | "go" | "leave" | "walk" | "withdraw" => K::Step { n: 1 },
        "rise" | "stand" | "stand_up" | "get_up" => K::Rise,
        "flee" | "run" | "rush" | "chase" => K::Dash { m: 0.0 },
        "drag" | "pull_out" => K::Drag1m,
        "draw" => K::Draw {
            slot: "belt".into(),
        },
        "stow" | "sheathe" => K::Stow {
            slot: "belt".into(),
        },
        "take" | "pick_up" | "grab_item" => K::Take,
        "give" | "hand_over" | "hand" => K::HandOver,
        "dive" => K::Dive,
        "bandage" | "aid" => K::Bandage,
        "tourniquet" => K::Tourniquet,
        "open_door" | "open" => K::DoorOpen,
        "close_door" | "close" => K::DoorClose,
        "bolt" | "lock" | "unlock" => K::Bolt,
        "ring" | "knock" => K::Ring,
        "break_door" | "break" => K::BreakDoor,
        _ => return None,
    })
}

/// \[NEW\] The words of an NPC reply by speech act. The engine has no language model: an NPC says
/// a fixed short line of the act; the listener's copy carries the act, so the line only fills
/// the text slot. Order and request are agreed to unless the asker is on another side.
pub fn npc_reply(heard: SpeechAct, hostile: bool) -> Option<(SpeechAct, &'static str)> {
    Some(match heard {
        SpeechAct::Question | SpeechAct::Call => (SpeechAct::Answer, "I do not know."),
        SpeechAct::Greeting => (SpeechAct::Greeting, "Good day."),
        SpeechAct::Farewell => (SpeechAct::Farewell, "Farewell."),
        SpeechAct::Request | SpeechAct::Order | SpeechAct::Plea if hostile => {
            (SpeechAct::Refusal, "No.")
        }
        SpeechAct::Request | SpeechAct::Order | SpeechAct::Plea => {
            (SpeechAct::Agreement, "Very well.")
        }
        SpeechAct::Threat | SpeechAct::Insult => (SpeechAct::Refusal, "Leave me be."),
        SpeechAct::Promise => (SpeechAct::Agreement, "Good."),
        SpeechAct::Statement | SpeechAct::Answer | SpeechAct::Refusal | SpeechAct::Agreement => {
            return None
        }
    })
}

/// \[NEW\] The line voiced for a speech act that came without words (an NPC policy decision, or an
/// external controller that gave only the act). The engine has no language model; like
/// [`npc_reply`], the line only fills the text slot and the listener's copy carries the act.
pub fn act_line(act: SpeechAct) -> &'static str {
    match act {
        SpeechAct::Statement => "I see.",
        SpeechAct::Question => "What is it?",
        SpeechAct::Request => "Please help me.",
        SpeechAct::Order => "Do it now.",
        SpeechAct::Answer => "Yes.",
        SpeechAct::Greeting => "Good day.",
        SpeechAct::Farewell => "Farewell.",
        SpeechAct::Threat => "Stay back!",
        SpeechAct::Plea => "Please, no.",
        SpeechAct::Promise => "I promise.",
        SpeechAct::Refusal => "No.",
        SpeechAct::Agreement => "Very well.",
        SpeechAct::Call => "Hey!",
        SpeechAct::Insult => "Coward!",
    }
}

/// Lower-case word stems of a line (\[NEW\] simplified `repeats.stems`: letters and digits, no
/// ending table, since the engine's lines are not Russian).
fn words_of(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

/// Similarity of two strings, 2 * LCS / (|a| + |b|) over characters (stands in for
/// `difflib.SequenceMatcher.ratio`; equal for equal strings, 0 for disjoint ones).
fn char_ratio(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut prev = vec![0usize; b.len() + 1];
    for x in &a {
        let mut cur = vec![0usize; b.len() + 1];
        for (j, y) in b.iter().enumerate() {
            cur[j + 1] = if x == y {
                prev[j] + 1
            } else {
                cur[j].max(prev[j + 1])
            };
        }
        prev = cur;
    }
    2.0 * prev[b.len()] as f64 / (a.len() + b.len()) as f64
}

/// Thresholds of near-duplicate lines (`talk.repeat_ratio`, `talk.repeat_head`,
/// `talk.repeat_min_words`; owner defaults 0.8 / 2 / 3 from `sim/stage/repeats.py`).
pub const REPEAT_RATIO: f64 = 0.8;
pub const REPEAT_HEAD: usize = 2;
pub const REPEAT_MIN_WORDS: usize = 3;

/// Near-duplicate lines (w3 3.11 `say_dedupe` via `repeats.repeat_word`), symmetric: the word
/// strings are at least [`REPEAT_RATIO`] similar; or both have [`REPEAT_MIN_WORDS`] words and
/// the first [`REPEAT_HEAD`] agree; or both have that many words and differ by one word edit.
pub fn near_duplicate(a: &str, b: &str) -> bool {
    let (wa, wb) = (words_of(a), words_of(b));
    if wa.is_empty() || wb.is_empty() {
        return false;
    }
    if char_ratio(&wa.join(" "), &wb.join(" ")) >= REPEAT_RATIO {
        return true;
    }
    if wa.len() < REPEAT_MIN_WORDS || wb.len() < REPEAT_MIN_WORDS {
        return false;
    }
    if wa[..REPEAT_HEAD] == wb[..REPEAT_HEAD] {
        return true;
    }
    let one_edit = if wa.len() == wb.len() {
        wa.iter().zip(&wb).filter(|(x, y)| x != y).count() <= 1
    } else if wa.len().abs_diff(wb.len()) == 1 {
        let (s, l) = if wa.len() < wb.len() { (&wa, &wb) } else { (&wb, &wa) };
        let i = s.iter().zip(l.iter()).take_while(|(x, y)| x == y).count();
        s[i..] == l[i + 1..]
    } else {
        false
    };
    one_edit
}

/// A heard speech act that the hearer must answer (w3 3.11 "must speak": asked a question,
/// greeted, called, given an order or a request) when it was addressed to him.
pub fn must_answer(act: SpeechAct) -> bool {
    matches!(
        act,
        SpeechAct::Question
            | SpeechAct::Greeting
            | SpeechAct::Call
            | SpeechAct::Request
            | SpeechAct::Order
            | SpeechAct::Plea
            | SpeechAct::Threat
    )
}

/// The pending kind of an addressed speech act (Observation.pending, w3 3.4).
pub fn pending_kind(act: SpeechAct) -> Option<we_contracts::scales::PendingKind> {
    use we_contracts::scales::PendingKind as P;
    Some(match act {
        SpeechAct::Question | SpeechAct::Call => P::Question,
        SpeechAct::Request | SpeechAct::Plea => P::Request,
        SpeechAct::Order => P::Order,
        SpeechAct::Promise => P::Proposal,
        SpeechAct::Threat | SpeechAct::Insult => P::Challenge,
        _ => return None,
    })
}

/// \[NEW\] [unverified] Mean seconds between the noises one awake neighbour makes that carry
/// through a wall or a door (a step, a voice, a dropped thing): ten minutes.
pub const NOISE_MEAN_S: f64 = 600.0;
/// \[NEW\] [unverified] Precipitation from which rain is heard on a roof or the ground, mm/h
/// (light rain starts at 0.1 mm/h, AMS glossary).
pub const RAIN_HEARD_MM_H: f64 = 0.1;

/// Chance that n awake neighbours make a noise heard in a moment of `step_s` seconds: a Poisson
/// process of rate n / NOISE_MEAN_S.
pub fn neighbour_noise_p(n: u32, step_s: f64) -> f64 {
    if n == 0 || !(step_s > 0.0) {
        return 0.0;
    }
    1.0 - we_core::math::exp(-f64::from(n) * step_s / NOISE_MEAN_S)
}

/// An ambient change between two readings (w3 8.8 (a)): (key, sound heard by all present).
pub fn ambient_change(
    rain0: Option<bool>,
    rain1: Option<bool>,
    day0: Option<bool>,
    day1: Option<bool>,
) -> Vec<(&'static str, Option<SoundKind>)> {
    let mut out = Vec::new();
    match (rain0, rain1) {
        (Some(false), Some(true)) => out.push(("weather.rain_start", Some(SoundKind::Rain))),
        (Some(true), Some(false)) => out.push(("weather.rain_stop", None)),
        _ => {}
    }
    match (day0, day1) {
        (Some(true), Some(false)) => out.push(("light.dusk", None)),
        (Some(false), Some(true)) => out.push(("light.dawn", None)),
        _ => {}
    }
    out
}

/// Compass bearing from `a` to `b`, degrees (0 = +y north, 90 = +x east); 0 when the points coincide.
pub fn facing(a: Xy, b: Xy) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    if dx.abs() < INSIDE_M && dy.abs() < INSIDE_M {
        return 0.0;
    }
    let deg = we_core::math::atan2(dx, dy).to_degrees();
    if deg < 0.0 {
        deg + 360.0
    } else {
        deg
    }
}

/// Side of the square arena for a place of `area_m2` (w3 3.2 step 5): the square root, at least
/// 3 m, at most 60 m (the range of the scene perception model) \[unverified\]. None when the place
/// has no (valid) area: the gap `arena: place has no area`, never a guessed size.
pub fn arena_side(area_m2: Option<f64>) -> Option<f64> {
    match area_m2 {
        Some(a) if a.is_finite() && a > 0.0 => Some(we_core::math::sqrt(a).clamp(3.0, 60.0)),
        _ => None,
    }
}

/// \[NEW\] Seating frame of a scene whose place has no area (w3 3.2 step 5: no arena). The
/// links need a frame to put bodies in; it is the conversation circle of the cast (`TALK_M` per
/// member, at least 3 m) and is not a measured room: fights are refused without an arena.
pub fn frame_side(cast: usize) -> f64 {
    (TALK_M * cast as f64).max(3.0)
}

// ---- speech (w3 3.11) -------------------------------------------------------------------------

/// Syllables of a text: vowel groups per word, at least one per word (Latin and Cyrillic vowels).
pub fn syllables(text: &str) -> u32 {
    text.split_whitespace().map(word_syllables).sum()
}

fn is_vowel(c: char) -> bool {
    matches!(
        c.to_lowercase().next().unwrap_or(c),
        'a' | 'e'
            | 'i'
            | 'o'
            | 'u'
            | 'y'
            | 'а'
            | 'е'
            | 'ё'
            | 'и'
            | 'о'
            | 'у'
            | 'ы'
            | 'э'
            | 'ю'
            | 'я'
    )
}

fn word_syllables(w: &str) -> u32 {
    let mut n = 0;
    let mut prev = false;
    let cyr = w.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
    for c in w.chars() {
        let v = is_vowel(c);
        // Cyrillic: every vowel letter is a syllable; Latin: a vowel group is.
        if v && (cyr || !prev) {
            n += 1;
        }
        prev = v;
    }
    if w.chars().any(|c| c.is_alphanumeric()) {
        n.max(1)
    } else {
        0
    }
}

/// Speech band of a syllable budget (w3 3.11): 0, up to 4, up to 9, up to 20, more.
pub fn speech_band(budget: u32) -> SpeechBand {
    match budget {
        0 => SpeechBand::NoWord,
        1..=4 => SpeechBand::OneWord,
        5..=9 => SpeechBand::TwoThreeWords,
        10..=20 => SpeechBand::ShortPhrase,
        _ => SpeechBand::Free,
    }
}

/// Fits a text into a syllable budget (w3 3.11). Returns the kept text and whether it was cut;
/// None = nothing can be said.
pub fn fit_speech(text: &str, budget: u32, mode: SayOverMode) -> Option<(String, bool)> {
    let text = text.trim();
    if text.is_empty() || budget == 0 {
        return None;
    }
    if syllables(text) <= budget {
        return Some((text.to_string(), false));
    }
    match mode {
        SayOverMode::Reject => None,
        SayOverMode::World => {
            let mut kept: Vec<&str> = Vec::new();
            let mut used = 0;
            for w in text.split_whitespace() {
                let s = word_syllables(w);
                if used + s > budget {
                    break;
                }
                used += s;
                kept.push(w);
            }
            if kept.is_empty() {
                None
            } else {
                Some((kept.join(" "), true))
            }
        }
        SayOverMode::Phrase => {
            let mut best: Option<usize> = None;
            for (i, c) in text.char_indices() {
                if matches!(c, ',' | ';' | '.' | '!' | '?') && syllables(&text[..i]) <= budget {
                    best = Some(i);
                }
            }
            match best {
                Some(i) if i > 0 => Some((text[..i].trim().to_string(), true)),
                _ => fit_speech(text, budget, SayOverMode::World),
            }
        }
    }
}

/// Inputs of the speech urge (\[NEW\], w3 8.3), each 0..1.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct UrgeIn {
    pub threat: f64,
    pub goal: f64,
    pub rank: f64,
    pub relation: f64,
    pub talkative: f64,
    pub breath_pain: f64,
    pub exposure: f64,
    /// Own utterances in a row to the same addressee just before this one (ping-pong damping,
    /// w3 8.3: weighted by the count).
    pub ping_pong: u32,
}

/// \[NEW\] Urge to speak 0..1 (w3 8.3): weighted sum, clamped.
pub fn speech_urge(i: &UrgeIn, w: &UrgeWeights) -> f64 {
    let c = |x: f64| {
        if x.is_finite() {
            x.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let u = w.threat * c(i.threat)
        + w.goal * c(i.goal)
        + w.rank * c(i.rank)
        + w.relation * c(i.relation)
        + w.talkative * c(i.talkative)
        + w.breath_pain * c(i.breath_pain)
        + w.exposure * c(i.exposure)
        + w.ping_pong * f64::from(i.ping_pong);
    u.clamp(0.0, 1.0)
}

// ---- calendar view (w3 8.9) -------------------------------------------------------------------

/// What a person can tell of the calendar (w3 8.9 "fill the declared perception gaps"; \[NEW\]):
/// everybody feels the season, by quarters of the standard year from the northern spring
/// equinox (day 79), flipped south of the equator, unknown at the equator band (|lat| < 10 deg:
/// no seasons to feel); someone who reads (literacy > 0) keeps a calendar and knows the day of the
/// year (1..=365) and the timeline year. \[unverified\]: the standard year stands in for the
/// planet's year.
pub fn calendar_view(
    now: we_core::time::Instant,
    lat_deg: Option<f64>,
    keeps_calendar: bool,
) -> (
    Option<we_contracts::scales::Season>,
    Option<u16>,
    Option<i64>,
) {
    use we_contracts::scales::Season;
    let per_year = we_core::time::MINUTES_PER_YEAR;
    let m = now.minute().0.rem_euclid(per_year);
    let frac = m as f64 / per_year as f64;
    let doy = ((frac * 365.0).floor() as i64).clamp(0, 364) as u16 + 1;
    let season = lat_deg
        .filter(|l| l.is_finite() && l.abs() >= 10.0)
        .map(|lat| {
            // Quarter since the northern spring equinox (day 79 of 365).
            let q = (((f64::from(doy) - 79.0).rem_euclid(365.0)) / 91.25).floor() as u8;
            let north = match q {
                0 => Season::Spring,
                1 => Season::Summer,
                2 => Season::Autumn,
                _ => Season::Winter,
            };
            if lat >= 0.0 {
                north
            } else {
                match north {
                    Season::Spring => Season::Autumn,
                    Season::Summer => Season::Winter,
                    Season::Autumn => Season::Spring,
                    Season::Winter => Season::Summer,
                }
            }
        });
    if keeps_calendar {
        (season, Some(doy), Some(now.year()))
    } else {
        (season, None, None)
    }
}

// ---- resolve order (w3 3.12) ------------------------------------------------------------------

/// Reaction time, ms: 240 ms (simple visual reaction, Welford 1980) over the reaction capacity.
pub fn reaction_ms(reaction_cap: f64) -> f64 {
    let c = if reaction_cap.is_finite() {
        reaction_cap.max(0.01)
    } else {
        0.01
    };
    240.0 / c
}

/// Orders the actors of a moment (w3 3.12): by reaction time, then action seconds, then id.
pub fn resolve_order(rows: &[(ActorId, f64, f64)]) -> Vec<ActorId> {
    let mut v: Vec<&(ActorId, f64, f64)> = rows.iter().collect();
    v.sort_by(|a, b| {
        a.1.total_cmp(&b.1)
            .then(a.2.total_cmp(&b.2))
            .then(a.0.cmp(&b.0))
    });
    v.into_iter().map(|r| r.0).collect()
}

// ---- end rules (w3 3.17) ------------------------------------------------------------------------

/// What the end rules read after a moment.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct EndFacts {
    /// Moments resolved so far.
    pub moments: u32,
    /// 1 while the lead (the first Lead role, else the first cast role) is present, else 0.
    pub leads_present: u32,
    pub present: u32,
    /// Consecutive moments without any move but waiting.
    pub idle: u32,
    /// Seconds since the start.
    pub seconds: f64,
    /// Codes of the events of the scene so far.
    pub codes: Vec<String>,
    /// A fight was opened and is over, with its reason.
    pub fight_end: Option<EndKind>,
    /// The objective of the scene is reached (water: nobody in water any more; chase: the quarry
    /// caught or lost).
    pub objective_done: bool,
    /// Codes of the reached objectives (`ashore`, `caught`, `lost`), matched by a rule arg.
    pub objectives: Vec<String>,
    /// One side stopped acting (all down, bound, fled or surrendered).
    pub side_stopped: bool,
    /// Ids of the sides that stopped, matched by a rule arg.
    pub stopped_sides: Vec<u64>,
    /// Person ids still present (rule `left` with an arg).
    pub present_persons: Vec<u64>,
}

/// The person id of a rule arg: a number or `p<number>`.
fn arg_person(a: &IntOrStr) -> Option<u64> {
    match a {
        IntOrStr::Int(n) => u64::try_from(*n).ok(),
        IntOrStr::Str(s) => s.strip_prefix('p').unwrap_or(s).parse().ok(),
    }
}

/// The first end rule that fires (w3 3.17 `ended`), evaluated after each moment:
/// the limit `min(max_moments, args of moments rules)` always applies, whatever a rule's
/// `min_moments`; an empty scene has left; then the rules in order, each skipped while
/// `moments < rule.min_moments` (its own gate only). The default rules of a kind (no `ends` in
/// the spec) get the scene config's `min_moments` on all but the fight ends and `left`.
pub fn scene_end(spec: &SceneSpec, cfg: &SceneConfig, f: &EndFacts) -> Option<EndKind> {
    let default_rules;
    let rules: &[EndRule] = if spec.ends.is_empty() {
        default_rules = default_ends(spec.kind)
            .into_iter()
            .map(|mut r| {
                if !matches!(
                    r.kind,
                    EndKind::Left
                        | EndKind::Parted
                        | EndKind::Fled
                        | EndKind::Won
                        | EndKind::BothOut
                ) {
                    r.min_moments = cfg.min_moments;
                }
                r
            })
            .collect::<Vec<_>>();
        &default_rules
    } else {
        &spec.ends
    };
    let limit = rules
        .iter()
        .filter(|r| r.kind == EndKind::Moments)
        .filter_map(|r| match r.arg {
            Some(IntOrStr::Int(n)) => u32::try_from(n.max(0)).ok(),
            _ => None,
        })
        .fold(spec.max_moments.max(1), u32::min);
    if f.moments >= limit {
        return Some(EndKind::Moments);
    }
    if f.present == 0 {
        return Some(EndKind::Left);
    }
    for r in rules {
        if f.moments < r.min_moments {
            continue;
        }
        let hit = match r.kind {
            // The limit above covers every moments rule.
            EndKind::Moments => false,
            EndKind::Time => {
                matches!(r.arg, Some(IntOrStr::Int(min)) if f.seconds >= min as f64 * 60.0)
            }
            EndKind::Event => {
                matches!(&r.arg, Some(IntOrStr::Str(code)) if f.codes.iter().any(|c| c == code))
            }
            EndKind::Left => match r.arg.as_ref().and_then(arg_person) {
                Some(who) => !f.present_persons.contains(&who),
                None => f.leads_present == 0,
            },
            EndKind::Idle => {
                let k = match r.arg {
                    Some(IntOrStr::Int(n)) if n > 0 => u32::try_from(n).unwrap_or(u32::MAX),
                    _ => cfg.idle_moments,
                };
                f.moments >= k && f.idle >= k
            }
            EndKind::ObjectiveDone => match &r.arg {
                None => f.objective_done,
                Some(IntOrStr::Str(code)) => f.objectives.iter().any(|c| c == code),
                Some(IntOrStr::Int(_)) => false,
            },
            EndKind::SideStopped => match &r.arg {
                None => f.side_stopped,
                Some(IntOrStr::Int(n)) => {
                    u64::try_from(*n).is_ok_and(|s| f.stopped_sides.contains(&s))
                }
                Some(IntOrStr::Str(s)) => s
                    .parse::<u64>()
                    .is_ok_and(|s| f.stopped_sides.contains(&s)),
            },
            EndKind::Parted | EndKind::Fled | EndKind::Won | EndKind::BothOut => {
                f.fight_end == Some(r.kind)
            }
        };
        if hit {
            return Some(r.kind);
        }
    }
    None
}

/// Default end rules of a scene kind (w3 3.17).
pub fn default_ends(kind: SceneKind) -> Vec<EndRule> {
    let rule = |kind: EndKind| EndRule {
        kind,
        arg: None,
        min_moments: 0,
    };
    match kind {
        SceneKind::Fight => vec![
            rule(EndKind::Parted),
            rule(EndKind::Fled),
            rule(EndKind::Won),
            rule(EndKind::BothOut),
            rule(EndKind::SideStopped),
            rule(EndKind::Left),
            rule(EndKind::Idle),
        ],
        SceneKind::Water | SceneKind::Chase => vec![
            rule(EndKind::ObjectiveDone),
            rule(EndKind::Left),
            rule(EndKind::Idle),
        ],
        SceneKind::Daily => vec![rule(EndKind::Left), rule(EndKind::Idle)],
    }
}

// ---- the day plan (w3 3.19) -------------------------------------------------------------------

/// A block of a person's day.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Sleep,
    Road,
    Work,
    Home,
    Meal,
    Rest,
    Other,
}

impl BlockKind {
    pub fn key(self) -> &'static str {
        match self {
            BlockKind::Sleep => "sleep",
            BlockKind::Road => "road",
            BlockKind::Work => "work",
            BlockKind::Home => "home",
            BlockKind::Meal => "meal",
            BlockKind::Rest => "rest",
            BlockKind::Other => "other",
        }
    }
}

/// A planned scene of a day.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlannedScene {
    /// `d<day>:<i:02>:<kind>`.
    pub key: String,
    pub kind: BlockKind,
    pub start_min: u32,
    pub minutes: u32,
    pub step_min: u32,
    pub max_moments: u32,
}

/// Cuts a day into scenes (w3 3.17 `plan_day`). The span from the first block's start to the
/// last block's end is covered without holes or overlaps: blocks are sorted by (start, index) and
/// an overlapping later block waits for the earlier one; a hole is time at home.
///
/// A road block is a change of place: a meal (`meal_min`, when hunger >= `hunger_at`) and a rest
/// (`rest_min`, when tiredness >= `tired_at`) are inserted at its start as long as at least
/// `road_min` minutes of road remain, then the road. A road shorter than `road_min` is no scene of
/// its own: it joins the next block (the last block of the day: the previous one). At the same
/// place (a home or other block, or a hole) the meal and the rest are taken first, then the rest
/// of the block. Work, sleep, meal and rest blocks are never cut. A meal row clears hunger; a
/// rest or a sleep row clears tiredness.
///
/// Steps: road 10 min, sleep 30 min, else 1 min; moment caps: sleep 2, road 6, else 10.
pub fn plan_day(
    day: i64,
    blocks: &[(BlockKind, u32, u32)],
    hunger: f64,
    tired: f64,
    cfg: &SceneConfig,
) -> Vec<PlannedScene> {
    // Sorted, clipped against each other, holes as home.
    let mut sorted: Vec<(usize, (BlockKind, u32, u32))> = blocks
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, b)| b.2 > 0)
        .collect();
    sorted.sort_by_key(|(i, b)| (b.1, *i));
    let mut rows: Vec<(BlockKind, u32, u32)> = Vec::new();
    let mut cursor: Option<u32> = None;
    for (_, (kind, start, minutes)) in sorted {
        let end = start.saturating_add(minutes);
        let from = cursor.map_or(start, |c| c.max(start));
        if let Some(c) = cursor {
            if start > c {
                rows.push((BlockKind::Home, c, start - c));
            }
        }
        if end > from {
            rows.push((kind, from, end - from));
            cursor = Some(end);
        }
    }
    // Short roads join the next block (or the previous one at the end of the day).
    let mut i = 0;
    while i < rows.len() {
        let (kind, start, minutes) = rows[i];
        if kind == BlockKind::Road && minutes < cfg.road_min && rows.len() > 1 {
            rows.remove(i);
            if i < rows.len() {
                rows[i].1 = start;
                rows[i].2 += minutes;
            } else {
                rows[i - 1].2 += minutes;
            }
            continue;
        }
        i += 1;
    }
    let mut list: Vec<(BlockKind, u32, u32)> = Vec::new();
    let mut need_meal = hunger >= cfg.hunger_at;
    let mut need_rest = tired >= cfg.tired_at;
    for (kind, start, minutes) in rows {
        let (mut start, mut minutes) = (start, minutes);
        match kind {
            BlockKind::Meal => need_meal = false,
            BlockKind::Rest | BlockKind::Sleep => need_rest = false,
            BlockKind::Road => {
                // A change of place: meal and rest while enough road remains.
                if need_meal && minutes >= cfg.meal_min + cfg.road_min {
                    list.push((BlockKind::Meal, start, cfg.meal_min));
                    start += cfg.meal_min;
                    minutes -= cfg.meal_min;
                    need_meal = false;
                }
                if need_rest && minutes >= cfg.rest_min + cfg.road_min {
                    list.push((BlockKind::Rest, start, cfg.rest_min));
                    start += cfg.rest_min;
                    minutes -= cfg.rest_min;
                    need_rest = false;
                }
            }
            BlockKind::Home | BlockKind::Other => {
                // The same place: meal, rest, then the remainder.
                if need_meal && minutes > cfg.meal_min {
                    list.push((BlockKind::Meal, start, cfg.meal_min));
                    start += cfg.meal_min;
                    minutes -= cfg.meal_min;
                    need_meal = false;
                }
                if need_rest && minutes > cfg.rest_min {
                    list.push((BlockKind::Rest, start, cfg.rest_min));
                    start += cfg.rest_min;
                    minutes -= cfg.rest_min;
                    need_rest = false;
                }
            }
            BlockKind::Work => {}
        }
        list.push((kind, start, minutes));
    }
    list.iter()
        .enumerate()
        .map(|(i, (kind, start, minutes))| {
            let (step, cap) = match kind {
                BlockKind::Road => (cfg.step_road_min, cfg.max_road),
                BlockKind::Sleep => (cfg.step_sleep_min, cfg.max_sleep),
                _ => (cfg.default_step_min, cfg.default_max),
            };
            let step = step.max(1);
            PlannedScene {
                key: format!("d{day}:{i:02}:{}", kind.key()),
                kind: *kind,
                start_min: *start,
                minutes: *minutes,
                step_min: step,
                max_moments: cap.min(minutes.div_ceil(step)).max(1),
            }
        })
        .collect()
}

/// Leave by schedule (w3 3.14): with a shift `[s0, s1)` and `road` minutes to work, a person is
/// due to leave while `start = s0 - road <= local < s1`; a departure before midnight wraps.
pub fn schedule_due(local: u32, s0: u32, s1: u32, road: u32, day_minutes: u32) -> bool {
    let start = i64::from(s0) - i64::from(road);
    let (l, end, dm) = (i64::from(local), i64::from(s1), i64::from(day_minutes));
    if start >= 0 {
        start <= l && l < end
    } else {
        l >= start + dm || l < end
    }
}

/// Sampling step of the life agent's schedule for the day plan, local minutes (\[NEW\]).
pub const SCHEDULE_STEP_MIN: u32 = 10;

/// The block of a life-agent schedule row (w3 3.17 "blocks of the life agent's schedule"): the
/// role with the highest score (ties: the first in role order) - sleep, work, eat or drink as a
/// meal, rest; washing, housing, talk and an empty row are time at home.
pub fn role_block(scores: &we_mind::agency::schedule::RoleScores) -> BlockKind {
    use we_mind::Role;
    let mut best: Option<(Role, i32)> = None;
    for (r, s) in scores {
        if best.is_none_or(|b| *s > b.1) {
            best = Some((*r, *s));
        }
    }
    match best.map(|b| b.0) {
        Some(Role::Sleep) => BlockKind::Sleep,
        Some(Role::Work) => BlockKind::Work,
        Some(Role::Eat | Role::Drink) => BlockKind::Meal,
        Some(Role::Rest) => BlockKind::Rest,
        Some(Role::Flee) => BlockKind::Other,
        Some(Role::Wash | Role::Housing | Role::Talk) | None => BlockKind::Home,
    }
}

/// Blocks of a local day from schedule rows sampled every `step` minutes from minute 0
/// (`rows[i]` covers `[i*step, (i+1)*step)`, the last clipped to the day): consecutive equal
/// kinds merge; the road to work (`road` minutes) is cut from the block before each work block
/// and the road home from the block after it. Sorted, no overlap, covering the day.
pub fn schedule_blocks(
    rows: &[BlockKind],
    step: u32,
    road: u32,
    day_minutes: u32,
) -> Vec<(BlockKind, u32, u32)> {
    let dm = day_minutes.max(1);
    let step = step.max(1);
    let mut out: Vec<(BlockKind, u32, u32)> = Vec::new();
    for (i, k) in rows.iter().enumerate() {
        let start = (i as u32).saturating_mul(step);
        if start >= dm {
            break;
        }
        let len = step.min(dm - start);
        match out.last_mut() {
            Some(last) if last.0 == *k => last.2 += len,
            _ => out.push((*k, start, len)),
        }
    }
    if road == 0 {
        return out;
    }
    let mut with_road: Vec<(BlockKind, u32, u32)> = Vec::new();
    let n = out.len();
    for i in 0..n {
        let (k, s, m) = out[i];
        let mut s = s;
        let mut m = m;
        let next_work = i + 1 < n && out[i + 1].0 == BlockKind::Work && k != BlockKind::Work;
        let prev_work = i > 0 && out[i - 1].0 == BlockKind::Work && k != BlockKind::Work;
        if prev_work && m > 0 {
            let r = road.min(m);
            with_road.push((BlockKind::Road, s, r));
            s += r;
            m -= r;
        }
        if next_work && m > 0 {
            let r = road.min(m);
            if m > r {
                with_road.push((k, s, m - r));
            }
            with_road.push((BlockKind::Road, s + m - r, r));
            continue;
        }
        if m > 0 {
            with_road.push((k, s, m));
        }
    }
    with_road
}

/// Hours of sleep in a standard day (\[NEW\] \[unverified\]: the usual adult 8 h).
pub const SLEEP_STD_MIN: u32 = 480;
/// Minutes from waking to leaving for work (\[NEW\] \[unverified\]).
pub const MORNING_STD_MIN: u32 = 60;
/// Wake-up on a free day, standard minute (\[NEW\] \[unverified\]: 07:00).
pub const FREE_WAKE_STD: u32 = 420;

/// The blocks of a person's local day (\[NEW\]: the source reads them from the life agent's
/// schedule rows; here they follow the job): sleep before waking, home, the road to work, the
/// shift, the road back, home, sleep. Blocks are clipped to `[0, day_minutes)`, sorted by start
/// and never overlap. `shift` is in local minutes, `road` local minutes one way.
pub fn day_blocks(
    shift: Option<(u32, u32)>,
    workday: bool,
    road: u32,
    day_minutes: u32,
) -> Vec<(BlockKind, u32, u32)> {
    let dm = day_minutes.max(1);
    let scale = |std: u32| (u64::from(std) * u64::from(dm) / 1440) as u32;
    let sleep = scale(SLEEP_STD_MIN);
    // Day-relative rows from waking: (kind, length).
    let mut rows: Vec<(BlockKind, u32)> = Vec::new();
    let wake = match shift.filter(|_| workday) {
        Some((s0, s1)) => {
            let len = (i64::from(s1) - i64::from(s0)).rem_euclid(i64::from(dm)) as u32;
            let morning = scale(MORNING_STD_MIN);
            let road = road.min(dm / 4);
            let used = morning + 2 * road + len + sleep;
            if used > dm {
                // A shift that leaves no evening: sleep shrinks to what is left.
                rows.push((BlockKind::Home, morning.min(dm)));
            } else {
                rows.push((BlockKind::Home, morning));
            }
            rows.push((BlockKind::Road, road));
            rows.push((BlockKind::Work, len));
            rows.push((BlockKind::Road, road));
            let left = dm.saturating_sub(morning + 2 * road + len);
            let sl = sleep.min(left);
            rows.push((BlockKind::Home, left - sl));
            rows.push((BlockKind::Sleep, sl));
            (i64::from(s0) - i64::from(road) - i64::from(morning)).rem_euclid(i64::from(dm)) as u32
        }
        None => {
            rows.push((BlockKind::Home, dm - sleep));
            rows.push((BlockKind::Sleep, sleep));
            scale(FREE_WAKE_STD)
        }
    };
    // Lay the rows on the circle from waking and cut them at midnight.
    let mut out: Vec<(BlockKind, u32, u32)> = Vec::new();
    let mut t = wake;
    for (k, len) in rows {
        if len == 0 {
            continue;
        }
        let end = t + len;
        if end <= dm {
            out.push((k, t, len));
        } else if t >= dm {
            out.push((k, t - dm, len));
        } else {
            out.push((k, t, dm - t));
            out.push((k, 0, end - dm));
        }
        t = end;
    }
    let mut norm: Vec<(BlockKind, u32, u32)> =
        out.into_iter().map(|(k, s, l)| (k, s % dm, l)).collect();
    norm.sort_by_key(|r| r.1);
    // Join neighbours of one kind (the cut at midnight), keep no overlap.
    let mut merged: Vec<(BlockKind, u32, u32)> = Vec::new();
    for r in norm {
        if let Some(last) = merged.last_mut() {
            if last.0 == r.0 && last.1 + last.2 == r.1 {
                last.2 += r.2;
                continue;
            }
            if last.1 + last.2 > r.1 {
                continue;
            }
        }
        merged.push(r);
    }
    merged
}

/// End rules of a planned scene (w3 3.17): time of the block, the moment cap, idle and the lead
/// leaving; all but the cap only from `min_moments` on.
pub fn planned_ends(p: &PlannedScene, cfg: &SceneConfig) -> Vec<EndRule> {
    vec![
        EndRule {
            kind: EndKind::Time,
            arg: Some(IntOrStr::Int(i64::from(p.minutes))),
            min_moments: cfg.min_moments,
        },
        EndRule {
            kind: EndKind::Moments,
            arg: Some(IntOrStr::Int(i64::from(p.max_moments.max(cfg.min_moments)))),
            min_moments: 0,
        },
        EndRule {
            kind: EndKind::Idle,
            arg: Some(IntOrStr::Int(i64::from(cfg.idle_moments))),
            min_moments: cfg.min_moments,
        },
        EndRule {
            kind: EndKind::Left,
            arg: None,
            min_moments: cfg.min_moments,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::PersonId;

    fn a(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    #[test]
    fn the_calendar_view_follows_hemisphere_and_literacy() {
        use we_contracts::scales::Season;
        let day = |d: i64| we_core::time::Instant::at_minute(d * 1440);
        let (s, doy, y) = calendar_view(day(180), Some(45.0), false);
        assert_eq!((s, doy, y), (Some(Season::Summer), None, None));
        let (s, doy, y) = calendar_view(day(180), Some(-45.0), true);
        assert_eq!(s, Some(Season::Winter));
        assert_eq!(doy, Some(181));
        assert_eq!(y, Some(0));
        assert_eq!(calendar_view(day(10), Some(2.0), false).0, None);
        assert_eq!(
            calendar_view(day(10), Some(50.0), false).0,
            Some(Season::Winter)
        );
        assert_eq!(calendar_view(day(100), None, true).1, Some(101));
    }

    #[test]
    fn distance_bands_follow_the_step_table() {
        assert_eq!(dist_band(0.0), DistBand::Close);
        assert_eq!(dist_band(0.92), DistBand::Close);
        assert_eq!(dist_band(0.93), DistBand::TwoSteps);
        assert_eq!(dist_band(1.4193), DistBand::TwoSteps);
        assert_eq!(dist_band(3.66), DistBand::FewSteps);
        assert_eq!(dist_band(7.0965), DistBand::TenSteps);
        assert_eq!(dist_band(14.193), DistBand::TwentySteps);
        assert_eq!(dist_band(14.2), DistBand::Far);
        assert_eq!(dist_band(f64::NAN), DistBand::Close);
    }

    #[test]
    fn weather_scales() {
        // w3 3.7 test_scene_weather_words.
        assert_eq!(precip_view(0.0, 0.0, Some(10.0)), None);
        assert_eq!(precip_view(1.0, 0.0, Some(-3.0)), Some(PrecipView::Snow));
        assert_eq!(precip_view(0.0, 1.0, Some(-3.0)), Some(PrecipView::Snow));
        // Snow in warm air is sleet or rain, never snow.
        assert_eq!(precip_view(1.0, 0.5, Some(1.0)), Some(PrecipView::Sleet));
        assert_eq!(precip_view(0.2, 1.0, Some(1.0)), Some(PrecipView::Rain));
        assert_eq!(precip_view(0.0, 1.0, Some(12.0)), Some(PrecipView::Rain));
        // Unknown air keeps the old choice.
        assert_eq!(precip_view(0.1, 1.0, None), Some(PrecipView::Snow));
        assert_eq!(precip_view(0.0, 1.0, None), Some(PrecipView::Rain));
        assert_eq!(precip_view(f64::NAN, 0.0, None), None);
        assert_eq!(wind_view(0.5), WindView::Calm);
        assert_eq!(wind_view(20.0), WindView::Gale);
        assert_eq!(warmth_view(-1.0), WarmthView::Freezing);
        assert_eq!(warmth_view(35.0), WarmthView::Hot);
        assert_eq!(light_view(0.0), LightView::Dark);
        assert_eq!(light_view(50_000.0), LightView::Bright);
        assert_eq!(canopy_light(LightView::Bright, 0.1), LightView::Dim);
        assert_eq!(canopy_light(LightView::Bright, 0.5), LightView::HalfShade);
        assert_eq!(canopy_light(LightView::Dark, 0.9), LightView::Dark);
        assert_eq!(day_part(0, 1440), DayPart::Night);
        assert_eq!(day_part(800, 1440), DayPart::Day);
        assert_eq!(day_part(1439, 1440), DayPart::Evening);
    }

    #[test]
    fn seating_keeps_sides_apart_and_own_side_in_talk_distance() {
        let cast = vec![
            Seat {
                actor: a(1),
                side: Some(1),
                fixed: None,
            },
            Seat {
                actor: a(2),
                side: Some(1),
                fixed: None,
            },
            Seat {
                actor: a(3),
                side: Some(2),
                fixed: None,
            },
            Seat {
                actor: a(4),
                side: None,
                fixed: Some(Xy { x: 99.0, y: -4.0 }),
            },
        ];
        let s = seat(&cast, 12.0);
        assert_eq!(s.len(), 4);
        let d = |x: u64, y: u64| {
            let (p, q) = (s[&a(x)].0, s[&a(y)].0);
            we_core::math::sqrt((p.x - q.x) * (p.x - q.x) + (p.y - q.y) * (p.y - q.y))
        };
        assert!((d(1, 2) - TALK_M).abs() < 1e-9);
        assert!(d(1, 3) >= apart_m(12.0) - 1e-9);
        // The fixed point is clamped onto the arena.
        assert_eq!(s[&a(4)].0, Xy { x: 12.0, y: 0.0 });
        for (p, f) in s.values() {
            assert!((0.0..=12.0).contains(&p.x) && (0.0..=12.0).contains(&p.y));
            assert!((0.0..360.0).contains(f));
        }
        // Deterministic and independent of the cast order.
        let mut rev = cast.clone();
        rev.reverse();
        assert_eq!(seat(&rev, 12.0), s);
    }

    #[test]
    fn crowded_rows_never_overlap_shoulders() {
        let cast: Vec<Seat> = (0..30)
            .map(|i| Seat {
                actor: a(i),
                side: Some(1),
                fixed: None,
            })
            .collect();
        let s = seat(&cast, 3.0);
        let xs: Vec<f64> = s.values().map(|v| v.0.x).collect();
        assert!(xs.iter().all(|x| (0.0..=3.0).contains(x)));
    }

    #[test]
    fn speech_fits_the_budget() {
        assert_eq!(syllables("hello friend"), 3);
        assert_eq!(syllables("привет, как дела"), 5);
        assert_eq!(syllables("..."), 0);
        assert_eq!(speech_band(0), SpeechBand::NoWord);
        assert_eq!(speech_band(4), SpeechBand::OneWord);
        assert_eq!(speech_band(9), SpeechBand::TwoThreeWords);
        assert_eq!(speech_band(20), SpeechBand::ShortPhrase);
        assert_eq!(speech_band(21), SpeechBand::Free);
        assert_eq!(
            fit_speech("run away now", 10, SayOverMode::World),
            Some(("run away now".into(), false))
        );
        assert_eq!(
            fit_speech("run away now", 3, SayOverMode::World),
            Some(("run away".into(), true))
        );
        assert_eq!(fit_speech("run away now", 3, SayOverMode::Reject), None);
        assert_eq!(
            fit_speech("stop, or I shoot you", 2, SayOverMode::Phrase),
            Some(("stop".into(), true))
        );
        assert_eq!(fit_speech("anything", 0, SayOverMode::World), None);
        assert_eq!(fit_speech("   ", 9, SayOverMode::World), None);
    }

    #[test]
    fn urge_is_weighted_and_clamped() {
        let w = UrgeWeights::default();
        assert_eq!(speech_urge(&UrgeIn::default(), &w), 0.0);
        let all = UrgeIn {
            threat: 1.0,
            goal: 1.0,
            rank: 1.0,
            relation: 1.0,
            talkative: 1.0,
            ..UrgeIn::default()
        };
        assert!((speech_urge(&all, &w) - 0.85).abs() < 1e-12);
        let hurt = UrgeIn {
            breath_pain: 1.0,
            exposure: 1.0,
            ping_pong: 1,
            ..all
        };
        assert!((speech_urge(&hurt, &w) - 0.30).abs() < 1e-12);
        // The damping grows with the run of own lines to the same addressee.
        let run3 = UrgeIn { ping_pong: 3, ..hurt };
        assert!((speech_urge(&run3, &w) - 0.20).abs() < 1e-12);
        assert_eq!(
            speech_urge(
                &UrgeIn {
                    threat: f64::NAN,
                    ..UrgeIn::default()
                },
                &w
            ),
            0.0
        );
    }

    #[test]
    fn resolve_order_is_reaction_then_seconds_then_id() {
        assert_eq!(reaction_ms(1.0), 240.0);
        assert_eq!(reaction_ms(0.0), 24_000.0);
        let rows = vec![
            (a(3), 240.0, 2.0),
            (a(1), 300.0, 1.0),
            (a(2), 240.0, 2.0),
            (a(4), 240.0, 1.0),
        ];
        assert_eq!(resolve_order(&rows), vec![a(4), a(2), a(3), a(1)]);
    }

    fn spec(kind: SceneKind, max: u32) -> SceneSpec {
        SceneSpec {
            key: we_contracts::keys::SceneKey::new("t.scene").unwrap(),
            kind,
            place: we_core::id::PlaceId(1),
            start: we_core::time::Instant::ZERO,
            step: we_core::time::Span::seconds(3),
            cast: vec![],
            ends: vec![],
            max_moments: max,
            beats: vec![],
        }
    }

    #[test]
    fn end_rules() {
        let cfg = SceneConfig::default();
        let s = spec(SceneKind::Daily, 10);
        let live = EndFacts {
            moments: 1,
            leads_present: 1,
            present: 2,
            ..EndFacts::default()
        };
        assert_eq!(scene_end(&s, &cfg, &live), None);
        assert_eq!(
            scene_end(
                &s,
                &cfg,
                &EndFacts {
                    moments: 10,
                    ..live.clone()
                }
            ),
            Some(EndKind::Moments)
        );
        assert_eq!(
            scene_end(
                &s,
                &cfg,
                &EndFacts {
                    present: 0,
                    ..live.clone()
                }
            ),
            Some(EndKind::Left)
        );
        assert_eq!(
            scene_end(
                &s,
                &cfg,
                &EndFacts {
                    leads_present: 0,
                    ..live.clone()
                }
            ),
            Some(EndKind::Left)
        );
        // Idle waits for min_moments.
        assert_eq!(
            scene_end(
                &s,
                &cfg,
                &EndFacts {
                    idle: 4,
                    ..live.clone()
                }
            ),
            None
        );
        assert_eq!(
            scene_end(
                &s,
                &cfg,
                &EndFacts {
                    idle: 4,
                    moments: 4,
                    ..live.clone()
                }
            ),
            Some(EndKind::Idle)
        );
        let f = spec(SceneKind::Fight, 50);
        assert_eq!(
            scene_end(
                &f,
                &cfg,
                &EndFacts {
                    fight_end: Some(EndKind::Fled),
                    ..live.clone()
                }
            ),
            Some(EndKind::Fled)
        );
        let mut e = spec(SceneKind::Daily, 50);
        e.ends = vec![
            EndRule {
                kind: EndKind::Event,
                arg: Some(IntOrStr::Str("door.closed".into())),
                min_moments: 0,
            },
            EndRule {
                kind: EndKind::Time,
                arg: Some(IntOrStr::Int(2)),
                min_moments: 0,
            },
        ];
        assert_eq!(
            scene_end(
                &e,
                &cfg,
                &EndFacts {
                    moments: 3,
                    codes: vec!["door.closed".into()],
                    ..live.clone()
                }
            ),
            Some(EndKind::Event)
        );
        assert_eq!(
            scene_end(
                &e,
                &cfg,
                &EndFacts {
                    moments: 3,
                    seconds: 120.0,
                    ..live.clone()
                }
            ),
            Some(EndKind::Time)
        );
        assert_eq!(
            scene_end(
                &e,
                &cfg,
                &EndFacts {
                    moments: 3,
                    seconds: 119.0,
                    ..live
                }
            ),
            None
        );
    }

    #[test]
    fn near_duplicates_follow_the_repeat_rules() {
        assert!(near_duplicate("I do not know.", "i do not KNOW"));
        // Head of two words, three words each.
        assert!(near_duplicate("Hold the line brothers", "Hold the gate now"));
        // One word edit.
        assert!(near_duplicate("keep the line, brothers", "keep line, brothers"));
        assert!(!near_duplicate("Where is the well", "Who owns the mill"));
        assert!(!near_duplicate("", "anything"));
        // Symmetric.
        for (x, y) in [("Good day.", "Good day to you"), ("Stay back!", "Back!")] {
            assert_eq!(near_duplicate(x, y), near_duplicate(y, x));
        }
        assert_eq!(act_line(SpeechAct::Greeting), "Good day.");
    }

    #[test]
    fn end_rule_args_and_own_gates() {
        let cfg = SceneConfig::default();
        let rule = |kind, arg, min_moments| EndRule {
            kind,
            arg,
            min_moments,
        };
        let live = EndFacts {
            moments: 5,
            leads_present: 1,
            present: 3,
            present_persons: vec![1, 2, 3],
            ..EndFacts::default()
        };
        let mut s = spec(SceneKind::Daily, 50);
        // Idle uses its arg, not the config's idle_moments (4).
        s.ends = vec![rule(EndKind::Idle, Some(IntOrStr::Int(2)), 0)];
        assert_eq!(
            scene_end(&s, &cfg, &EndFacts { idle: 2, ..live.clone() }),
            Some(EndKind::Idle)
        );
        assert_eq!(scene_end(&s, &cfg, &EndFacts { idle: 1, ..live.clone() }), None);
        // A moments rule is a limit and is never gated.
        s.ends = vec![rule(EndKind::Moments, Some(IntOrStr::Int(2)), 9)];
        assert_eq!(
            scene_end(&s, &cfg, &EndFacts { moments: 2, ..live.clone() }),
            Some(EndKind::Moments)
        );
        // A rule is gated only by its own min_moments (cfg.min_moments = 3 does not apply).
        s.ends = vec![rule(EndKind::Event, Some(IntOrStr::Str("x".into())), 0)];
        let ev = EndFacts {
            moments: 1,
            codes: vec!["x".into()],
            ..live.clone()
        };
        assert_eq!(scene_end(&s, &cfg, &ev), Some(EndKind::Event));
        s.ends[0].min_moments = 2;
        assert_eq!(scene_end(&s, &cfg, &ev), None);
        // Left without arg: only the lead counts; seconds gone do not end the scene.
        s.ends = vec![rule(EndKind::Left, None, 0)];
        assert_eq!(scene_end(&s, &cfg, &EndFacts { present: 1, ..live.clone() }), None);
        // Left with an arg: that person.
        s.ends = vec![rule(EndKind::Left, Some(IntOrStr::Str("p2".into())), 0)];
        assert_eq!(scene_end(&s, &cfg, &live), None);
        assert_eq!(
            scene_end(
                &s,
                &cfg,
                &EndFacts {
                    present_persons: vec![1, 3],
                    ..live.clone()
                }
            ),
            Some(EndKind::Left)
        );
        // Objective and side rules match their args.
        s.ends = vec![
            rule(EndKind::ObjectiveDone, Some(IntOrStr::Str("caught".into())), 0),
            rule(EndKind::SideStopped, Some(IntOrStr::Int(2)), 0),
        ];
        let lost = EndFacts {
            objective_done: true,
            objectives: vec!["lost".into()],
            side_stopped: true,
            stopped_sides: vec![1],
            ..live.clone()
        };
        assert_eq!(scene_end(&s, &cfg, &lost), None);
        assert_eq!(
            scene_end(
                &s,
                &cfg,
                &EndFacts {
                    objectives: vec!["caught".into()],
                    ..lost.clone()
                }
            ),
            Some(EndKind::ObjectiveDone)
        );
        assert_eq!(
            scene_end(
                &s,
                &cfg,
                &EndFacts {
                    stopped_sides: vec![2],
                    ..lost
                }
            ),
            Some(EndKind::SideStopped)
        );
    }

    #[test]
    fn day_plan_covers_the_day_and_inserts_meal_and_rest_at_place_changes() {
        let cfg = SceneConfig::default();
        let covers = |plan: &[PlannedScene], from: u32, to: u32| {
            let mut at = from;
            for p in plan {
                assert_eq!(p.start_min, at, "hole or overlap at {at}: {plan:?}");
                at += p.minutes;
            }
            assert_eq!(at, to);
        };
        // The reviewer's day: short roads, tired after the night.
        let day = [
            (BlockKind::Sleep, 0, 420),
            (BlockKind::Road, 420, 15),
            (BlockKind::Work, 435, 480),
            (BlockKind::Road, 915, 15),
            (BlockKind::Home, 930, 510),
        ];
        let plan = plan_day(7, &day, 0.0, 0.9, &cfg);
        covers(&plan, 0, 1440);
        let kinds: Vec<BlockKind> = plan.iter().map(|p| p.kind).collect();
        // Sleep clears tiredness: no rest; the short roads join the next block.
        assert_eq!(
            kinds,
            vec![BlockKind::Sleep, BlockKind::Work, BlockKind::Home]
        );
        assert_eq!((plan[1].start_min, plan[1].minutes), (420, 495));
        assert_eq!(plan[0].key, "d7:00:sleep");
        assert_eq!((plan[0].step_min, plan[0].max_moments), (30, 2));
        // Hungry and tired, awake from a nap block: meal and rest go at the long road.
        let blocks = [
            (BlockKind::Home, 0, 420),
            (BlockKind::Road, 420, 95),
            (BlockKind::Work, 515, 400),
            (BlockKind::Road, 915, 45),
            (BlockKind::Home, 960, 480),
        ];
        let plan = plan_day(7, &blocks, 0.7, 0.8, &cfg);
        covers(&plan, 0, 1440);
        let kinds: Vec<BlockKind> = plan.iter().map(|p| p.kind).collect();
        // At home first (the same place): meal, rest, then home.
        assert_eq!(
            kinds,
            vec![
                BlockKind::Meal,
                BlockKind::Rest,
                BlockKind::Home,
                BlockKind::Road,
                BlockKind::Work,
                BlockKind::Road,
                BlockKind::Home
            ]
        );
        // Work is never cut.
        assert_eq!((plan[4].start_min, plan[4].minutes), (515, 400));
        // Leaving after the night, hungry: the meal goes at the start of the road (65 >= 20
        // minutes of road remain); the night's sleep already cleared tiredness, so no rest.
        let away = [
            (BlockKind::Sleep, 0, 420),
            (BlockKind::Road, 420, 95),
            (BlockKind::Work, 515, 925),
        ];
        let plan = plan_day(7, &away, 0.7, 0.8, &cfg);
        covers(&plan, 0, 1440);
        let kinds: Vec<BlockKind> = plan.iter().map(|p| p.kind).collect();
        assert_eq!(
            kinds,
            vec![BlockKind::Sleep, BlockKind::Meal, BlockKind::Road, BlockKind::Work]
        );
        assert_eq!((plan[1].start_min, plan[1].minutes), (420, 30));
        assert_eq!((plan[2].start_min, plan[2].minutes), (450, 65));
        // Overlaps wait for the earlier block; holes are home.
        let messy = [
            (BlockKind::Work, 100, 200),
            (BlockKind::Sleep, 0, 150),
            (BlockKind::Home, 400, 40),
        ];
        let plan = plan_day(1, &messy, 0.0, 0.0, &cfg);
        covers(&plan, 0, 440);
        let kinds: Vec<BlockKind> = plan.iter().map(|p| p.kind).collect();
        assert_eq!(
            kinds,
            vec![BlockKind::Sleep, BlockKind::Work, BlockKind::Home, BlockKind::Home]
        );
        // Not hungry, not tired: nothing inserted.
        assert_eq!(plan_day(7, &blocks, 0.1, 0.1, &cfg).len(), 5);
        assert_eq!(arena_side(Some(100.0)), Some(10.0));
        assert_eq!(arena_side(Some(1.0)), Some(3.0));
        assert_eq!(arena_side(None), None);
        assert_eq!(arena_side(Some(f64::NAN)), None);
        assert_eq!(frame_side(2), 3.0);
        assert!((frame_side(5) - 5.0 * TALK_M).abs() < 1e-12);
        assert_eq!(cost_class(0.0), CostClass::Instant);
        assert_eq!(cost_class(30.0), CostClass::Minutes);
        assert_eq!(cost_class(5000.0), CostClass::Days);
    }

    fn st(n: u64, side: Option<u64>) -> Seat {
        Seat {
            actor: a(n),
            side,
            fixed: None,
        }
    }

    #[test]
    fn seating_splits_own_chains_with_an_enemy_and_relaxes_overlaps() {
        // B3: 1 own 2, 2 own 3, 1 apart 3 -> 1 and 3 never share a ring.
        let rel = |x: ActorId, y: ActorId| {
            let mut k = [x, y];
            k.sort();
            if k == [a(1), a(3)] {
                Standing::Apart
            } else {
                Standing::Own
            }
        };
        let sees = |_: ActorId, _: ActorId| Some(30.0);
        let s = seat_full(&[st(1, None), st(2, None), st(3, None)], 20.0, &rel, &sees);
        assert_eq!(s.groups, vec![vec![a(1), a(2)], vec![a(3)]]);
        let d13 = s.at[&a(1)].0.dist(s.at[&a(3)].0);
        assert!(d13 > TALK_M, "1 and 3 stand apart: {d13}");
        // 8.4: a fixed actor is an obstacle; nobody overlaps him or anyone else.
        let mut cast = vec![st(1, Some(1)), st(2, Some(1)), st(3, Some(1))];
        cast.push(Seat {
            actor: a(9),
            side: Some(1),
            fixed: Some(Xy { x: 5.0, y: 5.0 }),
        });
        let s = seat_full(&cast, 10.0, &rel, &sees);
        assert_eq!(s.at[&a(9)].0, Xy { x: 5.0, y: 5.0 });
        let ps: Vec<Xy> = s.at.values().map(|v| v.0).collect();
        for i in 0..ps.len() {
            for j in (i + 1)..ps.len() {
                assert!(ps[i].dist(ps[j]) >= SEAT_MIN_M - 1e-6, "{ps:?}");
            }
        }
        // Overlap relaxation alone: two on one point split along x; a pinned one stays.
        let mut at = BTreeMap::new();
        at.insert(a(1), (Xy { x: 2.0, y: 2.0 }, 0.0));
        at.insert(a(2), (Xy { x: 2.0, y: 2.0 }, 0.0));
        let pinned: BTreeSet<ActorId> = [a(1)].into_iter().collect();
        relax_overlaps(&mut at, &pinned, 10.0);
        assert_eq!(at[&a(1)].0, Xy { x: 2.0, y: 2.0 });
        assert!((at[&a(2)].0.dist(at[&a(1)].0) - SEAT_MIN_M).abs() < 1e-9);
        // Arrivals take the door, then the next free points along its wall.
        let door = Xy { x: 10.0, y: 5.0 };
        assert_eq!(wall_spot(door, &[], 10.0), door);
        let p1 = wall_spot(door, &[door], 10.0);
        assert_eq!(p1.x, 10.0);
        assert!((p1.y - (5.0 + SEAT_MIN_M)).abs() < 1e-9);
        let p2 = wall_spot(door, &[door, p1], 10.0);
        assert!((p2.y - (5.0 - SEAT_MIN_M)).abs() < 1e-9);
    }

    #[test]
    fn full_seating_spec_cases() {
        let unknown = |_: ActorId, _: ActorId| Standing::Unknown;
        let no_light = |_: ActorId, _: ActorId| None;
        // Unknown relations keep the legacy diagonal v = side*(k+1)/(n+1).
        let s = seat_full(
            &[st(2, None), st(1, None), st(3, None)],
            8.0,
            &unknown,
            &no_light,
        );
        assert!(s.diagonal);
        for (k, id) in [1u64, 2, 3].iter().enumerate() {
            let v = 8.0 * (k as f64 + 1.0) / 4.0;
            let p = s.at[&a(*id)].0;
            assert!((p.x - v).abs() < 1e-12 && (p.y - v).abs() < 1e-12);
        }
        // Two own people: within talk distance, not on one point.
        let own = |_: ActorId, _: ActorId| Standing::Own;
        let s = seat_full(&[st(1, None), st(2, None)], 8.0, &own, &no_light);
        let d = s.at[&a(1)].0.dist(s.at[&a(2)].0);
        assert!(d > 0.0 && d <= TALK_M + 1e-9, "{d}");
        assert_eq!(s.groups.len(), 1);
        // Enemies stand at the mutual sight range and face each other exactly.
        let apart = |_: ActorId, _: ActorId| Standing::Apart;
        let rng = 9.0 * (1.0 - SEAT_INSIDE);
        let sees = move |_: ActorId, _: ActorId| Some(rng);
        let s = seat_full(&[st(1, None), st(2, None)], 40.0, &apart, &sees);
        let (p, fp) = s.at[&a(1)];
        let (q, fq) = s.at[&a(2)];
        assert!((p.dist(q) - rng).abs() < 1e-9, "{}", p.dist(q));
        assert!((fp - facing(p, q)).abs() < 1e-6 && (fq - facing(q, p)).abs() < 1e-6);
        assert!(!s.lux_gap);
        // Different heights: the one-way ranges differ and the smaller wins.
        let uneven = |x: ActorId, _: ActorId| Some(if x == a(1) { 12.0 } else { 7.0 });
        let s = seat_full(&[st(1, None), st(2, None)], 40.0, &apart, &uneven);
        assert!((s.at[&a(1)].0.dist(s.at[&a(2)].0) - 7.0).abs() < 1e-9);
        // One-way enemy stance is enough; no light: across the whole arena, inside it.
        let one_way = |x: ActorId, _: ActorId| {
            if x == a(1) {
                Standing::Apart
            } else {
                Standing::Unknown
            }
        };
        let s = seat_full(&[st(1, None), st(2, None)], 8.0, &one_way, &no_light);
        assert!(s.lux_gap);
        let d = s.at[&a(1)].0.dist(s.at[&a(2)].0);
        assert!(d > TALK_M);
        assert!(s
            .at
            .values()
            .all(|(p, _)| (0.0..=8.0).contains(&p.x) && (0.0..=8.0).contains(&p.y)));
        // Sides on both win over the stance; a fixed point is kept exactly.
        let mut cast = vec![st(1, Some(1)), st(2, Some(1)), st(3, Some(2))];
        cast.push(Seat {
            actor: a(4),
            side: None,
            fixed: Some(Xy { x: 3.0, y: 7.0 }),
        });
        let s = seat_full(&cast, 10.0, &unknown, &no_light);
        assert_eq!(s.at[&a(4)].0, Xy { x: 3.0, y: 7.0 });
        assert!(s.at[&a(1)].0.dist(s.at[&a(2)].0) <= TALK_M + 1e-9);
        assert_eq!(s.groups.len(), 2);
        // Three groups on a circle, all inside.
        let three = seat_full(
            &[st(1, Some(1)), st(2, Some(2)), st(3, Some(3))],
            12.0,
            &unknown,
            &no_light,
        );
        assert_eq!(three.groups.len(), 3);
        assert!(three
            .at
            .values()
            .all(|(p, _)| (0.0..=12.0).contains(&p.x) && (0.0..=12.0).contains(&p.y)));
    }

    #[test]
    fn leave_by_schedule_wraps_before_midnight() {
        assert!(schedule_due(470, 480, 1020, 20, 1440));
        assert!(!schedule_due(450, 480, 1020, 20, 1440));
        assert!(!schedule_due(1020, 480, 1020, 20, 1440));
        // Shift at 00:10 with a 30 minute road: due from 23:40.
        assert!(schedule_due(1425, 10, 480, 30, 1440));
        assert!(schedule_due(5, 10, 480, 30, 1440));
        assert!(!schedule_due(1400, 10, 480, 30, 1440));
    }

    #[test]
    fn action_seconds_kinds_and_npc_lines() {
        assert!(matches!(
            action_kind("strike"),
            Some(we_body::timing::ActionKind::Strike)
        ));
        assert!(matches!(
            action_kind("leave"),
            Some(we_body::timing::ActionKind::Step { n: 1 })
        ));
        assert!(action_kind("wait").is_none());
        assert_eq!(
            npc_reply(SpeechAct::Question, false).map(|r| r.0),
            Some(SpeechAct::Answer)
        );
        assert_eq!(
            npc_reply(SpeechAct::Order, true).map(|r| r.0),
            Some(SpeechAct::Refusal)
        );
        assert_eq!(
            npc_reply(SpeechAct::Request, false).map(|r| r.0),
            Some(SpeechAct::Agreement)
        );
        assert!(npc_reply(SpeechAct::Answer, false).is_none());
        assert!(must_answer(SpeechAct::Question) && !must_answer(SpeechAct::Statement));
        assert_eq!(
            pending_kind(SpeechAct::Order),
            Some(we_contracts::scales::PendingKind::Order)
        );
        assert!(pending_kind(SpeechAct::Greeting).is_none());
    }

    #[test]
    fn ambient_changes_and_neighbour_noise() {
        assert_eq!(
            ambient_change(Some(false), Some(true), Some(true), Some(false)),
            vec![
                ("weather.rain_start", Some(SoundKind::Rain)),
                ("light.dusk", None)
            ]
        );
        assert!(ambient_change(None, Some(true), None, Some(true)).is_empty());
        assert_eq!(
            ambient_change(Some(true), Some(false), Some(false), Some(true)),
            vec![("weather.rain_stop", None), ("light.dawn", None)]
        );
        assert_eq!(neighbour_noise_p(0, 6.0), 0.0);
        let one = neighbour_noise_p(1, 6.0);
        // 1 - exp(-0.01) = 0.00995
        assert!((one - 0.009950166).abs() < 1e-6);
        assert!(neighbour_noise_p(5, 6.0) > one);
        assert!(neighbour_noise_p(1, 600.0) > 0.6);
    }

    #[test]
    fn schedule_blocks_merge_rows_and_add_the_road() {
        use BlockKind::*;
        let rows = [Sleep, Sleep, Home, Work, Work, Home, Sleep];
        let b = schedule_blocks(&rows, 10, 3, 65);
        assert_eq!(
            b,
            vec![
                (Sleep, 0, 20),
                (Home, 20, 7),
                (Road, 27, 3),
                (Work, 30, 20),
                (Road, 50, 3),
                (Home, 53, 7),
                (Sleep, 60, 5)
            ]
        );
        let total: u32 = b.iter().map(|x| x.2).sum();
        assert_eq!(total, 65);
        assert_eq!(schedule_blocks(&rows, 10, 0, 70).len(), 5);
        // The schedule window of a worker: sleep at night, work in the shift.
        let s = we_mind::schedule_window(120, Some((540, 1020)), true);
        assert_eq!(role_block(&s), Sleep);
        let w = we_mind::schedule_window(720, Some((540, 1020)), true);
        assert_eq!(role_block(&w), Work);
    }

    #[test]
    fn day_blocks_cover_the_day_without_holes() {
        for (shift, work, road, dm) in [
            (Some((480u32, 1020u32)), true, 30u32, 1440u32),
            (Some((1320, 360)), true, 15, 1440),
            (None, false, 0, 1440),
            (Some((480, 1020)), false, 30, 1440),
            (Some((300, 700)), true, 20, 1000),
        ] {
            let b = day_blocks(shift, work, road, dm);
            let total: u32 = b.iter().map(|r| r.2).sum();
            assert_eq!(total, dm, "{b:?}");
            for w in b.windows(2) {
                assert_eq!(w[0].1 + w[0].2, w[1].1, "{b:?}");
            }
            assert_eq!(b[0].1, 0);
            assert!(b.iter().any(|r| r.0 == BlockKind::Sleep));
            assert_eq!(b.iter().any(|r| r.0 == BlockKind::Work), work);
        }
        let b = day_blocks(Some((480, 1020)), true, 30, 1440);
        let work = b.iter().find(|r| r.0 == BlockKind::Work).unwrap();
        assert_eq!((work.1, work.2), (480, 540));
        let cfg = SceneConfig::default();
        let plan = plan_day(3, &b, 0.7, 0.0, &cfg);
        assert!(plan.iter().any(|p| p.kind == BlockKind::Meal));
        let ends = planned_ends(&plan[0], &cfg);
        assert_eq!(ends.len(), 4);
        assert_eq!(ends[1].min_moments, 0);
    }
}
