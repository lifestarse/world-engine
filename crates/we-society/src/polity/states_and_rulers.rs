//! State queries and checks, founding of states, rulers, heirs and factions, and the yearly step with decisions and state accounts.

use super::*;

impl PolitySim {
    // ------------------------------------------------------------ helpers

    pub(super) fn gc_km(&self, a: usize, b: usize) -> f64 {
        let (x, y) = (self.cfg.pos[a], self.cfg.pos[b]);
        let d = (x[0] * y[0] + x[1] * y[1] + x[2] * y[2]).clamp(-1.0, 1.0);
        math::acos(d) * self.cfg.radius_km
    }

    pub(super) fn best_k(&self, provs: &[u32]) -> u32 {
        let mut best = provs[0];
        for p in provs {
            if self.geo.provs[*p as usize].k > self.geo.provs[best as usize].k || (self.geo.provs[*p as usize].k == self.geo.provs[best as usize].k && *p < best) {
                best = *p;
            }
        }
        best
    }

    /// Connected components of a province set over padj, each sorted, in order of their smallest id.
    pub fn components(&self, set: &[u32]) -> Vec<Vec<u32>> {
        let inset: BTreeSet<u32> = set.iter().copied().collect();
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for s in &inset {
            if seen.contains(s) {
                continue;
            }
            let mut comp = vec![];
            let mut q = VecDeque::from([*s]);
            seen.insert(*s);
            while let Some(x) = q.pop_front() {
                comp.push(x);
                for (y, _) in &self.geo.padj[x as usize] {
                    if inset.contains(y) && seen.insert(*y) {
                        q.push_back(*y);
                    }
                }
            }
            comp.sort_unstable();
            out.push(comp);
        }
        out
    }

    pub fn alive(&self) -> Vec<u32> {
        self.st.states.iter().filter(|s| s.alive).map(|s| s.id).collect()
    }

    pub fn state(&self, id: u32) -> Option<&PState> {
        self.st.states.get(id as usize)
    }

    pub fn owner(&self, p: u32) -> Option<u32> {
        self.st.own.get(p as usize).copied().flatten()
    }

    pub fn year(&self) -> Year {
        self.st.year
    }

    /// Alive states that border 'id' (sorted).
    pub fn neighbours(&self, id: u32) -> Vec<u32> {
        let mut out = BTreeSet::new();
        for p in &self.st.states[id as usize].provinces {
            for (q, _) in &self.geo.padj[*p as usize] {
                if let Some(o) = self.st.own[*q as usize] {
                    if o != id && self.st.states[o as usize].alive {
                        out.insert(o);
                    }
                }
            }
        }
        out.into_iter().collect()
    }

    pub fn at_war(&self, a: u32, b: u32) -> bool {
        self.st.wars.iter().any(|w| (w.a == a && w.b == b) || (w.a == b && w.b == a))
    }

    pub fn wars_of(&self, a: u32) -> usize {
        self.st.wars.iter().filter(|w| w.a == a || w.b == a).count()
    }

    pub fn has_treaty(&self, a: u32, b: u32, kind: TreatyKind) -> bool {
        self.st.treaties.iter().any(|t| t.kind == kind && ((t.a == a && t.b == b) || (t.a == b && t.b == a)))
    }

    pub fn vassals(&self, id: u32) -> Vec<u32> {
        self.st.states.iter().filter(|s| s.alive && s.overlord == Some(id)).map(|s| s.id).collect()
    }

    pub(super) fn related(&self, a: u32, b: u32) -> bool {
        self.st.states[a as usize].overlord == Some(b) || self.st.states[b as usize].overlord == Some(a)
    }

    /// Exact settlement population pop(i) = round(T[i] exp(a_owner)) (B.3).
    pub fn pop(&self, i: usize) -> u64 {
        let a = self.settlement_owner(i).map_or(0.0, |s| self.st.states[s as usize].a);
        math::round_half_even(self.st.t[i] * math::exp(a)).max(0.0) as u64
    }

    pub fn settlement_owner(&self, i: usize) -> Option<u32> {
        self.st.own[self.geo.sites[i].prov as usize]
    }

    /// (urban, rural) of a settlement (B.3): capitals ramp to clamp(2.2 f + 0.05, 0, 0.85) over 20 years.
    pub fn urban_rural(&self, i: usize) -> (u64, u64) {
        let pop = self.pop(i);
        let mut f = self.geo.sites[i].uf;
        if let Some(o) = self.settlement_owner(i) {
            let s = &self.st.states[o as usize];
            if s.capital as usize == i {
                let ramp = ((self.st.year - s.cap_since) as f64 / CAPITAL_RAMP_YEARS as f64).clamp(0.0, 1.0);
                f += ((2.2 * f + 0.05).clamp(0.0, 0.85) - f) * ramp;
            }
        }
        let urban = pop.min(math::round_half_even((pop as f64 * f).min(self.tech().max_city as f64)) as u64);
        (urban, pop - urban)
    }

    pub fn world_population(&self) -> u64 {
        (0..self.geo.sites.len()).map(|i| self.pop(i)).sum()
    }

    pub(super) fn settlements_of(&self, provs: &[u32]) -> Vec<u32> {
        let mut v: Vec<u32> = provs.iter().flat_map(|p| self.geo.provs[*p as usize].sites.iter().copied()).collect();
        v.sort_unstable();
        v
    }

    pub(super) fn event(&mut self, kind: PKind, scope: Scope, state: Option<u32>, other: Option<u32>, prov: Option<u32>, settlement: Option<u32>, causes: Vec<PCause>) -> u32 {
        let id = self.log.events.len() as u32;
        // A whole number of time ticks, so that `t()` stays inside its year.
        let ticks = crate::world::TICKS as u64;
        let frac = (mix(self.year_key(), e_event(id), ch::DAY) % ticks) as f64 / ticks as f64;
        self.log.events.push(PEvent { id, year: self.st.year, frac, kind, scope, state, other, prov, settlement, causes });
        id
    }

    pub(super) fn set_owner(&mut self, p: u32, o: Option<u32>) {
        self.st.own[p as usize] = o;
        let y = self.st.year;
        self.log.own_log[p as usize].push((y, o));
    }

    /// T *= exp(a), a = 0, P = sum T (B.4 step 7; also before every transfer).
    pub(super) fn sync(&mut self, id: u32) {
        let s = &self.st.states[id as usize];
        let ea = math::exp(s.a);
        let sites = self.settlements_of(&s.provinces);
        for i in &sites {
            self.st.t[*i as usize] *= ea;
        }
        let p = math::sum_neumaier(sites.iter().map(|i| self.st.t[*i as usize]));
        let k = math::sum_neumaier(self.st.states[id as usize].provinces.iter().map(|q| self.geo.provs[*q as usize].k));
        let s = &mut self.st.states[id as usize];
        s.a = 0.0;
        s.p = p;
        s.k = k;
    }

    pub(super) fn scale_people(&mut self, id: u32, f: f64) {
        let f = f.max(1e-9);
        let s = &mut self.st.states[id as usize];
        s.a += math::ln(f);
        s.p *= f;
    }

    // ------------------------------------------------------------ states and rulers

    /// make_state (B.4): a new state on 'provs' with capital province 'cap'.
    pub(super) fn make_state(&mut self, provs: &[u32], cap: u32, parent: Option<u32>, founder: bool) -> u32 {
        let id = self.st.states.len() as u32;
        let kf = self.key(("state", id));
        let u = |c: u64| unit(kf, 0, c);
        let tk = self.cfg.tier.index() as f64;
        let w = [if tk <= 1.0 { 2.5 } else { 0.3 }, 3.0, 0.8, 0.5 + 0.3 * tk, 0.1 + 0.3 * tk, 0.25, 0.5];
        let gov = Gov::ALL[weighted(&w, u(1))];
        let conscription = if tk < 3.0 { Conscription::Levy } else { [Conscription::Levy, Conscription::Feudal, Conscription::Standing][pick(kf, 0, 2, 3) as usize] };
        let code = if tk < 2.0 { LawCode::Custom } else { [LawCode::Custom, LawCode::Written, LawCode::Codified][pick(kf, 0, 3, 3) as usize] };
        let land = if tk < 1.0 { LandLaw::Communal } else { [LandLaw::Communal, LandLaw::Feudal, LandLaw::Private][pick(kf, 0, 4, 3) as usize] };
        let t = self.tech();
        let mut raw: Vec<f64> = (0..6).map(|i| u(10 + i) + 0.2).collect();
        let tot: f64 = raw.iter().sum();
        raw.iter_mut().for_each(|x| *x /= tot);
        let factions = FactionKind::ALL.iter().enumerate().map(|(i, k)| Faction { kind: *k, power: raw[i], loyalty: math::round_to(0.35 + 0.45 * u(20 + i as u64), 3) }).collect();
        let main = self.geo.provs[cap as usize].main;
        let house = self.st.next_house;
        self.st.next_house += 1;
        let mut provinces = provs.to_vec();
        provinces.sort_unstable();
        provinces.dedup();
        let year = self.st.year;
        self.st.states.push(PState {
            id,
            capital: main,
            provinces: provinces.clone(),
            gov,
            laws: Laws { succession: gov.succession(), conscription, code, land },
            tax: math::round_to(t.tax_cap * (0.45 + 0.4 * u(5)), 4),
            treasury: 0.0,
            army: 0.0,
            stability: 0.45 + 0.3 * u(6),
            legitimacy: 0.5 + 0.3 * u(7),
            food: 4.0 + 3.0 * u(8),
            language: self.geo.provs[cap as usize].lang,
            faith: self.geo.provs[cap as usize].faith,
            factions,
            ruler: Ruler { fig: 0, seq: 0, since: year, heirs: vec![] },
            house,
            overlord: None,
            founded: year,
            died: None,
            cause: None,
            parent,
            alive: true,
            p: 0.0,
            k: 0.0,
            a: 0.0,
            last_tax: 0.0,
            cap_since: year,
            famine: 0,
            harvest: 1.0,
        });
        for p in &provinces {
            let old = self.st.own[*p as usize];
            if let Some(o) = old {
                if o != id {
                    self.st.states[o as usize].provinces.retain(|x| x != p);
                }
            }
            self.set_owner(*p, Some(id));
        }
        self.sync(id);
        let s = &mut self.st.states[id as usize];
        s.army = s.p * t.army * 0.7;
        s.treasury = s.p * t.output * s.tax * 0.25;
        self.crown(id, founder, house, None);
        id
    }

    pub(super) fn new_figure(&mut self, state: u32, house: u32, parent: Option<u32>, birth: Year, death: Year) -> u32 {
        let id = self.st.figures.len() as u32;
        let sex = if unit(self.key(("figure", id)), 0, 0) < 0.5 { Sex::Male } else { Sex::Female };
        self.st.figures.push(Figure { id, state, house, parent, sex, birth, death });
        id
    }

    /// Children of a ruler as heirs (B.4 Ruler: count from HEIR_COUNTS, birth after maturity, pre-drawn death).
    pub(super) fn draw_heirs(&mut self, state: u32, ruler: u32) -> Vec<u32> {
        let (house, rb) = (self.st.figures[ruler as usize].house, self.st.figures[ruler as usize].birth);
        let k = self.key(("heirs", ruler));
        let n = HEIR_COUNTS[pick(k, 0, 0, HEIR_COUNTS.len() as u64) as usize];
        let (life, mat) = (self.cfg.lifespan_y, self.cfg.maturity_y);
        (0..n)
            .map(|j| {
                let birth = rb + (mat * (1.0 + 0.8 * unit(k, u64::from(j), 1))) as i64 + i64::from(j);
                let death = birth + ((life * (0.55 + 0.6 * unit(k, u64::from(j), 2))) as i64).max(1);
                self.new_figure(state, house, Some(ruler), birth, death)
            })
            .collect()
    }

    /// Put a ruler on the throne: 'heir' (an existing figure) or a new random ruler of 'house'.
    pub(super) fn crown(&mut self, state: u32, founder: bool, house: u32, heir: Option<u32>) {
        let year = self.st.year;
        let seq = if self.st.states[state as usize].ruler.fig == 0 && self.st.states[state as usize].ruler.seq == 0 && self.st.states[state as usize].ruler.heirs.is_empty() && founder { 0 } else { self.st.states[state as usize].ruler.seq + 1 };
        let fig = match heir {
            Some(f) => f,
            None => {
                let k = self.key(("ruler", state, seq));
                let (life, mat) = (self.cfg.lifespan_y, self.cfg.maturity_y);
                let age = mat + unit(k, 0, 0) * life * if founder { 0.45 } else { 0.35 };
                let birth = year - age as i64;
                let death = (year + 1).max(birth + (life * (0.55 + 0.6 * unit(k, 0, 1))) as i64);
                self.new_figure(state, house, None, birth, death)
            }
        };
        self.st.figures[fig as usize].state = state;
        // Every ruler has children (the kin graph needs them); only hereditary laws let them succeed.
        let heirs = self.draw_heirs(state, fig);
        let s = &mut self.st.states[state as usize];
        s.ruler = Ruler { fig, seq, since: year, heirs };
        s.house = house;
    }

    pub(super) fn alive_fig(&self, f: u32) -> bool {
        let x = &self.st.figures[f as usize];
        x.birth + self.cfg.maturity_y as i64 <= self.st.year && self.st.year < x.death
    }

    /// Skill of a figure in 0.25..0.95 (B.5 figure card; fixed per figure).
    pub fn skill(&self, f: u32) -> f64 {
        0.25 + 0.7 * unit(self.key(("card", f)), 0, 3)
    }

    // ------------------------------------------------------------ the year

    /// One year (B.4 steps 1-7).
    pub fn step(&mut self) {
        let ky = self.year_key();
        let t = *self.tech();
        let growth0 = 0.018 * (25.0 / self.cfg.maturity_y).clamp(0.2, 1.4);
        let climate = 0.035 * normal(ky, E_WORLD, ch::CLIMATE);
        let decisions = std::mem::take(&mut self.st.decisions);
        self.apply_internal_decisions(&decisions);
        // 2. accounting
        for id in self.alive() {
            self.account(id, ky, &t, growth0, climate);
        }
        // 3. diplomacy
        self.diplomacy(ky, &decisions);
        // 4-5. wars
        self.war_ticks(ky, &t);
        // 6. internal
        self.internal(ky);
        // [NEW] s04 8.6: grain trade over the road graph.
        self.trade(&t);
        // 7.
        for s in self.st.states.iter_mut().filter(|s| s.alive) {
            s.stability = clamp01(s.stability);
            s.legitimacy = clamp01(s.legitimacy);
        }
        self.st.year += 1;
        if self.st.year.rem_euclid(SYNC_YEARS) == 0 {
            self.sync_all(growth0);
        }
        if self.st.year.rem_euclid(FACTION_YEARS) == 0 {
            self.faction_drift();
        }
    }

    pub fn run_to(&mut self, year: Year) {
        while self.st.year < year {
            self.step();
        }
    }

    /// Queue a decision for a state; applied at the next 'step'.
    pub fn inject(&mut self, state: u32, d: Decision) {
        self.st.decisions.entry(state).or_default().push(d);
    }

    pub(super) fn apply_internal_decisions(&mut self, ds: &BTreeMap<u32, Vec<Decision>>) {
        let cap = self.tech().tax_cap;
        for (s, list) in ds {
            if !self.state(*s).is_some_and(|x| x.alive) {
                continue;
            }
            for d in list {
                match d {
                    Decision::SetTax { rate } if rate.is_finite() => {
                        self.st.states[*s as usize].tax = rate.clamp(0.0, cap);
                        self.event(PKind::TaxChange, Scope::State, Some(*s), None, None, None, vec![PCause::Decision, PCause::Value(*rate)]);
                    }
                    Decision::NameHeir { figure } => {
                        let heirs = &mut self.st.states[*s as usize].ruler.heirs;
                        if let Some(pos) = heirs.iter().position(|h| h == figure) {
                            let h = heirs.remove(pos);
                            heirs.insert(0, h);
                            self.event(PKind::HeirNamed, Scope::State, Some(*s), None, None, None, vec![PCause::Heir(*figure)]);
                        }
                    }
                    Decision::MakePeace { target } => {
                        if let Some(i) = self.st.wars.iter().position(|w| (w.a == *s && w.b == *target) || (w.b == *s && w.a == *target)) {
                            let w = self.st.wars.remove(i);
                            self.truce(w.a, w.b, self.key(("decided-peace", *s, *target)));
                            self.event(PKind::Peace, Scope::State, Some(w.a), Some(w.b), None, None, vec![PCause::Decision]);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    pub(super) fn account(&mut self, id: u32, ky: u64, t: &Tech, growth0: f64, climate: f64) {
        let e = e_state(id);
        let (p0, k) = (self.st.states[id as usize].p, self.st.states[id as usize].k);
        let at_war = self.wars_of(id) > 0;
        if p0 > 0.0 && k > 0.0 {
            let harvest = (1.0 + climate + 0.11 * normal(ky, e, ch::HARVEST)).clamp(0.45, 1.4);
            let ratio = p0 / k;
            let ration = (harvest / math::sqrt(ratio.max(0.05))).min(1.25);
            let s = &mut self.st.states[id as usize];
            s.harvest = harvest;
            s.food = (s.food + 6.0 * (ration - 1.0)).clamp(0.0, 9.0);
            let mut g = growth0 * (1.0 - ratio) + if s.food > 3.0 { 0.002 } else { -0.004 };
            if s.food <= 0.0 && harvest < 0.9 {
                let loss = (0.03 + (0.9 - harvest) * 0.45).clamp(0.02, 0.22);
                g -= loss;
                s.stability -= 0.10;
                s.legitimacy -= 0.04;
                s.famine += 1;
                let worst = self.worst_main(id);
                self.event(PKind::Famine, Scope::Place, Some(id), None, Some(self.geo.sites[worst as usize].prov), Some(worst), vec![PCause::Value(loss)]);
            }
            let pe = 0.004 + 0.012 * math::powi(ratio.min(1.2), 3);
            if unit(ky, e, ch::EPI) < pe {
                let z = normal(ky, e, ch::EPI_SHARE);
                let share = math::exp(math::ln(0.05) + 0.7 * z).clamp(0.01, 0.35);
                g -= share;
                self.st.states[id as usize].stability -= 0.06;
                let cap = self.st.states[id as usize].capital;
                let ev = self.event(PKind::Epidemic, Scope::Place, Some(id), None, Some(self.geo.sites[cap as usize].prov), Some(cap), vec![PCause::Value(share)]);
                for o in self.neighbours(id) {
                    if unit(ky, e_war(id, o), ch::EPI_NB) < 0.3 && self.st.states[o as usize].p > 0.0 {
                        self.scale_people(o, 1.0 - 0.6 * share);
                        self.st.states[o as usize].stability -= 0.03;
                        let oc = self.st.states[o as usize].capital;
                        self.event(PKind::Epidemic, Scope::Place, Some(o), Some(id), Some(self.geo.sites[oc as usize].prov), Some(oc), vec![PCause::Event(ev), PCause::Value(0.6 * share)]);
                    }
                }
            }
            let f = (1.0 + g).max(0.2);
            self.scale_people(id, f);
            // economy
            let s = &self.st.states[id as usize];
            let income = s.p * t.output * s.tax;
            let upkeep = s.army * t.output * 1.1 + 0.25 * income;
            let over = s.overlord.filter(|o| self.st.states[*o as usize].alive);
            let tribute = if over.is_some() { 0.1 * income } else { 0.0 };
            if let Some(o) = over {
                self.st.states[o as usize].treasury += tribute;
            }
            let s = &mut self.st.states[id as usize];
            if over.is_none() {
                s.overlord = None;
            }
            s.treasury += income - upkeep - tribute;
            s.last_tax = income;
            if income > 0.0 && s.treasury > TREASURY_YEARS * income {
                s.treasury = TREASURY_YEARS * income;
                s.stability += 0.005;
            }
            s.army += 0.25 * (s.p * t.army * if at_war { 1.8 } else { 1.0 } - s.army);
            s.army = s.army.max(0.0);
            if s.treasury < 0.0 {
                s.army *= 0.97;
                s.stability -= 0.012;
                if s.tax < t.tax_cap && unit(ky, e, ch::TAX) < 0.18 {
                    s.tax = (s.tax * 1.15).min(t.tax_cap);
                    s.stability -= 0.03;
                    let v = s.tax;
                    self.event(PKind::TaxChange, Scope::State, Some(id), None, None, None, vec![PCause::Value(v)]);
                }
            } else if s.treasury > 4.0 * income && s.tax > 0.3 * t.tax_cap && unit(ky, e, ch::TAX_DOWN) < 0.06 {
                s.tax *= 0.9;
                s.stability += 0.02;
            }
            let s = &mut self.st.states[id as usize];
            let over = (s.tax / t.tax_cap - 0.75).max(0.0);
            let mut target = 0.40 + 0.35 * s.legitimacy - 0.25 * over - if at_war { 0.05 } else { 0.0 } - 0.012 * (s.provinces.len() as f64 - 8.0).max(0.0);
            // [NEW] factions: a powerful disloyal faction drags the target.
            target -= s.factions.iter().map(|f| f.power * (0.5 - f.loyalty).max(0.0)).sum::<f64>() * 0.2;
            s.stability = clamp01(s.stability + 0.10 * (target - s.stability));
            s.legitimacy += 0.02 * (0.6 - s.legitimacy);
        }
        self.ruler_tick(id, ky);
        let s = &self.st.states[id as usize];
        let row = LedgerRow { p0, p1: s.p, tax: s.last_tax, army: s.army, food: s.food };
        let y = self.st.year;
        self.log.ledger.entry(id).or_insert((y, vec![])).1.push(row);
    }

    pub(super) fn worst_main(&self, id: u32) -> u32 {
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

    pub(super) fn ruler_tick(&mut self, id: u32, ky: u64) {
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
        let eligible: Vec<u32> = s.ruler.heirs.iter().copied().filter(|h| self.alive_fig(*h)).collect();
        let law = s.laws.succession;
        // [NEW] succession laws act (s04 8.3): hereditary laws walk the heirs; the others choose outside the
        // house, with a contested-choice risk.
        let u = unit(ky, e, ch::SUCC);
        let (heir, crisis) = match law {
            Succession::Primogeniture => (eligible.first().copied(), eligible.is_empty()),
            Succession::Tanistry => (eligible.iter().copied().max_by(|a, b| self.skill(*a).total_cmp(&self.skill(*b)).then(b.cmp(a))), eligible.is_empty()),
            Succession::Appointed => (None, u < 0.08),
            Succession::Council | Succession::Election => {
                if !eligible.is_empty() && u < 0.3 {
                    (Some(eligible[pick(ky, e, ch::SUCC_PICK, eligible.len() as u64) as usize]), false)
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
            self.event(PKind::Succession, Scope::State, Some(id), None, None, None, vec![PCause::Heir(h)]);
            return;
        }
        let new_house = self.st.next_house;
        self.st.next_house += 1;
        if crisis {
            let s = &mut self.st.states[id as usize];
            s.stability -= 0.22;
            s.legitimacy -= 0.25;
            self.crown(id, false, new_house, None);
            let ev = self.event(PKind::SuccessionCrisis, Scope::State, Some(id), None, None, None, vec![PCause::NoHeir]);
            self.event(PKind::HouseChange, Scope::State, Some(id), None, None, None, vec![PCause::Event(ev), PCause::Value(f64::from(new_house))]);
            if self.st.states[id as usize].stability < 0.32 && unit(ky, e, ch::REGIME) < 0.55 {
                let cur = self.st.states[id as usize].gov;
                let opts: Vec<Gov> = Gov::ALL.iter().copied().filter(|g| *g != cur && (*g != Gov::Republic || self.cfg.tier.index() >= 2)).collect();
                let g = opts[pick(ky, e, ch::REGIME_PICK, opts.len() as u64) as usize];
                let s = &mut self.st.states[id as usize];
                s.gov = g;
                s.laws.succession = g.succession();
                s.legitimacy = 0.45;
                self.event(PKind::RegimeChange, Scope::State, Some(id), None, None, None, vec![PCause::Event(ev)]);
            }
        } else {
            // a regular non-hereditary choice: a new ruler from another family, without a crisis.
            self.st.states[id as usize].legitimacy += 0.02;
            self.crown(id, false, new_house, None);
            let nf = self.st.states[id as usize].ruler.fig;
            self.event(PKind::Succession, Scope::State, Some(id), None, None, None, vec![PCause::Heir(nf)]);
            self.event(PKind::HouseChange, Scope::State, Some(id), None, None, None, vec![PCause::Value(f64::from(new_house))]);
        }
    }

    pub(super) fn faction_drift(&mut self) {
        let y = self.st.year;
        for id in self.alive() {
            let k = self.key(("fac", id, y));
            let s = &mut self.st.states[id as usize];
            let st = s.stability;
            for (i, f) in s.factions.iter_mut().enumerate() {
                f.loyalty = clamp01(f.loyalty + 0.1 * (st - 0.5) + 0.04 * normal(k, i as u64, ch::FACTION));
            }
        }
    }

    // ------------------------------------------------------------ kin

    /// The dynasty of a state as a kin graph (s04 8.3 \[NEW\]): every figure that ever ruled or was an heir
    /// of it, with parent edges; person ids are figure ids.
    pub fn dynasty(&self, state: u32) -> KinGraph {
        let mut f = Family::default();
        for x in self.st.figures.iter().filter(|x| x.state == state) {
            f.people.insert(PersonId(u64::from(x.id)), KinNode { sex: Some(x.sex), virtual_: false });
            if let Some(p) = x.parent {
                f.parent.push((PersonId(u64::from(p)), PersonId(u64::from(x.id))));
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
                        v.push(format!("province {p} of state {} is owned by {:?}", s.id, self.st.own[*p as usize]));
                    }
                }
                if !s.provinces.contains(&self.geo.sites[s.capital as usize].prov) {
                    v.push(format!("capital of state {} is outside it", s.id));
                }
                if !(0.0..=1.0).contains(&s.stability) || s.p < 0.0 || s.army < 0.0 || !s.p.is_finite() {
                    v.push(format!("state {} out of range: stability {} people {} army {}", s.id, s.stability, s.p, s.army));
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

/// Index drawn from weights with one uniform.
pub(super) fn weighted(w: &[f64], u: f64) -> usize {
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
