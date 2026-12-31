//! \[NEW\] THE law of contagion: a germ goes from body to body where people live close, along the road with who comes
//! from outside, through the water they share, and out of beasts, kept and wild. Everybody who counts the sick reads it
//! here: a town day by day (`day`), a village far away, a province, a country or an age of a chronicle in one step
//! (`span`), and a body that met the sick (`hazard`). What a germ is stands in the table (`IllnessSpec`).
//!
//! What pays: the germ lives on the bodies of its hosts. A body that threw it off is safe for a time, the safety runs
//! out (`IllnessSpec::immunity_days`) and leaves with the dead, and the newborn have none. So a germ burns up its own
//! food: a small group loses it and a large one keeps it (`holds_from`).
use crate::illness::{IllnessSeason, IllnessSpec, ILL_DAY_MIN};
use crate::types::IllnessId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;
use we_checks::resolve::degree_of;
use we_core::math;
use we_core::rng::dist::{normal_from_unit, poisson_from_unit};
use we_core::scale::Degree;
use we_core::time::STD_YEAR_MIN;

/// Standard days of a standard year.
pub const YEAR_DAYS: f64 = STD_YEAR_MIN as f64 / ILL_DAY_MIN;
/// Days of closeness (a third of a day at one place, a night under one roof) a person of a place of 1000 has with
/// others in a day: his house and a little of the street \[A\].
const CLOSE_DAYS: f64 = 4.0;
/// People who drink of one well or one reach of a stream \[A\].
const WELL_PEOPLE: f64 = 250.0;
/// Chance that one who carries a germ of the water fouls his well on a warm day \[A\].
const FOULS: f64 = 0.004;
/// Days of a stay among others that a person has in a year, where a road or a path leads to them \[A\].
pub const VISITS_YEAR: f64 = 4.0;
/// Ground on which a person comes close to the beasts that live there, km2 a day: a kilometre of way, a metre on each
/// side of it \[A\].
pub const TRODDEN_KM2: f64 = 0.002;
/// Standard deviations by which the sick of a settled germ must stand above none, for it not to go out \[A\]: three.
const KEEPS_SIGMA: f64 = 3.0;
/// The most steps of a span.
const STEPS_MAX: f64 = 256.0;

/// People close together give each other more: (people / 1000)^(1/4), 0.25..=2. \[unverified\]
pub fn crowding(people: f64) -> f64 {
    math::powf(people.max(0.0) / 1000.0, 0.25).clamp(0.25, 2.0)
}

/// Share of the people who fall ill in one outbreak, z = 1 - exp(-R0 z) (Kermack and McKendrick); 0 for R0 <= 1.
pub fn final_size(r0: f64) -> f64 {
    if !(r0 > 1.0) {
        return 0.0;
    }
    let mut z = 1.0 - math::exp(-r0);
    // Near R0 = 1 the last digits go round in a ring and never come to rest: the turns left are those of the last ring.
    let (mut mark, mut since, mut wait) = (z, 0, 8);
    let mut left = 200;
    while left > 0 {
        left -= 1;
        let e = math::exp(-r0 * z);
        let f = 1.0 - e - z;
        let d = r0 * e - 1.0;
        let step = f / d;
        z -= step;
        if step.abs() < 1e-15 {
            break;
        }
        since += 1;
        if z == mark {
            left %= since;
        } else if since == wait {
            (mark, since, wait) = (z, 0, 2 * wait);
        }
    }
    z.clamp(0.0, 1.0)
}

/// What a group of people is to a germ.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Crowd {
    /// People among whom the germ goes round: a town, or a land whose places roads join.
    pub people: f64,
    /// People of the place one of them lives in: the town itself, or a common village of the land.
    pub place: f64,
    /// Born in a year, a share of the people.
    pub births: f64,
    /// Days of stay of strangers, for each of the people and a year (`VISITS_YEAR`); 0 = no road.
    pub visits: f64,
    /// Kept beasts for each of the people.
    pub beasts: f64,
    /// Wild beasts of warm blood each of them comes close to in a day (`TRODDEN_KM2`).
    pub wild: f64,
    /// Mean outside air, C; None = the mean of the year.
    pub air_c: Option<f64>,
    /// Endurance of their bodies, 0..=1: 1 = fed, warm and sound; who counts no bodies gives the share of the need their
    /// food covers.
    pub strength: f64,
    /// Their water is treated: no germ goes through it.
    pub clean_water: bool,
}

impl Crowd {
    fn all_year(&self) -> Crowd {
        Crowd {
            air_c: None,
            ..*self
        }
    }
}

/// Where the strangers come from, for one germ.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Abroad {
    /// Share of the people there who are ill.
    pub ill: f64,
    /// It never goes out there.
    pub held: bool,
}

/// What a group remembers of a germ.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Held {
    /// Share of the people whom it cannot take: they had it and are safe still.
    pub safe: f64,
    /// People who carry it now; 0 = it went out.
    pub ill: f64,
}

/// What a germ did to a group.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Toll {
    /// Mean number of its carriers over the time: what strangers from there bring with them (`Abroad::ill`).
    pub ill: f64,
    pub cases: f64,
    pub deaths: f64,
    /// The part of `deaths` that comes year by year where the germ never goes out or always comes back: a table of life
    /// made of such years holds it already.
    pub usual: f64,
}

impl Toll {
    /// Deaths that no table of life knows: of an outbreak where the germ had been away.
    pub fn over(&self) -> f64 {
        self.deaths - self.usual
    }
    fn add(&mut self, cases: f64, deaths: f64, usual: bool) {
        self.cases += cases;
        self.deaths += deaths;
        self.usual += if usual { deaths } else { 0.0 };
    }
}

fn season(spec: &IllnessSpec, crowd: &Crowd) -> f64 {
    match (crowd.air_c, spec.season) {
        (Some(c), s) => s.factor(c),
        (None, IllnessSeason::Any) => 1.0,
        // Half way between the peak and the other end of the year.
        (None, s) => 0.5 * (s.factor(0.0) + s.factor(20.0)),
    }
}

/// Whether a group that cannot hold it has it again and again all the same: its strangers bring it, or nobody is safe for
/// long. Its dead are the usual ones then.
fn comes_back(spec: &IllnessSpec, abroad: Abroad) -> bool {
    spec.from_beasts() && (abroad.held || spec.immunity_days.is_some())
}

/// Days in which one who caught it can give it on.
pub fn course_days(spec: &IllnessSpec) -> f64 {
    f64::from(spec.incubation_days) + 0.5 * f64::from(spec.days.0 + spec.days.1)
}

/// How much a germ gets of so many days of closeness with who carries it (or of so many foul wells) in a sound body, as
/// -ln of the chance to escape. Weakness (1 less the endurance) adds itself: the weakest catch twice as much \[A\].
pub fn hazard(spec: &IllnessSpec, close_days: f64, strength: f64) -> f64 {
    -math::ln_1p(-spec.contagion.clamp(0.0, 1.0 - 1e-9)) * close_days.max(0.0) * weakness(strength)
}

fn weakness(strength: f64) -> f64 {
    2.0 - strength.clamp(0.0, 1.0)
}

/// Yearly rate at which the safe lose their safety. That of one body falls evenly from whole to none over
/// `immunity_days`, so on the mean it lasts half of them; the newborn have none.
fn turnover(spec: &IllnessSpec, crowd: &Crowd) -> f64 {
    let lost = (spec.immunity_days).map_or(0.0, |d| 2.0 * YEAR_DAYS / f64::from(d).max(1.0));
    crowd.births.max(0.0) + lost
}

/// Whom one ill person gives it to where nobody is safe: R0 = b N / (g + a + m), the meetings of a day times the days.
pub fn r0(spec: &IllnessSpec, crowd: &Crowd) -> f64 {
    r0_at(spec, crowd, crowding(crowd.place))
}

/// The same where people live so close together (`crowding`).
fn r0_at(spec: &IllnessSpec, crowd: &Crowd, close: f64) -> f64 {
    let a_day = if spec.waterborne {
        if crowd.clean_water {
            return 0.0;
        }
        FOULS * crowd.people.clamp(0.0, WELL_PEOPLE)
    } else {
        CLOSE_DAYS * close
    };
    hazard(spec, a_day, crowd.strength) * season(spec, crowd) * course_days(spec)
}

/// The people from whom on a germ does not go out: the sick of its steady state are more than `KEEPS_SIGMA` of their own
/// swings. The swings of a disease that leaves safety behind are driven by the chance of each case and damped only by
/// the turnover, so (sd / mean)^2 = a^2 / (N (R0 - 1)), a = courses in the time in which the safe are renewed. Measles
/// (R0 17, 14 days, births 4 %) come out at 236 thousand; the islands and towns of history say 250 to 500.
pub fn holds_from(spec: &IllnessSpec, crowd: &Crowd) -> f64 {
    let r = r0(spec, &crowd.all_year());
    holds_at(r, turnover(spec, crowd), course_days(spec))
}

/// The same by its R0 over the year, the turnover and the days of a course.
fn holds_at(r: f64, w: f64, days: f64) -> f64 {
    if !(r > 1.0 && w > 0.0) {
        return f64::INFINITY;
    }
    let a = 1.0 + YEAR_DAYS / (w * days);
    KEEPS_SIGMA * KEEPS_SIGMA * a * a / (r - 1.0)
}

/// Chance that a germ at its balance among `people` fewer than those who hold it (`holds_from`) is there still after so
/// many years. The time until chance takes the last sick one grows with the exponent of (mean / sd)^2 of their number; its
/// unit is that of their swings, (days of a course / turnover / (R0 - 1))^(1/2). The factor 2 is read off the count day
/// by day (`day`) \[A\]. R0 over the year, the turnover and the days of a course, as in `holds_at`.
fn stays_on((r, w, days): (f64, f64, f64), people: f64, years: f64) -> f64 {
    let above = KEEPS_SIGMA * KEEPS_SIGMA * people / holds_at(r, w, days);
    let unit = math::sqrt(days / YEAR_DAYS / (w * (r - 1.0).max(1e-9)));
    math::exp(-years / (unit * math::exp_m1((2.0 * above).min(100.0))).max(1e-9))
}

/// Share of the cases that turn severe in bodies of this endurance: the save of a body (`Judge::save_disease`) over all
/// faces of its die.
pub fn severe_share(virulence: f64, strength: f64) -> f64 {
    if !(virulence > 0.0) {
        return 0.0;
    }
    let target = 100.0 * (1.0 - virulence.min(1.0)) * (0.6 + 0.4 * strength.clamp(0.0, 1.0));
    /// By target.
    static BAD: LazyLock<[f64; 100]> = LazyLock::new(|| {
        std::array::from_fn(|target| {
            let bad = |r: &u8| {
                let degree = degree_of(*r, target as u8);
                matches!(degree, Degree::BadFailure | Degree::Fumble)
            };
            (1..=100u8).filter(bad).count() as f64 / 100.0
        })
    });
    BAD[math::round_half_even(target).clamp(1.0, 99.0) as usize]
}

/// Share of the cases that die in bodies of this endurance.
pub fn death_share(spec: &IllnessSpec, strength: f64) -> f64 {
    severe_share(spec.virulence, strength) * spec.death_severe.clamp(0.0, 1.0)
}

/// Chance that one well is foul on a day: by who carries the germ among those who drink there, by the strangers and by
/// the dung of the herds.
pub fn foul_chance(spec: &IllnessSpec, crowd: &Crowd, ill: f64, abroad: Abroad) -> f64 {
    if !spec.waterborne || crowd.clean_water || !(crowd.people > 0.0) {
        return 0.0;
    }
    let carriers = ill / crowd.people + crowd.visits / YEAR_DAYS * abroad.ill;
    let each = FOULS * carriers + spec.herd_leap * crowd.beasts;
    1.0 - math::exp(-each * crowd.people.min(WELL_PEOPLE) * season(spec, crowd))
}

/// What a healthy one of the crowd meets of the germ in a day, not by his water: from the `ill` of the crowd, from the
/// strangers, from kept and wild beasts.
pub fn met(spec: &IllnessSpec, crowd: &Crowd, ill: f64, abroad: Abroad) -> f64 {
    met_at(spec, crowd, crowding(crowd.place), ill, abroad)
}

fn met_at(spec: &IllnessSpec, crowd: &Crowd, close: f64, ill: f64, abroad: Abroad) -> f64 {
    if spec.waterborne || !(crowd.people > 0.0) {
        return 0.0;
    }
    let sick = ill / crowd.people + crowd.visits / YEAR_DAYS * abroad.ill;
    let close = CLOSE_DAYS * close * season(spec, crowd) * sick;
    hazard(spec, close, crowd.strength)
        + (spec.herd_leap * crowd.beasts + spec.wild_leap * crowd.wild) * weakness(crowd.strength)
}

/// The same with the water, its wells taken together.
fn met_all(spec: &IllnessSpec, crowd: &Crowd, close: f64, ill: f64, abroad: Abroad) -> f64 {
    met_at(spec, crowd, close, ill, abroad)
        + hazard(spec, foul_chance(spec, crowd, ill, abroad), crowd.strength)
}

/// How many of `n` it takes at a chance of `p` each, by one die: the inverse of the binomial law, over some hundred its
/// normal and its Poisson limit.
fn some_of(n: f64, p: f64, u: f64) -> f64 {
    if !(n > 0.0 && p > 0.0) {
        return 0.0;
    }
    if p >= 1.0 {
        return n;
    }
    if n <= 100.0 {
        let (mut k, mut f) = (0.0, math::powf(1.0 - p, n));
        let mut sum = f;
        while u >= sum && k < n {
            f *= (n - k) / (k + 1.0) * p / (1.0 - p);
            k += 1.0;
            sum += f;
        }
        return k;
    }
    if p < 0.1 {
        return (poisson_from_unit(u, n * p) as f64).min(n);
    }
    let z = normal_from_unit(u.clamp(1e-12, 1.0 - 1e-12));
    math::round(n * p + z * math::sqrt(n * p * (1.0 - p))).clamp(0.0, n)
}

impl Held {
    /// The state a group has lived in for long: a germ it holds, or that is held where its strangers come from, is at
    /// its balance; another is unknown to it.
    pub fn settled(spec: &IllnessSpec, crowd: &Crowd, abroad: Abroad) -> Held {
        let own = crowd.people >= holds_from(spec, crowd);
        let r = r0(spec, &crowd.all_year());
        if !(own || abroad.held) || r <= 1.0 || !spec.from_beasts() {
            return Held::default();
        }
        let safe = 1.0 - 1.0 / r;
        let ill = if own {
            crowd.people * safe * turnover(spec, crowd) * course_days(spec) / YEAR_DAYS
        } else {
            0.0
        };
        Held { safe, ill }
    }
}

/// One day of a germ among the `nameless` of a crowd. `named_ill`: carriers who are followed by name and live among them.
/// `foul`: whether the well of the named is foul today; the nameless who drink there share it. All numbers are whole:
/// the last sick one may recover without having given it on, and the germ is gone.
#[allow(clippy::too_many_arguments)]
pub fn day(
    spec: &IllnessSpec,
    crowd: &Crowd,
    nameless: f64,
    named_ill: f64,
    abroad: Abroad,
    foul: bool,
    held: &mut Held,
    days: f64,
    mut dice: impl FnMut() -> f64,
) -> Toll {
    let mut toll = Toll::default();
    let n = nameless.max(0.0).floor();
    held.ill = held.ill.min(n).max(0.0).round();
    let ill = held.ill + named_ill;
    let open = (n * (1.0 - held.safe) - held.ill).max(0.0);
    let mut force = met(spec, crowd, ill, abroad);
    if spec.waterborne {
        let here = (WELL_PEOPLE / crowd.people.max(1.0)).min(1.0);
        let other = foul_chance(spec, crowd, ill, abroad);
        let wells = here * f64::from(u8::from(foul)) + (1.0 - here) * other;
        force += hazard(spec, wells, crowd.strength);
    }
    let fresh = some_of(open, 1.0 - math::exp(-force * days), dice()).floor();
    let over = some_of(held.ill, 1.0 - math::exp(-days / course_days(spec)), dice()).floor();
    let dead = some_of(over, death_share(spec, crowd.strength), dice()).floor();
    held.ill += fresh - over;
    let left = (n - dead).max(1.0);
    held.safe = ((held.safe * n + over - dead) / left).clamp(0.0, 1.0);
    held.safe *= math::exp(-turnover(spec, crowd) * days / YEAR_DAYS);
    toll.ill = held.ill;
    toll.add(
        fresh,
        dead,
        comes_back(spec, abroad) || (spec.from_beasts() && crowd.people >= holds_from(spec, crowd)),
    );
    toll
}

/// So many years of a germ among a crowd in one step, by the same law: an outbreak runs to its end within a step, and
/// between two of them the safety runs out. `dice` gives uniform numbers, one or two a step.
pub fn span(
    spec: &IllnessSpec,
    crowd: &Crowd,
    abroad: Abroad,
    held: &mut Held,
    years: f64,
    dice: impl FnMut() -> f64,
) -> Toll {
    span_at(
        spec,
        (crowd, crowding(crowd.place)),
        abroad,
        held,
        years,
        dice,
    )
}

fn span_at(
    spec: &IllnessSpec,
    (crowd, close): (&Crowd, f64),
    abroad: Abroad,
    held: &mut Held,
    years: f64,
    mut dice: impl FnMut() -> f64,
) -> Toll {
    let mut toll = Toll::default();
    if !(years > 0.0 && crowd.people >= 1.0) {
        return toll;
    }
    let crowd = &crowd.all_year();
    let r = r0_at(spec, crowd, close);
    let (w, days) = (turnover(spec, crowd), course_days(spec));
    if !spec.from_beasts() && !(held.ill > 0.0 || abroad.ill > 0.0) {
        // Nobody has it and nobody can bring it.
        held.safe *= math::exp(-w * years);
        return toll;
    }
    let kills = death_share(spec, crowd.strength);
    let keeps = crowd.people >= holds_at(r, w, days);
    let steps = math::ceil(years).clamp(1.0, STEPS_MAX);
    let dt = years / steps;
    let mut n = crowd.people;
    let mut ill = 0.0;
    for _ in 0..steps as usize {
        let balance = (1.0 - 1.0 / r.max(1.0)).max(0.0);
        // Carriers among people who are far from the balance of the germ have just brought it: an outbreak begins.
        let carriers = if held.safe < 0.5 * balance {
            held.ill
        } else {
            0.0
        };
        let stays = held.ill > 0.0
            && carriers == 0.0
            && (keeps || {
                let faded = held.safe * math::exp(-w * dt);
                r * (1.0 - faded) > 1.0 && dice() < stays_on((r, w, days), n, dt)
            });
        if stays {
            // It takes the newborn and those whose safety ran out, as they come.
            let cases = n * balance * w * dt;
            toll.add(cases, cases * kills, spec.from_beasts());
            n -= cases * kills;
            held.safe = balance;
            held.ill = cases * days / (YEAR_DAYS * dt);
            ill += held.ill;
            continue;
        }
        held.safe *= math::exp(-w * dt);
        let open = 1.0 - held.safe;
        let now = r * open;
        // Those who catch it from outside, a share of the people.
        let come = met_all(spec, crowd, close, 0.0, abroad) * YEAR_DAYS * dt * open;
        let (taken, lives) = if now > 1.0 {
            // How often it comes in: a foul well gives it to many at once, else each comes alone, and his line may end
            // before it grows, with the chance 1 / R.
            let begins = if spec.waterborne {
                let wells = (n / WELL_PEOPLE).max(1.0);
                foul_chance(spec, crowd, 0.0, abroad) * YEAR_DAYS * dt * wells
            } else {
                come * n * (1.0 - 1.0 / now)
            };
            let starts = 1.0 - math::exp(-begins - carriers * math::ln(now));
            let size = final_size(now);
            if dice() < starts {
                let all = (open * size).max(balance * w * dt * starts);
                (all.min(1.0), true)
            } else {
                // The lines that end: as long as those of a germ that everybody met before.
                let lines = come / now / (1.0 - now * (1.0 - size)).max(0.05);
                (lines.min(open * size), false)
            }
        } else {
            // It burns down by itself, 1 / (1 - R) cases for each that comes in.
            ((come / (1.0 - now).max(0.05)).min(0.5 * open), false)
        };
        let dead = taken * kills;
        toll.add(n * taken, n * dead, comes_back(spec, abroad));
        held.safe = ((held.safe + taken - dead) / (1.0 - dead).max(1e-9)).clamp(0.0, 1.0);
        let sick = n * taken * days / (YEAR_DAYS * dt);
        ill += sick;
        held.ill = if lives { sick } else { 0.0 };
        n -= n * dead;
    }
    toll.ill = ill / steps;
    toll
}

/// THE one call for who counts whole peoples: every germ of the table over so many years. `held` is the memory of the
/// group (a germ that is not in it is unknown there; who begins in the middle of a history fills it by `Held::settled`), `abroad` what the strangers bring, `dice` uniform numbers
/// by germ and step. Returns what each germ did.
pub fn years_of_all(
    table: &BTreeMap<IllnessId, IllnessSpec>,
    crowd: &Crowd,
    abroad: impl Fn(IllnessId) -> Abroad,
    held: &mut BTreeMap<IllnessId, Held>,
    years: f64,
    dice: impl Fn(&str, u64) -> f64,
) -> BTreeMap<IllnessId, Toll> {
    let mut out = BTreeMap::new();
    let mut crowd = *crowd;
    let close = crowding(crowd.place);
    for (id, spec) in table.iter().filter(|(_, s)| s.goes_round()) {
        let away = abroad(*id);
        let mine = held.entry(*id).or_default();
        let mut k = 0;
        let toll = span_at(spec, (&crowd, close), away, mine, years, || {
            k += 1;
            dice(&spec.name, k)
        });
        crowd.people = (crowd.people - toll.deaths).max(0.0);
        out.insert(*id, toll);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::illness::{common_cold, dysentery, pox};

    fn town(people: f64) -> Crowd {
        Crowd {
            people,
            place: people,
            births: 0.04,
            visits: 0.0,
            beasts: 0.0,
            wild: 0.0,
            air_c: None,
            strength: 1.0,
            clean_water: false,
        }
    }

    #[test]
    fn final_sizes() {
        assert!((final_size(2.0) - 0.7968).abs() < 5e-4);
        assert!((final_size(1.5) - 0.5828).abs() < 5e-4);
        assert!((final_size(3.0) - 0.9405).abs() < 5e-4);
        assert_eq!((final_size(0.9), final_size(1.0)), (0.0, 0.0));
    }

    #[test]
    fn a_small_group_loses_what_a_large_one_keeps() {
        for spec in [common_cold(), pox()] {
            let (small, large) = (town(300.0), town(3e6));
            assert!(small.people < holds_from(&spec, &small), "{}", spec.name);
            assert!(large.people > holds_from(&spec, &large), "{}", spec.name);
        }
    }

    #[test]
    fn hunger_makes_it_worse_and_treated_water_stops_it() {
        let (fed, hungry) = (
            town(1000.0),
            Crowd {
                strength: 0.4,
                ..town(1000.0)
            },
        );
        assert!(r0(&pox(), &hungry) > r0(&pox(), &fed));
        assert!(death_share(&pox(), 0.4) > death_share(&pox(), 1.0));
        let clean = Crowd {
            clean_water: true,
            ..fed
        };
        assert!(r0(&dysentery(), &fed) > 0.0 && r0(&dysentery(), &clean) == 0.0);
    }

    /// Without a source nobody falls ill, however long it lasts.
    #[test]
    fn nothing_comes_from_nothing() {
        let mut held = Held::default();
        let toll = span(
            &pox(),
            &town(5000.0),
            Abroad::default(),
            &mut held,
            500.0,
            || 0.0,
        );
        assert_eq!((toll, held), (Toll::default(), Held::default()));
    }

    /// A germ that people made is nowhere until one of them carries it; then it runs through who never met it, and no table
    /// of life knows its dead.
    #[test]
    fn a_made_germ_waits_for_its_first_carrier() {
        let spec = crate::illness::pandemic_fever();
        let land = town(3e6);
        assert!(land.people > holds_from(&spec, &land));
        let mut held = Held::settled(&spec, &land, Abroad::default());
        assert_eq!(held, Held::default());
        let none = span(&spec, &land, Abroad::default(), &mut held, 50.0, || 0.0);
        assert_eq!((none, held), (Toll::default(), Held::default()));
        held.ill = 1.0;
        let toll = span(&spec, &land, Abroad::default(), &mut held, 1.0, || 0.1);
        assert!(toll.cases > 0.5 * land.people, "{toll:?}");
        assert!(toll.usual == 0.0 && toll.deaths > 0.0, "{toll:?}");
    }
}
