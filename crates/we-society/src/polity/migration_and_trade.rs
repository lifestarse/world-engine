//! Settlement people and migration between provinces, trade and prices of grain and goods.

use super::states_and_rulers::{BARNS, YEAR_MONTHS};
use super::*;
use crate::carriage::{carriage, left_of_worth};
use crate::geo::dijkstra;
use crate::people;
use we_contracts::keys::SpecKey;
use we_contracts::polity::NearSite;
use we_core::id::{CellId, SiteId};

/// \[NEW\] A way between two provinces over which so much of a surplus moves, and the grain, as people-years, that the beasts
/// eat for a unit of it on the way.
pub(super) type Edge = (usize, usize, f64, f64);

/// \[A\] What the wares of GOODS weigh against the work in them, and kg that a person uses up in a year: salt, iron, cloth,
/// timber.
const GOODS_AS: [(&str, f64); GOODS] = [
    ("salt", 5.0),
    ("iron", 1.5),
    ("cloth", 3.0),
    ("plank", 60.0),
];
/// \[A\] Grain that a person eats in a year, kg.
const GRAIN_KG_Y: f64 = 250.0;

/// \[NEW\] \[A\] The way from a village to the first settlement of its cell, in parts of half the width of the cell
/// (`Site::lat_lon`).
const VILLAGE_WAY: f64 = 0.65;

/// \[NEW\] \[A\] A settlement deals with so many others at most: the nearest ones, and for every ore the nearest whose ground
/// has so much of it.
const NEAR_MOST: usize = 8;
const ORE: f64 = 0.3;

/// Grain in people-years that states may still sell and buy across their borders.
pub(super) struct GrainRoom<'a> {
    pub own: &'a [Option<u32>],
    pub sell: BTreeMap<u32, f64>,
    pub buy: BTreeMap<u32, f64>,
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

    /// \[NEW\] s04 8.6 yearly grain flow over the road graph (province adjacency, edge weight = travel
    /// days). Supply = K x the owner's harvest (x 0.85 for a state at war) x the province's share in it (`yields`);
    /// demand = people. TRADE_ROUNDS
    /// Jacobi rounds move TRADE_STEP x min(surplus, deficit) x what the way leaves of the worth of the load
    /// (`crate::carriage`; from the industrial tier on exp(-days / TRADE_REACH_DAYS)) x access over
    /// every edge from surplus to deficit, where access is 1 inside a state, 0.8 under a trade treaty or
    /// vassalage, 0.4 between other states or unowned land, and 0 between belligerents. Afterwards the
    /// price index is (demand / (supply + net imports))^PRICE_ELASTICITY in [PRICE_MIN, PRICE_MAX];
    /// imports add months of stock to the owner (`YEAR_MONTHS` per people-year of food per person), exports take the same months from the seller; nobody sells more than the
    /// stock or buys more than the store holds. Unowned land has no store: it trades its own yearly surplus.
    /// Duties on the volume moved go to the treasury. No draws.
    pub(super) fn trade(&mut self, t: &Tech) {
        let np = self.geo.provs.len();
        let demand: Vec<f64> = (0..np).map(|p| self.province_people(p)).collect();
        let mut supply: Vec<f64> = (0..np)
            .map(|p| {
                let k = self.keeps(p).max(0.0);
                match self.st.own[p] {
                    Some(o) => {
                        k * self.st.yields[p]
                            * self.st.states[o as usize].harvest
                            * if self.wars_of(o) > 0 { 0.85 } else { 1.0 }
                    }
                    None => k * self.st.yields[p],
                }
            })
            .collect();
        let access = |a: Option<u32>, b: Option<u32>| -> f64 {
            match (a, b) {
                (Some(x), Some(y)) if x == y => 1.0,
                (Some(x), Some(y)) if self.at_war(x, y) => 0.0,
                (Some(x), Some(y))
                    if self.has_treaty(x, y, TreatyKind::Trade) || self.related(x, y) =>
                {
                    0.8
                }
                _ => 0.4,
            }
        };
        let tier = self.tier_now();
        let edges_of = |spec: &str, unit_kg: f64| -> Vec<Edge> {
            let key = SpecKey::new(spec).ok();
            let mut edges = Vec::new();
            for p in 0..np {
                for (q, days) in self.geo.padj[p].iter().filter(|(q, _)| *q as usize > p) {
                    let wet = self.geo.straits.get(&(p as u32, *q));
                    let wet = wet.copied().unwrap_or(0.0);
                    let q = *q as usize;
                    let (left, eaten) = if tier >= TechTier::Industrial {
                        (math::exp(-days.max(0.0) / TRADE_REACH_DAYS), 0.0)
                    } else {
                        let left = key.as_ref();
                        let left = left.map_or(0.0, |k| left_of_worth(tier, *days, wet, k));
                        let eaten = carriage(tier, *days, wet).feed_kg * unit_kg / GRAIN_KG_Y;
                        (left, eaten)
                    };
                    let w = access(self.st.own[p], self.st.own[q]) * left;
                    if w > 0.0 {
                        edges.push((p, q, w, eaten));
                    }
                }
            }
            edges
        };
        // [NEW] s04 8.6 goods: salt, iron, cloth and timber move over the same roads with the same rule, each as far as it
        // is worth its way. The beasts that carry them eat of the grain of those who sell.
        let ways = GOODS_AS.map(|(spec, kg)| edges_of(spec, kg));
        let (goods, fodder) = self.goods_solve(&ways, &demand);
        for (s, f) in supply.iter_mut().zip(fodder) {
            *s = (*s - f).max(0.0);
        }
        let edges = edges_of("grain", GRAIN_KG_Y);
        // Months of stock as people-years.
        let months = |f: fn(&PState) -> f64| -> BTreeMap<u32, f64> {
            self.st
                .states
                .iter()
                .map(|s| {
                    (
                        s.id,
                        if s.alive && s.p > 0.0 {
                            f(s).max(0.0) * s.p / YEAR_MONTHS
                        } else {
                            0.0
                        },
                    )
                })
                .collect()
        };
        let room = GrainRoom {
            own: &self.st.own,
            sell: months(|s| s.food),
            buy: months(|s| BARNS - s.food),
        };
        let (net, volume, _) = self.flow(&edges, &supply, &demand, Some(room));
        let market: Vec<f64> = (0..np)
            .map(|p| price_index(demand[p], supply[p] + net[p]))
            .collect();
        self.st.goods = goods;
        let mut by_state: BTreeMap<u32, (f64, f64)> = BTreeMap::new();
        for p in 0..np {
            if let Some(o) = self.st.own[p] {
                let e = by_state.entry(o).or_default();
                e.0 += net[p];
                e.1 += volume[p];
            }
        }
        let by_food = self.by_food();
        for (o, (imp, vol)) in by_state {
            let s = &mut self.st.states[o as usize];
            if s.alive && s.p > 0.0 {
                // The clamp only cuts rounding: the flow kept to the room.
                s.food = (s.food + YEAR_MONTHS * imp / s.p).clamp(0.0, BARNS);
                // By the law of power a treasury is what lies in the barns of the seat, and the trade brings nothing there.
                if !by_food {
                    s.treasury += TRADE_DUTY * t.output * 0.5 * vol;
                }
            }
        }
        self.st.market = market;
        self.st.imports = net;
    }

    /// The Jacobi flow of the trade solve: TRADE_ROUNDS rounds over the access-weighted edges.
    /// With a 'room' (grain) what crosses a border in a round is cut to what the seller has in store and the buyer can
    /// still take in, and its fodder is taken out of the load itself. Returns (net imports, volume moved through, grain eaten for
    /// what was sold) per province.
    pub(super) fn flow(
        &self,
        edges: &[Edge],
        supply: &[f64],
        demand: &[f64],
        mut room: Option<GrainRoom<'_>>,
    ) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
        let grain = room.is_some();
        let mut fodder = vec![0.0f64; supply.len()];
        let np = supply.len();
        let mut net = vec![0.0f64; np];
        let mut volume = vec![0.0f64; np];
        for _ in 0..TRADE_ROUNDS {
            let surplus: Vec<f64> = (0..np).map(|p| supply[p] + net[p] - demand[p]).collect();
            let mut moves: Vec<Edge> = Vec::new();
            for (p, q, w, eaten) in edges {
                let (src, dst) = if surplus[*p] > 0.0 && surplus[*q] < 0.0 {
                    (*p, *q)
                } else if surplus[*q] > 0.0 && surplus[*p] < 0.0 {
                    (*q, *p)
                } else {
                    continue;
                };
                // Divide the source's surplus over its edges so a province never exports more than it has.
                let deg = self.geo.padj[src].len().max(1) as f64;
                let m = TRADE_STEP * w * (surplus[src] / deg).min(-surplus[dst]);
                moves.push((src, dst, m, *eaten));
            }
            if let Some(r) = room.as_mut() {
                let crosses = |s: usize, d: usize| r.own[s] != r.own[d];
                let (mut out, mut into) =
                    (BTreeMap::<u32, f64>::new(), BTreeMap::<u32, f64>::new());
                for (s, d, m, _) in moves.iter().filter(|(s, d, ..)| crosses(*s, *d)) {
                    if let Some(o) = r.own[*s] {
                        *out.entry(o).or_default() += m;
                    }
                    if let Some(o) = r.own[*d] {
                        *into.entry(o).or_default() += m;
                    }
                }
                let part =
                    |have: &BTreeMap<u32, f64>, want: &BTreeMap<u32, f64>, o: Option<u32>| {
                        o.map_or(1.0, |o| {
                            let (h, w) = (
                                have.get(&o).copied().unwrap_or(0.0),
                                want.get(&o).copied().unwrap_or(0.0),
                            );
                            if w > h {
                                h.max(0.0) / w
                            } else {
                                1.0
                            }
                        })
                    };
                let cut: Vec<f64> = moves
                    .iter()
                    .map(|(s, d, ..)| {
                        if crosses(*s, *d) {
                            part(&r.sell, &out, r.own[*s]).min(part(&r.buy, &into, r.own[*d]))
                        } else {
                            1.0
                        }
                    })
                    .collect();
                for ((s, d, m, _), c) in moves.iter_mut().zip(cut) {
                    *m *= c;
                    if r.own[*s] != r.own[*d] {
                        if let Some(o) = r.own[*s] {
                            *r.sell.entry(o).or_default() -= *m;
                        }
                        if let Some(o) = r.own[*d] {
                            *r.buy.entry(o).or_default() -= *m;
                        }
                    }
                }
            }
            let mut d = vec![0.0f64; np];
            for (src, dst, m, eaten) in moves {
                d[src] -= m;
                // The beasts on the way eat of the grain they carry.
                d[dst] += m * if grain { (1.0 - eaten).max(0.0) } else { 1.0 };
                fodder[src] += m * eaten;
                volume[src] += m;
                volume[dst] += m;
            }
            for p in 0..np {
                net[p] += d[p];
            }
        }
        (net, volume, fodder)
    }

    /// \[NEW\] s04 8.6 goods other than grain, in GOODS order (salt, iron, cloth, timber). Per settlement
    /// (people n, urban u, rural r, resources res = [salt, iron, coal, copper]), in person-units a year:
    /// salt = 2 n res_salt; iron = 2 n res_iron (x 0.3 before the Iron tier: copper and stone tools stand
    /// in); cloth = 2.5 u + 0.6 r (weavers in towns, home spinning in villages); timber = 1.3 r. Demand is
    /// one unit per person for every good \[unverified\]. Belligerents trade none of them.
    pub(super) fn goods_solve(
        &self,
        edges: &[Vec<Edge>; GOODS],
        demand: &[f64],
    ) -> (Vec<[f64; GOODS]>, Vec<f64>) {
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
        let mut fodder = vec![0.0f64; np];
        for g in 0..GOODS {
            let s: Vec<f64> = supply.iter().map(|x| x[g]).collect();
            let (net, _, eaten) = self.flow(&edges[g], &s, demand, None);
            for p in 0..np {
                fodder[p] += eaten[p];
                out[p][g] = price_index(demand[p], s[p] + net[p]);
            }
        }
        (out, fodder)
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
