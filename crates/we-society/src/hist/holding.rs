//! \[NEW\] The history by the law of power (`crate::power`): the year of the armed and their barns, what force a state brings to
//! a place, whom the armed of a land follow, whom a ruler goes to war with, and who comes to rule after him.

use super::*;
use crate::power::{at_hand, campaign, eaten, following, rules, Band, Battle, Host, Quarrel};
use crate::village::KEEPS_HOUSE_Y;

/// The channel of the weather among the draws of a year.
const SKY: u64 = 1 << 40;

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

    /// Those of the armed of a state that follow it to a province, its own or another's.
    pub(super) fn host(&self, g: &Geom, s: u32, q: u32) -> Host {
        Host::gather(self.states[s as usize].mem.iter().map(|x| {
            let pr = &self.prov[*x as usize];
            Band {
                armed: pr.hold.armed * pr.p,
                follows: pr.coh,
                tier: pr.tk,
                days: if *x == q {
                    0.0
                } else {
                    g.dr[*x as usize][q as usize] / self.input.kmd
                },
                home: *x == q,
            }
        }))
    }

    /// The year of the armed, the barns and the people of the lands by this law: how many times itself each people is after
    /// it, before war and germs. What the obeying lands send goes to the seat.
    pub(super) fn held_year(&mut self, k: u64, g: &Geom) -> Vec<Option<(f64, f64)>> {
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
        let mut sent = vec![0.0; self.states.len()];
        for seats in [false, true] {
            for p in 0..n {
                let pr = &self.prov[p];
                let (o, seat) = (pr.owner, self.states[pr.owner as usize].cap as usize);
                if (p == seat) != seats || !power::holds_in(pr.tk) || !(pr.base > 0.0) {
                    continue;
                }
                let at = self.host(g, o, p as u32);
                let heads = pr.p.max(1.0);
                let help = at.others() / rules().arms[pr.tk] / heads;
                let (obeys, tribute) = if seats {
                    (0.0, sent[o as usize] / heads)
                } else {
                    (pr.coh, 0.0)
                };
                let most = self.input.most[p][pr.tk];
                let won = people::fed_on(pr.p, pr.base, most, pr.hold.order() * weather[p]);
                let pace = self.input.pace;
                let days = g.dr[seat][p] / self.input.kmd;
                let tk = pr.tk;
                let pr = &mut self.prov[p];
                let y = pr.hold.live(won, help, tribute, obeys, pace);
                sent[o as usize] += y.sent * pr.p * (1.0 - eaten(tk, days));
                (pr.s, pr.w) = (pr.hold.store, pr.hold.robbers);
                up[p] = Some((people::growth(y.fed, pace) * y.spared, y.fed));
            }
        }
        up
    }

    /// How far the armed of a province would follow its seat: the force the seat can bring there against theirs behind their
    /// walls. People of another faith follow less.
    pub(super) fn would_follow(&self, g: &Geom, p: u32) -> f64 {
        let pr = &self.prov[p as usize];
        let st = &self.states[pr.owner as usize];
        if st.cap == p {
            return 1.0;
        }
        let f = self.host(g, pr.owner, p).followed();
        if pr.fa != st.faith {
            f * FAITH_PEN
        } else {
            f
        }
    }

    /// Needs in the barns that follow a state.
    fn barns(&self, s: u32) -> f64 {
        let mem = self.states[s as usize].mem.iter();
        mem.map(|p| &self.prov[*p as usize])
            .map(|p| p.hold.store * p.p * p.coh)
            .sum()
    }

    /// What a war for a province of another state is worth to a state that can pay for it; None = it cannot, or its ruler does
    /// not dare. `against`: the force there is on the other side.
    fn war_worth(&self, g: &Geom, a: u32, q: u32, against: f64) -> Option<(f64, f64)> {
        let st = &self.states[a as usize];
        let cap = &self.prov[st.cap as usize];
        let host = self.host(g, a, q);
        let ratio = host.force / against.max(1e-9);
        if ratio < st.dares || self.barns(a) < campaign(cap.tk, host.heads, host.days) {
            return None;
        }
        let there = &self.prov[q as usize];
        // A land that would not follow him pays him nothing.
        let own = there.hold.armed * there.p * rules().arms[there.tk] * rules().walls;
        let follows = following(host.force / own.max(1e-9));
        let pays = if follows < rules().breaks_off {
            0.0
        } else {
            follows
        };
        let worth = Quarrel {
            ratio,
            dues: there.hold.dues * there.p * pays,
            loot: there.hold.store * there.p,
            host: host.heads,
            tier: cap.tk,
            days: host.days,
            lack: cap.hold.unpaid,
            grudge: there.was == i64::from(a)
                && (self.year - there.lost_at) as f64 <= rules().grudge_y,
        }
        .worth();
        (worth > 0.0).then_some((worth, ratio))
    }

    /// The bread of a season of war out of the barns of a state.
    pub(super) fn feed_host(&mut self, g: &Geom, a: u32, q: u32) {
        let host = self.host(g, a, q);
        let tk = self.prov[self.states[a as usize].cap as usize].tk;
        let part = campaign(tk, host.heads, host.days) / self.barns(a).max(1e-9);
        for x in self.states[a as usize].mem.clone() {
            let pr = &mut self.prov[x as usize];
            pr.hold.store *= 1.0 - (part * pr.coh).min(1.0);
        }
    }

    /// Part of those who followed a state to a place fall there.
    fn fall(&mut self, g: &Geom, s: u32, q: u32, part: f64) {
        if !self.state_by_food(s) {
            return;
        }
        for x in self.states[s as usize].mem.clone() {
            let days = g.dr[x as usize][q as usize] / self.input.kmd;
            let pr = &mut self.prov[x as usize];
            if x != q && !(at_hand(pr.tk, days) > 0.0) {
                continue;
            }
            let dead = part * pr.coh;
            pr.war_loss = 1.0 - (1.0 - pr.war_loss) * (1.0 - dead * pr.hold.armed.min(1.0));
            pr.hold.lose(dead);
        }
    }

    /// A battle for a province: both sides lose their dead, and who came and won carries off a part of the barns.
    pub(super) fn fight(&mut self, g: &Geom, a: u32, t: u32, q: u32, b: Battle, part: f64) {
        self.fall(g, a, q, b.fell.0);
        self.fall(g, t, q, b.fell.1);
        if b.won && self.by_food(q) {
            let cap = self.states[a as usize].cap as usize;
            let days = g.dr[cap][q as usize] / self.input.kmd;
            let pr = &mut self.prov[q as usize];
            let loot = pr.hold.store * part;
            pr.hold.store -= loot;
            let home = loot * pr.p * (1.0 - eaten(pr.tk, days));
            let seat = &mut self.prov[cap];
            seat.hold.store += home / seat.p.max(1.0);
        }
    }

    /// What stands against somebody who comes to a province of a state.
    pub(super) fn stands(&self, g: &Geom, army: &[f64], t: u32, q: u32) -> f64 {
        if self.state_by_food(t) {
            return self.host(g, t, q).force * rules().walls;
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
        for a in 0..self.states.len() as u32 {
            let st = &self.states[a as usize];
            if !st.alive || !self.state_by_food(a) {
                continue;
            }
            let mut most = 0.0;
            let mut seen = BTreeSet::new();
            for p in &st.mem {
                for (q, _, _) in &self.input.adj[*p as usize] {
                    let (t, occ) = (self.prov[*q as usize].owner, self.prov[*q as usize].occ);
                    if t == a
                        || !(st.war_t < 0 || st.war_t == i64::from(t))
                        || !(occ < 0 || occ == i64::from(a))
                        || !seen.insert(*q)
                    {
                        continue;
                    }
                    let stands = self.stands(g, army, t, *q);
                    let Some((worth, r)) = self.war_worth(g, a, *q, stands) else {
                        continue;
                    };
                    if worth > most {
                        most = worth;
                        let near = |s: u32, f: f64| f / army[s as usize].max(1e-9);
                        let far = (near(a, r * stands), near(t, stands));
                        best.insert(a, (r, *p, *q, t, far.0, far.1));
                    }
                }
            }
        }
    }

    /// Who fears a neighbour and has another one to turn to puts himself under him.
    pub(super) fn shelters(&mut self, g: &Geom, army: &[f64]) {
        for a in 0..army.len() as u32 {
            let sa = &self.states[a as usize];
            if !sa.alive || !self.state_by_food(a) {
                continue;
            }
            let near: BTreeSet<u32> = (sa.mem.iter())
                .flat_map(|p| &self.input.adj[*p as usize])
                .map(|x| self.prov[x.0 as usize].owner)
                .filter(|o| *o != a && (*o as usize) < army.len() && self.state_by_food(*o))
                .collect();
            let strongest = |s: &mut dyn Iterator<Item = u32>| {
                s.max_by(|x, y| {
                    let by = |x: &u32| army[*x as usize];
                    by(x).total_cmp(&by(y)).then(y.cmp(x))
                })
            };
            let Some(c) = strongest(&mut near.iter().copied()) else {
                continue;
            };
            let friend = |x: &u32| *x != c && self.states[*x as usize].faith == sa.faith;
            let Some(b) = strongest(&mut near.iter().copied().filter(friend)) else {
                continue;
            };
            if self.states[b as usize].alive && self.seeks_shelter(g, a, b, c) {
                self.unite(a, b, c, army);
            }
        }
    }

    /// Whether a ruler puts himself under a neighbour: a third could take his land for certain, he and the neighbour together
    /// could hold it, and he would have to follow that neighbour anyway sooner than most.
    fn seeks_shelter(&self, g: &Geom, a: u32, b: u32, c: u32) -> bool {
        let seat = self.states[a as usize].cap;
        let mine = self.host(g, a, seat).force * rules().walls;
        let theirs = self.host(g, b, seat).force;
        let foe = self.host(g, c, seat).force;
        foe >= 2.0 * mine
            && mine + theirs >= foe
            && following(theirs / mine.max(1e-9)) >= rules().breaks_up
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
            power::children(1.0, move |i| unit(of, i, 0))
        };
        // The years since his birth at which each child was born, and those it lived.
        let children: Vec<f64> = kin(0)
            .into_iter()
            .map(|(born, lives)| (age - born, lives))
            .filter(|(a, lives)| *a >= 0.0 && a < lives)
            .map(|x| x.0)
            .collect();
        let grown = |a: &&f64| **a >= people::GROWN_Y;
        let others = children.iter().skip(1).filter(grown).count();
        let child = children.first().map(|a| (*a, others));
        // His own place among the children of his father is in their middle.
        let of_father = kin(1);
        let mid = of_father.iter().map(|x| x.0).sum::<f64>() / of_father.len().max(1) as f64;
        let sibling = || {
            of_father
                .iter()
                .map(|(born, lives)| (age + mid - born, *lives))
                .find(|(a, lives)| *a >= KEEPS_HOUSE_Y && a < lives)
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
        let t = power::rich_table();
        let age = age_y as f64 * self.input.pace;
        1.0 - math::exp(t.hazard_to(age) - t.hazard_to(age + self.input.pace))
    }
}
