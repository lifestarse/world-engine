use super::*;

impl PolitySim {
    pub(in super::super) fn bfs_half(&self, seed: u32, comp: &[u32]) -> Vec<u32> {
        let set: BTreeSet<u32> = comp.iter().copied().collect();
        let want = comp.len().div_ceil(2);
        let mut out = vec![seed];
        let mut seen = BTreeSet::from([seed]);
        let mut q = VecDeque::from([seed]);
        while let Some(x) = q.pop_front() {
            for (y, _) in &self.geo.padj[x as usize] {
                if out.len() >= want {
                    break;
                }
                if set.contains(y) && seen.insert(*y) {
                    out.push(*y);
                    q.push_back(*y);
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// Unification: 'a' absorbs 'c' (event unification; c dies "unified").
    pub(in super::super) fn absorb(&mut self, a: u32, c: u32) {
        self.sync(a);
        self.sync(c);
        let provs = std::mem::take(&mut self.st.states[c as usize].provinces);
        for p in &provs {
            self.set_owner(*p, Some(a));
        }
        let (army, tr) = (
            self.st.states[c as usize].army,
            self.st.states[c as usize].treasury,
        );
        let s = &mut self.st.states[a as usize];
        s.provinces.extend(provs.iter().copied());
        s.provinces.sort_unstable();
        s.army += army;
        s.treasury += tr;
        self.sync(a);
        let ev = self.event(
            PKind::Unification,
            Scope::State,
            Some(a),
            Some(c),
            None,
            None,
            vec![],
        );
        self.kill(c, DeathCause::Unified, Some(a));
        let last = self.log.events.len() - 1;
        self.log.events[last].causes.push(PCause::Event(ev));
    }

    pub(in super::super) fn sync_all(&mut self, growth0: f64) {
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
    pub(in super::super) fn migrate(&mut self) {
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
        for p in 0..np {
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
    /// days). Supply = K x the owner's harvest (x 0.85 for a state at war); demand = people. TRADE_ROUNDS
    /// Jacobi rounds move TRADE_STEP x min(surplus, deficit) x exp(-days / TRADE_REACH_DAYS) x access over
    /// every edge from surplus to deficit, where access is 1 inside a state, 0.8 under a trade treaty or
    /// vassalage, 0.4 between other states or unowned land, and 0 between belligerents. Afterwards the
    /// price index is (demand / (supply + net imports))^PRICE_ELASTICITY in [PRICE_MIN, PRICE_MAX];
    /// imports add months of stock to the owner (6 months per people-year of food per person, the same
    /// scale as the ration rule of B.4) and duties on the volume moved go to the treasury. No draws.
    pub(in super::super) fn trade(&mut self, t: &Tech) {
        let np = self.geo.provs.len();
        let demand: Vec<f64> = (0..np).map(|p| self.province_people(p)).collect();
        let supply: Vec<f64> = (0..np)
            .map(|p| {
                let k = self.geo.provs[p].k.max(0.0);
                match self.st.own[p] {
                    Some(o) => {
                        k * self.st.states[o as usize].harvest
                            * if self.wars_of(o) > 0 { 0.85 } else { 1.0 }
                    }
                    None => k,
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
        let (net, volume) = self.flow(&edges, &supply, &demand);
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
                s.food = (s.food + 6.0 * imp.max(0.0) / s.p).clamp(0.0, 9.0);
                s.treasury += TRADE_DUTY * t.output * 0.5 * vol;
            }
        }
        self.st.market = market;
        self.st.imports = net;
    }

    /// The Jacobi flow of the trade solve: TRADE_ROUNDS rounds over the access-weighted edges.
    /// Returns (net imports, volume moved through) per province.
    pub(in super::super) fn flow(
        &self,
        edges: &[(usize, usize, f64)],
        supply: &[f64],
        demand: &[f64],
    ) -> (Vec<f64>, Vec<f64>) {
        let np = supply.len();
        let mut net = vec![0.0f64; np];
        let mut volume = vec![0.0f64; np];
        for _ in 0..TRADE_ROUNDS {
            let surplus: Vec<f64> = (0..np).map(|p| supply[p] + net[p] - demand[p]).collect();
            let mut d = vec![0.0f64; np];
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
    pub(in super::super) fn goods_solve(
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
            let (net, _) = self.flow(edges, &s, demand);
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

    pub(in super::super) fn faction_drift(&mut self) {
        let y = self.st.year;
        for id in self.alive() {
            let k = self.key(("fac", id, y));
            let s = &mut self.st.states[id as usize];
            let st = s.stability;
            for (i, f) in s.factions.iter_mut().enumerate() {
                f.loyalty =
                    clamp01(f.loyalty + 0.1 * (st - 0.5) + 0.04 * normal(k, i as u64, ch::FACTION));
            }
        }
    }

    // ------------------------------------------------------------ kin

    /// The dynasty of a state as a kin graph (s04 8.3 \[NEW\]): every figure that ever ruled or was an heir
    /// of it, with parent edges; person ids are figure ids.
    pub fn dynasty(&self, state: u32) -> KinGraph {
        let mut f = Family::default();
        for x in self.st.figures.iter().filter(|x| x.state == state) {
            f.people.insert(
                PersonId(u64::from(x.id)),
                KinNode {
                    sex: Some(x.sex),
                    virtual_: false,
                },
            );
            if let Some(p) = x.parent {
                f.parent
                    .push((PersonId(u64::from(p)), PersonId(u64::from(x.id))));
            }
        }
        KinGraph::build(&f)
    }

    // ------------------------------------------------------------ checks

    /// Invariants of s04 6 (polity) as messages; empty = valid.
    pub fn validate(&self) -> Vec<String> {
        let mut v = Vec::new();
        for s in &self.st.states {
            if !s.alive && !s.provinces.is_empty() {
                v.push(format!("dead state {} holds provinces", s.id));
            }
            if s.alive {
                if s.provinces.is_empty() {
                    v.push(format!("alive state {} has no province", s.id));
                }
                for p in &s.provinces {
                    if self.st.own[*p as usize] != Some(s.id) {
                        v.push(format!(
                            "province {p} of state {} is owned by {:?}",
                            s.id, self.st.own[*p as usize]
                        ));
                    }
                }
                if !s
                    .provinces
                    .contains(&self.geo.sites[s.capital as usize].prov)
                {
                    v.push(format!("capital of state {} is outside it", s.id));
                }
                if !(0.0..=1.0).contains(&s.stability)
                    || s.p < 0.0
                    || s.army < 0.0
                    || !s.p.is_finite()
                {
                    v.push(format!(
                        "state {} out of range: stability {} people {} army {}",
                        s.id, s.stability, s.p, s.army
                    ));
                }
                let sites = self.settlements_of(&s.provinces);
                let sum: u64 = sites.iter().map(|i| self.pop(*i as usize)).sum();
                let tol = 10f64.max(0.002 * s.p) + 2.0 * sites.len() as f64;
                if (sum as f64 - s.p).abs() > tol {
                    v.push(format!("state {}: settlements {} vs P {}", s.id, sum, s.p));
                }
            }
        }
        for (p, o) in self.st.own.iter().enumerate() {
            if let Some(o) = o {
                let s = &self.st.states[*o as usize];
                if !s.alive || s.provinces.binary_search(&(p as u32)).is_err() {
                    v.push(format!("own[{p}] = {o} disagrees with the state"));
                }
            }
        }
        for i in 0..self.geo.sites.len() {
            let (u, r) = self.urban_rural(i);
            if u > self.tech().max_city || u + r != self.pop(i) {
                v.push(format!("settlement {i}: urban {u} rural {r}"));
            }
        }
        for w in &self.st.wars {
            if !self.st.states[w.a as usize].alive || !self.st.states[w.b as usize].alive {
                v.push(format!("war {}-{} involves a dead state", w.a, w.b));
            }
        }
        v
    }

    /// Fingerprint of the state (journals excluded).
    pub fn fingerprint(&self) -> we_core::canon::Hash128 {
        let b = we_core::canon::to_canon_bytes(&(&self.cfg, &self.st)).unwrap_or_default();
        we_core::canon::hash128(&b)
    }
}

pub(in super::super) fn kx(x: usize, g: &PolityGeo) -> f64 {
    g.provs[x].k.max(1e-9)
}

/// Index drawn from weights with one uniform.
pub(in super::super) fn weighted(w: &[f64], u: f64) -> usize {
    let tot: f64 = w.iter().sum();
    let mut acc = 0.0;
    for (i, x) in w.iter().enumerate() {
        acc += x / tot;
        if u < acc {
            return i;
        }
    }
    w.len() - 1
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
