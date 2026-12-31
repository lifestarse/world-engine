//! \[NEW\] The states by the law of power (`crate::power`), until machines come: who feeds the armed of each land and whom they
//! follow, the dues that go to the seat, wars counted in bread and days of way, what falls away and who takes shelter, and the
//! names of a rule, read off from who feeds whom.

use super::*;
use crate::people;
use crate::power::{campaign, dares_from, eaten, following, rules, steps, Band, Host, Quarrel};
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

    pub(super) fn seat(&self, id: u32) -> u32 {
        self.geo.sites[self.st.states[id as usize].capital as usize].prov
    }

    /// Those of the armed of a state that follow it to a province.
    pub(super) fn host(&self, id: u32, q: u32) -> Host {
        let way = &self.ways()[q as usize];
        let tier = self.tier_now().index();
        Host::gather(self.st.states[id as usize].provinces.iter().map(|p| {
            let i = *p as usize;
            Band {
                armed: self.st.holds[i].armed * self.province_people(i),
                follows: self.st.follow[i],
                tier,
                days: way[i],
                home: *p == q,
            }
        }))
    }

    /// What stands in a province against somebody who comes: its state behind its walls, with its overlord and its allies.
    fn stands(&self, id: u32, q: u32, against: u32) -> f64 {
        let own = self.host(id, q).force * rules().walls;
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

    /// People of another faith follow less.
    pub(super) fn of_faith(&self, id: u32, p: u32) -> f64 {
        if self.geo.provs[p as usize].faith == self.st.states[id as usize].faith {
            1.0
        } else {
            crate::hist::par::FAITH_PEN
        }
    }

    /// Needs in the barns that follow a state.
    fn barns(&self, id: u32) -> f64 {
        let of = |p: &u32| {
            let i = *p as usize;
            self.st.holds[i].store * self.province_people(i) * self.st.follow[i]
        };
        self.st.states[id as usize].provinces.iter().map(of).sum()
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

    /// The year of the armed and the barns of a state whose heads win so many times their need. Returns what the dues took of a
    /// head and the part of the people the robbers left. What the obeying lands send goes to the seat, and what a vassal has
    /// left to its overlord.
    pub(super) fn held_year(&mut self, id: u32, won: f64) -> (f64, f64) {
        let seat = self.seat(id);
        let tier = self.tier_now().index();
        let pace = people::pace(self.cfg.maturity_y);
        let mut lands = self.st.states[id as usize].provinces.clone();
        lands.sort_by_key(|p| (*p == seat, *p));
        let lord = self.st.states[id as usize].overlord;
        let lord = lord.filter(|o| self.st.states[*o as usize].alive);
        let (mut all, mut dues, mut spared, mut sent, mut taken) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for p in lands {
            let i = p as usize;
            let people = self.province_people(i);
            let heads = people.max(1.0);
            let same = self.of_faith(id, p);
            let host = self.host(id, p);
            let help = host.others() / rules().arms[tier] / heads;
            let to = if p == seat {
                self.st.follow[i] = 1.0;
                lord.map(|o| (self.host(o, p), self.seat(o)))
                    .map(|(h, to)| {
                        (
                            following(h.force / (host.force * rules().walls).max(1e-9)),
                            to,
                        )
                    })
            } else {
                let f = &mut self.st.follow[i];
                *f += rules().follows * (host.followed() * same - *f);
                Some((*f, seat))
            };
            let tribute = if p == seat { sent / heads } else { 0.0 };
            let obeys = to.map_or(0.0, |x| x.0);
            let here = won * self.st.yields[i] * self.st.holds[i].order();
            let y = self.st.holds[i].live(here, help, tribute, obeys, pace);
            if let Some((_, to)) = to {
                let there = y.sent * people * (1.0 - eaten(tier, self.ways()[to as usize][i]));
                if p == seat {
                    let theirs = self.province_people(to as usize).max(1.0);
                    self.st.holds[to as usize].store += there / theirs;
                } else {
                    sent += there;
                }
            }
            all += people;
            taken += self.st.holds[i].dues * people;
            // What the robbers spoiled was won by nobody.
            dues += people * (won * self.st.yields[i] - y.fed);
            spared += people * y.spared;
        }
        if !(all > 0.0) {
            return (0.0, 1.0);
        }
        let output = self.tech().output;
        let s = &mut self.st.states[id as usize];
        s.tax = if won > 0.0 {
            clamp01(taken / all / won)
        } else {
            0.0
        };
        s.last_tax = sent * output;
        (dues / all, spared / all)
    }

    /// What the people think of their ruler follows what they ate, how safe they were and how long his house has ruled.
    pub(super) fn repute(&mut self, id: u32, fed: f64) {
        let year = self.st.year;
        let safe = self.st.states[id as usize].provinces.iter();
        let safe: Vec<f64> = safe.map(|p| self.st.holds[*p as usize].order()).collect();
        let safe = safe.iter().sum::<f64>() / safe.len().max(1) as f64;
        let s = &mut self.st.states[id as usize];
        let long = ((year - s.ruler.since) as f64 / 30.0).clamp(0.0, 1.0);
        let ate = clamp01((fed - 0.9) / (people::even_fed() - 0.9));
        let worth = 0.5 * ate + 0.3 * safe + 0.2 * long;
        s.legitimacy = clamp01(s.legitimacy + REPUTE_Y * (worth - s.legitimacy));
    }

    /// Lands a state could go to war for against another, with the worth of each and the ratio of forces there: the best one.
    /// `near`: how the war has gone so far moves the ratio.
    fn best_aim(&self, a: u32, b: u32, gone: f64) -> Option<(u32, f64, f64)> {
        let st = &self.st.states[a as usize];
        let tier = self.tier_now().index();
        let lack = self.st.holds[self.seat(a) as usize].unpaid;
        let dares = dares_from(unit(self.key(("card", st.ruler.fig)), 0, 7));
        let barns = self.barns(a);
        let mut best: Option<(u32, f64, f64)> = None;
        for q in &self.st.states[b as usize].provinces {
            let mine = |x: &(u32, f64)| self.st.own[x.0 as usize] == Some(a);
            if !self.geo.padj[*q as usize].iter().any(mine) {
                continue;
            }
            let host = self.host(a, *q);
            let ratio = host.force / self.stands(b, *q, a).max(1e-9) * math::exp(gone);
            if ratio < dares || barns < campaign(tier, host.heads, host.days) {
                continue;
            }
            let i = *q as usize;
            let (hold, people) = (&self.st.holds[i], self.province_people(i));
            let own = hold.armed * people * rules().arms[tier] * rules().walls;
            let follows = following(host.force / own.max(1e-9));
            let lost = self.st.lost_by[i];
            let worth = Quarrel {
                ratio,
                dues: if follows < rules().breaks_off {
                    0.0
                } else {
                    hold.dues * people * follows
                },
                loot: hold.store * people,
                host: host.heads,
                tier,
                days: host.days,
                lack,
                grudge: lost.is_some_and(|(who, when)| {
                    who == a && (self.st.year - when) as f64 <= rules().grudge_y
                }),
            }
            .worth();
            if worth > 0.0 && best.is_none_or(|x| worth > x.1) {
                best = Some((*q, worth, ratio));
            }
        }
        best
    }

    /// Who goes to war, who swears an alliance out of a common fear, and who trades out of want: each for its cause.
    pub(super) fn dealings(&mut self, id: u32) {
        let y = self.st.year;
        let nb = self.neighbours(id);
        // Fear: a neighbour of both could take the seat of each.
        let feared = |s: &PolitySim, of: u32| -> Vec<u32> {
            let seat = s.seat(of);
            let own = s.host(of, seat).force * rules().walls;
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
                let until = Some(y + (1.0 / rules().hires) as i64);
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
                let until = Some(y + (1.0 / rules().hires) as i64);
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
        let mut best: Option<(u32, f64)> = None;
        for o in nb.into_iter().filter(|o| self.can_war(id, *o)) {
            if let Some((_, worth, _)) = self.best_aim(id, o, 0.0) {
                if best.is_none_or(|b| worth > b.1) {
                    best = Some((o, worth));
                }
            }
        }
        if let Some((o, _)) = best {
            self.declare(id, o, false);
        }
    }

    /// Part of those who followed a state to a place fall there. The dead are dead people too.
    fn fall(&mut self, id: u32, q: u32, part: f64) {
        let mut dead = 0.0;
        for p in self.st.states[id as usize].provinces.clone() {
            let i = p as usize;
            if !(self.ways()[q as usize][i] < 0.5 * rules().season_d) {
                continue;
            }
            let part = part * self.st.follow[i];
            dead += self.st.holds[i].armed * self.province_people(i) * part;
            self.st.holds[i].lose(part);
        }
        let p = self.st.states[id as usize].p;
        if p > 0.0 {
            self.scale_people(id, (1.0 - dead / p).max(0.5));
        }
    }

    /// A season of a war: the host eats out of its barns, there is a battle, and who won it sits before the walls as long as
    /// his bread lasts longer than that inside.
    pub(super) fn campaign_year(&mut self, w: &War, ky: u64) {
        let (a, b) = (w.a, w.b);
        let ew = e_war(a, b);
        let at = |s: &PolitySim| {
            s.st.wars
                .iter()
                .position(|x| (x.a, x.b, x.start) == (a, b, w.start))
        };
        let Some((q, _, ratio)) = self.best_aim(a, b, w.score) else {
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
        let tier = self.tier_now().index();
        let host = self.host(a, q);
        let season = campaign(tier, host.heads, host.days);
        let part = season / self.barns(a).max(1e-9);
        for p in &self.st.states[a as usize].provinces {
            let i = *p as usize;
            self.st.holds[i].store *= 1.0 - (part * self.st.follow[i]).min(1.0);
        }
        let fight = crate::power::battle(ratio, unit(ky, ew, ch::SCORE));
        self.fall(a, q, fight.fell.0);
        self.fall(b, q, fight.fell.1);
        if let Some(i) = at(self) {
            // The field goes to the one who won, and is half forgotten in a year.
            let s = &mut self.st.wars[i].score;
            *s = 0.5 * *s + if fight.won { 0.1 } else { -0.1 };
        }
        if !fight.won {
            return;
        }
        let main = self.geo.provs[q as usize].main;
        let inside = self.st.states[b as usize].food.max(0.0);
        let bread = 12.0 * self.barns(a) / (season * 365.0 / rules().season_d).max(1e-9);
        let months = inside.min(bread).min(11.0).ceil().max(1.0);
        // Who is shut in starves by the month.
        let starved = people::births_deaths(1.0 - 1.0 / 12.0 * months).1 / 12.0 * months;
        let dead = self.st.t[main as usize] * starved.clamp(0.0, 0.25);
        self.st.t[main as usize] -= dead;
        let x = &mut self.st.states[b as usize];
        x.p = (x.p - dead * math::exp(x.a)).max(0.0);
        let causes = vec![PCause::Value(months), PCause::Value(dead)];
        self.event(
            PKind::Siege,
            Scope::Place,
            Some(a),
            Some(b),
            Some(q),
            Some(main),
            causes,
        );
        if bread < inside {
            return;
        }
        // What lies in the barns goes home with the victor.
        let i = q as usize;
        let seat = self.seat(a) as usize;
        let loot = self.st.holds[i].store * self.province_people(i);
        self.st.holds[i].store = 0.0;
        let home = loot * (1.0 - eaten(tier, self.ways()[seat][i]));
        self.st.holds[seat].store += home / self.province_people(seat).max(1.0);
        self.take(a, b, q);
        if self.st.states[a as usize].provinces.contains(&q) {
            self.st.follow[i] = self.host(a, q).followed() * self.of_faith(a, q);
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
        let own = self.host(under, seat).force * rules().walls;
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
            } else if unpaid >= rules().unpaid_ends {
                rules().breaks_up
            } else {
                rules().breaks_off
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
            let own = self.host(id, seat).force * rules().walls;
            match self.st.states[id as usize].overlord {
                Some(o) if self.st.states[o as usize].alive => {
                    if following(self.host(o, seat).force / own.max(1e-9)) < rules().breaks_off {
                        self.st.states[id as usize].overlord = None;
                    }
                }
                Some(_) => self.st.states[id as usize].overlord = None,
                None => {
                    // Fear: a third could take the seat for certain, and one neighbour is strong enough to hold it with him.
                    let near = self.neighbours(id);
                    let come: Vec<(u32, f64)> = near
                        .into_iter()
                        .map(|o| (o, self.host(o, seat).force))
                        .collect();
                    let foe = come
                        .iter()
                        .copied()
                        .max_by(|x, y| x.1.total_cmp(&y.1).then(y.0.cmp(&x.0)));
                    let Some((c, foe)) = foe.filter(|x| x.1 >= 2.0 * own) else {
                        continue;
                    };
                    let friend = come
                        .iter()
                        .filter(|x| x.0 != c && !self.at_war(id, x.0) && own + x.1 >= foe);
                    if let Some((b, _)) = friend
                        .copied()
                        .max_by(|x, y| x.1.total_cmp(&y.1).then(y.0.cmp(&x.0)))
                    {
                        self.swear(id, b, vec![PCause::Value(foe / own.max(1e-9))]);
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
        let tier = self.tier_now().index();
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
            let own = hold.armed * people * rules().arms[tier] * rules().walls;
            let pull =
                |o: u32| following(self.host(o, p).force / own.max(1e-9)) * self.of_faith(o, p);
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

    /// The following of a new ruler. Where nobody of the house can lead them they fall away, and every other grown child has
    /// followers of his own; those whose lands follow the seat little go off with them where the seat has no servants yet.
    pub(super) fn sworn_anew(&mut self, id: u32, others: usize, nobody: bool) {
        let split = if nobody {
            1.0
        } else {
            others as f64 / (others + 1) as f64
        };
        let left = 1.0 - split * (1.0 - rules().new_lord);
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
