//! Formations (s09 3.11): frontage from body and weapon, ranks and files, neighbours, flanks, gaps and their
//! filling, push chains, how many attackers fit around a target, forming up sides, maintenance (gap fillers
//! walk to their slots \[NEW\]) and the threats that feed morale.

use crate::arena::{angle_diff, bearing_xy, dist_xy, height_of, heading_vec, line_clear, sector_of, ArenaView, Heights, MoveGoal, Sector};
use crate::consts::anthro::{chest_depth_m, shoulder_width_m};
use crate::consts::EPS;
use crate::events::{EnemyFlank, EnemyOutnumber, EnemyRear, GapFilled, RankLeft};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_checks::combat::Weapon;
use we_checks::DamageKind;
use we_contracts::arena::Arena;
use we_contracts::keys::SideId;
use we_contracts::scales::ArenaPosture;
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::math;

/// Share of the reach that widens the frontage: cut 1.0, blunt 1.0, pierce 0.0 (a swing needs room, a
/// thrust does not).
pub fn lateral_share(k: DamageKind) -> f64 {
    match k {
        DamageKind::Cut | DamageKind::Blunt => 1.0,
        DamageKind::Pierce => 0.0,
    }
}

/// What a formation needs to know of a weapon.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeaponGeom {
    pub reach_m: f64,
    pub kind: DamageKind,
    /// Extra width (a shield), m.
    pub extra_m: f64,
}

impl WeaponGeom {
    pub fn of(w: &Weapon) -> WeaponGeom {
        WeaponGeom { reach_m: w.reach(), kind: w.kind, extra_m: 0.0 }
    }
}

/// Frontage of one fighter, m = shoulder(h) + reach lateral_share + extra. Sword 1.4 m at 1.71 m -> 1.84 m
/// (Polybius 18.30, 6 ft per Roman swordsman); spear -> 0.44 m (Asclepiodotus *Tactics* 4.3 synaspismos).
pub fn frontage_m(h: f64, reach_m: f64, kind: DamageKind, extra_m: f64) -> f64 {
    shoulder_width_m(h) + reach_m * lateral_share(kind) + extra_m
}

fn frontage_of(id: ActorId, h: &Heights, w: &BTreeMap<ActorId, WeaponGeom>) -> f64 {
    let hh = height_of(h, id);
    match w.get(&id) {
        Some(g) => frontage_m(hh, g.reach_m, g.kind, g.extra_m),
        None => shoulder_width_m(hh),
    }
}

/// One slot.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    pub rank: u32,
    pub file: u32,
    pub x: f64,
    pub y: f64,
}

/// A formation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Formation {
    pub side: Option<SideId>,
    /// Written as sorted `[actor, slot]` pairs (an actor id is not a plain JSON object key).
    #[serde(with = "we_contracts::validate::pairs")]
    pub slots: BTreeMap<ActorId, Slot>,
    /// ranks[r][f] = member or hole.
    pub ranks: Vec<Vec<Option<ActorId>>>,
    pub files: u32,
    pub step: f64,
    pub depth: f64,
    pub facing: f64,
    pub origin: Xy,
}

/// Where a member stands in its formation.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Flank {
    FrontLeft,
    FrontRight,
    Front,
    Rear,
    Inner,
}

/// Neighbours of a member.
#[derive(Copy, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Neighbors {
    pub left: Option<ActorId>,
    pub right: Option<ActorId>,
    pub front: Option<ActorId>,
    pub back: Option<ActorId>,
}

impl Formation {
    /// Position of a slot for a member of height h: lateral (f - (files-1)/2) step along the right vector,
    /// back r depth + chest_depth(h)/2 along -forward.
    pub fn slot_xy(&self, rank: u32, file: u32, h: f64) -> Xy {
        let (fx, fy) = heading_vec(self.facing);
        let (rx, ry) = heading_vec(self.facing + 90.0);
        let lat = (f64::from(file) - (f64::from(self.files) - 1.0) / 2.0) * self.step;
        let back = f64::from(rank) * self.depth + chest_depth_m(h) / 2.0;
        Xy::new(self.origin.x + lat * rx - back * fx, self.origin.y + lat * ry - back * fy)
    }
    fn at(&self, r: i64, f: i64) -> Option<ActorId> {
        if r < 0 || f < 0 {
            return None;
        }
        self.ranks.get(r as usize).and_then(|row| row.get(f as usize)).copied().flatten()
    }
    pub fn neighbors(&self, id: ActorId) -> Option<Neighbors> {
        let s = self.slots.get(&id)?;
        let (r, f) = (i64::from(s.rank), i64::from(s.file));
        Some(Neighbors { left: self.at(r, f - 1), right: self.at(r, f + 1), front: self.at(r - 1, f), back: self.at(r + 1, f) })
    }
    /// rank 0 -> front_left / front_right at the extreme filled files (when > 1 filled) else front; last
    /// rank -> rear; else inner.
    pub fn flank_of(&self, id: ActorId) -> Option<Flank> {
        let s = self.slots.get(&id)?;
        if s.rank == 0 {
            let filled: Vec<u32> = self.ranks.first().map(|r| r.iter().enumerate().filter(|(_, x)| x.is_some()).map(|(i, _)| i as u32).collect()).unwrap_or_default();
            if filled.len() > 1 {
                if filled.first() == Some(&s.file) {
                    return Some(Flank::FrontLeft);
                }
                if filled.last() == Some(&s.file) {
                    return Some(Flank::FrontRight);
                }
            }
            return Some(Flank::Front);
        }
        if s.rank as usize + 1 >= self.ranks.len() {
            return Some(Flank::Rear);
        }
        Some(Flank::Inner)
    }
    /// Leave a hole where the member stood.
    pub fn remove(&mut self, id: ActorId) -> Option<Slot> {
        let s = self.slots.remove(&id)?;
        if let Some(c) = self.ranks.get_mut(s.rank as usize).and_then(|r| r.get_mut(s.file as usize)) {
            *c = None;
        }
        Some(s)
    }
    /// Holes of the front rank and holes with someone behind them, in (rank, file) order.
    pub fn gaps(&self) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        for (r, row) in self.ranks.iter().enumerate() {
            for (f, c) in row.iter().enumerate() {
                if c.is_some() {
                    continue;
                }
                let behind = self.ranks.iter().skip(r + 1).any(|row| row.get(f).copied().flatten().is_some());
                if r == 0 || behind {
                    out.push((r as u32, f as u32));
                }
            }
        }
        out
    }
    /// Members of the ranks behind a gap, sorted by (distance from their arena position, else slot, to the
    /// gap slot, id), filtered by 'capable'.
    pub fn fill_candidates(&self, gap: (u32, u32), a: Option<&Arena>, h: &Heights, capable: &dyn Fn(ActorId) -> bool) -> Vec<ActorId> {
        let mut c: Vec<(f64, ActorId)> = self
            .slots
            .iter()
            .filter(|(id, s)| s.rank > gap.0 && capable(**id))
            .map(|(id, s)| {
                let here = a.and_then(|a| ArenaView::new(a).pos(*id).map(|p| p.xy())).unwrap_or(Xy::new(s.x, s.y));
                (dist_xy(here, self.slot_xy(gap.0, gap.1, height_of(h, *id))), *id)
            })
            .collect();
        c.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
        c.into_iter().map(|x| x.1).collect()
    }
    /// Move a member into a gap; its old slot becomes a hole. Returns the new slot.
    pub fn fill_gap(&mut self, gap: (u32, u32), who: ActorId, h: &Heights) -> Option<Slot> {
        if self.at(i64::from(gap.0), i64::from(gap.1)).is_some() || gap.0 as usize >= self.ranks.len() {
            return None;
        }
        self.remove(who)?;
        let xy = self.slot_xy(gap.0, gap.1, height_of(h, who));
        let s = Slot { rank: gap.0, file: gap.1, x: xy.x, y: xy.y };
        if let Some(c) = self.ranks.get_mut(gap.0 as usize).and_then(|r| r.get_mut(gap.1 as usize)) {
            *c = Some(who);
        }
        self.slots.insert(who, s);
        Some(s)
    }
    /// Members of the same file behind, until the first hole.
    pub fn push_chain(&self, id: ActorId) -> Vec<ActorId> {
        let Some(s) = self.slots.get(&id) else { return vec![] };
        let mut out = Vec::new();
        let mut r = s.rank as usize + 1;
        while let Some(m) = self.ranks.get(r).and_then(|row| row.get(s.file as usize)).copied().flatten() {
            out.push(m);
            r += 1;
        }
        out
    }
}

/// Build a formation from members in fill order: step = max frontage; files = max(1, floor((width + EPS) /
/// step)) capped at n (width <= 0 -> one rank); depth = step (Asclepiodotus 4.1); full ranks left to right,
/// the last incomplete rank centre-out.
pub fn build_formation(ids: &[ActorId], h: &Heights, w: &BTreeMap<ActorId, WeaponGeom>, front_width: f64, origin: Xy, facing: f64) -> Formation {
    let n = ids.len() as u32;
    let step = ids.iter().map(|i| frontage_of(*i, h, w)).fold(0.0, f64::max).max(EPS);
    let files = if n == 0 {
        1
    } else if front_width > 0.0 {
        (((front_width + EPS) / step).floor() as u32).clamp(1, n)
    } else {
        n
    };
    let nranks = n.div_ceil(files);
    let mut f = Formation { side: None, slots: BTreeMap::new(), ranks: vec![vec![None; files as usize]; nranks as usize], files, step, depth: step, facing: crate::arena::norm_deg(facing), origin };
    let mut it = ids.iter();
    for r in 0..nranks {
        let left = n - r * files;
        let order: Vec<u32> = if left >= files {
            (0..files).collect()
        } else {
            let c = (f64::from(files) - 1.0) / 2.0;
            let mut o: Vec<u32> = (0..files).collect();
            o.sort_by(|a, b| (f64::from(*a) - c).abs().total_cmp(&(f64::from(*b) - c).abs()).then(a.cmp(b)));
            o.truncate(left as usize);
            o
        };
        for file in order {
            let Some(id) = it.next() else { break };
            let xy = f.slot_xy(r, file, height_of(h, *id));
            f.ranks[r as usize][file as usize] = Some(*id);
            f.slots.insert(*id, Slot { rank: r, file, x: xy.x, y: xy.y });
        }
    }
    f
}

/// Enemies that can strike a target at once (s09 3.11 attackers_on): same place, not lying or under, within
/// reach + chest_depth(target)/2 + EPS with a clear line (obstacles only); by (distance, id) each takes an
/// arc of half-angle asin(min(1, (w/2)/max(d, w/2))) (w = frontage with a known weapon, else shoulder
/// width) and is accepted if its azimuth is at least the two half-angles away from every accepted one.
pub fn attackers_on(a: &Arena, target: ActorId, enemies: &[ActorId], reaches: &BTreeMap<ActorId, f64>, h: &Heights, w: &BTreeMap<ActorId, WeaponGeom>) -> Vec<ActorId> {
    let v = ArenaView::new(a);
    let Some(t) = v.pos(target) else { return vec![] };
    let tc = chest_depth_m(height_of(h, target)) / 2.0;
    let mut cand: Vec<(f64, ActorId)> = enemies
        .iter()
        .copied()
        .filter(|e| *e != target && v.same_place(*e, target))
        .filter_map(|e| v.pos(e).map(|p| (e, p)))
        .filter(|(_, p)| !matches!(p.posture, ArenaPosture::Lie | ArenaPosture::Under))
        .filter(|(e, p)| dist_xy(p.xy(), t.xy()) <= reaches.get(e).copied().unwrap_or(crate::consts::FIST_REACH_M) + tc + EPS)
        .filter(|(_, p)| line_clear(a, p.xy(), t.xy(), false, &[], h))
        .map(|(e, p)| (dist_xy(p.xy(), t.xy()), e))
        .collect();
    cand.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
    let mut acc: Vec<(ActorId, f64, f64)> = Vec::new();
    for (d, e) in cand {
        let Some(p) = v.pos(e) else { continue };
        let width = if w.contains_key(&e) { frontage_of(e, h, w) } else { shoulder_width_m(height_of(h, e)) };
        let half = math::to_deg(math::asin(((width / 2.0) / d.max(width / 2.0)).min(1.0)));
        let az = bearing_xy(t.xy(), p.xy());
        if acc.iter().all(|(_, az2, h2)| angle_diff(*az2, az).abs() >= half + h2 - EPS) {
            acc.push((e, az, half));
        }
    }
    acc.into_iter().map(|x| x.0).collect()
}

fn centroid(a: &Arena, ids: &[ActorId]) -> Option<Xy> {
    let v = ArenaView::new(a);
    let ps: Vec<Xy> = ids.iter().filter_map(|i| v.pos(*i).map(|p| p.xy())).collect();
    if ps.is_empty() {
        return None;
    }
    let n = ps.len() as f64;
    Some(Xy::new(ps.iter().map(|p| p.x).sum::<f64>() / n, ps.iter().map(|p| p.y).sum::<f64>() / n))
}

/// Form up every side with >= 2 members (only when >= 2 sides are present): face the enemies' centroid
/// (none -> the arena centre; at the centre -> the first member's facing); the front runs along x when
/// |fy| >= |fx|; width = arena extent along that axis; origin = own centroid; fill order by (distance to the
/// enemy centroid, id); slots clamped to the bounds.
pub fn form_sides(a: &Arena, sides: &BTreeMap<ActorId, SideId>, h: &Heights, w: &BTreeMap<ActorId, WeaponGeom>) -> BTreeMap<SideId, Formation> {
    let v = ArenaView::new(a);
    let mut by: BTreeMap<SideId, Vec<ActorId>> = BTreeMap::new();
    for (id, _) in &a.actors {
        if let Some(s) = sides.get(id) {
            if v.place_of(*id) == Some(a.place) {
                by.entry(*s).or_default().push(*id);
            }
        }
    }
    let mut out = BTreeMap::new();
    if by.len() < 2 {
        return out;
    }
    for (s, ids) in &by {
        if ids.len() < 2 {
            continue;
        }
        let enemies: Vec<ActorId> = by.iter().filter(|(o, _)| *o != s).flat_map(|(_, v)| v.iter().copied()).collect();
        let Some(own) = centroid(a, ids) else { continue };
        let centre = Xy::new((a.bounds.x0 + a.bounds.x1) / 2.0, (a.bounds.y0 + a.bounds.y1) / 2.0);
        let goal = centroid(a, &enemies).unwrap_or(centre);
        let facing = if dist_xy(own, goal) > EPS { bearing_xy(own, goal) } else { v.pos(ids[0]).map_or(0.0, |p| p.facing.deg()) };
        let (fx, fy) = heading_vec(facing);
        let width = if fy.abs() >= fx.abs() { a.bounds.width() } else { a.bounds.height() };
        let mut order: Vec<(f64, ActorId)> = ids.iter().map(|i| (v.pos(*i).map_or(f64::INFINITY, |p| dist_xy(p.xy(), goal)), *i)).collect();
        order.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
        let fill: Vec<ActorId> = order.into_iter().map(|x| x.1).collect();
        let mut f = build_formation(&fill, h, w, width, own, facing);
        f.side = Some(*s);
        for sl in f.slots.values_mut() {
            sl.x = sl.x.clamp(a.bounds.x0, a.bounds.x1);
            sl.y = sl.y.clamp(a.bounds.y0, a.bounds.y1);
        }
        out.insert(*s, f);
    }
    out
}

/// Walking goals that bring every member to its slot.
pub fn slot_goals(f: &Formation) -> Vec<(ActorId, MoveGoal)> {
    f.slots.iter().map(|(id, s)| (*id, MoveGoal::To(Xy::new(s.x, s.y)))).collect()
}

/// What maintenance produced.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Maintained {
    pub left: Vec<RankLeft>,
    pub filled: Vec<GapFilled>,
    /// \[NEW\] Fillers walk to their new slots (s09 7.9: no teleport).
    pub goals: Vec<(ActorId, MoveGoal)>,
}

/// Remove members who are out (RankLeft) and fill every front-rank gap with the nearest capable member from
/// behind (GapFilled + a walking goal).
pub fn maintain(f: &mut Formation, a: &Arena, out: &[ActorId], capable: &dyn Fn(ActorId) -> bool, h: &Heights) -> Maintained {
    let side = f.side.unwrap_or(SideId(0));
    let mut m = Maintained::default();
    let mut out = out.to_vec();
    out.sort();
    for id in out {
        if let Some(s) = f.remove(id) {
            m.left.push(RankLeft { side, rank: s.rank, file: s.file, person: id });
        }
    }
    let front: Vec<(u32, u32)> = f.gaps().into_iter().filter(|g| g.0 == 0).collect();
    for gap in front {
        if let Some(who) = f.fill_candidates(gap, Some(a), h, capable).first().copied() {
            if let Some(s) = f.fill_gap(gap, who, h) {
                m.filled.push(GapFilled { side, rank: s.rank, file: s.file, person: who });
                m.goals.push((who, MoveGoal::To(Xy::new(s.x, s.y))));
            }
        }
    }
    m
}

/// A morale input from formation threats.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreatEvent {
    Outnumber(EnemyOutnumber),
    Flank(EnemyFlank),
    Rear(EnemyRear),
}

/// Threats of formation members (s09 3.11 threats): own = 1 + neighbours left/right; more attackers than own
/// -> Outnumber; any attacker in the rear sector -> Rear; any in a flank sector on an open side (no
/// neighbour there, or an extreme front file) -> Flank.
pub fn formation_threats(a: &Arena, forms: &BTreeMap<SideId, Formation>, sides: &BTreeMap<ActorId, SideId>, reaches: &BTreeMap<ActorId, f64>, h: &Heights, w: &BTreeMap<ActorId, WeaponGeom>) -> Vec<ThreatEvent> {
    let v = ArenaView::new(a);
    let mut out = Vec::new();
    for (s, f) in forms {
        let enemies: Vec<ActorId> = sides.iter().filter(|(_, o)| *o != s).map(|(id, _)| *id).collect();
        for id in f.slots.keys() {
            let att = attackers_on(a, *id, &enemies, reaches, h, w);
            if att.is_empty() {
                continue;
            }
            let Some(me) = v.pos(*id) else { continue };
            let nb = f.neighbors(*id).unwrap_or_default();
            let fl = f.flank_of(*id);
            let own = 1 + u32::from(nb.left.is_some()) + u32::from(nb.right.is_some());
            if att.len() as u32 > own {
                out.push(ThreatEvent::Outnumber(EnemyOutnumber { person: *id, enemies: att.clone(), own }));
            }
            let sec = |e: &ActorId| v.pos(*e).map(|p| sector_of(me.xy(), me.facing.deg(), p.xy()));
            let rear: Vec<ActorId> = att.iter().copied().filter(|e| sec(e) == Some(Sector::Rear)).collect();
            if !rear.is_empty() {
                out.push(ThreatEvent::Rear(EnemyRear { person: *id, enemies: rear }));
            }
            let open_l = nb.left.is_none() || fl == Some(Flank::FrontLeft);
            let open_r = nb.right.is_none() || fl == Some(Flank::FrontRight);
            let flank: Vec<ActorId> = att.iter().copied().filter(|e| matches!(sec(e), Some(Sector::FlankL) if open_l) || matches!(sec(e), Some(Sector::FlankR) if open_r)).collect();
            if !flank.is_empty() {
                out.push(ThreatEvent::Flank(EnemyFlank { person: *id, enemies: flank }));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::tests::{arena, p};
    use we_contracts::arena::{Pos, Rect};

    fn sword() -> WeaponGeom {
        WeaponGeom { reach_m: 1.4, kind: DamageKind::Cut, extra_m: 0.0 }
    }

    #[test]
    fn frontage() {
        assert!((frontage_m(1.71, 1.4, DamageKind::Cut, 0.0) - 1.84).abs() < 0.01);
        assert!((frontage_m(1.71, 2.5, DamageKind::Pierce, 0.0) - 0.44).abs() < 0.01);
    }

    #[test]
    fn ranks_and_files() {
        let ids: Vec<ActorId> = (1..=5).map(p).collect();
        let h = Heights::new();
        let step = shoulder_width_m(1.71);
        let f = build_formation(&ids, &h, &BTreeMap::new(), 3.0 * step + 0.01, Xy::new(10.0, 10.0), 0.0);
        assert_eq!(f.files, 3);
        assert_eq!(f.ranks.len(), 2);
        assert_eq!(f.ranks[0].iter().filter(|x| x.is_some()).count(), 3);
        assert_eq!(f.ranks[1], vec![Some(p(5)), Some(p(4)), None], "last rank centre-out");
        assert_eq!(f.slots.len(), 5, "I8 unique slots");
        assert_eq!(f.flank_of(p(1)), Some(Flank::FrontLeft));
        assert_eq!(f.flank_of(p(3)), Some(Flank::FrontRight));
        assert_eq!(f.flank_of(p(2)), Some(Flank::Front));
        assert_eq!(f.flank_of(p(4)), Some(Flank::Rear));
        assert_eq!(f.neighbors(p(2)).unwrap().left, Some(p(1)));
        assert_eq!(f.push_chain(p(2)), vec![p(4)]);
        let mut g = f.clone();
        g.remove(p(2));
        assert_eq!(g.gaps(), vec![(0, 1)]);
        let a = arena(vec![]);
        let c = g.fill_candidates((0, 1), None, &h, &|_| true);
        assert_eq!(c[0], p(4));
        g.fill_gap((0, 1), p(4), &h);
        assert_eq!(g.ranks[0][1], Some(p(4)));
        let mut m = f.clone();
        m.side = Some(SideId(1));
        let r = maintain(&mut m, &a, &[p(2)], &|_| true, &h);
        assert_eq!(r.left.len(), 1);
        assert_eq!(r.filled.len(), 1);
        assert_eq!(r.goals.len(), 1);
    }

    #[test]
    fn ring_attackers() {
        let target = p(100);
        let mut actors = vec![(target, Pos::at(10.0, 10.0))];
        let ids: Vec<ActorId> = (1..=12).map(p).collect();
        for (i, id) in ids.iter().enumerate() {
            let ang = math::to_rad(30.0 * i as f64);
            actors.push((*id, Pos::at(10.0 + 0.9 * math::sin(ang), 10.0 + 0.9 * math::cos(ang))));
        }
        let mut a = arena(actors);
        a.bounds = Rect::new(0.0, 0.0, 20.0, 20.0);
        let h = Heights::new();
        let reach: BTreeMap<ActorId, f64> = ids.iter().map(|i| (*i, 1.4)).collect();
        assert_eq!(attackers_on(&a, target, &ids, &reach, &h, &BTreeMap::new()).len(), 12);
        let sw: BTreeMap<ActorId, WeaponGeom> = ids.iter().map(|i| (*i, sword())).collect();
        let n = attackers_on(&a, target, &ids, &reach, &h, &sw).len();
        assert!((1..12).contains(&n), "{n}");
        let short: BTreeMap<ActorId, f64> = ids.iter().map(|i| (*i, 0.1)).collect();
        assert!(attackers_on(&a, target, &ids, &short, &h, &BTreeMap::new()).is_empty());
    }

    #[test]
    fn sides_and_threats() {
        let a = arena(vec![(p(1), Pos::at(5.0, 5.0)), (p(2), Pos::at(7.0, 5.0)), (p(3), Pos::at(6.0, 6.0)), (p(4), Pos::at(6.0, 15.0)), (p(5), Pos::at(7.0, 15.0))]);
        let sides: BTreeMap<ActorId, SideId> = [(p(1), SideId(1)), (p(2), SideId(1)), (p(3), SideId(1)), (p(4), SideId(2)), (p(5), SideId(2))].into_iter().collect();
        let h = Heights::new();
        let forms = form_sides(&a, &sides, &h, &BTreeMap::new());
        assert_eq!(forms.len(), 2);
        let f1 = &forms[&SideId(1)];
        assert!((f1.facing - 0.0).abs() < 10.0, "faces north to the enemy: {}", f1.facing);
        assert_eq!(slot_goals(f1).len(), 3);
        // an enemy right behind a lone fighter
        let b = arena(vec![(p(1), Pos { facing: we_core::units::Compass::new(0.0), ..Pos::at(5.0, 5.0) }), (p(2), Pos::at(9.0, 5.0)), (p(9), Pos::at(5.0, 4.5))]);
        let s2: BTreeMap<ActorId, SideId> = [(p(1), SideId(1)), (p(2), SideId(1)), (p(9), SideId(2))].into_iter().collect();
        let mut forms = BTreeMap::new();
        let mut f = build_formation(&[p(1), p(2)], &h, &BTreeMap::new(), 0.0, Xy::new(5.0, 5.0), 0.0);
        f.side = Some(SideId(1));
        forms.insert(SideId(1), f);
        let t = formation_threats(&b, &forms, &s2, &BTreeMap::new(), &h, &BTreeMap::new());
        assert!(t.iter().any(|e| matches!(e, ThreatEvent::Rear(r) if r.person == p(1))), "{t:?}");
    }
}
