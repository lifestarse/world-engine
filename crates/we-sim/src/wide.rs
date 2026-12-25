//! Wide hazards (w1 3.28): household fires per dwelling and day, damage, displacement, items
//! lost in damaged homes, eyewitness rumour. One keyed roll per (site, day, address), so the
//! result does not depend on how time is split. House fires kill residents who are inside the burning
//! home (fixes w1 7.16; DECISIONS 34); the home and the goods in it are lost for all who live there.
use crate::det::{stream, D_WIDE};
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::hazards::{site_places, stand_of, Stand, NO_PLACE_GAP};
use crate::homes;
use crate::life::apply_deaths;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, Party};
use we_contracts::space::Address;
use we_core::id::{ActorId, PersonId, SiteId};
use we_core::time::{Instant, LocalDay};
use we_hazards::local::PlaceInfo;

/// Damage level of a house fire (w1 3.28).
pub const HOUSE_FIRE_LEVEL: u8 = 4;
/// Damage level from which a home is uninhabitable.
pub const DISPLACE_LEVEL: u8 = 3;
/// Remembered rumour keys (w1 3.28: last 512).
pub const KEEP_TOLD: usize = 512;
/// Hours of cooking over a flame per day \[unverified\].
pub const COOK_H: f64 = 2.0;
/// Chance that a resident who is inside the burning home dies in the fire \[NEW\] \[unverified\].
pub const FIRE_DEATH_P: f64 = 0.03;

/// A person whose home was lost (w1 3.18.1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Displaced {
    pub day: LocalDay,
    pub cause: String,
    pub from: Address,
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
    pub damage: BTreeMap<String, Damage>,
    pub told: Vec<String>,
}

/// Daily house-fire probability of one dwelling from the hourly temperatures and darkness of the
/// day (we-hazards `human_fire`); None when weather or sky is unknown (a gap, never a guess).
pub fn fire_p_day(st: &WorldState, or: &WorldOracles, site: SiteId, day_start: Instant) -> Option<f64> {
    let tech = st.sites.get(site)?.tech;
    let (temps, sun) = crate::sky::day_profile(st, or, site, day_start)?;
    let dark = we_hazards::local::human_fire::dark_awake_hours(&sun);
    Some(we_hazards::local::human_fire::house_fire_p_day(tech, &temps, dark, COOK_H))
}

/// Eyewitness knowledge for everybody at the site (w1 3.28 `rumor`): each fact told once.
pub fn rumor(st: &mut WorldState, site: SiteId, kind: &str, day: LocalDay, importance: f64, at: Instant) {
    let key = format!("hazard.{kind}.d{}", day.0);
    let Some(s) = st.sites.get_mut(site) else { return };
    if s.wide.told.contains(&key) {
        return;
    }
    s.wide.told.push(key.clone());
    let extra = s.wide.told.len().saturating_sub(KEEP_TOLD);
    if extra > 0 {
        s.wide.told.drain(0..extra);
    }
    let Ok(fact) = we_contracts::keys::FactId::new(key) else { return };
    for pid in st.residents(site) {
        let l = we_perception::knowledge::Learn { conf: 0.9, imp: importance, ..we_perception::knowledge::Learn::new(fact.clone(), we_perception::knowledge::Value::text(kind), at) };
        let _ = st.knowledge.learn(ActorId::Person(pid), l);
    }
}

/// Whether a resident is inside his home on the day that ends at `at` (`stand_of`): in an indoor place of
/// it (the yard is outside). Who is held by a scene does not count, the scene knows where he is. None = he
/// is in no known place of the site.
fn is_inside_home(st: &WorldState, places: &[PlaceInfo], pid: PersonId, at: Instant) -> Option<bool> {
    let Some(p) = st.people.get(pid) else { return Some(false) };
    if p.scene_held.is_some() {
        return Some(false);
    }
    match stand_of(st, places, pid, at) {
        Stand::In(info) => Some(info.indoor && info.home.is_some() && info.home == p.ext.home),
        Stand::Road => Some(false),
        Stand::Unknown => None,
    }
}

/// House fires of one local day at a site with a known per-dwelling probability (w1 3.28). Everybody who
/// lives at a burnt address loses the home and the goods in it; only who is inside at `at` (the same
/// limit as `hazards::local_day`) may die. A resident in no known place is `NO_PLACE_GAP`, not a death roll.
pub fn house_fires(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant, p_day: f64) -> Vec<SimEvent> {
    let mut out = Vec::new();
    if !(p_day > 0.0) {
        return out;
    }
    let mut addrs: Vec<Address> = st.people.iter().filter(|(_, p)| p.core.alive && p.core.site == site).filter_map(|(_, p)| p.ext.address).collect();
    addrs.sort();
    addrs.dedup();
    let s = stream(st.seed, D_WIDE).sub("house_fire").sub(site).sub(day);
    let burnt: Vec<Address> = addrs.into_iter().filter(|a| s.unit(a.to_string().as_str()) < p_day).collect();
    if burnt.is_empty() {
        return out;
    }
    let places = site_places(st, or, site);
    let mut unplaced = false;
    for a in burnt {
        let key = a.to_string();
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
            match is_inside_home(st, &places, pid, at) {
                Some(true) if s.sub("death").unit(pid) < FIRE_DEATH_P => deaths.push((pid, "house_fire".to_string())),
                Some(_) => {}
                None => unplaced = true,
            }
            if let Some(p) = st.people.get_mut(pid) {
                p.ext.displaced = Some(Displaced { day, cause: "house_fire".to_string(), from: a });
            }
            out.push(SimEvent::Displaced { who: pid, cause: "house_fire".to_string() });
        }
        out.extend(apply_deaths(st, &deaths, at));
    }
    if unplaced {
        out.extend(st.gap(NO_PLACE_GAP, format!("{site:?}")));
    }
    rumor(st, site, "house_fire", day, 0.6, at);
    homes::assign(st);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracles::GraphRoads;
    use crate::tests::{site_a, spot, world};
    use std::sync::Arc;
    use we_contracts::keys::GoodId;
    use we_contracts::scales::{Light, PlaceKind};
    use we_contracts::space::{Place, PlaceGraph};
    use we_core::id::{PlaceId, SceneId, WorldSeed};

    const HOUSE: PlaceId = PlaceId(301);
    const ROOM: PlaceId = PlaceId(302);
    const YARD: PlaceId = PlaceId(303);
    const NEXT: PlaceId = PlaceId(304);
    const WORKSHOP: PlaceId = PlaceId(305);

    /// Where a resident is when the fire breaks out.
    #[derive(Copy, Clone, Debug, PartialEq)]
    enum At {
        Place(PlaceId),
        /// On the way from the house to the workshop.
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
            st.whereabouts.start_move(who, WORKSHOP, now, Some(30.0), we_space::transport::TransportMode::Walk).expect("on the road");
        }
        if at == At::Held {
            st.people.get_mut(pid).expect("held").scene_held = Some(SceneId(1));
        }
    }

    /// stubs:S12: a house fire kills only who is inside his own burning home; who is in the yard, at work, in
    /// another house, on the road, held by a scene or in no known place loses the home and goods alone.
    #[test]
    fn s12_a_house_fire_kills_only_who_is_inside_the_home() {
        let or = fire_oracles();
        let bread = GoodId::new("groceries").expect("good");
        let mut died = 0;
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
            let at = st.now.saturating_add(we_core::time::Span::minutes(1));
            let ev = house_fires(&mut st, &or, site_a(), LocalDay(3), at, 1.0);
            assert_eq!(ev.iter().filter(|e| matches!(e, SimEvent::HomeDamaged { .. })).count(), 2, "{ev:?}");
            for e in &ev {
                if let SimEvent::PersonDied { who, cause, .. } = e {
                    assert_eq!(cause, "house_fire");
                    assert!(inside.contains(who), "seed {seed}: {who:?} was not in the house: {ev:?}");
                    died += 1;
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
        let places = site_places(&st, &or, site_a());
        let ahead = st.now.saturating_add(we_core::time::Span::minutes(1));
        assert_eq!(is_inside_home(&st, &places, pid, ahead), Some(false));
        assert_eq!(is_inside_home(&st, &places, pid, st.now), Some(true));
    }
}
