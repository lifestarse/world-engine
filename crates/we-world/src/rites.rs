//! What custom and the ground ask of who buries the dead. One rule for everybody: the people of a settlement reach it as
//! the `RiteOracle` of we-sim, the typed act of burial calls the same functions (`dispatch::social`).
//!
//! Custom says which ways come first and nothing else. Whether a way can be gone here, and how long it takes, follows
//! from the body, the ground, the tool and the hands (`we_acts_material::grave`). What becomes of the matter afterwards
//! is of the laws alone.
use crate::engine::Engine;
use crate::places::{mean_distance_m, FIELD_M2};
use we_acts_material::elements::ElFacts;
use we_acts_material::grave;
use we_acts_social::paf::{self, Believes, Customs};
use we_contracts::lump::Lump;
use we_contracts::makeup;
use we_contracts::scales::PlaceMedium;
use we_contracts::space::Place;
use we_core::id::{PlaceId, SiteId};
use we_core::record::EventStore;
use we_core::time::Instant;
pub(crate) use we_sim::burial::WAYS;
use we_sim::customs;
use we_sim::oracles::{GroundNow, RiteNeed, RiteOracle};
use we_sim::state::{SiteState, Way};
use we_sim::{WorldOracles, WorldState};
use we_society::civ::crafts::of_trade;
use we_society::geo::Ground;

/// The class of the play/art/faith table whose variants are the ways.
pub(crate) const BURY: &str = "bury";
/// How long the laying down and the words over the dead take, h. \[unverified\]
const WORDS_H: f64 = 1.0 / 3.0;
/// What the ground of a place has to have for a grave, for a cairn and for a pyre (`elements_world.json`
/// place_materials).
const EARTH: &str = "earth";
const STONES: &str = "stones";
const BRANCHES: &str = "branches";
const S_PER_H: f64 = 3600.0;
/// Whom custom has in mind: a grown body, those who bring it and what they dig with. \[A\]
const GROWN_KG: f64 = 60.0;
const BEARERS: u32 = 2;
const DIGGER: &str = "dig_stick";

/// The name of a way in the tables of custom and of the act.
pub(crate) fn mode_of(way: Way) -> &'static str {
    match way {
        Way::Inhume => "inhume",
        Way::Cairn => "cairn",
        Way::Cremate => "cremate",
        Way::Water => "water",
        Way::Expose => "expose",
    }
}

/// The way of a name. None = no such way.
pub(crate) fn way_of(mode: &str) -> Option<Way> {
    WAYS.into_iter().find(|w| mode_of(*w) == mode)
}

/// The customs of the faith of the country a settlement lies in. None = no country, or the year of the planet is
/// unknown.
pub(crate) fn customs_at(st: &WorldState, or: &WorldOracles, site: SiteId) -> Option<Customs> {
    let s = st.sites.get(site)?;
    let x = s.society.as_ref()?;
    let (year_days, _) = crate::stage::year_at(or, st.epoch, s.lon, st.now)?;
    let (faith, seed) = (format!("f{}", x.faith), st.lang_seed.0);
    let told = &or.told;
    // A faith that parted from another tells what that one told (`hist::ToldFaith`).
    let creed = (x.faith as usize)
        .checked_rem(told.creeds.len())
        .map(|f| &told.creeds[f]);
    let met = s.province.and_then(|p| told.met.get(p.0 as usize));
    let (Some(creed), Some(met)) = (creed, met) else {
        return paf::customs_of(&faith, &x.faith_kind, seed, None, year_days);
    };
    let knows = (s.crafts.as_ref()).is_none_or(|c| c.crafts.0 & of_trade("priest") != 0);
    let fed = we_sim::trade::keeps_rites(st, site).is_none_or(|n| n >= 1.0);
    let life = customs::Life::of(st, or, site, st.now)?;
    let month_d = (or.model.as_ref()).and_then(|m| Some(m.calendar.synodic_s? / m.calendar.day_s));
    let b = Believes {
        creed,
        met,
        priest: knows && fed,
        lean_d: life.lean_d,
        leisure: life.leisure,
        lord: life.lord,
        far_lord: life.far_lord,
        beasts: s.round.herd_kcal > 0.0,
        water: s.ground.contains(&Ground::Water),
        month_d,
    };
    let mut c = paf::customs_told(&faith, seed, year_days, &b)?;
    by_the_ground(&mut c.burial, s);
    // What the people there have forgotten is no custom of theirs.
    let stands = |custom| customs::stands(st, site, custom, st.now);
    if !stands(customs::DEATH) {
        (c.mourning_days, c.memorial_after_days) = (0, 0);
        c.mourning_signs.clear();
    }
    if !stands(customs::FAST) {
        c.fast_days = 0;
    }
    if !stands(customs::PRAYER) {
        c.prayer = Default::default();
        c.offering = Default::default();
    }
    if !stands(customs::WEDDING) {
        c.passages.wedding.clear();
    }
    Some(c)
}

/// Of the ways that bring the dead where they go, custom has first the one that asks the least work on the ground of the
/// place in an ordinary season; those it does not allow come last.
fn by_the_ground(ways: &mut [String], s: &SiteState) {
    let ground = we_sim::burial::ground_of(s);
    let over = Over {
        body_m: ground.field_m,
        wood_m: Some(ground.field_m),
    };
    let work = |m: &String| {
        let need = need_over(way_of(m)?, GROWN_KG, &ground, DIGGER, BEARERS, over);
        need.ok().map(|n| n.hours)
    };
    let hours = |m: &String| work(m).unwrap_or(f64::INFINITY);
    ways.sort_by(|a, b| hours(a).total_cmp(&hours(b)));
}

/// How far the body and the fuel are brought.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Over {
    pub body_m: f64,
    /// None = the fuel lies there already.
    pub wood_m: Option<f64>,
}

/// Person-hours to bring so much wood from so far and to lay it, in the loads in which stones are brought.
fn wood_hours(kg: f64, dist_m: f64) -> Option<f64> {
    let d = grave::data();
    let there_and_back = grave::carry(d.load_kg, dist_m, 1)? + grave::carry(0.0, dist_m, 1)?;
    Some((kg / d.load_kg).ceil() * (there_and_back + d.lay_load_s / S_PER_H))
}

/// Work and matter that a way needs on this ground for this body. Err = what lacks: "earth" (none that these hands and
/// this tool can open), "stones", "wood", "water", "open" (no open ground), "hands" (too few to move the body).
pub(crate) fn need_over(
    way: Way,
    kg: f64,
    ground: &GroundNow,
    tool: &str,
    hands: u32,
    over: Over,
) -> Result<RiteNeed, &'static str> {
    let bury = paf::class(BURY);
    let met = bury.and_then(|c| c.variants.get(mode_of(way))?.met.or(Some(c.met)));
    let mut out = RiteNeed {
        hours: 0.0,
        met: met.ok_or("custom")?.value(),
        earth_m3: 0.0,
        stones_kg: 0.0,
        wood_kg: 0.0,
    };
    match way {
        Way::Inhume => {
            if !ground.open {
                return Err("open");
            }
            let hole = grave::grave(kg, tool, ground.frost_m, ground.mud, hands);
            (out.earth_m3, out.hours) = hole.ok_or("earth")?;
        }
        Way::Cairn => {
            if !ground.open {
                return Err("open");
            }
            if !ground.stones {
                return Err("stones");
            }
            // They are picked up all over the open ground around.
            (out.stones_kg, out.hours) = grave::cairn(kg, mean_distance_m(FIELD_M2));
        }
        Way::Cremate => {
            if !ground.wood {
                return Err("wood");
            }
            out.wood_kg = makeup::fire().fuel_kg_per_kg * kg;
            if let Some(m) = over.wood_m {
                out.hours = wood_hours(out.wood_kg, m).ok_or("hands")?;
            }
        }
        Way::Water if !ground.water => return Err("water"),
        Way::Expose if !ground.open => return Err("open"),
        Way::Water | Way::Expose => {}
    }
    out.hours += grave::carry(kg, over.body_m, hands).ok_or("hands")?;
    out.hours += WORDS_H * f64::from(hands);
    Ok(out)
}

/// The customs and the work of burial for the people of the world.
#[derive(Copy, Clone, Debug, Default)]
pub struct Rites;

impl RiteOracle for Rites {
    fn ways(&self, st: &WorldState, or: &WorldOracles, site: SiteId) -> Vec<Way> {
        let customs = customs_at(st, or, site);
        let modes = customs.map(|c| c.burial).unwrap_or_default();
        modes.iter().filter_map(|m| way_of(m)).collect()
    }

    /// The body and the wood come the length of the road to the field of a settlement.
    fn need(
        &self,
        way: Way,
        body: &Lump,
        ground: &GroundNow,
        tool: &str,
        hands: u32,
    ) -> Result<RiteNeed, &'static str> {
        let over = Over {
            body_m: ground.field_m,
            wood_m: Some(ground.field_m),
        };
        need_over(way, body.kg(), ground, tool, hands, over)
    }
}

/// Whether the ground of a place has something, by its kind.
fn has(p: &Place, what: &str) -> bool {
    ElFacts::place_materials(p.kind.key(), None, p.is_indoors()).contains(what)
}

/// Open ground on land: earth under the open sky, no pavement.
fn is_open_ground(p: &Place) -> bool {
    !p.is_indoors() && p.medium != PlaceMedium::Water && has(p, EARTH)
}

impl<S: EventStore> Engine<S> {
    /// The ground of a place as who buries finds it: what the settlement has around it (`burial::ground_now`), and what
    /// lies at the place itself. Frost that nobody knows counts as none here; the act that digs records that gap
    /// (`stage_social`).
    pub(crate) fn ground_now(&self, place: PlaceId, at: Instant) -> GroundNow {
        let mut out = GroundNow {
            frost_m: 0.0,
            mud: false,
            stones: false,
            wood: false,
            water: false,
            open: false,
            field_m: we_sim::homes::FIELD_ROAD_M,
        };
        let found = self
            .graphs
            .iter()
            .find_map(|(site, g)| Some((*site, g.place(place)?)));
        let Some((site, p)) = found else {
            return out;
        };
        let open = is_open_ground(p);
        if let Some(around) = we_sim::burial::ground_now(&self.st, &self.or, site, at) {
            out.stones = around.stones;
            out.wood = around.wood;
            out.field_m = around.field_m;
            if open {
                (out.frost_m, out.mud) = (around.frost_m, around.mud);
            }
        }
        out.open = open;
        out.water = p.medium == PlaceMedium::Water;
        out.stones |= has(p, STONES);
        out.wood |= has(p, BRANCHES) || self.lit_fire_at(Some(place)).is_some();
        out
    }

    /// Where a rite is done that is begun `from` a place of a settlement: that place when the way can be gone there, else
    /// the nearest one. A pyre is where its fire is. None = no such place can be reached.
    pub(crate) fn rite_place(&self, site: SiteId, way: Way, from: PlaceId) -> Option<PlaceId> {
        let near = |accept: &dyn Fn(&Place) -> bool| {
            let g = &self.graphs.get(&site)?.graph;
            we_space::graph::nearest_where(g, from, &Default::default(), accept)
        };
        match way {
            Way::Cremate => Some(from),
            Way::Water => near(&|p| p.medium == PlaceMedium::Water),
            Way::Cairn => {
                near(&|p| is_open_ground(p) && has(p, STONES)).or_else(|| near(&is_open_ground))
            }
            Way::Inhume | Way::Expose => near(&is_open_ground),
        }
    }
}
