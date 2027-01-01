//! \[NEW\] The order of a whole people over the ages, by the law of power (`crate::power`): its bread, its armed and its robbers
//! as those of a mean land, how far such a land follows the seat of the lands around it, and the wars that pay among them. A
//! war, a time of want and a fall come out of the years themselves; no draw makes them.
//!
//! The chronicle takes steps longer than a life, so each step lives its years here, in leaps where nothing but the number of the people moves.
use crate::geo::Feeds;
use crate::people;
use crate::power::{at_hand, battle, campaign, chance, following, rules, walls, Hold, Quarrel};
use crate::tech::{tech, tier_at};
use std::sync::LazyLock;
use we_core::math;

/// \[A\] Days of way from a land to the next.
const NEAR_D: f64 = 3.0;
/// \[A\] Spread of the logarithm of the forces of two neighbours: one has good land and many sons, the other a bad year.
const UNEQUAL: f64 = 0.6;
/// The neighbours of a land are looked at in so many classes of force, and every so many years.
const CLASSES: usize = 8;
const LOOKS_Y: u32 = 8;
/// The holds are calm when nothing in them moves by more than this part in a year. Then the years are counted in leaps, each
/// of which changes the people by this logarithm at most.
const CALM: f64 = 2.0e-4;
const LEAP: f64 = 0.05;

/// The force of a neighbour against another by class.
static FORCES: LazyLock<[f64; CLASSES]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let z = math::norm_inv((i as f64 + 0.5) / CLASSES as f64);
        math::exp(UNEQUAL * z)
    })
});

/// The wars of a year, for each land.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
struct Wars {
    /// Part of the lands that is come for.
    part: f64,
    /// Part of the armed that falls, and needs a head that the hosts eat.
    fell: f64,
    eats: f64,
}

/// How a mean land of a people is held.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Order {
    pub hold: Hold,
    /// How far it follows the seat of the lands around it, 0..1.
    pub whole: f64,
    /// Part of the lands that war came to in the last year.
    pub wars: f64,
}

/// What years did to a people.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Years {
    pub people: f64,
    /// What a head ate of its need in the last of them.
    pub fed: f64,
    /// Part of the people that fell in wars or to robbers, summed over them.
    pub slain: f64,
}

impl Order {
    /// Nobody has a lord yet: a land follows nobody but itself.
    pub fn free() -> Order {
        Order {
            hold: Hold::free(),
            whole: 1.0 / rules().span,
            wars: 0.0,
        }
    }

    /// The order of a people that lived otherwise so far, by how peaceful it was.
    pub fn after(calm: f64) -> Order {
        Order {
            hold: Hold::settled(),
            whole: calm.max(1.0 / rules().span),
            wars: 0.0,
        }
    }

    /// How safe the roads and the fields are, 0..1.
    pub fn calm(&self) -> f64 {
        self.whole * self.hold.order()
    }

    /// The armed of the lands around that come to a land when its seat calls, for each of its own.
    fn others(&self, near: f64) -> f64 {
        self.whole * (rules().span - 1.0) * near
    }

    /// The wars that pay in a year: a ruler goes to war with a neighbour whom he is strong enough to dare, when he has the
    /// bread for the season and the land is worth it. Want makes bread dearer, so it makes war.
    fn wars(&self, tier: usize, near: f64) -> Wars {
        let (r, h) = (rules(), &self.hold);
        let host = h.armed * (1.0 + self.others(near));
        let eats = campaign(tier, host, NEAR_D);
        let mut out = Wars::default();
        if h.store * (1.0 + self.others(near)) < eats {
            return out;
        }
        let behind = walls(tech(tier_at(tier)).urban);
        let heeds = following((1.0 + self.others(near)) / behind);
        for force in FORCES.iter() {
            let ratio = force / behind;
            // Rulers dare from one to twice the force of the other (`power::dares_from`).
            let dare = (ratio - 1.0).clamp(0.0, 1.0);
            if dare <= 0.0 {
                continue;
            }
            let quarrel = Quarrel {
                ratio,
                dues: h.dues * if heeds < r.breaks_off { 0.0 } else { heeds },
                loot: h.store,
                host,
                tier,
                days: NEAR_D,
                lack: h.unpaid,
                grudge: false,
            };
            if quarrel.worth() <= 0.0 {
                continue;
            }
            let part = dare / CLASSES as f64;
            let win = chance(ratio);
            let (won, lost) = (battle(ratio, 0.0).fell, battle(ratio, 1.0).fell);
            let fell = win * (won.0 + won.1) + (1.0 - win) * (lost.0 + lost.1);
            out.part += part;
            out.fell += part * fell;
            out.eats += part * eats;
        }
        out
    }

    /// So many years of so many people on a land that feeds them so, with this part of its usual harvest.
    pub fn live(
        &mut self,
        people: f64,
        land: &Feeds,
        harvest: f64,
        (tier, pace): (usize, f64),
        years: f64,
    ) -> Years {
        let (r, near) = (rules(), at_hand(tier, NEAR_D));
        let behind = walls(tech(tier_at(tier)).urban);
        let (mut n, mut fed, mut slain) = (people, 0.0, 0.0);
        let mut wars = Wars::default();
        // The growth of the last year, if nothing else moved in it.
        let mut before: Option<f64> = None;
        let mut left = years.round().max(1.0);
        let mut looks = 0;
        while left >= 1.0 {
            if looks == 0 {
                wars = self.wars(tier, near);
                self.wars = wars.part;
                looks = LOOKS_Y;
            }
            looks -= 1;
            let had = *self;
            let others = self.others(near);
            let won = people::fed_on(n, land.keeps, land.most, self.hold.order() * harvest);
            let help = self.hold.armed * others;
            let y = self.hold.live(won, help, 0.0, 0.0, pace);
            // Who is not paid does not come, and nobody follows a seat that cannot call them.
            let heeds = if self.hold.unpaid >= r.unpaid_ends {
                0.0
            } else {
                following(others / behind)
            };
            self.whole += r.follows * (heeds - self.whole);
            self.whole = self.whole.max(1.0 / r.span);
            let spared = y.spared * (1.0 - self.hold.armed * wars.fell);
            self.hold.lose(wars.fell);
            self.hold.store = (self.hold.store - wars.eats).max(0.0);
            let up = math::ln((people::growth(y.fed, pace) * spared).max(1e-6));
            n *= math::exp(up);
            slain += 1.0 - spared;
            fed = y.fed;
            left -= 1.0;
            let moved = |a: f64, b: f64| (a - b).abs() / b.abs().max(1e-3);
            let moves = moved(self.hold.armed, had.hold.armed)
                .max(moved(self.hold.robbers, had.hold.robbers))
                .max(moved(self.whole, had.whole));
            if moves > CALM {
                before = None;
                continue;
            }
            // The holds stand as the number of the people lets them. It alone still moves, each year by so much of the last.
            let falls = before.map_or(1.0, |b| if b == 0.0 { 0.0 } else { up / b });
            if before.is_none() || !(0.0..1.05).contains(&falls) {
                before = Some(up);
                continue;
            }
            let far = (LEAP / up.abs().max(1e-12)).min(left).floor();
            let sum = if (1.0 - falls).abs() < 1e-6 {
                far
            } else {
                falls * (1.0 - math::powf(falls, far)) / (1.0 - falls)
            };
            n *= math::exp((up * sum).clamp(-LEAP, LEAP));
            slain += (1.0 - spared) * far;
            left -= far;
            before = None;
            looks = 0;
        }
        Years {
            people: n,
            fed,
            slain,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn land(keeps: f64) -> Feeds {
        Feeds {
            keeps,
            most: 1.6,
            near: 1.0e-8,
        }
    }

    #[test]
    fn lands_come_together_in_plenty_and_fall_apart_in_want() {
        let mut o = Order::free();
        let good = o.live(1.0e6, &land(1.0e7), 1.0, (3, 1.0), 1000.0);
        assert!(
            o.whole > rules().breaks_up && good.people > 5.0e6,
            "{o:?} {good:?}"
        );
        let calm = o.calm();
        let bad = o.live(good.people, &land(1.0e7), 0.4, (3, 1.0), 12.0);
        assert!(
            bad.people < 0.8 * good.people && o.calm() < calm,
            "{o:?} {bad:?}"
        );
    }

    #[test]
    fn a_step_is_its_years() {
        let (mut a, mut b) = (Order::free(), Order::free());
        let whole = a.live(1.0e6, &land(1.0e7), 1.0, (2, 1.0), 80.0).people;
        let half = b.live(1.0e6, &land(1.0e7), 1.0, (2, 1.0), 40.0).people;
        let parts = b.live(half, &land(1.0e7), 1.0, (2, 1.0), 40.0).people;
        assert!((whole / parts - 1.0).abs() < 0.01);
    }
}
