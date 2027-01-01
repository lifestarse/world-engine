//! \[NEW\] The one law of how many live: births and deaths of a people follow from how it is fed. The yearly history, the
//! states and the settlements count their people by it, and the lives of the followed people end by its table.
//!
//! Ages are human years; a species goes through them at its own pace ([`pace`]).
use std::sync::LazyLock;
use we_core::math;

/// \[NEW\] Mortality at an age, per year (Siler 1979): `a1 exp(-b1 x) + a2 + a3 exp(b3 x)`, the young, the accidents of
/// every age, the old. Human years.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Siler {
    pub a1: f64,
    pub b1: f64,
    pub a2: f64,
    pub a3: f64,
    pub b3: f64,
}

impl Siler {
    /// The hazard summed from birth to age `x`.
    pub fn hazard_to(self, x: f64) -> f64 {
        self.a1 / self.b1 * (1.0 - math::exp(-self.b1 * x))
            + self.a2 * x
            + self.a3 / self.b3 * (math::exp(self.b3 * x) - 1.0)
    }
    /// Share of the born alive at age `x`.
    pub fn survival(self, x: f64) -> f64 {
        math::exp(-self.hazard_to(x))
    }
}

/// \[A\] A full body without medicine. The illnesses a settlement always has are in it, an outbreak is not. The old die as
/// among the hunter-gatherers of Gurven and Kaplan 2007.
const FULL: Siler = Siler {
    a1: 0.20,
    b1: 1.05,
    a2: 0.0055,
    a3: 1.3e-4,
    b3: 0.088,
};
/// \[A\] The houses of a people do not share alike: spread of the logarithm of what a head gets.
const SPREAD: f64 = 0.25;
/// \[A\] Below this part of its need a body wastes away.
const STARVES: f64 = 0.6;
/// \[A\] Deaths a year of those who starve; so much more often a hungry body dies of what a full one bears.
const STARVED_Y: f64 = 0.5;
const HUNGER_KILLS: f64 = 1.2;
/// \[A\] Births a year of a fed woman who has a partner, over her fertile years: 280 days of bearing, 330 of nursing and some
/// 570 of waiting.
const FED_BIRTHS_Y: f64 = 0.31;
/// \[A\] Part of the births that hunger takes from a hungry house; who starves bears none.
const HUNGER_BARS: f64 = 0.4;
/// Fertile years of a woman.
pub const FERTILE_Y: (f64, f64) = (16.0, 45.0);
/// Age at which a human is grown, years: the unit of [`pace`].
pub const GROWN_Y: f64 = 18.0;

/// The part of a people that gets less than its need, and the part that starves, where a head gets on average so many times
/// its need.
fn hungry(fed: f64) -> (f64, f64) {
    if !(fed > 0.0) {
        return (1.0, 1.0);
    }
    (below(1.0, fed), below(STARVES, fed))
}

/// The part of a people that gets less than `x` of its need, where a head gets on average `fed` of it.
fn below(x: f64, fed: f64) -> f64 {
    math::norm_cdf(math::ln(x / fed) / SPREAD + 0.5 * SPREAD)
}

/// The part of a people that starves where a head gets so many times its need.
pub fn starving(fed: f64) -> f64 {
    if fed > 0.0 {
        below(STARVES, fed)
    } else {
        1.0
    }
}

/// The mortality of a people that is fed so.
pub fn life_table(fed: f64) -> Siler {
    let (hungry, starved) = hungry(fed);
    let ill = 1.0 + HUNGER_KILLS * hungry;
    Siler {
        a1: FULL.a1 * ill,
        a2: FULL.a2 * ill + STARVED_Y * starved,
        ..FULL
    }
}

/// Births a year of a woman with a partner among a people that is fed so.
pub fn births_wed(fed: f64) -> f64 {
    births_of(hungry(fed))
}

fn births_of((hungry, starved): (f64, f64)) -> f64 {
    FED_BIRTHS_Y * (1.0 - HUNGER_BARS * hungry) * (1.0 - starved)
}

/// Middles of the quarter years of a life.
fn ages() -> impl Iterator<Item = f64> {
    (0..480).map(|i| 0.125 + 0.25 * f64::from(i))
}

/// Women with a partner for each head of an age: half are women, and their partnered share rises from 0 at 18 to 0.8 at 28,
/// as the marriage rule of the followed people makes it.
fn wed(age: f64) -> f64 {
    if (FERTILE_Y.0..FERTILE_Y.1).contains(&age) {
        0.5 * 0.8 * ((age - 18.0) / 10.0).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Births a year of a woman with a partner with which a people that dies so holds its number.
pub fn births_even(t: Siler) -> f64 {
    1.0 / (ages().map(|a| t.survival(a) * wed(a)).sum::<f64>() * 0.25)
}

/// A people whose births make up for its deaths.
struct Even {
    fed: f64,
    /// Mean life of the born, years.
    e0: f64,
    /// Deaths a year of a head of its ages from the ills of children and from age, in a full body.
    young: f64,
    old: f64,
    /// Women with a partner in their fertile years, for each head.
    wed: f64,
}

static EVEN: LazyLock<Even> = LazyLock::new(|| {
    let fed = math::bisect(|f| births_wed(f) - births_even(life_table(f)), 0.5, 2.0, 60);
    let t = life_table(fed);
    let e0 = ages().map(|a| t.survival(a)).sum::<f64>() * 0.25;
    let mean = |f: &dyn Fn(f64) -> f64| -> f64 {
        ages().map(|a| t.survival(a) * f(a)).sum::<f64>() * 0.25 / e0
    };
    Even {
        fed,
        e0,
        young: mean(&|a| FULL.a1 * math::exp(-FULL.b1 * a)),
        old: mean(&|a| FULL.a3 * math::exp(FULL.b3 * a)),
        wed: mean(&wed),
    }
});

/// The part of such a people that is grown.
pub fn grown_part() -> f64 {
    let t = even_table();
    let grown = ages().filter(|a| *a >= GROWN_Y);
    grown.map(|a| t.survival(a)).sum::<f64>() * 0.25 / EVEN.e0
}

/// What a head gets of its need where as many are born as die. It is above 1: the houses do not share alike.
pub fn even_fed() -> f64 {
    EVEN.fed
}

/// Mean life of the born in a people that neither grows nor shrinks, human years.
pub fn even_life_y() -> f64 {
    EVEN.e0
}

/// The mortality of such a people: the table of a life nobody knows the hunger of.
pub fn even_table() -> Siler {
    static T: LazyLock<Siler> = LazyLock::new(|| life_table(EVEN.fed));
    *T
}

/// Births and deaths of a year for each head of a people that is fed so. Its ages are those of an even one: a hungry year
/// does not change them.
pub fn births_deaths(fed: f64) -> (f64, f64) {
    let e = &*EVEN;
    let (hungry, starved) = hungry(fed);
    let ill = 1.0 + HUNGER_KILLS * hungry;
    let deaths = (e.young + FULL.a2) * ill + STARVED_Y * starved + e.old;
    (e.wed * births_of((hungry, starved)), deaths)
}

/// Human years a species that is grown at `maturity_y` lives through in one.
pub fn pace(maturity_y: f64) -> f64 {
    GROWN_Y / maturity_y.max(0.1)
}

/// How many times itself a people is after a year fed so, living at this pace.
pub fn growth(fed: f64, pace: f64) -> f64 {
    grown(births_deaths(fed), pace)
}

/// The same of a people whose births and deaths of a year are known.
pub fn grown((births, deaths): (f64, f64), pace: f64) -> f64 {
    math::exp((births - deaths) * pace)
}

/// Who is born and who dies of so many people in a year fed so, and who of the dead would have lived on a full table.
pub fn born_died(people: f64, fed: f64, pace: f64) -> (f64, f64, f64) {
    let (births, deaths) = births_deaths(fed);
    let rate = (births - deaths) * pace;
    // They change as they go through the year.
    let mean = if rate.abs() > 1e-9 {
        (math::exp(rate) - 1.0) / rate
    } else {
        1.0
    };
    let of = |rate: f64| people * rate * pace * mean;
    let hungry = (deaths - births_deaths(EVEN.fed).1).max(0.0);
    (of(births), of(deaths), of(hungry))
}

/// How a people is fed on land that keeps `keeps` of it, in a year whose harvest is so many times the usual one: twice as
/// many get half as much each. `most` is what the hands of a head win where land is free.
pub fn fed_on(people: f64, keeps: f64, most: f64, harvest: f64) -> f64 {
    let each = if people > 0.0 {
        (EVEN.fed * keeps / people).min(most)
    } else {
        most
    };
    each * harvest
}

/// A people so many years later, on land that keeps `keeps` of it.
pub fn after(people: f64, keeps: f64, most: f64, pace: f64, years: f64) -> f64 {
    let mut n = people;
    let mut left = years;
    while left > 0.0 && n > 0.0 {
        let step = left.min(1.0);
        let up = math::powf(growth(fed_on(n, keeps, most, 1.0), pace), step);
        n *= up;
        // It holds still from here on.
        if (up - 1.0).abs() < 1e-7 {
            break;
        }
        left -= step;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hunger_kills_and_plenty_grows() {
        let even = even_fed();
        assert!((even - 1.0835).abs() < 1e-3, "{even}");
        assert!((even_life_y() - 32.04).abs() < 0.05, "{}", even_life_y());
        assert!((growth(even, 1.0) - 1.0).abs() < 1e-3);
        let by = |f: f64| growth(f, 1.0) - 1.0;
        assert!((0.01..0.03).contains(&by(3.0)), "{}", by(3.0));
        assert!((-0.2..-0.05).contains(&by(0.8)), "{}", by(0.8));
        let rows: Vec<f64> = (1..30).map(|i| by(0.1 * f64::from(i))).collect();
        assert!(rows.windows(2).all(|w| w[0] <= w[1]));
        // Who is grown sooner lives faster.
        assert!(growth(3.0, pace(9.0)) > growth(3.0, 1.0));
    }

    #[test]
    fn a_people_ends_at_what_its_land_keeps() {
        for start in [10.0, 5000.0] {
            let n = after(start, 1000.0, 2.0, 1.0, 1500.0);
            assert!((n - 1000.0).abs() < 5.0, "{n}");
        }
    }
}
