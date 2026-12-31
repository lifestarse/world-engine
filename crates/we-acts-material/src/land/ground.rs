//! \[NEW\] The ground of a patch of land as one count: water, carbon, nitrogen and phosphorus of a square metre, in
//! stocks that each have two ends. What comes in comes out of the rain, the air, the rock, the wind or a hand, and
//! what goes out goes to the air, the stream or a hand; `Ground::book` keeps the sum of every end, so that the
//! stocks are at any time what the ends together gave (`Ground::gap`). Nobody has to live there: a patch left alone
//! grows, rots, dries and washes out by the weather alone.
//!
//! The rates are data (data/land_ground.json). Measured laws in it: Priestley & Taylor 1972 for the drying by the
//! energy of the day, Lloyd & Taylor 1994 for the warmth of rot, Bergstrom 1976 (HBV) for the rain that passes a soil,
//! Sitch et al. 2003 (LPJ) for the rates of rot, Monteith 1977 for the growth by light, Liebig for the scarcest need.
//! The other numbers are estimates \[unverified\], see the fields.

use super::data::{data, Crop};
use super::kinds::{CardRow, PlantKind, Wild};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::math;

/// The book of laws: what each substance is made of stands there and nowhere else.
const BOOK_JSON: &str = include_str!("../../../../laws/book.json");

/// A substance as the ground asks for it.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Kind {
    /// Shares of carbon, nitrogen and phosphorus.
    of: Matter,
    gas: bool,
}

/// The substances of the book of laws.
///
/// # Panics
/// On a book that is no JSON or has no kinds.
#[allow(clippy::panic)]
fn kinds() -> &'static BTreeMap<String, Kind> {
    #[derive(Deserialize)]
    struct Row {
        #[serde(default)]
        of: BTreeMap<String, f64>,
        #[serde(default)]
        gas: Option<serde_json::Value>,
    }
    #[derive(Deserialize)]
    struct Book {
        kinds: BTreeMap<String, Row>,
    }
    static KINDS: std::sync::OnceLock<BTreeMap<String, Kind>> = std::sync::OnceLock::new();
    KINDS.get_or_init(|| {
        let book: Book = match serde_json::from_str(BOOK_JSON) {
            Ok(b) => b,
            Err(e) => panic!("laws/book.json: {e}"),
        };
        let share = |r: &Row, el: &str| r.of.get(el).copied().unwrap_or(0.0);
        let kind = |r: Row| Kind {
            of: Matter {
                c: share(&r, "C"),
                n: share(&r, "N"),
                p: share(&r, "P"),
            },
            gas: r.gas.is_some(),
        };
        book.kinds.into_iter().map(|(k, r)| (k, kind(r))).collect()
    })
}

/// The place of the trees among what grows: trees, grass, crop.
const TREES: usize = 0;
/// Days of the year by which the rates of the table are given.
const YEAR_DAYS: f64 = 365.25;

/// Carbon, nitrogen and phosphorus of a stock, g/m2.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Matter {
    pub c: f64,
    pub n: f64,
    pub p: f64,
}

impl Matter {
    pub const NONE: Matter = Matter {
        c: 0.0,
        n: 0.0,
        p: 0.0,
    };
    /// So much carbon with the nitrogen and phosphorus that go with it.
    pub fn of(c: f64, cn: f64, cp: f64) -> Matter {
        Matter {
            c,
            n: c / cn,
            p: c / cp,
        }
    }
    /// The carbon, nitrogen and phosphorus in kg of substances of the book of laws, g. One that is not in the book has
    /// none of them.
    pub fn in_things<'a>(kg: impl IntoIterator<Item = (&'a str, f64)>) -> Matter {
        let mut out = Matter::NONE;
        for (kind, kg) in kg {
            if let Some(k) = kinds().get(kind) {
                out.add(k.of.times(1000.0 * kg));
            }
        }
        out
    }
    pub fn times(self, x: f64) -> Matter {
        Matter {
            c: self.c * x,
            n: self.n * x,
            p: self.p * x,
        }
    }
    pub fn add(&mut self, m: Matter) {
        self.c += m.c;
        self.n += m.n;
        self.p += m.p;
    }
    /// The matter in so many kg of a thing by its make-up. None = the table has no such thing.
    pub fn in_spec(spec: &str, kg: f64) -> Option<Matter> {
        let row = we_contracts::makeup::of(spec)?;
        Some(Matter::in_things(
            row.of.iter().map(|(k, share)| (k.as_str(), share * kg)),
        ))
    }
    /// How much of `want` is in here, 0..=1, by what is scarcest.
    fn share_of(&self, want: &Matter) -> f64 {
        let has = |has: f64, want: f64| if want > 0.0 { has.max(0.0) / want } else { 1.0 };
        has(self.c, want.c)
            .min(has(self.n, want.n))
            .min(has(self.p, want.p))
            .min(1.0)
    }
    /// Takes a share out.
    pub fn take(&mut self, share: f64) -> Matter {
        if share >= 1.0 {
            return std::mem::take(self);
        }
        let out = self.times(share.max(0.0));
        self.add(out.times(-1.0));
        out
    }
}

/// The other end of what comes to a patch or leaves it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    /// Lay there when the count began.
    Laid,
    /// Rain and melted snow, with what they wash out of the air.
    Rain,
    /// Seed blown in from the country around.
    Wind,
    /// Rock below the soil.
    Rock,
    /// Bound out of the air by what lives.
    Life,
    /// Given back to the air: vapour, breath, rot, gases of the soil.
    Air,
    /// The same by fire.
    Fire,
    /// Run off with the water over the ground and through it.
    Stream,
    /// Brought by hands.
    Brought,
    /// Carried away by hands.
    Taken,
}

/// What came by one end, less what left by it.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub water_mm: f64,
    pub soil_kg: f64,
    pub matter: Matter,
}

/// The plants of one kind on a patch.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Plants {
    /// Green, and for a crop all that stands above the ground.
    pub leaf: Matter,
    pub root: Matter,
    pub wood: Matter,
    /// Kept for the next leaves; a seed is nothing but this.
    pub spare: Matter,
}

impl Plants {
    pub fn sum(&self) -> Matter {
        let mut m = self.leaf;
        for x in [self.root, self.wood, self.spare] {
            m.add(x);
        }
        m
    }
    /// A share of them dies: soft matter and wood.
    fn die(&mut self, share: f64) -> (Matter, Matter) {
        let mut soft = self.leaf.take(share);
        soft.add(self.root.take(share));
        soft.add(self.spare.take(share));
        (soft, self.wood.take(share))
    }
    /// Leaf area over ground area.
    fn area(&self, k: &PlantKind) -> f64 {
        self.leaf.c * k.sla
    }
}

/// The weather of a day as the ground feels it.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct GroundDay {
    pub t_c: f64,
    /// Rain and melt, mm.
    pub rain_mm: f64,
    /// Sunlight on the ground, MJ/m2.
    pub sun_mj_m2: f64,
    /// Heat from the sky less that to it, MJ/m2; below 0 as a rule.
    pub sky_mj_m2: f64,
    /// Share of the ground that is broken up.
    pub tilled: f64,
}

/// The crop on a patch for a day.
#[derive(Copy, Clone, Debug)]
pub struct Standing<'a> {
    pub crop: &'a Crop,
    pub ripe: bool,
}

/// A square metre of ground.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ground {
    /// Fine earth, kg.
    pub soil_kg: f64,
    /// Water that roots reach, mm.
    pub water_mm: f64,
    /// Water below them on its way to the stream, mm.
    pub deep_mm: f64,
    /// Phosphorus in the grains of rock in the soil, g.
    pub mineral_p: f64,
    /// Bound on the grains, g.
    pub held_p: f64,
    /// Within reach of roots, g.
    pub free_n: f64,
    pub free_p: f64,
    pub trees: Plants,
    /// Grass and herbs: on a field the weeds.
    pub grass: Plants,
    pub crop: Plants,
    /// Dead leaves, roots and straw.
    pub litter: Matter,
    pub dead_wood: Matter,
    pub humus: Matter,
    /// Humus that the clay keeps, and char.
    pub old_humus: Matter,
    /// How the trees and the grass of the place grow. None = nobody told what plants live here (`Wild::given`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wild: Option<Box<Wild>>,
    pub book: BTreeMap<End, Flow>,
}

/// Books matter that came by an end (or left by it: below 0).
fn note(book: &mut BTreeMap<End, Flow>, end: End, m: Matter) {
    book.entry(end).or_default().matter.add(m);
}

fn note_water(book: &mut BTreeMap<End, Flow>, end: End, mm: f64) {
    book.entry(end).or_default().water_mm += mm;
}

/// Warmth of rot against that at 10 C (Lloyd & Taylor 1994).
fn rot_warmth(t_c: f64) -> f64 {
    if t_c <= -40.0 {
        return 0.0;
    }
    math::exp(308.56 * (1.0 / 56.02 - 1.0 / (t_c + 46.02)))
}

/// Water that the energy of a day can turn into vapour, mm (Priestley & Taylor 1972).
fn dries_mm(w: &GroundDay, r: &WaterRow) -> f64 {
    let net = (1.0 - r.albedo) * w.sun_mj_m2 + w.sky_mj_m2;
    if net <= 0.0 || w.t_c <= -30.0 {
        return 0.0;
    }
    let over = 237.3 + w.t_c;
    // Rise of the vapour pressure over water with warmth, Pa/K.
    let slope = 2.503e6 * math::exp(17.27 * w.t_c / over) / (over * over);
    r.priestley_taylor * slope / (slope + r.gamma_pa_k) * net / r.latent_mj_kg
}

impl Ground {
    /// Bare broken rock: fine earth without life, humus or free minerals.
    pub fn bare(soil_kg: f64) -> Ground {
        Ground {
            soil_kg,
            water_mm: 0.0,
            deep_mm: 0.0,
            mineral_p: soil_kg * data().ground.soil.rock_p_g_kg,
            held_p: 0.0,
            free_n: 0.0,
            free_p: 0.0,
            trees: Plants::default(),
            grass: Plants::default(),
            crop: Plants::default(),
            litter: Matter::NONE,
            dead_wood: Matter::NONE,
            humus: Matter::NONE,
            old_humus: Matter::NONE,
            wild: None,
            book: BTreeMap::new(),
        }
        .laid()
    }
    /// Open ground near a settlement, for some generations under the hoe.
    pub fn field() -> Ground {
        let d = &data().ground;
        let f = &d.field;
        let mut g = Ground::bare(f.soil_kg);
        g.water_mm = f.wet * g.holds_mm();
        (g.deep_mm, g.mineral_p, g.held_p) = (f.deep_mm, f.mineral_p, f.held_p);
        (g.free_n, g.free_p) = (f.free_n, f.free_p);
        g.litter = Matter::of(f.litter_c, f.litter_cn, f.litter_cp);
        g.humus = Matter::of(f.humus_c, d.rot.humus_cn, d.rot.humus_cp);
        g.old_humus = Matter::of(f.old_c, d.rot.humus_cn, d.rot.humus_cp);
        g.laid()
    }
    /// The count begins with what is there now.
    fn laid(mut self) -> Ground {
        self.book = BTreeMap::from([(End::Laid, self.stock())]);
        self
    }

    /// All that is in the patch.
    pub fn stock(&self) -> Flow {
        let mut m = Matter {
            c: 0.0,
            n: self.free_n,
            p: self.free_p + self.held_p + self.mineral_p,
        };
        for x in [
            self.trees.sum(),
            self.grass.sum(),
            self.crop.sum(),
            self.litter,
            self.dead_wood,
            self.humus,
            self.old_humus,
        ] {
            m.add(x);
        }
        Flow {
            water_mm: self.water_mm + self.deep_mm,
            soil_kg: self.soil_kg,
            matter: m,
        }
    }
    /// The stocks less what all ends gave: 0 but for the last digits.
    pub fn gap(&self) -> Flow {
        let mut out = self.stock();
        for f in self.book.values() {
            out.water_mm -= f.water_mm;
            out.soil_kg -= f.soil_kg;
            out.matter.add(f.matter.times(-1.0));
        }
        out
    }

    /// Water the soil keeps for roots when it is full, mm.
    pub fn holds_mm(&self) -> f64 {
        let s = &data().ground.soil;
        (self.soil_kg / s.kg_m3).min(s.root_m) * s.hold_mm_m
    }
    /// How full it is, 0..=1.
    pub fn wet(&self) -> f64 {
        (self.water_mm / self.holds_mm().max(1e-9)).clamp(0.0, 1.0)
    }
    fn kinds(&self) -> Wild {
        self.wild.as_deref().copied().unwrap_or(*Wild::given())
    }
    /// Share of the ground under leaves of wild plants.
    pub fn wild_cover(&self) -> f64 {
        let d = &data().ground;
        let wild = self.kinds();
        let area = self.trees.area(&wild.trees) + self.grass.area(&wild.grass);
        1.0 - math::exp(-d.sun.k * area)
    }
    /// Carbon that a fire on the ground finds: litter and what is green.
    pub fn fuel_c(&self) -> f64 {
        self.litter.c + self.grass.leaf.c + self.crop.leaf.c
    }
    /// Whether a flame spreads here now: enough to burn, and dry.
    pub fn catches(&self) -> bool {
        let f = &data().ground.fire;
        self.fuel_c() >= f.fuel_c && self.wet() < f.wet
    }

    /// One day of the patch.
    pub fn day(&mut self, w: &GroundDay, crop: Option<Standing<'_>>) {
        let d = &data().ground;
        self.rain(w, crop, d);
        let supply = self.grow(w, crop, d);
        self.fall(w, crop, supply, d);
        self.rot(w, d);
        self.weather(w, d);
    }

    /// Rain fills the soil; what passes it feeds the deep water and the stream, and carries off what is loose.
    fn rain(&mut self, w: &GroundDay, crop: Option<Standing<'_>>, d: &GroundFile) {
        let (rain, holds, wet) = (w.rain_mm.max(0.0), self.holds_mm(), self.wet());
        let brought = Matter {
            c: 0.0,
            n: rain * d.air.rain_n_mg_l / 1000.0,
            p: rain * d.air.rain_p_mg_l / 1000.0,
        };
        note_water(&mut self.book, End::Rain, rain);
        note(&mut self.book, End::Rain, brought);
        self.free_n += brought.n;
        self.free_p += brought.p;
        // The wetter the soil, the more of the rain goes through.
        let through = rain * math::powf(wet, d.water.pass_pow);
        self.water_mm += rain - through;
        let over = through + (self.water_mm - holds).max(0.0);
        self.water_mm = self.water_mm.min(holds);
        let seeps = over.min(d.water.seep_mm_day);
        let runs = over - seeps;
        self.deep_mm += seeps;
        let spring = self.deep_mm / d.water.spring_days;
        self.deep_mm -= spring;
        note_water(&mut self.book, End::Stream, -(runs + spring));
        // What is dissolved goes with the water that leaves the roots.
        let washed = over / (over + self.water_mm).max(1e-9);
        let lost = Matter {
            c: 0.0,
            n: self.free_n * d.air.free_n_moves * washed,
            p: self.free_p * d.air.free_p_moves * washed,
        };
        self.free_n -= lost.n;
        self.free_p -= lost.p;
        note(&mut self.book, End::Stream, lost.times(-1.0));
        if runs > 0.0 {
            let bare = 1.0 - self.cover(crop, d);
            let kg = d.soil.erodes_kg_mm * runs * math::exp(-d.soil.cover_k * (1.0 - bare));
            self.earth_out(kg, d, End::Stream);
        }
    }
    /// Share of the ground that leaves and litter shield.
    fn cover(&self, crop: Option<Standing<'_>>, d: &GroundFile) -> f64 {
        let crop = crop.map_or(0.0, |s| self.crop.area(&s.crop.grows));
        let open = (1.0 - self.wild_cover()) * math::exp(-d.sun.k * crop);
        1.0 - open * math::exp(-self.litter.c / d.rot.litter_cover_c)
    }
    /// So much earth of the top goes by an end, and what is in it.
    fn earth_out(&mut self, kg: f64, d: &GroundFile, by: End) -> (f64, Matter) {
        let kg = kg.clamp(0.0, self.soil_kg);
        let top = kg / self.soil_kg.min(d.soil.top_kg).max(1e-9);
        let all = kg / self.soil_kg.max(1e-9);
        let mut gone = self.humus.take(top);
        gone.add(self.old_humus.take(top));
        gone.p += self.held_p * all + self.mineral_p * all;
        self.held_p *= 1.0 - all;
        self.mineral_p *= 1.0 - all;
        self.soil_kg -= kg;
        note(&mut self.book, by, gone.times(-1.0));
        self.book.entry(by).or_default().soil_kg -= kg;
        (kg, gone)
    }

    /// The plants drink and grow by the scarcest of light, warmth, water, nitrogen and phosphorus. Gives the share of
    /// the water each asks for (trees, grass, crop) that the soil gives.
    fn grow(&mut self, w: &GroundDay, crop: Option<Standing<'_>>, d: &GroundFile) -> [f64; 3] {
        let (k, wet) = (d.sun.k, self.wet());
        let wild = self.kinds();
        // Without a crop there is nothing of the third.
        let kinds = [
            &wild.trees,
            &wild.grass,
            crop.map_or(&PlantKind::NONE, |s| &s.crop.grows),
        ];
        let plants = [&mut self.trees, &mut self.grass, &mut self.crop];
        // Tall wood stands over the rest, what is low shares the light by its leaves.
        let mut high = [0.0; 3];
        let mut low = [0.0; 3];
        for i in 0..3 {
            let area = plants[i].area(kinds[i]);
            // Only trees grow above the rest.
            let (wood, half) = (plants[i].wood.c, d.growth.high_c);
            let up = if i == TREES {
                (wood + d.growth.gaps * half) / (wood + half).max(1e-9)
            } else {
                0.0
            };
            (high[i], low[i]) = (area * up, area * (1.0 - up));
        }
        if crop.is_some_and(|s| s.ripe) {
            // Ripe straw shades but is dead.
            low[2] = 0.0;
        }
        let caught = |a: f64| 1.0 - math::exp(-k * a);
        let (tall, small): (f64, f64) = (high.iter().sum(), low.iter().sum());
        let (top, under) = (caught(tall), (1.0 - caught(tall)) * caught(small));
        let light: [f64; 3] = std::array::from_fn(|i| {
            let part = |x: f64, of: f64, all: f64| if of > 0.0 { all * x / of } else { 0.0 };
            part(high[i], tall, top) + part(low[i], small, under)
        });
        // Water: the day asks, the soil gives as it can, to each by its roots; what one leaves the others drink.
        let rooted: [f64; 3] =
            std::array::from_fn(|i| plants[i].root.c + plants[i].spare.c.min(d.growth.seed_root_c));
        let roots: f64 = rooted.iter().sum();
        let dries = dries_mm(w, &d.water);
        let asks = light.map(|x| dries * x);
        let can = (d.water.supply_mm_day * wet).min(self.water_mm);
        let mut drinks: [f64; 3] =
            std::array::from_fn(|i| asks[i].min(can * rooted[i] / roots.max(1e-9)));
        let (asked, first): (f64, f64) = (asks.iter().sum(), drinks.iter().sum());
        if asked > first {
            let more = ((can - first) / (asked - first)).clamp(0.0, 1.0);
            for (x, asks) in drinks.iter_mut().zip(asks) {
                *x += (asks - *x) * more;
            }
        }
        let given: f64 = drinks.iter().sum();
        let supply: [f64; 3] = std::array::from_fn(|i| {
            if asks[i] > 0.0 {
                drinks[i] / asks[i]
            } else {
                1.0
            }
        });
        let bare = (dries * (1.0 - top - under) * wet * wet).min(self.water_mm - given);
        self.water_mm -= given + bare;
        note_water(&mut self.book, End::Air, -(given + bare));
        // Minerals: by the roots too.
        let reach = roots + d.growth.root_half_c;
        let day = Matter {
            c: 0.0,
            n: self.free_n,
            p: self.free_p,
        }
        .times(d.growth.uptake_a_day);
        for (i, plant) in plants.into_iter().enumerate() {
            let kind = kinds[i];
            let supply = supply[i];
            let base = if i == 2 {
                crop.map_or(0.0, |s| s.crop.base_c)
            } else {
                kind.cold_c
            };
            let warm = ((w.t_c - base) / (kind.warm_c - base)).clamp(0.0, 1.0)
                * ((d.sun.dead_warm_c - w.t_c) / (d.sun.dead_warm_c - d.sun.too_warm_c))
                    .clamp(0.0, 1.0);
            if warm <= 0.0 {
                continue;
            }
            let near = day.times(rooted[i] / reach);
            let by_light =
                d.sun.g_c_mj * d.sun.par * w.sun_mj_m2.max(0.0) * light[i] * warm * supply;
            let bound = self.mineral_p + self.held_p;
            let lives = warm * supply;
            let breathes = d.growth.wood_breathes_y * rot_warmth(w.t_c) / YEAR_DAYS;
            let book = &mut self.book;
            let (used, loosed) = plant.grow(
                kind,
                i == TREES,
                by_light,
                near,
                bound / 3.0,
                lives,
                breathes,
                d,
                book,
            );
            self.free_n -= used.n;
            self.free_p -= used.p;
            let left = 1.0 - loosed / bound.max(1e-9);
            self.mineral_p *= left;
            self.held_p *= left;
            if kind.seed_c_y > 0.0 {
                let seed = Matter::of(kind.seed_c_y / YEAR_DAYS, kind.leaf_cn, kind.leaf_cp);
                plant.spare.add(seed);
                note(&mut self.book, End::Wind, seed);
            }
        }
        supply
    }

    /// Leaves fall by age, cold and drought, roots and wood die.
    fn fall(
        &mut self,
        w: &GroundDay,
        crop: Option<Standing<'_>>,
        supply: [f64; 3],
        d: &GroundFile,
    ) {
        let g = &d.growth;
        let wild = self.kinds();
        for (plant, kind, supply, tall) in [
            (&mut self.trees, &wild.trees, supply[TREES], true),
            (&mut self.grass, &wild.grass, supply[1], false),
        ] {
            let dry = 1.0 - supply;
            // Half of what it asks for keeps a tree alive.
            let parched = (2.0 * dry - 1.0).max(0.0);
            // What is evergreen stays.
            let cold = if w.t_c < kind.fall_c && kind.sheds > 0.0 {
                let stay = (1.0 - kind.sheds) * d.cards.full / plant.area(kind).max(1e-9);
                (1.0 - stay).max(0.0) / g.fall_days
            } else {
                0.0
            };
            let wilt = if dry > g.wilt_from {
                1.0 / g.wilt_days
            } else {
                0.0
            };
            let mut leaf = plant.leaf.take(1.0 / kind.leaf_days + cold + wilt);
            let back = Matter {
                c: 0.0,
                n: leaf.n * d.cards.back,
                p: leaf.p * d.cards.back,
            };
            leaf.add(back.times(-1.0));
            plant.spare.add(back);
            self.litter.add(leaf);
            self.litter.add(plant.root.take(1.0 / kind.root_days));
            // A tree dies whole; the young, whose roots are short, first of thirst. Among low bushes only the wood is old.
            let young = g.young_more * g.young_c / (g.young_c + plant.wood.c).max(1e-9);
            let thirst = kind.drought_a_day * parched * parched;
            if tall && plant.wood.c > 0.0 {
                let (soft, wood) = plant.die(1.0 / kind.wood_days + thirst * (1.0 + young));
                self.litter.add(soft);
                self.dead_wood.add(wood);
            } else {
                self.dead_wood
                    .add(plant.wood.take(1.0 / kind.wood_days + thirst));
            }
        }
        if crop.is_some_and(|s| s.ripe) {
            self.crop_dies(g.ripe_sheds_a_day);
        }
    }

    /// What is dead turns into humus and air, and gives its minerals back; what is poor in them first takes some.
    fn rot(&mut self, w: &GroundDay, d: &GroundFile) {
        let r = &d.rot;
        let wet = self.wet();
        let pace = rot_warmth(w.t_c) * (r.dry_floor + (1.0 - r.dry_floor) * wet) / YEAR_DAYS;
        let turned = pace * (1.0 + r.tilled_more * w.tilled);
        let mut air_c = 0.0;
        let mut freed = Matter::NONE;
        for (from, rate) in [
            (&mut self.litter, r.litter_y),
            (&mut self.dead_wood, r.wood_y),
        ] {
            let share = (rate * pace).min(1.0);
            let kept_c = from.c * share * (1.0 - r.to_air);
            let new = Matter::of(kept_c, r.humus_cn, r.humus_cp);
            // The mould takes from the soil what the dead matter lacks; where there is none it waits.
            let lacks = |want: f64, has: f64, free: f64| {
                let need = want - has;
                if need > 0.0 {
                    (0.5 * free / need).min(1.0)
                } else {
                    1.0
                }
            };
            let can = lacks(new.n, from.n * share, self.free_n).min(lacks(
                new.p,
                from.p * share,
                self.free_p,
            ));
            let gone = from.take(share * can);
            let new = new.times(can);
            self.old_humus.add(new.times(r.to_old));
            self.humus.add(new.times(1.0 - r.to_old));
            air_c += gone.c - new.c;
            freed.add(Matter {
                c: 0.0,
                n: gone.n - new.n,
                p: gone.p - new.p,
            });
            self.free_n += gone.n - new.n;
            self.free_p += gone.p - new.p;
        }
        for (from, rate) in [(&mut self.humus, r.humus_y), (&mut self.old_humus, r.old_y)] {
            let gone = from.take((rate * turned).min(1.0));
            air_c += gone.c;
            freed.add(gone);
            self.free_n += gone.n;
            self.free_p += gone.p;
        }
        // Part of the freed nitrogen leaves as gas, more from a soil without air in it.
        let drowned = if wet > d.air.gas_wet_from {
            d.air.gas_wet_day
        } else {
            0.0
        };
        let gas = (freed.n.max(0.0) * d.air.gas_share + self.free_n * drowned).min(self.free_n);
        self.free_n -= gas;
        note(
            &mut self.book,
            End::Air,
            Matter {
                c: -air_c,
                n: -gas,
                p: 0.0,
            },
        );
    }

    /// Rock falls to earth, its grains give phosphorus, the clay binds it and lets it go.
    fn weather(&mut self, w: &GroundDay, d: &GroundFile) {
        let s = &d.soil;
        let pace = rot_warmth(w.t_c) * self.wet() / YEAR_DAYS;
        let kg = s.made_kg_y * pace * math::exp(-self.soil_kg / s.made_depth_kg);
        let p = kg * s.rock_p_g_kg;
        self.soil_kg += kg;
        self.mineral_p += p;
        self.book.entry(End::Rock).or_default().soil_kg += kg;
        note(&mut self.book, End::Rock, Matter { c: 0.0, n: 0.0, p });
        let out = self.mineral_p * (s.weather_y * pace).min(1.0);
        self.mineral_p -= out;
        self.free_p += out;
        let (bound, loosed) = (self.free_p * s.held_a_day, self.held_p * s.loosed_a_day);
        self.free_p += loosed - bound;
        self.held_p += bound - loosed;
    }

    /// A fire goes over this share of it. A crop whose fruit lies in the earth is spared when `roots_live`.
    pub fn burn(&mut self, roots_live: bool, share: f64) {
        let f = &data().ground.fire;
        let share = share.clamp(0.0, 1.0);
        let mut fuel = self.litter.take(share);
        fuel.add(self.grass.leaf.take(share));
        fuel.add(self.trees.leaf.take(share));
        if !roots_live {
            fuel.add(self.crop.leaf.take(share));
            fuel.add(self.crop.spare.take(share));
            self.litter.add(self.crop.root.take(share));
        }
        fuel.add(self.trees.wood.take(f.live_wood * share));
        fuel.add(self.dead_wood.take(f.dead_wood * share));
        fuel.add(self.grass.wood.take(f.dead_wood * share));
        let (soft, wood) = self
            .trees
            .die(share * f.tree_dies * f.bark_c / (f.bark_c + self.trees.wood.c));
        self.litter.add(soft);
        self.dead_wood.add(wood);
        self.burn_up(fuel);
    }
    /// Matter of the patch burns: carbon and nitrogen go into the air, char and ash stay.
    fn burn_up(&mut self, m: Matter) {
        let f = &data().ground.fire;
        let gone = Matter {
            c: m.c * f.c_to_air,
            n: m.n * f.n_to_air,
            p: 0.0,
        };
        note(&mut self.book, End::Fire, gone.times(-1.0));
        self.old_humus.add(Matter {
            c: m.c - gone.c,
            n: m.n - gone.n,
            p: 0.0,
        });
        self.free_p += m.p;
    }

    /// Wild plants are pulled up or turned under: this share of them dies and rots there.
    pub fn pull(&mut self, share: f64) {
        for plant in [&mut self.grass, &mut self.trees] {
            let (soft, wood) = plant.die(share);
            self.litter.add(soft);
            self.dead_wood.add(wood);
        }
    }
    /// \[NEW\] Another ground joins it and is this share of the whole from now on: a mean square metre of both.
    pub fn mix(&mut self, o: &Ground, share: f64) {
        let mean = |a: &mut f64, b: f64| *a += (b - *a) * share;
        for (a, b) in [
            (&mut self.soil_kg, o.soil_kg),
            (&mut self.water_mm, o.water_mm),
            (&mut self.deep_mm, o.deep_mm),
            (&mut self.mineral_p, o.mineral_p),
            (&mut self.held_p, o.held_p),
            (&mut self.free_n, o.free_n),
            (&mut self.free_p, o.free_p),
        ] {
            mean(a, b);
        }
        let matter = |a: &mut Matter, b: Matter| {
            *a = a.times(1.0 - share);
            a.add(b.times(share));
        };
        for (a, b) in [
            (&mut self.trees, &o.trees),
            (&mut self.grass, &o.grass),
            (&mut self.crop, &o.crop),
        ] {
            matter(&mut a.leaf, b.leaf);
            matter(&mut a.root, b.root);
            matter(&mut a.wood, b.wood);
            matter(&mut a.spare, b.spare);
        }
        matter(&mut self.litter, o.litter);
        matter(&mut self.dead_wood, o.dead_wood);
        matter(&mut self.humus, o.humus);
        matter(&mut self.old_humus, o.old_humus);
        if self.wild.is_none() {
            self.wild.clone_from(&o.wild);
        }
        for end in o.book.keys() {
            self.book.entry(*end).or_default();
        }
        for (end, a) in &mut self.book {
            let b = o.book.get(end).copied().unwrap_or_default();
            mean(&mut a.water_mm, b.water_mm);
            mean(&mut a.soil_kg, b.soil_kg);
            matter(&mut a.matter, b.matter);
        }
    }
    /// \[NEW\] Its trees are felled on this share of it and lie where they fell.
    pub fn fell_trees(&mut self, share: f64) {
        let (soft, wood) = self.trees.die(share.clamp(0.0, 1.0));
        self.litter.add(soft);
        self.dead_wood.add(wood);
    }
    /// A share of the crop dies and stays on the ground.
    pub fn crop_dies(&mut self, share: f64) {
        let (soft, wood) = self.crop.die(share);
        self.litter.add(soft);
        self.dead_wood.add(wood);
    }
    /// Substances of the book of laws are laid on it, kg/m2: dung, ash, waste, what the dead become. Soft matter lies as
    /// litter and wood as wood, coal lasts, minerals lie free, water soaks in, and a gas with carbon in it is gone.
    pub fn lay<'a>(&mut self, kg: impl IntoIterator<Item = (&'a str, f64)>) {
        for (kind, kg) in kg {
            if kind == "water" {
                self.pour(kg);
                continue;
            }
            let Some(k) = kinds().get(kind).filter(|k| !(k.gas && k.of.c > 0.0)) else {
                continue;
            };
            let m = k.of.times(1000.0 * kg);
            note(&mut self.book, End::Brought, m);
            match kind {
                "dry_wood" => self.dead_wood.add(m),
                "char" => self.old_humus.add(m),
                _ if m.c > 0.0 => self.litter.add(m),
                _ => {
                    self.free_n += m.n;
                    self.free_p += m.p;
                }
            }
        }
    }
    /// Somebody carries off a thing in which there is `want`, g/m2, made of these stocks. Gives the share of it that was
    /// there. What of them the thing does not hold stays as litter.
    fn carried(
        litter: &mut Matter,
        book: &mut BTreeMap<End, Flow>,
        from: &mut [&mut Matter],
        want: Matter,
    ) -> f64 {
        let mut all = Matter::NONE;
        for m in from.iter() {
            all.add(**m);
        }
        let share = all.share_of(&want);
        let got = want.times(share);
        let part = |got: f64, all: f64| if all > 0.0 { got / all } else { 0.0 };
        let cut = part(got.c, all.c)
            .max(part(got.n, all.n))
            .max(part(got.p, all.p))
            .min(1.0);
        for m in from {
            litter.add(m.take(cut));
        }
        litter.add(got.times(-1.0));
        note(book, End::Taken, got.times(-1.0));
        share
    }
    /// Wood is taken in which there is `want`, g/m2: what lies there first, unless a standing tree is `felled`; the
    /// crowns and roots of the trees that fall for it stay. Where wood is short, dry stalks and dung do for it, unless a
    /// tree is asked for. Gives the share of it that was there.
    pub fn take_wood(&mut self, want: Matter, felled: bool) -> f64 {
        let got = self.take_trunks(want, felled);
        let left = want.times(1.0 - got);
        if felled || got >= 1.0 || left.c <= 0.0 {
            return got;
        }
        let loose = self.litter.times(data().ground.carry.burns_share);
        let part = |has: f64, want: f64| if want > 0.0 { has / want } else { 1.0 };
        let share = (part(loose.c, left.c).min(part(loose.n, left.n)))
            .min(part(loose.p, left.p))
            .clamp(0.0, 1.0);
        let took = left.times(-share);
        self.litter.add(took);
        note(&mut self.book, End::Taken, took);
        got + (1.0 - got) * share
    }
    /// Carbon that people can carry off to burn, g/m2: wood, and what lies loose and dry.
    pub fn burnable_c(&self) -> f64 {
        let loose = self.litter.c * data().ground.carry.burns_share;
        self.trees.wood.c + self.grass.wood.c + self.dead_wood.c + loose
    }
    /// All of it that lies there is gone.
    pub(super) fn strip(&mut self) {
        self.dead_wood = Matter::NONE;
        self.litter = self.litter.times(1.0 - data().ground.carry.burns_share);
    }
    fn take_trunks(&mut self, want: Matter, felled: bool) -> f64 {
        let mut got = 0.0;
        if !felled {
            let from = &mut [&mut self.dead_wood, &mut self.grass.wood];
            got = Ground::carried(&mut self.litter, &mut self.book, from, want);
        }
        let left = want.times(1.0 - got);
        if got >= 1.0 || self.trees.wood.c <= 0.0 {
            return got;
        }
        let was = self.trees.wood.c;
        let from = &mut [&mut self.trees.wood];
        let more = Ground::carried(&mut self.litter, &mut self.book, from, left);
        let fell = 1.0 - self.trees.wood.c / was;
        for m in [
            &mut self.trees.leaf,
            &mut self.trees.root,
            &mut self.trees.spare,
        ] {
            self.litter.add(m.take(fell));
        }
        got + (1.0 - got) * more
    }
    /// Fruit, shoots or grass are gathered or eaten in which there is `want`, g/m2, out of what the wild plants keep and
    /// their green, with `trees` or of the grass alone. Gives the share of it that was there.
    pub fn pick(&mut self, want: Matter, trees: bool) -> f64 {
        let (g, t) = (&mut self.grass, &mut self.trees);
        let (litter, book) = (&mut self.litter, &mut self.book);
        if trees {
            let from = &mut [&mut g.spare, &mut g.leaf, &mut t.spare, &mut t.leaf];
            Ground::carried(litter, book, from, want)
        } else {
            Ground::carried(litter, book, &mut [&mut g.leaf], want)
        }
    }
    /// A harvest of the time before the count, in which there is `want`, g/m2, was made of what the soil has less of now: its
    /// humus. Gives the share of it that was there.
    pub fn gave(&mut self, want: Matter) -> f64 {
        Ground::carried(
            &mut self.litter,
            &mut self.book,
            &mut [&mut self.humus],
            want,
        )
    }
    /// A share of what lies loose on it is scraped together and carried off: litter and dung with the free minerals.
    pub fn scrape(&mut self, share: f64) -> Matter {
        let mut m = self.litter.take(share);
        let mut free = Matter {
            c: 0.0,
            n: self.free_n,
            p: self.free_p,
        };
        let took = free.take(share);
        (self.free_n, self.free_p) = (free.n, free.p);
        m.add(took);
        note(&mut self.book, End::Taken, m.times(-1.0));
        m
    }
    /// What was scraped together elsewhere is spread here, g/m2.
    pub fn spread(&mut self, m: Matter) {
        note(&mut self.book, End::Brought, m);
        self.litter.add(m);
    }
    /// So much earth is dug out of its top, kg/m2, with all that is in it. Gives the earth and its matter.
    pub fn dig(&mut self, kg: f64) -> (f64, Matter) {
        self.earth_out(kg, &data().ground, End::Taken)
    }
    /// Earth from elsewhere is heaped on it, kg/m2; its humus comes as humus, its phosphorus bound.
    pub fn heap(&mut self, kg: f64, m: Matter) {
        note(&mut self.book, End::Brought, m);
        self.book.entry(End::Brought).or_default().soil_kg += kg;
        self.soil_kg += kg;
        let p = (m.c / data().ground.rot.humus_cp).min(m.p);
        self.humus.add(Matter { p, ..m });
        self.held_p += m.p - p;
    }
    /// Standing water is let out, mm.
    pub fn drain(&mut self, mm: f64) {
        let out = mm.clamp(0.0, self.water_mm);
        self.water_mm -= out;
        note_water(&mut self.book, End::Stream, -out);
    }
    /// Water is poured on it, mm; what the soil cannot keep runs off.
    pub fn pour(&mut self, mm: f64) {
        let kept = mm.min(self.holds_mm() - self.water_mm).max(0.0);
        self.water_mm += kept;
        note_water(&mut self.book, End::Brought, mm);
        note_water(&mut self.book, End::Stream, kept - mm);
    }
    /// It stands under water that came over the land: the soil is full.
    pub fn drown(&mut self) {
        let missing = (self.holds_mm() - self.water_mm).max(0.0);
        self.water_mm += missing;
        note_water(&mut self.book, End::Stream, missing);
    }
    /// Seed goes into the ground, kg/m2; of it the share `sprouts`, the rest rots.
    pub fn sow(&mut self, crop: &Crop, kg: f64, sprouts: f64) {
        let mut seed = crop.fruit(kg);
        note(&mut self.book, End::Brought, seed);
        self.crop.spare.add(seed.take(sprouts));
        self.litter.add(seed);
    }
    /// A crop is there from the beginning, with so much fruit on it, kg/m2.
    pub fn lay_crop(&mut self, crop: &Crop, fruit_kg: f64) {
        let kind = &crop.grows;
        let mut top = crop.fruit(fruit_kg);
        top.add(crop.straw_with(fruit_kg));
        let root = Matter::of(top.c * kind.root / kind.leaf, kind.root_cn, kind.root_cp);
        note(&mut self.book, End::Laid, top);
        note(&mut self.book, End::Laid, root);
        self.crop.leaf.add(top);
        self.crop.root.add(root);
    }
    /// Fruit that the crop would give now, kg/m2.
    pub fn fruit_kg(&self, crop: &Crop) -> f64 {
        let (one, top) = (crop.fruit(1.0), self.crop.leaf);
        let kg = top.c * crop.harvest_share() / one.c;
        // It holds no more than the plant found.
        kg * top.share_of(&one.times(kg))
    }
    /// This share of the crop is cut. Its fruit goes with the reaper, its straw too when `straw`, else it stays there
    /// like the roots. Gives the fruit, kg/m2.
    pub fn reap(&mut self, crop: &Crop, share: f64, straw: bool) -> f64 {
        let kg = self.fruit_kg(crop) * share.clamp(0.0, 1.0);
        let mut top = self.crop.leaf.take(share);
        let fruit = crop.fruit(kg);
        top.add(fruit.times(-1.0));
        note(&mut self.book, End::Taken, fruit.times(-1.0));
        if straw {
            note(&mut self.book, End::Taken, top.times(-1.0));
        } else {
            self.litter.add(top);
        }
        self.litter.add(self.crop.root.take(share));
        self.litter.add(self.crop.spare.take(share));
        kg
    }
}

impl Plants {
    /// A day of growth: `by_light` g of carbon could be bound, `near` lies free at the roots,
    /// `grains` g of phosphorus are bound in the soil. Gives what was taken of the free and of the bound.
    fn grow(
        &mut self,
        k: &PlantKind,
        tall: bool,
        by_light: f64,
        near: Matter,
        grains: f64,
        lives: f64,
        breathes: f64,
        d: &GroundFile,
        book: &mut BTreeMap<End, Flow>,
    ) -> (Matter, f64) {
        let mut used = Matter::NONE;
        // Leaves of a tree need wood to hang on.
        let mut full = d.cards.full;
        if tall {
            full = full.min((d.growth.seed_root_c + d.growth.hang * self.wood.c) * k.sla);
        }
        // Seed and stem put out leaves and roots of what they kept; what lives on for years holds back as much as it has
        // in leaves, for the next spring.
        let held = if k.keep > 0.0 { self.leaf.c } else { 0.0 };
        if self.area(k) < d.growth.sprout_to * full && self.spare.c > held {
            let c = self.spare.c * d.growth.sprout_a_day * lives;
            let leaf = c * k.leaf / (k.leaf + k.root);
            let want = [
                Matter::of(leaf, k.leaf_cn, k.leaf_cp),
                Matter::of(c - leaf, k.root_cn, k.root_cp),
            ];
            let got = self.pay(&want, near, &mut used);
            self.spare.c -= c * got;
            self.leaf.add(want[0].times(got));
            self.root.add(want[1].times(got));
        }
        // Old wood lives and breathes: first of the sugar of the day, then of what is kept. So a forest grows up to what its
        // leaves can feed.
        let breath = if tall { self.wood.c * breathes } else { 0.0 };
        let of_store = (breath - by_light).clamp(0.0, self.spare.c);
        self.spare.c -= of_store;
        note(
            book,
            End::Air,
            Matter {
                c: -of_store,
                n: 0.0,
                p: 0.0,
            },
        );
        let by_light = (by_light - breath).max(0.0);
        if by_light <= 0.0 {
            return (used, 0.0);
        }
        // Leaves enough: the rest goes into the wood, or into the roots. A thin crown comes before the stem.
        let mut to = [k.leaf, k.root, k.wood, k.keep];
        let thin = (1.0 - self.area(k) / full).max(0.0);
        let first = k.wood * d.growth.crown_first * thin;
        to[2] -= first;
        to[0] += first * k.leaf / (k.leaf + k.root);
        to[1] += first * k.root / (k.leaf + k.root);
        let body = if tall { 2 } else { 1 };
        if self.area(k) >= full && k.keep > 0.0 {
            to[body] += to[0];
            to[0] = 0.0;
        }
        // Full stores take no more: leaves for a whole crown are all that a spring asks for.
        if self.spare.c * k.sla >= d.growth.stores * d.cards.full {
            to[body] += to[3];
            to[3] = 0.0;
        }
        let want = [
            Matter::of(by_light * to[0], k.leaf_cn, k.leaf_cp),
            Matter::of(by_light * to[1], k.root_cn, k.root_cp),
            Matter::of(by_light * to[2], d.cards.wood_cn, d.cards.wood_cp),
            Matter {
                c: by_light * to[3],
                n: 0.0,
                p: 0.0,
            },
        ];
        let left = Matter {
            c: 0.0,
            n: near.n - used.n,
            p: near.p - used.p,
        };
        let short = {
            let need: (f64, f64) = want.iter().fold((0.0, 0.0), |s, m| (s.0 + m.n, s.1 + m.p));
            let has = |need: f64, has: f64| (has / need.max(1e-30)).min(1.0);
            let n = has(need.0, self.spare.n + left.n);
            let p = has(need.1, self.spare.p + left.p);
            (n < 1.0 && n <= p, p < 1.0 && p < n)
        };
        let got = self.pay(&want, left, &mut used);
        self.leaf.add(want[0].times(got));
        self.root.add(want[1].times(got));
        self.wood.add(want[2].times(got));
        self.spare.add(want[3].times(got));
        note(
            book,
            End::Life,
            Matter {
                c: by_light * got,
                n: 0.0,
                p: 0.0,
            },
        );
        // Sugar that finds no nitrogen feeds those who bind it out of the air, sugar that finds no phosphorus the moulds
        // at the roots whose acids loosen it: both breathe the sugar out again.
        let fed = by_light * (1.0 - got) * k.fix;
        if short.0 || short.1 {
            let n = if short.0 {
                fed / d.air.fix_g_c_g_n
            } else {
                0.0
            };
            let p = if short.1 {
                (fed / d.soil.loosen_g_c_g_p).min(grains)
            } else {
                0.0
            };
            self.spare.add(Matter { c: 0.0, n, p });
            note(book, End::Life, Matter { c: fed, n, p: 0.0 });
            note(
                book,
                End::Air,
                Matter {
                    c: -fed,
                    n: 0.0,
                    p: 0.0,
                },
            );
            return (used, p);
        }
        (used, 0.0)
    }
    /// The nitrogen and phosphorus of new growth, first out of what is kept, then out of the soil. Gives the share of the
    /// growth that they allow.
    fn pay(&mut self, want: &[Matter], near: Matter, used: &mut Matter) -> f64 {
        let mut need = Matter::NONE;
        for m in want {
            need.add(*m);
        }
        let can = |need: f64, has: f64| {
            if need > 0.0 {
                (has.max(0.0) / need).min(1.0)
            } else {
                1.0
            }
        };
        let got = can(need.n, self.spare.n + near.n).min(can(need.p, self.spare.p + near.p));
        let own = Matter {
            c: 0.0,
            n: (need.n * got).min(self.spare.n),
            p: (need.p * got).min(self.spare.p),
        };
        self.spare.add(own.times(-1.0));
        used.add(Matter {
            c: 0.0,
            n: need.n * got - own.n,
            p: need.p * got - own.p,
        });
        got
    }
}

impl Crop {
    /// Share of the fruit in what stands above the ground (for a root crop: tuber and leaves).
    fn harvest_share(&self) -> f64 {
        1.0 / (1.0 + self.straw)
    }
    /// What is in so many kg of its fruit, g: the make-up of the thing it is, else of grain.
    pub fn fruit(&self, kg: f64) -> Matter {
        let of = |spec: &str| Matter::in_spec(spec, kg);
        of(&self.good)
            .or_else(|| of("grain"))
            .unwrap_or(Matter::NONE)
    }
    /// What is in the straw or the leaves that grew with so many kg of fruit, g.
    pub fn straw_with(&self, kg: f64) -> Matter {
        let k = &self.grows;
        let fruit = self.fruit(kg);
        let all = Matter::of(fruit.c / self.harvest_share(), k.leaf_cn, k.leaf_cp);
        Matter {
            c: all.c - fruit.c,
            n: (all.n - fruit.n).max(0.0),
            p: (all.p - fruit.p).max(0.0),
        }
    }
}

/// Earth and its minerals.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoilRow {
    /// Depth that roots use, m.
    pub root_m: f64,
    pub kg_m3: f64,
    /// Water between full and wilting, mm per m of loam.
    pub hold_mm_m: f64,
    /// Fine earth with humus in it, kg/m2: about 23 cm.
    pub top_kg: f64,
    /// Earth made of bare rock a year at 10 C, kg/m2, and the depth in kg/m2 that shields it e times (Heimsath 1997).
    pub made_kg_y: f64,
    pub made_depth_kg: f64,
    /// Phosphorus of common rock, g/kg.
    pub rock_p_g_kg: f64,
    /// Share of it that the grains give a year at 10 C in wet soil \[A\].
    pub weather_y: f64,
    /// Share of the free phosphorus that the clay binds in a day, and of the bound that it lets go \[A\].
    pub held_a_day: f64,
    pub loosed_a_day: f64,
    /// Carbon that moulds at the roots breathe out to loosen a g of bound phosphorus \[A\].
    pub loosen_g_c_g_p: f64,
    /// Earth that a mm of water running over bare ground takes, kg/m2, and how leaves shield it \[A\].
    pub erodes_kg_mm: f64,
    pub cover_k: f64,
}

/// Water and drying.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaterRow {
    pub priestley_taylor: f64,
    pub gamma_pa_k: f64,
    pub latent_mj_kg: f64,
    pub albedo: f64,
    /// What roots draw out of a full soil in a day, mm.
    pub supply_mm_day: f64,
    /// Rain that passes the soil: its share is the fullness to this power (HBV).
    pub pass_pow: f64,
    /// What the ground lets down in a day; the rest runs over it \[A\].
    pub seep_mm_day: f64,
    /// Days in which the deep water falls e times without rain.
    pub spring_days: f64,
}

/// Light and growth.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SunRow {
    /// Share of sunlight that leaves can use.
    pub par: f64,
    /// Carbon that stays in the plant for a MJ of it, g.
    pub g_c_mj: f64,
    /// Light caught by leaves (Beer).
    pub k: f64,
    /// Above the first growth falls, at the second it ends, C.
    pub too_warm_c: f64,
    pub dead_warm_c: f64,
}

/// Nitrogen and phosphorus of air and rain.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AirRow {
    /// In rain, with the dust, far from towns.
    pub rain_n_mg_l: f64,
    pub rain_p_mg_l: f64,
    /// Carbon that binding a g of nitrogen costs (Gutschick 1981).
    pub fix_g_c_g_n: f64,
    /// Share of the free stock that water carries.
    pub free_n_moves: f64,
    pub free_p_moves: f64,
    /// Share of freed nitrogen lost as gas; share of the free a day in a soil fuller than the last \[A\].
    pub gas_share: f64,
    pub gas_wet_day: f64,
    pub gas_wet_from: f64,
}

/// Rot, shares a year at 10 C in wet soil.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RotRow {
    pub litter_y: f64,
    pub wood_y: f64,
    pub humus_y: f64,
    pub old_y: f64,
    /// Share of the carbon of dead matter that is breathed out at once, and of the rest that the clay keeps.
    pub to_air: f64,
    pub to_old: f64,
    pub humus_cn: f64,
    pub humus_cp: f64,
    /// Rot in dry soil against wet.
    pub dry_floor: f64,
    /// How much faster humus goes in broken ground \[A\].
    pub tilled_more: f64,
    /// Litter that shields the ground e times, g C/m2 \[A\].
    pub litter_cover_c: f64,
}

/// Fire \[A\].
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FireRow {
    /// Shares of the carbon and nitrogen of what burns that go into the air.
    pub c_to_air: f64,
    pub n_to_air: f64,
    /// Shares of live and dead wood that burn, and of thin trees that die; with so much wood on the ground, g C/m2, the
    /// bark is thick enough to save half of them.
    pub live_wood: f64,
    pub dead_wood: f64,
    pub tree_dies: f64,
    pub bark_c: f64,
    /// Least fuel for a front, g C/m2, and the fullness of the soil below which it is dry.
    pub fuel_c: f64,
    pub wet: f64,
}

/// Growth of plants \[A\].
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrowthRow {
    /// Share of the free minerals that a soil full of roots takes up in a day; carbon of the roots that take half.
    pub uptake_a_day: f64,
    pub root_half_c: f64,
    /// Kept carbon of a seed or a stem that does the work of roots, at most, g C/m2.
    pub seed_root_c: f64,
    /// Share of what is kept that goes into new leaves in a warm day, up to this share of a full canopy.
    pub sprout_a_day: f64,
    pub sprout_to: f64,
    /// Share of the growth of wood that goes into leaves and roots where no leaves are yet.
    pub crown_first: f64,
    /// Days in which cold, and drought beyond the given one, take the leaves.
    pub fall_days: f64,
    pub wilt_from: f64,
    pub wilt_days: f64,
    /// Stores are full with the carbon of so many full crowns of leaves.
    pub stores: f64,
    /// Wood at which half of the leaves of trees stand above the others, g C/m2; share of the leaves of seedlings that stand in
    /// gaps of the grass, in full light; carbon of leaves that a g of carbon of wood can carry.
    pub high_c: f64,
    pub gaps: f64,
    pub hang: f64,
    /// Trees without wood die so many times more often of drought, half as much with this wood on the ground, g C/m2.
    pub young_more: f64,
    pub young_c: f64,
    /// Share of the wood of trees that its living part breathes out in a year at 10 C.
    pub wood_breathes_y: f64,
    /// Share of a ripe crop that falls in a day.
    pub ripe_sheds_a_day: f64,
}

/// Dung and litter carried on a back \[A\].
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CarryRow {
    /// A load as it is weighed, kg, and the share of carbon in it (fresh dung).
    pub load_kg: f64,
    pub c_share: f64,
    /// Share of the litter that lies loose and dry enough to be gathered and burnt.
    pub burns_share: f64,
    /// To fill and empty it, s, and the pace of the way, m/s.
    pub load_s: f64,
    pub m_s: f64,
}

/// What lies in a field when a world first asks for it \[A\]: between the first field on a steppe and one that was reaped
/// for a thousand years, as the count itself gives them.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldRow {
    pub soil_kg: f64,
    pub mineral_p: f64,
    pub held_p: f64,
    pub free_p: f64,
    pub free_n: f64,
    pub litter_c: f64,
    pub litter_cn: f64,
    pub litter_cp: f64,
    pub humus_c: f64,
    pub old_c: f64,
    pub wet: f64,
    pub deep_mm: f64,
}

/// data/land_ground.json.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroundFile {
    pub soil: SoilRow,
    pub water: WaterRow,
    pub sun: SunRow,
    pub air: AirRow,
    pub rot: RotRow,
    pub fire: FireRow,
    pub growth: GrowthRow,
    pub carry: CarryRow,
    pub field: FieldRow,
    pub cards: CardRow,
}

impl GroundFile {
    /// What is wrong with the table.
    pub fn faults(&self) -> Vec<String> {
        let mut e = Vec::new();
        let k = &self.cards;
        for (what, x) in [
            ("sla", k.sla),
            ("tough_wood", k.tough_wood),
            ("full", k.full),
            ("wood_life", k.wood_life),
            ("warm_over", k.warm_over),
            ("drought_wet", k.drought_wet),
        ] {
            if !(x > 0.0) {
                e.push(format!("ground: cards: {what} is not above 0: {x}"));
            }
        }
        let days = [k.leaf_days, k.root_days];
        let ratios = [
            k.leaf_cn,
            k.leaf_cp,
            k.root_cn,
            k.root_cp,
            k.wood_cn,
            k.wood_cp,
            k.straw_cn,
            k.straw_cp,
            k.binds_straw_cn,
        ];
        if days.iter().chain(&ratios).any(|x| !(*x >= 1.0)) {
            e.push("ground: cards: a ratio or a life below 1".to_string());
        }
        let c = &self.carry;
        if [c.load_kg, c.c_share, c.load_s, c.m_s]
            .iter()
            .any(|x| !(*x > 0.0))
        {
            e.push(format!("ground: carry: {c:?}"));
        }
        for (what, x) in [
            ("to_air", self.rot.to_air),
            ("to_old", self.rot.to_old),
            ("c_to_air", self.fire.c_to_air),
            ("n_to_air", self.fire.n_to_air),
            ("uptake_a_day", self.growth.uptake_a_day),
            ("binds_more", self.cards.binds_more),
            ("keeps_leaf", self.cards.keeps_leaf),
            ("back", self.cards.back),
            ("gaps", self.growth.gaps),
            ("wet", self.field.wet),
        ] {
            if !(0.0..=1.0).contains(&x) {
                e.push(format!("ground: {what} is no share: {x}"));
            }
        }
        e
    }
}
