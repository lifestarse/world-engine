//! Settlement people and migration between provinces, trade and prices of grain and goods, and the generator of language-neutral names.

use super::*;

/// Grain in people-years that states may still sell and buy across their borders.
pub(super) struct GrainRoom<'a> {
    pub own: &'a [Option<u32>],
    pub sell: BTreeMap<u32, f64>,
    pub buy: BTreeMap<u32, f64>,
}

impl PolitySim {
    pub(super) fn sync_all(&mut self, growth0: f64) {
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
        // unowned settlements grow logistically.
        for i in 0..self.geo.sites.len() {
            if self.settlement_owner(i).is_none() {
                let ks = self.geo.sites[i].ks;
                if ks > 0.0 {
                    let t = &mut self.st.t[i];
                    *t = (*t * (1.0 + growth0 * SYNC_YEARS as f64 * (1.0 - *t / ks))).max(0.0);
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
    /// Jacobi rounds move TRADE_STEP x min(surplus, deficit) x exp(-days / TRADE_REACH_DAYS) x access over
    /// every edge from surplus to deficit, where access is 1 inside a state, 0.8 under a trade treaty or
    /// vassalage, 0.4 between other states or unowned land, and 0 between belligerents. Afterwards the
    /// price index is (demand / (supply + net imports))^PRICE_ELASTICITY in [PRICE_MIN, PRICE_MAX];
    /// imports add months of stock to the owner (6 months per people-year of food per person, the same
    /// scale as the ration rule of B.4), exports take the same months from the seller; nobody sells more than the
    /// stock or buys more than the store holds. Unowned land has no store: it trades its own yearly surplus.
    /// Duties on the volume moved go to the treasury. No draws.
    pub(super) fn trade(&mut self, t: &Tech) {
        let np = self.geo.provs.len();
        let demand: Vec<f64> = (0..np).map(|p| self.province_people(p)).collect();
        let supply: Vec<f64> = (0..np)
            .map(|p| {
                let k = self.geo.provs[p].k.max(0.0);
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
        let mut edges: Vec<(usize, usize, f64)> = Vec::new();
        for p in 0..np {
            for (q, days) in &self.geo.padj[p] {
                let q = *q as usize;
                if q > p {
                    let w = access(self.st.own[p], self.st.own[q])
                        * math::exp(-days.max(0.0) / TRADE_REACH_DAYS);
                    if w > 0.0 {
                        edges.push((p, q, w));
                    }
                }
            }
        }
        // Months of stock as people-years: 6 months of a state's store feed its people for a year of trade.
        let months = |f: fn(&PState) -> f64| -> BTreeMap<u32, f64> {
            self.st
                .states
                .iter()
                .map(|s| {
                    (
                        s.id,
                        if s.alive && s.p > 0.0 {
                            f(s).max(0.0) * s.p / 6.0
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
            buy: months(|s| 9.0 - s.food),
        };
        let (net, volume) = self.flow(&edges, &supply, &demand, Some(room));
        let market: Vec<f64> = (0..np)
            .map(|p| price_index(demand[p], supply[p] + net[p]))
            .collect();
        // [NEW] s04 8.6 goods: salt, iron, cloth and timber move over the same edges with the same rule.
        self.st.goods = self.goods_solve(&edges, &demand);
        let mut by_state: BTreeMap<u32, (f64, f64)> = BTreeMap::new();
        for p in 0..np {
            if let Some(o) = self.st.own[p] {
                let e = by_state.entry(o).or_default();
                e.0 += net[p];
                e.1 += volume[p];
            }
        }
        for (o, (imp, vol)) in by_state {
            let s = &mut self.st.states[o as usize];
            if s.alive && s.p > 0.0 {
                // The clamp only cuts rounding: the flow kept to the room.
                s.food = (s.food + 6.0 * imp / s.p).clamp(0.0, 9.0);
                s.treasury += TRADE_DUTY * t.output * 0.5 * vol;
            }
        }
        self.st.market = market;
        self.st.imports = net;
    }

    /// The Jacobi flow of the trade solve: TRADE_ROUNDS rounds over the access-weighted edges.
    /// With a 'room' (grain) what crosses a border in a round is cut to what the seller has in store and the buyer can
    /// still take in. Returns (net imports, volume moved through) per province.
    pub(super) fn flow(
        &self,
        edges: &[(usize, usize, f64)],
        supply: &[f64],
        demand: &[f64],
        mut room: Option<GrainRoom<'_>>,
    ) -> (Vec<f64>, Vec<f64>) {
        let np = supply.len();
        let mut net = vec![0.0f64; np];
        let mut volume = vec![0.0f64; np];
        for _ in 0..TRADE_ROUNDS {
            let surplus: Vec<f64> = (0..np).map(|p| supply[p] + net[p] - demand[p]).collect();
            let mut moves: Vec<(usize, usize, f64)> = Vec::new();
            for (p, q, w) in edges {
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
                moves.push((src, dst, m));
            }
            if let Some(r) = room.as_mut() {
                let crosses = |s: usize, d: usize| r.own[s] != r.own[d];
                let (mut out, mut into) =
                    (BTreeMap::<u32, f64>::new(), BTreeMap::<u32, f64>::new());
                for (s, d, m) in moves.iter().filter(|(s, d, _)| crosses(*s, *d)) {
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
                    .map(|(s, d, _)| {
                        if crosses(*s, *d) {
                            part(&r.sell, &out, r.own[*s]).min(part(&r.buy, &into, r.own[*d]))
                        } else {
                            1.0
                        }
                    })
                    .collect();
                for ((s, d, m), c) in moves.iter_mut().zip(cut) {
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
            for (src, dst, m) in moves {
                d[src] -= m;
                d[dst] += m;
                volume[src] += m;
                volume[dst] += m;
            }
            for p in 0..np {
                net[p] += d[p];
            }
        }
        (net, volume)
    }

    /// \[NEW\] s04 8.6 goods other than grain, in GOODS order (salt, iron, cloth, timber). Per settlement
    /// (people n, urban u, rural r, resources res = [salt, iron, coal, copper]), in person-units a year:
    /// salt = 2 n res_salt; iron = 2 n res_iron (x 0.3 before the Iron tier: copper and stone tools stand
    /// in); cloth = 2.5 u + 0.6 r (weavers in towns, home spinning in villages); timber = 1.3 r. Demand is
    /// one unit per person for every good \[unverified\]. Belligerents trade none of them.
    pub(super) fn goods_solve(
        &self,
        edges: &[(usize, usize, f64)],
        demand: &[f64],
    ) -> Vec<[f64; GOODS]> {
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
        for g in 0..GOODS {
            let s: Vec<f64> = supply.iter().map(|x| x[g]).collect();
            let (net, _) = self.flow(edges, &s, demand, None);
            for p in 0..np {
                out[p][g] = price_index(demand[p], s[p] + net[p]);
            }
        }
        out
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

/// The language-neutral name generator of s04 B.1 (make_name): per language seed 9 of 22 onsets, 4 of 10
/// vowels, 5 of 13 codas; 2, 2 or 3 syllables; codas after every syllable but the first, after the first
/// with p 0.3; capitalised. Used only by `PolityWorld` for the names in its cards. They differ from the names
/// of the political map (`NameService`) and are not covered by `NameService::generator_hash`, so they must not
/// be stored or shown (ARCHITECTURE.md 10.2; OPEN in requests/we-society.md).
pub fn make_name(seed: u64, lang: u32, part: &str, id: u64) -> String {
    const ONSETS: [&str; 22] = [
        "b", "d", "g", "k", "l", "m", "n", "r", "s", "t", "v", "z", "h", "sh", "kh", "th", "br",
        "dr", "kr", "tr", "ly", "ny",
    ];
    const VOWELS: [&str; 10] = ["a", "e", "i", "o", "u", "ai", "ei", "ia", "ou", "ae"];
    const CODAS: [&str; 13] = [
        "", "", "", "n", "r", "l", "s", "m", "th", "k", "sk", "nd", "rt",
    ];
    let kl = rngx::key(seed, DOM_POLITY, ("lang", lang));
    let choose = |n: usize, m: usize, c: u64| -> Vec<usize> {
        let mut idx: Vec<usize> = (0..n).collect();
        for i in 0..m {
            let j = i + pick(kl, c, i as u64, (n - i) as u64) as usize;
            idx.swap(i, j);
        }
        idx.truncate(m);
        idx
    };
    let (on, vo, co) = (choose(22, 9, 1), choose(10, 4, 2), choose(13, 5, 3));
    let k = rngx::key(seed, DOM_POLITY, ("name", lang, part, id));
    let syl = [2, 2, 3][pick(k, 0, 0, 3) as usize];
    let mut s = String::new();
    for i in 0..syl {
        s.push_str(ONSETS[on[pick(k, 1, i, 9) as usize]]);
        s.push_str(VOWELS[vo[pick(k, 2, i, 4) as usize]]);
        if i > 0 || unit(k, 3, i) < 0.3 {
            s.push_str(CODAS[co[pick(k, 4, i, 5) as usize]]);
        }
    }
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => s,
    }
}
