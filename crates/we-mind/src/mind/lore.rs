//! What one settlement knows. Knowledge lies in heads, and a little of it in things: a craft is a row of steps, each of
//! which somebody had to be shown or had to find. It costs hours, those of the teacher and those of the pupil, and both
//! have only what their food leaves them. Who dies takes his steps along; what the last one took is gone until somebody
//! reads it off a thing that is left or finds it anew.
//!
//! The day of the living settlement (`we_sim::learning`) and the years of a settlement nobody looks at (`year_of_lore`) share
//! `split_lessons`. The chronicle (`we_society::civ`) still draws its finds and losses; this law is to take its place.

use crate::det::{det_unit, D_LORE};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use we_contracts::world::MindCard;
use we_core::id::WorldSeed;
use we_core::math;

/// \[A\] The part of his free hours one gives to those who learn from him.
const TEACHES: f64 = 0.25;
/// \[A\] Hours a year at one craft that keep a head busy with nothing else.
const FULL_YEAR_H: f64 = 2000.0;
/// \[A\] Ages, over that of a grown one, from which one learns a craft and does it.
const LEARNS_FROM: f64 = 0.35;
const WORKS_FROM: f64 = 0.75;
/// \[A\] Strangers' children a master takes who has none of his own to teach.
const APPRENTICES: usize = 2;
/// \[A\] What an hour over a finished thing shows of how it was made, and an hour of trying without one, over an hour beside
/// one who knows.
const THING_SHOWS: f64 = 0.02;
const TRYING_FINDS: f64 = 0.0002;
/// \[A\] A step sits while so much of the hours it took is left in the head.
const SITS: f64 = 0.1;

/// Hours each of `pupils` gets of a teacher with so many free hours. Words reach all at once, a hand shows one at a time.
pub fn split_lessons(free_h: f64, pupils: usize, words: f64) -> f64 {
    if pupils == 0 {
        return 0.0;
    }
    free_h.max(0.0) * TEACHES / math::powf(pupils as f64, 1.0 - 0.5 * words)
}

/// One craft of a settlement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Craft {
    pub name: String,
    /// Steps it is made of, 1..=32. All of them are needed.
    pub steps: u8,
    /// Hours beside one who knows till one step sits.
    pub step_h: f64,
    /// Hours of it a year that one inhabitant asks for.
    pub asked_h: f64,
    /// Years after which half of its things are gone.
    pub thing_half_y: f64,
    /// Crafts that must be known before anybody can find a step of this one (indices).
    #[serde(default)]
    pub after: Vec<usize>,
}

impl Craft {
    fn whole(&self) -> u32 {
        u32::MAX >> (32 - u32::from(self.steps.clamp(1, 32)))
    }
}

/// What one head holds of one craft.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Held {
    /// The steps, a bit each.
    pub steps: u32,
    /// Hours that are left of all he spent on it.
    pub hours: f64,
}

/// One inhabitant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Knower {
    pub id: u64,
    pub home: u32,
    pub age_y: f64,
    /// By craft.
    pub held: Vec<Held>,
}

/// The crafts of one settlement, who holds them, and the things that are left of them (by craft).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Crafts {
    pub crafts: Vec<Craft>,
    pub heads: Vec<Knower>,
    pub things: Vec<f64>,
}

/// What the kind and the food give to learning.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Folk {
    pub card: MindCard,
    pub grown_y: f64,
    /// Years in which a man loses half of what he does not use.
    pub half_y: f64,
    /// Hours a year that food, sleep and the household leave to one head.
    pub free_h: f64,
}

/// What a year did to the crafts (indices).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoreYear {
    /// Nobody holds all of it any more.
    pub lost: Vec<usize>,
    /// Somebody holds all of it again, or for the first time.
    pub found: Vec<usize>,
}

impl Crafts {
    /// How many could do the craft alone.
    pub fn masters(&self, c: usize) -> usize {
        let whole = self.crafts[c].whole();
        self.heads
            .iter()
            .filter(|h| h.held[c].steps == whole)
            .count()
    }

    /// One year: the work that is asked for goes to the best, they teach the young of their home or else of the others, the
    /// rest try for themselves. Births and deaths are the caller's: who is not in `heads` any more takes along what he held.
    /// `before` = which crafts had a master a year ago, deaths of the year not yet taken off.
    pub fn year_of_lore(
        &mut self,
        before: &[bool],
        f: &Folk,
        seed: WorldSeed,
        year: i64,
    ) -> LoreYear {
        let n = self.heads.len();
        let mut free: Vec<f64> = (self.heads.iter())
            .map(|h| {
                if h.age_y >= LEARNS_FROM * f.grown_y {
                    f.free_h
                } else {
                    0.0
                }
            })
            .collect();
        let known: Vec<bool> = (0..self.crafts.len())
            .map(|c| self.masters(c) > 0)
            .collect();
        let fades = math::powf(0.5, 1.0 / (f.half_y * f.card.keeps()));
        for c in 0..self.crafts.len() {
            let craft = self.crafts[c].clone();
            let whole = craft.whole();
            let step_h = craft.step_h / f.card.learns;
            for h in &mut self.heads {
                h.held[c].hours *= fades;
            }
            // The work.
            let mut doers: Vec<usize> = (0..n)
                .filter(|i| {
                    let h = &self.heads[*i];
                    h.held[c].steps == whole && h.age_y >= WORKS_FROM * f.grown_y
                })
                .collect();
            doers.sort_by(|a, b| {
                let of = |i: &usize| self.heads[*i].held[c].hours;
                of(b)
                    .total_cmp(&of(a))
                    .then(self.heads[*a].id.cmp(&self.heads[*b].id))
            });
            // What he has for this craft; he teaches while he works, and is the slower for it.
            let whole_h = free.clone();
            let mut asked = craft.asked_h * n as f64;
            let mut made = 0.0;
            let mut masters = Vec::new();
            for i in doers {
                let hours = asked.min(FULL_YEAR_H).min(free[i] * (1.0 - TEACHES));
                if hours <= 0.0 {
                    continue;
                }
                asked -= hours;
                made += hours;
                free[i] -= hours;
                self.heads[i].held[c].hours += hours;
                masters.push(i);
            }
            self.things[c] =
                self.things[c] * math::powf(0.5, 1.0 / craft.thing_half_y) + made / step_h;
            // The lessons: to the young, and to who has begun and is not through.
            let learns = |h: &Knower| {
                let begun = h.held[c].steps != 0;
                h.held[c].steps != whole
                    && h.age_y >= LEARNS_FROM * f.grown_y
                    && (begun || h.age_y < f.grown_y)
            };
            let mut at_home: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
            // Who has begun goes first.
            let mut open: Vec<usize> = (0..n).filter(|i| learns(&self.heads[*i])).collect();
            open.sort_by_key(|i| {
                let h = &self.heads[*i];
                (Reverse(h.held[c].steps.count_ones()), h.id)
            });
            for i in &open {
                at_home.entry(self.heads[*i].home).or_default().push(*i);
            }
            let mut taken = vec![false; n];
            let mut taught: Vec<(usize, f64)> = Vec::new();
            let mut others = open.iter().copied();
            for &m in &masters {
                let mut pupils = at_home.remove(&self.heads[m].home).unwrap_or_default();
                pupils.retain(|p| !taken[*p]);
                if pupils.is_empty() {
                    pupils = others
                        .by_ref()
                        .filter(|p| !taken[*p])
                        .take(APPRENTICES)
                        .collect();
                }
                let each = split_lessons(whole_h[m], pupils.len(), f.card.words);
                free[m] = (free[m] - TEACHES * whole_h[m]).max(0.0);
                for p in pupils {
                    taken[p] = true;
                    taught.push((p, each.min(free[p])));
                }
            }
            for (p, hours) in taught {
                free[p] -= hours;
                self.learn(c, p, hours, step_h, 1.0, seed, (year, "shown"));
            }
            // Trying alone, with a thing at hand or without one, where the crafts before it are known.
            if !craft.after.iter().all(|a| known[*a]) {
                continue;
            }
            let shows = if self.things[c] >= 1.0 {
                THING_SHOWS
            } else {
                TRYING_FINDS
            };
            for i in 0..n {
                if self.heads[i].held[c].steps != whole
                    && self.heads[i].age_y >= WORKS_FROM * f.grown_y
                {
                    let hours = free[i] / self.crafts.len() as f64;
                    self.learn(c, i, hours, step_h, shows, seed, (year, "tried"));
                }
            }
            // What was not used goes, the last step first.
            for h in &mut self.heads {
                let held = &mut h.held[c];
                if held.steps != 0
                    && held.hours < SITS * step_h * f64::from(held.steps.count_ones())
                {
                    held.steps &= u32::MAX >> (held.steps.leading_zeros() + 1).min(31);
                    if held.hours < SITS * step_h {
                        held.steps = 0;
                    }
                }
            }
        }
        let after: Vec<bool> = (0..self.crafts.len())
            .map(|c| self.masters(c) > 0)
            .collect();
        let which = |from: bool| {
            (0..after.len())
                .filter(|c| before[*c] == from && after[*c] != from)
                .collect()
        };
        LoreYear {
            lost: which(true),
            found: which(false),
        }
    }

    /// `hours` of head `i` at craft `c`, of which each hour is worth `shows` of one beside a master.
    #[allow(clippy::too_many_arguments)]
    fn learn(
        &mut self,
        c: usize,
        i: usize,
        hours: f64,
        step_h: f64,
        shows: f64,
        seed: WorldSeed,
        at: (i64, &str),
    ) {
        let steps = self.crafts[c].steps;
        let head = &mut self.heads[i];
        let missing = u32::from(steps) - head.held[c].steps.count_ones();
        if missing == 0 || !(hours > 0.0) {
            return;
        }
        let chance = 1.0 - math::exp(-hours * shows / (step_h * f64::from(missing)));
        let mut got = 0;
        for s in 0..u32::from(steps) {
            if head.held[c].steps & (1 << s) == 0
                && det_unit(seed, D_LORE, (at.0, at.1, head.id, c as u64, u64::from(s))) < chance
            {
                head.held[c].steps |= 1 << s;
                got += 1;
            }
        }
        // What a head keeps of the hours is what it understood of them.
        head.held[c].hours += if shows >= 1.0 {
            hours
        } else {
            step_h * f64::from(got)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folk() -> Folk {
        Folk {
            card: MindCard::default(),
            grown_y: 18.0,
            half_y: 5.0,
            free_h: 1500.0,
        }
    }

    fn one_craft(heads: u64, masters: u64) -> Crafts {
        let craft = Craft {
            name: "pots".into(),
            steps: 5,
            step_h: 100.0,
            asked_h: 10.0,
            thing_half_y: 5.0,
            after: vec![],
        };
        let whole = craft.whole();
        Crafts {
            crafts: vec![craft],
            heads: (0..heads)
                .map(|i| Knower {
                    id: i,
                    home: (i / 5) as u32,
                    age_y: if i % 5 < 2 { 35.0 } else { 9.0 },
                    held: vec![if i < masters {
                        Held {
                            steps: whole,
                            hours: 5000.0,
                        }
                    } else {
                        Held::default()
                    }],
                })
                .collect(),
            things: vec![0.0],
        }
    }

    #[test]
    fn a_master_with_pupils_hands_his_craft_on() {
        let mut s = one_craft(30, 1);
        for y in 0..9 {
            s.year_of_lore(&[true], &folk(), WorldSeed(1), y);
            s.heads.iter_mut().for_each(|h| h.age_y += 1.0);
        }
        assert!(s.masters(0) > 1, "{}", s.masters(0));
    }

    #[test]
    fn it_dies_with_the_last_who_could() {
        let mut s = one_craft(30, 1);
        s.heads.remove(0);
        let y = s.year_of_lore(&[true], &folk(), WorldSeed(1), 0);
        assert_eq!((y.lost, y.found), (vec![0], vec![]));
        assert_eq!(s.masters(0), 0);
    }

    /// Without free hours nobody teaches, whatever he knows.
    #[test]
    fn lessons_are_paid_in_hours() {
        let mut s = one_craft(30, 1);
        for y in 0..9 {
            s.year_of_lore(
                &[true],
                &Folk {
                    free_h: 0.0,
                    ..folk()
                },
                WorldSeed(1),
                y,
            );
        }
        assert_eq!(s.heads.iter().filter(|h| h.held[0].steps != 0).count(), 1);
        assert_eq!(split_lessons(4.0, 0, 1.0), 0.0);
        assert!(split_lessons(4.0, 4, 1.0) > split_lessons(4.0, 4, 0.0));
    }
}
