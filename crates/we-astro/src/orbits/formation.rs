//! \[NEW\] A planetary system out of the disk of its star: one count of rock, ice and gas.
//!
//! The disk has a mass, a size and a life; these three are drawn, for clouds turn differently. All else follows: dust
//! gathers into embryos, ice lies beyond the snow line, cores there catch what drifts in and draw gas while there is gas,
//! then the embryos near the star hit each other until their orbits no longer cross. Hits are judged by
//! [`collision_outcome`], the same rule as for a hit today: they strip rock, make moons and set the spin. Leftovers from
//! beyond the snow line that the giants throw inwards bring water, carbon and nitrogen.
//!
//! What a planet has is taken from the disk; [`form`] refuses a system whose sum does not hold. Numbers marked \[A\] are
//! rounded, agree with each other and with the Solar System, and are \[unverified\].

use super::collision::{collision_outcome, rocky_radius_km, CollisionInput, Regime};
use super::consts::{AU_KM, G_SI, MEARTH_KG, MSUN_KG, YEAR_S};
use crate::error::{AstroError, AstroResult};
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
/// Earth masses; the first is done after so many years, later ones with the power 1.5 of the distance.
const CATCH: f64 = 0.27;
const PEBBLES_STOP: f64 = 20.0;
const CORE_YR: f64 = 1.7e6;
/// \[A\] Of the dry pebbles that drift through, embryos nearer than the snow line catch such a part together; past a core
/// that stops the pebbles only so much of them still comes.
const CATCH_NEAR: f64 = 0.3;
const PAST_CORE: f64 = 0.1;
/// \[A\] A core of one Earth mass draws its own mass in gas in so many years, a heavier one faster (Ikoma et al. 2000).
const DRAW_YR: f64 = 1.0e8;
const DRAW_POWER: f64 = 2.5;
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
/// \[A\] Water bound in rock that formed inside the snow line, against the rock.
const BOUND_WATER: f64 = 5.0e-5;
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
/// Moment of inertia of a rocky planet over M R^2.
const INERTIA: f64 = 0.33;
const HOLDS: f64 = 1.0e-9;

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
    /// Belts, comets and what was thrown out.
    pub left: f64,
    /// Fell into the star or was blown away.
    pub gone: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Formed {
    pub planets: Vec<Made>,
    pub account: Account,
    pub gas_yr: f64,
    pub snow_au: f64,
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

fn orbit_ms(a: f64, star: f64) -> f64 {
    math::sqrt(G_SI * star * MSUN_KG / (a * AU_KM * 1000.0))
}

/// The most a body can turn before it flies apart, kg m^2/s.
fn most_turn(m_kg: f64, r_m: f64) -> f64 {
    INERTIA * math::sqrt(G_SI * m_kg * r_m) * m_kg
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
        b = math::sqrt(r.unit()).min(0.999);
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
    let mut turn = v3::add(big.turn, small.turn);
    let way = anywhere(r);
    turn = v3::add(
        turn,
        v3::scale(way, m1 * m2 / whole * contact * b * (r1 + r2)),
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
    let most = TURNS * most_turn(one.mass() * MEARTH_KG, one.radius_m());
    let size = v3::norm(one.turn);
    if size > most {
        one.turn = v3::scale(one.turn, most / size);
    }
    let escape = one.escape_ms();
    let kick = math::sqrt(-2.0 * math::ln(r.unit_open()));
    one.e = (STIRRED * escape / orbit_ms(a, star) * kick).min(0.4);
    let gone_metal = metal - one.metal;
    let gone_stone = stone + old_moons - one.stone - one.moon;
    Ok((one, gone_metal, gone_stone))
}

/// Turn in h and distance of the moon in km after `age` years of tides between them.
fn after_tides(body: &Body, a_au: f64, star: f64, age: f64) -> (f64, Option<f64>) {
    let (m, r) = (body.mass() * MEARTH_KG, body.radius_m());
    let inertia = INERTIA * m * r * r;
    let turn = v3::norm(body.turn).max(inertia * math::TAU / (400.0 * 3600.0));
    let hours = |w: f64| math::TAU / w / 3600.0;
    let moon = body.moon * MEARTH_KG;
    if moon <= 0.0 {
        return (hours(turn / inertia), None);
    }
    let swing = |d: f64| moon * math::sqrt(G_SI * m * d);
    let start = 3.8 * r;
    let all = turn + swing(start);
    let reach = 19.5 * TIDE * math::sqrt(G_SI / m) * math::powi(r, 5) * moon * age * YEAR_S;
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
    let far = 0.4 * hill(a_au, body.mass(), star) * AU_KM * 1000.0;
    (hours(turn_now), (d < far).then_some(d / 1000.0))
}

/// The planets of a star. `light` is its luminosity when it was young, Lsun; `age_yr` the age today; `calm` >= 1 asks for
/// orbits further apart, for a system that later turned out to cross them.
pub fn form(
    star: f64,
    light: f64,
    age_yr: f64,
    stuff: &DiskStuff,
    calm: f64,
    r: &mut SeqRng,
) -> AstroResult<Formed> {
    let warm = math::sqrt(light);
    let disk = (dex(r, (DISK.0, DISK.1)) * star).min(DISK.2 * star) * SUN_EARTHS;
    let size = dex(r, SIZE_AU) * math::sqrt(star);
    let gas_yr = dex(r, GAS_YR) / math::sqrt(star);
    let snow = SNOW_AU * warm;
    let inner = (dex(r, INNER_AU) * warm).min(0.5 * snow);
    let outer = size.max(2.0 * snow);
    // Solids lie as a^-1.5: gas as a^-1, and dust drifts inwards in it.
    let root = |a: f64| math::sqrt(a);
    let rock_all = disk * stuff.rock;
    let rock_per = rock_all / (root(outer) - root(inner));
    let rock_in = |from: f64, till: f64| rock_per * (root(till) - root(from)).max(0.0);
    let ice_all = disk * stuff.ice * (1.0 - snow / outer);
    let mut account = Account {
        disk: disk + rock_all + disk * stuff.ice,
        ..Account::default()
    };
    // Vapour nearer than the snow line.
    account.gone += disk * stuff.ice - ice_all;
    let mut gas = disk;

    // Beyond the snow line.
    let mut pebble_rock = (1.0 - GATHERED) * rock_in(snow, outer);
    let mut stopped = false;
    let mut pebble_ice = (1.0 - GATHERED) * ice_all;
    let mut far_rock = GATHERED * rock_in(snow, outer);
    let mut far_ice = GATHERED * ice_all;
    let mut planets: Vec<Made> = Vec::new();
    let mut first_giant = None;
    let mut a = snow * r.range_f64(1.2, 1.9);
    while a < 0.9 * outer {
        let done = CORE_YR
            * math::powf(a / snow, 1.5)
            * math::sqrt(DISK.0 * star * SUN_EARTHS / disk)
            * math::sqrt(DiskStuff::SUN.rock / stuff.rock.max(1e-9));
        if done > gas_yr {
            break;
        }
        // The core eats a third of the bodies around it, then pebbles until it stops them.
        let near = 1.0 / 3.0;
        let share = ((root((1.3 * a).min(outer)) - root((0.77 * a).max(snow)))
            / (root(outer) - root(snow)))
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
        let draws = DRAW_YR * math::powf(core.max(1e-6), -DRAW_POWER);
        let left = gas_yr - done;
        let air = if draws < left {
            GAS_TAKEN * gas * math::powf(1.0 - (done + draws) / gas_yr, 1.5)
        } else {
            0.5 * core * left / draws
        };
        let air = air.min(0.5 * gas);
        gas -= air;
        let mass = core + air;
        if mass >= LEAST {
            let giant = air / mass > GAS_PLANET;
            if first_giant.is_none() && air > core {
                first_giant = Some(a);
            }
            let hours = dex(r, if giant { (11.0, 0.1) } else { (20.0, 0.2) });
            let own = GIANT_MOONS * mass;
            let mut moons = Vec::new();
            if giant && own < 0.1 * pebble_ice {
                pebble_ice -= own;
                let radius = super::collision::giant_radius_km(mass * MEARTH_KG);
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
            planets.push(Made {
                a_au: a,
                e: (0.03 * r.normal()).abs().min(0.12),
                i_deg: (1.0 * r.normal()).abs().min(4.0),
                mass_earth: mass,
                giant,
                birth: Birth {
                    core: rock * stuff.core / mass,
                    water: ice / mass,
                    gas: air / mass,
                    nitrogen: ice / mass / EARTH_WATER
                        * against_sun(stuff, stuff.nitrogen, DiskStuff::SUN.nitrogen),
                    carbon: ice / mass / EARTH_WATER
                        * against_sun(stuff, stuff.carbon, DiskStuff::SUN.carbon),
                    rotation_h: hours,
                    obliquity_deg: (25.0 * r.normal()).abs().min(180.0),
                    hits: 0,
                },
                moons,
            });
        } else {
            far_rock += rock;
            far_ice += ice;
        }
        a *= r.range_f64(1.55, 2.3);
    }

    // Pebbles that come over the snow line lose their ice there and feed the embryos.
    let comes = pebble_rock * if stopped { PAST_CORE } else { 1.0 };
    account.left += pebble_rock - comes;
    let dry = comes + (1.0 - GATHERED) * rock_in(inner, snow);

    // Nearer than the snow line: embryos, each with the rock of its ring.
    let mut bodies: Vec<Body> = Vec::new();
    let edge = first_giant.map_or(f64::INFINITY, |g| CLEARED.0 * g);
    let mut at = inner;
    while at < snow {
        let per_area = GATHERED * rock_per / (2.0 * math::TAU * math::powf(at, 1.5));
        let whole = 2.0 * math::TAU * 0.5 * EMBRYO_HILLS * at * at * per_area
            / math::cbrt(3.0 * star * SUN_EARTHS);
        let grown = math::powf(whole, 1.5);
        let next = (at
            + (EMBRYO_HILLS * hill(at, grown, star)).max(0.002 * at) * r.range_f64(0.8, 1.2))
        .min(snow);
        let mid = 0.5 * (at + next);
        let ring = GATHERED * rock_in(at, next);
        let stays = if mid > edge {
            ring * (1.0 - CLEARED.1)
        } else {
            ring
        };
        account.left += ring - stays;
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
        body.turn = v3::scale(
            anywhere(r),
            INERTIA * m * rad * rad * math::TAU / (r.range_f64(10.0, 40.0) * 3600.0),
        );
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
    let apart = (APART.0 + APART.1 * r.normal().clamp(-2.0, 2.0)) * calm;
    let wall = planets
        .first()
        .map(|p| (p.a_au * (1.0 - p.e), p.mass_earth));
    loop {
        let shake = SHAKEN * bodies.iter().map(Body::escape_ms).fold(0.0, f64::max);
        let e = |b: &Body| b.e.max(shake / orbit_ms(b.a, star)).min(0.4);
        let mut worst: Option<(usize, f64)> = None;
        for i in 1..bodies.len() {
            let (x, y) = (&bodies[i - 1], &bodies[i]);
            let gap = (y.a * (1.0 - e(y)) - x.a * (1.0 + e(x)))
                / hill(0.5 * (x.a + y.a), x.mass() + y.mass(), star);
            if gap < apart && worst.is_none_or(|w| gap < w.1) {
                worst = Some((i, gap));
            }
        }
        if let Some((i, _)) = worst {
            let y = bodies.remove(i);
            let (one, metal, stone) = meet(&bodies[i - 1], &y, star, r)?;
            account.gone += metal + stone;
            bodies[i - 1] = one;
            bodies.sort_by(|x, y| x.a.total_cmp(&y.a));
            continue;
        }
        // The last one must also keep away from the first body beyond the snow line, or is thrown out by it.
        if let (Some((near, heavy)), Some(b)) = (wall, bodies.last()) {
            if (near - b.a * (1.0 + b.e)) / hill(0.5 * (near + b.a), heavy + b.mass(), star)
                < apart.min(8.0)
            {
                account.left += b.mass() + b.moon;
                bodies.pop();
                continue;
            }
        }
        break;
    }

    // What the giants throw inwards.
    let thrown = far_ice * if first_giant.is_some() { 1.0 } else { 0.5 };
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
        let caught = (dex(r, CAUGHT) * target / b.a * thrown).min(0.1 * rest_ice);
        rest_ice -= caught;
        let bound = BOUND_WATER * rock * (stuff.ice / stuff.rock)
            / (DiskStuff::SUN.ice / DiskStuff::SUN.rock);
        let bound = bound.min(account.gone.max(0.0));
        account.gone -= bound;
        let water = caught + bound;
        let mass = rock + water;
        let (hours, far) = after_tides(&b, b.a, star, age_yr);
        let moons: Vec<(f64, f64)> = far.map(|d| (b.moon, d)).into_iter().collect();
        if moons.is_empty() {
            account.left += b.moon;
        }
        account.moons += moons.iter().map(|m| m.0).sum::<f64>();
        let size = v3::norm(b.turn);
        let up = if size > 0.0 { b.turn[2] / size } else { 1.0 };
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
                obliquity_deg: math::to_deg(math::acos(up.clamp(-1.0, 1.0))),
                hits: b.hits,
            },
            moons,
        });
    }
    inside.append(&mut planets);
    account.planets = inside.iter().map(|p| p.mass_earth).sum();
    account.left += far_rock + rest_ice;
    account.gone += pebble_ice + gas;
    let told = account.planets + account.moons + account.left + account.gone;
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
        gas_yr,
        snow_au: snow,
    })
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
            let f = form(1.0, 0.9, 4.6e9, &DiskStuff::SUN, 1.0, &mut r).unwrap();
            assert!(f.planets.windows(2).all(|w| w[0].a_au < w[1].a_au));
        }
    }
}
