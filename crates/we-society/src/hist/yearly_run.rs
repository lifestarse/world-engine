//! Start, yearly step, snapshots and output record of the history, with its capacity, tech, shocks, population, epidemics and rulers.

use super::*;

impl Hist {
    /// Initial state at year = start (A.3.2).
    pub fn new(input: HistInput) -> Hist {
        let n = input.keeps.len();
        let k0 = key(input.seed, DOM_HIST, ("L1", input.start, "init"));
        let mut h = Hist {
            year: input.start,
            prov: Vec::with_capacity(n),
            taken: Taken::default(),
            states: Vec::with_capacity(n.max(8) * 2),
            events: Vec::new(),
            next_house: n as i64,
            next_faith: match &input.told {
                Some(_) => 1,
                None => FAITHS0 as i64,
            },
            ci: 0,
            si: 0,
            change_at: 0,
            shock_at: 0,
            truce_blocked: 0,
            print: Hash128::ZERO,
            keep_minor: true,
            snaps: VecDeque::new(),
            geom: None,
            living: Living::default(),
            counted_people: Vec::new(),
            input,
        };
        for p in 0..n as u64 {
            let fa = match &h.input.told {
                Some(t) => i64::from(t.faith[p as usize]),
                None => (mix(k0, p, 1) % FAITHS0) as i64,
            };
            let speech = h.input.told.as_ref().map_or(0, |t| t.lang[p as usize]);
            h.prov.push(HProv {
                p: 0.0,
                s: 0.0,
                w: unit(k0, p, 4) * W_INIT,
                plague: Plague::default(),
                plague_ev: -1,
                plague_at: NOEND,
                fam: false,
                owner: p as u32,
                coh: COH_HOME,
                acq: -1,
                fa,
                speech,
                kin: (mix(k0, p, 2) % KIN_KINDS as u64) as i64,
                tk: h.input.tech0.min(6),
                war_loss: 0.0,
                shock: 0.0,
                base: 0.0,
                hold: long_held(),
                food: 0.0,
                was: -1,
                lost_at: NOEND,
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
                since: h.input.start,
                dares: power::dares_from(unit(k0, p, 5)),
            });
        }
        h.recap();
        for p in 0..n {
            let cp = h.cp(p);
            h.prov[p].p = cp * f0(h.prov[p].tk);
            h.prov[p].plague = Plague::settled(&h.crowd(p, h.prov[p].p, people::even_fed()));
            h.states[p].p_s = h.prov[p].p;
            h.states[p].w_s = h.prov[p].w;
        }
        h
    }

    /// The people of a province as a germ finds them.
    fn crowd(&self, p: usize, people: f64, fed: f64) -> we_body::contagion::Crowd {
        let clean = self.prov[p].tk == TIERS - 1;
        plague::land(people, fed, self.input.pace, clean)
    }

    /// \[NEW\] Without what is built again from the input: as it reads back from a record.
    pub(crate) fn bare(mut self) -> Hist {
        self.geom = None;
        self.input.comes = Vec::new();
        self.counted_people = Vec::new();
        self
    }

    /// Who lives of the states: the dead of the last year are dropped and the born come in.
    pub(super) fn count_living(&mut self) {
        let mut l = std::mem::take(&mut self.living);
        l.ids.extend(l.seen as u32..self.states.len() as u32);
        l.seen = self.states.len();
        l.ids.retain(|s| {
            let st = &mut self.states[*s as usize];
            if !st.alive {
                (st.crisis, st.war_cost) = (0.0, 0.0);
            }
            st.alive
        });
        l.at.resize(l.seen, 0);
        for (i, s) in l.ids.iter().enumerate() {
            l.at[*s as usize] = i as u32;
        }
        self.living = l;
    }

    /// The states of the last count, and those born since. Some may have died since.
    pub(super) fn counted(&self) -> Vec<u32> {
        let born = self.living.seen as u32..self.states.len() as u32;
        self.living.ids.iter().copied().chain(born).collect()
    }

    pub(super) fn geom(&mut self) -> Arc<Geom> {
        let input = &self.input;
        let g = self.geom.get_or_insert_with(|| Arc::new(build_geom(input)));
        g.clone()
    }

    /// The land feeds by the ways of the tier its people know.
    pub(super) fn recap(&mut self) {
        for (p, keeps) in self.prov.iter_mut().zip(&self.input.keeps) {
            p.base = keeps[p.tk];
        }
    }

    /// People the land of the province keeps in number this year.
    pub fn cp(&self, p: usize) -> f64 {
        self.prov[p].base
    }

    pub(super) fn event(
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

    /// Advance one year (A.3.4).
    pub fn step(&mut self) {
        self.live_year(true);
    }

    /// A year; `copies`: whether a snapshot is taken in its turn.
    fn live_year(&mut self, copies: bool) {
        self.geom();
        self.year += 1;
        self.count_living();
        let k: Vec<u64> = STREAMS
            .iter()
            .map(|s| key(self.input.seed, DOM_HIST, ("L1", self.year, *s)))
            .collect();
        self.chron(k[CHRON]);
        self.demo(k[DEMO]);
        self.kin_ruler(k[KIN]);
        self.politics(k[POL]);
        self.rule(k[RULE]);
        self.faith(k[FAITH]);
        self.speech(k[FAITH]);
        self.kinship(k[KIN]);
        let mut bytes = Vec::with_capacity(self.prov.len() * 80);
        for p in &self.prov {
            for x in [p.p, p.s, p.w, p.plague.mean, p.coh] {
                bytes.extend_from_slice(&x.to_bits().to_le_bytes());
            }
            for x in [i64::from(p.owner), p.fa, p.kin] {
                bytes.extend_from_slice(&x.to_le_bytes());
            }
            if self.input.told.is_some() {
                bytes.extend_from_slice(&p.speech.to_le_bytes());
            }
        }
        for x in self.taken.all() {
            bytes.extend_from_slice(&x.at.to_le_bytes());
            bytes.extend_from_slice(&x.by.to_le_bytes());
            bytes.extend_from_slice(&x.follows.to_bits().to_le_bytes());
        }
        self.print = hash128_chain(self.print, &bytes);
        if copies && (self.year - self.input.start).rem_euclid(COPY_EVERY) == 0 {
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
            taken: self.taken.clone(),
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
        self.taken = s.taken;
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
        self.living = Living::default();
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
        // A snapshot that later ones would push out before the end is not taken.
        let last = year - COPIES as Year * COPY_EVERY;
        while self.year < year {
            self.live_year(self.year + 1 > last);
        }
    }

    pub(super) fn chron(&mut self, k: u64) {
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
                let high = self.input.adj[q].iter().any(|p| old[*p as usize] > old[q]);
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
            if power::holds_in(t) && new.iter().all(|t| power::holds_in(*t)) {
                // The chronicle says when the people of the land live by a craft: it has gone round among them by then.
                new.fill(t);
                self.event(
                    EventKind::Tech,
                    None,
                    None,
                    vec![Cause::Chronicle, Cause::Value(t as f64)],
                );
                continue;
            }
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
                .chain(self.input.adj[p].iter().map(|x| *x as usize))
                .collect();
            for q in hit {
                self.prov[q].shock = 1.0 - (1.0 - self.prov[q].shock) * (1.0 - SHOCK_LOSS);
            }
        }
        let dirty = new != old;
        for (p, t) in self.prov.iter_mut().zip(new) {
            let law = power::holds_in(p.tk);
            p.tk = t;
            if law && !power::holds_in(p.tk) {
                // Treasury and disorder are counted in another way from here on.
                (p.s, p.w) = (1.0, W_INIT / 2.0);
            }
        }
        if dirty {
            self.recap();
        }
    }

    pub(super) fn demo(&mut self, k: u64) {
        let n = self.prov.len();
        let living = self.counted();
        let ns = living.len();
        let cp: Vec<f64> = (0..n).map(|p| self.cp(p)).collect();
        // Where the owner of a province stands among the living.
        let at: Vec<usize> = (self.prov.iter())
            .map(|p| self.living.at[p.owner as usize] as usize)
            .collect();
        let wmean = |h: &Hist, f: &dyn Fn(&HProv) -> f64| {
            let (mut num, mut den) = (vec![0.0; ns], vec![0.0; ns]);
            for (p, pr) in h.prov.iter().enumerate() {
                num[at[p]] += cp[p] * f(pr);
                den[at[p]] += cp[p];
            }
            (0..ns)
                .map(|s| num[s] / if den[s] == 0.0 { 1.0 } else { den[s] })
                .collect::<Vec<f64>>()
        };
        let (sm, wm) = (wmean(self, &|p| p.s), wmean(self, &|p| p.w));
        let mut nn = vec![0.0; n];
        let held = self.held_year(k);
        let mut book = Vec::with_capacity(n);
        for p in 0..n {
            let pr = &self.prov[p];
            let st = &self.states[pr.owner as usize];
            let o = at[p];
            let n0 = K_MAX * pr.p / if cp[p] <= 0.0 { 1.0 } else { cp[p] };
            let count = |fed: f64, up: f64| {
                let (born, died, hungry) = people::born_died(pr.p, fed, self.input.pace);
                let now = pr.p + born - died;
                let robbed = now - pr.p * up;
                let fell = pr.p * up * pr.war_loss;
                Counted {
                    was: pr.p,
                    born,
                    died,
                    hungry,
                    robbed,
                    fell,
                    struck: (pr.p * up - fell) * pr.shock,
                    sick: 0.0,
                }
            };
            if let Some((up, fed)) = held[p] {
                nn[p] = n0 * up * (1.0 - pr.war_loss) * (1.0 - pr.shock);
                book.push(count(fed, up));
                continue;
            }
            let w = wm[o] + st.crisis;
            let up = people_year(pr.p, cp[p], self.input.most[p][pr.tk], w, self.input.pace);
            let fed = people::fed_on(pr.p, cp[p], self.input.most[p][pr.tk], order(w) / K_MAX);
            book.push(count(fed, up));
            let y = integrate_year(n0, [(sm[o] - st.war_cost).max(0.0), w]);
            nn[p] = n0 * up * (1.0 - pr.war_loss) * (1.0 - pr.shock);
            self.prov[p].s = y[0];
            self.prov[p].w = y[1];
        }
        // Germs: each province in its turn lives through the years since the last one.
        for p in 0..n {
            if (self.year + p as Year).rem_euclid(PLAGUE_EVERY) == 0 && cp[p] > 0.0 {
                let lives = self.germs(k, p, nn[p] * cp[p] / K_MAX);
                book[p].sick = book[p].left() * (1.0 - lives);
                nn[p] *= lives;
            }
            // Land that feeds nobody holds nobody.
            self.prov[p].p = nn[p] * cp[p].max(0.0) / K_MAX;
        }
        self.counted_people = book;
        // Aggregates and edge events.
        let (ss, ws) = (wmean(self, &|p| p.s), wmean(self, &|p| p.w));
        let mut ps = vec![0.0; ns];
        for (p, pr) in self.prov.iter().enumerate() {
            ps[at[p]] += pr.p;
        }
        for (i, s) in living.iter().enumerate() {
            let st = &mut self.states[*s as usize];
            (st.p_s, st.s_s, st.w_s) = (ps[i], ss[i], ws[i]);
        }
        for p in 0..n {
            let owner = self.prov[p].owner;
            let kow = order(self.states[owner as usize].w_s);
            let fam = held[p].map_or(nn[p] > kow, |x| x.1 < 1.0);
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
        for s in living.into_iter().map(|s| s as usize) {
            let by_food = self.state_by_food(s as u32);
            let seat = self.prov[self.states[s].cap as usize].hold;
            let zero = if by_food {
                seat.unpaid >= power::rules().unpaid_ends
            } else {
                self.states[s].s_s == 0.0
            };
            if zero && !self.states[s].was_zero {
                self.states[s].last_b = i64::from(self.event(
                    EventKind::Bankrupt,
                    None,
                    Some(s as u32),
                    vec![Cause::Value(0.0)],
                ));
            }
            self.states[s].was_zero = zero;
            let hi = if by_food {
                let robbed = Hold {
                    robbers: self.states[s].w_s,
                    ..seat
                };
                1.0 - robbed.order() >= W_COLL
            } else {
                self.states[s].w_s >= W_COLL
            };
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

    /// What the germs of the last years (`PLAGUE_EVERY`) leave of the `people` of a province. They come over the borders.
    fn germs(&mut self, k: u64, p: usize, people: f64) -> f64 {
        let pr = &self.prov[p];
        let most = self.input.most[p][pr.tk];
        let fed = people::fed_on(people, self.cp(p), most, self.tilled(p));
        let crowd = self.crowd(p, people, fed);
        let mut mine = std::mem::take(&mut self.prov[p].plague);
        let near: Vec<usize> = self.input.adj[p].iter().map(|x| *x as usize).collect();
        let around: Vec<&Plague> = near.iter().map(|q| &self.prov[*q].plague).collect();
        let dice = |name: &str, i: u64| {
            let germ = name.bytes().fold(0, |h, b| mix(h, u64::from(b), 0));
            unit(k, p as u64, germ ^ i)
        };
        let dead = mine.live(&crowd, &around, PLAGUE_EVERY as f64, dice);
        self.prov[p].plague = mine;
        if dead.all > plague::OUTBREAK * PLAGUE_EVERY as f64 {
            let from = near.iter().map(|q| &self.prov[*q]);
            let from = from
                .filter(|q| q.plague_ev >= 0 && q.plague_at + 2 * PLAGUE_EVERY >= self.year)
                .max_by_key(|q| q.plague_at);
            let cause = from.map_or(Cause::Seed, |q| Cause::Event(q.plague_ev as u32));
            let owner = self.prov[p].owner;
            let ev = self.event(
                EventKind::Plague,
                Some(p as u32),
                Some(owner),
                vec![cause, Cause::Value(dead.all), Cause::Value(people)],
            );
            self.prov[p].plague_ev = i64::from(ev);
            self.prov[p].plague_at = self.year;
        }
        (1.0 - dead.over).max(0.0)
    }

    pub(super) fn kin_ruler(&mut self, k: u64) {
        let t = tables();
        for s in self.counted().into_iter().map(|s| s as usize) {
            self.states[s].crisis = 0.0;
            let age = self.states[s].ruler_age + 1;
            self.states[s].ruler_age = age;
            let by_food = self.state_by_food(s as u32);
            let risk = if by_food {
                self.dies_in(age)
            } else {
                t.mort[age.clamp(0, 255) as usize]
            };
            if unit(k, s as u64, 0) < risk {
                let ev = self.event(
                    EventKind::RulerDeath,
                    None,
                    Some(s as u32),
                    vec![Cause::Value(age as f64)],
                );
                self.states[s].ruler_age = 18 + pick(k, s as u64, 2, 30) as i64;
                let mut heirs = 0;
                let mut child = false;
                let ends = if by_food {
                    let pace = self.input.pace;
                    let heir = self.next_of(s as u32, age as f64 * pace);
                    if let Some((a, others)) = heir {
                        self.states[s].ruler_age = (a / pace) as i64;
                        (heirs, child) = (others, a < crate::village::KEEPS_HOUSE_Y);
                    }
                    heir.is_none()
                } else {
                    (pick(k, s as u64, 1, 100) as i64) >= 70 + 20 * self.states[s].law
                };
                self.states[s].since = self.year;
                self.states[s].dares = power::dares_from(unit(k, s as u64, 3));
                if by_food {
                    // They had sworn to a man who is no more.
                    let left = power::sworn(heirs, ends || child);
                    let cap = self.states[s].cap;
                    for p in self.states[s].mem.iter().filter(|p| **p != cap) {
                        self.prov[*p as usize].coh *= left;
                    }
                }
                self.portions(s as u32, heirs, k);
                if ends {
                    self.states[s].house = self.next_house;
                    self.next_house += 1;
                    if !by_food {
                        self.states[s].crisis = KIN_CRISIS_W;
                    }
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
}
