//! \[NEW\] A planetary system out of the disk of its star: one count of rock, ice and gas.
//!
//! The disk has a mass, a size and a life; these three are drawn, for clouds turn differently. All else follows: dust
//! gathers into embryos, ice lies beyond the snow line, cores there catch what drifts in and draw gas while there is gas,
//! then the embryos near the star hit each other until their orbits no longer cross. Hits are judged by
//! [`collision_outcome`], the same rule as for a hit today: they strip rock, make moons and set the spin. Water, carbon and
//! nitrogen come two ways: a little is bound in the rock itself, and leftovers from beyond the snow line that the giants
//! throw inwards bring more.
//!
//! While there is gas all of them drift: the gas takes their turning and they sink towards the star, as far as the gas
//! reaches. One that catches up with another goes on with it in step. Without gas, orbits that come too near to each other
//! end by a hit, by a throw or by a dive: who is thrown out leaves the star for good and takes turning along, so who threw
//! it is left on a long orbit; who dives past the star before that is caught by its tide and circles it near, or falls.
//!
//! What a planet has is taken from the disk; [`form`] refuses a system whose sum does not hold. Numbers marked \[A\] are
//! rounded, agree with each other and with the Solar System, and are \[unverified\].

use super::collision::{
    collision_outcome, giant_radius_km, rocky_radius_km, CollisionInput, Regime,
};
use super::consts::{AU_KM, AU_M, G_SI, MEARTH_KG, MSUN_KG, YEAR_S};
use crate::error::{AstroError, AstroResult};
use crate::stars::consts::L_SUN;
use crate::stars::host::XUV_SATURATED_RATIO;
use crate::util::v3;
use serde::{Deserialize, Serialize};
use we_core::math;
use we_core::rng::SeqRng;

/// What freezes out of the gas of the disk, as shares of the mass of that gas.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DiskStuff {
    /// Iron and rock.
    pub rock: f64,
    /// Part of the rock that is the metal of a core.
    pub core: f64,
    /// Water.
    pub ice: f64,
    pub carbon: f64,
    pub nitrogen: f64,
}

impl DiskStuff {
    /// The disk of the Sun. [unverified]
    pub const SUN: DiskStuff = DiskStuff {
        rock: 0.004436,
        core: 0.2908,
        ice: 0.003123,
        carbon: 0.00236,
        nitrogen: 0.00069,
    };
}

/// Earth masses in a solar mass.
const SUN_EARTHS: f64 = MSUN_KG / MEARTH_KG;
/// \[A\] Mass of the disk against the star, its spread in dex, and the most a disk holds before it breaks up.
const DISK: (f64, f64, f64) = (0.02, 0.3, 0.1);
/// \[A\] Where the disk thins out, AU, and spread in dex.
const SIZE_AU: (f64, f64) = (35.0, 0.2);
/// \[A\] Life of the gas, yr, and spread in dex.
const GAS_YR: (f64, f64) = (3.0e6, 0.2);
/// \[A\] Nearer to the star no planetesimals form, AU for one solar luminosity, and spread in dex.
const INNER_AU: (f64, f64) = (0.22, 0.2);
/// Snow line at one solar luminosity, AU (Hayashi 1981).
const SNOW_AU: f64 = 2.7;
/// \[A\] Part of the solids that gathers into planetesimals where it is; the rest drifts inwards as pebbles.
const GATHERED: f64 = 0.5;
/// Embryos end their growth so many Hill radii apart (Kokubo & Ida 1998).
const EMBRYO_HILLS: f64 = 10.0;
/// \[A\] A core beyond the snow line catches such a part of the pebbles that pass, up to the mass that stops them at 5 AU,
/// Earth masses. The first is done after so many years with the solids of the disk of the Sun. The more pebbles pass, the
/// sooner; further out only slowly later, by the square root of the distance, for the headwind that lets pebbles pass a
/// core by grows with the warmth against the speed of the orbit (Lambrechts & Johansen 2014).
const CATCH: f64 = 0.27;
const PEBBLES_STOP: f64 = 20.0;
const CORE_YR: f64 = 3.0e6;
/// \[A\] Distance of a core over that of the one before it: the four of the Sun began about 1.25 to 1.6 apart, before they
/// drove each other outwards (Tsiganis et al. 2005).
const CORES_APART: (f64, f64) = (1.25, 1.6);
/// \[A\] Of the dry pebbles that drift through, embryos nearer than the snow line catch such a part together; past a core
/// that stops the pebbles only so much of them still comes.
const CATCH_NEAR: f64 = 0.3;
const PAST_CORE: f64 = 0.1;
/// \[A\] A core of one Earth mass at 5 AU draws its own mass in gas in so many years, a heavier one faster (Ikoma et al.
/// 2000). It must lose heat for that, so in warmer gas it needs more mass: the mass that draws in a given time goes with
/// the distance to such a power (Piso & Youdin 2014: 8.5 Earth masses at 5 AU, 3.5 at 100 AU).
const DRAW_YR: f64 = 1.0e8;
const DRAW_POWER: f64 = 2.5;
const DRAW_WARM: f64 = -0.30;
/// \[A\] Part of the gas still there that a planet takes once it draws ever faster.
const GAS_TAKEN: f64 = 0.12;
/// \[A\] Inside such a part of the orbit of the first gas giant most planetesimals are thrown out.
const CLEARED: (f64, f64) = (0.40, 0.9);
/// \[A\] Orbits must keep apart so many Hill radii, with spread.
const APART: (f64, f64) = (18.0, 3.0);
/// \[A\] Eccentricity a hit leaves, against speed of escape over speed of the orbit, and what of it lasts.
const STIRRED: f64 = 0.25;
/// \[A\] The heaviest body near the star stirs all others there: their speed against each other over its speed of escape.
const SHAKEN: f64 = 0.3;
/// \[A\] What a body turns at most after a hit, against flying apart: the debris takes the rest (Kokubo & Genda 2010).
const TURNS: f64 = 0.55;
const LASTS: f64 = 0.5;
/// \[A\] Part of what is thrown inwards that a planet like the Earth at 1 AU catches, and spread in dex: few bodies bring
/// most of it. Without a gas giant half as much is thrown.
const CAUGHT: (f64, f64) = (3.0e-5, 0.4);
/// \[A\] Water bound in rock that formed inside the snow line, against the rock: seven tenths of what the Earth has, for
/// the hydrogen of its sea is that of the rock near the Sun (Piani et al. 2020). Carbon and nitrogen are in the rock with
/// it, as much of each as the disk has for its water. And how far the heat of fresh aluminium dried the rock of this
/// system, which goes by how soon the first bodies gathered: spread in dex.
const BOUND_WATER: (f64, f64) = (1.6e-4, 0.2);
/// Water of the Earth against its mass, with the disk of the Sun: the air of the Earth came with so much.
const EARTH_WATER: f64 = 2.3e-4;
/// \[A\] Mass of the moons of a giant against it (Canup & Ward 2006).
const GIANT_MOONS: f64 = 1.0e-4;
/// Bodies lighter than this stay with the belts, Earth masses.
const LEAST: f64 = 0.01;
/// \[A\] From this part of gas on a planet has no ground to stand on.
const GAS_PLANET: f64 = 0.02;
/// \[A\] Tide of a rocky planet: stiffness against friction, mean of the Earth over its age.
const TIDE: f64 = 0.0125;
/// Moment of inertia of a rocky planet over M R^2, and of one of gas.
const INERTIA: f64 = 0.33;
const GAS_INERTIA: f64 = 0.26;
/// \[A\] Gas falls on a planet through a ring that turns the way of its orbit, and brings such a part of the turning of that ring
/// at the planet along. When it turns so fast, against flying apart, its magnet hands the rest back (Batygin 2018): Jupiter
/// 0.30, Saturn 0.39; Uranus and Neptune, with little gas, 0.17.
const RING_BRINGS: f64 = 0.33;
const GAS_TURNS: f64 = 0.33;
const HOLDS: f64 = 1.0e-9;
/// \[A\] The gas of the disk ends here, held off by the magnet of the star, AU for a star like the Sun, and spread in dex.
const GAS_EDGE_AU: (f64, f64) = (0.06, 0.12);
/// \[A\] Height of the disk against its distance at 1 AU and one solar luminosity.
const THICK: f64 = 0.033;
/// \[A\] Friction inside the gas (alpha), and spread in dex: disks seen from the edge of their dust are quiet, some 1e-4
/// (Pinte et al. 2016), and what falls on young stars asks for some 1e-3.
const FRICTION: (f64, f64) = (7.0e-4, 0.5);
/// \[A\] Pull of the gas on a body in it, against (q / h)^2 of its own weight: bare theory gives 2 to 3 (Tanaka et al.
/// 2002), the gas that turns around near the body gives most of it back.
const PULL: f64 = 0.3;
/// Depth of the gap a heavy body opens in the gas (Kanagawa et al. 2018).
const GAP: f64 = 0.04;
/// Bodies in the gas may come so near to each other, Hill radii, before they push each other apart.
const PUSH: f64 = 5.0;
/// Of two bodies that sink one counts as much heavier from so many times the mass on.
const MUCH: f64 = 10.0;
/// \[A\] The embryos near the star are grown after so many years.
const EMBRYO_YR: f64 = 3.0e5;
/// \[A\] Of the embryos a heavy core drifts through such a part is left behind it (Raymond et al. 2006).
const LEFT_BEHIND: f64 = 0.4;
/// \[A\] A core from beyond the snow line and its neighbour cross each other in time when nearer than so many Hill radii.
const CROSSES: f64 = 8.0;
/// A light body near a heavy one on a long orbit gets at most so much of its eccentricity, times the smaller distance over
/// the greater: twice the forced one of the theory of small eccentricities.
const DRAWS_OUT: f64 = 2.5;
/// \[A\] Who is thrown out leaves from such a distance, against the orbit left to who threw it.
const LEAVES: (f64, f64) = (0.3, 2.0);
/// \[A\] So often its orbit is drawn anew before a giant is thrown out.
const REDRAWN: f64 = 3.0;
/// A giant is torn apart nearer to the star than so many of its radii times the cube root of the masses (Guillochon et al.
/// 2011). \[A\] The tide the star raises in it swings so many times before its strength is spent (Jupiter: 1e5 to 1e6).
const TORN: f64 = 2.7;
const SWINGS: f64 = 1.0e6;
/// \[A\] The star shines hard for so many years, and such a part of that light lifts gas off a planet.
const HARD_YR: f64 = 1.0e8;
const LIFTS: f64 = 0.1;

/// The room around a star without a second one, AU.
pub const ALONE: (f64, f64) = (0.0, f64::INFINITY);

/// What a planet got at its birth; shares are of its whole mass.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Birth {
    /// Metal core.
    pub core: f64,
    pub water: f64,
    pub gas: f64,
    /// Nitrogen and carbon against those of the Earth, for the same mass.
    pub nitrogen: f64,
    pub carbon: f64,
    /// Turn of the planet today, h, and the tilt of its axis, degrees.
    pub rotation_h: f64,
    pub obliquity_deg: f64,
    /// Great hits it went through.
    pub hits: u32,
}

/// A planet with its orbit.
#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub a_au: f64,
    pub e: f64,
    pub i_deg: f64,
    pub mass_earth: f64,
    pub giant: bool,
    pub birth: Birth,
    /// Moons: (mass in Earth masses, distance in km).
    pub moons: Vec<(f64, f64)>,
}

/// Where the solids and the gas of the disk went, Earth masses.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct Account {
    pub disk: f64,
    pub planets: f64,
    pub moons: f64,
    /// Belts and comets.
    pub left: f64,
    /// Left the star for good.
    pub thrown: f64,
    /// Fell into the star or was blown away.
    pub gone: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Formed {
    pub planets: Vec<Made>,
    pub account: Account,
    /// Bodies that left the star for good, each with its mass in Earth masses, moons included.
    pub thrown: Vec<f64>,
    pub gas_yr: f64,
    pub snow_au: f64,
}

/// A core from beyond the snow line, Earth masses.
#[derive(Clone, Debug)]
struct Core {
    a: f64,
    e: f64,
    metal: f64,
    stone: f64,
    ice: f64,
    air: f64,
    /// What it turns, kg m^2/s, in the frame of the disk.
    turn: v3::V3,
    hits: u32,
}

impl Core {
    fn solid(&self) -> f64 {
        self.metal + self.stone + self.ice
    }
    fn mass(&self) -> f64 {
        self.solid() + self.air
    }
    fn radius_m(&self) -> f64 {
        let m = self.mass() * MEARTH_KG;
        1000.0
            * if self.air > self.solid() {
                giant_radius_km(m)
            } else {
                // A thin wrap of light gas stands high. [A]
                rocky_radius_km(m) * (1.0 + 3.0 * math::sqrt(self.air / self.mass()))
            }
    }
    /// Its moment of inertia over M R^2.
    fn inertia(&self) -> f64 {
        INERTIA + (GAS_INERTIA - INERTIA) * self.air / self.mass()
    }
    /// It pays for throwing the mass `m` that circled at `a` out of the pull of the star.
    fn throws(&mut self, m: f64, a: f64) {
        self.a /= 1.0 + m * self.a / (self.mass() * a);
    }
    /// The orbit left to it once a body of the share `share` of its own mass has gone for good from `from` times its new
    /// distance: two that began on round orbits have more turning than the end can hold, so the lost one takes as much as
    /// it can. The most of sqrt(1 - e^2) + share sqrt(2 from (1 + e)) lies at e / sqrt(1 - e) = share sqrt(from / 2).
    fn is_left(&mut self, share: f64, from: f64) {
        let y = share * share * from / 2.0;
        let e = 0.5 * (math::sqrt(y * (y + 4.0)) - y);
        self.e = math::hypot(self.e, e).min(0.9);
    }
    /// Up to this distance, AU, the tide the star raises in it makes its orbit round within `age` years (Goldreich & Soter
    /// 1966: 4/63 of the swings, by the mass over that of the star and the fifth power of distance over radius).
    fn rounded_to(&self, star: f64, age: f64) -> f64 {
        let (m, sun) = (self.mass() * MEARTH_KG, star * MSUN_KG);
        let reach = age * YEAR_S * 63.0 / (4.0 * SWINGS) * math::sqrt(G_SI * sun) * sun / m
            * math::powi(self.radius_m(), 5);
        math::powf(reach, 2.0 / 13.0) / AU_M
    }
    /// The tide takes the strength of its orbit and not its turning, if it comes near enough: is it round now?
    fn rounds(&mut self, star: f64, age: f64) -> bool {
        let keeps = self.a * (1.0 - self.e * self.e);
        if keeps > self.rounded_to(star, age) {
            return false;
        }
        (self.a, self.e) = (keeps, 0.0);
        true
    }
    /// The chance that who comes near at the distance `a` is thrown out and does not fall on it: speed of escape from it
    /// over speed of the orbit.
    fn throw_chance(&self, a: f64, star: f64) -> f64 {
        let v = math::sqrt(2.0 * G_SI * self.mass() * MEARTH_KG / self.radius_m());
        let t = math::powi(v / orbit_ms(a, star), 2);
        t / (1.0 + t)
    }
    /// Another falls on it and stays: its way ends where it hits, so it leaves its turning too.
    fn swallow(&mut self, x: &Core, r: &mut SeqRng) {
        let (m1, m2) = (self.mass() * MEARTH_KG, x.mass() * MEARTH_KG);
        let reach = self.radius_m() + x.radius_m();
        let contact = math::sqrt(2.0 * G_SI * (m1 + m2) / reach);
        let (b, way) = (off_middle(r), anywhere(r));
        let turn = v3::add(self.turn, x.turn);
        let turn = v3::add(turn, strikes((m1, m2), reach, contact, b, way));
        let more = x.mass();
        let s = (self.mass() * math::sqrt(self.a) + more * math::sqrt(x.a)) / (self.mass() + more);
        self.a = s * s;
        self.metal += x.metal;
        self.stone += x.stone;
        self.ice += x.ice;
        self.air += x.air;
        self.hits += 1;
        self.turn = held(turn, m1 + m2, self.radius_m(), self.inertia());
    }
}

/// The gas of a disk, as long as it lasts. It lies as a^-1.
struct Air {
    /// Earth masses at the start.
    mass: f64,
    from: f64,
    outer: f64,
    life: f64,
    star: f64,
    warm: f64,
    friction: f64,
}

impl Air {
    fn left(&self, t: f64) -> f64 {
        self.mass * math::powf((1.0 - t / self.life).max(0.0), 1.5)
    }
    /// Part of its distance a body of the mass `m` sinks in a year.
    fn sinks(&self, a: f64, m: f64, left: f64) -> f64 {
        let star = self.star * SUN_EARTHS;
        let q = m / star;
        let h = THICK * math::sqrt(math::sqrt(a * self.warm));
        // Density of the gas times a^2.
        let there = left * a / (math::TAU * (self.outer - self.from));
        let turns = math::TAU * math::sqrt(self.star / (a * a * a));
        let gap = 1.0 + GAP * q * q / (math::powi(h, 5) * self.friction);
        // The gas can take no more turning than it has mass for.
        let bears = 1.0 + m / (2.0 * math::TAU * there).max(1e-300);
        2.0 * PULL * q * (there / star) / (h * h) * turns / gap / bears
    }
    /// A body with the solids `solid` starts at `a` after `t` years: where it ends when the gas is gone, and the gas it has.
    /// It sinks and draws gas at once. Where it is warm it draws slowly; once it holds its own mass in gas all goes fast, and
    /// it takes what `all` gives in that year. None: a body too light to draw any. Most bodies are looked at in the same years:
    /// `gas` keeps by the step the year and the gas left in it.
    fn carries(
        &self,
        mut a: f64,
        mut t: f64,
        solid: f64,
        edge: f64,
        all: Option<&dyn Fn(f64) -> f64>,
        gas: &mut Vec<(f64, f64)>,
    ) -> (f64, f64) {
        let step = self.life / 40.0;
        let draws = |a: f64| {
            let asks = math::powf(a / (5.0 * self.warm), DRAW_WARM);
            DRAW_YR * math::powf(solid.max(1e-6) / asks, -DRAW_POWER)
        };
        a = a.max(edge);
        // Most bodies wait at one place for long.
        let mut there = None;
        let (mut drawn, mut wraps) = (0.0, 0.0);
        let mut n = 0;
        while t < self.life {
            let v = if a > edge {
                let left = match gas.get(n) {
                    Some(g) if g.0 == t => g.1,
                    _ => {
                        let left = self.left(t);
                        if n < gas.len() {
                            gas[n] = (t, left);
                        } else if n == gas.len() {
                            gas.push((t, left));
                        }
                        left
                    }
                };
                self.sinks(a, solid + drawn, left)
            } else {
                0.0
            };
            n += 1;
            let dt = step.min(0.1 / v.max(1e-300)).min(self.life - t).max(1.0);
            a = (a * math::exp(-v * dt)).max(edge);
            t += dt;
            if let Some(all) = all.filter(|_| wraps < 1.0) {
                let asks = match there {
                    Some((x, asks)) if x == a => asks,
                    _ => draws(a),
                };
                there = Some((a, asks));
                wraps += dt / asks;
                if wraps >= 1.0 {
                    drawn = all(t);
                }
            }
        }
        (
            a,
            if wraps < 1.0 {
                0.5 * solid * wraps
            } else {
                drawn
            },
        )
    }
}

/// Distance against the next one inside at which two bodies of the mass `m` together go on in step: the nearest orbit whose
/// period is to the other as p + 1 to p and that leaves them room.
fn in_step(m: f64, star: f64) -> f64 {
    let k = 1.0 + PUSH * math::cbrt(m / (3.0 * star * SUN_EARTHS));
    let p = (1.0 / (math::powf(k, 1.5) - 1.0)).floor();
    if p >= 1.0 {
        k.max(math::powf((p + 1.0) / p, 2.0 / 3.0))
    } else {
        k
    }
}

/// Bodies (distance, mass), inner ones first, that sank in the gas: a heavy one pushes lighter ones before it, and at the
/// edge of the gas they queue. Who is pushed over the edge by one much heavier falls into the star, and is told as true.
fn queue(at: &mut [(f64, f64)], star: f64, edge: f64) -> Vec<bool> {
    let mut falls = vec![false; at.len()];
    let mut pusher = 0.0;
    for i in (1..at.len()).rev() {
        let (x, y) = (at[i - 1], at[i]);
        let to = y.0 / in_step(x.1 + y.1, star);
        let push = y.1.max(pusher);
        if to < x.0 && push > x.1 {
            at[i - 1].0 = to;
            falls[i - 1] = to < edge && push > MUCH * x.1;
            pusher = push;
        } else {
            pusher = 0.0;
        }
    }
    let mut last: Option<(f64, f64)> = None;
    for (p, _) in at.iter_mut().zip(&falls).filter(|(_, f)| !**f) {
        let from = last.map_or(edge, |q| q.0 * in_step(q.1 + p.1, star));
        p.0 = p.0.max(from);
        last = Some(*p);
    }
    falls
}

/// A body that still hits others, Earth masses.
#[derive(Clone, Debug)]
struct Body {
    a: f64,
    e: f64,
    metal: f64,
    stone: f64,
    /// Turning, kg m^2/s.
    turn: v3::V3,
    moon: f64,
    /// Way the moon circles.
    moon_way: v3::V3,
    hits: u32,
}

impl Body {
    fn escape_ms(&self) -> f64 {
        math::sqrt(2.0 * G_SI * self.mass() * MEARTH_KG / self.radius_m())
    }
    fn mass(&self) -> f64 {
        self.metal + self.stone
    }
    fn radius_m(&self) -> f64 {
        rocky_radius_km(self.mass() * MEARTH_KG) * 1000.0
    }
}

fn dex(r: &mut SeqRng, (mid, spread): (f64, f64)) -> f64 {
    mid * math::powf(10.0, spread * r.normal().clamp(-3.0, 3.0))
}

fn anywhere(r: &mut SeqRng) -> v3::V3 {
    let z = r.range_f64(-1.0, 1.0);
    let (w, s) = (r.range_f64(0.0, math::TAU), math::sqrt(1.0 - z * z));
    [s * math::cos(w), s * math::sin(w), z]
}

/// Hill radius of masses in Earth masses at `a`, AU.
fn hill(a: f64, m: f64, star: f64) -> f64 {
    a * math::cbrt(m / (3.0 * star * SUN_EARTHS))
}

/// The Hill radii between neighbours. A hit changes a few of them, so the others are taken from the round before.
#[derive(Default)]
struct Hills {
    /// Distance and mass of the inner and of the outer one, and the radius: of this round and of the one before.
    now: Vec<((f64, f64), (f64, f64), f64)>,
    before: Vec<((f64, f64), (f64, f64), f64)>,
    /// Where the round before is read.
    at: usize,
}

impl Hills {
    fn anew(&mut self) {
        std::mem::swap(&mut self.now, &mut self.before);
        self.now.clear();
        self.at = 0;
    }
    /// Between the neighbours `x` and `y`, asked from the star outwards.
    fn of(&mut self, x: (f64, f64), y: (f64, f64), star: f64) -> f64 {
        while self.before.get(self.at).is_some_and(|b| b.0 .0 < x.0) {
            self.at += 1;
        }
        let h = match self.before.get(self.at) {
            Some(b) if b.0 == x && b.1 == y => b.2,
            _ => hill(0.5 * (x.0 + y.0), x.1 + y.1, star),
        };
        self.now.push((x, y, h));
        h
    }
}

/// The greatest speed of escape of the bodies, m/s. It grows as the mass^0.365, so only those as heavy as the heaviest
/// but for a hair can have it.
fn most_escape(bodies: &[Body]) -> f64 {
    let heaviest = bodies.iter().map(Body::mass).fold(0.0, f64::max);
    (bodies.iter().filter(|b| b.mass() >= 0.999 * heaviest))
        .map(Body::escape_ms)
        .fold(0.0, f64::max)
}

fn orbit_ms(a: f64, star: f64) -> f64 {
    math::sqrt(G_SI * star * MSUN_KG / (a * AU_KM * 1000.0))
}

/// The most a body can turn before it flies apart, kg m^2/s.
fn most_turn(m_kg: f64, r_m: f64, inertia: f64) -> f64 {
    inertia * math::sqrt(G_SI * m_kg * r_m) * m_kg
}

/// What is left of a turn after a hit: the debris takes what would tear the body.
fn held(turn: v3::V3, m_kg: f64, r_m: f64, inertia: f64) -> v3::V3 {
    let most = TURNS * most_turn(m_kg, r_m, inertia);
    let size = v3::norm(turn);
    if size > most {
        v3::scale(turn, most / size)
    } else {
        turn
    }
}

/// How far from the middle a body hits, against the greatest: every spot of the target is as likely.
fn off_middle(r: &mut SeqRng) -> f64 {
    math::sqrt(r.unit()).min(0.999)
}

/// Turning that two bodies of these masses, kg, bring about their common middle when they touch at `contact` m/s, `b` off it.
fn strikes(m: (f64, f64), reach_m: f64, contact: f64, b: f64, way: v3::V3) -> v3::V3 {
    v3::scale(way, m.0 * m.1 / (m.0 + m.1) * contact * b * reach_m)
}

/// Turn of a body that many small ones made, each from another side: slow, and any way.
fn of_small_ones(m_kg: f64, r_m: f64, r: &mut SeqRng) -> v3::V3 {
    let way = anywhere(r);
    let hours = r.range_f64(10.0, 40.0);
    v3::scale(
        way,
        INERTIA * m_kg * r_m * r_m * math::TAU / (hours * 3600.0),
    )
}

/// Tilt of the axis against the disk, degrees.
fn leans(turn: v3::V3) -> f64 {
    let size = v3::norm(turn);
    let up = if size > 0.0 { turn[2] / size } else { 1.0 };
    math::to_deg(math::acos(up.clamp(-1.0, 1.0)))
}

/// Two bodies meet; what is left of them is one, and the rest is returned as (metal, stone) that is gone.
fn meet(x: &Body, y: &Body, star: f64, r: &mut SeqRng) -> AstroResult<(Body, f64, f64)> {
    let (big, small) = if x.mass() >= y.mass() { (x, y) } else { (y, x) };
    let (m1, m2) = (big.mass() * MEARTH_KG, small.mass() * MEARTH_KG);
    let (r1, r2) = (big.radius_m(), small.radius_m());
    let whole = m1 + m2;
    let a = {
        let s = (big.mass() * math::sqrt(big.a) + small.mass() * math::sqrt(small.a))
            / (big.mass() + small.mass());
        s * s
    };
    let speed = math::hypot(big.e, small.e) * orbit_ms(a, star) / 1000.0;
    // Bodies that only graze meet again until they stay together.
    let mut out = None;
    let mut b = 0.0;
    for _ in 0..12 {
        b = off_middle(r);
        let hit = CollisionInput::new(m1, m2, speed, b)
            .radii(Some(r1 / 1000.0), Some(r2 / 1000.0))
            .at_infinity();
        let o = collision_outcome(&hit)?;
        if o.regime != Regime::HitAndRun {
            out = Some(o);
            break;
        }
    }
    let (rest_kg, moon_kg, contact) = match out {
        Some(o) => (
            o.target_mass_after_kg,
            o.new_moon_mass_kg,
            o.contact_speed_kms * 1000.0,
        ),
        None => (whole, 0.0, math::sqrt(2.0 * G_SI * whole / (r1 + r2))),
    };
    let rest = (rest_kg / whole).clamp(0.0, 1.0) * (big.mass() + small.mass());
    let (metal, stone) = (big.metal + small.metal, big.stone + small.stone);
    let new_moon = moon_kg / MEARTH_KG;
    // Metal lies deepest: stone goes first, into the moon and away.
    let kept_metal = metal.min(rest);
    let kept_stone = rest - kept_metal;
    let old_moons = big.moon + small.moon;
    // A new moon takes the place of the old ones, which fall down; without a new one a small hit leaves the old.
    let keeps_old = new_moon < big.moon && m2 < 0.1 * m1;
    let (moon, falls) = if keeps_old {
        (big.moon, small.moon + new_moon)
    } else {
        (new_moon, old_moons)
    };
    let way = anywhere(r);
    let turn = v3::add(
        v3::add(big.turn, small.turn),
        strikes((m1, m2), r1 + r2, contact, b, way),
    );
    let mut one = Body {
        a,
        e: 0.0,
        metal: kept_metal,
        stone: kept_stone + falls,
        turn,
        moon,
        moon_way: if keeps_old { big.moon_way } else { way },
        hits: big.hits + 1,
    };
    one.turn = held(one.turn, one.mass() * MEARTH_KG, one.radius_m(), INERTIA);
    let escape = one.escape_ms();
    let kick = math::sqrt(-2.0 * math::ln(r.unit_open()));
    one.e = (STIRRED * escape / orbit_ms(a, star) * kick).min(0.4);
    let gone_metal = metal - one.metal;
    let gone_stone = stone + old_moons - one.stone - one.moon;
    Ok((one, gone_metal, gone_stone))
}

/// Turn of a planet in h after `age` years, and the distance of its moon, km: both brake it, the star and the moon.
struct Tides {
    /// The planet, kg and m, its moment of inertia over M R^2, its stiffness against its friction, what it turned, and its moon, kg.
    m: f64,
    r: f64,
    inertia: f64,
    tide: f64,
    turn: f64,
    moon: f64,
}

fn after_tides(b: &Tides, a_au: f64, star: f64, age: f64) -> (f64, Option<f64>) {
    let (m, r, moon) = (b.m, b.r, b.moon);
    let inertia = b.inertia * m * r * r;
    let turn = b.turn.max(inertia * math::TAU / (400.0 * 3600.0));
    let hours = |w: f64| math::TAU / w / 3600.0;
    // The star brakes it too, down to one turn in its year.
    let far_m = a_au * AU_M;
    let sun_kg = star * MSUN_KG;
    let year = inertia * math::sqrt(G_SI * sun_kg / math::powi(far_m, 3));
    let pull = sun_kg / math::powi(far_m, 3);
    let braked = 1.5 * b.tide * G_SI * pull * pull * math::powi(r, 5) * age * YEAR_S;
    let turn = (turn - braked).max(year.min(turn));
    if moon <= 0.0 {
        return (hours(turn / inertia), None);
    }
    let swing = |d: f64| moon * math::sqrt(G_SI * m * d);
    let start = 3.8 * r;
    let all = turn + swing(start);
    let reach = 19.5 * b.tide * math::sqrt(G_SI / m) * math::powi(r, 5) * moon * age * YEAR_S;
    let mut d = math::powf(math::powf(start, 6.5) + reach, 2.0 / 13.0);
    // It goes out only as long as the planet turns faster than it circles.
    let spare = |d: f64| (all - swing(d)) / inertia - math::sqrt(G_SI * m / (d * d * d));
    if spare(d) < 0.0 {
        let (mut lo, mut hi) = (start, d);
        for _ in 0..60 {
            let mid = 0.5 * (lo + hi);
            if spare(mid) > 0.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        d = lo;
    }
    let turn_now = ((all - swing(d)) / inertia).max(math::sqrt(G_SI * m / (d * d * d)));
    let far = 0.4 * hill(a_au, m / MEARTH_KG, star) * AU_KM * 1000.0;
    (hours(turn_now), (d < far).then_some(d / 1000.0))
}

/// The planets of a star. `light` is its luminosity when it was young, Lsun; `age_yr` the age today; `room` where orbits
/// last, AU, from and to, for a second star may leave no more; `calm` >= 1 asks for orbits further apart, for a system
/// that later turned out to cross them.
pub fn form(
    star: f64,
    light: f64,
    age_yr: f64,
    stuff: &DiskStuff,
    room: (f64, f64),
    calm: f64,
    r: &mut SeqRng,
) -> AstroResult<Formed> {
    let warm = math::sqrt(light);
    let whole = (dex(r, (DISK.0, DISK.1)) * star).min(DISK.2 * star) * SUN_EARTHS;
    let size = dex(r, SIZE_AU) * math::sqrt(star);
    let whole_yr = dex(r, GAS_YR) / math::sqrt(star);
    let snow = SNOW_AU * warm;
    let wide = size.max(2.0 * snow);
    // A second star takes what lies beyond the room; a small disk runs dry sooner. [A]
    let outer = wide.min(room.1);
    let from = room.0.min(outer);
    let disk = whole * (outer - from) / wide;
    let gas_yr = whole_yr * math::sqrt(outer / wide);
    let edge = dex(r, GAS_EDGE_AU) * math::cbrt(star);
    let edge = edge.max(from);
    let inner = (dex(r, INNER_AU) * warm).min(0.5 * snow).max(from);
    if !(inner < 0.9 * outer) {
        // No room for a disk that gathers.
        let all = disk * (1.0 + stuff.rock + stuff.ice);
        return Ok(Formed {
            planets: Vec::new(),
            account: Account {
                disk: all,
                gone: all,
                ..Account::default()
            },
            thrown: Vec::new(),
            gas_yr,
            snow_au: snow,
        });
    }
    // The snow line as far as the disk has one.
    let frost = snow.clamp(inner, outer);
    let friction = dex(r, FRICTION);
    let wet_rock = dex(r, BOUND_WATER);
    // Solids lie as a^-1.5: gas as a^-1, and dust drifts inwards in it.
    let root = |a: f64| math::sqrt(a);
    let rock_all = disk * stuff.rock;
    let rock_per = rock_all / (root(outer) - root(inner));
    let rock_in = |a: f64, till: f64| rock_per * (root(till) - root(a)).max(0.0);
    let ice_all = disk * stuff.ice * (outer - frost.max(from)) / (outer - from);
    let mut account = Account {
        disk: disk + rock_all + disk * stuff.ice,
        ..Account::default()
    };
    // Vapour nearer than the snow line.
    account.gone += disk * stuff.ice - ice_all;
    let mut gas = disk;
    let air = Air {
        mass: disk,
        from,
        outer,
        life: gas_yr,
        star,
        warm,
        friction,
    };

    // Beyond the snow line.
    let mut pebble_rock = (1.0 - GATHERED) * rock_in(frost, outer);
    let mut stopped = false;
    let mut pebble_ice = (1.0 - GATHERED) * ice_all;
    let mut far_rock = GATHERED * rock_in(frost, outer);
    let mut far_ice = GATHERED * ice_all;
    let mut cores: Vec<Core> = Vec::new();
    let mut sank: Vec<f64> = Vec::new();
    let mut a = frost * r.range_f64(1.2, 1.9);
    while a < 0.9 * outer {
        let done =
            CORE_YR * math::sqrt(a / snow) * (DISK.0 * star * SUN_EARTHS * DiskStuff::SUN.rock)
                / (whole * stuff.rock).max(1e-9);
        if done > gas_yr {
            break;
        }
        // The core eats a third of the bodies around it, then pebbles until it stops them.
        let near = 1.0 / 3.0;
        let share = ((root((1.3 * a).min(outer)) - root((0.77 * a).max(frost)))
            / (root(outer) - root(frost)))
        .clamp(0.0, 1.0);
        let (mut rock, mut ice) = (near * share * far_rock, near * share * far_ice);
        far_rock -= rock;
        far_ice -= ice;
        let stop = PEBBLES_STOP * star * math::powf(a / 5.0, 0.75);
        let pass = pebble_rock + pebble_ice;
        let take = (CATCH * pass).min((stop - rock - ice).max(0.0)) / pass.max(1e-300);
        stopped |= take < CATCH;
        rock += take * pebble_rock;
        ice += take * pebble_ice;
        pebble_rock -= take * pebble_rock;
        pebble_ice -= take * pebble_ice;
        let core = rock + ice;
        let all = |t: f64| GAS_TAKEN * gas * math::powf((1.0 - t / gas_yr).max(0.0), 1.5);
        let (sunk, drawn) = air.carries(a, done, core, edge, Some(&all), &mut Vec::new());
        let drawn = drawn.min(0.5 * gas);
        gas -= drawn;
        if core + drawn >= LEAST {
            let mut c = Core {
                a,
                e: (0.03 * r.normal()).abs().min(0.12),
                metal: rock * stuff.core,
                stone: rock * (1.0 - stuff.core),
                ice,
                air: drawn,
                turn: [0.0; 3],
                hits: 0,
            };
            // Rock and ice came from all sides, the gas the way of the orbit.
            let (m, rad) = (c.mass() * MEARTH_KG, c.radius_m());
            let solid = core * MEARTH_KG;
            let small = of_small_ones(solid, 1000.0 * rocky_radius_km(solid), r);
            let most = most_turn(m, rad, c.inertia());
            let brings = RING_BRINGS * drawn / c.mass() / c.inertia();
            let gas_turn = most * brings.min(GAS_TURNS);
            c.turn = v3::add(small, [0.0, 0.0, gas_turn]);
            cores.push(c);
            sank.push(sunk);
        } else {
            far_rock += rock;
            far_ice += ice;
            gas += drawn;
        }
        a *= r.range_f64(CORES_APART.0, CORES_APART.1);
    }

    // They sank as long as there was gas; each then has a way behind it.
    let mut places: Vec<(f64, f64)> = (cores.iter().zip(sank))
        .map(|(c, a)| (a, c.mass()))
        .collect();
    let falls = queue(&mut places, star, edge);
    let mut ways: Vec<(f64, f64)> = Vec::new();
    let mut kept = Vec::new();
    for ((mut c, p), falls) in cores.into_iter().zip(places).zip(falls) {
        if falls {
            account.gone += c.mass();
            continue;
        }
        ways.push((p.0, c.a));
        c.a = p.0;
        kept.push(c);
    }
    let mut cores = kept;

    // Pebbles that come over the snow line lose their ice there and feed the embryos.
    let comes = pebble_rock * if stopped { PAST_CORE } else { 1.0 };
    account.left += pebble_rock - comes;
    let dry = comes + (1.0 - GATHERED) * rock_in(inner, frost);

    // Nearer than the snow line: embryos, each with the rock of its ring.
    let mut bodies: Vec<Body> = Vec::new();
    let mut thrown: Vec<f64> = Vec::new();
    let mut at = inner;
    while at < frost {
        let per_area = GATHERED * rock_per / (2.0 * math::TAU * math::powf(at, 1.5));
        let whole = 2.0 * math::TAU * 0.5 * EMBRYO_HILLS * at * at * per_area
            / math::cbrt(3.0 * star * SUN_EARTHS);
        let grown = math::powf(whole, 1.5);
        let next = (at
            + (EMBRYO_HILLS * hill(at, grown, star)).max(0.002 * at) * r.range_f64(0.8, 1.2))
        .min(frost);
        let mid = 0.5 * (at + next);
        let ring = GATHERED * rock_in(at, next);
        // A gas giant throws out what is near its orbit.
        let giant = (cores.iter_mut())
            .find(|c| c.air > c.solid() && (CLEARED.0 * c.a..c.a / CLEARED.0).contains(&mid));
        let stays = if let Some(g) = giant {
            g.throws(CLEARED.1 * ring, mid);
            ring * (1.0 - CLEARED.1)
        } else {
            ring
        };
        account.thrown += ring - stays;
        if ring - stays >= LEAST {
            thrown.push(ring - stays);
        }
        let mut body = Body {
            a: mid,
            e: 0.0,
            metal: stays * stuff.core,
            stone: stays * (1.0 - stuff.core),
            turn: [0.0; 3],
            moon: 0.0,
            moon_way: [0.0; 3],
            hits: 0,
        };
        let (m, rad) = (stays * MEARTH_KG, body.radius_m());
        body.turn = of_small_ones(m, rad, r);
        bodies.push(body);
        at = next;
    }
    let seeds: f64 = bodies.iter().map(Body::mass).sum();
    // Gas of the first stars holds no rock: nothing is there to gather.
    if seeds <= 0.0 {
        bodies.clear();
    }
    let fed = if bodies.is_empty() {
        0.0
    } else {
        CATCH_NEAR * dry
    };
    for b in &mut bodies {
        let more = fed * b.mass() / seeds;
        b.metal += stuff.core * more;
        b.stone += (1.0 - stuff.core) * more;
    }
    account.gone += dry - fed;
    // The embryos sink too, light ones slowly.
    let mut left = Vec::new();
    let mut places: Vec<(f64, f64)> = (bodies.iter())
        .map(|b| {
            let m = b.mass();
            (air.carries(b.a, EMBRYO_YR, m, edge, None, &mut left).0, m)
        })
        .collect();
    let falls = queue(&mut places, star, edge);
    for (b, p) in bodies.iter_mut().zip(&places) {
        b.a = p.0;
    }
    let mut falls = falls.into_iter();
    bodies.retain(|b| {
        let falls = falls.next().unwrap_or(false);
        account.gone += if falls { b.mass() } else { 0.0 };
        !falls
    });
    // Heavy cores that sank through them: some stay behind, the others are hit or thrown.
    for (c, way) in cores.iter_mut().zip(&ways) {
        let mut rest = Vec::with_capacity(bodies.len());
        for mut b in bodies {
            let met = (way.0..way.1).contains(&b.a) && c.mass() > MUCH * b.mass();
            if !met {
                rest.push(b);
            } else if r.unit() < LEFT_BEHIND {
                b.e = b.e.max(0.1);
                rest.push(b);
            } else {
                ends(c, b, star, r, &mut account, &mut thrown);
            }
        }
        bodies = rest;
    }
    cores.sort_by(|x, y| x.a.total_cmp(&y.a));
    let apart = (APART.0 + APART.1 * r.normal().clamp(-2.0, 2.0)) * calm;
    let crosses = CROSSES * calm;
    let mut hills = Hills::default();
    loop {
        let shake = SHAKEN * most_escape(&bodies);
        // Distance, eccentricity, mass, is it a core, and its number there: all in order.
        let mut all: Vec<(f64, f64, f64, bool, usize)> = (bodies.iter().enumerate())
            .map(|(i, b)| {
                let e = b.e.max(shake / orbit_ms(b.a, star)).min(0.4);
                (b.a, e, b.mass(), false, i)
            })
            .collect();
        all.extend(
            cores
                .iter()
                .enumerate()
                .map(|(i, c)| (c.a, c.e, c.mass(), true, i)),
        );
        all.sort_by(|x, y| x.0.total_cmp(&y.0));
        // A heavy one on a long orbit draws out those of the others in time.
        let heavy: Vec<(f64, f64, f64)> = (all.iter().filter(|y| y.3))
            .map(|y| (y.0, y.1, y.2))
            .collect();
        let drawn = |x: &(f64, f64, f64, bool, usize)| {
            (heavy.iter().filter(|y| y.0 != x.0))
                .map(|y| DRAWS_OUT * x.0.min(y.0) / x.0.max(y.0) * y.1 * y.2 / (x.2 + y.2))
                .fold(0.0, f64::max)
        };
        let swings: Vec<f64> = all.iter().map(|x| x.1 + drawn(x)).collect();
        let mut worst: Option<(usize, f64)> = None;
        hills.anew();
        for i in 1..all.len() {
            let (x, y) = (all[i - 1], all[i]);
            let gap = (y.0 * (1.0 - swings[i]) - x.0 * (1.0 + swings[i - 1]))
                / hills.of((x.0, x.2), (y.0, y.2), star);
            let need = if x.3 || y.3 { crosses } else { apart };
            if gap < need && worst.is_none_or(|w| gap / need < w.1) {
                worst = Some((i, gap / need));
            }
        }
        let Some((i, _)) = worst else {
            break;
        };
        let (x, y) = (all[i - 1], all[i]);
        match (x.3, y.3) {
            (false, false) => {
                let (x, y) = (x.4.min(y.4), x.4.max(y.4));
                let other = bodies.remove(y);
                let (one, metal, stone) = meet(&bodies[x], &other, star, r)?;
                account.gone += metal + stone;
                bodies[x] = one;
            }
            (true, true) => {
                let (heavy, light) = if x.2 >= y.2 { (x.4, y.4) } else { (y.4, x.4) };
                let mut small = cores.remove(light);
                let big = &mut cores[if light < heavy { heavy - 1 } else { heavy }];
                let share = small.mass() / big.mass();
                let meets = small
                    .throw_chance(small.a, star)
                    .max(big.throw_chance(small.a, star));
                if r.unit() >= meets {
                    big.swallow(&small, r);
                    continue;
                }
                // Before it is gone its orbit is drawn anew some times, any turning as likely as another: the nearest it
                // came to the star.
                let near = 0.5 * small.a * (1.0 - math::powf(r.unit(), 1.0 / REDRAWN));
                let torn =
                    TORN * small.radius_m() / AU_M * math::cbrt(star * SUN_EARTHS / small.mass());
                let leaves = r.range_f64(LEAVES.0, LEAVES.1);
                let came = small.a;
                small.e = 1.0 - near / came;
                // Too far for the tide, or a pair of stars in the middle that throws it out itself.
                if near < room.0 || (near >= torn && !small.rounds(star, age_yr)) {
                    big.throws(small.mass(), small.a);
                    big.is_left(share, leaves);
                    big.rounds(star, age_yr);
                    account.thrown += small.mass();
                    thrown.push(small.mass());
                    continue;
                }
                // It went in and out through all that circles there.
                let mut rest = Vec::with_capacity(bodies.len());
                for b in bodies {
                    if b.a < came && b.a > near {
                        ends(&mut small, b, star, r, &mut account, &mut thrown);
                    } else {
                        rest.push(b);
                    }
                }
                bodies = rest;
                if near < torn {
                    account.gone += small.mass();
                } else {
                    cores.push(small);
                }
            }
            _ => {
                let (b, c) = if x.3 { (y.4, x.4) } else { (x.4, y.4) };
                let b = bodies.remove(b);
                ends(&mut cores[c], b, star, r, &mut account, &mut thrown);
            }
        }
    }

    // What the giants throw inwards.
    let giants = cores.iter().any(|c| c.air > c.solid() && c.a > 0.5 * snow);
    let falls = far_ice * if giants { 1.0 } else { 0.5 };
    let mut rest_ice = far_ice;
    let mut inside: Vec<Made> = Vec::new();
    for mut b in bodies {
        // A moon that circles against the turn of its planet is drawn down by the tide.
        if v3::dot(b.turn, b.moon_way) < 0.0 {
            b.stone += b.moon;
            b.moon = 0.0;
        }
        if b.mass() < LEAST {
            account.left += b.mass() + b.moon;
            continue;
        }
        let rock = b.mass();
        let radius = b.radius_m();
        let escape = 2.0 * G_SI * rock * MEARTH_KG / radius;
        let target =
            math::powi(radius / 6.371e6, 2) * (1.0 + escape / 4.0e8) / (1.0 + 1.251e8 / 4.0e8);
        let caught = (dex(r, CAUGHT) * target / b.a * falls).min(0.1 * rest_ice);
        rest_ice -= caught;
        let bound =
            wet_rock * rock * (stuff.ice / stuff.rock) / (DiskStuff::SUN.ice / DiskStuff::SUN.rock);
        let bound = bound.min(account.gone.max(0.0));
        account.gone -= bound;
        let water = caught + bound;
        let mass = rock + water;
        let spin = Tides {
            m: rock * MEARTH_KG,
            r: radius,
            inertia: INERTIA,
            tide: TIDE,
            turn: v3::norm(b.turn),
            moon: b.moon * MEARTH_KG,
        };
        let (hours, far) = after_tides(&spin, b.a, star, age_yr);
        let moons: Vec<(f64, f64)> = far.map(|d| (b.moon, d)).into_iter().collect();
        if moons.is_empty() {
            account.left += b.moon;
        }
        account.moons += moons.iter().map(|m| m.0).sum::<f64>();
        let e = LASTS * b.e;
        inside.push(Made {
            a_au: b.a,
            e,
            i_deg: 0.5 * e / super::consts::DEG,
            mass_earth: mass,
            giant: false,
            birth: Birth {
                core: b.metal / mass,
                water: water / mass,
                gas: 0.0,
                nitrogen: water / mass / EARTH_WATER
                    * against_sun(stuff, stuff.nitrogen, DiskStuff::SUN.nitrogen),
                carbon: water / mass / EARTH_WATER
                    * against_sun(stuff, stuff.carbon, DiskStuff::SUN.carbon),
                rotation_h: hours,
                obliquity_deg: leans(b.turn),
                hits: b.hits,
            },
            moons,
        });
    }
    for mut c in cores {
        // The light of the young star lifts a thin air off, as far as it has the strength for its weight.
        let (m, rad) = (c.mass() * MEARTH_KG, c.radius_m());
        let d = c.a * AU_M;
        let caught =
            light * L_SUN * XUV_SATURATED_RATIO * HARD_YR * YEAR_S * rad * rad / (4.0 * d * d);
        let off = (LIFTS * caught * rad / (G_SI * m) / MEARTH_KG).min(c.air);
        c.air -= off;
        account.gone += off;
        let mass = c.mass();
        let giant = c.air / mass > GAS_PLANET;
        let spin = Tides {
            m: mass * MEARTH_KG,
            r: c.radius_m(),
            inertia: c.inertia(),
            tide: if giant { 1.5 / SWINGS } else { TIDE },
            turn: v3::norm(c.turn),
            moon: 0.0,
        };
        let (hours, _) = after_tides(&spin, c.a, star, age_yr);
        let own = GIANT_MOONS * mass;
        let mut moons = Vec::new();
        // A giant near its star cannot hold them.
        if giant && c.a > 0.5 * snow && own < 0.1 * pebble_ice {
            pebble_ice -= own;
            let radius = giant_radius_km(mass * MEARTH_KG);
            let n = r.range_i64(2, 5);
            let parts: Vec<f64> = (0..n).map(|_| r.range_f64(0.1, 1.0)).collect();
            let sum: f64 = parts.iter().sum();
            let mut d = radius * r.range_f64(5.0, 8.0);
            for p in parts {
                moons.push((own * p / sum, d));
                d *= r.range_f64(1.6, 2.4);
            }
        }
        account.moons += moons.iter().map(|m| m.0).sum::<f64>();
        inside.push(Made {
            a_au: c.a,
            e: c.e,
            i_deg: (1.0 * r.normal()).abs().min(4.0),
            mass_earth: mass,
            giant,
            birth: Birth {
                core: c.metal / mass,
                water: c.ice / mass,
                gas: c.air / mass,
                nitrogen: c.ice / mass / EARTH_WATER
                    * against_sun(stuff, stuff.nitrogen, DiskStuff::SUN.nitrogen),
                carbon: c.ice / mass / EARTH_WATER
                    * against_sun(stuff, stuff.carbon, DiskStuff::SUN.carbon),
                rotation_h: hours,
                obliquity_deg: leans(c.turn),
                hits: c.hits,
            },
            moons,
        });
    }
    inside.sort_by(|x, y| x.a_au.total_cmp(&y.a_au));
    account.planets = inside.iter().map(|p| p.mass_earth).sum();
    account.left += far_rock + rest_ice;
    account.gone += pebble_ice + gas;
    let told = account.planets + account.moons + account.left + account.thrown + account.gone;
    // Also refuses a sum that is no number.
    let holds = (told / account.disk - 1.0).abs() <= HOLDS;
    if !holds {
        return Err(AstroError::BadParam(
            "the count of the matter of the disk does not hold",
        ));
    }
    Ok(Formed {
        planets: inside,
        account,
        thrown,
        gas_yr,
        snow_au: snow,
    })
}

/// An embryo that came near a core falls on it or is thrown out for good.
fn ends(
    c: &mut Core,
    b: Body,
    star: f64,
    r: &mut SeqRng,
    account: &mut Account,
    thrown: &mut Vec<f64>,
) {
    let all = b.mass() + b.moon;
    if r.unit() < c.throw_chance(b.a, star) {
        c.throws(all, b.a);
        account.thrown += all;
        thrown.push(all);
    } else {
        let falls = Core {
            a: b.a,
            e: b.e,
            metal: b.metal,
            stone: b.stone + b.moon,
            ice: 0.0,
            air: 0.0,
            turn: b.turn,
            hits: b.hits,
        };
        c.swallow(&falls, r);
    }
}

/// How much of an element the ice of this disk brings, against the disk of the Sun.
fn against_sun(stuff: &DiskStuff, share: f64, sun: f64) -> f64 {
    (share / stuff.ice.max(1e-12)) / (sun / DiskStuff::SUN.ice)
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;
    use we_core::rng::Stream;

    #[test]
    fn a_disk_like_that_of_the_sun_gives_planets_and_loses_nothing() {
        for seed in 0..200u64 {
            let mut r = Stream::root(WorldSeed(seed)).seq();
            let f = form(1.0, 0.9, 4.6e9, &DiskStuff::SUN, ALONE, 1.0, &mut r).unwrap();
            assert!(f.planets.windows(2).all(|w| w[0].a_au < w[1].a_au));
        }
    }

    #[test]
    fn a_second_star_bounds_the_planets_and_what_is_thrown_out_is_counted() {
        let mut thrown = 0.0;
        for seed in 0..100u64 {
            let mut r = Stream::root(WorldSeed(seed)).seq();
            let room = (0.0, 2.0);
            let f = form(1.0, 0.9, 4.6e9, &DiskStuff::SUN, room, 1.0, &mut r).unwrap();
            assert!(f.planets.iter().all(|p| p.a_au < room.1));
            let mut r = Stream::root(WorldSeed(seed)).seq();
            let f = form(1.0, 0.9, 4.6e9, &DiskStuff::SUN, ALONE, 1.0, &mut r).unwrap();
            assert!(f.thrown.iter().sum::<f64>() <= f.account.thrown * (1.0 + 1e-9));
            thrown += f.account.thrown;
        }
        assert!(thrown > 0.0);
    }

    #[test]
    fn who_throws_a_giant_out_is_left_on_a_long_orbit_and_the_tide_rounds_only_near_ones() {
        let giant = |a: f64, air: f64| Core {
            a,
            e: 0.0,
            metal: 5.0,
            stone: 10.0,
            ice: 5.0,
            air,
            turn: [0.0; 3],
            hits: 0,
        };
        let (mut same, mut small) = (giant(5.0, 300.0), giant(5.0, 300.0));
        same.is_left(1.0, 1.0);
        small.is_left(0.1, 1.0);
        assert!((0.4..0.6).contains(&same.e) && small.e < 0.1);
        assert!(!same.rounds(1.0, 4.6e9));
        let mut dives = giant(5.0, 300.0);
        dives.e = 0.995;
        assert!(dives.rounds(1.0, 4.6e9) && dives.e == 0.0 && (0.04..0.06).contains(&dives.a));
    }

    #[test]
    fn bodies_in_the_gas_queue_at_its_edge_in_step() {
        let mut at = [(0.01, 5.0), (0.02, 5.0), (0.9, 5.0)];
        assert!(queue(&mut at, 1.0, 0.06).iter().all(|f| !f));
        assert_eq!(at[0].0, 0.06);
        assert!(at[1].0 / at[0].0 >= in_step(10.0, 1.0) && at[2].0 == 0.9);
        let mut at = [(0.06, 1.0), (0.06, 300.0)];
        assert_eq!(queue(&mut at, 1.0, 0.06), [true, false]);
        assert_eq!(at[1].0, 0.06);
    }
}
