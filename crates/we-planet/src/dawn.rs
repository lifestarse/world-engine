//! \[NEW\] The history of life of a planet, from bare rock to bodies of many cells: one count, no dates by dice.
//!
//! Life begins where water touches rock that gives it chemical energy, on shores that dry and wet again, in ice or in
//! wet rock. From then on every new way to live is found by trying: it takes so many born cells, and cells are born only as
//! fast as there is energy and food for them. So a warm, bright world with land goes fast, and a dark sea under ice hardly
//! ever leaves its first cells. Oxygen is what stays when more carbon is buried than volcanoes and rock take back.
//!
//! Chance is in one thing only: how lucky the tries are (a mean of one for each step). Numbers marked \[A\] are rounded so
//! that a planet like the Earth goes through its steps at about the times known from its rocks; they are \[unverified\].

use crate::climate::mean_rain_mm;
use crate::consts::{G_E, M_E};
use crate::records::WaterState;
use crate::rng::u;
use crate::surface::npp_miami;
use serde::{Deserialize, Serialize};
use we_core::math::{self, clamp, sqrt};
use we_core::rng::SeqRng;

/// Before this the ground melts again and again under great hits, Gyr.
pub const FIRST_SAFE_GYR: f64 = 0.1;
/// \[A\] The hits fade with this time, Gyr.
const HITS_FADE_GYR: f64 = 0.2;
/// Length of one step of the count, Gyr.
const STEP_GYR: f64 = 0.01;
/// The climate is reckoned anew after so much time, Gyr, but never more often than [`MOST_SCENES`] times.
const SCENE_GYR: f64 = 0.4;
const MOST_SCENES: usize = 24;

/// \[A\] Beginnings of life for each Gyr, with the chemical energy or the shores of the Earth: at vents on the floor of a
/// sea, on shores, in ice that light reaches, in wet rock.
const BEGINS: [(Place, f64); 4] = [
    (Place::Vents, 1.5),
    (Place::Shores, 1.5),
    (Place::Ice, 0.1),
    (Place::Rock, 0.05),
];
/// \[A\] The same for life that comes with a rock knocked off a planet of the same star that has it already: tons of the
/// rock of Mars fall on the Earth in a year, but few cells outlive the blow, the way and the fall (Mileikowsky et al. 2000).
const BROUGHT: f64 = 0.3;
/// \[A\] What it costs to link the first chains, J/mol: in the cold it goes slower.
const LINK_J: f64 = 50_000.0;

/// Cells born in a year in the seas of the Earth today (Whitman et al. 1998).
const CELLS_A_YEAR: f64 = 1.7e30;
/// Carbon bound by life on the Earth today, kg a year.
pub const EARTH_GROWTH_KG: f64 = 1.05e14;
/// \[A\] Growth against that of the Earth today: on the chemistry of rock and water; on light with hydrogen, iron or
/// sulphur; on light with water in the sea; the same with merged cells, which sink; and what land adds under a cover.
const BY_ROCK: f64 = 1.0e-4;
const BY_LIGHT: f64 = 0.01;
const BY_WATER: f64 = 0.3;
const BY_MERGED: f64 = 0.45;
const BY_LAND: f64 = 0.55;
/// Land of the Earth against all its ground.
pub const EARTH_LAND: f64 = 0.29;
/// \[A\] From the equator to the poles a planet cools by so much, K.
pub(crate) const TO_THE_POLES_K: f64 = 45.0;
/// \[A\] Light that ice on the sea lets through to life, against open water.
pub(crate) const UNDER_ICE: f64 = 0.1;
/// Growth of the land of the Earth by [`npp_miami`] in the belts of [`belts`], g/m2/yr.
const EARTH_BELTS_G: f64 = 1010.2;
/// How much of the wear of the land of the Earth falls to each of the belts, had all of them no ice; with its ice they
/// make 1. And the part of the Earth free of ice.
const WARM_BELTS: [f64; 5] = [0.4050, 0.3114, 0.1841, 0.0837, 0.0293];
const EARTH_THAWED: f64 = 0.9080;
/// The same for the open part of its sea.
const EARTH_OPEN: f64 = 0.91;

/// \[A\] Cells that are born, on the mean, until one finds the way.
const TRIES_MATS: f64 = 5.0e33;
const TRIES_LIGHT: f64 = 2.0e34;
const TRIES_WATER: f64 = 3.0e37;
const TRIES_MERGE: f64 = 2.5e38;
const TRIES_BODIES: f64 = 1.5e38;
const TRIES_MOVERS: f64 = 5.0e38;
const TRIES_LAND: f64 = 6.0e38;
/// \[A\] A cell taken in pays for its keep where there is oxygen to burn with; without it only so many tries count.
const MERGE_UNBURNT: f64 = 0.02;
const BURNS_O2_BAR: f64 = 2.0e-5;
/// Warmest water each way of life bears, K: any cell, cells with light, merged cells, bodies.
const BEARS: [f64; 4] = [395.0, 346.0, 333.0, 320.0];

/// \[A\] Oxygen of the Earth against its own terms, burial of carbon today = 1: what volcanoes and vents take, by the square
/// of the heat; what the weathering of land takes at the oxygen of today, by the root of the oxygen.
const TAKEN_BY_VENTS: f64 = 0.08;
const TAKEN_BY_LAND: f64 = 0.92;
const EARTH_O2_BAR: f64 = 0.21;
/// \[A\] Above this everything that grows burns down, bar.
const FIRE_O2_BAR: f64 = 0.35;
/// Oxygen that shields the land from the hard light of the star, bar.
const SHIELD_O2_BAR: f64 = 0.002;
/// Thickest body that oxygen soaks through at that of the Earth, mm: sqrt(6 D c / use), use 0.1 ml/g/h.
const SOAKS_MM: f64 = 1.6;
/// \[A\] A body that moves by its own muscles is at least so thick, mm.
const MOVER_MM: f64 = 0.5;

/// Where life began.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Vents,
    Shores,
    Ice,
    Rock,
    /// On another planet of the star; a rock brought it.
    Neighbour,
}

/// Where water is liquid.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Waters {
    /// Under the sky.
    Open,
    /// Under a lid of ice, held liquid by the heat of the planet.
    UnderIce,
    /// Under ice, liquid only because ammonia keeps it so.
    Brine,
    /// In the pores of the rock.
    InRock,
}

/// A step of life.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Cells that live on the chemistry of rock and water.
    Cells,
    /// Films of many kinds of cells that live on each other's leavings: the body of a world without bodies.
    Mats,
    /// Light, with hydrogen, iron or sulphur.
    Light,
    /// Light, with water: oxygen is let out.
    WaterSplit,
    /// A cell that took in another and keeps it as its power house.
    Merged,
    /// Bodies of many cells.
    Bodies,
    /// Bodies thick enough to move by themselves.
    Movers,
    /// Bodies that cover the land.
    LandCover,
}

/// How cells came to make one body.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// Daughters stay together: all of one kin.
    Staying,
    /// Lone cells crawl together, also strangers.
    Gathering,
    /// One great cell with many kernels, walled off later.
    OneCell,
}

/// What a planet offers to life at one time.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Scene {
    pub sea: Option<Waters>,
    pub t_k: f64,
    /// Heat out of the ground against that of the Earth, for each area.
    pub heat: f64,
    /// Does the sea touch rock, or ice pressed solid by its own weight.
    pub floor: bool,
    /// Light that life can use against that of the Earth.
    pub light: f64,
    /// Land against all ground.
    pub land: f64,
    /// What a cover of bodies binds on a piece of land against the Earth, by warmth, rain, light and phosphorus.
    pub green: f64,
    /// Area of the planet against that of the Earth.
    pub area: f64,
    pub tectonics: bool,
    /// Carbon that can still become air, bar.
    pub carbon_bar: f64,
}

/// The history of life of a planet till its snapshot.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dawn {
    /// Steps that still hold, with the age of the planet at each, Gyr, in order of time.
    pub steps: Vec<(Step, f64)>,
    /// Steps that were lost again, with the age at the loss.
    pub lost: Vec<(Step, f64)>,
    pub place: Option<Place>,
    pub sea: Option<Waters>,
    /// How the first bodies came together, and how many times bodies arose.
    pub way: Option<Way>,
    pub times: u32,
    /// Thickest simple body the air allows, mm.
    pub body_mm: f64,
    /// Carbon that life binds, kg a year: all that any eater can live on.
    pub growth_kg_yr: f64,
    /// The part of it bound by the cover of the land; the rest grows in the water.
    pub land_growth_kg_yr: f64,
    pub o2_bar: f64,
    pub ch4_bar: f64,
}

impl Dawn {
    /// Age of the planet at a step that still holds, Gyr.
    pub fn at(&self, step: Step) -> Option<f64> {
        self.steps.iter().find(|s| s.0 == step).map(|s| s.1)
    }
    pub fn alive(&self) -> bool {
        self.at(Step::Cells).is_some()
    }

    /// The Earth, by its rocks (not reckoned): ages of the planet, Gyr. A younger twin has fewer steps.
    pub fn of_earth(age_gyr: f64, o2_bar: f64) -> Dawn {
        let known = [
            (Step::Cells, 0.6),
            (Step::Mats, 0.9),
            (Step::Light, 1.0),
            (Step::WaterSplit, 1.6),
            (Step::Merged, 2.7),
            (Step::Bodies, 3.0),
            (Step::Movers, 3.95),
            (Step::LandCover, 4.1),
        ];
        let steps: Vec<(Step, f64)> = known.into_iter().filter(|s| s.1 <= age_gyr).collect();
        let has = |x: Step| steps.iter().any(|s| s.0 == x);
        // No oxygen before life splits water, and nothing grows or gives gas before there is life.
        let o2_bar = if has(Step::WaterSplit) { o2_bar } else { 0.0 };
        let lives = if has(Step::Cells) { 1.0 } else { 0.0 };
        let covered = steps.iter().any(|s| s.0 == Step::LandCover);
        let land = if covered {
            EARTH_GROWTH_KG * BY_LAND
        } else {
            0.0
        };
        Dawn {
            steps,
            lost: Vec::new(),
            place: (age_gyr >= 0.6).then_some(Place::Vents),
            sea: Some(Waters::Open),
            way: (age_gyr >= 3.0).then_some(Way::Staying),
            times: if age_gyr >= 3.0 { 25 } else { 0 },
            body_mm: SOAKS_MM * sqrt(o2_bar / EARTH_O2_BAR),
            growth_kg_yr: lives * EARTH_GROWTH_KG * BY_MERGED + land,
            land_growth_kg_yr: land,
            o2_bar,
            ch4_bar: lives * 1.7e-6,
        }
    }

    fn drop_steps(&mut self, gone: &[Step], now: f64) {
        let lost = &mut self.lost;
        self.steps.retain(|s| {
            let stays = !gone.contains(&s.0);
            if !stays {
                lost.push((s.0, now));
            }
            stays
        });
    }
}

/// Part of the light of a star of this heat that can drive life (0.40 to 0.75 um), against that of the Sun.
pub fn usable_light(teff_k: f64) -> f64 {
    let part = |t: f64| {
        let glow = |um: f64| 1.0 / (math::powi(um, 5) * (math::exp(14_387.77 / (um * t)) - 1.0));
        let band: f64 = (0..14)
            .map(|i| glow(0.4125 + 0.025 * f64::from(i)) * 0.025)
            .sum();
        // Whole glow by the law of Stefan and Boltzmann, in the same measure.
        band / (math::powi(math::PI, 4) / 15.0 * math::powi(t / 14_387.77, 4))
    };
    part(teff_k.max(500.0)) / part(5772.0)
}

/// Of a thing that is needed: twice of it does less than twice as much. The Earth = 1.
fn half_sated(x: f64) -> f64 {
    2.0 * x / (1.0 + x)
}

/// What a cover of bodies on land has to live on besides warmth and rain, the Earth = 1: light, and phosphorus, which only
/// fresh rock gives. Rock is made fresh as fast as the heat of the planet drives it up, and hardly where no plates move.
pub fn fed_and_lit(heat: f64, tectonics: bool, light: f64) -> f64 {
    half_sated(heat * if tectonics { 1.0 } else { 0.3 }) * half_sated(light.max(0.0))
}

/// Mean heat of five belts of the same area from the equator to a pole, C.
fn belts(t_k: f64) -> [f64; 5] {
    std::array::from_fn(|i| {
        let x = 0.1 + 0.2 * i as f64;
        t_k - 273.15 + TO_THE_POLES_K * (1.0 / 3.0 - x * x)
    })
}

/// What warmth and rain let grow on a piece of land, the Earth = 1.
pub fn warm_and_wet(t_k: f64, land: f64) -> f64 {
    let rain = mean_rain_mm(t_k, 1.0 - land);
    let sum: f64 = belts(t_k).iter().map(|t| npp_miami(*t, rain)).sum();
    sum / 5.0 / EARTH_BELTS_G
}

/// Part of ground or sea of such a heat over the year, C, that is free of ice: where it is under -12 C no summer thaws it.
fn thawed(t_c: f64) -> f64 {
    clamp((t_c + 12.0) / 10.0, 0.0, 1.0)
}

/// \[NEW\] How fast rock gives way on land and under the sea, for heat and ice, the Earth of today = 1 (13.7 K e-fold,
/// Walker, Hays & Kasting 1981). Frozen land has no water that runs, and a sea under ice takes nothing from the air. The
/// deep of an open sea is water, so it never gets colder than that freezes.
pub fn rock_wears(t_k: f64) -> (f64, f64) {
    const FOLD_K: f64 = 13.7;
    /// The deep sea is colder than the mean of the ground, K; that of the Earth, K; and the least, K.
    const DEEP: (f64, f64, f64) = (13.0, 275.0, 271.0);
    let (mut land, mut open) = (0.0, 0.0);
    for (t_c, much) in belts(t_k).into_iter().zip(WARM_BELTS) {
        let free = thawed(t_c);
        land += free * much;
        open += free / 5.0;
    }
    let deep = (t_k - DEEP.0).max(DEEP.2) - DEEP.1;
    (
        land * math::exp((t_k - 288.0) / FOLD_K),
        open / EARTH_THAWED * math::exp(deep / FOLD_K),
    )
}

/// Light that the ice of the sea leaves to life, the Earth = 1.
fn open_sea(t_k: f64) -> f64 {
    let open: f64 = belts(t_k).iter().map(|t| thawed(*t).max(UNDER_ICE)).sum();
    open / 5.0 / EARTH_OPEN
}

/// Speed of the first chemistry at a heat, against that at 288 K; hot water breaks what it links.
fn links(t_k: f64) -> f64 {
    let t = t_k.min(330.0);
    let up = math::exp(-LINK_J / 8.314 * (1.0 / t - 1.0 / 288.0));
    up * clamp((395.0 - t_k) / 65.0, 0.0, 1.0)
}

/// Where the water is liquid, and whether it touches rock. `water_bar` is its weight on the ground, `heat_w` the heat out
/// of the ground, W/m2; `icy` marks a planet built of ice, with its ammonia.
pub fn where_liquid(
    state: WaterState,
    t_k: f64,
    water_bar: f64,
    gravity_ms2: f64,
    heat_w: f64,
    icy: bool,
) -> (Option<Waters>, bool) {
    if water_bar <= 0.05 {
        return (None, false);
    }
    // Water pressed by more than this freezes from below, bar.
    let floor = water_bar < 10_000.0;
    if state == WaterState::Liquid {
        return (Some(Waters::Open), floor);
    }
    if t_k >= 273.0 {
        return (None, false);
    }
    let depth = water_bar * 1.0e5 / (1000.0 * gravity_ms2);
    // Ice carries heat as 567/T W/(m K).
    let lid = |melts: f64| 567.0 * math::ln((melts / t_k).max(1.0)) / heat_w.max(1.0e-9);
    if lid(273.0) < depth {
        return (Some(Waters::UnderIce), floor);
    }
    if icy && lid(190.0) < depth {
        return (Some(Waters::Brine), floor);
    }
    // Rock keeps pores down to 10 km on the Earth and carries 3 W/(m K).
    if 3.0 * (273.0 - t_k) / heat_w.max(1.0e-9) < 10_000.0 * G_E / gravity_ms2 {
        return (Some(Waters::InRock), true);
    }
    (None, false)
}

/// Weight of the water on the ground, bar.
pub fn water_bar(water_fraction: f64, mass_earth: f64, gravity_ms2: f64, area_km2: f64) -> f64 {
    water_fraction * mass_earth * M_E * gravity_ms2 / (area_km2 * 1.0e6) / 1.0e5
}

/// Oxygen that stays in the air, bar, when life grows `growth` for each area against the Earth.
fn oxygen(growth: f64, s: &Scene) -> f64 {
    let buried = growth * s.carbon_bar.min(1.0);
    let spare = buried - TAKEN_BY_VENTS * s.heat * s.heat;
    if spare <= 0.0 {
        return 0.0;
    }
    let root = spare / (TAKEN_BY_LAND * (s.land / EARTH_LAND).max(0.15));
    (EARTH_O2_BAR * root * root).min(FIRE_O2_BAR)
}

/// Tell the history of life from the birth of the planet to `age_gyr`. `scene` gives the planet at an age, Gyr, with or
/// without a cover on its land, which changes its climate; `splits` = false forbids light with water (an override);
/// `neighbour` = the age, Gyr, from which another planet of the star has life.
pub fn tell(
    rng: &mut SeqRng,
    age_gyr: f64,
    splits: bool,
    neighbour: Option<f64>,
    scene: &dyn Fn(f64, bool) -> Scene,
) -> Dawn {
    // Luck of each step, all drawn first, so that no step changes the luck of another.
    let mut luck = || -math::ln(1.0 - u(rng));
    let begin = luck();
    let need = [
        (Step::Mats, TRIES_MATS * luck()),
        (Step::Light, TRIES_LIGHT * luck()),
        (Step::WaterSplit, TRIES_WATER * luck()),
        (Step::Merged, TRIES_MERGE * luck()),
        (Step::Bodies, TRIES_BODIES * luck()),
        (Step::Movers, TRIES_MOVERS * luck()),
        (Step::LandCover, TRIES_LAND * luck()),
    ];
    let (where_u, way_u) = (u(rng), u(rng));

    let mut d = Dawn::default();
    if age_gyr <= FIRST_SAFE_GYR {
        return d;
    }
    let span = age_gyr - FIRST_SAFE_GYR;
    let scenes = (math::ceil(span / SCENE_GYR) as usize).clamp(1, MOST_SCENES);
    let steps = math::ceil(span / STEP_GYR) as usize;
    let dt = span / steps as f64;
    let mut hazard = [0.0; BEGINS.len() + 1];
    // Cells born since each step was opened, in the order of `need`.
    let mut born = [0.0f64; 7];
    let mut now_scene = (usize::MAX, false);
    let mut s = scene(age_gyr, false);
    let (mut growth, mut on_land) = (0.0, 0.0);
    for k in 0..steps {
        let t = FIRST_SAFE_GYR + (k as f64 + 1.0) * dt;
        // The last scene is the snapshot itself.
        let i = (k * scenes / steps).min(scenes - 1);
        let covered = d.at(Step::LandCover).is_some();
        if (i, covered) != now_scene {
            now_scene = (i, covered);
            s = scene(
                FIRST_SAFE_GYR + span * (i as f64 + 1.0) / scenes as f64,
                covered,
            );
        }
        d.sea = s.sea;
        let by_rock = BY_ROCK
            * s.heat
            * match s.sea {
                Some(Waters::InRock) => 0.01,
                _ if s.floor => 1.0,
                _ => 0.01,
            };
        if !d.alive() {
            let Some(sea) = s.sea else { continue };
            let calm = 1.0 - math::exp(-(t - FIRST_SAFE_GYR) / HITS_FADE_GYR);
            let warm = links(s.t_k);
            let open = sea == Waters::Open;
            for (h, (place, rate)) in hazard.iter_mut().zip(BEGINS) {
                let here = match place {
                    // The water of a vent is warm whatever the sea above it.
                    Place::Vents if sea != Waters::InRock => by_rock / BY_ROCK,
                    Place::Shores if open => {
                        (s.land / EARTH_LAND).min(1.5) * s.light.min(2.0) * warm
                    }
                    Place::Ice if open && s.t_k < 283.0 => s.light.min(1.0),
                    Place::Rock => s.heat.min(1.0),
                    _ => 0.0,
                };
                *h += rate * here * calm * dt;
            }
            if sea != Waters::InRock && neighbour.is_some_and(|from| t >= from) {
                hazard[BEGINS.len()] += BROUGHT * calm * dt;
            }
            let sum: f64 = hazard.iter().sum();
            if sum < begin {
                continue;
            }
            let mut left = where_u * sum;
            let at = hazard.iter().position(|h| {
                left -= h;
                left < 0.0
            });
            d.place = Some(
                BEGINS
                    .get(at.unwrap_or(0))
                    .map_or(Place::Neighbour, |x| x.0),
            );
            d.steps.push((Step::Cells, t));
            born = [0.0; 7];
        }

        // What the world of this time no longer bears is lost.
        let t_k = if s.sea == Some(Waters::Open) {
            s.t_k
        } else {
            275.0
        };
        let mut gone: Vec<Step> = Vec::new();
        if s.sea.is_none() || t_k > BEARS[0] {
            gone.extend(d.steps.iter().map(|x| x.0));
        }
        if s.sea != Some(Waters::Open) || t_k > BEARS[1] {
            gone.extend([Step::Light, Step::WaterSplit, Step::Movers, Step::LandCover]);
        }
        if t_k > BEARS[2] || s.sea == Some(Waters::InRock) {
            gone.extend([Step::Merged, Step::Bodies, Step::Movers, Step::LandCover]);
        }
        if t_k > BEARS[3] {
            gone.extend([Step::Bodies, Step::Movers, Step::LandCover]);
        }
        if gone.iter().any(|g| d.at(*g).is_some()) {
            d.drop_steps(&gone, t);
            for (b, (step, _)) in born.iter_mut().zip(need) {
                if gone.contains(&step) {
                    *b = 0.0;
                }
            }
            if !d.alive() {
                hazard = [0.0; BEGINS.len() + 1];
                d.place = None;
                (d.times, d.way, d.o2_bar, growth, on_land) = (0, None, 0.0, 0.0, 0.0);
                continue;
            }
        }

        // What life grows on.
        let held: Vec<Step> = d.steps.iter().map(|x| x.0).collect();
        let has = |x: Step| held.contains(&x);
        let food =
            clamp(sqrt(s.land / EARTH_LAND), 0.05, 1.5) * if s.tectonics { 1.0 } else { 0.3 };
        (growth, on_land) = (by_rock, 0.0);
        if has(Step::Light) {
            growth = growth.max(BY_LIGHT * s.heat.min(3.0) * s.light.min(1.0));
        }
        if has(Step::WaterSplit) {
            let sea = if has(Step::Merged) {
                BY_MERGED
            } else {
                BY_WATER
            } * food
                * open_sea(s.t_k);
            let land = if has(Step::LandCover) {
                BY_LAND * (s.land / EARTH_LAND).min(2.0) * s.green
            } else {
                0.0
            };
            let all = sea + land;
            let lit = all.min(3.0 * s.light);
            if lit > growth {
                (growth, on_land) = (lit, lit * land / all);
            }
        }
        d.o2_bar = if has(Step::WaterSplit) {
            oxygen(growth, &s)
        } else {
            0.0
        };
        d.body_mm = SOAKS_MM * sqrt(d.o2_bar / EARTH_O2_BAR);

        // The tries of these years. In deep cold life goes as slowly as its chemistry.
        let slow = if s.sea == Some(Waters::Brine) {
            (20.0 * links(190.0)).min(1.0)
        } else {
            1.0
        };
        let cells = CELLS_A_YEAR * growth * s.area * slow * dt * 1.0e9;
        let open_to = |x: Step| match x {
            Step::Mats | Step::Merged => true,
            Step::Light => s.sea == Some(Waters::Open) && s.light > 0.01,
            Step::WaterSplit => splits && has(Step::Light),
            Step::Bodies => has(Step::Merged),
            Step::Movers => has(Step::Bodies) && d.body_mm >= MOVER_MM,
            Step::LandCover => {
                has(Step::Bodies)
                    && has(Step::WaterSplit)
                    && s.land > 0.0
                    && d.o2_bar >= SHIELD_O2_BAR
            }
            Step::Cells => false,
        };
        let open: Vec<bool> = need.iter().map(|(x, _)| open_to(*x)).collect();
        for (n, (step, tries)) in need.iter().enumerate() {
            if !open[n] {
                continue;
            }
            let unburnt = *step == Step::Merged && d.o2_bar < BURNS_O2_BAR;
            born[n] += cells * if unburnt { MERGE_UNBURNT } else { 1.0 };
            if born[n] < *tries {
                continue;
            }
            if *step == Step::Bodies {
                d.times = 1 + ((born[n] - tries) / TRIES_BODIES).min(1.0e6) as u32;
            }
            if d.at(*step).is_none() {
                d.steps.push((*step, t));
                if *step == Step::Bodies {
                    // Kin stay together in any water; strangers gather where it dries out; great single cells thrive
                    // where food is scarce.
                    let lots = [1.0, 2.0 * s.land, if growth < 0.1 { 1.0 } else { 0.2 }];
                    let x = way_u * (lots[0] + lots[1] + lots[2]);
                    d.way = Some(if x < lots[0] {
                        Way::Staying
                    } else if x < lots[0] + lots[1] {
                        Way::Gathering
                    } else {
                        Way::OneCell
                    });
                }
            }
        }
        if d.at(Step::Bodies).is_none() {
            (d.times, d.way) = (0, None);
        }
    }
    d.growth_kg_yr = EARTH_GROWTH_KG * growth * s.area;
    d.land_growth_kg_yr = EARTH_GROWTH_KG * on_land * s.area;
    if d.alive() && s.sea == Some(Waters::Open) {
        // Methane lasts long only in air without oxygen.
        d.ch4_bar = if d.o2_bar < 1.0e-5 {
            7.0e-5 * s.heat.min(3.0)
        } else {
            1.7e-6 * growth.min(1.5)
        };
    }
    d
}
