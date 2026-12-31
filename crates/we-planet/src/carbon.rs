//! \[NEW\] The carbon of a planet, one closed count from its birth to its snapshot.
//!
//! What a planet got when it formed lies inside it, in the rock of its crust, buried as dead matter, in the sea, in the
//! air, in what lives, or is lost to space; nothing is added later and nothing vanishes. Volcanoes give out of the inside
//! and out of rock that sinks, weathering takes back into the crust, and the climate stands where the two meet. Moving
//! plates raise fresh rock and draw the crust down; under a still lid only the fresh lava weathers, and the pile of lava
//! sinks under its own weight until its lime burns. All stocks are bar: the weight of the carbon as carbon dioxide on
//! the ground. Numbers marked \[A\] are rounded and \[unverified\].

use crate::climate::mean_rain_mm;
use crate::dawn::{rock_wears, EARTH_LAND};
use serde::{Deserialize, Serialize};
use we_core::math::{self, clamp, sqrt};

/// \[A\] All carbon of the Earth: about 60 bar in the crust and 100 in the mantle (Dasgupta & Hirschmann 2010).
pub const EARTH_BAR: f64 = 160.0;
/// \[A\] Part of it that the molten planet leaves in its first air, if its rock gives carbon as readily as that of the Earth.
const FIRST_AIR: f64 = 0.5;
/// \[A\] What the first crust, all of it fresh, binds under a hot sea, bar at the gravity of the Earth: 30 km of rock.
const FIRST_CRUST: f64 = 140.0;
/// \[A\] Part of the mantle that melts under the volcanoes of the Earth, 1/Gyr: 20 km3 of crust a year from a tenth of it.
const MELTS: f64 = 0.21;
/// \[A\] What has melted once is light and has nothing more to give. Plates take it down into the deep; under a still lid it stays
/// where it is, and so much less of what rises there is fresh (Venus has let out a quarter of its argon, the Earth half).
const LID_KEEPS: f64 = 0.5;
/// \[A\] Part of the crust that plates draw down, 1/Gyr, and part of its carbon that comes back through the volcanoes.
const DRAWN_DOWN: f64 = 1.0;
const COMES_BACK: f64 = 0.64;
/// \[A\] A pile of lava as thick as the crust the Earth makes, km/Gyr, and the depth at which its lime burns, km, at the
/// heat of the Earth. In a colder planet it burns deeper.
const PILE_GROWS: f64 = 40.0;
const BURNS_KM: f64 = 22.0;
/// \[A\] Part of the carbon of the Earth bound in the crust under the sea: 0.45 of 6.5e12 mol a year (Krissansen-Totton &
/// Catling 2017).
const UNDER_SEA: f64 = 0.07;
/// Given by the Earth of today without what its old dead matter gives, bar/Gyr: 7e12 mol a year (Marty & Tolstikhin 1998).
const EARTH_GIVES: f64 = 59.0;
/// \[A\] The most that fresh lava and the worn land of the Earth can bind, bar/Gyr: the lime and magnesia of the sixth part
/// of the lava that pours out on the ground (White et al. 2006), and some five times what the land binds today.
const LAVA_BINDS: f64 = 300.0;
const LAND_BINDS: f64 = 240.0;
/// \[A\] Dead matter the Earth buries, bar/Gyr (5e12 mol and as much again that is old), the part of old one that the land
/// lays bare and burns, 1/Gyr, and the largest part of what is given that can be buried.
const BURIES: f64 = 42.0;
const LAID_BARE: f64 = 3.8;
const MOST_BURIED: f64 = 0.5;
/// Sea against the air: gas dissolved at one bar (Henry, 288 K), and carbon bound by the salts of the sea of the Earth, bar, under
/// the gas of the air of the Earth.
const DISSOLVES: f64 = 0.4;
const SALTS_BIND: f64 = 0.027;
const SALTS_UNDER: f64 = crate::atmosphere::EARTH_CO2;
/// Rivers bring lime until the sea can hold no more. More gas sours the sea, so it holds more lime, and each lime binds two
/// parts of gas: of the lime of the sea of the Earth, 10.3 mmol/kg, a tenth stands against the 2.1 of bound carbon.
const LIME_BOUND: f64 = 0.1;
/// Weight of the sea of the Earth on the ground, bar.
const EARTH_SEA_BAR: f64 = 265.0;
/// Heat by which lime and quartz give up their carbon, over the gas constant, K (Urey 1952), set by the air of Venus:
/// 92 bar at 735 K.
const LIME_K: f64 = 10_825.0;
const LIME_LN: f64 = 19.25;
/// Steps of the count, Gyr: a part of the age, since a young planet changes fast, but not under and not over so much. They
/// do not hang on the snapshot, so a planet has one past at whatever age it is looked at.
const STEP_OF_AGE: f64 = 0.25;
const STEP_GYR: (f64, f64) = (0.1, 0.5);

/// Pressure of carbon dioxide over hot rock that holds lime, bar.
pub fn lime_burns(t_k: f64) -> f64 {
    math::exp(LIME_LN - LIME_K / t_k.max(1.0))
}

/// Where the carbon of a planet is at its snapshot, bar.
#[derive(Copy, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Carbon {
    /// All it got when it formed; the stocks below sum up to it.
    pub total: f64,
    pub inside: f64,
    /// Lime in the crust.
    pub crust: f64,
    /// Dead matter in the crust.
    pub buried: f64,
    pub sea: f64,
    pub air: f64,
    /// Frozen out of the air.
    pub frozen: f64,
    pub living: f64,
    /// Gone to space.
    pub lost: f64,
    /// Given to air and sea, less what is buried dead, and bound by weathering, bar/Gyr.
    pub given_gyr: f64,
    pub taken_gyr: f64,
}

impl Carbon {
    pub fn sum(&self) -> f64 {
        self.inside
            + self.crust
            + self.buried
            + self.sea
            + self.air
            + self.frozen
            + self.living
            + self.lost
    }
}

/// The ground of a planet at one time, the Earth of today = 1 where no unit is given.
#[derive(Copy, Clone, Debug)]
pub struct Ground {
    /// Heat out of the ground for each area.
    pub heat: f64,
    /// Fresh crust made for each area.
    pub made: f64,
    /// How readily the melt carries carbon out.
    pub gives: f64,
    pub plates: bool,
    /// Land against all ground, a share.
    pub land: f64,
    pub gravity: f64,
    /// Air that the star blows off, bar/Gyr, and the air beside the carbon, which goes with it, bar.
    pub blown_gyr: f64,
    pub other_bar: f64,
    /// Weight of the water on the ground, bar.
    pub water_bar: f64,
    /// Can water be liquid at this light at all.
    pub mild: bool,
}

/// What the climate of a time has to deal with.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct Laid {
    /// Carbon in air and sea if nothing weathers, and if all weathers that can, bar.
    pub most: f64,
    pub least: f64,
    /// Lime that heat can burn, bar.
    pub crust: f64,
    /// What weathering has to take for each area, against the Earth.
    pub given: f64,
    /// The most it can take, in the same measure.
    pub binds: f64,
    pub made: f64,
    pub plates: bool,
    /// The sea against that of the Earth.
    pub sea: f64,
}

/// Pressure of the gas over a sea full of lime that binds `x` times the carbon of the sea of the Earth, against that over the
/// latter: gas and lime make bound carbon, so lime times its square goes with the gas. Its acid is this over `x`.
fn gas_over(x: f64) -> f64 {
    x * x * (1.0 - LIME_BOUND + LIME_BOUND * x)
}

/// The `x` at which `gas` times [`gas_over`] and `salts` times `x` come to `sum`.
fn bound_in(sum: f64, gas: f64, salts: f64) -> f64 {
    // From above the steps go down to it and never past.
    let mut x = sqrt(sum / (gas * (1.0 - LIME_BOUND))).min(math::cbrt(sum / (gas * LIME_BOUND)));
    if salts * x > sum {
        x = sum / salts;
    }
    for _ in 0..40 {
        let slope = gas * x * (2.0 * (1.0 - LIME_BOUND) + 3.0 * LIME_BOUND * x) + salts;
        let step = (gas * gas_over(x) + salts * x - sum) / slope;
        x -= step;
        if step <= 1.0e-12 * x {
            break;
        }
    }
    x
}

impl Laid {
    /// Carbon in air and sea at a pressure of the air, bar.
    pub fn holds(&self, p: f64) -> f64 {
        if p <= 0.0 {
            return 0.0;
        }
        p * (1.0 + DISSOLVES * self.sea) + SALTS_BIND * self.sea * bound_in(p, SALTS_UNDER, 0.0)
    }
    /// The pressure at which air and sea hold so much: the other way round.
    pub fn pressure(&self, free: f64) -> f64 {
        if free <= 0.0 {
            return 0.0;
        }
        let a = 1.0 + DISSOLVES * self.sea;
        if self.sea <= 0.0 {
            return free / a;
        }
        SALTS_UNDER * gas_over(bound_in(free, a * SALTS_UNDER, SALTS_BIND * self.sea))
    }
    /// How fast rock weathers at a heat of the ground, the Earth = 1; `speed` is that of the land for the life on it. The
    /// land wears by the rain on it, and where there is little sea it rains little. Under a still lid nothing but fresh
    /// lava weathers.
    pub fn weathers(&self, land: f64, speed: f64, t_k: f64) -> f64 {
        let fresh = if self.plates { 1.0 } else { self.made };
        let rain = |land: f64| mean_rain_mm(288.0, 1.0 - land);
        let washed = land / EARTH_LAND * rain(land) / rain(EARTH_LAND);
        let (on_land, in_sea) = rock_wears(t_k);
        UNDER_SEA * self.made * in_sea + (1.0 - UNDER_SEA) * washed * speed * fresh * on_land
    }
}

/// What the climate made of it.
#[derive(Copy, Clone, Debug)]
pub struct Settled {
    /// Carbon left in air and sea, and the part of it that is gas, bar.
    pub free: f64,
    pub air: f64,
    /// Is there a sea that holds its part.
    pub sea: bool,
}

/// What a step of the count starts from.
#[derive(Copy, Clone, Debug)]
struct Begun {
    from: f64,
    stocks: Carbon,
    wet: bool,
    burnt_at: f64,
}

/// One time of the count: the stocks after the ground gave and before the rock takes.
#[derive(Copy, Clone, Debug)]
pub struct Stage {
    pub t: f64,
    pub laid: Laid,
    dt: f64,
    total: f64,
    inside: f64,
    buried: f64,
    lost: f64,
    given: f64,
    begun: Begun,
    /// Of the lime bound in this time: what still lies in the crust at its end, and what has not come back to the air.
    stays: f64,
    leaves: f64,
}

impl Stage {
    /// The count after the climate settled; `living` is bar held by life.
    pub fn close(&self, s: Settled, living: f64) -> Carbon {
        let gone = self.laid.most - s.free;
        // Bound by weathering, or less than nothing where hot rock gave its lime back.
        let bound = if gone > 0.0 { gone / self.leaves } else { 0.0 };
        let crust = self.laid.crust + if gone > 0.0 { bound * self.stays } else { gone };
        let sunk = bound * (self.leaves - self.stays);
        let living = living.min(crust.max(0.0));
        let beside = (s.free - s.air).max(0.0);
        let sea = if s.sea {
            (self.laid.holds(s.air) - s.air).min(beside)
        } else {
            0.0
        };
        Carbon {
            total: self.total,
            inside: self.inside + sunk,
            crust: crust - living,
            buried: self.buried,
            sea,
            air: s.air,
            frozen: beside - sea,
            living,
            lost: self.lost,
            given_gyr: self.given / self.dt,
            taken_gyr: bound / self.dt,
        }
    }
}

/// Count the carbon from the birth of a planet to `age`, Gyr. `growth` is what lives by light at a time for each area,
/// the Earth = 1; `climate` settles what is laid before it. The stages of `past` are known already but for the last, which
/// is counted again.
pub fn count(
    past: &[Stage],
    age: f64,
    total: f64,
    ground: &dyn Fn(f64) -> Ground,
    growth: &dyn Fn(f64) -> f64,
    climate: &dyn Fn(f64, Laid) -> Settled,
) -> Vec<Stage> {
    let first = ground(0.0);
    let mut wet = first.mild && first.water_bar > 0.05;
    let air = FIRST_AIR * first.gives * total;
    let bound = if wet {
        air.min(FIRST_CRUST * first.gravity)
    } else {
        0.0
    };
    let mut c = Carbon {
        total,
        inside: total - air,
        crust: bound,
        air: air - bound,
        ..Carbon::default()
    };
    let mut from = 0.0;
    let mut burnt_at = BURNS_KM / first.heat.max(1.0e-9);
    let mut out = past.to_vec();
    if let Some(s) = out.pop() {
        (from, c, wet, burnt_at) = (s.begun.from, s.begun.stocks, s.begun.wet, s.begun.burnt_at);
    }
    while from < age {
        let step = clamp(STEP_OF_AGE * from, STEP_GYR.0, STEP_GYR.1);
        // The last one takes a short rest with it.
        let last = from + 1.5 * step >= age;
        let dt = if last { age - from } else { step };
        let t = if last { age } else { from + dt };
        let part = |rate: f64| 1.0 - math::exp(-rate * dt);
        // The ground of the middle of the step works through it.
        let g = ground(from + 0.5 * dt);
        let land = (g.land / EARTH_LAND).min(2.0);
        let burns_at = BURNS_KM / ground(t).heat.max(1.0e-9);
        // Frost turns to gas again as fast as the gas is blown off.
        let escaped = (g.blown_gyr * dt * c.air / (c.air + g.other_bar).max(f64::MIN_POSITIVE))
            .min(c.air + c.frozen);
        let fresh = if g.plates { 1.0 } else { LID_KEEPS };
        let molten = c.inside * part(MELTS * g.made * g.gives * fresh);
        let sinks = part(if g.plates {
            DRAWN_DOWN * g.heat
        } else {
            // As the planet cools the depth where lime burns sinks away before the pile.
            let nears = PILE_GROWS * g.made - (burns_at - burnt_at) / dt;
            nears.max(0.0) * g.heat / BURNS_KM
        });
        let (lime, dead) = (c.crust * sinks, c.buried * sinks);
        let back = if g.plates { COMES_BACK } else { 1.0 };
        let burnt = (c.buried - dead) * part(LAID_BARE * land);
        // What is laid down during the step meets the same fate for the rest of it.
        let lasts = |left: f64| {
            let r = -math::ln(left.max(1.0e-30));
            if r > 1.0e-6 {
                (1.0 - left) / r
            } else {
                1.0
            }
        };
        let stays = lasts(1.0 - sinks);
        let leaves = 1.0 - back * (1.0 - stays);
        let kept = lasts((1.0 - sinks) * math::exp(-LAID_BARE * land * dt));
        let source = molten + back * (lime + dead) + burnt;
        let buried = (BURIES * growth(t) * g.gravity * dt).min(MOST_BURIED * source) * kept;
        let most = c.air + c.sea + c.frozen + c.living - escaped + source - buried;
        let binds =
            (LAVA_BINDS * g.made + if g.plates { LAND_BINDS * land } else { 0.0 }) * g.gravity * dt;
        let given = (source - buried) / leaves;
        let stage = Stage {
            t,
            laid: Laid {
                most,
                least: if wet {
                    (most - binds * leaves).max(0.0)
                } else {
                    // Where the sea has boiled away it has to rain again under the whole air first.
                    most
                },
                crust: c.crust - lime,
                given: given / (EARTH_GIVES * g.gravity * dt),
                binds: binds / (EARTH_GIVES * g.gravity * dt),
                made: g.made,
                plates: g.plates,
                sea: g.water_bar / EARTH_SEA_BAR,
            },
            dt,
            total,
            inside: c.inside - molten + (1.0 - back) * (lime + dead),
            buried: c.buried - dead - burnt + buried,
            lost: c.lost + escaped,
            given,
            stays,
            leaves,
            begun: Begun {
                from,
                stocks: c,
                wet,
                burnt_at,
            },
        };
        out.push(stage);
        if last {
            break;
        }
        let settled = climate(t, stage.laid);
        wet = settled.sea;
        c = stage.close(settled, 0.0);
        burnt_at = burns_at;
        from = t;
    }
    out
}

/// Weight on the ground of the carbon that lives, bar, from what grows on land and in water, kg of carbon a year: a cover
/// of the land stands for eight years, what drifts in the water for three weeks (the Earth: 450 and 3 Gt).
pub fn living_bar(land_kg_yr: f64, water_kg_yr: f64, area_km2: f64, gravity_ms2: f64) -> f64 {
    let kg = 8.0 * land_kg_yr + 0.06 * water_kg_yr;
    clamp(
        kg * 44.0 / 12.0 / (area_km2 * 1.0e6) * gravity_ms2 / 1.0e5,
        0.0,
        1.0e3,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn air_and_sea_hold_what_their_pressure_says() {
        for sea in [0.0, 0.1, 1.0, 50.0] {
            let l = Laid {
                sea,
                ..Laid::default()
            };
            for p in [1.0e-7, 2.8e-4, 0.1, 90.0] {
                assert!((l.pressure(l.holds(p)) / p - 1.0).abs() < 1.0e-6);
            }
        }
    }

    #[test]
    fn nothing_is_added_and_nothing_vanishes() {
        for plates in [true, false] {
            let ground = |t: f64| Ground {
                heat: 3.0 - 0.4 * t,
                made: 1.0,
                gives: 1.0,
                plates,
                land: 0.29,
                gravity: 1.0,
                blown_gyr: 0.1,
                other_bar: 0.8,
                water_bar: 265.0,
                mild: true,
            };
            let settle = |_: f64, l: Laid| {
                let free = l.holds(2.8e-4).clamp(l.least, l.most);
                Settled {
                    free,
                    air: l.pressure(free),
                    sea: true,
                }
            };
            let stages = count(&[], 4.5, EARTH_BAR, &ground, &|_| 1.0, &settle);
            for s in stages {
                let c = s.close(settle(s.t, s.laid), 1.0e-4);
                assert!((c.sum() / c.total - 1.0).abs() < 1.0e-12, "{c:?}");
            }
        }
    }
}
