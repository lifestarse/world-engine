//! \[NEW\] The matter of the galaxy from the first minutes to now: one count of mass by element.
//!
//! Hydrogen and helium of the beginning lie around the galaxy, fall in, become stars, and come back with what the stars
//! made. Every solar mass is in one of the stores of [`Stores`]; a flow takes from one what it gives to another, and
//! [`MatterHistory::new`] refuses a history whose sum does not hold or that would take what is not there.
//!
//! The rate of star birth is that of [`Population::sfr`], the lives and remnants are those of `stellar`: nothing of this is
//! said here a second time. Numbers marked \[A\] are rounded and agree with each other and with the Sun; they were made up
//! for this model after the usual ones of supernovae and giant stars and are \[unverified\].

use super::consts::{H_BURNING_LIMIT, M_MAX, OMEGA_B, OMEGA_M};
use super::cosmology::t_now;
use super::population::{Imf, Population};
use super::stellar::{death_age, remnant_of, Death, Remnant, RemnantKind};
use super::StarsConfig;
use crate::error::{invalid, positive, AstroError, AstroResult};
use std::sync::OnceLock;
use we_core::error::InvalidReason;
use we_core::math;

/// The elements that are counted; the last one is all others together.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(usize)]
pub enum Element {
    H,
    He,
    C,
    N,
    O,
    Ne,
    Mg,
    Si,
    S,
    Fe,
    Rest,
}

pub const ELEMENTS: usize = 11;
/// Masses by element, in the order of [`Element`].
pub type Mix = [f64; ELEMENTS];

/// Shares of the first minutes: hydrogen and a quarter of helium.
pub const PRIMORDIAL: Mix = [0.753, 0.247, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
/// Surface of the Sun by mass (iron to hydrogen), the zero of [Fe/H]. [unverified]
pub const SUN_FE_TO_H: f64 = 0.00129 / 0.7381;
/// Share of the mass of burnt hydrogen that leaves as light. [unverified]
const BURN: f64 = 0.0071;
/// \[A\] Gas that falls in for the galaxy and its surroundings, Msun: enough for all its stars.
const AROUND_MSUN: f64 = 3.0e11;
/// \[A\] The gas a galaxy holds for each yearly solar mass of stars, yr.
const GAS_YR: f64 = 4.0e9;
/// \[A\] Gas blown out for good for each mass of stars born.
const BLOWN: f64 = 0.9;
/// \[A\] White dwarfs that explode for each solar mass of stars born, over the age of the universe.
const DWARF_BLASTS: f64 = 0.9e-3;
/// \[A\] The first of them come so long after the birth, yr; then ever fewer, as 1/t.
const DWARF_FIRST_YR: f64 = 1.2e8;
const DWARF_MSUN: f64 = 1.38;
/// \[A\] What an exploding white dwarf becomes, Msun; the sum is [`DWARF_MSUN`].
const DWARF_GIVES: Mix = [0.0, 0.0, 0.05, 0.0, 0.14, 0.0, 0.01, 0.16, 0.09, 0.70, 0.23];
const STEP_YR: f64 = 4.0e7;
const BINS: usize = 70;
/// The count may be off by so much of the whole.
const HOLDS: f64 = 1.0e-9;

/// \[A\] New heavy elements of a star that explodes, Msun, by its mass at birth.
const BLAST_MASS: [f64; 5] = [8.0, 13.0, 15.0, 18.0, 25.0];
const BLAST: [(Element, [f64; 5]); 9] = [
    (Element::C, [0.03, 0.10, 0.13, 0.17, 0.25]),
    (Element::N, [0.02, 0.032, 0.036, 0.044, 0.056]),
    (Element::O, [0.05, 0.22, 0.38, 0.85, 2.40]),
    (Element::Ne, [0.01, 0.05, 0.12, 0.23, 0.55]),
    (Element::Mg, [0.005, 0.04, 0.06, 0.11, 0.20]),
    (Element::Si, [0.005, 0.06, 0.07, 0.09, 0.14]),
    (Element::S, [0.002, 0.03, 0.034, 0.04, 0.06]),
    (Element::Fe, [0.01, 0.08, 0.08, 0.08, 0.08]),
    (Element::Rest, [0.005, 0.02, 0.026, 0.034, 0.06]),
];
/// \[A\] New carbon and nitrogen of a star that ends as a white dwarf, Msun.
const GIANT_MASS: [f64; 5] = [1.0, 1.5, 2.5, 4.0, 8.0];
const GIANT_C: [f64; 5] = [0.0, 0.001, 0.003, 0.0012, 0.0006];
const GIANT_N: [f64; 5] = [0.0004, 0.001, 0.002, 0.006, 0.02];

fn along(xs: &[f64; 5], ys: &[f64; 5], x: f64) -> f64 {
    if x <= xs[0] {
        return ys[0];
    }
    for i in 1..5 {
        if x <= xs[i] {
            return ys[i - 1] + (ys[i] - ys[i - 1]) * (x - xs[i - 1]) / (xs[i] - xs[i - 1]);
        }
    }
    ys[4]
}

/// What a star of mass `m` gives new when it ends, Msun. One that bursts and leaves a black hole keeps silicon and iron,
/// the innermost; one that falls in whole gave only its wind.
fn made_by(m: f64, end: &Remnant) -> Mix {
    let mut y = [0.0; ELEMENTS];
    match end.kind {
        RemnantKind::WhiteDwarf if m >= 0.9 => {
            y[Element::He as usize] = 0.02 * m;
            y[Element::C as usize] = along(&GIANT_MASS, &GIANT_C, m);
            y[Element::N as usize] = along(&GIANT_MASS, &GIANT_N, m);
        }
        RemnantKind::NeutronStar | RemnantKind::BlackHole
            if end.death == Death::CoreCollapseSupernova =>
        {
            y[Element::He as usize] = 0.10 * m;
            for (e, ys) in &BLAST {
                if end.kind == RemnantKind::BlackHole && *e >= Element::Si {
                    continue;
                }
                y[*e as usize] = along(&BLAST_MASS, ys, m);
            }
        }
        RemnantKind::BlackHole | RemnantKind::None => {
            y[Element::He as usize] = 0.05 * m;
            y[Element::C as usize] = 0.008 * m;
        }
        _ => {}
    }
    y
}

/// Where the mass is, Msun. The sum is the same for ever; `light` is the mass that left as light of the stars.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Stores {
    /// Gas around the galaxy that may still fall in.
    pub around: f64,
    pub gas: Mix,
    /// Gas blown out for good.
    pub blown: Mix,
    pub stars: f64,
    pub remnants: f64,
    pub light: f64,
    /// Dark matter of the galaxy. It weighs and passes through all else; nothing takes from it or gives to it while
    /// `StarsConfig::dark_coupling` is 0.
    pub dark: f64,
}

impl Stores {
    pub fn total(&self) -> f64 {
        self.around
            + self.gas.iter().sum::<f64>()
            + self.blown.iter().sum::<f64>()
            + self.stars
            + self.remnants
            + self.light
            + self.dark
    }
}

/// Stars of one mass bin.
struct Kind {
    /// Stars for each solar mass born.
    number: f64,
    mass: f64,
    remnant: f64,
    dwarf: bool,
    life_steps: usize,
    made: Mix,
}

/// The matter of the galaxy over time, up to now.
#[derive(Clone, Debug)]
pub struct MatterHistory {
    /// Shares of the gas by element at the end of each step.
    mixes: Vec<Mix>,
    /// Stars born until the end of each step, Msun.
    born: Vec<f64>,
    first_yr: f64,
    pub now: Stores,
}

impl MatterHistory {
    /// The history that belongs to the default stars of the engine, reckoned once.
    pub fn standard() -> AstroResult<&'static MatterHistory> {
        static ONE: OnceLock<AstroResult<MatterHistory>> = OnceLock::new();
        ONE.get_or_init(|| MatterHistory::new(&Population::new(StarsConfig::default())))
            .as_ref()
            .map_err(Clone::clone)
    }

    pub fn new(pop: &Population) -> AstroResult<MatterHistory> {
        pop.cfg.validated()?;
        let z = pop.cfg.metallicity;
        let ratio = math::powf(M_MAX / H_BURNING_LIMIT, 1.0 / BINS as f64);
        let mut kinds = Vec::with_capacity(BINS);
        let mut lo = H_BURNING_LIMIT;
        for i in 0..BINS {
            let hi = if i + 1 == BINS { M_MAX } else { lo * ratio };
            let number = Imf::number(lo, hi);
            let mass = Imf::mass(lo, hi) / number;
            let end = remnant_of(mass, z)?;
            kinds.push(Kind {
                number,
                mass,
                remnant: end.mass_msun,
                dwarf: end.kind == RemnantKind::WhiteDwarf,
                life_steps: (math::round(death_age(mass) / STEP_YR) as usize).max(1),
                made: made_by(mass, &end),
            });
            lo = hi;
        }
        let steps = (t_now() / STEP_YR) as usize;
        let blasts: Vec<f64> = (0..=steps)
            .map(|k| {
                if k as f64 * STEP_YR < DWARF_FIRST_YR {
                    0.0
                } else {
                    1.0 / k as f64
                }
            })
            .collect();
        let all: f64 = blasts.iter().sum();

        let mut st = Stores {
            around: AROUND_MSUN,
            gas: [0.0; ELEMENTS],
            blown: [0.0; ELEMENTS],
            stars: 0.0,
            remnants: 0.0,
            light: 0.0,
            dark: AROUND_MSUN * (OMEGA_M - OMEGA_B) / OMEGA_B,
        };
        let whole = st.total();
        let mut dwarfs = 0.0;
        let mut births: Vec<f64> = Vec::with_capacity(steps);
        let mut mixes: Vec<Mix> = Vec::with_capacity(steps);
        let mut born = Vec::with_capacity(steps);
        for k in 0..steps {
            let (from, till) = (k as f64 * STEP_YR, (k + 1) as f64 * STEP_YR);
            let birth = pop.formed_between(from, till);
            let held = birth / STEP_YR * GAS_YR + birth * (1.0 + BLOWN);
            let falls = (held - st.gas.iter().sum::<f64>()).max(0.0);
            if falls > st.around {
                return Err(AstroError::BadParam(
                    "no gas is left for the stars that are born",
                ));
            }
            st.around -= falls;
            for (g, p) in st.gas.iter_mut().zip(PRIMORDIAL) {
                *g += falls * p;
            }
            let gas: f64 = st.gas.iter().sum();
            let mix = if gas > 0.0 {
                st.gas.map(|g| g / gas)
            } else {
                PRIMORDIAL
            };
            for i in 0..ELEMENTS {
                st.gas[i] -= birth * mix[i] * (1.0 + BLOWN);
                st.blown[i] += birth * mix[i] * BLOWN;
            }
            st.stars += birth;
            births.push(birth);
            mixes.push(mix);
            born.push(born.last().copied().unwrap_or(0.0) + birth);

            for s in &kinds {
                let Some(b) = k.checked_sub(s.life_steps).filter(|b| births[*b] > 0.0) else {
                    continue;
                };
                let n = births[b] * s.number;
                let back = s.mass - s.remnant;
                // What is new was hydrogen of this star; it makes no more than it has.
                let made: f64 = s.made.iter().sum();
                let burnt = made / (1.0 - BURN);
                let part = if burnt > 0.0 {
                    (back * mixes[b][0] / burnt).min(1.0)
                } else {
                    0.0
                };
                st.stars -= n * s.mass;
                st.remnants += n * s.remnant;
                if s.dwarf {
                    dwarfs += n * s.remnant;
                }
                for i in 0..ELEMENTS {
                    st.gas[i] += n * (back * mixes[b][i] + part * s.made[i]);
                }
                st.gas[0] -= n * part * burnt;
                st.light += n * part * (burnt - made);
            }
            let wanted: f64 =
                (0..k).map(|b| births[b] * blasts[k - b]).sum::<f64>() * DWARF_BLASTS / all;
            let blown_up = wanted.min(dwarfs / DWARF_MSUN);
            dwarfs -= blown_up * DWARF_MSUN;
            st.remnants -= blown_up * DWARF_MSUN;
            for (g, y) in st.gas.iter_mut().zip(DWARF_GIVES) {
                *g += blown_up * y;
            }

            let least = st
                .gas
                .iter()
                .chain(&st.blown)
                .copied()
                .fold(st.stars.min(st.remnants), f64::min);
            if (st.total() / whole - 1.0).abs() > HOLDS || least < -HOLDS * AROUND_MSUN {
                return Err(AstroError::BadParam(
                    "the count of the matter of the galaxy does not hold",
                ));
            }
        }
        Ok(MatterHistory {
            mixes,
            born,
            first_yr: pop.cfg.first_stars_yr,
            now: st,
        })
    }

    /// Shares by element of the gas a star was born from at cosmic time `t`, yr. After now it stays as it is now.
    pub fn mix_at(&self, t: f64) -> AstroResult<Mix> {
        let t = positive("t_yr", t)?;
        let x = (t / STEP_YR - 0.5).clamp(0.0, (self.mixes.len() - 1) as f64);
        let i = (x as usize).min(self.mixes.len() - 2);
        let f = x - i as f64;
        let mut out = self.mixes[i];
        for (o, b) in out.iter_mut().zip(self.mixes[i + 1]) {
            *o += f * (b - *o);
        }
        Ok(out)
    }

    /// [Fe/H] of that gas, dex; gas without iron is told as -5.
    pub fn feh_at(&self, t: f64) -> AstroResult<f64> {
        let mix = self.mix_at(t)?;
        let r = mix[Element::Fe as usize] / mix[Element::H as usize] / SUN_FE_TO_H;
        Ok(if r > 1.0e-5 { math::log10(r) } else { -5.0 })
    }

    fn born_before(&self, t: f64) -> f64 {
        let x = (t / STEP_YR).clamp(0.0, self.born.len() as f64);
        let i = (x as usize).min(self.born.len() - 1);
        let before = if i == 0 { 0.0 } else { self.born[i - 1] };
        before + (x - i as f64) * (self.born[i] - before)
    }

    /// The birth time of a star drawn with `u` in [0, 1) among all that were born between two times, yr: many stars come
    /// from the time when many were born.
    pub fn birth_time(&self, u: f64, from: f64, till: f64) -> AstroResult<f64> {
        let (from, till) = (from.max(self.first_yr), till.min(t_now()));
        if !(till > from) {
            return Err(invalid(
                "till",
                InvalidReason::OutOfRange {
                    lo: from,
                    hi: t_now(),
                    got: till,
                },
            ));
        }
        let (a, b) = (self.born_before(from), self.born_before(till));
        let want = a + u.clamp(0.0, 1.0) * (b - a);
        let (mut lo, mut hi) = (from, till);
        for _ in 0..60 {
            let mid = 0.5 * (lo + hi);
            if self.born_before(mid) < want {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Ok(0.5 * (lo + hi))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sun_comes_out_of_the_gas_of_its_time() {
        let h = MatterHistory::standard().unwrap();
        let ordinary = h.now.total() - h.now.dark;
        assert!((ordinary / AROUND_MSUN - 1.0).abs() < HOLDS);
        assert!(h.feh_at(t_now() - 4.57e9).unwrap().abs() < 0.15);
        assert!(h.feh_at(1.0e9).unwrap() < -1.0);
        let t = h.birth_time(0.5, 0.0, t_now()).unwrap();
        assert!((2.0e9..6.0e9).contains(&t), "{t}");
    }
}
