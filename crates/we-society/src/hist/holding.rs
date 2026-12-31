//! \[NEW\] The history by the law of power (`crate::power`): the year of the armed and their barns, what force a state brings to
//! a place, whom the armed of a land follow, whom a ruler goes to war with, and who comes to rule after him.

use super::*;
use crate::power::{feed_year, rules, Realm};
use crate::village::KEEPS_HOUSE_Y;

/// The channel of the weather among the draws of a year.
const SKY: u64 = 1 << 40;

/// A land of the history is a province.
impl Realm for Hist {
    fn lands(&self, state: u32) -> impl Iterator<Item = u32> + '_ {
        self.states[state as usize].mem.iter().copied()
    }

    fn seat(&self, state: u32) -> u32 {
        self.states[state as usize].cap
    }

    fn hold(&self, land: u32) -> &Hold {
        &self.prov[land as usize].hold
    }

    fn hold_mut(&mut self, land: u32) -> &mut Hold {
        &mut self.prov[land as usize].hold
    }

    fn heads(&self, land: u32) -> f64 {
        self.prov[land as usize].p
    }

    fn tier(&self, land: u32) -> usize {
        self.prov[land as usize].tk
    }

    fn days(&self, from: u32, to: u32) -> f64 {
        let far = |g: &Arc<Geom>| g.days[to as usize][from as usize];
        self.geom.as_ref().map_or(f64::INFINITY, far)
    }

    fn follows(&self, land: u32) -> f64 {
        self.prov[land as usize].coh
    }

    fn set_follows(&mut self, land: u32, part: f64) {
        self.prov[land as usize].coh = part;
    }

    fn same_faith(&self, state: u32, land: u32) -> bool {
        self.prov[land as usize].fa == self.states[state as usize].faith
    }

    fn dares(&self, state: u32) -> f64 {
        self.states[state as usize].dares
    }

    fn wants_back(&self, state: u32, land: u32) -> bool {
        let pr = &self.prov[land as usize];
        pr.was == i64::from(state) && (self.year - pr.lost_at) as f64 <= rules().grudge_y
    }

    fn larder(&self, _: u32, land: u32) -> f64 {
        self.prov[land as usize].food
    }

    fn bury(&mut self, _: u32, land: u32, dead: f64) {
        let pr = &mut self.prov[land as usize];
        let part = (dead / pr.p.max(1e-9)).clamp(0.0, 1.0);
        pr.war_loss = 1.0 - (1.0 - pr.war_loss) * (1.0 - part);
    }

    fn starve(&mut self, state: u32, land: u32, part: f64) -> f64 {
        // The shares of the settlements lie in the row from the least on.
        let main = self.geom.as_ref().map_or(1.0, |g| {
            let row = &g.cum[land as usize];
            row[row.len() - 1] - row[row.len() - 2]
        });
        let dead = self.prov[land as usize].p * main * part;
        self.bury(state, land, dead);
        dead
    }
}

impl Hist {
    /// Whether the land of a province lives by the law of power, and whether a state does: as its seat.
    pub(super) fn by_food(&self, p: u32) -> bool {
        power::holds_in(self.prov[p as usize].tk)
    }

    pub(super) fn state_by_food(&self, s: u32) -> bool {
        self.by_food(self.states[s as usize].cap)
    }

    /// Fields tilled in spite of the disorder, of all.
    pub(super) fn tilled(&self, p: usize) -> f64 {
        let pr = &self.prov[p];
        if power::holds_in(pr.tk) {
            pr.hold.order()
        } else {
            order(pr.w) / K_MAX
        }
    }

    /// The year of the armed, the barns and the people of the lands by this law: how many times itself each people is after
    /// it, before war and germs, and what a head ate.
    pub(super) fn held_year(&mut self, k: u64) -> Vec<Option<(f64, f64)>> {
        let n = self.prov.len();
        // The weather of a land is half that of the lands around it.
        let sky: Vec<f64> = (0..n as u64).map(|p| normal(k, p, SKY)).collect();
        let weather = |p: usize| {
            let near = &self.input.adj[p];
            let around: f64 = near.iter().map(|x| sky[x.0 as usize]).sum();
            let own = sky[p] + around / (near.len().max(1) as f64).sqrt();
            math::exp(rules().weather * own * std::f64::consts::FRAC_1_SQRT_2)
        };
        let weather: Vec<f64> = (0..n).map(weather).collect();
        let mut up = vec![None; n];
        let pace = self.input.pace;
        // What a head wins in a common year, robbed as it is.
        let usual = |h: &Hist, p: u32| {
            let (i, pr) = (p as usize, &h.prov[p as usize]);
            people::fed_on(pr.p, pr.base, h.input.most[i][pr.tk], pr.hold.order())
        };
        for s in self.counted() {
            let won = |h: &Hist, p: u32| {
                let usual = usual(h, p);
                (usual * weather[p as usize], usual)
            };
            for (p, y, common) in self.year_of_dues(s, None, pace, won).0 {
                let i = p as usize;
                let pr = &mut self.prov[i];
                (pr.s, pr.w) = (pr.hold.store, pr.hold.robbers);
                if !(pr.base > 0.0) {
                    continue;
                }
                let fed;
                (pr.food, fed) = feed_year(pr.food, y.fed, common);
                up[i] = Some((people::growth(fed, pace) * y.spared, fed));
            }
        }
        up
    }

    /// What stands against somebody who comes to a province of a state.
    pub(super) fn stands(&self, g: &Geom, army: &[f64], t: u32, q: u32) -> f64 {
        if self.state_by_food(t) {
            return self.behind_walls(t, q);
        }
        let cap = self.states[t as usize].cap;
        let arms = rules().arms[self.prov[cap as usize].tk];
        army[t as usize] * self.dec(g, cap, q) * arms * DEF_BONUS
    }

    /// The war that is worth most to each state that lives by this law, of those its ruler dares: in `best` as
    /// `politics` counts them. Who is at war goes on with it or not at all.
    pub(super) fn quarrels(
        &self,
        g: &Geom,
        army: &[f64],
        best: &mut BTreeMap<u32, (f64, u32, u32, u32, f64, f64)>,
    ) {
        for a in self.counted() {
            let st = &self.states[a as usize];
            if !st.alive || !self.state_by_food(a) {
                continue;
            }
            // Every land over the border, with one of his own beside it.
            let mut over: BTreeMap<u32, u32> = BTreeMap::new();
            for p in &st.mem {
                for (q, _, _) in &self.input.adj[*p as usize] {
                    let (t, occ) = (self.prov[*q as usize].owner, self.prov[*q as usize].occ);
                    if t != a
                        && (st.war_t == i64::from(t) || st.war_t < 0 && !self.truce(a, t))
                        && (occ < 0 || occ == i64::from(a))
                    {
                        over.entry(*q).or_insert(*p);
                    }
                }
            }
            let owner = |q: u32| self.prov[q as usize].owner;
            let stands = |h: &Hist, q: u32| h.stands(g, army, owner(q), q);
            let Some(aim) = self.best_aim(a, over.keys().copied(), stands, 0.0) else {
                continue;
            };
            let (q, r) = (aim.land, aim.ratio);
            let (t, there) = (owner(q), stands(self, q));
            let near = |s: u32, f: f64| f / army[s as usize].max(1e-9);
            let far = (near(a, r * there), near(t, there));
            best.insert(a, (r, over[&q], q, t, far.0, far.1));
        }
    }

    /// Who fears a neighbour and has another one to turn to puts himself under him.
    pub(super) fn shelters(&mut self, army: &[f64]) {
        for a in self.counted() {
            let sa = &self.states[a as usize];
            if !sa.alive || !self.state_by_food(a) {
                continue;
            }
            let near: BTreeSet<u32> = (sa.mem.iter())
                .flat_map(|p| &self.input.adj[*p as usize])
                .map(|x| self.prov[x.0 as usize].owner)
                .filter(|o| *o != a && (*o as usize) < army.len() && self.state_by_food(*o))
                .collect();
            let (faith, foe) = (sa.faith, sa.war_t);
            let friend = |h: &Hist, o: u32| {
                let so = &h.states[o as usize];
                so.faith == faith && foe != i64::from(o) && so.war_t != i64::from(a)
            };
            if let Some(x) = self.shelter(a, near.into_iter(), friend) {
                let mem = sa.mem.clone();
                self.unite(a, x.under, x.from, army);
                for q in mem {
                    self.prov[q as usize].coh = self.would_follow(x.under, q);
                }
            }
        }
    }

    /// The level of a rule is the steps from its seat to a village, and its law is written by those who serve on them.
    pub(super) fn name_rule(&mut self, s: usize) {
        let st = &self.states[s];
        let lands = st.mem.len();
        let level = power::steps(lands);
        let writes = self.prov[st.cap as usize].tk > 0;
        let law = if writes { (level - 1).min(3) } else { 0 };
        let (was, had) = (st.level, st.law);
        (self.states[s].level, self.states[s].law) = (level, law);
        for (new, kind) in [
            (level != was, EventKind::Level),
            (law != had, EventKind::Law),
        ] {
            if new {
                self.event(kind, None, Some(s as u32), vec![Cause::Value(lands as f64)]);
            }
        }
    }

    /// Who rules after a dead ruler, by the law by which a house is left: the eldest living child, else a brother or a sister.
    /// The ages, human years, of those who come next: the first rules, and the other children who are grown have a part to
    /// ask for. None = the house has died out.
    pub(super) fn next_of(&self, s: u32, age: f64) -> Option<(f64, usize)> {
        let st = &self.states[s as usize];
        let k = key(self.input.seed, DOM_HIST, ("L1", st.since, "house"));
        let kin = |who: u64| {
            let of = mix(k, u64::from(s), who);
            power::born_to(1.0, move |i| unit(of, i, 0))
        };
        // The years since his birth at which each child was born, and the draw of its death.
        let children: Vec<f64> = kin(0)
            .into_iter()
            .map(|(born, dies)| (age - born, dies))
            .filter(|(a, dies)| *a >= 0.0 && power::outlives(*a, *dies))
            .map(|x| x.0)
            .collect();
        let grown = |a: &&f64| **a >= people::GROWN_Y;
        let others = children.iter().skip(1).filter(grown).count();
        let child = children.first().map(|a| (*a, others));
        let sibling = || {
            // His own place among the children of his father is in their middle.
            let of_father = kin(1);
            let mid = of_father.iter().map(|x| x.0).sum::<f64>() / of_father.len().max(1) as f64;
            of_father
                .iter()
                .map(|(born, dies)| (age + mid - born, *dies))
                .find(|(a, dies)| *a >= KEEPS_HOUSE_Y && power::outlives(*a, *dies))
                .map(|x| (x.0, 0))
        };
        child.or_else(sibling)
    }

    /// The other children of a dead ruler ask for their part, as in any house. Where those who serve the seat have no steps
    /// of their own yet, each who has lands that would not follow the seat far goes off with one group of them.
    pub(super) fn portions(&mut self, s: u32, heirs: usize, k: u64) {
        let st = &self.states[s as usize];
        let (cap, house) = (st.cap, st.house);
        if heirs == 0 || st.level > 2 {
            return;
        }
        let loose: BTreeSet<u32> = (st.mem.iter().copied())
            .filter(|p| *p != cap && self.prov[*p as usize].coh < rules().breaks_up)
            .collect();
        for part in self.components(&loose).into_iter().take(heirs) {
            let id = self.states.len();
            self.split(&part, s, EventKind::BirthSecession, k);
            if let Some(new) = self.states.get_mut(id) {
                new.house = house;
            }
        }
    }

    /// The chance that a ruler of an age dies within the year: that of anybody who lacks nothing.
    pub(super) fn dies_in(&self, age_y: i64) -> f64 {
        let kept = |g: &Arc<Geom>| g.dies.get(usize::try_from(age_y).ok()?).copied();
        (self.geom.as_ref().and_then(kept)).unwrap_or_else(|| dies_at_pace(age_y, self.input.pace))
    }
}

pub(super) fn dies_at_pace(age_y: i64, pace: f64) -> f64 {
    let t = power::rich_table();
    let age = age_y as f64 * pace;
    1.0 - math::exp(t.hazard_to(age) - t.hazard_to(age + pace))
}
