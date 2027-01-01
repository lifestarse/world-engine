//! State queries and checks, founding of states, rulers, heirs and factions, and the yearly step with decisions and state accounts.

use super::*;
use crate::hist::par::FREE_LAND;
use crate::people;
use crate::plague::{self, Dead, Plague, OUTBREAK};
use crate::power::{self, feed_year, rules, Realm, FULL_MEALS};
pub(super) use crate::power::{BARNS, YEAR_MONTHS};
use std::cell::RefCell;

/// Stability of a state whose seat broke down, while 'internal' runs: 0.05 + 0.7 (0.28 - this) is above 1.
const BROKEN: f64 = -1.1;

/// A state at its birth: its form, laws, factions, and its tax, stability, legitimacy and months of food.
type Newborn = (Gov, Laws, Vec<Faction>, [f64; 4]);

/// \[NEW\] A year of a state between its harvest and its table: what a head wins of its need in a common year, the harvest
/// factor of all causes and of the weather alone, and the part of the people the robbers left.
#[derive(Copy, Clone, Debug)]
pub(super) struct StateYear {
    pub usual: f64,
    pub harvest: f64,
    pub weather: f64,
    pub spared: f64,
}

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
            if self.geo.provs[*p as usize].k > self.geo.provs[best as usize].k
                || (self.geo.provs[*p as usize].k == self.geo.provs[best as usize].k && *p < best)
            {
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
        self.st
            .states
            .iter()
            .filter(|s| s.alive)
            .map(|s| s.id)
            .collect()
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
        self.st
            .wars
            .iter()
            .any(|w| (w.a == a && w.b == b) || (w.a == b && w.b == a))
    }

    pub fn wars_of(&self, a: u32) -> usize {
        self.st.wars.iter().filter(|w| w.a == a || w.b == a).count()
    }

    pub fn has_treaty(&self, a: u32, b: u32, kind: TreatyKind) -> bool {
        self.st
            .treaties
            .iter()
            .any(|t| t.kind == kind && ((t.a == a && t.b == b) || (t.a == b && t.b == a)))
    }

    pub fn vassals(&self, id: u32) -> Vec<u32> {
        self.st
            .states
            .iter()
            .filter(|s| s.alive && s.overlord == Some(id))
            .map(|s| s.id)
            .collect()
    }

    pub(super) fn related(&self, a: u32, b: u32) -> bool {
        self.st.states[a as usize].overlord == Some(b)
            || self.st.states[b as usize].overlord == Some(a)
    }

    /// Exact settlement population pop(i) = round(T[i] exp(a_owner)) (B.3).
    pub fn pop(&self, i: usize) -> u64 {
        let a = self
            .settlement_owner(i)
            .map_or(0.0, |s| self.st.states[s as usize].a);
        math::round_half_even(self.st.t[i] * math::exp(a)).max(0.0) as u64
    }

    pub fn settlement_owner(&self, i: usize) -> Option<u32> {
        self.st.own[self.geo.sites[i].prov as usize]
    }

    /// (urban, rural) of a settlement (B.3): capitals ramp to clamp(2.2 f + 0.05, 0, 0.85) over 20 years.
    pub fn urban_rural(&self, i: usize) -> (u64, u64) {
        let pop = self.pop(i);
        let seat = self.settlement_owner(i).and_then(|o| {
            let s = &self.st.states[o as usize];
            let grown = (self.st.year - s.cap_since) as f64 / CAPITAL_RAMP_YEARS as f64;
            (s.capital as usize == i).then(|| (grown, self.bread_of_seat(o, pop as f64)))
        });
        let urban = self.geo.townspeople(i, pop, seat, self.tech().max_city);
        (urban, pop - urban)
    }

    pub fn world_population(&self) -> u64 {
        (0..self.geo.sites.len()).map(|i| self.pop(i)).sum()
    }

    pub(super) fn settlements_of(&self, provs: &[u32]) -> Vec<u32> {
        let mut v: Vec<u32> = provs
            .iter()
            .flat_map(|p| self.geo.provs[*p as usize].sites.iter().copied())
            .collect();
        v.sort_unstable();
        v
    }

    pub(super) fn event(
        &mut self,
        kind: PKind,
        scope: Scope,
        state: Option<u32>,
        other: Option<u32>,
        prov: Option<u32>,
        settlement: Option<u32>,
        causes: Vec<PCause>,
    ) -> u32 {
        let id = self.log.events.len() as u32;
        // A whole number of time ticks, so that `t()` stays inside its year.
        let ticks = crate::world::TICKS as u64;
        let frac = (mix(self.year_key(), e_event(id), ch::DAY) % ticks) as f64 / ticks as f64;
        self.log.events.push(PEvent {
            id,
            year: self.st.year,
            frac,
            kind,
            scope,
            state,
            other,
            prov,
            settlement,
            causes,
        });
        id
    }

    pub(super) fn set_owner(&mut self, p: u32, o: Option<u32>) {
        self.st.own[p as usize] = o;
        // Nobody holds a place in his own land or in one that is nobody's.
        self.let_go(|_, x| x.land != p || o.is_some_and(|o| o != x.by));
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
        let k = math::sum_neumaier(
            self.st.states[id as usize]
                .provinces
                .iter()
                .map(|q| self.keeps(*q as usize)),
        );
        let s = &mut self.st.states[id as usize];
        s.a = 0.0;
        s.p = p;
        s.k = k;
        self.sum_up(id);
    }

    pub(super) fn scale_people(&mut self, id: u32, f: f64) {
        let f = f.max(1e-9);
        let s = &mut self.st.states[id as usize];
        s.a += math::ln(f);
        s.p *= f;
    }

    /// \[NEW\] The tier of the running year.
    pub fn tier_now(&self) -> TechTier {
        let past = self.cfg.later.iter().rev().find(|x| x.0 <= self.st.year);
        past.map_or(self.cfg.tier, |x| x.1)
    }

    /// \[NEW\] What the land of a province keeps now against what it kept by the ways of the tier of the map.
    pub(super) fn lift(&self, p: usize) -> f64 {
        let (now, then) = (self.tier_now().index(), self.cfg.tier.index());
        let keeps = &self.geo.provs[p].keeps;
        if now == then || !(keeps[then] > 0.0) {
            self.cfg.machines_keep
        } else {
            keeps[now] / keeps[then]
        }
    }

    /// \[NEW\] People the land of a province keeps in number now.
    pub(super) fn keeps(&self, p: usize) -> f64 {
        self.geo.provs[p].k * self.lift(p)
    }

    /// \[NEW\] People that live on so much land in number: disorder leaves part of it untilled, as in the history (`hist::f0`).
    pub(super) fn lives_on(&self, keeps: f64) -> f64 {
        keeps * crate::hist::f0(self.tier_now().index())
    }

    /// \[NEW\] What a head of the provinces wins of its need where land is free.
    pub(super) fn most(&self, provs: &[u32]) -> f64 {
        let tier = self.tier_now().index();
        let (mut all, mut k) = (0.0, 0.0);
        for p in provs {
            let here = self.keeps(*p as usize).max(0.0);
            all += here * self.geo.provs[*p as usize].most[tier];
            k += here;
        }
        if k > 0.0 {
            all / k
        } else {
            0.0
        }
    }

    // ------------------------------------------------------------ states and rulers

    /// The form, the laws, the factions and the accounts of a new state before anybody has read them off its lands
    /// (`count_in`, `sum_up`, `name_rule`).
    fn unnamed(&self) -> Newborn {
        let gov = Gov::Chiefdom;
        let laws = Laws {
            succession: gov.succession(),
            conscription: Conscription::Levy,
            code: LawCode::Custom,
            land: LandLaw::Communal,
        };
        let none = |kind: &FactionKind| Faction {
            kind: *kind,
            power: 0.0,
            loyalty: 0.0,
        };
        let factions = FactionKind::ALL.iter().map(none).collect();
        (gov, laws, factions, [0.0; 4])
    }

    /// The same for a state of an age of machines, by draws.
    fn drawn(&self, id: u32) -> Newborn {
        let kf = self.key(("state", id));
        let u = |c: u64| unit(kf, 0, c);
        let tk = self.cfg.tier.index() as f64;
        let w = [
            if tk <= 1.0 { 2.5 } else { 0.3 },
            3.0,
            0.8,
            0.5 + 0.3 * tk,
            0.1 + 0.3 * tk,
            0.25,
            0.5,
        ];
        let gov = Gov::ALL[weighted(&w, u(1))];
        let conscription = if tk < 3.0 {
            Conscription::Levy
        } else {
            [
                Conscription::Levy,
                Conscription::Feudal,
                Conscription::Standing,
            ][pick(kf, 0, 2, 3) as usize]
        };
        let code = if tk < 2.0 {
            LawCode::Custom
        } else {
            [LawCode::Custom, LawCode::Written, LawCode::Codified][pick(kf, 0, 3, 3) as usize]
        };
        let land = if tk < 1.0 {
            LandLaw::Communal
        } else {
            [LandLaw::Communal, LandLaw::Feudal, LandLaw::Private][pick(kf, 0, 4, 3) as usize]
        };
        let mut raw: Vec<f64> = (0..6).map(|i| u(10 + i) + 0.2).collect();
        let tot: f64 = raw.iter().sum();
        raw.iter_mut().for_each(|x| *x /= tot);
        let factions = FactionKind::ALL
            .iter()
            .enumerate()
            .map(|(i, k)| Faction {
                kind: *k,
                power: raw[i],
                loyalty: math::round_to(0.35 + 0.45 * u(20 + i as u64), 3),
            })
            .collect();
        let laws = Laws {
            succession: gov.succession(),
            conscription,
            code,
            land,
        };
        let numbers = [
            math::round_to(self.tech().tax_cap * (0.45 + 0.4 * u(5)), 4),
            0.45 + 0.3 * u(6),
            0.5 + 0.3 * u(7),
            4.0 + 3.0 * u(8),
        ];
        (gov, laws, factions, numbers)
    }

    /// make_state (B.4): a new state on 'provs' with capital province 'cap'.
    pub(super) fn make_state(
        &mut self,
        provs: &[u32],
        cap: u32,
        parent: Option<u32>,
        founder: bool,
    ) -> u32 {
        let id = self.st.states.len() as u32;
        let main = self.geo.provs[cap as usize].main;
        let house = self.st.next_house;
        self.st.next_house += 1;
        let mut provinces = provs.to_vec();
        provinces.sort_unstable();
        provinces.dedup();
        let year = self.st.year;
        let by_food = self.by_food();
        let food = parent.map(|o| self.st.states[o as usize].food);
        let (gov, laws, factions, [tax, stability, legitimacy, months]) = if by_food {
            self.unnamed()
        } else {
            self.drawn(id)
        };
        let t = self.tech();
        self.st.states.push(PState {
            id,
            capital: main,
            provinces: provinces.clone(),
            gov,
            laws,
            tax,
            treasury: 0.0,
            army: 0.0,
            stability,
            legitimacy,
            food: months,
            language: self.geo.provs[cap as usize].lang,
            faith: self.geo.provs[cap as usize].faith,
            factions,
            ruler: Ruler {
                fig: 0,
                seq: 0,
                since: year,
                heirs: vec![],
            },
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
            plague: parent.map_or_else(Plague::default, |o| {
                self.st.states[o as usize].plague.clone()
            }),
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
        if by_food {
            // The armed and their barns are those that the lands have fed: a founder brings none.
            for p in provinces.iter().map(|p| *p as usize) {
                self.st.follow[p] = self.st.follow[p].clamp(rules().new_lord, 1.0);
            }
            self.st.follow[cap as usize] = 1.0;
        }
        self.sync(id);
        if by_food {
            self.count_in(id, food);
        } else {
            let s = &mut self.st.states[id as usize];
            s.army = s.p * t.army * 0.7;
            s.treasury = s.p * t.output * s.tax * 0.25;
        }
        if parent.is_none() {
            let crowd = self.crowd(id, people::even_fed());
            self.st.states[id as usize].plague = Plague::settled(&crowd);
        }
        self.crown(id, founder, house, None);
        self.name_rule(id, false);
        id
    }

    pub(super) fn new_figure(
        &mut self,
        state: u32,
        house: u32,
        parent: Option<u32>,
        birth: Year,
        death: Year,
    ) -> u32 {
        let id = self.st.figures.len() as u32;
        let sex = if unit(self.key(("figure", id)), 0, 0) < 0.5 {
            Sex::Male
        } else {
            Sex::Female
        };
        self.st.figures.push(Figure {
            id,
            state,
            house,
            parent,
            sex,
            birth,
            death,
        });
        id
    }

    /// Children of a ruler as heirs (B.4 Ruler: count from HEIR_COUNTS, birth after maturity, pre-drawn death).
    pub(super) fn draw_heirs(&mut self, state: u32, ruler: u32) -> Vec<u32> {
        let (house, rb) = (
            self.st.figures[ruler as usize].house,
            self.st.figures[ruler as usize].birth,
        );
        let k = self.key(("heirs", ruler));
        if self.by_food() {
            // His children are born to him and die as those of any fed house.
            let pace = people::pace(self.cfg.maturity_y);
            let born = power::children(pace, |i| unit(k, i, 3));
            let year = self.st.year;
            return born
                .into_iter()
                .map(|(at, lives)| (rb + at as i64, lives))
                .filter(|(birth, lives)| *birth as f64 + lives > year as f64)
                .map(|(birth, lives)| {
                    let death = birth + (lives as i64).max(1);
                    self.new_figure(state, house, Some(ruler), birth, death)
                })
                .collect();
        }
        let n = HEIR_COUNTS[pick(k, 0, 0, HEIR_COUNTS.len() as u64) as usize];
        let (life, mat) = (self.cfg.lifespan_y, self.cfg.maturity_y);
        (0..n)
            .map(|j| {
                let birth =
                    rb + (mat * (1.0 + 0.8 * unit(k, u64::from(j), 1))) as i64 + i64::from(j);
                let death =
                    birth + ((life * (0.55 + 0.6 * unit(k, u64::from(j), 2))) as i64).max(1);
                self.new_figure(state, house, Some(ruler), birth, death)
            })
            .collect()
    }

    /// Put a ruler on the throne: 'heir' (an existing figure) or a new random ruler of 'house'.
    pub(super) fn crown(&mut self, state: u32, founder: bool, house: u32, heir: Option<u32>) {
        let year = self.st.year;
        let seq = if self.st.states[state as usize].ruler.fig == 0
            && self.st.states[state as usize].ruler.seq == 0
            && self.st.states[state as usize].ruler.heirs.is_empty()
            && founder
        {
            0
        } else {
            self.st.states[state as usize].ruler.seq + 1
        };
        let fig = match heir {
            Some(f) => f,
            None => {
                let k = self.key(("ruler", state, seq));
                let (life, mat) = (self.cfg.lifespan_y, self.cfg.maturity_y);
                let age = mat + unit(k, 0, 0) * life * if founder { 0.45 } else { 0.35 };
                let birth = year - age as i64;
                let death = if self.by_food() {
                    let pace = people::pace(mat);
                    let dies = power::dies_at(age * pace, unit(k, 0, 1)) / pace;
                    (year + 1).max(birth + dies as i64)
                } else {
                    (year + 1).max(birth + (life * (0.55 + 0.6 * unit(k, 0, 1))) as i64)
                };
                self.new_figure(state, house, None, birth, death)
            }
        };
        self.st.figures[fig as usize].state = state;
        // Every ruler has children (the kin graph needs them); only hereditary laws let them succeed.
        let heirs = self.draw_heirs(state, fig);
        let s = &mut self.st.states[state as usize];
        s.ruler = Ruler {
            fig,
            seq,
            since: year,
            heirs,
        };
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
        let decisions = std::mem::take(&mut self.st.decisions);
        self.apply_internal_decisions(&decisions);
        // [NEW] what the year brings from outside
        let broken = self.struck_seats();
        let harvest = self.apply_outside(&t);
        // 2. accounting
        let years = self.harvested(&harvest);
        // [NEW] s04 8.6: what the year gave is dealt in before it is eaten.
        self.trade(&t);
        for (id, year) in years {
            self.account(id, ky, &t, year);
        }
        self.free_folk();
        // 3. diplomacy
        self.diplomacy(ky, &decisions);
        // 4-5. wars
        self.war_ticks(ky, &t);
        // 6. internal
        // [NEW] A state whose seat broke down falls apart for certain: 'internal' lets a state of stability 0 stand in
        // three years of four, so for this one step its stability lies where the threshold is above every draw.
        let by_food = self.by_food();
        if !by_food {
            // With machines a land is won and lost whole.
            self.st.taken = Default::default();
        }
        for id in &broken {
            if self.st.states[*id as usize].alive && !by_food {
                self.st.states[*id as usize].stability = BROKEN;
            }
        }
        let before = self.log.events.len();
        if by_food {
            self.fall_apart(&broken.iter().copied().collect());
        } else {
            self.internal(ky);
        }
        for e in &mut self.log.events[before..] {
            if e.kind == PKind::Collapse && e.state.is_some_and(|s| broken.contains(&s)) {
                e.causes = vec![PCause::Value(0.0)];
            }
        }
        // 7.
        for s in self.st.states.iter_mut().filter(|s| s.alive) {
            s.stability = clamp01(s.stability);
            s.legitimacy = clamp01(s.legitimacy);
        }
        self.st.year += 1;
        if self.st.year.rem_euclid(SYNC_YEARS) == 0 {
            self.sync_all();
            for id in self.alive() {
                self.name_rule(id, true);
            }
        }
        if !by_food && self.st.year.rem_euclid(FACTION_YEARS) == 0 {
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
                        if self.by_food() {
                            let asks = rate.clamp(0.0, 1.0);
                            for p in &self.st.states[*s as usize].provinces {
                                self.st.holds[*p as usize].asks = asks;
                            }
                        }
                        self.st.states[*s as usize].tax = rate.clamp(0.0, cap);
                        self.event(
                            PKind::TaxChange,
                            Scope::State,
                            Some(*s),
                            None,
                            None,
                            None,
                            vec![PCause::Decision, PCause::Value(*rate)],
                        );
                    }
                    Decision::NameHeir { figure } => {
                        let heirs = &mut self.st.states[*s as usize].ruler.heirs;
                        if let Some(pos) = heirs.iter().position(|h| h == figure) {
                            let h = heirs.remove(pos);
                            heirs.insert(0, h);
                            self.event(
                                PKind::HeirNamed,
                                Scope::State,
                                Some(*s),
                                None,
                                None,
                                None,
                                vec![PCause::Heir(*figure)],
                            );
                        }
                    }
                    Decision::MakePeace { target } => {
                        if let Some(i) = self.st.wars.iter().position(|w| {
                            (w.a == *s && w.b == *target) || (w.b == *s && w.a == *target)
                        }) {
                            let w = self.st.wars.remove(i);
                            self.truce(w.a, w.b, self.key(("decided-peace", *s, *target)));
                            self.event(
                                PKind::Peace,
                                Scope::State,
                                Some(w.a),
                                Some(w.b),
                                None,
                                None,
                                vec![PCause::Decision],
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// States whose capital province breaks down in the input of this year.
    fn struck_seats(&self) -> Vec<u32> {
        let hit = |id: &u32| {
            self.st
                .input
                .provinces
                .get(&self.geo.sites[self.st.states[*id as usize].capital as usize].prov)
                .is_some_and(|x| x.collapse)
        };
        self.alive().into_iter().filter(hit).collect()
    }

    /// \[NEW\] The input of the year (`PolityWorld::feed`): the dead, the driven out, the fallen, fines, battles, broken
    /// states. Returns the harvest factors by state (of all causes, of the weather alone), weighted by capacity. No draws.
    pub(super) fn apply_outside(&mut self, t: &Tech) -> BTreeMap<u32, (f64, f64)> {
        let geo = self.geo.clone();
        let input = std::mem::take(&mut self.st.input);
        // Land without its dead feeds the others better: the gap closes as a people grows on it.
        let pace = people::pace(self.cfg.maturity_y);
        for x in self.st.lost.iter_mut().filter(|x| **x < 1.0) {
            let fed = people::fed_on(*x, 1.0, FREE_LAND, 1.0);
            *x = (*x * people::growth(fed, pace)).min(1.0);
        }
        self.strike(&input.provinces);
        let tier = self.tier_now().index();
        for (id, x) in &input.states {
            if let Some(s) = self.st.states.get_mut(*id as usize).filter(|s| s.alive) {
                let fell = x.army_lost.max(0.0) / s.army.max(1e-9);
                s.army = (s.army - x.army_lost).max(0.0);
                s.treasury += x.fines * t.output;
                if power::holds_in(tier) {
                    // The dead are missing in every land, and the fines lie in the barns of the seat.
                    for p in &s.provinces {
                        self.st.holds[*p as usize].lose(fell);
                    }
                    let seat = geo.sites[s.capital as usize].prov as usize;
                    let sites = &geo.provs[seat].sites;
                    let heads: f64 = sites.iter().map(|i| self.st.t[*i as usize]).sum();
                    self.st.holds[seat].store += x.fines / (heads * math::exp(s.a)).max(1.0);
                }
            }
        }
        for x in &input.wars {
            // A battle after the peace moves no war.
            if let Some(w) = self
                .st
                .wars
                .iter_mut()
                .find(|w| (w.a, w.b) == (x.a, x.b) || (w.a, w.b) == (x.b, x.a))
            {
                w.score += if w.a == x.a { x.score } else { -x.score };
            }
        }
        let at = |p: u32| input.provinces.get(&p).copied().unwrap_or_default();
        for id in self.alive() {
            let cap = geo.sites[self.st.states[id as usize].capital as usize].prov;
            if at(cap).collapse {
                // Weak in its accounts and its wars; 'step' has 'internal' break it.
                self.st.states[id as usize].stability = 0.0;
            }
        }
        self.st.yields = (0..geo.provs.len() as u32).map(|p| at(p).harvest).collect();
        let mut out = BTreeMap::new();
        for id in self.alive() {
            let provs = self.st.states[id as usize].provinces.clone();
            let k: f64 = provs
                .iter()
                .map(|p| geo.provs[*p as usize].k.max(0.0))
                .sum();
            if !(k > 0.0) {
                continue;
            }
            // Where nothing was fed the factors are exactly 1, whatever the rounding of the weighted mean.
            let mean = |f: fn(&ProvinceInput) -> f64| {
                if provs.iter().all(|p| f(&at(*p)) == 1.0) {
                    1.0
                } else {
                    provs
                        .iter()
                        .map(|p| geo.provs[*p as usize].k.max(0.0) * f(&at(*p)))
                        .sum::<f64>()
                        / k
                }
            };
            let (all, weather) = (mean(|x| x.harvest), mean(|x| x.harvest_weather));
            for p in &provs {
                let y = &mut self.st.yields[*p as usize];
                *y = if all > 0.0 { *y / all } else { 1.0 };
            }
            out.insert(id, (all, weather));
        }
        out
    }

    /// The dead and the driven out. The refugees of a province go to its neighbours by their free capacity (without any,
    /// by capacity); where there is no neighbour they stay. Nobody is lost on the way.
    pub(super) fn strike(&mut self, hit: &BTreeMap<u32, ProvinceInput>) {
        if !hit.values().any(|x| x.deaths > 0.0 || x.displaced > 0.0) {
            return;
        }
        let geo = self.geo.clone();
        for id in self.alive() {
            self.sync(id);
        }
        let np = geo.provs.len();
        for (p, x) in hit.iter().filter(|(p, _)| (**p as usize) < np) {
            let keep = 1.0 - x.deaths.clamp(0.0, 1.0);
            for i in &geo.provs[*p as usize].sites {
                self.st.t[*i as usize] *= keep;
            }
            self.st.lost[*p as usize] *= keep;
        }
        // The counts were just synced; the states' growth factors are 0, so these are the people as they stand.
        let people: Vec<f64> = (0..np).map(|p| self.province_people(p)).collect();
        let share = |p: usize| {
            hit.get(&(p as u32))
                .map_or(0.0, |x| x.displaced.clamp(0.0, 1.0))
        };
        let mut delta = vec![0.0f64; np];
        for p in 0..np {
            let go = people[p] * share(p);
            if !(go > 0.0) {
                continue;
            }
            let near: Vec<usize> = geo.padj[p]
                .iter()
                .map(|(q, _)| *q as usize)
                .filter(|q| geo.provs[*q].k > 0.0 && !geo.provs[*q].sites.is_empty())
                .collect();
            let weigh = |f: &dyn Fn(usize) -> f64| {
                near.iter()
                    .map(|q| f(*q) * (1.0 - share(*q)))
                    .collect::<Vec<f64>>()
            };
            let mut w = weigh(&|q| (geo.provs[q].k - people[q]).max(0.0));
            if !(w.iter().sum::<f64>() > 0.0) {
                w = weigh(&|q| geo.provs[q].k);
            }
            let all: f64 = w.iter().sum();
            if !(all > 0.0) {
                continue;
            }
            delta[p] -= go;
            for (q, x) in near.iter().zip(&w) {
                delta[*q] += go * x / all;
            }
        }
        for p in 0..np {
            if people[p] > 0.0 {
                self.st.moved[p] *= ((people[p] + delta[p]) / people[p]).max(0.0);
            }
        }
        self.move_people(&people, &delta);
        for id in self.alive() {
            self.sync(id);
        }
    }

    /// \[NEW\] The people of a state as a germ finds them.
    fn crowd(&self, id: u32, fed: f64) -> we_body::contagion::Crowd {
        let clean = self.tier_now() == TechTier::Modern;
        let pace = people::pace(self.cfg.maturity_y);
        plague::land(self.st.states[id as usize].p, fed, pace, clean)
    }

    /// \[NEW\] The germs of a year in a state. Strangers carry in what goes round among the neighbours.
    fn germs(&mut self, id: u32, fed: f64) -> Dead {
        let (crowd, near) = (self.crowd(id, fed), self.neighbours(id));
        let mut mine = std::mem::take(&mut self.st.states[id as usize].plague);
        let y = self.st.year;
        let near: Vec<&Plague> = near
            .iter()
            .map(|o| &self.st.states[*o as usize].plague)
            .collect();
        // The key of a germ is hashed once a year and state.
        let keys: RefCell<BTreeMap<String, u64>> = RefCell::default();
        let dice = |name: &str, k: u64| {
            let known = keys.borrow().get(name).copied();
            let key = known.unwrap_or_else(|| {
                let key = self.key(("germ", (id, y), name));
                keys.borrow_mut().insert(name.to_string(), key);
                key
            });
            unit(key, 0, k)
        };
        let dead = mine.live(&crowd, &near, 1.0, dice);
        self.st.states[id as usize].plague = mine;
        dead
    }

    /// \[NEW\] Who lives under no state lives by the same law, each settlement on its own land.
    fn free_folk(&mut self) {
        let pace = people::pace(self.cfg.maturity_y);
        let geo = self.geo.clone();
        for (p, pr) in geo.provs.iter().enumerate() {
            if self.st.own[p].is_some() {
                continue;
            }
            let most = self.most(&[p as u32]);
            let lift = self.lift(p);
            let bought = self.brought(&[p as u32]) / self.province_people(p).max(1e-9);
            for i in &pr.sites {
                let keeps = self.lives_on(geo.sites[*i as usize].ks * lift);
                let t = &mut self.st.t[*i as usize];
                let fed = people::fed_on(*t, keeps, most, self.st.yields[p]) + bought;
                *t *= people::growth(fed, pace);
            }
        }
    }

    /// \[NEW\] The harvest of a year comes in and the holders take their dues: what a head has then, in every province. `by_state`:
    /// the harvest factor of all causes from outside, and of the weather alone.
    pub(super) fn harvested(
        &mut self,
        by_state: &BTreeMap<u32, (f64, f64)>,
    ) -> Vec<(u32, StateYear)> {
        self.st.has.resize(self.geo.provs.len(), [0.0; 2]);
        for p in (0..self.geo.provs.len()).filter(|p| self.st.own[*p].is_none()) {
            let (keeps, most) = (self.lives_on(self.keeps(p)), self.most(&[p as u32]));
            let usual = people::fed_on(self.province_people(p), keeps, most, 1.0);
            let won = self.st.holds[p].worked(usual * self.st.yields[p]);
            self.st.has[p] = [won, usual];
        }
        let mut out = Vec::new();
        for id in self.alive() {
            let (harvest, weather) = by_state.get(&id).copied().unwrap_or((1.0, 1.0));
            let s = &self.st.states[id as usize];
            let (p, k, lands) = (s.p, s.k, s.provinces.clone());
            let most = self.most(&lands);
            // By the law of power the holders and the robbers take their part of the year; with machines the table does.
            let usual = if self.by_food() {
                people::fed_on(p, k, most, 1.0)
            } else {
                people::fed_on(p, self.lives_on(k), most, 1.0)
            };
            for p in lands {
                let here = usual * harvest * self.st.yields[p as usize];
                self.st.has[p as usize] = [here, usual];
            }
            let spared = if self.by_food() {
                self.held_year(id, usual, harvest)
            } else {
                1.0
            };
            let year = StateYear {
                usual,
                harvest,
                weather,
                spared,
            };
            out.push((id, year));
        }
        out
    }

    /// Step 2 for one state, after the trade. Returns what a head ate of its need.
    pub(super) fn account(&mut self, id: u32, ky: u64, t: &Tech, year: StateYear) -> f64 {
        let (p0, k) = (self.st.states[id as usize].p, self.st.states[id as usize].k);
        let at_war = self.wars_of(id) > 0;
        let mut ate = 0.0;
        if p0 > 0.0 && k > 0.0 {
            let StateYear {
                usual,
                harvest,
                weather,
                spared,
            } = year;
            let pace = people::pace(self.cfg.maturity_y);
            let by_food = self.by_food();
            let [has, common] = self.had(id);
            let left = has + self.brought(&self.st.states[id as usize].provinces) / p0;
            let before = self.st.states[id as usize].food;
            let (food, fed) = feed_year(before, left, common);
            ate = fed;
            let up = people::growth(fed, pace) * spared;
            // What a cataclysm adds to the hunger of the year counts with its dead.
            let dry = feed_year(before, left + usual * (weather - harvest), common).1;
            let dry = people::growth(dry, pace) * spared;
            if up < dry {
                for p in self.st.states[id as usize].provinces.clone() {
                    self.st.lost[p as usize] *= up / dry;
                }
            }
            let s = &mut self.st.states[id as usize];
            s.harvest = harvest;
            s.food = food;
            if up < FAMINE && fed < usual.min(FULL_MEALS) {
                s.stability -= 0.10;
                s.legitimacy -= 0.04;
                s.famine += 1;
                let worst = self.worst_main(id);
                self.event(
                    PKind::Famine,
                    Scope::Place,
                    Some(id),
                    None,
                    Some(self.geo.sites[worst as usize].prov),
                    Some(worst),
                    vec![PCause::Value(1.0 - up)],
                );
            }
            let dead = self.germs(id, fed);
            if dead.all > OUTBREAK {
                self.st.states[id as usize].stability -= 0.06;
                let cap = self.st.states[id as usize].capital;
                self.event(
                    PKind::Epidemic,
                    Scope::Place,
                    Some(id),
                    None,
                    Some(self.geo.sites[cap as usize].prov),
                    Some(cap),
                    vec![PCause::Value(dead.all)],
                );
            }
            self.scale_people(id, up * (1.0 - dead.over));
            if by_food {
                self.repute(id, fed);
                self.sum_up(id);
            } else {
                self.table_economy(id, ky, t, at_war);
            }
        }
        self.ruler_tick(id, ky);
        let s = &self.st.states[id as usize];
        let row = LedgerRow {
            p0,
            p1: s.p,
            tax: s.last_tax,
            army: s.army,
            food: s.food,
        };
        let y = self.st.year;
        self.log.ledger.entry(id).or_insert((y, vec![])).1.push(row);
        ate
    }

    /// Income, upkeep, army, tax and stability of a state of an age of machines, by its table.
    fn table_economy(&mut self, id: u32, ky: u64, t: &Tech, at_war: bool) {
        let e = e_state(id);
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
                self.event(
                    PKind::TaxChange,
                    Scope::State,
                    Some(id),
                    None,
                    None,
                    None,
                    vec![PCause::Value(v)],
                );
            }
        } else if s.treasury > 4.0 * income
            && s.tax > 0.3 * t.tax_cap
            && unit(ky, e, ch::TAX_DOWN) < 0.06
        {
            s.tax *= 0.9;
            s.stability += 0.02;
        }
        let s = &mut self.st.states[id as usize];
        let over = (s.tax / t.tax_cap - 0.75).max(0.0);
        let mut target = 0.40 + 0.35 * s.legitimacy
            - 0.25 * over
            - if at_war { 0.05 } else { 0.0 }
            - 0.012 * (s.provinces.len() as f64 - 8.0).max(0.0);
        // [NEW] factions: a powerful disloyal faction drags the target.
        target -= s
            .factions
            .iter()
            .map(|f| f.power * (0.5 - f.loyalty).max(0.0))
            .sum::<f64>()
            * 0.2;
        s.stability = clamp01(s.stability + 0.10 * (target - s.stability));
        s.legitimacy += 0.02 * (0.6 - s.legitimacy);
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
        let by_food = self.by_food();
        let struck = !by_food && unit(ky, e, ch::RULER_DIE) < 0.008 * 50.0 / self.cfg.lifespan_y;
        if !(year >= death || struck) {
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
        // [NEW] A child of the house rules by those who hold it for him; who has nobody leaves his land to his overlord.
        let minor = (self.st.states[id as usize].ruler.heirs.iter().copied())
            .find(|h| {
                let x = &self.st.figures[*h as usize];
                x.birth <= year && year < x.death
            })
            .filter(|_| by_food && law.is_house() && heir.is_none());
        let heir = heir.or(minor);
        let lord = self.st.states[id as usize].overlord;
        let lord = lord.filter(|o| self.st.states[*o as usize].alive);
        if let (true, None, Some(o)) = (by_food && law.is_house(), heir, lord) {
            self.absorb(o, id);
            return;
        }
        // [NEW] By the law of power an office goes to the house that holds it, by the law of any house, unless the council or
        // the temple gives it; there is a crisis where nobody of the house is left, or where the armed of the seat go unpaid.
        let unpaid = self.st.holds[self.seat(id) as usize].unpaid;
        let crisis = if by_food {
            unpaid >= rules().unpaid_ends || law.is_house() && heir.is_none()
        } else {
            crisis
        };
        if by_food {
            let others = if law.is_house() {
                eligible.len().saturating_sub(1)
            } else {
                0
            };
            self.sworn_anew(id, others, crisis || minor.is_some());
        }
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
            if by_food {
                // Who has the armed takes the seat.
                let s = &mut self.st.states[id as usize];
                if s.provinces.len() > 1
                    && s.gov != Gov::Junta
                    && s.laws.conscription == Conscription::Standing
                {
                    s.gov = Gov::Junta;
                    s.laws.succession = s.gov.succession();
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
            } else if self.st.states[id as usize].stability < 0.32 && unit(ky, e, ch::REGIME) < 0.55
            {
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

    pub(super) fn faction_drift(&mut self) {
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
        let good = |x: &&crate::power::Piece| {
            self.land_of(x.at) == x.land
                && self.st.own[x.land as usize].is_some_and(|o| o != x.by)
                && self.st.states[x.by as usize].alive
                && (0.0..=1.0).contains(&x.follows)
        };
        v.extend((self.wrong_pieces(good)).map(|x| format!("a wrong piece {x:?}")));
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

/// \[A\] A people that hunger makes smaller than this in a year remembers a famine.
const FAMINE: f64 = 0.97;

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
