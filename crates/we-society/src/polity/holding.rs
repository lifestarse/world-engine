//! \[NEW\] The states by the law of power (`crate::power`), until machines come: who feeds the armed of each land and whom they
//! follow, the dues that go to the seat, wars counted in bread and days of way, what falls away and who takes shelter, and the
//! names of a rule, read off from who feeds whom.

use super::*;
use crate::people;
use crate::power::{dares_from, feed_year, following, rules, steps, sworn, truce_y, Aim, Realm};
use std::sync::OnceLock;

/// Days of way between all provinces, as far as an army gets.
pub(super) type Ways = Arc<OnceLock<Vec<Vec<f64>>>>;

/// \[A\] Writing keeps a law from this tier on.
const WRITES_FROM: usize = 1;
/// \[A\] Part of what the houses have over their need that they give to those who speak with the gods.
const GIFTS: f64 = 0.1;
/// \[A\] How fast the word of a ruler comes to be worth what his years were, a year.
const REPUTE_Y: f64 = 0.05;
/// \[A\] The armed of a land nobody holds make one of them its lord when they outweigh those who would rise.
const LORD_FROM: f64 = 0.5;

/// A land of a state is a province of the map. The tier is one for all.
impl Realm for PolitySim {
    fn lands(&self, state: u32) -> impl Iterator<Item = u32> + '_ {
        self.st.states[state as usize].provinces.iter().copied()
    }

    fn seat(&self, state: u32) -> u32 {
        self.geo.sites[self.st.states[state as usize].capital as usize].prov
    }

    fn hold(&self, land: u32) -> &Hold {
        &self.st.holds[land as usize]
    }

    fn hold_mut(&mut self, land: u32) -> &mut Hold {
        &mut self.st.holds[land as usize]
    }

    fn heads(&self, land: u32) -> f64 {
        self.province_people(land as usize)
    }

    fn tier(&self, _: u32) -> usize {
        self.tier_now().index()
    }

    fn days(&self, from: u32, to: u32) -> f64 {
        self.ways()[to as usize][from as usize]
    }

    fn follows(&self, land: u32) -> f64 {
        self.st.follow[land as usize]
    }

    fn set_follows(&mut self, land: u32, part: f64) {
        self.st.follow[land as usize] = part;
    }

    fn same_faith(&self, state: u32, land: u32) -> bool {
        self.geo.provs[land as usize].faith == self.st.states[state as usize].faith
    }

    fn dares(&self, state: u32) -> f64 {
        let fig = self.st.states[state as usize].ruler.fig;
        dares_from(unit(self.key(("card", fig)), 0, 7))
    }

    fn wants_back(&self, state: u32, land: u32) -> bool {
        self.st.lost_by[land as usize].is_some_and(|(who, when)| {
            who == state && (self.st.year - when) as f64 <= rules().grudge_y
        })
    }

    fn larder(&self, state: u32, _: u32) -> f64 {
        self.st.states[state as usize].food
    }

    fn bury(&mut self, state: u32, _: u32, dead: f64) {
        let p = self.st.states[state as usize].p;
        if p > 0.0 {
            self.scale_people(state, (1.0 - dead / p).max(0.5));
        }
    }

    fn starve(&mut self, state: u32, land: u32, part: f64) -> f64 {
        let main = self.geo.provs[land as usize].main as usize;
        let gone = self.st.t[main] * part;
        self.st.t[main] -= gone;
        let x = &mut self.st.states[state as usize];
        let dead = gone * math::exp(x.a);
        x.p = (x.p - dead).max(0.0);
        dead
    }
}

impl PolitySim {
    /// Whether the states live by this law now: an age of machines has its tables.
    pub(super) fn by_food(&self) -> bool {
        crate::power::holds_in(self.tier_now().index())
    }

    /// Days of way from a province to every other.
    fn ways(&self) -> &Vec<Vec<f64>> {
        self.ways.get_or_init(|| {
            let n = self.geo.provs.len();
            let far = 0.5 * rules().season_d;
            let edges = |p: usize, out: &mut Vec<(u32, f64)>| out.extend(self.geo.padj[p].iter());
            (0..n as u32)
                .map(|p| crate::geo::dijkstra(n, &[(p, 0)], far, &edges).0)
                .collect()
        })
    }

    /// The armed and the robbers of a province for each head, where this law says them.
    pub fn held(&self, p: u32) -> Option<(f64, f64)> {
        let h = self.st.holds.get(p as usize).filter(|_| self.by_food())?;
        Some((h.armed, h.robbers))
    }

    /// Needs a head that the holder of a province took in the last year. None where nobody rules, or machines work.
    pub(super) fn dues_at(&self, p: u32) -> Option<f64> {
        let p = p as usize;
        let held = self.by_food() && self.st.own[p].is_some();
        held.then(|| self.st.holds[p].dues)
    }

    /// Whether a province was lost to another state within memory.
    pub fn was_lost(&self, p: u32) -> bool {
        let lost = self.st.lost_by.get(p as usize).copied().flatten();
        lost.is_some_and(|(_, when)| (self.st.year - when) as f64 <= rules().grudge_y)
    }

    /// What stands in a province against somebody who comes: its state behind its walls, with its overlord and its allies.
    fn stands(&self, id: u32, q: u32, against: u32) -> f64 {
        let own = self.behind_walls(id, q);
        let lord = self.st.states[id as usize].overlord;
        let friends = self.st.treaties.iter().filter_map(|t| {
            (t.kind == TreatyKind::Alliance)
                .then(|| (t.a == id).then_some(t.b).or((t.b == id).then_some(t.a)))
                .flatten()
        });
        let help: f64 = (friends.chain(lord))
            .filter(|f| *f != against && self.st.states[*f as usize].alive)
            .collect::<BTreeSet<u32>>()
            .into_iter()
            .map(|f| self.host(f, q).force)
            .sum();
        own + help
    }

    /// The numbers a state is known by, out of its lands: its armed, what lies at its seat, and the part of its people among
    /// whom its word holds.
    pub(super) fn sum_up(&mut self, id: u32) {
        if !self.by_food() || !self.st.states[id as usize].alive {
            return;
        }
        let seat = self.seat(id) as usize;
        let output = self.tech().output;
        let (mut army, mut all, mut heed) = (0.0, 0.0, 0.0);
        for p in &self.st.states[id as usize].provinces {
            let i = *p as usize;
            let (people, h) = (self.province_people(i), &self.st.holds[i]);
            army += h.armed * people;
            all += people;
            heed += people * self.st.follow[i] * h.order();
        }
        let store = self.st.holds[seat].store * self.province_people(seat) * output;
        let s = &mut self.st.states[id as usize];
        s.army = army;
        s.treasury = store;
        if all > 0.0 {
            s.stability = clamp01(heed / all);
        }
    }

    /// The year of the armed and the barns of a state whose heads win `usual` times their need in a common year, and so many
    /// times that in this one. Returns what the dues took of a head, the part of the people the robbers left, and what a head
    /// is left with in a common year.
    pub(super) fn held_year(&mut self, id: u32, usual: f64, harvest: f64) -> (f64, f64, f64) {
        let won = usual * harvest;
        let lord = self.st.states[id as usize].overlord;
        let lord = lord.filter(|o| self.st.states[*o as usize].alive);
        let here = |s: &PolitySim, p: u32| {
            let i = p as usize;
            let order = s.st.holds[i].order();
            (won * s.st.yields[i] * order, usual * order)
        };
        let pace = people::pace(self.cfg.maturity_y);
        let (lands, came) = self.year_of_dues(id, lord, pace, here);
        let (mut all, mut dues, mut spared, mut taken, mut left) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (p, y, common) in lands {
            let i = p as usize;
            let people = self.province_people(i);
            all += people;
            taken += self.st.holds[i].dues * people;
            // What the robbers spoiled was won by nobody.
            dues += people * (won * self.st.yields[i] - y.fed);
            spared += people * y.spared;
            left += people * common;
        }
        if !(all > 0.0) {
            return (0.0, 1.0, usual);
        }
        let output = self.tech().output;
        let s = &mut self.st.states[id as usize];
        s.tax = if won > 0.0 {
            clamp01(taken / all / won)
        } else {
            0.0
        };
        s.last_tax = came * output;
        (dues / all, spared / all, left / all)
    }

    /// What is said of a state when it begins, by how its lands live: what a common year leaves a head after the dues, what
    /// the holders take of it, and what the people think of whoever comes to rule them. A part of a state has its share of
    /// the food of the whole; other lands have what such a year leaves over.
    pub(super) fn count_in(&mut self, id: u32, food: Option<f64>) {
        let s = &self.st.states[id as usize];
        let usual = people::fed_on(s.p, s.k, self.most(&s.provinces), 1.0);
        let (mut all, mut taken, mut order) = (0.0, 0.0, 0.0);
        for p in &s.provinces {
            let i = *p as usize;
            let (people, h) = (self.province_people(i), &self.st.holds[i]);
            all += people;
            taken += people * h.dues;
            order += people * h.order();
        }
        if !(all > 0.0) {
            return;
        }
        let ate = (usual * order / all - taken / all).max(0.0);
        let thinks = self.worth_of(id, ate);
        let s = &mut self.st.states[id as usize];
        s.tax = clamp01(taken / all / usual.max(1e-9));
        s.legitimacy = thinks;
        s.food = food.unwrap_or_else(|| feed_year(0.0, ate, ate).0);
    }

    /// What the people think of their ruler follows what they ate, how safe they were and how long his house has ruled.
    fn worth_of(&self, id: u32, fed: f64) -> f64 {
        let s = &self.st.states[id as usize];
        let safe = s.provinces.iter();
        let safe: Vec<f64> = safe.map(|p| self.st.holds[*p as usize].order()).collect();
        let safe = safe.iter().sum::<f64>() / safe.len().max(1) as f64;
        let long = ((self.st.year - s.ruler.since) as f64 / 30.0).clamp(0.0, 1.0);
        let ate = clamp01((fed - 0.9) / (people::even_fed() - 0.9));
        0.5 * ate + 0.3 * safe + 0.2 * long
    }

    pub(super) fn repute(&mut self, id: u32, fed: f64) {
        let worth = self.worth_of(id, fed);
        let s = &mut self.st.states[id as usize];
        s.legitimacy = clamp01(s.legitimacy + REPUTE_Y * (worth - s.legitimacy));
    }

    /// The best land a state could go to war for against some others, and whose it is. `gone`: how the war has gone so far.
    fn aim_at(&self, a: u32, foes: &[u32], gone: f64) -> Option<(u32, Aim)> {
        let lands = foes.iter().flat_map(|b| self.lands(*b));
        let mine = |x: &(u32, f64)| self.st.own[x.0 as usize] == Some(a);
        let over = lands.filter(|q| self.geo.padj[*q as usize].iter().any(mine));
        let owner = |s: &PolitySim, q: u32| s.st.own[q as usize].unwrap_or(a);
        let aim = self.best_aim(a, over, |s, q| s.stands(owner(s, q), q, a), gone)?;
        Some((owner(self, aim.land), aim))
    }

    /// Who goes to war, who swears an alliance out of a common fear, and who trades out of want: each for its cause.
    pub(super) fn dealings(&mut self, id: u32) {
        let y = self.st.year;
        let nb = self.neighbours(id);
        // Fear: a neighbour of both could take the seat of each.
        let feared = |s: &PolitySim, of: u32| -> Vec<u32> {
            let seat = s.seat(of);
            let own = s.behind_walls(of, seat);
            let near = s.neighbours(of).into_iter();
            near.filter(|c| !s.related(of, *c) && s.host(*c, seat).force >= own)
                .collect()
        };
        let mine = feared(self, id);
        if !mine.is_empty() {
            for o in nb.iter().copied().filter(|o| *o > id && !mine.contains(o)) {
                if self.at_war(id, o)
                    || self.has_treaty(id, o, TreatyKind::Alliance)
                    || !feared(self, o).iter().any(|c| mine.contains(c))
                {
                    continue;
                }
                let until = Some(y + truce_y());
                let (kind, a, b) = (TreatyKind::Alliance, id, o);
                self.st.treaties.push(Treaty {
                    kind,
                    a,
                    b,
                    since: y,
                    until,
                });
                self.event(
                    PKind::Alliance,
                    Scope::State,
                    Some(a),
                    Some(b),
                    None,
                    None,
                    vec![],
                );
                break;
            }
        }
        // Want: grain is dear here and cheap there.
        let price = |s: &PolitySim, of: u32| s.grain_index(s.seat(of));
        for o in nb.iter().copied() {
            let (here, there) = (price(self, id), price(self, o));
            if here > 1.0
                && there < 0.8 * here
                && !self.at_war(id, o)
                && !self.has_treaty(id, o, TreatyKind::Trade)
            {
                let until = Some(y + truce_y());
                let (kind, a, b) = (TreatyKind::Trade, id.min(o), id.max(o));
                self.st.treaties.push(Treaty {
                    kind,
                    a,
                    b,
                    since: y,
                    until,
                });
                self.event(
                    PKind::TradeTreaty,
                    Scope::State,
                    Some(a),
                    Some(b),
                    None,
                    None,
                    vec![PCause::Value(here)],
                );
                break;
            }
        }
        if self.wars_of(id) > 0 {
            return;
        }
        let foes: Vec<u32> = nb.into_iter().filter(|o| self.can_war(id, *o)).collect();
        if let Some((o, _)) = self.aim_at(id, &foes, 0.0) {
            self.declare(id, o, false);
        }
    }

    /// A season of a war between two states, and the peace where it is worth nothing any more.
    pub(super) fn campaign_year(&mut self, w: &War, ky: u64) {
        let (a, b) = (w.a, w.b);
        let ew = e_war(a, b);
        let at = |s: &PolitySim| {
            s.st.wars
                .iter()
                .position(|x| (x.a, x.b, x.start) == (a, b, w.start))
        };
        let Some((_, aim)) = self.aim_at(a, &[b], w.score) else {
            if let Some(i) = at(self) {
                self.st.wars.remove(i);
            }
            self.truce(a, b, ky);
            let ev = self.event(
                PKind::Peace,
                Scope::State,
                Some(a),
                Some(b),
                None,
                None,
                vec![],
            );
            // Whom the armed of the other seat would follow anyway is its overlord from now on.
            for (lord, under) in [(a, b), (b, a)] {
                self.swear(under, lord, vec![PCause::Event(ev)]);
            }
            return;
        };
        let q = aim.land;
        let went = self.season(a, b, q, aim.ratio, unit(ky, ew, ch::SCORE));
        if let Some(i) = at(self) {
            // The field goes to the one who won, and is half forgotten in a year.
            let s = &mut self.st.wars[i].score;
            *s = 0.5 * *s + if went.battle.won { 0.1 } else { -0.1 };
        }
        let Some((months, dead)) = went.siege else {
            return;
        };
        self.event(
            PKind::Siege,
            Scope::Place,
            Some(a),
            Some(b),
            Some(q),
            Some(self.geo.provs[q as usize].main),
            vec![PCause::Value(months), PCause::Value(dead)],
        );
        if went.taken {
            self.take(a, b, q);
            if self.st.states[a as usize].provinces.contains(&q) {
                self.st.follow[q as usize] = self.would_follow(a, q);
            }
        }
    }

    /// A state puts itself under another whom the armed of its seat would follow.
    fn swear(&mut self, under: u32, lord: u32, causes: Vec<PCause>) {
        let (u, l) = (
            &self.st.states[under as usize],
            &self.st.states[lord as usize],
        );
        if !u.alive
            || !l.alive
            || u.overlord.is_some()
            || l.overlord.is_some()
            || !self.vassals(under).is_empty()
        {
            return;
        }
        let seat = self.seat(under);
        let own = self.behind_walls(under, seat);
        if following(self.host(lord, seat).force / own.max(1e-9)) < rules().breaks_up {
            return;
        }
        self.st.states[under as usize].overlord = Some(lord);
        self.event(
            PKind::Vassalage,
            Scope::State,
            Some(under),
            Some(lord),
            None,
            None,
            causes,
        );
    }

    /// What falls away from its seat, who lets go of an overlord and who seeks one, and lands without a lord.
    pub(super) fn fall_apart(&mut self, broken: &BTreeSet<u32>) {
        for id in self.alive() {
            if !self.st.states[id as usize].alive {
                continue;
            }
            let seat = self.seat(id);
            let unpaid = self.st.holds[seat as usize].unpaid;
            let bar = if broken.contains(&id) {
                f64::INFINITY
            } else {
                self.st.holds[seat as usize].loses_below()
            };
            let away = |p: &u32| *p != seat && self.st.follow[*p as usize] < bar;
            let provinces = &self.st.states[id as usize].provinces;
            let loose: Vec<u32> = provinces.iter().copied().filter(away).collect();
            if loose.is_empty() {
                continue;
            }
            let mut cause = vec![PCause::Value(self.st.follow[loose[0] as usize])];
            if bar > rules().breaks_off {
                let ev = self.event(
                    PKind::Collapse,
                    Scope::State,
                    Some(id),
                    None,
                    None,
                    None,
                    vec![PCause::Value(unpaid)],
                );
                cause = vec![PCause::Event(ev)];
            }
            for part in self.components(&loose) {
                let nid = self.split(id, &part);
                self.event(
                    PKind::Secession,
                    Scope::State,
                    Some(nid),
                    Some(id),
                    Some(part[0]),
                    None,
                    cause.clone(),
                );
            }
            self.fix_exclaves(id);
        }
        for id in self.alive() {
            let seat = self.seat(id);
            match self.st.states[id as usize].overlord {
                Some(o) if self.st.states[o as usize].alive => {
                    let own = self.behind_walls(id, seat);
                    if following(self.host(o, seat).force / own.max(1e-9)) < rules().breaks_off {
                        self.st.states[id as usize].overlord = None;
                    }
                }
                Some(_) => self.st.states[id as usize].overlord = None,
                None => {
                    let near = self.neighbours(id).into_iter();
                    let friend = |s: &PolitySim, o: u32| !s.at_war(id, o);
                    if let Some(x) = self.shelter(id, near, friend) {
                        self.swear(id, x.under, vec![PCause::Value(x.fear)]);
                    }
                }
            }
        }
        self.lordless();
    }

    /// The armed of a land without a lord take what they can there too: one of them becomes its lord, or a neighbour whom they
    /// would follow takes it.
    fn lordless(&mut self) {
        let pace = people::pace(self.cfg.maturity_y);
        for p in 0..self.geo.provs.len() as u32 {
            let i = p as usize;
            let people = self.province_people(i);
            if self.st.own[i].is_some() || !(people > 0.0) {
                continue;
            }
            let most = self.most(&[p]);
            let won = people::fed_on(
                people,
                self.keeps(i),
                most,
                self.st.yields[i] * self.st.holds[i].order(),
            );
            self.st.holds[i].live(won, 0.0, 0.0, 0.0, pace);
            let hold = self.st.holds[i];
            let near = self.geo.padj[i]
                .iter()
                .filter_map(|(q, _)| self.st.own[*q as usize]);
            let near: BTreeSet<u32> = near.filter(|o| self.st.states[*o as usize].alive).collect();
            let pull = |o: u32| self.would_heed(&self.host(o, p), p) * self.of_faith(o, p);
            let lord = near.into_iter().map(|o| (o, pull(o)));
            let lord = lord.max_by(|x, y| x.1.total_cmp(&y.1).then(y.0.cmp(&x.0)));
            if let Some((o, f)) = lord.filter(|x| x.1 >= rules().breaks_up) {
                self.sync(o);
                let s = &mut self.st.states[o as usize];
                s.provinces.push(p);
                s.provinces.sort_unstable();
                self.set_owner(p, Some(o));
                self.st.follow[i] = f;
                self.sync(o);
                let main = self.geo.provs[i].main;
                self.event(
                    PKind::Annexation,
                    Scope::Place,
                    Some(o),
                    None,
                    Some(p),
                    Some(main),
                    vec![],
                );
            } else if hold.grip(0.0) >= LORD_FROM {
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
            }
        }
    }

    /// The following of a new ruler (`power::sworn`): those whose lands follow the seat little go off with the other grown
    /// children where the seat has no servants yet.
    pub(super) fn sworn_anew(&mut self, id: u32, others: usize, nobody: bool) {
        let left = sworn(others, nobody);
        let seat = self.seat(id);
        let lands = self.st.states[id as usize].provinces.clone();
        for p in lands.iter().filter(|p| **p != seat) {
            self.st.follow[*p as usize] *= left;
        }
        if nobody || others == 0 || steps(lands.len()) > 2 {
            return;
        }
        let away = |p: &u32| *p != seat && self.st.follow[*p as usize] < rules().breaks_up;
        let loose: Vec<u32> = lands.into_iter().filter(away).collect();
        let house = self.st.states[id as usize].house;
        for part in self.components(&loose).into_iter().take(others) {
            let nid = self.split(id, &part);
            self.st.states[nid as usize].house = house;
            self.event(
                PKind::Secession,
                Scope::State,
                Some(nid),
                Some(id),
                Some(part[0]),
                None,
                vec![PCause::Value(others as f64)],
            );
        }
        self.fix_exclaves(id);
    }

    /// The names of a rule: who disposes of how much food in it is what its factions are worth, and its form, its levy, its
    /// law and its land follow from that.
    pub(super) fn name_rule(&mut self, id: u32, tell: bool) {
        if !self.by_food() || !self.st.states[id as usize].alive {
            return;
        }
        let seat = self.seat(id) as usize;
        let keeps = rules().keeps_armed;
        let s = &self.st.states[id as usize];
        let (mut kept, mut houses, mut trade, mut follow, mut all, mut order) =
            (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        for p in &s.provinces {
            let i = *p as usize;
            let (people, h) = (self.province_people(i), &self.st.holds[i]);
            if i != seat {
                kept += h.dues * people * (1.0 - self.st.follow[i]) + keeps * h.armed * people;
                follow += self.st.follow[i] * people;
            }
            houses += people * (people::even_fed() - 1.0);
            trade += self.st.imports[i].abs();
            order += h.order() * people;
            all += people;
        }
        let here = self.province_people(seat);
        let (hold, tier) = (self.st.holds[seat], self.tier_now().index());
        let arms = keeps * hold.armed * here;
        let came = s.last_tax / self.tech().output + hold.dues * here;
        let court = (came - arms).max(0.0) + 0.1 * came;
        let outer = all - here;
        let follow = if outer > 0.0 { follow / outer } else { 1.0 };
        let order = order / all.max(1e-9);
        let steps = steps(s.provinces.len());
        let worth = [court, kept, GIFTS * houses, trade, arms, houses];
        let heeds = [
            1.0 - hold.unpaid,
            follow,
            s.legitimacy,
            order,
            1.0 - hold.unpaid,
            s.legitimacy * order,
        ];
        let sum: f64 = worth.iter().sum::<f64>().max(1e-9);
        let house_ends = s.ruler.heirs.is_empty() && s.gov == Gov::Junta;
        let gov = if s.provinces.len() > 1 && follow < rules().breaks_up && came < kept {
            Gov::Confederation
        } else if worth[3] > court.max(kept).max(arms) {
            if steps == 1 {
                Gov::Republic
            } else {
                Gov::Oligarchy
            }
        } else if worth[2] > court.max(kept).max(arms) {
            Gov::Theocracy
        } else if steps == 1 {
            Gov::Chiefdom
        } else if house_ends || s.gov == Gov::Junta && s.legitimacy < 0.5 {
            Gov::Junta
        } else {
            Gov::Monarchy
        };
        let conscription = if steps == 1 {
            Conscription::Levy
        } else if arms > keeps * s.army * 0.5 {
            Conscription::Standing
        } else {
            Conscription::Feudal
        };
        let code = if tier < WRITES_FROM || steps == 1 {
            LawCode::Custom
        } else if steps <= 3 {
            LawCode::Written
        } else {
            LawCode::Codified
        };
        let land = if steps == 1 && tier < WRITES_FROM {
            LandLaw::Communal
        } else if kept > court {
            LandLaw::Feudal
        } else {
            LandLaw::Private
        };
        let s = &mut self.st.states[id as usize];
        let was = s.gov;
        s.gov = gov;
        s.laws = Laws {
            succession: gov.succession(),
            conscription,
            code,
            land,
        };
        for (i, f) in s.factions.iter_mut().enumerate() {
            f.power = worth[i] / sum;
            f.loyalty = math::round_to(clamp01(heeds[i]), 3);
        }
        if tell && was != gov {
            self.event(
                PKind::RegimeChange,
                Scope::State,
                Some(id),
                None,
                None,
                None,
                vec![PCause::Value(follow)],
            );
        }
    }
}
