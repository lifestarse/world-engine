//! \[NEW\] Clothes are things. What a person wears is chosen out of what he has on him (`wardrobe`), for the air around
//! him (`dress_from`); its warmth, the water it soaks up and the cover of the hands are the sums of its pieces. Nobody has
//! clothing nobody made: who comes into the world gets the clothes of its climate (`outfit`).
//!
//! The rows are data (`data/clothes.json`): clo by ISO 9920, the water a wet piece holds as a share of its mass.
//! // [unverified]
use crate::sky::{clo_for, dress_clo, p_rel_of, CLO_MAX};
use crate::state::{SiteState, WorldState};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use we_body::body::Body;
use we_body::profile::PopulationParams;
use we_checks::cold::Shell;
use we_contracts::body::{BodyEnv, Clothing};
use we_contracts::items::{Item, ItemAt};
use we_contracts::keys::SpecKey;
use we_contracts::scales::{ItemState, PersonSlot};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId};
use we_mind::person::money::Stock;

/// \[NEW\] What decides beside the air how much a body has to put on: what it has against the cold of its own, and how
/// much warmer than a human's its air must be to feel the same.
#[derive(Copy, Clone, Debug)]
pub struct Skin {
    pub shell: Shell,
    pub shift_c: f64,
    /// The heat it makes at rest whatever the air, W/m2.
    pub rest_w_m2: f64,
    /// What a MET of effort adds to it, W/m2.
    pub effort_w_m2: f64,
}

impl Skin {
    pub fn of(b: &Body, env: &BodyEnv) -> Skin {
        Skin {
            shell: b.shell(),
            shift_c: b.profile.pop.shift_at(env.air_c),
            rest_w_m2: b.heat_w_m2(1.0),
            effort_w_m2: b.heat_w_m2(2.0) - b.heat_w_m2(1.0),
        }
    }

    /// The heat it makes at this effort whatever the air, W/m2.
    fn own_w_m2(&self, met: f64) -> f64 {
        self.rest_w_m2 + self.effort_w_m2 * (met - 1.0).max(0.0)
    }
}

/// What a piece of clothing gives.
#[derive(Copy, Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Garment {
    /// Insulation on the whole body.
    pub clo: f64,
    /// Insulation of the hands.
    #[serde(default)]
    pub hand_clo: f64,
    /// Water it holds when soaked, as a share of its dry mass.
    pub soaks: f64,
    /// It warms only who lies under it.
    #[serde(default)]
    pub bed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClothesFile {
    /// What people wear one over the other, from the skin out: the clothes of a new person.
    outfit: Vec<String>,
    rows: BTreeMap<String, Garment>,
}

fn data() -> &'static ClothesFile {
    static DATA: OnceLock<ClothesFile> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../data/clothes.json")).expect("data/clothes.json")
    })
}

/// The row of a thing; None = it is no clothing.
pub fn garment(spec: &str) -> Option<&'static Garment> {
    data().rows.get(spec)
}

/// Whether a thing is bedding: most things that lie in a home are none, and are not looked up among the clothes.
fn is_bedding(spec: &SpecKey) -> bool {
    static ALL: OnceLock<Vec<&str>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        let beds = data().rows.iter().filter(|(_, g)| g.bed);
        beds.map(|(spec, _)| spec.as_str()).collect()
    });
    all.contains(&spec.as_str())
}

/// Colder than the coldest season by its mean is the coldest night, C. // [unverified]
const COLD_NIGHT_C: f64 = 10.0;
/// Who dresses this warmly covers his hands too, clo. // [unverified]
const HANDS_FROM_CLO: f64 = 1.0;
/// Bedding a sleeper can lie under. // [unverified]
const BEDDING_MAX_CLO: f64 = 3.0;

/// Two sets that differ by less than this are the same, kg.
const SAME_SET_KG: f64 = 1e-6;

/// A piece somebody has: the thing, its row and its mass, kg.
pub type Piece = (ItemId, Garment, f64);

/// The clothes a person has on him, the thinnest first, and the bedding he sleeps under.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wardrobe {
    pub pieces: Vec<Piece>,
    /// clo.
    pub bedding: f64,
}

impl Wardrobe {
    /// Every piece of the outfit and a blanket, for a body that stands in no world.
    pub fn whole() -> Wardrobe {
        let mut w = Wardrobe {
            bedding: garment("blanket").map_or(0.0, |g| g.clo),
            ..Wardrobe::default()
        };
        for (n, spec) in data().outfit.iter().enumerate() {
            if let (Some(g), Some(kg)) = (garment(spec), crate::gear::mass_kg(spec)) {
                w.pieces.push((ItemId(n as u64), *g, kg));
            }
        }
        w.sort();
        w
    }

    fn sort(&mut self) {
        self.pieces
            .sort_by(|a, b| a.1.clo.total_cmp(&b.1.clo).then(a.0.cmp(&b.0)));
    }
}

fn piece(it: &Item) -> Option<Piece> {
    let g = garment(it.spec.as_str()).filter(|_| it.state != ItemState::Broken)?;
    Some((it.id, *g, it.mass_kg))
}

/// The wardrobes of these people, in one walk over the things of the world. The blankets of a home are shared by who
/// lives there.
pub fn wardrobes(st: &WorldState, who: &BTreeSet<PersonId>) -> BTreeMap<PersonId, Wardrobe> {
    let mut out: BTreeMap<PersonId, Wardrobe> =
        who.iter().map(|p| (*p, Wardrobe::default())).collect();
    let mut homes: BTreeMap<PlaceId, f64> = BTreeMap::new();
    let home = |p: &PersonId| st.people.get(*p).and_then(|p| p.ext.home);
    homes.extend(who.iter().filter_map(home).map(|h| (h, 0.0)));
    for it in st.items.iter() {
        // Whose it is comes first: most things are of others.
        match &it.at {
            ItemAt::Person { holder, .. } => {
                let w = holder.person().and_then(|h| out.get_mut(&h));
                match w.and_then(|w| Some((w, piece(it)?))) {
                    Some((w, p)) if p.1.bed => w.bedding += p.1.clo,
                    Some((w, p)) => w.pieces.push(p),
                    None => {}
                }
            }
            ItemAt::Place { holder, .. } => {
                if let Some(clo) = homes.get_mut(holder).filter(|_| is_bedding(&it.spec)) {
                    *clo += piece(it).map_or(0.0, |p| p.1.clo);
                }
            }
            _ => {}
        }
    }
    let mut heads: BTreeMap<PlaceId, u32> = BTreeMap::new();
    for p in st.people.living().map(|(_, p)| p).filter(|p| p.core.alive) {
        if let Some(h) = p.ext.home.filter(|h| homes.contains_key(h)) {
            *heads.entry(h).or_default() += 1;
        }
    }
    for (pid, w) in &mut out {
        w.sort();
        if let Some(h) = home(pid) {
            let all = homes.get(&h).copied().unwrap_or(0.0);
            w.bedding += all / f64::from(heads.get(&h).copied().unwrap_or(1).max(1));
        }
        w.bedding = w.bedding.min(BEDDING_MAX_CLO);
    }
    out
}

/// `wardrobes` of one person.
pub fn wardrobe(st: &WorldState, who: PersonId) -> Wardrobe {
    wardrobes(st, &BTreeSet::from([who]))
        .remove(&who)
        .unwrap_or_default()
}

/// The clothing of a body out of the pieces it wears; `open` is the share of their warmth he lets them give. The water
/// in it stays, no more than the new set holds.
fn put_on(c: &mut Clothing, worn: &[Piece], open: f64) {
    let sum = |f: &dyn Fn(&Piece) -> f64| worn.iter().map(f).sum::<f64>();
    c.clo = (sum(&|p| p.1.clo) * open).min(CLO_MAX);
    c.hand_clo = worn.iter().map(|p| p.1.hand_clo).fold(0.0, f64::max);
    c.dry_kg = sum(&|p| p.2);
    c.hold_kg = sum(&|p| p.1.soaks * p.2);
    c.water_kg = c.water_kg.min(c.hold_kg);
    c.worn = !worn.is_empty();
}

/// The clothing out of the things somebody wears now: who dresses by his own hands shuts what he puts on. The set he has
/// on already stays as open as it is.
pub fn wear<'a>(c: &mut Clothing, worn: impl Iterator<Item = &'a Item>) {
    let worn: Vec<Piece> = worn.filter_map(piece).filter(|p| !p.1.bed).collect();
    let kg: f64 = worn.iter().map(|p| p.2).sum();
    if (kg - c.dry_kg).abs() > SAME_SET_KG {
        put_on(c, &worn, 1.0);
    }
}

/// The warmth of clothes a body asks for in an air, clo.
#[derive(Copy, Clone, Debug)]
struct Asks {
    /// With this the heat it makes anyway is enough: it burns no food against the cold.
    want: f64,
    /// With less than this it shivers, for all the heat it can keep up.
    need: f64,
}

fn asks(env: &BodyEnv, met: Option<f64>, skin: &Skin) -> Asks {
    let Some(air) = env.air_c else {
        return Asks {
            want: HANDS_FROM_CLO,
            need: HANDS_FROM_CLO,
        };
    };
    let (air, met) = (air - skin.shift_c, met.unwrap_or(1.0));
    let (wind, p_rel) = (env.wind_m_s.unwrap_or(0.0), p_rel_of(env));
    let need = dress_clo(&skin.shell, air, met, wind, p_rel);
    let own = clo_for(&skin.shell, air, skin.own_w_m2(met), wind, p_rel);
    Asks {
        want: own.max(need),
        need,
    }
}

/// How many of the pieces he puts on for this air, and the warmth he asks of them: the thinnest first, until they are warm
/// enough for the heat he makes anyway, for who has a shirt in his bag does not eat against the cold; mittens only where he
/// would shiver without much.
fn choose(w: &Wardrobe, env: &BodyEnv, met: Option<f64>, skin: &Skin) -> (Vec<Piece>, Asks) {
    let asks = asks(env, met, skin);
    let mut worn = Vec::new();
    let mut clo = 0.0;
    for p in &w.pieces {
        let takes = if p.1.hand_clo > 0.0 {
            asks.need >= HANDS_FROM_CLO
        } else {
            clo < asks.want
        };
        if takes {
            clo += p.1.clo;
            worn.push(*p);
        }
    }
    (worn, asks)
}

/// He dresses for the air around him and his effort out of what he has: the least set that is warm enough, opened as
/// far as it is too warm, else all of it. A sleeper has his bedding over it.
pub fn dress_from(
    c: &mut Clothing,
    w: &Wardrobe,
    env: &BodyEnv,
    met: Option<f64>,
    skin: &Skin,
    asleep: bool,
) {
    let (worn, Asks { want, .. }) = choose(w, env, met, skin);
    let clo: f64 = worn.iter().map(|p| p.1.clo).sum();
    put_on(c, &worn, if clo > want { want / clo } else { 1.0 });
    if asleep && c.clo < want {
        c.clo = (c.clo + w.bedding).min(want);
    }
}

/// The warmth he lacks in this air with all he has not to shiver, clo.
pub fn lacks(w: &Wardrobe, env: &BodyEnv, met: Option<f64>, skin: &Skin, asleep: bool) -> f64 {
    let (worn, Asks { need, .. }) = choose(w, env, met, skin);
    let bedding = if asleep { w.bedding } else { 0.0 };
    (need - worn.iter().map(|p| p.1.clo).sum::<f64>() - bedding).max(0.0)
}

/// Before others see him: the things on him are where his body has them, the pieces he wears worn and the others in his
/// bag, and his clothing is made of them. Not in a scene: there he dresses by his own hands.
pub fn settle_worn(st: &mut WorldState, who: PersonId, env: &BodyEnv) {
    let w = wardrobe(st, who);
    let Some(p) = st.people.get_mut(who) else {
        return;
    };
    let Some(b) = p.body.as_mut().filter(|b| b.vit.alive) else {
        return;
    };
    let skin = Skin::of(b, env);
    let (worn, _) = choose(&w, env, None, &skin);
    let asleep = b.asleep();
    dress_from(&mut b.clothing, &w, env, None, &skin, asleep);
    let on: BTreeSet<ItemId> = worn.iter().map(|p| p.0).collect();
    for (id, ..) in &w.pieces {
        let to = if on.contains(id) {
            PersonSlot::Worn
        } else {
            PersonSlot::Bag
        };
        if let Some(it) = st.items.get_mut(*id) {
            let holds = matches!(
                it.at,
                ItemAt::Person {
                    slot: PersonSlot::Worn | PersonSlot::Bag,
                    ..
                }
            );
            if holds {
                it.at = ItemAt::Person {
                    slot: to,
                    holder: ActorId::Person(who),
                };
            }
        }
    }
}

/// The clothes a person of this site has who comes into the world, less what he has already: from the skin out as many as
/// its coldest nights ask for of a body with this shell, for the little one has less fur and flesh and more skin than the
/// grown; never less than the first two. Where the climate is not known: all of them.
pub fn outfit(
    site: &SiteState,
    body: &PopulationParams,
    shell: &Shell,
    has: &Stock,
) -> Vec<&'static str> {
    let want = site.hazard_site.as_ref().map_or(CLO_MAX, |h| {
        let night = h.t_cold_c - COLD_NIGHT_C;
        dress_clo(shell, night - body.shift_at(Some(night)), 1.0, 0.0, 1.0)
    });
    let owns = |spec: &str| {
        has.0
            .iter()
            .any(|(g, n)| *n > 0 && crate::gear::alias(g.as_str()) == spec)
    };
    let mut clo = 0.0;
    let mut out = Vec::new();
    for (n, spec) in data().outfit.iter().enumerate() {
        if n >= 2 && clo >= want {
            break;
        }
        clo += garment(spec).map_or(0.0, |g| g.clo);
        if !owns(spec) {
            out.push(spec.as_str());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracles::WorldOracles;
    use crate::state::PersonInit;
    use we_contracts::scales::{ItemKind, ItemSize, PlaceSlot};
    use we_core::id::{CellId, SiteId, WorldSeed};
    use we_core::time::Instant;

    /// Who lives in a home shares the whole blankets that lie there; what somebody has on him is his alone, and clothes that lie
    /// in the home warm no sleeper.
    #[test]
    fn a_home_shares_its_blankets() {
        let or = WorldOracles::bare();
        let now = Instant::at_minute(10_000);
        let site = SiteId {
            cell: CellId(7),
            nth: 0,
        };
        let mut st = WorldState::new(WorldSeed(8), now);
        st.add_site(SiteState::new(site, 45.0, 10.0, now, 1440));
        let [home, other] = [1, 2].map(PlaceId);
        let who = [("a", home), ("b", home), ("c", other)].map(|(name, lives)| {
            let p = st
                .add_person(&or, PersonInit::new(name, site))
                .expect("person")
                .0;
            st.people.get_mut(p).expect("person").ext.home = Some(lives);
            p
        });
        let all: Vec<_> = st.items.iter().map(|it| it.id).collect();
        for id in all {
            st.items.remove(id);
        }
        let lies = |holder| ItemAt::Place {
            slot: PlaceSlot::Place,
            holder,
            pos: None,
        };
        let mut make = |spec: &str, at: ItemAt| {
            let (kind, spec) = (ItemKind::Misc, SpecKey::new(spec).expect("spec"));
            (st.items).create(&mut st.ids, kind, spec, 1.0, ItemSize::Small, at, None)
        };
        make("blanket", lies(home));
        make(&data().outfit[0], lies(home));
        let torn = make("blanket", lies(home));
        make(
            "blanket",
            ItemAt::Person {
                slot: PersonSlot::Bag,
                holder: ActorId::Person(who[1]),
            },
        );
        st.items.get_mut(torn).expect("the torn one").state = ItemState::Broken;
        let one = garment("blanket").expect("a row").clo;
        let found = wardrobes(&st, &who.into_iter().collect());
        let bedding = who.map(|p| found[&p].bedding);
        assert_eq!(bedding, [one / 2.0, one * 1.5, 0.0]);
        assert!(found.values().all(|w| w.pieces.is_empty()));
        assert_eq!(wardrobe(&st, who[0]), found[&who[0]]);
    }
}
