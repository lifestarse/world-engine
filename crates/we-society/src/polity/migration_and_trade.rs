//! Settlement people and migration between provinces, trade and prices of grain and goods.

use super::states_and_rulers::{BARNS, YEAR_MONTHS};
use super::*;
use crate::geo::dijkstra;
use crate::people;
use crate::power::{need_kg, to_carry, Realm, FULL_MEALS};
use we_contracts::keys::SpecKey;
use we_contracts::larder::market;
use we_contracts::polity::NearSite;
use we_core::id::{CellId, SiteId};
use we_mind::person::trades::work_in_kg;

/// \[A\] What the wares of GOODS weigh against the work in them, and kg that a person uses up in a year: salt, iron, cloth,
/// timber.
const GOODS_AS: [(&str, f64); GOODS] = [
    ("salt", 5.0),
    ("iron", 1.5),
    ("cloth", 3.0),
    ("plank", 60.0),
];

/// \[NEW\] What people deal in: what one of them uses up in a year, its kg, and the work in it against that in a year's bread.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Ware {
    kg: f64,
    worth: f64,
    bread: bool,
}

impl Ware {
    fn new(spec: &str, kg: f64) -> Ware {
        let work = |s: &str| {
            let key = SpecKey::new(s).ok();
            key.and_then(|k| work_in_kg(&k)).unwrap_or(0.0)
        };
        Ware {
            kg,
            worth: kg * work(spec) / (need_kg() * work("grain")).max(1e-9),
            bread: spec == "grain",
        }
    }

    pub(super) fn grain() -> Ware {
        Ware::new("grain", need_kg())
    }

    /// In the order of GOODS.
    pub(super) fn goods() -> [Ware; GOODS] {
        GOODS_AS.map(|(spec, kg)| Ware::new(spec, kg))
    }
}

/// \[NEW\] What it takes to bring one of a ware from the people of a province to the chief place of another. All by the one
/// measure of the way (`Near`) and the ways of an army's bread (`to_carry`).
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub(super) struct Haul {
    /// Needs of grain eaten on the way, and days of those who go.
    pub eaten: f64,
    pub hands_d: f64,
    /// The pay of those who go, in prices of the ware, and the part of it that its carriers eat themselves.
    pub pay: f64,
    pub own: f64,
    /// The part of the sellers who get there.
    pub part: f64,
}

impl Haul {
    /// A way that costs nothing.
    #[cfg(test)]
    pub(super) fn free() -> Haul {
        Haul {
            part: 1.0,
            ..Haul::default()
        }
    }
}

/// \[NEW\] Two provinces that deal with each other, with the way there and back. None = nobody gets there in time.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Edge {
    pub at: (usize, usize),
    pub ways: [Option<Haul>; 2],
}

impl Edge {
    /// Who sends and who gets on the one way or the other.
    fn to(&self, nth: usize) -> (usize, usize) {
        if nth == 0 {
            self.at
        } else {
            (self.at.1, self.at.0)
        }
    }
}

/// Where a falling gain (with its slope) is nothing, below `most`, where it is a loss: Newton's steps from a guess, halved where
/// they leave the bracket.
fn meets(gain: impl Fn(f64) -> (f64, f64), most: f64, guess: f64) -> f64 {
    let (mut lo, mut hi) = (0.0, most);
    let mut m = if guess > lo && guess < hi {
        guess
    } else {
        0.5 * most
    };
    for _ in 0..40 {
        let (g, slope) = gain(m);
        if g > 0.0 {
            lo = m;
        } else {
            hi = m;
        }
        let next = m - g / slope;
        let next = if slope < 0.0 && next >= lo && next <= hi {
            next
        } else {
            0.5 * (lo + hi)
        };
        let step = (next - m).abs();
        m = next;
        if step <= 1e-13 * most {
            break;
        }
    }
    m
}

/// The prices have settled when no edge moves more than this part of what its ends need, and how often the edges are gone over
/// at most.
const SETTLED: f64 = 5e-3;
const SWEEPS: usize = 60;

/// \[NEW\] What a year of trade in a ware did to every province.
#[derive(Clone, Debug, Default)]
pub(super) struct Deals {
    /// What came in less what went out: it sums up to nothing.
    pub net: Vec<f64>,
    /// Needs of grain that the carriers ate, out of the barns of who sold, and the days they gave.
    pub eaten: Vec<f64>,
    pub hands_d: Vec<f64>,
    /// What was paid to it less what it paid, in years of bread at its usual price: it sums up to nothing.
    pub paid: Vec<f64>,
}

/// \[NEW\] \[A\] The way from a village to the first settlement of its cell, in parts of half the width of the cell
/// (`Site::lat_lon`).
const VILLAGE_WAY: f64 = 0.65;

/// \[NEW\] \[A\] A settlement deals with so many others at most: the nearest ones, and for every ore the nearest whose ground
/// has so much of it.
const NEAR_MOST: usize = 8;
const ORE: f64 = 0.3;

/// What can still be dealt in, in years of bread. Per province: whose bread it has, and what its people can still pay, the work
/// that their own fields leave them. Per owner of bread: what he can still sell and buy.
#[derive(Clone, Debug)]
pub(super) struct GrainRoom {
    pub at: Vec<usize>,
    pub sell: Vec<f64>,
    pub buy: Vec<f64>,
    pub pay: Vec<f64>,
}

impl PolitySim {
    pub(super) fn sync_all(&mut self) {
        for id in self.alive() {
            self.sync(id);
        }
        // 8 % relaxation toward the Ks-proportional share of the state total (internal migration).
        for id in self.alive() {
            let sites = self.settlements_of(&self.st.states[id as usize].provinces);
            let tot = math::sum_neumaier(sites.iter().map(|i| self.st.t[*i as usize]));
            let ks = math::sum_neumaier(sites.iter().map(|i| self.geo.sites[*i as usize].ks));
            if ks > 0.0 {
                for i in &sites {
                    let target = tot * self.geo.sites[*i as usize].ks / ks;
                    let t = &mut self.st.t[*i as usize];
                    *t += 0.08 * (target - *t);
                }
            }
        }
        self.migrate();
        for id in self.alive() {
            self.sync(id);
            self.st.states[id as usize].famine = 0;
        }
    }

    /// \[NEW\] s04 8.7: migration between neighbouring provinces at each sync, driven by fill (people / K),
    /// famine and war: 2 % of the fill gap times the smaller capacity, at most 5 % of the source.
    pub(super) fn migrate(&mut self) {
        let np = self.geo.provs.len();
        let people: Vec<f64> = (0..np)
            .map(|p| {
                math::sum_neumaier(
                    self.geo.provs[p]
                        .sites
                        .iter()
                        .map(|i| self.st.t[*i as usize]),
                )
            })
            .collect();
        let mut delta = vec![0.0f64; np];
        for p in 0..np {
            for (q, _) in &self.geo.padj[p] {
                let q = *q as usize;
                if q <= p {
                    continue;
                }
                let (kp, kq) = (self.geo.provs[p].k, self.geo.provs[q].k);
                if kp <= 0.0 || kq <= 0.0 {
                    continue;
                }
                let push = |x: usize| -> f64 {
                    let st = self.st.own[x].map(|o| &self.st.states[o as usize]);
                    let fam = st.map_or(0.0, |s| f64::from(s.famine.min(4)) * 0.1);
                    let war = st.map_or(0.0, |s| if self.wars_of(s.id) > 0 { 0.05 } else { 0.0 });
                    people[x] / kx(x, &self.geo) + fam + war
                };
                let (fp, fq) = (push(p), push(q));
                let gap = fp - fq;
                if gap.abs() < 0.15 {
                    continue;
                }
                let (src, dst) = if gap > 0.0 { (p, q) } else { (q, p) };
                let m = (0.02 * gap.abs() * kp.min(kq)).min(0.05 * people[src]);
                delta[src] -= m;
                delta[dst] += m;
            }
        }
        self.move_people(&people, &delta);
    }

    /// People leave and arrive: 'delta' per province on the counts 'people' of its settlements. Newcomers settle by
    /// the capacity of the settlements. An arrival above 2 % of those there is an event of the receiving province.
    pub(super) fn move_people(&mut self, people: &[f64], delta: &[f64]) {
        for p in 0..people.len() {
            let d = delta[p];
            if d == 0.0 || people[p] <= 0.0 && d < 0.0 {
                continue;
            }
            let sites = &self.geo.provs[p].sites;
            if d < 0.0 {
                let f = ((people[p] + d) / people[p]).max(0.0);
                for i in sites {
                    self.st.t[*i as usize] *= f;
                }
            } else {
                let ks: f64 = sites.iter().map(|i| self.geo.sites[*i as usize].ks).sum();
                for i in sites {
                    let w = if ks > 0.0 {
                        self.geo.sites[*i as usize].ks / ks
                    } else {
                        1.0 / sites.len() as f64
                    };
                    self.st.t[*i as usize] += d * w;
                }
            }
            if d > 0.02 * people[p].max(1.0) {
                let o = self.st.own[p];
                self.event(
                    PKind::Migration,
                    Scope::Place,
                    o,
                    None,
                    Some(p as u32),
                    Some(self.geo.provs[p].main),
                    vec![PCause::Value(d)],
                );
            }
        }
    }

    /// Province people now (T times the owner's growth factor since the last sync).
    pub fn province_people(&self, p: usize) -> f64 {
        let a = self.st.own[p].map_or(0.0, |o| self.st.states[o as usize].a);
        math::exp(a)
            * math::sum_neumaier(
                self.geo.provs[p]
                    .sites
                    .iter()
                    .map(|i| self.st.t[*i as usize]),
            )
    }

    /// \[NEW\] s04 8.6: the grain price index of a province from the last trade solve (1 = normal).
    pub fn grain_index(&self, p: u32) -> f64 {
        self.st.market.get(p as usize).copied().unwrap_or(1.0)
    }

    /// \[NEW\] Whether the people of two lands may deal with each other: not over a front, and over a border where a treaty or a
    /// lord opens it. Nobody closes the land that is nobody's.
    fn open(&self, a: Option<u32>, b: Option<u32>) -> bool {
        match (a, b) {
            (Some(x), Some(y)) if x != y => {
                !self.at_war(x, y)
                    && (self.has_treaty(x, y, TreatyKind::Trade) || self.related(x, y))
            }
            _ => true,
        }
    }

    /// \[NEW\] The way of a ware from one province to another.
    fn haul(&self, ware: &Ware, from: u32, to: u32) -> Option<Haul> {
        let way = self.way(from, to)?;
        let (eaten, hands_d) = to_carry(self.tier_now().index(), way.days, ware.kg);
        let grain = Ware::grain();
        let work_d = hands_d * market().workday_s;
        let bread_s = |k: &SpecKey| work_in_kg(k).unwrap_or(0.0) * need_kg();
        let bread_s = SpecKey::new("grain").ok().map_or(0.0, |k| bread_s(&k));
        (ware.worth > 0.0 && bread_s > 0.0).then(|| Haul {
            eaten,
            hands_d,
            pay: work_d / bread_s / ware.worth
                + if ware.bread {
                    0.0
                } else {
                    eaten * grain.worth / ware.worth
                },
            own: if ware.bread { eaten } else { 0.0 },
            part: way.part,
        })
    }

    /// \[NEW\] Whether a ware at this price here is worth bringing from there, where it costs that.
    fn pays(&self, ware: &Ware, from: (u32, f64), to: (u32, f64)) -> bool {
        self.haul(ware, from.0, to.0)
            .is_some_and(|h| to.1 > from.1 * (1.0 + h.own) + h.pay)
    }

    /// \[NEW\] What a state lacks that its neighbour has so much cheaper that it is worth its way: the price here.
    pub(super) fn wants(&self, id: u32, of: u32) -> Option<f64> {
        let wares = Ware::goods();
        let wares = std::iter::once(Ware::grain()).chain(wares);
        let wares: Vec<Ware> = wares.collect();
        let price = |p: u32, g: usize| match g.checked_sub(1) {
            None => self.grain_index(p),
            Some(g) => self.goods_index(p)[g],
        };
        let lands = self.st.states[id as usize].provinces.iter();
        let over = lands.flat_map(|p| {
            let near = self.geo.padj[*p as usize].iter().map(|x| x.0);
            near.filter(|q| self.st.own[*q as usize] == Some(of))
                .map(move |q| (*p, q))
        });
        over.flat_map(|(p, q)| (0..wares.len()).map(move |g| (p, q, g)))
            .filter(|(p, q, g)| self.pays(&wares[*g], (*q, price(*q, *g)), (*p, price(*p, *g))))
            .map(|(p, _, g)| price(p, g))
            .max_by(f64::total_cmp)
    }

    /// \[NEW\] Needs that a head of a state has of its year before the trade, and in a common year.
    pub(super) fn had(&self, id: u32) -> [f64; 2] {
        let (mut all, mut has) = (0.0, [0.0; 2]);
        for p in &self.st.states[id as usize].provinces {
            let people = self.province_people(*p as usize);
            all += people;
            for (x, y) in has.iter_mut().zip(self.st.has[*p as usize]) {
                *x += people * y;
            }
        }
        has.map(|x| if all > 0.0 { x / all } else { 0.0 })
    }

    /// \[NEW\] Needs that came to so much of the land by the last trade, less what its carriers ate.
    pub(super) fn brought(&self, lands: &[u32]) -> f64 {
        let came = lands.iter().map(|p| *p as usize);
        came.map(|p| self.st.imports[p] - self.st.hauled[p]).sum()
    }

    /// \[NEW\] What everybody can sell, buy and pay after the harvest, and what of bread lies on the markets. A state sells from
    /// its stores and of what its year gives over the need; a land without a state has no stores.
    fn room(&self, people: &[f64]) -> (GrainRoom, Vec<f64>) {
        let states = self.st.states.len();
        let of = |p: usize| self.st.own[p].map_or(states + p, |o| o as usize);
        let n = states + people.len();
        let (mut sell, mut buy) = (vec![0.0; n], vec![0.0; n]);
        let mut store = vec![0.0; n];
        for s in self.st.states.iter().filter(|s| s.alive) {
            let (i, [has, common]) = (s.id as usize, self.had(s.id));
            let all: f64 = s.provinces.iter().map(|p| people[*p as usize]).sum();
            store[i] = s.food.max(0.0) / YEAR_MONTHS;
            sell[i] = all * (store[i] + (has - 1.0).max(0.0));
            let holds = BARNS / YEAR_MONTHS - store[i];
            buy[i] = all * (holds + common.min(FULL_MEALS) - has).max(0.0);
        }
        let free_d = people::grown_part() * 12.0 * market().month_work_s / market().workday_s;
        let free_y = free_d / self.bread_days();
        let (mut lies, mut pay) = (vec![0.0; people.len()], vec![0.0; people.len()]);
        for (p, heads) in people.iter().enumerate() {
            let [has, common] = self.st.has[p];
            let eats = common.min(FULL_MEALS);
            if self.st.own[p].is_none() {
                sell[of(p)] = heads * (has - 1.0).max(0.0);
                buy[of(p)] = heads * (eats - has).max(0.0);
            }
            lies[p] = heads * (has + store[of(p)].min((eats - has).max(0.0)));
            pay[p] = heads * (free_y - has).max(0.0);
        }
        let at = (0..people.len()).map(of).collect();
        (GrainRoom { at, sell, buy, pay }, lies)
    }

    /// \[NEW\] s04 8.6 a year of trade between neighbouring provinces, after the harvest and before it is eaten. Every ware goes
    /// from where it is cheap to where it is dear until the prices differ by no more than its way takes (`flow`): bread first,
    /// then the goods. The carriers eat of what the sellers have and do not plough on the days of their way. What is sold is
    /// not eaten at home (`account`); nobody sells what he needs himself, buys more than he can eat and store, or pays more
    /// than the work that his fields leave him. The pay goes back to who sold; with machines the duty of his state is taken
    /// out of it. No draws.
    pub(super) fn trade(&mut self, t: &Tech) {
        let np = self.geo.provs.len();
        let people: Vec<f64> = (0..np).map(|p| self.province_people(p)).collect();
        // Bread is at its usual price where a people gets what keeps it in number.
        let demand: Vec<f64> = people.iter().map(|n| n * people::even_fed()).collect();
        let (room, lies) = self.room(&people);
        let (mut room, ware) = (Some(room), Ware::grain());
        let grain = self.flow(&self.edges_of(&ware), &lies, &demand, &ware, &mut room);
        let (goods, mut all) = self.goods_solve(&people, &mut room);
        all.push(grain);
        let by_food = self.by_food();
        let (mut paid, mut hauled) = (vec![0.0; np], vec![0.0; np]);
        for x in &all {
            for p in 0..np {
                paid[p] += x.paid[p];
                hauled[p] += x.eaten[p];
                if by_food && people[p] > 0.0 {
                    self.st.holds[p].carried(x.hands_d[p], people[p]);
                }
            }
        }
        // By the law of power a treasury is what lies in the barns of the seat, and the trade brings nothing there.
        if !by_food {
            for (p, got) in paid.iter_mut().enumerate() {
                if let Some(o) = self.st.own[p] {
                    let duty = TRADE_DUTY * got.max(0.0);
                    *got -= duty;
                    self.st.states[o as usize].treasury += duty * t.output;
                }
            }
        }
        let grain = all.pop().unwrap_or_default();
        self.st.market = (0..np)
            .map(|p| price_index(demand[p], lies[p] + grain.net[p] - hauled[p]))
            .collect();
        self.st.goods = goods;
        self.st.imports = grain.net;
        (self.st.hauled, self.st.paid) = (hauled, paid);
    }

    /// \[NEW\] Days of work in the grain that a head needs in a year.
    fn bread_days(&self) -> f64 {
        let kg_s = SpecKey::new("grain").ok().and_then(|k| work_in_kg(&k));
        need_kg() * kg_s.unwrap_or(0.0).max(1.0) / market().workday_s
    }

    /// \[NEW\] The neighbours that deal with each other.
    pub(super) fn edges_of(&self, ware: &Ware) -> Vec<Edge> {
        let own = &self.st.own;
        let mut edges = Vec::new();
        for (p, row) in self.geo.padj.iter().enumerate() {
            for q in row.iter().map(|x| x.0).filter(|q| *q as usize > p) {
                if !self.open(own[p], own[q as usize]) {
                    continue;
                }
                let ways = [self.haul(ware, p as u32, q), self.haul(ware, q, p as u32)];
                if ways != [None; 2] {
                    let at = (p, q as usize);
                    edges.push(Edge { at, ways });
                }
            }
        }
        edges
    }

    /// \[NEW\] Brings a ware over the `edges` from where it is cheap to where it is dear, until no load more would pay its way:
    /// what one edge does moves the prices of the next, so they are gone over till nothing stirs. With a `room` what is sold
    /// and eaten is no more than lies in the barns of the seller, what crosses a border goes into the barns of the buyer, and
    /// he can pay for it; what is left of the room is there for the next ware.
    pub(super) fn flow(
        &self,
        edges: &[Edge],
        supply: &[f64],
        demand: &[f64],
        ware: &Ware,
        room: &mut Option<GrainRoom>,
    ) -> Deals {
        let np = supply.len();
        // What lies there now, what came and what went.
        let mut have = supply.to_vec();
        let price = |p: usize, have: f64| price_index(demand[p], have);
        let slope = |price: f64, have: f64| {
            if price > PRICE_MIN && price < PRICE_MAX {
                PRICE_ELASTICITY * price / have
            } else {
                0.0
            }
        };
        // What goes over each edge, the one way or the other, and what it was paid.
        let mut loads = vec![(0usize, 0.0f64, 0.0f64); edges.len()];
        for sweep in 0..SWEEPS {
            let mut stirred: f64 = 0.0;
            for nth in 0..edges.len() {
                // There and back: what is short at one end of a country is heard at the other in two turns.
                let nth = if sweep % 2 == 0 {
                    nth
                } else {
                    edges.len() - 1 - nth
                };
                let (e, load) = (&edges[nth], &mut loads[nth]);
                let was = *load;
                self.put(e, was, -1.0, ware, &mut have, room);
                *load = (0, 0.0, 0.0);
                for (nth, way) in e.ways.iter().enumerate() {
                    let Some(h) = way else { continue };
                    let (src, dst) = e.to(nth);
                    // What a load more would bring there, and how that falls with what goes.
                    let gain = |m: f64| {
                        let (more, out) = (have[dst] + m, 1.0 + h.own);
                        let less = have[src] - m * out;
                        let (here, there) = (price(dst, more), price(src, less) * out);
                        let falls = slope(here, more) + slope(there / out, less) * out * out;
                        (here - there - h.pay, -falls)
                    };
                    if !(demand[dst] > 0.0 && gain(0.0).0 > 0.0) {
                        continue;
                    }
                    let most = self.most_sold(e.to(nth), h, ware, have[src], room);
                    let most = match room {
                        Some(r) => most.min(r.pay[dst] / (price(dst, have[dst]) * ware.worth)),
                        None => most,
                    };
                    if !(most > 0.0) {
                        continue;
                    }
                    let m = if gain(most).0 >= 0.0 {
                        most
                    } else {
                        let was = if was.0 == nth { was.1 } else { 0.0 };
                        meets(gain, most, was)
                    };
                    *load = (nth, m, m * price(dst, have[dst] + m) * ware.worth);
                }
                self.put(e, *load, 1.0, ware, &mut have, room);
                let over = |x: (usize, f64, f64)| if x.0 == 0 { x.1 } else { -x.1 };
                let needs = (demand[e.at.0] + demand[e.at.1]).max(1e-9);
                stirred = stirred.max((over(*load) - over(was)).abs() / needs);
            }
            if stirred <= SETTLED {
                break;
            }
        }
        let zero = vec![0.0; np];
        let mut out = Deals {
            net: zero.clone(),
            eaten: zero.clone(),
            hands_d: zero.clone(),
            paid: zero,
        };
        for (e, (nth, m, pay)) in edges.iter().zip(loads) {
            let Some(h) = e.ways[nth] else { continue };
            let (src, dst) = e.to(nth);
            out.net[src] -= m;
            out.net[dst] += m;
            out.eaten[src] += m * h.eaten;
            out.hands_d[src] += m * h.hands_d;
            out.paid[src] += pay;
            out.paid[dst] -= pay;
        }
        out
    }

    /// \[NEW\] The most that can go from one province to another.
    fn most_sold(
        &self,
        (src, dst): (usize, usize),
        h: &Haul,
        ware: &Ware,
        have: f64,
        room: &Option<GrainRoom>,
    ) -> f64 {
        // Somebody keeps the last of it.
        let most = have.max(0.0) * h.part.min(1.0 - 1e-9) / (1.0 + h.own);
        let Some(r) = room else { return most };
        let (sells, buys) = (r.at[src], r.at[dst]);
        let crosses = ware.bread && sells != buys;
        let takes = h.eaten + if crosses { 1.0 } else { 0.0 };
        let most = most.min(r.sell[sells].max(0.0) / takes.max(1e-300));
        if crosses {
            most.min(r.buy[buys].max(0.0))
        } else {
            most
        }
    }

    /// \[NEW\] A load is sent off (`sign` 1) or taken back (-1).
    fn put(
        &self,
        e: &Edge,
        (nth, m, pay): (usize, f64, f64),
        sign: f64,
        ware: &Ware,
        have: &mut [f64],
        room: &mut Option<GrainRoom>,
    ) {
        let Some(h) = e.ways[nth].filter(|_| m > 0.0) else {
            return;
        };
        let ((src, dst), m) = (e.to(nth), sign * m);
        have[src] -= m * (1.0 + h.own);
        have[dst] += m;
        let Some(r) = room else { return };
        r.pay[dst] -= sign * pay;
        let (sells, buys) = (r.at[src], r.at[dst]);
        let crosses = ware.bread && sells != buys;
        r.sell[sells] -= m * (h.eaten + if crosses { 1.0 } else { 0.0 });
        if crosses {
            r.buy[buys] -= m;
        }
    }

    /// \[NEW\] s04 8.6 goods other than grain, in GOODS order (salt, iron, cloth, timber). Per settlement
    /// (people n, urban u, rural r, resources res = [salt, iron, coal, copper]), in person-units a year:
    /// salt = 2 n res_salt; iron = 2 n res_iron (x 0.3 before the Iron tier: copper and stone tools stand
    /// in); cloth = 2.5 u + 0.6 r (weavers in towns, home spinning in villages); timber = 1.3 r. Demand is
    /// one unit per person for every good \[unverified\]. Returns the prices and what the trade in each did.
    pub(super) fn goods_solve(
        &self,
        demand: &[f64],
        room: &mut Option<GrainRoom>,
    ) -> (Vec<[f64; GOODS]>, Vec<Deals>) {
        let np = self.geo.provs.len();
        let iron_ok = if self.cfg.tier >= TechTier::Iron {
            1.0
        } else {
            0.3
        };
        let mut supply = vec![[0.0f64; GOODS]; np];
        for (p, pr) in self.geo.provs.iter().enumerate() {
            let g = self.st.own[p].map_or(0.0, |o| self.st.states[o as usize].a);
            let grow = math::exp(g);
            for i in pr.sites.iter().map(|i| *i as usize) {
                let n = self.st.t.get(i).copied().unwrap_or(0.0) * grow;
                let r = self.cfg.res.get(i).copied().unwrap_or([0.5; 4]);
                let (u, ru) = self.urban_rural(i);
                let tot = (u + ru).max(1) as f64;
                let uf = u as f64 / tot;
                supply[p][0] += 2.0 * n * r[0].clamp(0.0, 1.0);
                supply[p][1] += 2.0 * n * r[1].clamp(0.0, 1.0) * iron_ok;
                supply[p][2] += n * (2.5 * uf + 0.6 * (1.0 - uf));
                supply[p][3] += n * 1.3 * (1.0 - uf);
            }
        }
        let mut out = vec![[1.0f64; GOODS]; np];
        let mut deals = Vec::with_capacity(GOODS);
        for (g, ware) in Ware::goods().iter().enumerate() {
            let s: Vec<f64> = supply.iter().map(|x| x[g]).collect();
            let x = self.flow(&self.edges_of(ware), &s, demand, ware, room);
            for p in 0..np {
                out[p][g] = price_index(demand[p], s[p] + x.net[p]);
            }
            deals.push(x);
        }
        (out, deals)
    }

    /// \[NEW\] Settlement 'i' and those that lie nearest to it on the roads, within so many days of way, the nearest first.
    /// Who is at war with its country is no neighbour to deal with.
    pub fn near(&self, i: u32, limit: f64) -> Vec<NearSite> {
        let geo = &self.geo;
        let Some(home) = geo.sites.get(i as usize) else {
            return Vec::new();
        };
        let mut roads: BTreeMap<u32, Vec<(u32, f64, f64)>> = BTreeMap::new();
        for r in &geo.roads {
            roads
                .entry(r.a)
                .or_default()
                .push((r.b, r.days, r.by_water));
            roads
                .entry(r.b)
                .or_default()
                .push((r.a, r.days, r.by_water));
        }
        // A village reaches the roads by the first settlement of its cell.
        let walk = |x: &crate::geo::Site| {
            let pr = &geo.provs[x.prov as usize];
            let cell_km2 = pr.area_km2 / pr.cells.len().max(1) as f64;
            0.5 * VILLAGE_WAY * math::sqrt(cell_km2.max(0.0)) / tech(self.tier_now()).kmd
        };
        let mut hubs: BTreeMap<u32, u32> = BTreeMap::new();
        for (j, x) in geo.sites.iter().enumerate().filter(|(_, x)| x.slot == 0) {
            hubs.insert(x.cell, j as u32);
        }
        let hub = |j: u32| hubs.get(&geo.sites[j as usize].cell).copied();
        let off = |j: u32| {
            let x = &geo.sites[j as usize];
            if x.slot == 0 {
                0.0
            } else {
                walk(x)
            }
        };
        let start = hub(i).unwrap_or(i);
        let edges = |u: usize, out: &mut Vec<(u32, f64)>| {
            let of = roads.get(&(u as u32)).into_iter().flatten();
            out.extend(of.map(|(v, d, _)| (*v, *d)));
        };
        let (dist, _, parent) = dijkstra(geo.sites.len(), &[(start, start)], limit, &edges);
        // Days on water on the way to a hub.
        let wet_days = |mut v: u32| {
            let mut wet = 0.0;
            while let Ok(u) = u32::try_from(parent[v as usize]) {
                let of = roads.get(&u).into_iter().flatten().filter(|r| r.0 == v);
                let r = of.min_by(|a, b| a.1.total_cmp(&b.1));
                wet += r.map_or(0.0, |r| r.1 * r.2);
                v = u;
            }
            wet
        };
        let mine = geo.sites.iter().enumerate().filter_map(|(j, x)| {
            let j = j as u32;
            let days = if j == i {
                0.0
            } else {
                off(i) + off(j) + *dist.get(hub(j)? as usize)?
            };
            let foe = matches!((self.st.own[home.prov as usize], self.st.own[x.prov as usize]),
                (Some(a), Some(b)) if a != b && self.at_war(a, b));
            (days <= limit && !foe).then_some((days, j))
        });
        let mut found: Vec<(f64, u32)> = mine
            .filter(|(_, j)| self.pop(*j as usize) > 0 || *j == i)
            .collect();
        found.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then((a.1 != i).cmp(&(b.1 != i)))
                .then(a.1.cmp(&b.1))
        });
        let ores = |j: u32| self.cfg.res.get(j as usize).copied().unwrap_or([0.5; 4]);
        let mines: Vec<u32> = (0..4)
            .filter_map(|r| found.iter().map(|x| x.1).find(|j| ores(*j)[r] >= ORE))
            .collect();
        let mut nth = 0;
        found.retain(|(_, j)| {
            nth += 1;
            nth <= NEAR_MOST || mines.contains(j)
        });
        let card = |(days, j): (f64, u32)| {
            let x = &geo.sites[j as usize];
            let p = x.prov as usize;
            let people = self.pop(j as usize);
            // By the law of power the land gives its whole harvest, and the holder takes his part of it.
            let keeps = x.ks * self.lift(p);
            let keeps = if self.by_food() {
                keeps * self.st.holds[p].order()
            } else {
                self.lives_on(keeps)
            };
            let fed = people::fed_on(people as f64, keeps, self.most(&[x.prov]), 1.0);
            let harvest = self.st.yields[p];
            let dues = self.dues_at(x.prov, fed * harvest);
            let id = |x: &crate::geo::Site| SiteId {
                cell: CellId(x.cell),
                nth: x.slot,
            };
            NearSite {
                site: id(x),
                days,
                by_water: if days > 0.0 {
                    hub(j).map_or(0.0, wet_days) / days
                } else {
                    0.0
                },
                people,
                fed,
                harvest,
                ores: ores(j),
                land_km2: x.km2 / (people as f64).max(1.0),
                dues: dues.unwrap_or(0.0),
                seat: dues.map(|_| id(&geo.sites[geo.provs[p].main as usize])),
            }
        };
        found.into_iter().map(card).collect()
    }

    /// \[NEW\] s04 8.6: the price index of a good (GOODS order: salt, iron, cloth, timber) in a province.
    pub fn goods_index(&self, p: u32) -> [f64; GOODS] {
        self.st
            .goods
            .get(p as usize)
            .copied()
            .unwrap_or([1.0; GOODS])
    }
}

pub(super) fn kx(x: usize, g: &PolityGeo) -> f64 {
    g.provs[x].k.max(1e-9)
}
