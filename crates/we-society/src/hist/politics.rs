//! Wars, unions, collapses and secessions, the drift of rule, faith and kinship, and people counts, event counts and validity checks.

use super::*;
use crate::power::Realm;

/// \[NEW\] Where a state goes to war first.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Best {
    /// His force there against theirs.
    pub ratio: f64,
    /// One of his own lands beside it.
    pub from: u32,
    pub land: u32,
    pub place: u32,
    pub foe: u32,
    /// What the way leaves of the force of each.
    pub near: (f64, f64),
}

impl Hist {
    pub(super) fn biggest(&self, set: impl Iterator<Item = u32>) -> Option<u32> {
        set.max_by(|a, b| {
            self.prov[*a as usize]
                .p
                .total_cmp(&self.prov[*b as usize].p)
                .then(b.cmp(a))
        })
    }

    pub(super) fn new_state(&mut self, p: u32, parent: u32, kind: EventKind, k: u64) -> u32 {
        let id = self.states.len() as u32;
        let house = self.next_house;
        self.next_house += 1;
        let ev = self.event(kind, Some(p), Some(id), vec![Cause::Target(parent)]);
        let len = if self.by_food(p) {
            power::truce_y()
        } else {
            TRUCE_MAX.min(
                TRUCE_MIN
                    + ((TRUCE_MAX - TRUCE_MIN + 1) as f64 * unit(k, u64::from(id), 6)).floor()
                        as i64,
            )
        };
        let par = &self.states[parent as usize];
        let st = HState {
            alive: true,
            cap: p,
            faith: self.prov[p as usize].fa,
            house,
            ruler_age: 25,
            level: 1,
            law: 0,
            founded: self.year,
            ended: NOEND,
            founder: p,
            p_s: 0.0,
            s_s: par.s_s,
            w_s: par.w_s,
            war_cost: 0.0,
            crisis: 0.0,
            was_zero: par.was_zero,
            was_hi: par.was_hi,
            last_b: -1,
            last_u: -1,
            war_t: -1,
            war_ev: -1,
            tr_with: i64::from(parent),
            tr_until: self.year + len,
            mem: BTreeSet::new(),
            end_cause: None,
            parent: Some(parent),
            cap_since: self.year,
            since: self.year,
            dares: power::dares_from(unit(k, u64::from(id), 8)),
        };
        self.states.push(st);
        self.move_prov(p, id, COH_HOME, ev);
        id
    }

    /// Connected components of a province set (DFS in ascending order).
    pub(super) fn components(&self, set: &BTreeSet<u32>) -> Vec<Vec<u32>> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for s in set {
            if !seen.insert(*s) {
                continue;
            }
            let mut comp = vec![*s];
            let mut stack = vec![*s];
            while let Some(p) = stack.pop() {
                for q in &self.input.adj[p as usize] {
                    if set.contains(q) && seen.insert(*q) {
                        comp.push(*q);
                        stack.push(*q);
                    }
                }
            }
            comp.sort_unstable();
            out.push(comp);
        }
        out
    }

    pub(super) fn split(&mut self, part: &[u32], parent: u32, kind: EventKind, k: u64) {
        let Some(head) = self.biggest(part.iter().copied()) else {
            return;
        };
        let id = self.new_state(head, parent, kind, k);
        for q in part.iter().filter(|q| **q != head) {
            let ev = self.event(EventKind::Join, Some(*q), Some(id), vec![]);
            self.move_prov(*q, id, COH_HOME, ev);
        }
    }

    pub(super) fn politics(&mut self, k: u64) {
        let n = self.prov.len();
        // A house whose lands were parted this year has brought new states already.
        self.count_living();
        let living = self.living.ids.clone();
        let ns0 = self.states.len();
        // Cohesion target and armies.
        let mut pc = vec![0.0; ns0];
        let mut pieces = self.taken.all().iter().peekable();
        for p in 0..n {
            let o = self.prov[p].owner as usize;
            let mut gone = 0.0;
            while let Some(x) = pieces.next_if(|x| x.land as usize == p) {
                let pr = &self.prov[p];
                let (part, arms) = (self.part(x.at), power::rules().arms[pr.tk]);
                gone += part;
                pc[x.by as usize] += pr.p * pr.hold.armed * part * x.follows * arms;
            }
            let kept = (1.0 - gone).max(0.0);
            if self.state_by_food(o as u32) {
                let pr = &self.prov[p];
                pc[o] += pr.p * pr.hold.armed * pr.coh * kept * power::rules().arms[pr.tk];
                continue;
            }
            let st = &self.states[o];
            let mut t = self.dec(st.cap, p as u32) / (1.0 + st.w_s / W_REF);
            if self.prov[p].fa != st.faith {
                t *= FAITH_PEN;
            }
            t = (t - SIZE_PEN * (st.mem.len() as f64 - SIZE_FREE).max(0.0)).max(0.0);
            let pr = &mut self.prov[p];
            pr.coh += COH_RATE * (t - pr.coh);
            pc[o] += pr.p * pr.coh * kept;
        }
        let mut army = vec![0.0; ns0];
        for s in living.iter().map(|s| *s as usize) {
            let st = &self.states[s];
            if self.state_by_food(s as u32) {
                army[s] = pc[s];
                continue;
            }
            let a =
                self.input.armies[self.prov[st.cap as usize].tk] * pc[s] / (1.0 + st.w_s / W_REF);
            army[s] = if st.s_s <= 0.0 { a * BANKRUPT_MULT } else { a };
        }
        // (a) conquest
        for s in &living {
            self.states[*s as usize].war_cost = 0.0;
        }
        for p in self.prov.iter_mut() {
            p.war_loss = 0.0;
        }
        let mut best: BTreeMap<u32, Best> = BTreeMap::new();
        for p in 0..n as u32 {
            let a = self.prov[p as usize].owner;
            if self.state_by_food(a) {
                continue;
            }
            for q in &self.input.adj[p as usize] {
                let t = self.prov[*q as usize].owner;
                let sa = &self.states[a as usize];
                if t == a || !(sa.war_t < 0 || sa.war_t == i64::from(t)) {
                    continue;
                }
                if self.pieces(*q).iter().any(|x| x.by != a) {
                    continue;
                }
                if self.truce(a, t) {
                    self.truce_blocked += 1;
                    continue;
                }
                let dec_a = self.dec(sa.cap, *q);
                let dec_t = self.dec(self.states[t as usize].cap, *q);
                let r = if self.state_by_food(t) {
                    let arms = power::rules().arms[self.prov[sa.cap as usize].tk];
                    let there = self.stands(&army, t, self.chief(*q));
                    army[a as usize] * dec_a * arms / (there + 1e-300)
                } else {
                    army[a as usize] * dec_a / (army[t as usize] * dec_t * DEF_BONUS + 1e-300)
                };
                let better = match best.get(&a) {
                    None => true,
                    Some(b) => r > b.ratio || (r == b.ratio && (*q, p) < (b.land, b.from)),
                };
                if better {
                    let b = Best {
                        ratio: r,
                        from: p,
                        land: *q,
                        place: self.chief(*q),
                        foe: t,
                        near: (dec_a, dec_t),
                    };
                    best.insert(a, b);
                }
            }
        }
        self.quarrels(&army, &mut best);
        let mut attempts: Vec<(u32, Best, u32)> = Vec::new();
        for a in living.iter().copied() {
            let st = &self.states[a as usize];
            if !st.alive {
                continue;
            }
            let b = best.get(&a).copied();
            if st.war_t < 0 {
                let Some(b) = b else {
                    continue;
                };
                let (r, t, (dec_a, dec_t)) = (b.ratio, b.foe, b.near);
                let by_food = self.state_by_food(a);
                if by_food || (r >= 1.0 && st.s_s > 0.0 && unit(k, u64::from(a), 0) < WAR_P) {
                    let ra = army[a as usize] / (army[t as usize] + 1e-300);
                    let rd = dec_a / (dec_t + 1e-300);
                    let big = |x: f64| x.max(1.0 / x.max(1e-300));
                    let main = if big(ra) >= big(rd) {
                        Main::Army
                    } else {
                        Main::Distance
                    };
                    let ev = self.event(
                        EventKind::War,
                        None,
                        Some(a),
                        vec![Cause::Ratio(r), Cause::Target(t), Cause::Main(main)],
                    );
                    self.states[a as usize].war_t = i64::from(t);
                    self.states[a as usize].war_ev = i64::from(ev);
                    attempts.push((a, b, ev));
                }
            } else {
                let ev = st.war_ev.max(0) as u32;
                match b {
                    Some(b)
                        if self.state_by_food(a)
                            || (b.ratio >= 1.0 && unit(k, u64::from(a), 2) >= PEACE_P) =>
                    {
                        attempts.push((a, b, ev))
                    }
                    _ => {
                        let foe = st.war_t;
                        self.event(EventKind::Peace, None, Some(a), vec![Cause::Event(ev)]);
                        let by_food = self.state_by_food(a);
                        let st = &mut self.states[a as usize];
                        (st.war_t, st.war_ev) = (-1, -1);
                        if by_food {
                            (st.tr_with, st.tr_until) = (foe, self.year + power::truce_y());
                        }
                    }
                }
            }
        }
        attempts.sort_by(|x, y| y.1.ratio.total_cmp(&x.1.ratio).then(x.0.cmp(&y.0)));
        for (a, b, war_ev) in attempts {
            let (r, p, q, t) = (b.ratio, b.from, b.land, b.foe);
            let qi = q as usize;
            let m = self.places(q).len().max(1) as u32;
            if self.state_by_food(a) {
                // Another was there first.
                if self.prov[p as usize].owner != a || self.holds_place(b.place) != Some(t) {
                    continue;
                }
                let went = self.season(a, t, b.place, r, unit(k, u64::from(a), 1));
                if went.taken && self.seize(a, b.place) {
                    self.take(a, self.prov[qi].owner, q, war_ev, m);
                    self.prov[qi].coh = self.would_follow(a, q);
                }
                continue;
            }
            if self.prov[p as usize].owner != a
                || self.prov[qi].owner != t
                || self.pieces(q).iter().any(|x| x.by != a)
            {
                continue;
            }
            let win = if r.is_finite() {
                r * r / (1.0 + r * r)
            } else {
                1.0
            };
            let left = m - (self.pieces(q).len() as u32).min(m);
            let steps = if r.is_finite() {
                (r.floor() as u32).min(left)
            } else {
                left
            };
            for s in [a, t] {
                if self.state_by_food(s) {
                    continue;
                }
                self.states[s as usize].war_cost += WAR_COST;
                let ps: f64 = self.states[s as usize]
                    .mem
                    .iter()
                    .map(|x| self.prov[*x as usize].p)
                    .sum();
                let f = if ps > 0.0 {
                    (WAR_DEAD_MULT * WAR_DEAD * army[s as usize] / ps).min(WAR_DEAD_CAP)
                } else {
                    0.0
                };
                let mem: Vec<u32> = self.states[s as usize].mem.iter().copied().collect();
                for x in mem {
                    let pr = &mut self.prov[x as usize];
                    pr.war_loss = 1.0 - (1.0 - pr.war_loss) * (1.0 - f);
                }
            }
            for j in 0..u64::from(steps) {
                let u = unit(k, u64::from(a), if j == 0 { 1 } else { 16 + j });
                let battle = power::battle(r, u);
                let open = |i: u32| self.pieces(q).iter().all(|x| x.at != i);
                let first = || self.places(q).iter().copied().find(|i| open(*i));
                let Some(place) = self.nearest(p, q, open).or_else(first) else {
                    break;
                };
                self.fall(a, place, battle.fell.0);
                self.fall(t, place, battle.fell.1);
                if battle.won && self.by_food(q) {
                    self.carry_off(a, place);
                }
                if u < win {
                    // Machines hold what they take as long as the war goes on.
                    let piece = Piece {
                        land: q,
                        at: place,
                        by: a,
                        follows: 1.0,
                    };
                    self.taken.change(|all| all.push(piece));
                    if self.pieces(q).len() as u32 >= m {
                        self.take(a, t, q, war_ev, m);
                        break;
                    }
                } else {
                    // The farthest is lost first.
                    let days = |x: &Piece| self.way_to(p, x.at).map_or(f64::INFINITY, |x| x.days);
                    let far = self.pieces(q).iter();
                    let far = far.max_by(|a, b| days(a).total_cmp(&days(b)));
                    if let Some(at) = far.map(|x| x.at) {
                        self.taken.change(|all| all.retain(|x| x.at != at));
                    }
                }
            }
        }
        // (b) union
        self.shelters(&army);
        let nbr_states = |h: &Hist, a: u32| -> BTreeSet<u32> {
            h.states[a as usize]
                .mem
                .iter()
                .flat_map(|p| {
                    h.input.adj[*p as usize]
                        .iter()
                        .map(|x| h.prov[*x as usize].owner)
                })
                .filter(|o| *o != a)
                .collect()
        };
        let mut used: BTreeSet<u32> = BTreeSet::new();
        for a in living.iter().copied() {
            let sa = &self.states[a as usize];
            if !sa.alive
                || self.state_by_food(a)
                || sa.war_t >= 0
                || used.contains(&a)
                || unit(k, u64::from(a), 3) >= UNION_P
            {
                continue;
            }
            let near = nbr_states(self, a);
            let Some(b) = near
                .iter()
                .copied()
                .filter(|x| self.states[*x as usize].faith == sa.faith)
                .max_by(|x, y| {
                    army[*x as usize]
                        .total_cmp(&army[*y as usize])
                        .then(y.cmp(x))
                })
            else {
                continue;
            };
            let threat = near
                .iter()
                .copied()
                .filter(|x| {
                    *x != b
                        && army[*x as usize] > army[a as usize]
                        && army[*x as usize] > army[b as usize]
                })
                .max_by(|x, y| {
                    army[*x as usize]
                        .total_cmp(&army[*y as usize])
                        .then(y.cmp(x))
                });
            let Some(c) = threat else { continue };
            let sb = &self.states[b as usize];
            if used.contains(&b) || !sb.alive || !(sa.p_s < sb.p_s || (sa.p_s == sb.p_s && a > b)) {
                continue;
            }
            let mut t = self.dec(sb.cap, sa.cap) / (1.0 + sb.w_s / W_REF);
            if self.prov[sa.cap as usize].fa != sb.faith {
                t *= FAITH_PEN;
            }
            t = (t - SIZE_PEN * ((sa.mem.len() + sb.mem.len()) as f64 - SIZE_FREE).max(0.0))
                .max(0.0);
            if t < SEC_BELOW {
                continue;
            }
            self.unite(a, b, c, &army);
            used.insert(a);
            used.insert(b);
        }
        // (c) collapse
        let mut collapsed: BTreeSet<u32> = BTreeSet::new();
        for sid in living {
            let st = &self.states[sid as usize];
            let by_food = self.state_by_food(sid);
            let breaks = if by_food {
                self.prov[st.cap as usize].hold.unpaid >= power::rules().unpaid_ends
            } else {
                st.s_s == 0.0 && st.w_s >= W_COLL && unit(k, u64::from(sid), 4) < COLL_P
            };
            let bar = if by_food {
                self.prov[st.cap as usize].hold.loses_below()
            } else {
                COLL_COH
            };
            if !(st.alive && st.mem.len() >= 2 && breaks) {
                continue;
            }
            let leave: BTreeSet<u32> = st
                .mem
                .iter()
                .copied()
                .filter(|p| *p != st.cap && self.prov[*p as usize].coh < bar)
                .collect();
            if leave.is_empty() {
                continue;
            }
            let (lb, lu) = (st.last_b, st.last_u);
            self.event(
                EventKind::Collapse,
                None,
                Some(sid),
                vec![
                    if lb >= 0 {
                        Cause::Event(lb as u32)
                    } else {
                        Cause::Bankrupt
                    },
                    if lu >= 0 {
                        Cause::Event(lu as u32)
                    } else {
                        Cause::Unrest
                    },
                ],
            );
            for comp in self.components(&leave) {
                self.split(&comp, sid, EventKind::BirthCollapse, k);
            }
            collapsed.insert(sid);
        }
        // (d) secession
        let owner0: Vec<u32> = self.prov.iter().map(|p| p.owner).collect();
        let in_zone = |h: &Hist, p: u32| {
            let pr = &h.prov[p as usize];
            let bar = if h.state_by_food(owner0[p as usize]) {
                power::rules().breaks_off
            } else {
                SEC_BELOW
            };
            pr.coh < bar
                && h.states[owner0[p as usize] as usize].cap != p
                && !collapsed.contains(&owner0[p as usize])
        };
        let zone: BTreeSet<u32> = (0..n as u32).filter(|p| in_zone(self, *p)).collect();
        let mut gone: BTreeSet<u32> = BTreeSet::new();
        for q in zone.iter().copied() {
            let pr = &self.prov[q as usize];
            let risk = SEC_P * (SEC_BELOW - pr.coh) / SEC_BELOW;
            let sid = pr.owner;
            if (!self.state_by_food(sid) && unit(k, u64::from(q), 5) >= risk)
                || gone.contains(&q)
                || sid != owner0[q as usize]
                || self.states[sid as usize].cap == q
            {
                continue;
            }
            let st = &self.states[sid as usize];
            let factors = [
                // A.3.8(d): ties broken by tuple order (value, label), labels distance < faith < size <
                // war; min_by keeps the first minimum, so the array is in label order.
                (self.dec(st.cap, q), Main::Distance),
                (if pr.fa != st.faith { FAITH_PEN } else { 1.0 }, Main::Faith),
                (
                    if self.state_by_food(sid) {
                        1.0
                    } else {
                        1.0 - SIZE_PEN * (st.mem.len() as f64 - SIZE_FREE).max(0.0)
                    },
                    Main::Size,
                ),
                (
                    if self.state_by_food(sid) {
                        self.tilled(st.cap as usize)
                    } else {
                        1.0 / (1.0 + st.w_s / W_REF)
                    },
                    Main::War,
                ),
            ];
            let main = factors
                .iter()
                .copied()
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map_or(Main::Distance, |x| x.1);
            let coh = pr.coh;
            self.event(
                EventKind::Revolt,
                Some(q),
                Some(sid),
                vec![Cause::Value(coh), Cause::Main(main)],
            );
            let same: BTreeSet<u32> = zone
                .iter()
                .copied()
                .filter(|p| {
                    owner0[*p as usize] == sid
                        && !gone.contains(p)
                        && self.prov[*p as usize].owner == sid
                        && self.states[sid as usize].cap != *p
                })
                .collect();
            let part = self
                .components(&same)
                .into_iter()
                .find(|c| c.contains(&q))
                .unwrap_or_else(|| vec![q]);
            gone.extend(part.iter().copied());
            self.split(&part, sid, EventKind::BirthSecession, k);
        }
        // (e) occupation cleanup
        self.let_go(|h, x| {
            let (o, owner) = (&h.states[x.by as usize], h.prov[x.land as usize].owner);
            o.alive && x.by != owner && (h.state_by_food(x.by) || o.war_t == i64::from(owner))
        });
    }

    /// A state puts itself under another out of fear of a third.
    pub(super) fn unite(&mut self, a: u32, b: u32, c: u32, army: &[f64]) {
        self.event(
            EventKind::Union,
            None,
            Some(b),
            vec![
                Cause::Target(c),
                Cause::Value(army[a as usize]),
                Cause::Value(army[b as usize]),
                Cause::Value(army[c as usize]),
                Cause::Target(a),
            ],
        );
        let mem: Vec<u32> = self.states[a as usize].mem.iter().copied().collect();
        for q in mem {
            let ev = self.event(EventKind::Join, Some(q), Some(b), vec![]);
            self.move_prov(q, b, COH_UNION, ev);
        }
        self.end_state(a, EndCause::Union);
    }

    pub(super) fn take(&mut self, a: u32, t: u32, q: u32, war_ev: u32, m: u32) {
        let ev = self.event(
            EventKind::Take,
            Some(q),
            Some(a),
            vec![Cause::Event(war_ev), Cause::Front(m)],
        );
        self.move_prov(q, a, COH_NEW, ev);
        let pr = &mut self.prov[q as usize];
        (pr.was, pr.lost_at) = (i64::from(t), self.year);
        if self.states[t as usize].mem.is_empty() {
            self.end_state(t, EndCause::Conquered);
        } else if self.states[t as usize].cap == q {
            if let Some(c) = self.biggest(self.states[t as usize].mem.iter().copied()) {
                self.states[t as usize].cap = c;
                self.states[t as usize].cap_since = self.year;
                self.event(
                    EventKind::CapitalMoved,
                    Some(c),
                    Some(t),
                    vec![Cause::Event(ev)],
                );
            }
        }
    }

    pub(super) fn rule(&mut self, k: u64) {
        for s in self.counted().into_iter().map(|s| s as usize) {
            if !self.states[s].alive {
                continue;
            }
            let u = unit(k, s as u64, 0);
            let cnt = self.states[s].mem.len();
            if self.state_by_food(s as u32) {
                self.name_rule(s);
                continue;
            }
            let want = 1 + [3, 8, 20, 50].iter().filter(|x| cnt >= **x).count() as i64;
            let level = self.states[s].level;
            if want != level && u < LEVEL_RISK {
                self.states[s].level += (want - level).signum();
                self.event(
                    EventKind::Level,
                    None,
                    Some(s as u32),
                    vec![Cause::Value(cnt as f64)],
                );
            } else if u > 1.0 - LAW_RISK {
                self.states[s].law = (self.states[s].law + 1) % 4;
                let w = self.states[s].w_s;
                self.event(EventKind::Law, None, Some(s as u32), vec![Cause::Value(w)]);
            }
        }
    }

    /// From whom a province has another faith this year: its ruler's seat, as far as it follows him, or a neighbour it meets.
    fn hears_of(&self, k: u64, p: usize) -> Option<usize> {
        let mut u = unit(k, p as u64, 0);
        let adj = &self.input.adj[p];
        let Some(told) = &self.input.told else {
            let deg = adj.len() as u64;
            return (u < CONVERT && deg > 0)
                .then(|| adj[pick(k, p as u64, 1, deg) as usize] as usize);
        };
        let seat = self.states[self.prov[p].owner as usize].cap as usize;
        u -= CONVERT * self.input.pace * self.prov[p].coh;
        if u < 0.0 {
            return Some(seat);
        }
        if self.year <= told.from {
            return None;
        }
        let near = adj.iter().zip(&told.hears[p]).find(|(_, h)| {
            u -= **h;
            u < 0.0
        });
        near.map(|(q, _)| *q as usize)
    }

    pub(super) fn faith(&mut self, k: u64) {
        let old: Vec<i64> = self.prov.iter().map(|p| p.fa).collect();
        let (parts, of) = match &self.input.told {
            None => (SCHISM, None),
            Some(t) if self.year > t.from => (t.parts, Some(i64::from(t.faiths.max(1)))),
            Some(_) => (0.0, None),
        };
        for p in 0..self.prov.len() {
            let owner = self.prov[p].owner;
            if let Some(q) = self.hears_of(k, p) {
                if old[q] != old[p] {
                    self.prov[p].fa = old[q];
                    self.event(
                        EventKind::Convert,
                        Some(p as u32),
                        Some(owner),
                        vec![Cause::Target(q as u32)],
                    );
                }
            } else if unit(k, p as u64, 0) > 1.0 - parts {
                // A faith that parts from another keeps its number, some times so many as there were.
                self.prov[p].fa = match of {
                    Some(n) => old[p].rem_euclid(n) + n * self.next_faith,
                    None => self.next_faith,
                };
                self.next_faith += 1;
                self.event(EventKind::Schism, Some(p as u32), Some(owner), vec![]);
            }
        }
    }

    /// \[NEW\] Who goes to law and takes orders in the speech of the seat teaches it to his children, as far as the land follows
    /// the seat and its servants reach the villages: a seat that writes no law reaches a quarter of them. What neighbours
    /// hear of each other is in the tales (`crate::tales`).
    pub(super) fn speech(&mut self, k: u64) {
        if self.input.told.is_none() {
            return;
        }
        let old: Vec<u32> = self.prov.iter().map(|p| p.speech).collect();
        for (p, land) in self.prov.iter_mut().enumerate() {
            let seat = &self.states[land.owner as usize];
            let reach = (1 + seat.law.clamp(0, 3)) as f64 / 4.0;
            if unit(k, p as u64, 2) < COURT_SPEECH * self.input.pace * land.coh * reach {
                land.speech = old[seat.cap as usize];
            }
        }
    }

    pub(super) fn kinship(&mut self, k: u64) {
        for p in 0..self.prov.len() {
            if unit(k, p as u64, 9) < KIN_SHIFT {
                let up = (mix(k, p as u64, 10) >> 8) & 1 == 1;
                self.prov[p].kin =
                    (self.prov[p].kin + if up { 1 } else { -1 }).rem_euclid(KIN_KINDS);
                let owner = self.prov[p].owner;
                self.event(
                    EventKind::Kin,
                    Some(p as u32),
                    Some(owner),
                    vec![Cause::Drift],
                );
            }
        }
    }

    /// People of every settlement: P\[prov\] * share.
    pub fn settlement_people(&self) -> Vec<f64> {
        self.input
            .prov_of
            .iter()
            .zip(&self.input.share)
            .map(|(p, s)| {
                if *p >= 0 {
                    self.prov[*p as usize].p * s
                } else {
                    0.0
                }
            })
            .collect()
    }

    pub fn people(&self) -> f64 {
        math::sum_neumaier(self.prov.iter().map(|p| p.p))
    }

    pub fn alive(&self) -> impl Iterator<Item = u32> + '_ {
        self.states
            .iter()
            .enumerate()
            .filter(|s| s.1.alive)
            .map(|s| s.0 as u32)
    }

    /// A.3.11: (total, bad). Every non-founder province of a state with >= 2 provinces must point at
    /// an acquisition event for exactly (province, state).
    pub fn check_acquired(&self) -> (usize, usize) {
        let (mut total, mut bad) = (0, 0);
        for (sid, st) in self
            .states
            .iter()
            .enumerate()
            .filter(|s| s.1.alive && s.1.mem.len() >= 2)
        {
            for p in &st.mem {
                total += 1;
                let pr = &self.prov[*p as usize];
                let ok = if pr.acq < 0 {
                    st.founder == *p
                } else {
                    self.events.get(pr.acq as usize).is_some_and(|e| {
                        e.kind.is_acquisition() && e.prov == Some(*p) && e.state == Some(sid as u32)
                    })
                };
                if !ok {
                    bad += 1;
                }
            }
        }
        (total, bad)
    }

    /// Structural invariants (s04 6): ownership is a partition, capitals are owned, numbers are finite.
    pub fn errors(&self) -> Vec<String> {
        let mut e = Vec::new();
        for (p, pr) in self.prov.iter().enumerate() {
            let st = &self.states[pr.owner as usize];
            if !st.alive || !st.mem.contains(&(p as u32)) {
                e.push(format!(
                    "province {p}: owner {} dead or not listing it",
                    pr.owner
                ));
            }
            if !(pr.p.is_finite()
                && pr.p >= 0.0
                && pr.s >= 0.0
                && pr.w >= 0.0
                && (0.0..=1.0).contains(&pr.plague.mean)
                && (0.0..=1.0).contains(&pr.coh))
            {
                e.push(format!("province {p}: number out of range"));
            }
        }
        let listed: usize = self
            .states
            .iter()
            .filter(|s| s.alive)
            .map(|s| s.mem.len())
            .sum();
        if listed != self.prov.len() {
            e.push(format!(
                "{listed} provinces listed by living states, {} exist",
                self.prov.len()
            ));
        }
        for (s, st) in self.states.iter().enumerate() {
            if st.alive && (st.mem.is_empty() || self.prov[st.cap as usize].owner != s as u32) {
                e.push(format!("state {s}: no provinces or foreign capital"));
            }
            if !st.alive && !st.mem.is_empty() {
                e.push(format!("state {s}: dead with provinces"));
            }
        }
        let good = |x: &&Piece| {
            self.land_of(x.at) == x.land
                && x.by != self.prov[x.land as usize].owner
                && self.states[x.by as usize].alive
                && (0.0..=1.0).contains(&x.follows)
        };
        e.extend((self.wrong_pieces(good)).map(|x| format!("a wrong piece {x:?}")));
        let (_, bad) = self.check_acquired();
        if bad > 0 {
            e.push(format!(
                "{bad} provinces without a matching acquisition event"
            ));
        }
        e
    }

    /// Histogram of event kinds.
    pub fn kinds(&self) -> BTreeMap<EventKind, usize> {
        let mut m = BTreeMap::new();
        for e in &self.events {
            *m.entry(e.kind).or_insert(0) += 1;
        }
        m
    }

    /// What the way from a seat to the chief place of a land leaves of a force.
    pub(super) fn dec(&self, cap: u32, q: u32) -> f64 {
        let t = self.prov[cap as usize].tk;
        let Some(near) = self.way(cap, q) else {
            return 0.0;
        };
        if power::holds_in(t) {
            return near.worth(t);
        }
        math::exp(-near.days * self.input.kmd / self.input.reach_km[t])
    }

    pub(super) fn truce(&self, a: u32, b: u32) -> bool {
        let t = |x: u32, y: u32| {
            self.states[x as usize].tr_with == i64::from(y)
                && self.year < self.states[x as usize].tr_until
        };
        t(a, b) || t(b, a)
    }

    pub(super) fn end_state(&mut self, sid: u32, cause: EndCause) {
        self.event(
            EventKind::End,
            None,
            Some(sid),
            vec![if cause == EndCause::Conquered {
                Cause::Conquered
            } else {
                Cause::Union
            }],
        );
        let year = self.year;
        let st = &mut self.states[sid as usize];
        st.alive = false;
        st.ended = year;
        st.end_cause = Some(cause);
        st.war_t = -1;
        st.war_ev = -1;
        self.let_go(|_, x| x.by != sid);
        for o in self.counted() {
            let o = &mut self.states[o as usize];
            if o.war_t == i64::from(sid) {
                (o.war_t, o.war_ev) = (-1, -1);
            }
        }
    }

    pub(super) fn move_prov(&mut self, q: u32, to: u32, coh: f64, acq: u32) {
        let from = self.prov[q as usize].owner;
        self.let_go(|_, x| x.land != q || x.by != to);
        self.states[from as usize].mem.remove(&q);
        self.states[to as usize].mem.insert(q);
        let pr = &mut self.prov[q as usize];
        pr.owner = to;
        pr.coh = coh;
        pr.acq = i64::from(acq);
    }
}
