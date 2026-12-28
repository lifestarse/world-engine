//! Wide hazards (w1 3.28): household fires per dwelling and day, damage, displacement, items
//! lost in damaged homes, eyewitness rumour. One keyed roll per (site, day, address), so the
//! result does not depend on how time is split. House fires kill residents who are inside the burning
//! home and frighten those who get out of it (fixes w1 7.16; DECISIONS 63, spec-mind-perc:F4); the home
//! and the goods in it are lost for all who live there.
use crate::det::{stream, D_WIDE};
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::hazards::{home_on, no_place_gaps, site_places, stand_of, was_lived, SitePlace, Stand};
use crate::homes;
use crate::life::apply_deaths;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::effect::{Effect, Party};
use we_contracts::space::{Address, PlaceGraph};
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::time::{Instant, LocalDay, Span};

/// Damage level of a house fire (w1 3.28).
pub const HOUSE_FIRE_LEVEL: u8 = 4;
/// Remembered rumour keys (w1 3.28: last 512).
pub const KEEP_TOLD: usize = 512;
/// Hours of cooking over a flame per 24 h, as people eat by the clock of their body \[unverified\]; a longer or
/// shorter local day has its share (`cook_h`).
pub const COOK_H: f64 = 2.0;
/// Chance that a resident who is inside the burning home dies in the fire \[NEW\] \[unverified\].
pub const FIRE_DEATH_P: f64 = 0.03;

/// A person whose home was lost (w1 3.18.1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Displaced {
    pub day: LocalDay,
    pub cause: String,
    pub from: Address,
    /// \[NEW\] The home place that was lost (`ext.home` at that moment). `ext.home` keeps naming it
    /// until the place graph is rebuilt or the next home is lost too (`hazards::home_on`). None = the
    /// person had no home place.
    pub home: Option<PlaceId>,
}

/// Damage of one address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Damage {
    pub level: u8,
    pub day: LocalDay,
    pub cause: String,
}

/// Wide-hazard state of a site.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WideState {
    /// Damage by address (`Address` Display form): household fires, and homes a local hazard brought
    /// down. Rows at `DISPLACE_LEVEL` or above are ruins nobody is housed in (`homes::plan`).
    pub damage: BTreeMap<String, Damage>,
    pub told: Vec<String>,
}

/// Hours of cooking over a flame in a local day of `day_min` minutes.
fn cook_h(day_min: u32) -> f64 {
    COOK_H * f64::from(day_min) / we_core::time::STD_DAY_MINUTES as f64
}

/// Daily house-fire probability of one dwelling from the hourly temperatures and darkness of the
/// day (we-hazards `human_fire`); None when weather or sky is unknown (a gap, never a guess).
pub fn fire_p_day(st: &WorldState, or: &WorldOracles, site: SiteId, day_start: Instant) -> Option<f64> {
    let (tech, day_min) = st.sites.get(site).map(|s| (s.tech, s.day_min))?;
    let (temps, sun) = crate::sky::day_profile(st, or, site, day_start)?;
    let dark = we_hazards::local::human_fire::dark_awake_hours(&sun);
    Some(we_hazards::local::human_fire::house_fire_p_day(tech, &temps, dark, cook_h(day_min)))
}

/// Eyewitness knowledge for everybody at the site (w1 3.28 `rumor`): each fact told once. A fact
/// key the ledger cannot hold, an unknown site and a resident who could not learn the fact are
/// `sim.wide.rumor` gaps; a refused key is not remembered as told.
pub fn rumor(st: &mut WorldState, site: SiteId, kind: &str, day: LocalDay, importance: f64, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let key = format!("hazard.{kind}.d{}", day.0);
    let fact = match we_contracts::keys::FactId::new(key.clone()) {
        Ok(f) => f,
        Err(e) => {
            out.extend(st.gap("sim.wide.rumor", format!("{site:?}:{kind}:{e}")));
            return out;
        }
    };
    let Some(s) = st.sites.get_mut(site) else {
        out.extend(st.gap("sim.wide.rumor", format!("{site:?}:{kind}:unknown site")));
        return out;
    };
    if s.wide.told.contains(&key) {
        return out;
    }
    s.wide.told.push(key);
    let extra = s.wide.told.len().saturating_sub(KEEP_TOLD);
    if extra > 0 {
        s.wide.told.drain(0..extra);
    }
    for pid in st.residents(site) {
        let l = we_perception::knowledge::Learn { conf: 0.9, imp: importance, ..we_perception::knowledge::Learn::new(fact.clone(), we_perception::knowledge::Value::text(kind), at) };
        if let Err(e) = st.knowledge.learn(ActorId::Person(pid), l) {
            out.extend(st.gap("sim.wide.rumor", format!("{pid:?}:{kind}:{e}")));
        }
    }
    out
}

/// Whether a resident is inside his home of the day `day` at `when` (`stand_of`): in an indoor place of it (the
/// yard is outside). Who is held by a scene does not count, the scene knows where he is. None = he is in no known
/// place of the site.
fn is_inside_home(st: &WorldState, graph: Option<&PlaceGraph>, places: &[SitePlace], pid: PersonId, day: LocalDay, when: Option<Instant>) -> Option<bool> {
    let Some(p) = st.people.get(pid) else { return Some(false) };
    if p.scene_held.is_some() {
        return Some(false);
    }
    match stand_of(st, graph, places, pid, day, when) {
        Stand::In(spot) => Some(spot.indoor && spot.home.is_some() && spot.home == home_on(st.seed, p, day)),
        Stand::Road | Stand::Away => Some(false),
        Stand::Unknown => None,
    }
}

/// House fires of one local day at a site with a known per-dwelling probability (w1 3.28). Everybody who
/// lives at a burnt address loses the home and the goods in it; only who is inside at the minute the fire
/// breaks out may die, and is frightened if he gets out. That minute is drawn for each fire (s10 3.9:
/// `floor(u * day_min)` of the local day that ends at `at`, DECISIONS 65). A resident in no known place is a gap
/// (`hazards::no_place_gaps`), not a death roll.
pub fn house_fires(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, p_day: f64) -> Vec<SimEvent> {
    let lived = was_lived(st, site, at);
    house_fires_as(st, or, site, day, at, p_day, lived)
}

/// `house_fires` for a caller that knows whether the people of the site were stepped through the day (`lived`).
pub(crate) fn house_fires_as(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, p_day: f64, lived: bool) -> Vec<SimEvent> {
    let mut out = Vec::new();
    if !(p_day > 0.0) {
        return out;
    }
    let mut addrs: Vec<Address> = st.people.iter().filter(|(_, p)| p.core.alive && p.core.site == site).filter_map(|(_, p)| p.ext.address).collect();
    addrs.sort();
    addrs.dedup();
    let seed = st.seed;
    let s = stream(seed, D_WIDE).sub("house_fire").sub(site).sub(day);
    let burnt: Vec<Address> = addrs.into_iter().filter(|a| s.unit(a.to_string().as_str()) < p_day).collect();
    if burnt.is_empty() {
        return out;
    }
    let Some(day_min) = st.sites.get(site).map(|x| i64::from(x.day_min)) else { return out };
    let graph = or.place_graph(site);
    let places = site_places(st, graph, site, day);
    let mut unplaced: BTreeSet<PersonId> = BTreeSet::new();
    let mut fear: Vec<(PersonId, f64)> = Vec::new();
    for a in burnt {
        let key = a.to_string();
        let minute = (s.sub("minute").unit(key.as_str()) * day_min as f64).floor() as i64;
        let broke_out = at.saturating_add(Span::minutes(minute - day_min));
        if let Some(x) = st.sites.get_mut(site) {
            x.wide.damage.insert(key.clone(), Damage { level: HOUSE_FIRE_LEVEL, day, cause: "house_fire".to_string() });
        }
        out.push(SimEvent::HomeDamaged { site, address: key.clone(), level: HOUSE_FIRE_LEVEL, cause: "house_fire".to_string() });
        let residents = homes::residents_of(st, site, &a);
        let mut deaths: Vec<(PersonId, String)> = Vec::new();
        for pid in residents {
            // Items lying in the burnt home are gone: the household stock of consumables (w1 3.28 gear).
            let lost: Vec<(we_contracts::keys::GoodId, u32)> = st.people.get(pid).map(|p| p.econ.stock.0.iter().filter(|(g, n)| **n > 0 && crate::gear::spec(g.as_str()).is_none()).map(|(g, n)| (g.clone(), *n)).collect()).unwrap_or_default();
            if !lost.is_empty() {
                let fx: Vec<Effect> = lost.iter().map(|(g, n)| Effect::Thing { from: Party::Person(pid), to: Party::World, good: g.clone(), count: *n as i32 }).collect();
                match apply_effects(st, or, &fx, None, at) {
                    Ok(_) => out.push(SimEvent::ItemsLost { who: pid, goods: lost.iter().map(|(g, _)| g.as_str().to_string()).collect(), cause: "house_fire".to_string() }),
                    Err(e) => out.extend(st.gap("sim.wide.items", e)),
                }
            }
            match is_inside_home(st, graph, &places, pid, day, lived.then_some(broke_out)) {
                Some(true) if s.sub("death").unit(pid) < FIRE_DEATH_P => deaths.push((pid, "house_fire".to_string())),
                Some(true) => fear.push((pid, 100.0 * FIRE_DEATH_P)),
                Some(false) => {}
                None => {
                    unplaced.insert(pid);
                }
            }
            if let Some(p) = st.people.get_mut(pid) {
                // the home of this day: `ext.home` can still name one lost before the graph was rebuilt
                let home = home_on(seed, p, day);
                p.ext.home = home;
                p.ext.displaced = Some(Displaced { day, cause: "house_fire".to_string(), from: a, home });
            }
            out.push(SimEvent::Displaced { who: pid, cause: "house_fire".to_string() });
        }
        out.extend(apply_deaths(st, &deaths, at));
    }
    out.extend(no_place_gaps(st, site, unplaced));
    out.extend(rumor(st, site, "house_fire", day, 0.6, at));
    out.extend(homes::assign(st));
    // after the new addresses: they decide where the frightened can run
    out.extend(crate::hazards::frighten(st, or, at, "house_fire", fear));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hazards::NO_PLACE_GAP;
    use crate::oracles::GraphRoads;
    use crate::tests::{oracles, site_a, spot, world};
    use std::sync::Arc;
    use we_contracts::keys::{FactId, GoodId};
    use we_contracts::scales::{Light, PlaceKind};
    use we_contracts::space::Place;
    use we_core::id::{SceneId, WorldSeed};

    fn rumor_gaps(ev: &[SimEvent]) -> Vec<&str> {
        ev.iter()
            .filter_map(|e| match e {
                SimEvent::Gap { code } if code.starts_with("sim.wide.rumor:") => Some(code.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_resident_who_cannot_learn_the_rumour_is_a_gap_and_the_others_still_learn_it() {
        let or = oracles(false);
        let (mut st, ids) = world(43, &or);
        let at = st.now.saturating_add(Span::minutes(1));
        let day = LocalDay(3);
        // The ledger refuses to write into a suspended mind.
        st.knowledge.suspend(ActorId::Person(ids[0]), st.now).expect("suspend");
        let ev = rumor(&mut st, site_a(), "wildfire", day, 0.6, at);
        let gaps = rumor_gaps(&ev);
        assert_eq!(gaps.len(), 1, "{ev:?}");
        assert!(gaps[0].contains(&format!("{:?}", ids[0])), "{gaps:?}");
        let fact = FactId::new("hazard.wildfire.d3").expect("fact");
        let here = st.residents(site_a());
        assert!(here.len() > 1);
        for pid in here {
            assert_eq!(st.knowledge.belief(ActorId::Person(pid), &fact, at).is_some(), pid != ids[0], "{pid:?}");
        }
        // told once: the second telling of the same day is silent
        assert!(rumor(&mut st, site_a(), "wildfire", day, 0.6, at).is_empty());
    }

    #[test]
    fn a_rumour_with_a_bad_fact_key_is_a_gap_and_is_not_remembered_as_told() {
        let or = oracles(false);
        let (mut st, _) = world(43, &or);
        let at = st.now;
        let ev = rumor(&mut st, site_a(), "Bad Kind", LocalDay(3), 0.6, at);
        assert_eq!(rumor_gaps(&ev).len(), 1, "{ev:?}");
        assert!(st.site(site_a()).expect("a").wide.told.is_empty());
    }

    /// Review pass 3: household fires on two days without a rebuilt place graph in between. The second
    /// record names the home the people had moved to, not the first ruin that `ext.home` still named.
    #[test]
    fn a_second_household_fire_names_the_second_home_without_a_rebuilt_graph() {
        let or = oracles(false);
        let mut twice = 0;
        for seed in 40..50 {
            let (mut st, _) = world(seed, &or);
            let place_of = |a: &Address| crate::hazards::home_place_id(we_core::id::WorldSeed(seed), site_a(), &a.to_string());
            for pid in st.residents(site_a()) {
                let ext = &mut st.people.get_mut(pid).expect("p").ext;
                ext.home = ext.address.as_ref().map(place_of);
            }
            let at = st.now;
            house_fires(&mut st, &or, site_a(), LocalDay(3), at, 1.0);
            let second: Vec<(PersonId, Address)> = st.residents(site_a()).into_iter().map(|p| (p, st.people.get(p).and_then(|p| p.ext.address).expect("address"))).collect();
            house_fires(&mut st, &or, site_a(), LocalDay(4), at, 1.0);
            for (pid, a) in second {
                let p = st.people.get(pid).expect("p");
                if !p.core.alive {
                    continue;
                }
                twice += 1;
                let d = p.ext.displaced.as_ref().expect("displaced");
                assert_eq!((&d.from, d.home, p.ext.home), (&a, Some(place_of(&a)), Some(place_of(&a))), "seed {seed}: {pid:?}");
            }
        }
        assert!(twice > 0, "somebody lives through both fires");
    }

    #[test]
    fn house_fires_report_the_witnesses_who_could_not_learn_of_the_fire() {
        let or = oracles(false);
        let (mut st, _) = world(43, &or);
        let at = st.now.saturating_add(Span::minutes(1));
        for pid in st.residents(site_a()) {
            st.knowledge.suspend(ActorId::Person(pid), st.now).expect("suspend");
        }
        let ev = house_fires(&mut st, &or, site_a(), LocalDay(3), at, 1.0);
        let survivors = st.residents(site_a());
        assert!(!survivors.is_empty());
        assert_eq!(rumor_gaps(&ev).len(), survivors.len(), "{ev:?}");
    }

    #[test]
    fn cooking_goes_by_the_length_of_the_local_day() {
        assert_eq!([1440, 2880, 360].map(cook_h), [COOK_H, 2.0 * COOK_H, COOK_H / 4.0]);
    }

    const HOUSE: PlaceId = PlaceId(301);
    const ROOM: PlaceId = PlaceId(302);
    const YARD: PlaceId = PlaceId(303);
    const NEXT: PlaceId = PlaceId(304);
    const WORKSHOP: PlaceId = PlaceId(305);

    /// Where a resident is when the fire breaks out.
    #[derive(Copy, Clone, Debug, PartialEq)]
    enum At {
        Place(PlaceId),
        /// On the way from the house to the workshop, since days before the fire.
        Road,
        /// In the room, held by a scene.
        Held,
        /// No row in the whereabouts registry.
        NoRow,
    }

    const STANDS: [At; 9] = [At::Place(HOUSE), At::Place(ROOM), At::Place(NEXT), At::Place(YARD), At::Place(WORKSHOP), At::Road, At::Held, At::NoRow, At::Place(PlaceId(999))];

    /// Two homes (one with a room and a yard) and a workshop.
    fn fire_oracles() -> WorldOracles {
        let places = vec![
            spot(HOUSE, PlaceKind::Hall, Light::Indoor),
            Place { parent: Some(HOUSE), ..spot(ROOM, PlaceKind::Room, Light::Indoor) },
            Place { parent: Some(HOUSE), ..spot(YARD, PlaceKind::Yard, Light::Outdoor) },
            spot(NEXT, PlaceKind::Hall, Light::Indoor),
            spot(WORKSHOP, PlaceKind::Work, Light::Indoor),
        ];
        let graph = PlaceGraph { seed: WorldSeed(1), settlement: site_a(), places, links: Vec::new(), doors: Vec::new(), home: None, work: None };
        let mut or = WorldOracles::bare();
        or.roads = Some(Arc::new(GraphRoads { graphs: [(site_a(), graph)].into_iter().collect(), opts: Default::default() }));
        or
    }

    fn stand(st: &mut WorldState, pid: PersonId, at: At) {
        let (who, now) = (ActorId::Person(pid), st.now);
        let place = match at {
            At::Place(p) => p,
            At::Road => HOUSE,
            At::Held => ROOM,
            At::NoRow => return,
        };
        st.whereabouts.place(who, place, None, None).expect("placed");
        if at == At::Road {
            let set_out = now.saturating_add(Span::std_days(-3));
            st.whereabouts.start_move(who, WORKSHOP, set_out, Some(10_000.0), we_space::transport::TransportMode::Walk).expect("on the road");
        }
        if at == At::Held {
            st.people.get_mut(pid).expect("held").scene_held = Some(SceneId(1));
        }
    }

    /// stubs:S12: a house fire kills only who is inside his own burning home; who is in the yard, at work, in
    /// another house, on the road, held by a scene or in no known place loses the home and goods alone, and
    /// is not frightened by it.
    #[test]
    fn s12_a_house_fire_kills_only_who_is_inside_the_home() {
        let or = fire_oracles();
        let bread = GoodId::new("groceries").expect("good");
        let (mut died, mut scared) = (0, 0);
        for seed in 0..400u64 {
            let (mut st, _) = world(seed, &or);
            let ids = st.residents(site_a());
            assert_eq!(ids.len(), 5);
            let mut inside = Vec::new();
            let mut lost = false;
            // Four live in the house, the last one next door.
            for (i, pid) in ids.iter().enumerate() {
                let (home, house) = if i < 4 { (HOUSE, 1) } else { (NEXT, 2) };
                let p = st.people.get_mut(*pid).expect("p");
                p.ext.home = Some(home);
                p.ext.address = Some(Address { street: 1, house, flat: None });
                p.econ.stock.0.insert(bread.clone(), 2);
                let at = STANDS[(seed as usize + i) % STANDS.len()];
                stand(&mut st, *pid, at);
                if at == At::Place(home) || (home == HOUSE && at == At::Place(ROOM)) {
                    inside.push(*pid);
                }
                lost |= matches!(at, At::NoRow | At::Place(PlaceId(999)));
            }
            // The day ends ahead of the clock: its people were stepped through it.
            let at = st.now.saturating_add(Span::minutes(1));
            let ev = house_fires(&mut st, &or, site_a(), LocalDay(3), at, 1.0);
            assert_eq!(ev.iter().filter(|e| matches!(e, SimEvent::HomeDamaged { .. })).count(), 2, "{ev:?}");
            for e in &ev {
                if let SimEvent::PersonDied { who, cause, .. } = e {
                    assert_eq!(cause, "house_fire");
                    assert!(inside.contains(who), "seed {seed}: {who:?} was not in the house: {ev:?}");
                    died += 1;
                }
                if let SimEvent::Mind(we_mind::events::MindEvent::FearChanged(f)) = e {
                    assert!(inside.contains(&f.pid), "seed {seed}: {:?} fears a fire he was not in: {ev:?}", f.pid);
                    scared += 1;
                }
            }
            for pid in &ids {
                let p = st.people.get(*pid).expect("p");
                assert!(p.ext.displaced.is_some(), "seed {seed}: {pid:?} keeps a burnt home");
                assert_eq!(p.econ.stock.0.get(&bread).copied().unwrap_or(0), 0, "seed {seed}: {pid:?} keeps burnt goods");
            }
            let told = ev.iter().any(|e| matches!(e, SimEvent::Gap { code } if code.split(':').next() == Some(NO_PLACE_GAP)));
            assert_eq!(told, lost, "seed {seed}: {ev:?}");
        }
        assert!(died > 0, "in 400 worlds nobody died in his burning home");
        assert!(scared > 0, "who gets out of his burning home is frightened");
    }

    /// space-place-graph#0: a house fire finds inside who was in the house at the minute it broke out, not who is
    /// there at midnight: one leaves the house at noon, another comes home then, and the others are at work.
    #[test]
    fn a_house_fire_meets_people_at_its_own_minute() {
        let or = fire_oracles();
        let address = Address { street: 1, house: 1, flat: None };
        let day = LocalDay(3);
        let mut mornings = 0;
        for seed in 0..40u64 {
            let (mut st, _) = world(seed, &or);
            let ids = st.residents(site_a());
            let at = st.now.saturating_add(Span::minutes(1));
            let day_min = i64::from(st.site(site_a()).expect("a").day_min);
            for pid in &ids {
                let ext = &mut st.people.get_mut(*pid).expect("p").ext;
                (ext.home, ext.address) = (Some(HOUSE), Some(address));
                stand(&mut st, *pid, At::Place(if *pid == ids[0] { HOUSE } else { WORKSHOP }));
            }
            let noon = at.saturating_add(Span::minutes(-day_min / 2));
            st.whereabouts.relocate(ActorId::Person(ids[0]), WORKSHOP, None, noon);
            st.whereabouts.relocate(ActorId::Person(ids[1]), HOUSE, None, noon);
            let morning = stream(st.seed, D_WIDE).sub("house_fire").sub(site_a()).sub(day).sub("minute").unit(address.to_string().as_str()) < 0.5;
            let ev = house_fires(&mut st, &or, site_a(), day, at, 1.0);
            let inside: BTreeSet<PersonId> = ev
                .iter()
                .filter_map(|e| match e {
                    SimEvent::PersonDied { who, .. } => Some(*who),
                    SimEvent::Mind(we_mind::events::MindEvent::FearChanged(f)) => Some(f.pid),
                    _ => None,
                })
                .collect();
            assert_eq!(inside, BTreeSet::from([ids[usize::from(!morning)]]), "seed {seed}, morning {morning}: {ev:?}");
            mornings += usize::from(morning);
        }
        assert!((1..40).contains(&mornings), "{mornings} of 40 fires before noon");
    }

    /// stubs:S12: a day caught up later (it ends at the clock or before it) was lived by nobody, so its fire
    /// finds at home who stands in the workshop now.
    #[test]
    fn s12_a_house_fire_of_a_day_caught_up_finds_people_at_home() {
        let or = fire_oracles();
        let (mut st, _) = world(1, &or);
        let pid = st.residents(site_a())[0];
        st.people.get_mut(pid).expect("p").ext.home = Some(HOUSE);
        stand(&mut st, pid, At::Place(WORKSHOP));
        let (graph, day) = (or.place_graph(site_a()), LocalDay(3));
        let places = site_places(&st, graph, site_a(), day);
        let ahead = st.now.saturating_add(Span::minutes(1));
        assert_eq!(is_inside_home(&st, graph, &places, pid, day, was_lived(&st, site_a(), ahead).then_some(ahead)), Some(false));
        assert_eq!(is_inside_home(&st, graph, &places, pid, day, was_lived(&st, site_a(), st.now).then_some(st.now)), Some(true));
    }
}
