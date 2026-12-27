use super::*;

impl PolitySim {
    pub(in super::super) fn worst_main(&self, id: u32) -> u32 {
        let s = &self.st.states[id as usize];
        let mut best = (f64::NEG_INFINITY, s.capital);
        for p in &s.provinces {
            let m = self.geo.provs[*p as usize].main;
            let ks = self.geo.sites[m as usize].ks.max(1e-9);
            let r = self.st.t[m as usize] / ks;
            if r > best.0 {
                best = (r, m);
            }
        }
        best.1
    }

    pub(in super::super) fn ruler_tick(&mut self, id: u32, ky: u64) {
        let e = e_state(id);
        let year = self.st.year;
        let fig = self.st.states[id as usize].ruler.fig;
        let death = self.st.figures[fig as usize].death;
        if !(year >= death || unit(ky, e, ch::RULER_DIE) < 0.008 * 50.0 / self.cfg.lifespan_y) {
            return;
        }
        if year < death {
            self.st.figures[fig as usize].death = year;
        }
        let s = &self.st.states[id as usize];
        let eligible: Vec<u32> = s
            .ruler
            .heirs
            .iter()
            .copied()
            .filter(|h| self.alive_fig(*h))
            .collect();
        let law = s.laws.succession;
        // [NEW] succession laws act (s04 8.3): hereditary laws walk the heirs; the others choose outside the
        // house, with a contested-choice risk.
        let u = unit(ky, e, ch::SUCC);
        let (heir, crisis) = match law {
            Succession::Primogeniture => (eligible.first().copied(), eligible.is_empty()),
            Succession::Tanistry => (
                eligible
                    .iter()
                    .copied()
                    .max_by(|a, b| self.skill(*a).total_cmp(&self.skill(*b)).then(b.cmp(a))),
                eligible.is_empty(),
            ),
            Succession::Appointed => (None, u < 0.08),
            Succession::Council | Succession::Election => {
                if !eligible.is_empty() && u < 0.3 {
                    (
                        Some(eligible[pick(ky, e, ch::SUCC_PICK, eligible.len() as u64) as usize]),
                        false,
                    )
                } else {
                    (None, u > 0.85)
                }
            }
            Succession::Force => (None, u < 0.5),
        };
        let house = self.st.states[id as usize].house;
        if let (Some(h), false) = (heir, crisis) {
            self.st.states[id as usize].legitimacy += 0.05;
            self.crown(id, false, house, Some(h));
            self.event(
                PKind::Succession,
                Scope::State,
                Some(id),
                None,
                None,
                None,
                vec![PCause::Heir(h)],
            );
            return;
        }
        let new_house = self.st.next_house;
        self.st.next_house += 1;
        if crisis {
            let s = &mut self.st.states[id as usize];
            s.stability -= 0.22;
            s.legitimacy -= 0.25;
            self.crown(id, false, new_house, None);
            let ev = self.event(
                PKind::SuccessionCrisis,
                Scope::State,
                Some(id),
                None,
                None,
                None,
                vec![PCause::NoHeir],
            );
            self.event(
                PKind::HouseChange,
                Scope::State,
                Some(id),
                None,
                None,
                None,
                vec![PCause::Event(ev), PCause::Value(f64::from(new_house))],
            );
            if self.st.states[id as usize].stability < 0.32 && unit(ky, e, ch::REGIME) < 0.55 {
                let cur = self.st.states[id as usize].gov;
                let opts: Vec<Gov> = Gov::ALL
                    .iter()
                    .copied()
                    .filter(|g| *g != cur && (*g != Gov::Republic || self.cfg.tier.index() >= 2))
                    .collect();
                let g = opts[pick(ky, e, ch::REGIME_PICK, opts.len() as u64) as usize];
                let s = &mut self.st.states[id as usize];
                s.gov = g;
                s.laws.succession = g.succession();
                s.legitimacy = 0.45;
                self.event(
                    PKind::RegimeChange,
                    Scope::State,
                    Some(id),
                    None,
                    None,
                    None,
                    vec![PCause::Event(ev)],
                );
            }
        } else {
            // a regular non-hereditary choice: a new ruler from another family, without a crisis.
            self.st.states[id as usize].legitimacy += 0.02;
            self.crown(id, false, new_house, None);
            let nf = self.st.states[id as usize].ruler.fig;
            self.event(
                PKind::Succession,
                Scope::State,
                Some(id),
                None,
                None,
                None,
                vec![PCause::Heir(nf)],
            );
            self.event(
                PKind::HouseChange,
                Scope::State,
                Some(id),
                None,
                None,
                None,
                vec![PCause::Value(f64::from(new_house))],
            );
        }
    }

    pub(in super::super) fn purge_treaties(&mut self) {
        let y = self.st.year;
        let states = &self.st.states;
        self.st.treaties.retain(|t| {
            t.until.is_none_or(|u| u > y)
                && states[t.a as usize].alive
                && states[t.b as usize].alive
        });
    }

    pub(in super::super) fn truce(&mut self, a: u32, b: u32, k: u64) {
        let y = self.st.year;
        let len = 4 + pick(k, e_war(a, b), ch::TRUCE, 12) as i64;
        self.st.treaties.retain(|t| {
            !(t.kind == TreatyKind::Alliance && ((t.a == a && t.b == b) || (t.a == b && t.b == a)))
        });
        self.st.treaties.push(Treaty {
            kind: TreatyKind::Truce,
            a: a.min(b),
            b: a.max(b),
            since: y,
            until: Some(y + len),
        });
    }

    pub(in super::super) fn can_war(&self, a: u32, b: u32) -> bool {
        a != b
            && self.st.states[b as usize].alive
            && !self.at_war(a, b)
            && !self.has_treaty(a, b, TreatyKind::Alliance)
            && !self.has_treaty(a, b, TreatyKind::Truce)
            && !self.related(a, b)
    }

    pub(in super::super) fn declare(&mut self, a: u32, b: u32, decided: bool) {
        let y = self.st.year;
        self.st.wars.push(War {
            a,
            b,
            start: y,
            score: 0.0,
        });
        let c = if decided {
            vec![PCause::Decision]
        } else {
            vec![]
        };
        let ev = self.event(
            PKind::WarDeclared,
            Scope::State,
            Some(a),
            Some(b),
            None,
            None,
            c.clone(),
        );
        self.event(
            PKind::WarDeclared,
            Scope::State,
            Some(b),
            Some(a),
            None,
            None,
            c,
        );
        let share = 0.8 * self.tech().army;
        for s in [a, b] {
            self.event(
                PKind::Conscription,
                Scope::State,
                Some(s),
                None,
                None,
                None,
                vec![PCause::Event(ev), PCause::Value(share)],
            );
        }
    }

    pub(in super::super) fn diplomacy(&mut self, ky: u64, ds: &BTreeMap<u32, Vec<Decision>>) {
        self.purge_treaties();
        let y = self.st.year;
        for id in self.alive() {
            if !self.st.states[id as usize].alive {
                continue;
            }
            let e = e_state(id);
            // controller decisions first
            for d in ds.get(&id).into_iter().flatten() {
                match d {
                    Decision::DeclareWar { target }
                        if (*target as usize) < self.st.states.len()
                            && self.can_war(id, *target) =>
                    {
                        self.declare(id, *target, true)
                    }
                    Decision::OfferTreaty {
                        target,
                        kind,
                        years,
                    } if (*target as usize) < self.st.states.len()
                        && *kind != TreatyKind::Truce
                        && self.st.states[*target as usize].alive
                        && !self.at_war(id, *target)
                        && !self.has_treaty(id, *target, *kind)
                        && *target != id =>
                    {
                        self.st.treaties.push(Treaty {
                            kind: *kind,
                            a: id.min(*target),
                            b: id.max(*target),
                            since: y,
                            until: Some(y + i64::from((*years).max(1))),
                        });
                        let k = if *kind == TreatyKind::Alliance {
                            PKind::Alliance
                        } else {
                            PKind::TradeTreaty
                        };
                        self.event(
                            k,
                            Scope::State,
                            Some(id),
                            Some(*target),
                            None,
                            None,
                            vec![PCause::Decision],
                        );
                    }
                    _ => {}
                }
            }
            let nb = self.neighbours(id);
            if nb.is_empty() {
                continue;
            }
            let u = unit(ky, e, ch::DIPLO);
            let o = nb[pick(ky, e, ch::DIPLO_PICK, nb.len() as u64) as usize];
            if u < 0.03 && o > id && !self.at_war(id, o) {
                let (kind, pk, lo, span) = if u < 0.012 {
                    (TreatyKind::Alliance, PKind::Alliance, 8, 33)
                } else {
                    (TreatyKind::Trade, PKind::TradeTreaty, 10, 51)
                };
                if !self.has_treaty(id, o, kind) {
                    let len = lo + pick(ky, e, ch::DIPLO_LEN, span) as i64;
                    self.st.treaties.push(Treaty {
                        kind,
                        a: id,
                        b: o,
                        since: y,
                        until: Some(y + len),
                    });
                    self.event(pk, Scope::State, Some(id), Some(o), None, None, vec![]);
                }
            }
            let s = &self.st.states[id as usize];
            if self.wars_of(id) >= 2 || s.stability < 0.3 || unit(ky, e, ch::WAR) >= 0.028 {
                continue;
            }
            let target = if unit(ky, e, ch::WAR_WEAK) < 0.7 {
                nb.iter()
                    .copied()
                    .min_by(|a, b| {
                        self.st.states[*a as usize]
                            .army
                            .total_cmp(&self.st.states[*b as usize].army)
                            .then(a.cmp(b))
                    })
                    .unwrap_or(o)
            } else {
                nb[pick(ky, e, ch::WAR_PICK, nb.len() as u64) as usize]
            };
            if self.can_war(id, target)
                && self.st.states[id as usize].army >= 0.5 * self.st.states[target as usize].army
            {
                self.declare(id, target, false);
            }
        }
    }

    pub(in super::super) fn power(&self, s: u32) -> f64 {
        let x = &self.st.states[s as usize];
        x.army * (0.55 + x.stability) * if x.treasury > 0.0 { 1.15 } else { 0.8 }
    }

    /// Front: the loser's province adjacent to winner territory with the largest K (ties smaller id).
    pub(in super::super) fn front(&self, winner: u32, loser: u32) -> Option<u32> {
        let mut best: Option<u32> = None;
        for p in &self.st.states[loser as usize].provinces {
            if self.geo.padj[*p as usize]
                .iter()
                .any(|(q, _)| self.st.own[*q as usize] == Some(winner))
            {
                let better = match best {
                    None => true,
                    Some(b) => self.geo.provs[*p as usize].k > self.geo.provs[b as usize].k,
                };
                if better {
                    best = Some(*p);
                }
            }
        }
        best
    }

    pub(in super::super) fn war_ticks(&mut self, ky: u64, t: &Tech) {
        // Every war of the tick is visited once by key: a kill inside the loop may drop wars at any index
        // (the conquered state's other wars too), so positions are looked up again for each war.
        let keys: Vec<(u32, u32, Year)> =
            self.st.wars.iter().map(|w| (w.a, w.b, w.start)).collect();
        for (ka, kb, ks) in keys {
            let Some(i) = self
                .st
                .wars
                .iter()
                .position(|w| (w.a, w.b, w.start) == (ka, kb, ks))
            else {
                continue;
            };
            let War { a, b, start, .. } = self.st.wars[i].clone();
            let ew = e_war(a, b);
            if !self.st.states[a as usize].alive || !self.st.states[b as usize].alive {
                self.st.wars.remove(i);
                continue;
            }
            let (pa, pb) = (self.power(a), self.power(b));
            if pa + pb <= 0.0 {
                // s04 7.4: a war with zero total power ends with a peace event.
                self.st.wars.remove(i);
                self.truce(a, b, ky);
                self.event(
                    PKind::Peace,
                    Scope::State,
                    Some(a),
                    Some(b),
                    None,
                    None,
                    vec![PCause::Value(0.0)],
                );
                continue;
            }
            let lean = (pa - pb) / (pa + pb);
            self.st.wars[i].score += 0.34 * lean + 0.20 * normal(ky, ew, ch::SCORE);
            for (s, c) in [(a, ch::LOST_A), (b, ch::LOST_B)] {
                let x = &mut self.st.states[s as usize];
                let lost = x.army * (0.015 + 0.04 * unit(ky, ew, c));
                x.army -= lost;
                let f = if x.p > 0.0 {
                    (1.0 - 2.0 * lost / x.p).max(0.5)
                } else {
                    1.0
                };
                x.stability -= 0.004;
                x.treasury -= x.army * t.output * 0.25;
                self.scale_people(s, f);
            }
            let score = self.st.wars[i].score;
            let (winner, loser) = if score > 0.0 { (a, b) } else { (b, a) };
            let Some(front) = self.front(winner, loser) else {
                self.st.wars.remove(i);
                self.truce(a, b, ky);
                self.event(
                    PKind::Peace,
                    Scope::State,
                    Some(a),
                    Some(b),
                    None,
                    None,
                    vec![PCause::NoFront],
                );
                continue;
            };
            if unit(ky, ew, ch::SIEGE) < 0.30 {
                let months = 1 + pick(ky, ew, ch::SIEGE_M, 11) as i64;
                let main = self.geo.provs[front as usize].main;
                let share =
                    (months as f64 * (0.01 + 0.01 * unit(ky, ew, ch::SIEGE_D))).clamp(0.0, 0.25);
                let dead_t = self.st.t[main as usize] * share;
                self.st.t[main as usize] -= dead_t;
                let x = &mut self.st.states[loser as usize];
                x.p = (x.p - dead_t * math::exp(x.a)).max(0.0);
                self.event(
                    PKind::Siege,
                    Scope::Place,
                    Some(winner),
                    Some(loser),
                    Some(front),
                    Some(main),
                    vec![PCause::Value(months as f64), PCause::Value(dead_t)],
                );
            }
            if self.st.wars[i].score.abs() >= 1.0 {
                self.st.wars[i].score *= 0.25;
                self.take(winner, loser, front);
                if !self.st.states[loser as usize].alive {
                    // the war ended with the loser (kill removed it).
                    continue;
                }
            }
            let dur = self.st.year - start;
            let Some(i) = self
                .st
                .wars
                .iter()
                .position(|w| (w.a, w.b, w.start) == (ka, kb, ks))
            else {
                continue;
            };
            if dur >= 1 && unit(ky, ew, ch::END) < 0.10 + 0.012 * dur as f64 {
                self.st.wars.remove(i);
                self.truce(a, b, ky);
                let ev = self.event(
                    PKind::Peace,
                    Scope::State,
                    Some(winner),
                    Some(loser),
                    None,
                    None,
                    vec![],
                );
                let (lw, ll) = (
                    &self.st.states[winner as usize],
                    &self.st.states[loser as usize],
                );
                if ll.army < 0.35 * lw.army
                    && lw.overlord.is_none()
                    && ll.overlord.is_none()
                    && self.vassals(loser).is_empty()
                {
                    self.st.states[loser as usize].overlord = Some(winner);
                    self.event(
                        PKind::Vassalage,
                        Scope::State,
                        Some(loser),
                        Some(winner),
                        None,
                        None,
                        vec![PCause::Event(ev)],
                    );
                }
            }
        }
    }

    /// B.4 step 5: taking a province.
    pub(in super::super) fn take(&mut self, winner: u32, loser: u32, p: u32) {
        self.sync(winner);
        self.sync(loser);
        self.st.states[loser as usize].provinces.retain(|x| *x != p);
        let w = &mut self.st.states[winner as usize];
        w.provinces.push(p);
        w.provinces.sort_unstable();
        self.set_owner(p, Some(winner));
        self.sync(winner);
        self.sync(loser);
        let ev = self.event(
            PKind::ProvinceLost,
            Scope::Place,
            Some(loser),
            Some(winner),
            Some(p),
            Some(self.geo.provs[p as usize].main),
            vec![],
        );
        self.st.states[loser as usize].stability -= 0.05;
        self.st.states[winner as usize].legitimacy += 0.03;
        if self.st.states[loser as usize].provinces.is_empty() {
            self.kill(loser, DeathCause::Conquered, Some(winner));
            return;
        }
        let cap_prov = self.geo.sites[self.st.states[loser as usize].capital as usize].prov;
        if cap_prov == p {
            self.move_capital(loser);
            self.event(
                PKind::StateFell,
                Scope::State,
                Some(loser),
                Some(winner),
                Some(p),
                None,
                vec![PCause::Event(ev), PCause::CapitalLost],
            );
        }
        self.fix_exclaves(loser);
    }

    pub(in super::super) fn move_capital(&mut self, id: u32) {
        let best = self.best_k(&self.st.states[id as usize].provinces.clone());
        let main = self.geo.provs[best as usize].main;
        let y = self.st.year;
        let s = &mut self.st.states[id as usize];
        s.capital = main;
        s.cap_since = y;
        s.stability -= 0.20;
        s.legitimacy -= 0.15;
    }

    /// Components not connected to the capital province split off as new states ("secession").
    pub(in super::super) fn fix_exclaves(&mut self, id: u32) {
        let provs = self.st.states[id as usize].provinces.clone();
        if provs.is_empty() {
            return;
        }
        let cap_prov = self.geo.sites[self.st.states[id as usize].capital as usize].prov;
        for comp in self.components(&provs) {
            if !comp.contains(&cap_prov) {
                let nid = self.split(id, &comp);
                self.event(
                    PKind::Secession,
                    Scope::State,
                    Some(nid),
                    Some(id),
                    Some(comp[0]),
                    None,
                    vec![PCause::Exclave],
                );
            }
        }
    }

    /// Split 'part' off 'id' as a new state (capital = its largest-K province; stability 0.55; army and
    /// positive treasury divided by population share).
    pub(in super::super) fn split(&mut self, id: u32, part: &[u32]) -> u32 {
        self.sync(id);
        let p_before = self.st.states[id as usize].p;
        let cap = self.best_k(part);
        let nid = self.make_state(part, cap, Some(id), false);
        self.sync(id);
        let share = if p_before > 0.0 {
            self.st.states[nid as usize].p / p_before
        } else {
            0.0
        };
        let (army, tr) = (
            self.st.states[id as usize].army,
            self.st.states[id as usize].treasury.max(0.0),
        );
        {
            let s = &mut self.st.states[id as usize];
            s.army -= army * share;
            s.treasury -= tr * share;
        }
        let n = &mut self.st.states[nid as usize];
        n.army = army * share;
        n.treasury = tr * share;
        n.stability = 0.55;
        let y = self.st.year;
        n.cap_since = y;
        self.event(
            PKind::StateFounded,
            Scope::State,
            Some(nid),
            Some(id),
            Some(cap),
            None,
            vec![],
        );
        nid
    }

    /// Kill: alive = false, died, cause, P = army = a = 0; vassals freed; wars and treaties with it removed.
    pub(in super::super) fn kill(&mut self, id: u32, cause: DeathCause, by: Option<u32>) {
        let y = self.st.year;
        let provs = std::mem::take(&mut self.st.states[id as usize].provinces);
        for p in provs {
            if self.st.own[p as usize] == Some(id) {
                self.set_owner(p, None);
            }
        }
        let s = &mut self.st.states[id as usize];
        s.alive = false;
        s.died = Some(y);
        s.cause = Some(cause);
        s.p = 0.0;
        s.army = 0.0;
        s.a = 0.0;
        s.overlord = None;
        for v in self.st.states.iter_mut() {
            if v.overlord == Some(id) {
                v.overlord = None;
            }
        }
        self.st.wars.retain(|w| w.a != id && w.b != id);
        self.st.treaties.retain(|t| t.a != id && t.b != id);
        self.event(
            PKind::StateFell,
            Scope::State,
            Some(id),
            by,
            None,
            None,
            vec![],
        );
    }

    pub(in super::super) fn internal(&mut self, ky: u64) {
        for id in self.alive() {
            if !self.st.states[id as usize].alive {
                continue;
            }
            let e = e_state(id);
            let s = &self.st.states[id as usize];
            let st = s.stability;
            if s.provinces.len() < 2
                || st >= 0.28
                || unit(ky, e, ch::INTERNAL) >= 0.05 + 0.7 * (0.28 - st)
            {
                continue;
            }
            let cap_prov = self.geo.sites[s.capital as usize].prov;
            if st < 0.12 && s.provinces.len() >= 4 {
                let ev = self.event(
                    PKind::Collapse,
                    Scope::State,
                    Some(id),
                    None,
                    None,
                    None,
                    vec![PCause::Value(st)],
                );
                for round in 0..3u64 {
                    let pool: Vec<u32> = self.st.states[id as usize]
                        .provinces
                        .iter()
                        .copied()
                        .filter(|p| *p != cap_prov)
                        .collect();
                    if pool.is_empty() {
                        break;
                    }
                    let seed = self.best_k(&pool);
                    let comp = self
                        .components(&pool)
                        .into_iter()
                        .find(|c| c.contains(&seed))
                        .unwrap_or_else(|| vec![seed]);
                    let part = if unit(ky, e, ch::HALF + 100 * round) < 0.5 {
                        self.bfs_half(seed, &comp)
                    } else {
                        comp
                    };
                    let nid = self.split(id, &part);
                    self.event(
                        PKind::Secession,
                        Scope::State,
                        Some(nid),
                        Some(id),
                        Some(seed),
                        None,
                        vec![PCause::Event(ev)],
                    );
                }
                self.st.states[id as usize].stability = 0.42;
                self.fix_exclaves(id);
            } else {
                let s = &self.st.states[id as usize];
                let alien = |p: u32| {
                    u32::from(self.geo.provs[p as usize].lang != s.language)
                        + u32::from(self.geo.provs[p as usize].faith != s.faith)
                };
                let mut best: Option<(u32, f64, u32)> = None;
                for p in s.provinces.iter().copied().filter(|p| *p != cap_prov) {
                    let key = (alien(p), self.geo.provs[p as usize].k);
                    if best.is_none_or(|b| (key.0, key.1) > (b.0, b.1)) {
                        best = Some((key.0, key.1, p));
                    }
                }
                let Some((al, _, seed)) = best else { continue };
                let mut part = vec![seed];
                for (q, _) in &self.geo.padj[seed as usize] {
                    if part.len() >= 3 {
                        break;
                    }
                    if *q != cap_prov && self.st.own[*q as usize] == Some(id) && alien(*q) >= al {
                        part.push(*q);
                    }
                }
                let nid = self.split(id, &part);
                self.st.states[id as usize].stability += 0.14;
                self.event(
                    PKind::Secession,
                    Scope::State,
                    Some(nid),
                    Some(id),
                    Some(seed),
                    None,
                    vec![PCause::Value(f64::from(al))],
                );
                self.fix_exclaves(id);
            }
        }
        // unowned provinces
        for p in 0..self.geo.provs.len() as u32 {
            if self.st.own[p as usize].is_some() || self.geo.provs[p as usize].k <= 0.0 {
                continue;
            }
            let u = unit(ky, e_prov(p), ch::UNOWNED);
            if u < 0.002 {
                let id = self.make_state(&[p], p, None, true);
                self.event(
                    PKind::StateFounded,
                    Scope::State,
                    Some(id),
                    None,
                    Some(p),
                    None,
                    vec![PCause::Tribal],
                );
            } else if u < 0.012 {
                let owners: Vec<u32> = self.geo.padj[p as usize]
                    .iter()
                    .filter_map(|(q, _)| self.st.own[*q as usize])
                    .collect::<BTreeSet<u32>>()
                    .into_iter()
                    .collect();
                if owners.is_empty() {
                    continue;
                }
                let o = owners[pick(ky, e_prov(p), ch::ANNEX, owners.len() as u64) as usize];
                if self.st.states[o as usize].alive && self.st.states[o as usize].stability > 0.35 {
                    self.sync(o);
                    let s = &mut self.st.states[o as usize];
                    s.provinces.push(p);
                    s.provinces.sort_unstable();
                    self.set_owner(p, Some(o));
                    self.sync(o);
                    self.event(
                        PKind::Annexation,
                        Scope::Place,
                        Some(o),
                        None,
                        Some(p),
                        Some(self.geo.provs[p as usize].main),
                        vec![],
                    );
                }
            }
        }
        // unification
        let alive = self.alive();
        if !alive.is_empty() && unit(ky, E_WORLD, ch::UNIFY) < 0.20 {
            let a = alive[pick(ky, E_WORLD, ch::UNIFY_A, alive.len() as u64) as usize];
            let sa = &self.st.states[a as usize];
            let cands: Vec<u32> = self
                .neighbours(a)
                .into_iter()
                .filter(|c| {
                    let x = &self.st.states[*c as usize];
                    x.language == sa.language
                        && !self.at_war(a, *c)
                        && x.p < 0.5 * sa.p
                        && x.stability < 0.55
                })
                .collect();
            if !cands.is_empty() && sa.stability > 0.45 {
                let c = cands[pick(ky, E_WORLD, ch::UNIFY_C, cands.len() as u64) as usize];
                self.absorb(a, c);
            }
        }
    }
}
