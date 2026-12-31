//! What a people knows how to do. Knowledge lies in heads, and a little of it in things: a craft is a row of steps, each of
//! which somebody had to be shown or had to find. It costs hours, those of the teacher and those of the pupil, and both have
//! only what their food leaves them. Who dies takes his steps along; what the last one took is gone until somebody learns it
//! from the neighbours, reads it off a thing that is left, or finds it anew.
//!
//! Where people live one by one the lessons of a day are those of `we_sim::learning`, by [`split_lessons`]. Where nobody
//! looks, the same lessons are counted for a circle, the people who meet without a journey: [`Craft::lost_y`] says how often
//! its last master dies without an heir. It was checked against circles lived head by head (DECISIONS).

use serde::{Deserialize, Serialize};
use we_contracts::world::MindCard;
use we_core::math;

/// \[A\] The part of his free hours one gives to those who learn from him.
const TEACHES: f64 = 0.25;
/// \[A\] Hours a year at one craft that keep a head busy with nothing else.
const FULL_YEAR_H: f64 = 2000.0;
/// \[A\] The part of a craft that no eye sees: how much, how long, why, what comes after. It has to be told.
const UNSEEN: f64 = 0.5;
/// \[A\] What a pupil guesses of the unseen when nobody can tell him, over what he learns when it is told.
const GUESSED: f64 = 0.05;
/// \[A\] Pupils a master has at a time.
const PUPILS: f64 = 2.0;
/// \[A\] The part of a people that is of an age to learn.
const YOUNG: f64 = 0.25;
/// \[A\] Years that one who begins to learn has before him, and those a master works, for a kind that is grown at
/// [`GROWN_Y`].
const AHEAD_Y: f64 = 45.0;
const WORKS_Y: f64 = 30.0;
const GROWN_Y: f64 = 18.0;
/// A craft that would last so long is not lost.
const NEVER_Y: f64 = 1e9;
/// Heirs one master leaves over those his hours pay for, and the part of his years that the lessons of an heir take out of
/// them: fitted to circles lived head by head, 525 cases of 200 circles each over 1000 years.
const HEIRS: f64 = 1.97;
const LATE: f64 = 0.71;
/// \[A\] A step sits while so much of the hours it took is left in the head.
pub const SITS: f64 = 0.1;
/// \[A\] The part of his free hours in which one tries what nobody has shown him.
const TRIES: f64 = 0.05;
/// \[A\] Hours of trying, of all who try, in which somebody stumbles on one step of the simplest craft; every tier asks for so
/// many times more, for there is more that does not work.
const FIND_H: f64 = 3.3e10;
const HARDER: f64 = 1.8;
/// \[A\] Hours of work that show a better way of what one can do, over those of trying that find a craft nobody has.
const AT_WORK: f64 = 0.02;
/// \[A\] What one better way adds to the work, and the most they all add.
const FINER: f64 = 0.05;
const FINEST: f64 = 0.4;
/// \[A\] Hours of a trade in the head of one who has lived by it for years, to whom the tables of work belong, over those it is
/// learned in; how the hand grows with them, by the power law of practice; and the poorest and the best hand.
const OLD_HAND: f64 = 14.0;
const PRACTICE: f64 = 0.2;
const HANDS: (f64, f64) = (0.3, 1.2);

/// \[NEW\] What a thing is worth at most to people who could make it themselves, against the work of a master in it: who never
/// learned it needs so many times his hours.
pub const SELF_MADE: f64 = 1.0 / HANDS.0;
/// \[A\] What an hour over a finished thing shows of how it was made, over an hour of trying without one.
const THING_SHOWS: f64 = 100.0;

/// How much and how well one does with so many hours in his head of a trade that is learned in `whole_h`, 1 = one who has
/// lived by it for years. The hours he worked badly and slowly are what he has paid for it. A trade without a craft has nothing
/// to learn (`whole_h` is infinite).
pub fn hand(hours: f64, whole_h: f64) -> f64 {
    if !whole_h.is_finite() {
        return 1.0;
    }
    let share = hours.max(0.0) / (OLD_HAND * whole_h).max(1.0);
    math::powf(share, PRACTICE).clamp(HANDS.0, HANDS.1)
}

/// What so many better ways of a craft make of its work, 1 = without any.
pub fn better(ways: u8) -> f64 {
    1.0 + (FINER * f64::from(ways)).min(FINEST)
}

/// What an hour of lessons leaves in the pupil, 0..1: what is seen passes to anybody, the unseen only in words. A kind that
/// cannot say what it does has to guess half of every craft.
pub fn gets_across(words: f64) -> f64 {
    let words = words.clamp(0.0, 1.0);
    let clear = words + (1.0 - words) * GUESSED;
    1.0 / (1.0 - UNSEEN + UNSEEN / clear)
}

/// Hours each of `pupils` gets of a teacher with so many free hours. Words reach all at once, a hand shows one at a time.
pub fn split_lessons(free_h: f64, pupils: usize, words: f64) -> f64 {
    lesson(free_h, pupils as f64, words)
}

fn lesson(free_h: f64, pupils: f64, words: f64) -> f64 {
    if !(pupils > 0.0) {
        return 0.0;
    }
    free_h.max(0.0) * TEACHES / math::powf(pupils, 1.0 - 0.5 * words)
}

/// One craft: what it asks of the heads that keep it.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Craft {
    /// Steps it is made of. All of them are needed.
    pub steps: u8,
    /// Hours beside one who knows till one step sits.
    pub step_h: f64,
    /// Hours of it a year that one inhabitant asks for.
    pub asked_h: f64,
    /// Years after which half of its things are gone.
    pub thing_half_y: f64,
}

/// What the kind and the food give to learning.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Folk {
    pub card: MindCard,
    pub grown_y: f64,
    /// Years in which a man loses half of what he does not use.
    pub half_y: f64,
    /// Hours a year that food, sleep and the household leave to one head.
    pub free_h: f64,
}

impl Folk {
    /// Years this kind lives through while man lives through one.
    fn slow(&self) -> f64 {
        (self.grown_y / GROWN_Y).max(0.01)
    }
}

impl Craft {
    /// Hours of lessons of the whole craft.
    pub fn whole_h(&self) -> f64 {
        f64::from(self.steps) * self.step_h
    }

    /// Those who live by the craft in a circle of so many people: at least one, who does it beside other work.
    pub fn masters(&self, people: f64, f: &Folk) -> f64 {
        let each = FULL_YEAR_H.min(f.free_h * (1.0 - TEACHES)).max(1.0);
        (people * self.asked_h / each).max(1.0)
    }

    /// The hands it takes in a circle of so many people, where all its crafts ask for so many hours a year of a head. Those
    /// who live by a craft are fed by what the others have left: where all ask for more than that, each has fewer masters.
    /// Whoever does some of it teaches, also when it does not fill his year.
    pub fn hands(&self, people: f64, all_asked_h: f64, f: &Folk) -> f64 {
        let fed = (f.free_h / all_asked_h).min(1.0);
        Craft {
            asked_h: self.asked_h * fed,
            ..*self
        }
        .masters(people, f)
        .ceil()
    }

    /// Years a pupil of a master needs.
    fn learns_y(&self, f: &Folk) -> f64 {
        let words = f.card.words;
        let hours = lesson(f.free_h, PUPILS, words) * gets_across(words) * f.card.learns;
        self.whole_h() / hours.max(1e-9)
    }

    /// How many times a year a circle of `people` loses the craft: the last who could do it dies and has no heir. Few people
    /// have few masters; who has few free hours or few words to teach in has no heirs in time, however many he is. `busy` =
    /// the hands that all crafts of the circle take: who has more than one in his hands shares his lessons out among them.
    pub fn lost_y(&self, people: f64, busy: f64, f: &Folk) -> f64 {
        let slow = f.slow();
        let (ahead, works) = (AHEAD_Y * slow, WORKS_Y * slow);
        let masters = self.masters(people, f).ceil();
        let pupils = (people * YOUNG / masters).min(PUPILS);
        let grown = people * (1.0 - 2.0 * YOUNG);
        let y = self.learns_y(f) * (busy / grown.max(1e-9)).max(1.0);
        // Heirs of one master in a year, and the years a head keeps what it has no work for.
        let heirs = pupils * HEIRS * (1.0 - LATE * y / ahead).max(0.0) / y;
        let kept_y = f.half_y * f.card.keeps() * math::log2(1.0 / SITS);
        // The number of those who know it goes up by an heir and down by a death: the mean years till it stands at none,
        // summed over the numbers it can stand at on the way.
        let (mut term, mut years, mut n) = (works, works, 1.0);
        while n < grown && term > 1e-7 * years && years < NEVER_Y {
            let more = n + 1.0;
            let gone = more / works + (more - masters).max(0.0) / kept_y;
            term *= n.min(masters) * heirs / gone;
            years += term;
            n = more;
        }
        1.0 / years
    }

    /// The part of the circles of a land that has the craft where each loses it so often and has it again from the others
    /// `roads` times a year. 0 = it dies out in all of them, however wide the land is.
    pub fn spread(&self, people: f64, busy: f64, f: &Folk, roads: f64) -> f64 {
        (1.0 - self.lost_y(people, busy, f) / roads.max(1e-12)).max(0.0)
    }

    /// Hours of trying that it takes to find the craft where nobody can show it; `tier` = how far it is from bare hands.
    pub fn find_h(&self, tier: u8) -> f64 {
        f64::from(self.steps) * FIND_H * math::powi(HARDER, i32::from(tier))
    }

    /// The same craft with so many steps found at the work. A better way is a step more to learn.
    #[must_use]
    pub fn finer(&self, more: u8) -> Craft {
        Craft {
            steps: self.steps.saturating_add(more),
            ..*self
        }
    }

    /// Hours of work of all who do it, in which they find the next better way after so many.
    pub fn finer_h(&self, tier: u8, more: u8) -> f64 {
        self.find_h(tier) * AT_WORK * math::powi(HARDER, i32::from(more))
    }

    /// What an hour of trying is worth so many years after the last who knew the craft: its things tell of it until they are
    /// gone. None = nobody ever knew it.
    pub fn told_by_things(&self, since_y: Option<f64>) -> f64 {
        since_y.map_or(1.0, |y| {
            1.0 + (THING_SHOWS - 1.0) * math::powf(0.5, y / self.thing_half_y)
        })
    }
}

/// Hours a year in which so many people try what nobody has shown them. The trials of many add up as far as they can tell each
/// other of them.
pub fn tries_h(people: f64, f: &Folk) -> f64 {
    let told = gets_across(f.card.words) * f.card.learns;
    people * (1.0 - 2.0 * YOUNG) * f.free_h * TRIES * told
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folk(words: f64, free_h: f64) -> Folk {
        Folk {
            card: MindCard {
                words,
                ..MindCard::default()
            },
            grown_y: 18.0,
            half_y: 5.0,
            free_h,
        }
    }

    fn craft(steps: u8) -> Craft {
        Craft {
            steps,
            step_h: 150.0,
            asked_h: 10.0,
            thing_half_y: 5.0,
        }
    }

    #[test]
    fn a_craft_lives_where_many_have_time_to_teach_it() {
        let lost =
            |steps, people, words, free| craft(steps).lost_y(people, 1.0, &folk(words, free));
        assert!(lost(8, 60.0, 1.0, 400.0) > lost(8, 500.0, 1.0, 400.0));
        assert!(lost(14, 120.0, 1.0, 1500.0) > lost(4, 120.0, 1.0, 1500.0));
        assert!(lost(8, 60.0, 1.0, 400.0) > lost(8, 60.0, 1.0, 1500.0));
        // A thousand years in a circle of 500: with words it stays, without them no number of masters holds it.
        assert!(lost(8, 500.0, 1.0, 400.0) * 1000.0 < 0.1);
        assert!(lost(8, 500.0, 0.1, 400.0) * 1000.0 > 3.0);
        // The band where few heads were counted to hold it: 120 people with half the words, 2.4 losses in 1000 years.
        assert!((1.0..4.0).contains(&(lost(8, 120.0, 0.5, 400.0) * 1000.0)));
        // Sixty people cannot keep forty crafts at once.
        let (c, f) = (craft(8), folk(1.0, 400.0));
        assert!(c.lost_y(60.0, 40.0, &f) > 2.0 * c.lost_y(60.0, 4.0, &f));
    }

    #[test]
    fn it_comes_back_along_the_roads_or_dies_everywhere() {
        let (c, f) = (craft(14), folk(1.0, 400.0));
        assert_eq!(c.spread(60.0, 1.0, &f, 1.0e-3), 0.0);
        assert!(c.spread(60.0, 1.0, &f, 1.0) > 0.9);
    }

    #[test]
    fn work_makes_the_hand_and_the_craft_better_and_longer_to_learn() {
        let smith = |h: f64| hand(h, 1000.0);
        assert!(smith(0.0) < smith(1000.0) && smith(1000.0) < smith(14_000.0));
        assert!((smith(14_000.0) - 1.0).abs() < 1e-12 && smith(1e9) == 1.2);
        assert!(hand(1000.0, 400.0) > smith(1000.0) && hand(0.0, f64::INFINITY) == 1.0);
        assert!(better(0) == 1.0 && better(3) > better(2) && better(200) == better(100));
        let (c, f) = (craft(8), folk(1.0, 400.0));
        assert!(c.finer(4).lost_y(120.0, 1.0, &f) > c.lost_y(120.0, 1.0, &f));
        assert!(c.finer_h(2, 1) > c.finer_h(2, 0) && c.finer_h(2, 0) < c.find_h(2));
    }

    #[test]
    fn lessons_are_paid_in_hours_and_said_in_words() {
        assert_eq!(split_lessons(4.0, 0, 1.0), 0.0);
        assert_eq!(split_lessons(0.0, 3, 1.0), 0.0);
        assert!(split_lessons(4.0, 4, 1.0) > split_lessons(4.0, 4, 0.0));
        assert_eq!(gets_across(1.0), 1.0);
        assert!(gets_across(0.0) < 0.1);
    }

    #[test]
    fn a_thing_that_is_left_tells_how_it_was_made() {
        let c = craft(4);
        assert_eq!(c.told_by_things(None), 1.0);
        assert!(c.told_by_things(Some(1.0)) > 50.0);
        assert!(c.told_by_things(Some(200.0)) < 1.01);
        assert!(c.find_h(4) > 4.0 * c.find_h(0));
    }
}
