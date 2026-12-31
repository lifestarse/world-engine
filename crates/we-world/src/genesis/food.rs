//! \[NEW\] What a km2 of the planet feeds: the one law behind the number of people of every settlement (`we_society::geo::FoodTest`).
//!
//! Nothing here is a number of people. A place gives what grows there: seeds, fruit and roots of its wild plants, the flesh of
//! its beasts, and the fruit of its field plants, as far as the nitrogen of the soil and the length of its season let them
//! grow. The people of a species take of it what their mouths can use and what their tools reach, and the hands of a head win
//! only so much in a year. Need is that of the body of the species. Where nothing grows nobody eats: an ice sheet feeds no
//! people under it either.
//!
//! The numbers marked \[A\] are estimates; that good land of the Middle Ages keeps some 25 people on a km2 is a check, no input.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use we_acts_material::land::data::{crops_of, harvests_of, Crop};
use we_acts_material::land::Matter;
use we_body::animals::{left_under, per_km2, wild_stock, Country, Pasture};
use we_contracts::animals::{
    guests, Kinds, Web, WildStock, ALL_LANDS, DEAD, DRIFT, GREEN, RICH, WATER,
};
use we_contracts::keys::SpeciesId;
use we_contracts::plants::{lies, stands, wetness, Flora};
use we_contracts::world::SpeciesProfile;
use we_core::math;
use we_planet::records::SoilTexture;
use we_planet::surface::npp_miami;
use we_planet::Planet;
use we_sim::wild::{feeds_kcal_kg, lands_at, FINDS, FOOD_HOURS as HOURS};
use we_society::geo::{Board, FoodTest, FED_TIERS, WAYS};
use we_society::people::even_fed;

const YEAR_DAYS: f64 = 365.25;
const M2_KM2: f64 = 1.0e6;
/// \[A\] The hours of a harvest that does not wait, for each head: a month of ten hours, six hands of ten heads.
const REAP_HOURS: f64 = 180.0;
/// \[A\] Who finds free land takes the rested ground first: it gives so much more.
const FRESH: f64 = 1.5;
/// \[A\] What a head that gathers or herds wins of its need where nobody is in its way.
const GATHERS: f64 = 1.5;
/// \[A\] What of the wild food that people come by (`we_sim::wild::FINDS`) the lean season leaves: nobody stores berries.
const LEAN: f64 = 0.25;
/// Hours a day on a km2 for which the yield of the hunt is counted: the first, and each so many times the one before.
const HUNT_FROM: f64 = 1.0e-4;
const HUNT_STEP: f64 = 1.5;
const HUNT_STEPS: usize = 32;
/// \[A\] What of the grass of a year the mouths of beasts get before it is trodden, dry or snowed in.
const GRAZED: f64 = 0.25;
/// \[A\] Milk, blood and flesh of a herd against its new flesh alone.
const MILKED: f64 = 2.0;
/// \[A\] What grows on a field in its months of the growth of a whole year; weeds of a fallow the same part.
const SEASON: f64 = 0.4;
/// \[A\] What a crop takes up of the freed nitrogen, and what of that of a fallow is there still when it is sown.
const TAKES_UP: f64 = 0.6;
const KEPT: f64 = 0.5;
/// \[A\] Water that the ground of a field holds, mm: what runs through carries freed nitrogen off against this.
const HOLDS_MM: f64 = 150.0;
/// \[A\] Nitrogen of the grass that a herd eats, part of its dry mass, and what of the dung is not lost as gas.
const GRASS_N: f64 = 0.018;
/// \[A\] Mice, rot, thresher and miller.
const WASTED: f64 = 0.2;
/// \[A\] What the soil and the roots of beans do not give each other: a pulse takes this part of its nitrogen from the ground.
const PULSE_TAKES: f64 = 0.4;
/// \[A\] The field is grain, pulses and roots in these parts, where such grow: one plant alone wears out its ground and a wet
/// root does not keep till summer.
const MIX: [(&str, f64); 3] = [("grain", 0.7), ("pulse", 0.2), ("root", 0.1)];
/// \[A\] Heat that comes out of a planet, W/m2, how much more of it over a volcano, and the part that eaters of rock make their
/// food of.
const DEEP_HEAT_W: f64 = 0.06;
const VENTS: f64 = 30.0;
const ROCK_FED: f64 = 2.0e-3;
/// \[A\] The country for which the beasts of a climate are counted: what grows there, g/m2, and its km2.
const LIKE_G_M2: f64 = 600.0;
const LIKE_KM2: f64 = 1.0e5;

/// \[A\] How a people of a tier wins its food. The rates of its tools are those of the acts (`land_classes.json`).
struct Way {
    /// Part of good land that its tools open, fallow with it: a stick opens light soil only, an iron share the heavy one.
    open: f64,
    /// Part of the opened land that rests in a year.
    fallow: f64,
    /// Part of the land its herds graze, and what of their dung comes onto the field.
    graze: f64,
    dung: f64,
    till: (&'static str, f64),
    weed: (&'static str, f64),
    reap: (&'static str, f64),
    thresh: &'static str,
}

/// Who neither sows nor herds, and the people of each tier.
const LIVES: [Way; WAYS] = [
    Way {
        open: 0.0,
        fallow: 0.0,
        graze: 0.0,
        dung: 0.0,
        till: ("hands", 1.0),
        weed: ("hands", 1.0),
        reap: ("hands", 1.0),
        thresh: "hands",
    },
    Way {
        open: 0.05,
        fallow: 0.5,
        graze: 0.03,
        dung: 0.0,
        till: ("hoe", 1.0),
        weed: ("hands", 0.5),
        // A blade of flint is slower.
        reap: ("sickle", 0.6),
        thresh: "flail_poor",
    },
    Way {
        open: 0.15,
        fallow: 0.5,
        graze: 0.1,
        dung: 0.1,
        till: ("plough", 2.0),
        weed: ("weed_tool", 1.0),
        reap: ("sickle", 0.8),
        thresh: "flail_poor",
    },
    Way {
        open: 0.28,
        fallow: 0.5,
        graze: 0.2,
        dung: 0.15,
        till: ("plough", 3.0),
        weed: ("weed_tool", 1.0),
        reap: ("sickle", 1.0),
        thresh: "flail",
    },
    Way {
        open: 0.42,
        fallow: 0.34,
        graze: 0.28,
        dung: 0.2,
        till: ("plough", 3.0),
        weed: ("weed_tool", 1.0),
        reap: ("sickle", 1.0),
        thresh: "flail",
    },
    Way {
        open: 0.48,
        fallow: 0.2,
        graze: 0.32,
        dung: 0.3,
        till: ("plough", 3.0),
        weed: ("weed_tool", 1.0),
        reap: ("scythe", 1.0),
        thresh: "flail",
    },
];

/// The rate of a tool in a class of acts, per hour of its hand.
fn rate(class: &str, tool: &str) -> f64 {
    let class = we_acts_material::land::data().classes.get(class);
    class
        .and_then(|c| c.tools.iter().find(|t| t.tag == tool))
        .map_or(0.0, |t| t.rate)
}

/// What a species eats and needs.
#[derive(Clone, Debug)]
struct Eater {
    diet: String,
    /// Of a mean head, kcal a year.
    need: f64,
}

/// A field plant by what a kg of its fruit is.
#[derive(Clone, Debug)]
struct Plant {
    kind: usize,
    gdd: f64,
    base_c: f64,
    /// Heat of a kg of its fruit; nitrogen of it and of the straw that bore it, g.
    kcal: f64,
    fruit_n: f64,
    straw_n: f64,
    /// Dry mass and carbon that grow for a kg of fruit, kg and g.
    dry: f64,
    carbon: f64,
    seed_kg_m2: f64,
}

impl Plant {
    fn of(c: &Crop) -> Option<Plant> {
        let kind = MIX.iter().position(|(k, _)| *k == c.kind)?;
        let fruit = Matter::in_spec(&c.good, 1.0)?;
        let kcal = we_contracts::makeup::kcal_per_kg(&c.good);
        let dry = 1.0 - we_contracts::makeup::water_share(&c.good);
        let straw = Matter::in_spec("straw", c.straw * dry)?;
        (kcal > 0.0 && c.is_food()).then_some(Plant {
            kind,
            gdd: c.gdd,
            base_c: c.base_c,
            kcal,
            fruit_n: fruit.n,
            straw_n: straw.n,
            dry: dry * (1.0 + c.straw),
            carbon: fruit.c + straw.c,
            seed_kg_m2: c.seed_kg_m2,
        })
    }
}

/// What lives at a warmth and wetness, for each g/m2 that grows there in a year.
#[derive(Debug)]
struct Nature {
    /// Heat that a mouth can use, kcal a km2 and year, by food.
    foods: [f64; 5],
    /// Part of what grows that is green within the reach of a beast.
    grass: f64,
    /// What an hour of the hunt brings where so many are spent on each km2 day after day, kcal (`left_under`): the more
    /// hunt, the fewer beasts are left and the less it is.
    hunt: [f64; HUNT_STEPS],
    /// The field plants as they are after the harvests that a people of a tier has behind it.
    crops: [Vec<Plant>; FED_TIERS],
}

/// The food of a planet in the state of its life.
pub struct PlanetFood {
    planet: Arc<Planet>,
    /// Gravity, g; pressure of the air over its gas constant, kg K/m3.
    gravity_g: f64,
    air: f64,
    plants: Flora,
    animals: Kinds,
    eaters: BTreeMap<SpeciesId, Eater>,
    /// The lands of the tree of life that each landmass is (`lands_at`).
    lands: Vec<u8>,
    /// By lands, warmth in C, wetness in twentieths and whether it is water.
    nature: Mutex<BTreeMap<(u8, i32, i32, bool), Arc<Nature>>>,
}

impl std::fmt::Debug for PlanetFood {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlanetFood")
            .field("planet", &self.planet.fingerprint())
            .field("eaters", &self.eaters)
            .finish()
    }
}

impl PlanetFood {
    pub fn new(
        planet: Arc<Planet>,
        plants: Flora,
        animals: Kinds,
        species: &[SpeciesProfile],
    ) -> PlanetFood {
        let need = |p: &SpeciesProfile| we_sim::trade::head_kcal_day(p.mass_kg) * YEAR_DAYS;
        let eater = |p: &SpeciesProfile| Eater {
            diet: p.diet.as_str().to_string(),
            need: need(p),
        };
        let card = planet.card();
        PlanetFood {
            gravity_g: card.body.gravity_g,
            air: card.atmosphere.pressure_bar * 1.0e5 / card.atmosphere.gas_constant(),
            lands: (planet.continents().iter())
                .map(|l| lands_at(&planet, l.id as i32))
                .collect(),
            eaters: species.iter().map(|p| (p.species_id, eater(p))).collect(),
            planet,
            plants,
            animals,
            nature: Mutex::default(),
        }
    }

    /// Counted once for a climate, at the middle of its class.
    fn nature(&self, lands: u8, t_c: f64, damp: f64, water: bool) -> Arc<Nature> {
        let at = (
            lands,
            math::round(t_c) as i32,
            math::round(damp * 20.0) as i32,
            water,
        );
        let mut known = self.nature.lock().unwrap_or_else(|e| e.into_inner());
        known
            .entry(at)
            .or_insert_with(|| {
                Arc::new(self.look(lands, f64::from(at.1), f64::from(at.2) / 20.0, water))
            })
            .clone()
    }

    fn look(&self, lands: u8, t_c: f64, damp: f64, water: bool) -> Nature {
        let mut flora = stands(&self.plants, lands, t_c, damp, LIKE_G_M2, water);
        let web = Web {
            lies: lies(flora.values().map(|s| (&s.card, s.g_m2))),
            ..we_contracts::animals::table().web.clone()
        };
        let leaves = |places: std::ops::Range<usize>| -> f64 {
            [GREEN, RICH]
                .iter()
                .map(|f| web.lies[*f][places.clone()].iter().sum::<f64>())
                .sum()
        };
        let (low, all) = (leaves(WATER + 1..WATER + 3), leaves(WATER + 1..WATER + 4));
        let country = Country {
            gravity_g: self.gravity_g,
            t_c,
            air_kg_m3: self.air / (t_c + 273.15).max(1.0),
        };
        let pasture = Pasture {
            grows_g_m2: LIKE_G_M2,
            reach: if water {
                1.0
            } else if all > 0.0 {
                low / all
            } else {
                0.0
            },
            km2: LIKE_KM2,
        };
        let mut kinds = self.animals.clone();
        kinds.retain(|_, c| c.lands & lands != 0);
        let fauna = per_km2(&web, &kinds, &country, &pasture, water);
        let guests = guests(fauna.keys().filter_map(|n| kinds.get(n)));
        for s in flora.values_mut() {
            s.guests = guests;
        }
        let game: Vec<(f64, WildStock)> = (fauna.iter())
            .filter_map(|(name, n)| Some(wild_stock(&web, kinds.get(name)?, t_c, *n)))
            .map(|s| (s.per_km2 * s.card.swept_km2_h() * s.card.kg, s))
            .filter(|(kg_h, _)| *kg_h > 0.0)
            .collect();
        let hunt = std::array::from_fn(|k| {
            let hours = HUNT_FROM * math::powi(HUNT_STEP, k as i32);
            let kg_h: f64 = game
                .iter()
                .map(|(kg_h, s)| kg_h * left_under(s, hours))
                .sum();
            kg_h * feeds_kcal_kg(water) / LIKE_G_M2
        });
        // A g on a m2 is a tonne on a km2.
        let grown = |f: usize| 1000.0 * web.plant_kcal_kg * web.part(f, water) * web.digests(f);
        let mut foods = [0.0; 5];
        for f in [GREEN, RICH, DEAD, DRIFT] {
            foods[f] = grown(f);
        }
        let green = web.lies[GREEN];
        Nature {
            foods,
            grass: green[WATER + 1],
            hunt,
            crops: std::array::from_fn(|tier| {
                let of = crops_of(&flora, harvests_of(tier));
                let rows = of.values().filter(|_| !water);
                rows.filter_map(Plant::of).collect()
            }),
        }
    }
}

impl Nature {
    /// What the wild beasts of a km2 on which so much grows give in a year for good, kcal: as many hunt there as an hour of
    /// it still feeds each of them (`need_h`, kcal). One more would find too few left.
    fn hunted(&self, grows: f64, need_h: f64) -> f64 {
        let mut hours = 0.0;
        for (k, kcal_h) in self.hunt.iter().enumerate() {
            let at = HUNT_FROM * math::powi(HUNT_STEP, k as i32);
            let now = kcal_h * grows;
            if now < need_h {
                let was = if k > 0 { self.hunt[k - 1] * grows } else { 0.0 };
                if was > now {
                    hours += (at - hours) * ((was - need_h) / (was - now)).clamp(0.0, 1.0);
                }
                break;
            }
            hours = at;
        }
        hours * YEAR_DAYS * need_h
    }
}

/// Warmth of a year over `base_c`, degree days.
fn degree_days(t_month_c: &[f64; 12], base_c: f64) -> f64 {
    let month = YEAR_DAYS / 12.0;
    t_month_c
        .iter()
        .map(|t| (t - base_c).max(0.0) * month)
        .sum()
}

/// What a field gives: heat of a year on a m2 that is sown, less seed and waste, and the hours of its hands on it, the
/// reaping apart.
struct Field {
    kcal: f64,
    hours: f64,
    reap_hours: f64,
}

/// The field plants that ripen at a place, sown together. `grows`: g/m2 a year.
fn field(
    w: &Way,
    crops: &[Plant],
    t_month_c: &[f64; 12],
    grows: f64,
    (rain_mm, runs_mm): (f64, f64),
) -> Option<Field> {
    let book = &we_acts_material::land::data().ground;
    // Carbon of the free life of the soil that a g of carbon grown feeds, as nitrogen.
    let free = book.cards.free_fix / book.air.fix_g_c_g_n;
    // The rains that run through it leave this part of what is freed.
    let stays = math::exp(-book.air.free_n_moves * runs_mm.max(0.0) / HOLDS_MM);
    let rain_n = rain_mm * book.air.rain_n_mg_l / 1000.0;
    let sown = 1.0 - w.fallow;
    let dry_c = Matter::in_spec("straw", 1.0)?.c / 1000.0;
    let rest_n = KEPT * (rain_n + grows * SEASON * dry_c * free) * w.fallow / sown;
    let dung_n = grows * GRAZED * GRASS_N * w.graze * w.dung / (w.open * sown);
    let store = rain_n + rest_n + dung_n;
    let (mut parts, mut kcal, mut kg) = (0.0, 0.0, 0.0);
    for (kind, (_, part)) in MIX.iter().enumerate() {
        let ripe = |c: &&Plant| c.kind == kind && degree_days(t_month_c, c.base_c) >= c.gdd;
        let gives = |c: &Plant| {
            let takes = if MIX[kind].0 == "pulse" {
                PULSE_TAKES
            } else {
                1.0
            };
            // What it takes out is what comes in: its straw goes home with the dung.
            let out = (c.fruit_n + c.straw_n * (1.0 - w.dung)) * takes;
            let own = TAKES_UP * stays * c.carbon * free;
            let by_soil = TAKES_UP * stays * store / (out - own).max(0.2 * out);
            let by_season = grows * SEASON / 1000.0 / c.dry;
            by_soil.min(by_season)
        };
        let net = |c: &Plant| (gives(c) * (1.0 - WASTED) - c.seed_kg_m2) * c.kcal;
        let best = crops
            .iter()
            .filter(ripe)
            .max_by(|a, b| net(a).total_cmp(&net(b)));
        let Some(best) = best.filter(|c| net(c) > 0.0) else {
            continue;
        };
        parts += part;
        kcal += part * net(best);
        kg += part * gives(best) * best.dry.min(1.0);
    }
    if !(parts > 0.0) {
        return None;
    }
    let per = |x: f64, rate: f64| if rate > 0.0 { x / rate } else { f64::INFINITY };
    Some(Field {
        kcal: kcal / parts,
        hours: per(w.till.1, rate("plow", w.till.0))
            + per(1.0, rate("sow", "hands"))
            + per(w.weed.1, rate("weed", w.weed.0))
            + per(kg / parts, rate("thresh", w.thresh)),
        reap_hours: per(1.0, rate("reap", w.reap.0) * w.reap.1),
    })
}

/// \[A\] What a soil is worth for a field against a deep loam: rock and ice bear none, sand holds little.
fn worth(texture: SoilTexture, depth_m: f64) -> f64 {
    let kind = match texture {
        SoilTexture::Clay | SoilTexture::Loam => 1.0,
        SoilTexture::Sand | SoilTexture::Peat => 0.5,
        SoilTexture::Rock | SoilTexture::Ice => 0.0,
    };
    kind * (depth_m / 0.5).clamp(0.0, 1.0)
}

impl FoodTest for PlanetFood {
    fn ways(&self, species: SpeciesId, cell: u32, colder_k: f64) -> [Board; WAYS] {
        let mut out = [Board::default(); WAYS];
        let (Some(who), Ok(c)) = (self.eaters.get(&species), self.planet.cell(cell)) else {
            return out;
        };
        let water = c.sea || c.lake >= 0;
        let t_mean_c = c.t_mean_c - colder_k;
        let t_month_c = c.t_month_c.map(|t| t - colder_k);
        // The land grows less in the cold, by the law of its map.
        let less = if colder_k > 0.0 && !water {
            npp_miami(t_mean_c, c.precip_mm) / npp_miami(c.t_mean_c, c.precip_mm).max(1e-9)
        } else {
            1.0
        };
        let grows = c.npp_g_m2_y.max(0.0) * less;
        let of = usize::try_from(c.land_id).ok();
        let lands = of.and_then(|i| self.lands.get(i)).copied();
        let n = self.nature(
            lands.unwrap_or(ALL_LANDS),
            t_mean_c,
            wetness(c.precip_mm, t_mean_c),
            water,
        );
        let web = &we_contracts::animals::table().web;
        let heads = |kcal_km2: f64| kcal_km2 / who.need / even_fed();
        let deep = DEEP_HEAT_W * YEAR_DAYS * 86_400.0 / we_body::book::KCAL_J
            * M2_KM2
            * (1.0 + VENTS * c.volcano.clamp(0.0, 1.0))
            * ROCK_FED;
        let sown_soil = worth(c.soil.texture, c.soil.depth_m);
        let mut before = Board::default();
        let game = n.hunted(grows, who.need / HOURS);
        let crops = std::iter::once(&[][..]).chain(n.crops.iter().map(Vec::as_slice));
        for ((w, b), crops) in LIVES.iter().zip(&mut out).zip(crops) {
            let wild_part = 1.0 - w.open - w.graze;
            let found = |f: usize| grows * n.foods[f] * wild_part * FINDS * LEAN;
            let hunted = game * wild_part;
            // On the ground that is theirs people and beasts get what of it can be got at all.
            let tended = |f: usize| grows * n.foods[f] * (w.open + w.graze) * GRAZED;
            let herds = {
                let blood = if water {
                    web.cold_grows
                } else {
                    web.warm_grows * MILKED
                };
                let grass = if water {
                    n.foods[GREEN] + n.foods[DRIFT]
                } else {
                    1000.0 * web.plant_kcal_kg * n.grass * web.digests_plants
                };
                grows * grass * w.graze * GRAZED * blood * web.digests_flesh
            };
            let sows = matches!(who.diet.as_str(), "omnivore" | "herbivore");
            let sown = w.open * (1.0 - w.fallow) * sown_soil;
            let field = (sows && !water && sown > 0.0)
                .then(|| field(w, crops, &t_month_c, grows, (c.precip_mm, c.runoff_mm)))
                .flatten();
            let gathered = match who.diet.as_str() {
                "herbivore" => found(RICH) + found(GREEN) + tended(GREEN) * LEAN,
                "carnivore" => hunted + herds,
                "filter" => found(DRIFT) + tended(DRIFT),
                "fungivore" => found(DEAD) + tended(DEAD),
                "chemotroph" => deep,
                _ => found(RICH) + hunted + herds,
            };
            let reaped = field.as_ref().map_or(0.0, |f| f.kcal * sown * M2_KM2);
            // The hands of a head: a year of work, and a harvest that does not wait.
            let by_hands = field.as_ref().map_or(0.0, |f| {
                let m2 = (HOURS / (f.hours + f.reap_hours)).min(REAP_HOURS / f.reap_hours);
                m2 * f.kcal * FRESH / who.need
            });
            let all = gathered + reaped;
            *b = Board {
                keeps: heads(all),
                most: if all > 0.0 {
                    (gathered * GATHERS + reaped * by_hands) / all
                } else {
                    0.0
                },
            };
            // Who knows more can still live the old way.
            if before.keeps > b.keeps {
                *b = before;
            }
            before = *b;
        }
        out
    }
}
