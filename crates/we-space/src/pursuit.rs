//! Pursuit (s09 3.12): catch distance, flight routes to exits and cover, chase steps without tunnelling,
//! escape and exposed backs.

use crate::arena::{dist_xy, height_of, line_clear, move_actor, sector_of, threat_center, ArenaView, Heights, MoveGoal, Sector};
use crate::consts::anthro::catch_m as anthro_catch;
use crate::consts::{EPS, FIST_REACH_M};
use serde::{Deserialize, Serialize};
use we_contracts::arena::Arena;
use we_contracts::keys::ExitId;
use we_core::geo::Xy;
use we_core::id::{ActorId, PlaceId};

/// Run speed of the default adult when none is given, m/s (locomotion speed_ms(adult, run)).
pub const DEFAULT_RUN_MS: f64 = 3.066;

/// Distance at which a hand reaches a body: 0.7 + chest_depth(h)/2 (0.82397 m at 1.71 m).
pub fn catch_m(h: f64) -> f64 {
    anthro_catch(h)
}

/// Where to flee.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FleeTarget {
    Exit { id: ExitId, xy: Xy, margin_s: f64 },
    Cover { xy: Xy, margin_s: f64 },
    /// Straight away from the threats to the bounds.
    Away(Xy),
    Stay,
}

impl FleeTarget {
    pub fn xy(&self) -> Option<Xy> {
        match self {
            FleeTarget::Exit { xy, .. } | FleeTarget::Cover { xy, .. } | FleeTarget::Away(xy) => Some(*xy),
            FleeTarget::Stay => None,
        }
    }
}

/// Speed of an actor at a time into the chase, m/s (may model fatigue).
pub type SpeedOf<'a> = &'a dyn Fn(ActorId, f64) -> Option<f64>;

fn speed(s: SpeedOf, id: ActorId, t: f64) -> f64 {
    s(id, t).filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(DEFAULT_RUN_MS)
}

/// flee_route: open exits (rank 0) and cover points (rank 1) with a clear line; margin = t_threat - t_self
/// with t_threat = min over threats of max(0, d(threat, c) - catch)/v_threat; keep margin > 0; best by
/// (-margin, rank, index, x, y). None -> straight away from the threat centre to the nearest bounds edge;
/// no threats -> stay.
pub fn flee_route(a: &Arena, me: ActorId, threats: &[ActorId], cover: &[Xy], speed_of: SpeedOf, h: &Heights) -> FleeTarget {
    let v = ArenaView::new(a);
    let Some(pos) = v.pos(me) else { return FleeTarget::Stay };
    let here = pos.xy();
    let threats: Vec<ActorId> = threats.iter().copied().filter(|t| *t != me && v.same_place(*t, me)).collect();
    if threats.is_empty() {
        return FleeTarget::Stay;
    }
    let vs = speed(speed_of, me, 0.0);
    let margin = |c: Xy| -> Option<f64> {
        if vs <= EPS {
            return None;
        }
        let t_self = dist_xy(here, c) / vs;
        let t_threat = threats
            .iter()
            .filter_map(|t| v.pos(*t).map(|p| (t, p)))
            .map(|(t, p)| {
                let vt = speed(speed_of, *t, 0.0);
                let d = (dist_xy(p.xy(), c) - catch_m(height_of(h, *t))).max(0.0);
                if vt <= EPS {
                    f64::INFINITY
                } else {
                    d / vt
                }
            })
            .fold(f64::INFINITY, f64::min);
        Some(t_threat - t_self)
    };
    type Cand = (f64, u8, usize, f64, f64, Option<ExitId>);
    let mut cands: Vec<Cand> = Vec::new();
    for (i, e) in a.exits.iter().enumerate() {
        let c = Xy::new(e.x, e.y);
        if !e.open || !line_clear(a, here, c, false, &[], h) {
            continue;
        }
        if let Some(m) = margin(c).filter(|m| *m > 0.0) {
            cands.push((if m.is_infinite() { -1e18 } else { -m }, 0, i, c.x, c.y, Some(e.id)));
        }
    }
    for (i, c) in cover.iter().enumerate() {
        if !line_clear(a, here, *c, false, &[], h) {
            continue;
        }
        if let Some(m) = margin(*c).filter(|m| *m > 0.0) {
            cands.push((if m.is_infinite() { -1e18 } else { -m }, 1, i, c.x, c.y, None));
        }
    }
    cands.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)).then(x.3.total_cmp(&y.3)).then(x.4.total_cmp(&y.4)));
    if let Some(best) = cands.first() {
        let xy = Xy::new(best.3, best.4);
        let m = -best.0;
        return match best.5 {
            Some(id) => FleeTarget::Exit { id, xy, margin_s: m },
            None => FleeTarget::Cover { xy, margin_s: m },
        };
    }
    let centre = threat_center(a, here, &threats).unwrap_or(here);
    let (mut ux, mut uy) = (here.x - centre.x, here.y - centre.y);
    let n = (ux * ux + uy * uy).sqrt();
    if n <= EPS {
        let (hx, hy) = crate::arena::heading_vec(pos.facing.deg());
        ux = hx;
        uy = hy;
    } else {
        ux /= n;
        uy /= n;
    }
    // ray to the nearest bounds edge (t > EPS)
    let b = &a.bounds;
    let mut t = f64::INFINITY;
    for (d, lo, hi, p) in [(ux, b.x0, b.x1, here.x), (uy, b.y0, b.y1, here.y)] {
        if d > EPS {
            t = t.min((hi - p) / d);
        } else if d < -EPS {
            t = t.min((lo - p) / d);
        }
    }
    if !t.is_finite() || t <= EPS {
        return FleeTarget::Stay;
    }
    FleeTarget::Away(Xy::new(here.x + ux * t, here.y + uy * t))
}

/// Result of one chase step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChaseResult {
    pub caught_by: Option<ActorId>,
    /// Smallest centre distance to a pursuer of the same place (inf if none).
    pub gap_m: f64,
    pub exited: Option<(ExitId, Option<PlaceId>)>,
    pub seconds: f64,
}

/// One chase over 'seconds': sub-steps dt = min(seconds, catch/(2 v_max)) (no tunnelling). Each sub-step the
/// fugitive moves to its goal (default: flee_route); reaching an exit within catch distance moves him to the
/// exit's place and stops; then each pursuer (by id) of the same place moves toward him; within catch + EPS
/// -> caught. 't0' is the time into the chase (speeds may depend on it).
pub fn chase_step(a: &mut Arena, fugitive: ActorId, pursuers: &[ActorId], seconds: f64, speed_of: SpeedOf, target: Option<FleeTarget>, t0: f64, h: &Heights) -> ChaseResult {
    let mut pursuers = pursuers.to_vec();
    pursuers.sort();
    let vmax = std::iter::once(fugitive).chain(pursuers.iter().copied()).map(|i| speed(speed_of, i, t0)).fold(0.0, f64::max);
    let catch = pursuers.iter().map(|p| catch_m(height_of(h, *p))).fold(f64::INFINITY, f64::min);
    let catch = if catch.is_finite() { catch } else { catch_m(crate::consts::anthro::ADULT_HEIGHT_M) };
    let dt = if vmax > EPS { seconds.min(catch / (2.0 * vmax)) } else { seconds };
    let goal = target.unwrap_or_else(|| flee_route(a, fugitive, &pursuers, &[], speed_of, h));
    let mut t = 0.0;
    let mut res = ChaseResult { caught_by: None, gap_m: f64::INFINITY, exited: None, seconds: 0.0 };
    if dt <= 0.0 {
        return res;
    }
    while t < seconds - EPS {
        let step = dt.min(seconds - t);
        let now = t0 + t;
        if let Some(g) = goal.xy() {
            move_actor(a, fugitive, speed(speed_of, fugitive, now) * step, &MoveGoal::To(g), false, h);
        }
        t += step;
        if let FleeTarget::Exit { id, .. } = &goal {
            let fx = ArenaView::new(a).pos(fugitive).map(|p| p.xy());
            if let (Some(ex), Some(fx)) = (a.exits.iter().find(|e| e.id == *id).cloned(), fx) {
                if dist_xy(fx, Xy::new(ex.x, ex.y)) <= catch {
                    if let Some(to) = ex.to_place {
                        if let Some((_, p)) = a.actors.iter_mut().find(|(x, _)| *x == fugitive) {
                            p.place = Some(to);
                        }
                    }
                    res.exited = Some((ex.id, ex.to_place));
                    break;
                }
            }
        }
        for p in &pursuers {
            if !ArenaView::new(a).same_place(*p, fugitive) {
                continue;
            }
            move_actor(a, *p, speed(speed_of, *p, now) * step, &MoveGoal::Toward(fugitive), false, h);
            let v = ArenaView::new(a);
            if let (Some(x), Some(y)) = (v.pos(*p), v.pos(fugitive)) {
                if dist_xy(x.xy(), y.xy()) <= catch_m(height_of(h, *p)) + EPS && res.caught_by.is_none() {
                    res.caught_by = Some(*p);
                }
            }
        }
        if res.caught_by.is_some() {
            break;
        }
    }
    res.seconds = t;
    let v = ArenaView::new(a);
    if let Some(fp) = v.pos(fugitive) {
        res.gap_m = pursuers.iter().filter(|p| v.same_place(**p, fugitive)).filter_map(|p| v.pos(*p)).map(|p| dist_xy(p.xy(), fp.xy())).fold(f64::INFINITY, f64::min);
    }
    res
}

/// Escaped: no observer of the same place sees or hears the fugitive.
pub fn escaped(a: &Arena, fugitive: ActorId, observers: &[ActorId], sees: &dyn Fn(ActorId, ActorId) -> bool, hears: &dyn Fn(ActorId, ActorId) -> bool) -> bool {
    let v = ArenaView::new(a);
    !observers.iter().any(|o| *o != fugitive && v.same_place(*o, fugitive) && (sees(*o, fugitive) || hears(*o, fugitive)))
}

/// The striker is in the fugitive's rear sector (and within reach when given) in the same place.
pub fn back_exposed(a: &Arena, fugitive: ActorId, striker: ActorId, reach_m: Option<f64>, h: &Heights) -> bool {
    let v = ArenaView::new(a);
    let (Some(f), Some(s)) = (v.pos(fugitive), v.pos(striker)) else { return false };
    if !v.same_place(fugitive, striker) || sector_of(f.xy(), f.facing.deg(), s.xy()) != Sector::Rear {
        return false;
    }
    reach_m.is_none_or(|r| crate::arena::in_reach(a, striker, fugitive, r, h))
}

/// Enemies that hit the back of someone who disengages (reach default 0.7 m), sorted.
pub fn disengage_exposed(a: &Arena, who: ActorId, enemies: &[ActorId], reach_m: Option<f64>, h: &Heights) -> Vec<ActorId> {
    let r = reach_m.unwrap_or(FIST_REACH_M);
    let mut v: Vec<ActorId> = enemies.iter().copied().filter(|e| back_exposed(a, who, *e, Some(r), h)).collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::tests::{arena, p};
    use we_contracts::arena::{Exit, Pos};
    use we_contracts::scales::LinkKind;

    #[test]
    fn catch_distance() {
        assert!((catch_m(1.71) - 0.824).abs() < 1e-3);
    }

    fn chase(fug_v: f64) -> ChaseResult {
        let mut a = arena(vec![(p(1), Pos::at(10.0, 10.0)), (p(2), Pos::at(10.0, 6.0))]);
        a.exits.push(Exit { id: ExitId(1), x: 10.0, y: 20.0, to_place: Some(PlaceId(9)), open: true, kind: LinkKind::Door });
        let h = Heights::new();
        let sp = move |id: ActorId, _t: f64| if id == p(1) { Some(fug_v) } else { Some(3.0) };
        let mut last = ChaseResult { caught_by: None, gap_m: 0.0, exited: None, seconds: 0.0 };
        let mut t = 0.0;
        for _ in 0..40 {
            last = chase_step(&mut a, p(1), &[p(2)], 1.0, &sp, None, t, &h);
            t += 1.0;
            if last.caught_by.is_some() || last.exited.is_some() {
                break;
            }
        }
        last
    }

    #[test]
    fn faster_escapes_slower_caught() {
        let fast = chase(6.0);
        assert_eq!(fast.exited, Some((ExitId(1), Some(PlaceId(9)))));
        let slow = chase(1.0);
        assert_eq!(slow.caught_by, Some(p(2)));
        assert_eq!(chase(6.0), fast, "deterministic");
    }

    #[test]
    fn flee_and_backs() {
        let a = arena(vec![(p(1), Pos::at(10.0, 10.0)), (p(2), Pos::at(10.0, 9.5))]);
        let h = Heights::new();
        let none = |_: ActorId, _: f64| None;
        match flee_route(&a, p(1), &[p(2)], &[], &none, &h) {
            FleeTarget::Away(xy) => assert!((xy.y - 20.0).abs() < 1e-9),
            o => panic!("{o:?}"),
        }
        assert_eq!(flee_route(&a, p(1), &[], &[], &none, &h), FleeTarget::Stay);
        assert!(back_exposed(&a, p(1), p(2), Some(0.7), &h), "facing north, striker south");
        assert_eq!(disengage_exposed(&a, p(1), &[p(2)], None, &h), vec![p(2)]);
        assert!(escaped(&a, p(1), &[p(2)], &|_, _| false, &|_, _| false));
        assert!(!escaped(&a, p(1), &[p(2)], &|_, _| true, &|_, _| false));
    }
}
