//! \[NEW\] The germs of a land in the counts that name nobody: a province of the history, a state, an age of the chronicle. The
//! law is that of every body (`we_body::contagion`); here is what a land is to a germ, and what its dead are to the count of
//! the people. A table of life holds the germs of the mean year. So a year takes from the people what its germs killed over
//! their mean, and gives back what they killed under it: an outbreak is a loss, and on the mean of the years nobody dies
//! twice.
use crate::people;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;
use we_body::contagion::{years_of_all, Abroad, Crowd, Held, Toll, TRODDEN_KM2, VISITS_YEAR};
use we_body::illness::{default_illnesses, IllnessSpec};
use we_body::types::IllnessId;
use we_core::math;

/// The germs of the world, read once.
static GERMS: LazyLock<BTreeMap<IllnessId, IllnessSpec>> = LazyLock::new(default_illnesses);

/// \[A\] People of a common village; kept beasts for a head; wild ones on a km2 that a germ could come from.
const VILLAGE: f64 = 300.0;
const BEASTS: f64 = 0.5;
const WILD_KM2: f64 = 100.0;
/// \[A\] Years over which the dead of the germs are part of the table of life.
const MEMORY_Y: f64 = 100.0;
/// \[A\] The dead of a year, a share of the people, that are remembered as a plague.
pub const OUTBREAK: f64 = 0.02;

/// A germ in a land.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Germ {
    pub held: Held,
    /// Share of the people who were ill of it on a day of the last year.
    pub sick: f64,
}

/// What goes round among the people of a land and what they remember of it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Plague {
    pub germs: BTreeMap<IllnessId, Germ>,
    /// Share of the people whom germs kill in a mean year.
    pub mean: f64,
}

/// The dead of some years, shares of the people.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Dead {
    pub all: f64,
    /// Over those of as many mean years; below 0 in good ones.
    pub over: f64,
}

/// The people of a land as a germ finds them. `fed`: what a head eats of its need; `pace`: `people::pace`.
pub fn land(people: f64, fed: f64, pace: f64, clean_water: bool) -> Crowd {
    Crowd {
        people,
        place: VILLAGE,
        births: people::births_deaths(fed).0 * pace,
        visits: VISITS_YEAR,
        beasts: BEASTS,
        wild: WILD_KM2 * TRODDEN_KM2,
        air_c: None,
        strength: fed.min(1.0),
        clean_water,
    }
}

impl Plague {
    /// A land that has lived with its germs for long.
    pub fn settled(crowd: &Crowd) -> Plague {
        let germs = GERMS.iter().filter(|(_, s)| s.goes_round());
        Plague {
            germs: germs
                .map(|(id, s)| {
                    let held = Held::settled(s, crowd, Abroad::default());
                    let sick = held.ill / crowd.people.max(1.0);
                    (*id, Germ { held, sick })
                })
                .collect(),
            mean: 0.0,
        }
    }

    /// The germs live on for so many years among a crowd. Strangers carry in what goes round in the lands `near`.
    pub fn tolls(
        &mut self,
        crowd: &Crowd,
        near: &[&Plague],
        years: f64,
        dice: impl Fn(&str, u64) -> f64,
    ) -> BTreeMap<IllnessId, Toll> {
        let abroad = |id: IllnessId| -> Abroad {
            let of = near.iter().filter_map(|o| o.germs.get(&id));
            of.fold(Abroad::default(), |a, x| Abroad {
                ill: a.ill + x.sick / near.len() as f64,
                held: a.held || x.held.ill > 0.0,
            })
        };
        let mut held = self.germs.iter().map(|(id, x)| (*id, x.held)).collect();
        let tolls = years_of_all(&GERMS, crowd, abroad, &mut held, years, dice);
        self.germs = held
            .into_iter()
            .map(|(id, held)| {
                let ill = tolls.get(&id).map_or(0.0, |t| t.ill);
                let sick = ill / crowd.people.max(1.0);
                (id, Germ { held, sick })
            })
            .collect();
        tolls
    }

    /// The same, and what it means for the count of the people.
    pub fn live(
        &mut self,
        crowd: &Crowd,
        near: &[&Plague],
        years: f64,
        dice: impl Fn(&str, u64) -> f64,
    ) -> Dead {
        if !(crowd.people >= 1.0 && years > 0.0) {
            return Dead::default();
        }
        let first = self.mean == 0.0;
        let tolls = self.tolls(crowd, near, years, dice);
        let part = |x: f64| (x / crowd.people).clamp(0.0, 1.0);
        let all = part(tolls.values().map(|t| t.deaths).sum());
        let usual = part(tolls.values().map(|t| t.usual).sum()) / years;
        // Who counts from here on takes the dead that come every year for those of the table.
        if first && all / years < OUTBREAK {
            self.mean = usual;
        }
        let over = all - self.mean * years;
        self.mean += (all / years - self.mean) * (years / MEMORY_Y).min(1.0);
        Dead { all, over }
    }
}

/// Shares of the people whom germs kill in a mean year of a village in a land that never loses them: those a body meets once
/// in its life, so mostly as a child, and those that come again.
pub fn usual_dead() -> (f64, f64) {
    static USUAL: LazyLock<(f64, f64)> = LazyLock::new(|| {
        const YEARS: u64 = 1000;
        let crowd = land(VILLAGE, people::even_fed(), 1.0, false);
        let wide = Plague::settled(&Crowd {
            // As many as hold every germ that people can hold.
            people: 1.0e7,
            ..crowd
        });
        let mut here = Plague::settled(&crowd);
        let (mut once, mut again) = (0.0, 0.0);
        for y in 0..YEARS {
            // Evenly spread numbers: a mean, no history.
            let dice = |name: &str, k: u64| {
                let at = (y * 3 + k) as f64 * 0.618_033_988_749_895 + name.len() as f64 * 0.37;
                at - math::floor(at)
            };
            for (id, toll) in here.tolls(&crowd, &[&wide], 1.0, dice) {
                let dead = toll.deaths / crowd.people / YEARS as f64;
                match GERMS.get(&id).and_then(|s| s.immunity_days) {
                    None => once += dead,
                    Some(_) => again += dead,
                }
            }
        }
        (once, again)
    });
    *USUAL
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dead over the mean come to nothing over the years, and an outbreak takes many at once.
    #[test]
    fn germs_take_no_more_than_the_table_on_the_mean() {
        let crowd = land(2.0e6, people::even_fed(), 1.0, false);
        let mut here = Plague::settled(&crowd);
        let far = here.clone();
        let (mut all, mut over) = (0.0, 0.0);
        for y in 0..3000u64 {
            let dice = |name: &str, k: u64| crate::rngx::unit(7, y * 97 + k, name.len() as u64);
            let dead = here.live(&crowd, &[&far], 1.0, dice);
            all += dead.all;
            over += dead.over;
        }
        assert!(all > 1.0, "germs killed {all} of a people in 3000 years");
        assert!(over.abs() < 0.1 * all, "{over} over a mean of {all}");
    }

    #[test]
    fn a_table_of_life_has_room_for_the_usual_dead() {
        let (once, again) = usual_dead();
        let (_, dead) = people::births_deaths(people::even_fed());
        assert!(
            once > 0.0 && again > 0.0 && once + again < 0.5 * dead,
            "{once} {again} of {dead}"
        );
    }
}
