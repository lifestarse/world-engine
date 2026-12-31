//! \[NEW\] The matter of a galaxy from the first minutes to now: one count of mass by element.
//!
//! A lump of dark matter draws hydrogen and helium of the beginning with it; they fall in, become stars, and come back
//! with what the stars made. Every solar mass is in one of the stores of [`Stores`]; a flow takes from one what it gives
//! to another, and [`MatterHistory::of_halo`] refuses a history whose sum does not hold or that would take what is not there.
//!
//! A galaxy also grows by the galaxies that fall into it. How often follows from how the lumps grow (`growth`); what each
//! brings is what its own history gave it until then ([`Before`]): the stars with their ages and iron, the gas, the blown
//! out gas that the heavier lump can hold. What one gains is taken from what the lump draws in, so nothing is there twice;
//! the lumps that are counted today are those that were not swallowed.
//!
//! How many stars are born follows from the gas that is there; [`super::Population::sfr`] reads it from here. How the
//! lump grows is said in `growth`, the lives and remnants of stars in `stellar`. Numbers marked \[A\] are rounded and agree
//! with each other, with the Sun and with the Milky Way; they are \[unverified\].

use super::beginning::beginning;
use super::consts::{H_BURNING_LIMIT, M_MAX, OMEGA_B, OMEGA_M};
use super::cosmology::t_now;
use super::growth::{brought_by, circling_km_s, first_stars, lump_mass, sinks_in_yr, GALAXY_LUMPS};
use super::population::Imf;
use super::stellar::{death_age, remnant_of, Death, Remnant, RemnantKind};
use crate::error::{invalid, positive, AstroError, AstroResult};
use serde::{Deserialize, Serialize};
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

/// Shares of the first minutes ([`beginning`]).
pub fn primordial() -> Mix {
    let mut m = [0.0; ELEMENTS];
    m[Element::He as usize] = beginning().helium;
    m[Element::H as usize] = 1.0 - beginning().helium;
    m
}

/// Surface of the Sun by mass (iron to hydrogen), the zero of [Fe/H]. [unverified]
pub const SUN_FE_TO_H: f64 = 0.00129 / 0.7381;
/// Share of the mass of burnt hydrogen that leaves as light. [unverified]
const BURN: f64 = 0.0071;
/// \[A\] The gas a galaxy holds for each yearly solar mass of stars today, yr; it falls with the age, as all of a galaxy
/// circles faster when it is young. So long where bodies circle with [`GAS_KM_S`], longer where slower: the gas of a small
/// galaxy lies thin.
const GAS_YR: f64 = 4.0e9;
const GAS_KM_S: f64 = 160.0;
/// \[A\] The blasts of new stars blow out as much gas as became stars where bodies circle so fast, km/s; more where they
/// circle slower, for the blast has the same force everywhere and what it lifts out must be faster than the pull. The speed
/// is the one a lump of this mass has today: in young lumps bodies circle faster, but their gas lies closer to the blasts,
/// and in reckoned galaxies the two about cancel (Muratov et al. 2015). [unverified]
const BLOWN_KM_S: f64 = 140.0;
const BLOWN_POWER: f64 = 4.0;
const BLOWN_MOST: f64 = 1000.0;
/// \[A\] A lump that grew heavier by this power of its mass takes back so much of the gas it had blown out.
const COMES_BACK: f64 = 2.0;
/// \[A\] Gas with so few heavy elements, by mass, has half its cold clouds: without dust hydrogen hardly pairs, and what is
/// not paired stays warm (Krumholz & Dekel 2012). The gas of the first stars cools by the little that pairs without dust.
const COLD_WITH: f64 = 0.006;
const COLD_WITHOUT: f64 = 0.02;
/// \[A\] In a heavier lump the gas that falls in is heated by the fall and stays out, Msun, and how sharply.
const HOT_MSUN: f64 = 6.0e11;
const HOT_POWER: f64 = 2.0;
/// Heavy elements of the stars whose ends are reckoned, by mass.
const METALS: [f64; 4] = [0.0002, 0.002, 0.008, 0.02];
/// White dwarfs that explode for each solar mass of stars born, over the age of the universe (Maoz & Graur 2017).
const DWARF_BLASTS: f64 = 1.3e-3;
/// \[A\] The first of them come so long after the birth, yr; then ever fewer, as 1/t.
const DWARF_FIRST_YR: f64 = 1.2e8;
const DWARF_MSUN: f64 = 1.38;
/// \[A\] What an exploding white dwarf becomes, Msun; the sum is [`DWARF_MSUN`].
const DWARF_GIVES: Mix = [0.0, 0.0, 0.05, 0.0, 0.14, 0.0, 0.01, 0.16, 0.09, 0.70, 0.23];
/// Two galaxies that meet: the smaller one, weighing the part x of the greater, stirs up so much of its gas that the part
/// a x^b of it becomes stars at once or is blown out with them (Cox et al. 2008). [unverified]
const STIRS: (f64, f64) = (0.55, 0.69);
/// Lumps that bring a galaxy with them, by their weight today: from 10^8.5 to 10^14.25 Msun, in steps of 0.25 dex. What
/// falls in with lighter ones is told as gas alone.
const SMALLER: (f64, f64, usize) = (8.5, 0.25, 24);
/// So many steps are taken together when galaxies fall in.
const TOGETHER: usize = 6;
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
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stores {
    /// Ordinary matter of the lump that is in no galaxy of it: still on its way or hot around it.
    pub around: f64,
    pub gas: Mix,
    /// Gas blown out, or heated: as its galaxy fell into this one, or lost by stars that fell in. It comes back as the lump
    /// grows.
    pub blown: Mix,
    pub stars: f64,
    pub remnants: f64,
    /// Stars and remnants of the small galaxies that fell in and still circle in the lump.
    pub circling: f64,
    pub light: f64,
    /// Dark matter of the galaxy. It weighs and passes through all else; nothing takes from it or gives to it.
    pub dark: f64,
}

impl Stores {
    pub fn total(&self) -> f64 {
        self.around
            + self.gas.iter().sum::<f64>()
            + self.blown.iter().sum::<f64>()
            + self.stars
            + self.remnants
            + self.circling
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

/// What a galaxy was at the beginning of a step, for the greater one it fell into then.
#[derive(Clone, Debug)]
struct Before {
    /// Mass of its lump.
    lump: f64,
    /// Its stars by the step of their birth, Msun, and what they were made of.
    births: Vec<f64>,
    mixes: Vec<Mix>,
    now: Stores,
    /// White dwarfs among the remnants, Msun, and stars that have ended, in number.
    dwarfs: f64,
    dead: f64,
}

/// The matter of the galaxy over time, up to now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MatterHistory {
    /// Shares by element of what the stars of each step were born from, wherever they were born; where none were, of the
    /// gas.
    mixes: Vec<Mix>,
    /// Stars of the galaxy born until the end of each step, Msun: wherever they were born, and those born in it.
    born: Vec<f64>,
    born_here: Vec<f64>,
    /// \[NEW\] Part of the lump that came as whole lumps with a galaxy in each, and not as gas and dark matter.
    pub from_lumps: f64,
    pub first_yr: f64,
    pub halo_msun: f64,
    /// Stars alive now, in number.
    pub stars_now: f64,
    pub now: Stores,
}

/// What the galaxies that fall in bring in one step.
#[derive(Default)]
struct Comes {
    /// Part of what the lump gains that comes with them.
    lumpy: f64,
    /// Their gas, also what they had blown out, Msun, and the matter in their lumps that never was in a galaxy.
    gas: Mix,
    bare: f64,
    /// How often the gas is used up by the stir.
    stirred: f64,
}

/// The galaxies that fall into others, by the weight of their lumps today, each after those that fall into it.
fn smaller() -> AstroResult<&'static [Vec<Before>]> {
    static ALL: OnceLock<AstroResult<Vec<Vec<Before>>>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut all = Vec::with_capacity(SMALLER.2);
        for i in 0..SMALLER.2 {
            let lump = math::powf(10.0, SMALLER.0 + i as f64 * SMALLER.1);
            let past = MatterHistory::among(lump, &all)?.1;
            all.push(past);
        }
        Ok(all)
    })
    .as_deref()
    .map_err(Clone::clone)
}

/// The kinds of stars by what they are made of; every galaxy has the same.
fn all_kinds() -> AstroResult<&'static [Vec<Kind>; METALS.len()]> {
    static ALL: OnceLock<AstroResult<[Vec<Kind>; METALS.len()]>> = OnceLock::new();
    ALL.get_or_init(|| {
        let [a, b, c, d] = METALS.map(kinds_of);
        Ok([a?, b?, c?, d?])
    })
    .as_ref()
    .map_err(Clone::clone)
}

fn kinds_of(z: f64) -> AstroResult<Vec<Kind>> {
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
    Ok(kinds)
}

impl MatterHistory {
    /// The history of a galaxy in a lump of this mass today, told in steps of 0.05 dex; each is reckoned once.
    pub fn of_halo(halo_msun: f64) -> AstroResult<&'static MatterHistory> {
        static ALL: [OnceLock<AstroResult<MatterHistory>>; GALAXY_LUMPS.2] =
            [const { OnceLock::new() }; GALAXY_LUMPS.2];
        let i = math::round(
            (math::log10(positive("halo_msun", halo_msun)?) - GALAXY_LUMPS.0) / GALAXY_LUMPS.1,
        )
        .clamp(0.0, (GALAXY_LUMPS.2 - 1) as f64) as usize;
        ALL[i]
            .get_or_init(|| {
                let lump = math::powf(10.0, GALAXY_LUMPS.0 + i as f64 * GALAXY_LUMPS.1);
                // It takes all the galaxies that may fall in, and those that fell into them.
                we_core::kept::try_kept("matter", &lump, || {
                    Ok(MatterHistory::among(lump, smaller()?)?.0)
                })
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The history of a galaxy into which the galaxies `smaller` fall, and what it was at the times others may take it.
    fn among(halo_msun: f64, smaller: &[Vec<Before>]) -> AstroResult<(MatterHistory, Vec<Before>)> {
        let kinds = all_kinds()?;
        let first_yr = first_stars(halo_msun);
        let new_gas = primordial();
        let ordinary = halo_msun * OMEGA_B / OMEGA_M;
        let steps = (t_now() / STEP_YR) as usize + 1;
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
            around: ordinary,
            gas: [0.0; ELEMENTS],
            blown: [0.0; ELEMENTS],
            stars: 0.0,
            remnants: 0.0,
            circling: 0.0,
            light: 0.0,
            dark: halo_msun - ordinary,
        };
        let whole = st.total();
        let mut dwarfs = 0.0;
        let mut dead = 0.0;
        let mut births: Vec<f64> = Vec::with_capacity(steps);
        let mut mixes: Vec<Mix> = Vec::with_capacity(steps);
        let mut here: Vec<f64> = Vec::with_capacity(steps);
        let mut past: Vec<Before> = Vec::with_capacity(steps / TOGETHER + 1);
        // What falls in with galaxies during the steps taken together, for one of them.
        let mut comes = Comes::default();
        let mut from_lumps = 0.0;
        for k in 0..steps {
            if k % TOGETHER == 0 {
                let from = k as f64 * STEP_YR;
                let till = ((k + TOGETHER) as f64 * STEP_YR).min(t_now());
                past.push(Before {
                    lump: lump_mass(halo_msun, from.max(STEP_YR)),
                    births: births.clone(),
                    mixes: mixes.clone(),
                    now: st,
                    dwarfs,
                    dead,
                });
                comes = Comes::default();
                let j = past.len() - 1;
                if j > 0 {
                    let (at, mid) = (past[j].lump, lump_mass(halo_msun, 0.5 * (from + till)));
                    let more = lump_mass(halo_msun, till) - at;
                    let half = math::powf(10.0, 0.5 * SMALLER.1);
                    let brought: Vec<f64> = smaller
                        .iter()
                        .map(|s| brought_by(mid, s[j].lump / half, s[j].lump * half, from, till))
                        .collect();
                    let all: f64 = brought.iter().sum();
                    let fits = (more.max(0.0) / all.max(f64::MIN_POSITIVE)).min(1.0);
                    from_lumps += all * fits;
                    comes.lumpy = all * fits / more.max(f64::MIN_POSITIVE);
                    let parts = math::ceil((till - from) / STEP_YR - 1e-9);
                    for (s, m) in smaller.iter().zip(brought) {
                        let (s, n) = (&s[j], m * fits / s[j].lump);
                        if n <= 0.0 {
                            continue;
                        }
                        // Orbits differ: of those that would take just the time left, half are in.
                        let slow = sinks_in_yr(s.lump / mid, from) / (t_now() - from);
                        let sunk = n / (1.0 + slow * slow);
                        let mut left = n * s.lump * OMEGA_B / OMEGA_M;
                        for (i, g) in comes.gas.iter_mut().enumerate() {
                            let x = n * (s.now.gas[i] + s.now.blown[i]);
                            *g += x / parts;
                            left -= x;
                        }
                        let stars = s.now.stars + s.now.remnants;
                        let circling = (n - sunk) * stars + n * s.now.circling;
                        st.stars += sunk * s.now.stars;
                        st.remnants += sunk * s.now.remnants;
                        st.circling += circling;
                        st.light += n * s.now.light;
                        let gone = sunk * stars + circling + n * s.now.light;
                        st.around -= gone;
                        comes.bare += (left - gone).max(0.0) / parts;
                        dwarfs += sunk * s.dwarfs;
                        dead += sunk * s.dead;
                        for b in 0..k {
                            let (own, new) = (births[b], sunk * s.births[b]);
                            if new > 0.0 {
                                for (o, x) in mixes[b].iter_mut().zip(s.mixes[b]) {
                                    *o = (*o * own + x * new) / (own + new);
                                }
                                births[b] = own + new;
                            }
                        }
                        let (a, b) = STIRS;
                        let stirs = a * math::powf(s.lump / mid, b);
                        comes.stirred -= sunk / parts * math::ln(1.0 - stirs);
                    }
                }
            }
            let (from, till) = (k as f64 * STEP_YR, (k + 1) as f64 * STEP_YR);
            let (from, till) = (from, till.min(t_now()));
            let mid = 0.5 * (from + till);
            let lump = lump_mass(halo_msun, mid);
            let more = lump_mass(halo_msun, till)
                - if k == 0 {
                    0.0
                } else {
                    lump_mass(halo_msun, from)
                };
            let cold = 1.0 / (1.0 + math::powf(lump / HOT_MSUN, HOT_POWER));
            let bare = more.max(0.0) * OMEGA_B / OMEGA_M * (1.0 - comes.lumpy) + comes.bare;
            let falls = (bare * cold).min(st.around);
            st.around -= falls;
            for i in 0..ELEMENTS {
                st.gas[i] += falls * new_gas[i] + comes.gas[i] * cold;
                st.blown[i] += comes.gas[i] * (1.0 - cold);
                st.around -= comes.gas[i];
            }
            if k > 0 {
                let grown = lump_mass(halo_msun, from) / lump_mass(halo_msun, till);
                let back = cold * (1.0 - math::powf(grown.min(1.0), COMES_BACK));
                for (g, b) in st.gas.iter_mut().zip(&mut st.blown) {
                    *g += *b * back;
                    *b -= *b * back;
                }
            }
            let gas: f64 = st.gas.iter().sum();
            let mix = if gas > 0.0 {
                st.gas.map(|g| g / gas)
            } else {
                new_gas
            };
            let speed = circling_km_s(lump, t_now()) / BLOWN_KM_S;
            let blown = math::powf(speed, -BLOWN_POWER).min(BLOWN_MOST);
            // Gas turns into stars and is blown out in proportion to what is left of it.
            let metals = 1.0 - mix[Element::H as usize] - mix[Element::He as usize];
            let paired = COLD_WITHOUT + (1.0 - COLD_WITHOUT) * metals / (metals + COLD_WITH);
            let lasts = GAS_YR * mid / t_now() * GAS_KM_S / circling_km_s(lump, mid) / paired;
            let part =
                ((till - from.max(first_yr)).max(0.0) / lasts) * (1.0 + blown) + comes.stirred;
            let birth = gas * (1.0 - math::exp(-part)) / (1.0 + blown);
            for i in 0..ELEMENTS {
                st.gas[i] -= birth * mix[i] * (1.0 + blown);
                st.blown[i] += birth * mix[i] * blown;
            }
            st.stars += birth;
            births.push(birth);
            mixes.push(mix);
            here.push(birth);

            // Stars that fell in circle every way: what they lose strikes the hot gas of a heavy lump and stays in it.
            let heated = |here: &[f64], births: &[f64], b: usize| {
                if births[b] > 0.0 {
                    (1.0 - cold) * (1.0 - here[b] / births[b])
                } else {
                    0.0
                }
            };
            for i in 0..BINS {
                let Some(b) = k
                    .checked_sub(kinds[0][i].life_steps)
                    .filter(|b| births[*b] > 0.0)
                else {
                    continue;
                };
                let metals = 1.0 - mixes[b][Element::H as usize] - mixes[b][Element::He as usize];
                let row = METALS.iter().rposition(|z| metals >= *z).unwrap_or(0);
                let s = &kinds[row][i];
                dead += births[b] * s.number;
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
                let hot = heated(&here, &births, b);
                for i in 0..ELEMENTS {
                    let used = if i == 0 { burnt } else { 0.0 };
                    let given = n * (back * mixes[b][i] + part * (s.made[i] - used));
                    st.gas[i] += given * (1.0 - hot);
                    st.blown[i] += given * hot;
                }
                st.light += n * part * (burnt - made);
            }
            let (mut wanted, mut above) = (0.0, 0.0);
            for b in 0..k {
                let n = births[b] * blasts[k - b] * DWARF_BLASTS / all;
                wanted += n;
                above += n * heated(&here, &births, b);
            }
            let above = if wanted > 0.0 { above / wanted } else { 0.0 };
            let blown_up = wanted.min(dwarfs / DWARF_MSUN);
            dwarfs -= blown_up * DWARF_MSUN;
            st.remnants -= blown_up * DWARF_MSUN;
            for (i, y) in DWARF_GIVES.into_iter().enumerate() {
                st.gas[i] += blown_up * y * (1.0 - above);
                st.blown[i] += blown_up * y * above;
            }

            let least = st
                .gas
                .iter()
                .chain(&st.blown)
                .copied()
                .fold(st.stars.min(st.remnants), f64::min);
            if (st.total() / whole - 1.0).abs() > HOLDS || least < -HOLDS * whole {
                return Err(AstroError::BadParam(
                    "the count of the matter of the galaxy does not hold",
                ));
            }
        }
        let so_far = |x: &[f64]| {
            x.iter()
                .scan(0.0, |sum, b| {
                    *sum += b;
                    Some(*sum)
                })
                .collect::<Vec<f64>>()
        };
        let one = MatterHistory {
            stars_now: births.iter().sum::<f64>() * Imf::number(H_BURNING_LIMIT, M_MAX) - dead,
            born: so_far(&births),
            born_here: so_far(&here),
            mixes,
            from_lumps: from_lumps / halo_msun,
            first_yr,
            halo_msun,
            now: st,
        };
        Ok((one, past))
    }

    /// \[NEW\] Part of the stars of the galaxy that were born in others and came with them.
    pub fn born_elsewhere(&self) -> f64 {
        match (self.born.last(), self.born_here.last()) {
            (Some(all), Some(here)) if *all > 0.0 => 1.0 - here / all,
            _ => 0.0,
        }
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

    /// Stars born in the galaxy itself in a year at the time `t` up to now, Msun.
    pub fn births_per_yr(&self, t: f64) -> f64 {
        if t < self.first_yr {
            return 0.0;
        }
        let last = self.born_here.len() - 1;
        let rate = |i: usize| {
            let from = (i as f64 * STEP_YR).max(self.first_yr);
            let till = ((i + 1) as f64 * STEP_YR).min(t_now());
            let before = if i == 0 { 0.0 } else { self.born_here[i - 1] };
            if till - from > 0.25 * STEP_YR {
                (self.born_here[i] - before) / (till - from)
            } else {
                0.0
            }
        };
        let x = (t / STEP_YR - 0.5).clamp(0.0, last as f64);
        let i = (x as usize).min(last.saturating_sub(1));
        rate(i) + (x - i as f64) * (rate(i + 1) - rate(i))
    }

    /// \[NEW\] Stars of the galaxy born until the time `t`, wherever they were born, Msun.
    pub fn born_before(&self, t: f64) -> f64 {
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
        let h = MatterHistory::of_halo(1.3e12).unwrap();
        let ordinary = h.now.total() - h.now.dark;
        assert!((ordinary / (1.3e12 * OMEGA_B / OMEGA_M) - 1.0).abs() < 0.13);
        assert!(h.feh_at(t_now() - 4.57e9).unwrap().abs() < 0.2);
        assert!(h.feh_at(1.0e9).unwrap() < -1.0);
        let t = h.birth_time(0.5, 0.0, t_now()).unwrap();
        assert!((4.0e9..8.0e9).contains(&t), "{t}");
    }

    #[test]
    fn great_galaxies_are_made_of_others_and_nothing_is_lost() {
        let of = |m: f64| MatterHistory::of_halo(m).unwrap();
        for m in [1.0e11, 1.0e12, 1.0e13, 1.0e14] {
            assert!((of(m).now.total() / of(m).halo_msun - 1.0).abs() < 1.0e-9);
        }
        assert!(of(1.0e12).born_elsewhere() < 0.3);
        assert!(of(1.0e14).born_elsewhere() > 0.6);
        // What stars that fell in lose stays hot: the greatest galaxies hardly make stars any more.
        let new = |m: f64| of(m).births_per_yr(t_now() - 1.0e8) / of(m).now.stars;
        assert!(new(1.0e14) < 0.1 * new(1.0e12));
    }
}
