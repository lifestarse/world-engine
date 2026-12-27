use super::*;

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
