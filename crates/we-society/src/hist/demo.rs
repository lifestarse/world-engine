use super::*;

impl Hist {
    /// Initial state at year = start (A.3.2).
    pub fn new(input: HistInput) -> Hist {
        let n = input.e.len();
        let k0 = key(input.seed, DOM_HIST, ("L1", input.start, "init"));
        let mut h = Hist {
            year: input.start,
            prov: Vec::with_capacity(n),
            states: Vec::with_capacity(n.max(8) * 2),
            events: Vec::new(),
            next_house: n as i64,
            next_faith: FAITHS0 as i64,
            ci: 0,
            si: 0,
            change_at: 0,
            shock_at: 0,
            truce_blocked: 0,
            print: Hash128::ZERO,
            keep_minor: true,
            snaps: VecDeque::new(),
            geom: None,
            input,
        };
        for p in 0..n as u64 {
            let fa = (mix(k0, p, 1) % FAITHS0) as i64;
            h.prov.push(HProv {
                p: 0.0,
                s: 0.0,
                w: unit(k0, p, 4) * W_INIT,
                imm: 1.0 - 1.0 / R0,
                a_prev: 0.0,
                plague_ev: -1,
                fam: false,
                owner: p as u32,
                coh: COH_HOME,
                acq: -1,
                fa,
                kin: (mix(k0, p, 2) % KIN_KINDS as u64) as i64,
                tk: h.input.tech0.min(6),
                occ: -1,
                front: 0,
                war_loss: 0.0,
                shock: 0.0,
                base: 0.0,
            });
            h.states.push(HState {
                alive: true,
                cap: p as u32,
                faith: fa,
                house: p as i64,
                ruler_age: 20 + (mix(k0, p, 3) % 40) as i64,
                level: 1,
                law: 0,
                founded: h.input.start,
                ended: NOEND,
                founder: p as u32,
                p_s: 0.0,
                s_s: 0.0,
                w_s: 0.0,
                war_cost: 0.0,
                crisis: 0.0,
                was_zero: true,
                was_hi: false,
                last_b: -1,
                last_u: -1,
                war_t: -1,
                war_ev: -1,
                tr_with: -1,
                tr_until: 0,
                mem: [p as u32].into_iter().collect(),
                end_cause: None,
                parent: None,
                cap_since: h.input.start - CAP_RAMP,
            });
        }
        h.recap();
        for p in 0..n {
            let cp = h.cp(p);
            h.prov[p].p = cp * f0();
            h.states[p].p_s = h.prov[p].p;
            h.states[p].w_s = h.prov[p].w;
        }
        h
    }

    pub(in super::super) fn geom(&mut self) -> &Geom {
        if self.geom.is_none() {
            self.geom = Some(build_geom(&self.input));
        }
        self.geom
            .as_ref()
            .unwrap_or_else(|| unreachable!("just built"))
    }

    /// A.3.3: base\[p\]. Scripted: tech only redistributes; Emergent: tech raises the land's capacity.
    pub(in super::super) fn recap(&mut self) {
        let inp = &self.input;
        match inp.fill {
            Fill::Scripted { .. } => {
                let se = math::sum_neumaier(inp.e.iter().copied());
                let ybar = if se == 0.0 {
                    1.0
                } else {
                    math::sum_neumaier(
                        self.prov
                            .iter()
                            .zip(&inp.e)
                            .map(|(p, e)| e * inp.yields[p.tk]),
                    ) / se
                };
                for (p, e) in self.prov.iter_mut().zip(&inp.e) {
                    p.base = CIV_BASE * e * inp.yields[p.tk] / ybar;
                }
            }
            Fill::Emergent => {
                for (p, e) in self.prov.iter_mut().zip(&inp.e) {
                    p.base = e * inp.yields[p.tk];
                }
            }
        }
    }

    /// Carrying capacity in people this year.
    pub fn cp(&self, p: usize) -> f64 {
        match &self.input.fill {
            Fill::Scripted { series } => {
                let i = ((self.year - self.input.start).max(0) as usize)
                    .min(series.len().saturating_sub(1));
                self.prov[p].base * series.get(i).copied().unwrap_or(1e-9).max(1e-9) / f0()
            }
            Fill::Emergent => self.prov[p].base * EMERGENT_FILL / f0(),
        }
    }

    pub(in super::super) fn event(
        &mut self,
        kind: EventKind,
        prov: Option<u32>,
        state: Option<u32>,
        causes: Vec<Cause>,
    ) -> u32 {
        let id = self.events.len() as u32;
        self.events.push(HistEvent {
            id,
            year: self.year,
            kind,
            prov,
            state,
            causes,
        });
        id
    }

    pub(in super::super) fn dec(&self, g: &Geom, cap: u32, q: u32) -> f64 {
        let t = self.prov[cap as usize].tk;
        math::round_to(
            math::exp(-g.dr[cap as usize][q as usize] / self.input.reach_km[t]),
            12,
        )
    }

    /// Advance one year (A.3.4).
    pub fn step(&mut self) {
        self.geom();
        let g = self
            .geom
            .take()
            .unwrap_or_else(|| unreachable!("built above"));
        self.year += 1;
        let k: Vec<u64> = STREAMS
            .iter()
            .map(|s| key(self.input.seed, DOM_HIST, ("L1", self.year, *s)))
            .collect();
        self.chron(k[CHRON]);
        self.demo(k[DEMO]);
        self.kin_ruler(k[KIN]);
        self.politics(k[POL], &g);
        self.rule(k[RULE]);
        self.faith(k[FAITH]);
        self.kinship(k[KIN]);
        let mut bytes = Vec::with_capacity(self.prov.len() * 80);
        for p in &self.prov {
            for x in [p.p, p.s, p.w, p.imm, p.coh] {
                bytes.extend_from_slice(&x.to_bits().to_le_bytes());
            }
            for x in [i64::from(p.owner), p.fa, p.kin, p.occ, i64::from(p.front)] {
                bytes.extend_from_slice(&x.to_le_bytes());
            }
        }
        self.print = hash128_chain(self.print, &bytes);
        self.geom = Some(g);
        if (self.year - self.input.start).rem_euclid(COPY_EVERY) == 0 {
            if self.snaps.len() >= COPIES {
                self.snaps.pop_front();
            }
            self.snaps.push_back(self.snapshot());
        }
    }

    /// The current state as a snapshot.
    pub fn snapshot(&self) -> Snap {
        Snap {
            year: self.year,
            prov: self.prov.clone(),
            states: self.states.clone(),
            events: self.events.len(),
            next_house: self.next_house,
            next_faith: self.next_faith,
            ci: self.ci,
            si: self.si,
            change_at: self.change_at,
            shock_at: self.shock_at,
            truce_blocked: self.truce_blocked,
            print: self.print,
        }
    }

    /// Rewind to the newest kept snapshot at or before 'year' (later snapshots and events are dropped).
    /// False (and nothing changes) when no kept snapshot is that old. Running on replays identically.
    pub fn restore_to(&mut self, year: Year) -> bool {
        let Some(i) = self.snaps.iter().rposition(|s| s.year <= year) else {
            return false;
        };
        let s = self.snaps[i].clone();
        self.snaps.truncate(i + 1);
        self.year = s.year;
        self.prov = s.prov;
        self.states = s.states;
        self.events.truncate(s.events);
        self.next_house = s.next_house;
        self.next_faith = s.next_faith;
        self.ci = s.ci;
        self.si = s.si;
        self.change_at = s.change_at;
        self.shock_at = s.shock_at;
        self.truce_blocked = s.truce_blocked;
        self.print = s.print;
        true
    }

    /// The A.3.10 output record at the current year (origin).
    pub fn warmup(&self) -> Warmup {
        let mut kinds = BTreeMap::new();
        for e in &self.events {
            let name = serde_json::to_value(e.kind)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            let prefix = match e.kind {
                EventKind::BirthCollapse | EventKind::BirthSecession => "birth".to_string(),
                _ => name,
            };
            *kinds.entry(prefix).or_insert(0) += 1;
        }
        Warmup {
            version: VERSION.to_string(),
            params_hash: params_hash(),
            fingerprint: self.print,
            start: self.input.start,
            origin: self.year,
            owner: self.prov.iter().map(|p| p.owner).collect(),
            people: self.prov.iter().map(|p| p.p).collect(),
            states: self.states.clone(),
            events: self.events.clone(),
            kinds,
            truce_blocked: self.truce_blocked,
        }
    }

    pub fn run_to(&mut self, year: Year) {
        while self.year < year {
            self.step();
        }
    }

    pub(in super::super) fn chron(&mut self, k: u64) {
        let n = self.prov.len();
        for p in self.prov.iter_mut() {
            p.shock = 0.0;
        }
        let old: Vec<usize> = self.prov.iter().map(|p| p.tk).collect();
        let mut new = old.clone();
        let target = old.iter().copied().max().unwrap_or(0);
        let edges = self.input.adj.iter().any(|a| !a.is_empty());
        for q in 0..n {
            if old[q] < target {
                let high = self.input.adj[q]
                    .iter()
                    .any(|(p, _, _)| old[*p as usize] > old[q]);
                if !edges {
                    new[q] = target;
                } else if high && unit(k, q as u64, 2) < TECH_SPREAD {
                    new[q] = old[q] + 1;
                }
            }
        }
        while self.change_at < self.input.changes.len()
            && self.input.changes[self.change_at].0 <= self.year
            && n > 0
        {
            let t = self.input.changes[self.change_at].1.min(6);
            self.change_at += 1;
            self.ci += 1;
            let p = pick(k, self.ci, 0, n as u64) as usize;
            let owner = self.prov[p].owner;
            self.event(
                EventKind::Tech,
                Some(p as u32),
                Some(owner),
                vec![Cause::Chronicle, Cause::Value(t as f64)],
            );
            new[p] = new[p].max(t);
        }
        while self.shock_at < self.input.shocks.len()
            && self.input.shocks[self.shock_at].0 <= self.year
            && n > 0
        {
            let kind = self.input.shocks[self.shock_at].1;
            self.shock_at += 1;
            self.si += 1;
            let p = pick(k, self.si, 1, n as u64) as usize;
            let owner = self.prov[p].owner;
            self.event(
                if kind == ShockKind::Climate {
                    EventKind::ShockClimate
                } else {
                    EventKind::ShockMassExtinction
                },
                Some(p as u32),
                Some(owner),
                vec![],
            );
            let hit: Vec<usize> = std::iter::once(p)
                .chain(self.input.adj[p].iter().map(|x| x.0 as usize))
                .collect();
            for q in hit {
                self.prov[q].shock = 1.0 - (1.0 - self.prov[q].shock) * (1.0 - SHOCK_LOSS);
            }
        }
        let dirty = new != old;
        for (p, t) in self.prov.iter_mut().zip(new) {
            p.tk = p.tk.max(t);
        }
        if dirty {
            self.recap();
        }
    }

    pub(in super::super) fn demo(&mut self, k: u64) {
        let t = tables();
        let n = self.prov.len();
        let ns = self.states.len();
        let cp: Vec<f64> = (0..n).map(|p| self.cp(p)).collect();
        let wmean = |h: &Hist, f: &dyn Fn(&HProv) -> f64| {
            let (mut num, mut den) = (vec![0.0; ns], vec![0.0; ns]);
            for (p, pr) in h.prov.iter().enumerate() {
                num[pr.owner as usize] += cp[p] * f(pr);
                den[pr.owner as usize] += cp[p];
            }
            (0..ns)
                .map(|s| num[s] / if den[s] == 0.0 { 1.0 } else { den[s] })
                .collect::<Vec<f64>>()
        };
        let (sm, wm) = (wmean(self, &|p| p.s), wmean(self, &|p| p.w));
        let mut nn = vec![0.0; n];
        for p in 0..n {
            let pr = &self.prov[p];
            let st = &self.states[pr.owner as usize];
            let o = pr.owner as usize;
            let y = integrate_year([
                K_MAX * pr.p / if cp[p] <= 0.0 { 1.0 } else { cp[p] },
                (sm[o] - st.war_cost).max(0.0),
                wm[o] + st.crisis,
            ]);
            nn[p] = y[0] * (1.0 - pr.war_loss) * (1.0 - pr.shock);
            self.prov[p].s = y[1];
            self.prov[p].w = y[2];
        }
        // Epidemic.
        let mut aa = vec![0.0; n];
        let mut sus = vec![0.0; n];
        let mut can = vec![false; n];
        for p in 0..n {
            let pr = &mut self.prov[p];
            pr.imm *= 1.0 - IMM_LOSS;
            let s = 1.0 - pr.imm;
            let x = s * 1000.0;
            let ix = (x.floor() as usize).min(999);
            aa[p] = t.a_tab[ix] + (t.a_tab[ix + 1] - t.a_tab[ix]) * (x - ix as f64);
            sus[p] = s;
            can[p] = aa[p] >= A_MIN;
        }
        let mut wsrc: Vec<f64> = self.prov.iter().map(|p| p.a_prev).collect();
        let mut burn = vec![false; n];
        for p in 0..n {
            if can[p] && unit(k, p as u64, 0) < SEED_P {
                let owner = self.prov[p].owner;
                let ev = self.event(
                    EventKind::Plague,
                    Some(p as u32),
                    Some(owner),
                    vec![Cause::Seed, Cause::Value(sus[p]), Cause::Value(aa[p])],
                );
                self.prov[p].plague_ev = i64::from(ev);
                wsrc[p] += aa[p];
                burn[p] = true;
            }
        }
        for j in 0..HOPS {
            if !wsrc.iter().any(|x| *x > 0.0) {
                break;
            }
            let mut fresh = Vec::new();
            for q in 0..n {
                let wq: f64 = self.input.adj[q]
                    .iter()
                    .map(|(p, _, _)| wsrc[*p as usize])
                    .sum();
                if !(wq > 0.0 && !burn[q] && can[q]) {
                    continue;
                }
                let est = (1.0 - 1.0 / (R0 * sus[q])).max(0.0);
                let pq = (SPREAD_P * (wq / t.a_tab[1000]) * est).min(1.0);
                if unit(k, q as u64, 1 + j) < pq {
                    fresh.push(q);
                }
            }
            if fresh.is_empty() {
                break;
            }
            for q in &fresh {
                let z = self.input.adj[*q]
                    .iter()
                    .map(|x| x.0 as usize)
                    .find(|p| wsrc[*p] > 0.0);
                let cause = match z.map(|z| self.prov[z].plague_ev) {
                    Some(e) if e >= 0 => Cause::Event(e as u32),
                    _ => Cause::Seed,
                };
                let owner = self.prov[*q].owner;
                let ev = self.event(
                    EventKind::Plague,
                    Some(*q as u32),
                    Some(owner),
                    vec![cause, Cause::Value(sus[*q]), Cause::Value(aa[*q])],
                );
                self.prov[*q].plague_ev = i64::from(ev);
            }
            wsrc = vec![0.0; n];
            for q in fresh {
                burn[q] = true;
                wsrc[q] = aa[q];
            }
        }
        for p in 0..n {
            let pr = &mut self.prov[p];
            if burn[p] {
                nn[p] *= 1.0 - IFR * aa[p];
                pr.imm = ((pr.imm + aa[p] * (1.0 - IFR)) / (1.0 - IFR * aa[p])).min(1.0);
            }
            pr.a_prev = if burn[p] { aa[p] } else { 0.0 };
            pr.p = nn[p] * cp[p] / K_MAX;
        }
        // Aggregates and edge events.
        let (ss, ws) = (wmean(self, &|p| p.s), wmean(self, &|p| p.w));
        let mut ps = vec![0.0; ns];
        for pr in &self.prov {
            ps[pr.owner as usize] += pr.p;
        }
        for s in 0..ns {
            if self.states[s].alive {
                self.states[s].p_s = ps[s];
                self.states[s].s_s = ss[s];
                self.states[s].w_s = ws[s];
            }
        }
        for p in 0..n {
            let owner = self.prov[p].owner;
            let kow = (K_MAX - C * self.states[owner as usize].w_s).max(K_MIN);
            let fam = nn[p] > kow;
            if fam && !self.prov[p].fam && self.keep_minor {
                self.event(
                    EventKind::Famine,
                    Some(p as u32),
                    Some(owner),
                    vec![Cause::Value(nn[p]), Cause::Value(kow)],
                );
            }
            self.prov[p].fam = fam;
        }
        for s in 0..ns {
            if !self.states[s].alive {
                continue;
            }
            let zero = self.states[s].s_s == 0.0;
            if zero && !self.states[s].was_zero {
                self.states[s].last_b = i64::from(self.event(
                    EventKind::Bankrupt,
                    None,
                    Some(s as u32),
                    vec![Cause::Value(0.0)],
                ));
            }
            self.states[s].was_zero = zero;
            let hi = self.states[s].w_s >= W_COLL;
            if hi && !self.states[s].was_hi {
                let w = self.states[s].w_s;
                self.states[s].last_u = i64::from(self.event(
                    EventKind::Unrest,
                    None,
                    Some(s as u32),
                    vec![Cause::Value(w)],
                ));
            }
            self.states[s].was_hi = hi;
        }
    }

    pub(in super::super) fn kin_ruler(&mut self, k: u64) {
        let t = tables();
        for s in 0..self.states.len() {
            self.states[s].crisis = 0.0;
            if !self.states[s].alive {
                continue;
            }
            let age = self.states[s].ruler_age + 1;
            self.states[s].ruler_age = age;
            if unit(k, s as u64, 0) < t.mort[age.clamp(0, 255) as usize] {
                let ev = self.event(
                    EventKind::RulerDeath,
                    None,
                    Some(s as u32),
                    vec![Cause::Value(age as f64)],
                );
                self.states[s].ruler_age = 18 + pick(k, s as u64, 2, 30) as i64;
                if (pick(k, s as u64, 1, 100) as i64) >= 70 + 20 * self.states[s].law {
                    self.states[s].house = self.next_house;
                    self.next_house += 1;
                    self.states[s].crisis = KIN_CRISIS_W;
                    self.event(
                        EventKind::HouseChange,
                        None,
                        Some(s as u32),
                        vec![Cause::Event(ev)],
                    );
                }
            }
        }
    }

    pub(in super::super) fn truce(&self, a: u32, b: u32) -> bool {
        let t = |x: u32, y: u32| {
            self.states[x as usize].tr_with == i64::from(y)
                && self.year < self.states[x as usize].tr_until
        };
        t(a, b) || t(b, a)
    }

    pub(in super::super) fn end_state(&mut self, sid: u32, cause: EndCause) {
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
        for o in self.states.iter_mut().filter(|o| o.war_t == i64::from(sid)) {
            o.war_t = -1;
            o.war_ev = -1;
        }
    }

    pub(in super::super) fn move_prov(&mut self, q: u32, to: u32, coh: f64, acq: u32) {
        let from = self.prov[q as usize].owner;
        self.states[from as usize].mem.remove(&q);
        self.states[to as usize].mem.insert(q);
        let pr = &mut self.prov[q as usize];
        pr.owner = to;
        pr.coh = coh;
        pr.acq = i64::from(acq);
    }
}
