//! \[NEW\] The houses as matter. The timber, straw, earth and stone of a home come out of the country around it (`woods`,
//! `WorldState::dug`), and what rots, burns or falls down goes back to the ground of the yard. Whoever lives there puts
//! new matter in the place of what went, with the hours of his hands; a damaged house takes it with the work of the
//! builders (`wide::repair`), and without it that work waits. A house that nobody mends falls.
use crate::state::WorldState;
use crate::woods;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::lump::{Grain, Lump, Sink, Stuff};
use we_core::id::{PlaceId, SiteId};
use we_core::time::{Instant, JULIAN_YEAR_S};
use we_environ::built::{house_matter, HousePart};
use we_environ::dwelling::Build;

/// The spec whose make-up the cut stalks have.
const STRAW: &str = "straw";
/// A house stands no more when less than this share of one of its matters is left \[A\].
const FALLS: f64 = 0.5;
/// Hours of a day of a builder \[A\].
const DAY_H: f64 = 8.0;

/// One matter of a house: so much of it makes the house whole, and this is there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub whole_kg: f64,
    /// Share that goes in a year of the Earth.
    pub rots_y: f64,
    /// \[NEW\] Heat of the kiln in a kg of it, MJ.
    #[serde(default)]
    pub heat_mj_kg: f64,
    pub stuff: Stuff,
}

/// A home as matter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fabric {
    pub site: SiteId,
    pub parts: BTreeMap<HousePart, Part>,
    /// Up to when its rot is told.
    pub at: Instant,
}

/// Earth and stone that were dug around a settlement since the ground was last told, kg.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Dug {
    pub earth_kg: f64,
    pub rock_kg: f64,
}

fn add(to: &mut Stuff, stuff: Stuff) {
    for (kind, g) in stuff {
        *to.entry(kind).or_default() += g;
    }
}

fn kg_of(stuff: &Stuff) -> f64 {
    stuff.values().copied().sum::<Grain>().kg()
}

/// This share of every substance is taken out.
fn part_of(stuff: &mut Stuff, share: f64) -> Stuff {
    let out: Stuff = (stuff.iter_mut())
        .map(|(kind, g)| {
            let part = g.part(share);
            *g -= part;
            (kind.clone(), part)
        })
        .filter(|(_, g)| *g != Grain::ZERO)
        .collect();
    stuff.retain(|_, g| *g != Grain::ZERO);
    out
}

impl Part {
    fn kg(&self) -> f64 {
        kg_of(&self.stuff)
    }
    fn lack(&self, sound: f64) -> f64 {
        (self.whole_kg * sound - self.kg()).max(0.0)
    }
}

/// The share of a house that stands when so much repair work is open, hundredths of a person-day.
fn sound(left: i64) -> f64 {
    let all = crate::wide::REPAIR_WORK[4] as f64;
    (1.0 - left as f64 / all).clamp(0.0, 1.0)
}

/// Matter for a house out of the country around the site: at most so many kg, as much as there is and as it has fuel for:
/// a kg takes `heat` MJ in the kiln. `paid`: what comes from afar is paid now, not when the house was built.
fn win(
    st: &mut WorldState,
    site: SiteId,
    part: HousePart,
    kg: f64,
    heat: f64,
    paid: bool,
    at: Instant,
) -> Stuff {
    let kg = kg * crate::raw::fire(st, site, heat * kg, at);
    let earth = |st: &mut WorldState, kind: &str| {
        let Some(g) = Grain::from_kg(kg).filter(|g| *g > Grain::ZERO) else {
            return Stuff::new();
        };
        let stuff = Stuff::from([(kind.to_string(), g)]);
        st.matter_out.came(Sink::Ground, &stuff);
        stuff
    };
    let lump = match part {
        HousePart::Wood => {
            let got = woods::fell_trunks(st, site, kg);
            // What does not stand here is bought where it stands.
            let got = got + crate::trade::timber(st, site, kg - got, paid);
            return crate::home_goods::grown_wood(st, got, at).map_or_else(Stuff::new, |l| l.stuff);
        }
        HousePart::Straw => {
            let got = woods::mow(st, site, kg);
            Lump::of_spec(STRAW, got, None, at)
        }
        HousePart::Earth | HousePart::Rock => {
            let stuff = earth(
                st,
                if part == HousePart::Rock {
                    "rock"
                } else {
                    "soil"
                },
            );
            let kg = kg_of(&stuff);
            let (earth_kg, rock_kg) = match part {
                HousePart::Rock => (0.0, kg),
                _ => (kg, 0.0),
            };
            crate::raw::dig(st, site, earth_kg, rock_kg);
            return stuff;
        }
    };
    let Some(lump) = lump else {
        return Stuff::new();
    };
    st.matter_out.came(Sink::Grown, &lump.stuff);
    lump.stuff
}

/// A home that comes into sight was built before, out of the same country: it takes its matter there once. Where the
/// country has too little of one, it was built with less \[A\]; the kg that lacked are given back.
pub fn raise(
    st: &mut WorldState,
    site: SiteId,
    home: PlaceId,
    b: &Build,
    at: Instant,
) -> BTreeMap<HousePart, f64> {
    let mut lacked = BTreeMap::new();
    if st.fabrics.contains_key(&home) || crate::hazards::place_ruined(st, site, home) {
        return lacked;
    }
    let mut parts = BTreeMap::new();
    for (part, row) in house_matter(b) {
        let stuff = win(st, site, part, row.kg, row.heat_mj_kg, false, at);
        let got = kg_of(&stuff);
        let short = row.kg - got;
        let whole_kg = if short > 1e-3 * row.kg {
            lacked.insert(part, short);
            got
        } else {
            row.kg
        };
        let rots_y = row.rots_y;
        parts.insert(
            part,
            Part {
                whole_kg,
                rots_y,
                heat_mj_kg: row.heat_mj_kg,
                stuff,
            },
        );
    }
    st.fabrics.insert(home, Fabric { site, parts, at });
    lacked
}

/// What rotted, washed off and crumbled since the last call lies in the yard, as much every day.
pub fn rot(st: &mut WorldState, home: PlaceId, at: Instant) {
    let Some(f) = st.fabrics.get_mut(&home).filter(|f| at > f.at) else {
        return;
    };
    let years = at.since(f.at).as_seconds_f64() / JULIAN_YEAR_S;
    let (since, site) = (std::mem::replace(&mut f.at, at), f.site);
    let mut fell = Stuff::new();
    for p in f.parts.values_mut() {
        add(
            &mut fell,
            part_of(&mut p.stuff, 1.0 - we_core::math::exp(-p.rots_y * years)),
        );
    }
    let yard = st.yard(site);
    st.to_ground_since(Some(yard), &fell, since);
}

/// The matter of a house comes up to `to` of the whole, at most this `share` of what lacks of each. Gives the largest
/// share of the whole that was put in.
fn put_in(st: &mut WorldState, home: PlaceId, to: f64, share: f64, at: Instant) -> f64 {
    let Some(f) = st.fabrics.get(&home) else {
        return 0.0;
    };
    let site = f.site;
    let lack: Vec<(HousePart, f64, f64, f64)> = (f.parts.iter())
        .map(|(k, p)| {
            let kg = p.lack(to) * share.clamp(0.0, 1.0);
            (*k, kg, p.whole_kg, p.heat_mj_kg)
        })
        .filter(|(_, kg, _, _)| *kg > 0.0)
        .collect();
    let mut most = 0.0f64;
    for (part, kg, whole, heat) in lack {
        let stuff = win(st, site, part, kg, heat, true, at);
        most = most.max(kg_of(&stuff) / whole);
        if let Some(p) = (st.fabrics.get_mut(&home)).and_then(|f| f.parts.get_mut(&part)) {
            add(&mut p.stuff, stuff);
        }
    }
    most
}

/// Those who live there mend what rotted, as far as `hours` of their hands and the country go. Gives the hours it took. A
/// whole house is the work of `wide::REPAIR_WORK`. A damaged one waits for the builders.
pub fn mend(st: &mut WorldState, home: PlaceId, hours: f64, at: Instant) -> f64 {
    let Some(f) = st.fabrics.get(&home).filter(|_| hours > 0.0) else {
        return 0.0;
    };
    let repairs = st.sites.get(f.site).map(|s| &s.wide.repair);
    if repairs.is_some_and(|r| r.contains_key(&home)) {
        return 0.0;
    }
    let lack = (f.parts.values().filter(|p| p.whole_kg > 0.0))
        .map(|p| p.lack(1.0) / p.whole_kg)
        .fold(0.0, f64::max);
    let all_h = crate::wide::REPAIR_WORK[4] as f64 / 100.0 * DAY_H;
    let need_h = lack * all_h;
    if need_h <= 0.0 {
        return 0.0;
    }
    put_in(st, home, 1.0, hours / need_h, at) * all_h
}

/// A hazard broke as much of a house as the repair has work `left`: that falls into the yard, or burns there to ash.
pub fn broken(st: &mut WorldState, home: PlaceId, left: i64, burnt: bool) {
    let Some(f) = st.fabrics.get_mut(&home) else {
        return;
    };
    let (mut fell, mut fire) = (Stuff::new(), Stuff::new());
    for (part, p) in &mut f.parts {
        let (has, keep) = (p.kg(), p.whole_kg * sound(left));
        if has <= keep {
            continue;
        }
        let gone = part_of(&mut p.stuff, 1.0 - keep / has);
        let burns = burnt && matches!(part, HousePart::Wood | HousePart::Straw);
        add(if burns { &mut fire } else { &mut fell }, gone);
    }
    let site = f.site;
    let yard = Some(st.yard(site));
    crate::home_goods::to_ash(st, yard, &fire);
    st.to_ground(yard, &fell);
}

/// Nobody lives there and nobody will mend it: all that is left of it lies in the yard. Who builds there again pays anew.
pub fn fall_in(st: &mut WorldState, home: PlaceId) {
    let Some(f) = st.fabrics.remove(&home) else {
        return;
    };
    let mut fell = Stuff::new();
    for p in f.parts.into_values() {
        add(&mut fell, p.stuff);
    }
    let yard = st.yard(f.site);
    st.to_ground(Some(yard), &fell);
}

/// So much of the work of a day the builders can do at a house with the matter the country has for it.
pub(crate) fn can_build(st: &WorldState, home: PlaceId, left: i64, work: i64) -> i64 {
    let Some(f) = st.fabrics.get(&home) else {
        return work;
    };
    let to = sound(left - work);
    let share = |part: HousePart, has: Option<f64>| {
        let lack = f.parts.get(&part).map_or(0.0, |p| p.lack(to));
        has.filter(|kg| *kg < lack).map_or(1.0, |kg| kg / lack)
    };
    let mj: f64 = (f.parts.values()).map(|p| p.lack(to) * p.heat_mj_kg).sum();
    let trunks = woods::trunks_kg(st, f.site).map(|kg| kg + crate::trade::timber_kg(st, f.site));
    let least = share(HousePart::Wood, trunks)
        .min(share(HousePart::Straw, woods::straw_kg(st, f.site)))
        .min(crate::raw::heat_there(st, f.site, mj));
    (work as f64 * least) as i64
}

/// The builders have worked until so much is `left`: the matter of that work is in the house.
pub fn build_in(st: &mut WorldState, home: PlaceId, left: i64, at: Instant) {
    put_in(st, home, sound(left), 1.0, at);
}

/// The homes of a site that hold together no more.
pub(crate) fn falling(st: &WorldState, site: SiteId) -> Vec<PlaceId> {
    let repair = st.sites.get(site).map(|s| &s.wide.repair);
    let weak =
        |f: &Fabric| (f.parts.values()).any(|p| p.whole_kg > 0.0 && p.kg() < FALLS * p.whole_kg);
    (st.fabrics.iter())
        .filter(|(home, f)| {
            f.site == site && weak(f) && !repair.is_some_and(|r| r.contains_key(home))
        })
        .map(|(home, _)| *home)
        .collect()
}

/// The homes of a site that are known as matter.
pub(crate) fn homes_of(st: &WorldState, site: SiteId) -> Vec<PlaceId> {
    let ours = st.fabrics.iter().filter(|(_, f)| f.site == site);
    ours.map(|(home, _)| *home).collect()
}

impl WorldState {
    /// The facade takes the earth and the stone that were dug out of the ground.
    pub fn take_dug(&mut self) -> BTreeMap<SiteId, Dug> {
        std::mem::take(&mut self.dug)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::SiteState;
    use crate::tests::site_a;
    use crate::woods::Woods;
    use we_core::id::WorldSeed;
    use we_core::time::Span;

    fn all_kg(st: &WorldState) -> f64 {
        let parts = st.fabrics.values().flat_map(|f| f.parts.values());
        parts.map(Part::kg).sum::<f64>() + st.matter_out.kg()
    }

    #[test]
    fn a_house_takes_from_the_country_what_it_gives_back_to_the_yard() {
        let (site, now) = (site_a(), Instant::at_minute(0));
        let mut st = WorldState::new(WorldSeed(1), now);
        st.add_site(SiteState::new(site, 0.0, 0.0, now, 1440));
        let woods = Woods {
            kg: 1.0e6,
            full_kg: 1.0e6,
            stand_kg: 1.0e6,
            straw_kg: 1.0e6,
            ..Woods::none(now)
        };
        crate::woods::stands(&mut st, site, woods);
        let home = PlaceId(5);
        let b = we_environ::dwelling::build_dwelling(
            we_environ::dwelling::HousingClass::House,
            we_contracts::genesis::TechTier::Medieval,
            &Default::default(),
            5,
            None,
            1.7,
        );
        assert!(raise(&mut st, site, home, &b, now).is_empty());
        let whole: f64 = st.fabrics[&home].parts.values().map(Part::kg).sum();
        assert!(whole > 1000.0 && all_kg(&st).abs() < 1e-6, "{whole}");
        // Ten years nobody mends it; then a fire takes the half of it, and the builders bring it back.
        let later = now.saturating_add(Span::std_days(3650));
        st.now = later;
        rot(&mut st, home, later);
        assert!(mend(&mut st, home, 1.0e9, later) > 0.0);
        broken(&mut st, home, crate::wide::REPAIR_WORK[3], true);
        let left: f64 = st.fabrics[&home].parts.values().map(Part::kg).sum();
        assert!((left / whole - 0.5).abs() < 1e-6, "{left} of {whole}");
        build_in(&mut st, home, 0, later);
        let again: f64 = st.fabrics[&home].parts.values().map(Part::kg).sum();
        assert!((again / whole - 1.0).abs() < 1e-6);
        assert!(all_kg(&st).abs() < 1e-6, "{}", all_kg(&st));
        assert!(st.laid.contains_key(&st.yard(site)));
    }
}
