//! Guests (w1 3.16): materialising people on demand by natural key. Idempotent per (source, key).
use crate::det::{person_id, stream, D_GUEST};
use crate::error::{bad, SimResult};
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::polity::levy_rule;
use crate::state::{GuestCard, PersonInit, Relation, WorldState};
use we_contracts::effect::Party;
use we_contracts::keys::SpeciesId;
use we_contracts::scales::Sex;
use we_contracts::world_acts::{GuestSource, MusterCard};
use we_core::id::{PersonId, SiteId};

/// Residents generated per building \[NEW\] \[unverified\]: village houses hold one household of up
/// to 6, town buildings up to 24 people.
pub fn building_capacity(urban: bool) -> u64 {
    if urban {
        24
    } else {
        6
    }
}

/// Natural key of a resident (w1 3.16: "res.<building>.<n>").
pub fn resident_key(site: SiteId, building: &str, n: u64) -> String {
    format!("res:{}:{}:{}:{}", site.cell.0, site.nth, building, n)
}

/// Natural key of a courier.
pub fn courier_key(key: &str) -> String {
    format!("guest:courier:{key}")
}

/// \[NEW\] The species of a guest: drawn by its share of the people of the site who live on land, else the one that
/// settled the home. None = nobody is counted there and no species is known.
fn species_at(st: &WorldState, or: &WorldOracles, site: SiteId, u: f64) -> Option<SpeciesId> {
    let bio = or.model.as_ref().and_then(|m| m.biosphere.as_ref());
    let housed = st
        .sites
        .get(site)
        .map(|s| crate::species::housed(&s.species, bio))
        .unwrap_or_default();
    crate::species::pick(&housed, u).or(or.species)
}

/// Materialises a guest. `site` is required for Resident and Courier, taken from the card for
/// Muster, and rejected for Contact (w1 3.16: other sources reject the parameter).
pub fn materialize(
    st: &mut WorldState,
    or: &WorldOracles,
    source: GuestSource,
    key: &str,
    site: Option<SiteId>,
    muster: Option<&MusterCard>,
) -> SimResult<(PersonId, Vec<SimEvent>)> {
    match source {
        GuestSource::Contact => {
            if site.is_some() {
                return Err(bad("settlement", "only a muster guest takes a settlement"));
            }
            let pid = person_id(st.seed, key);
            let p = st
                .people
                .get_mut(pid)
                .ok_or_else(|| bad("seed", "no such person"))?;
            if p.card.is_none() {
                p.card = Some(GuestCard {
                    source,
                    key: key.to_string(),
                    unit: None,
                    rank: None,
                    gear: Vec::new(),
                    way: None,
                    building: None,
                });
            }
            Ok((pid, Vec::new()))
        }
        GuestSource::Resident => {
            let site = site.ok_or_else(|| bad("settlement", "a resident needs a site"))?;
            let urban = st.site(site)?.town();
            // `key` = "<building>" picks deterministically; "<building>#<n>" is exact.
            let (building, n) = match key.split_once('#') {
                Some((b, n)) => (
                    b,
                    n.parse::<u64>()
                        .map_err(|_| bad("seed", "bad resident index"))?,
                ),
                None => (
                    key,
                    stream(st.seed, D_GUEST)
                        .sub("resident-pick")
                        .sub(site)
                        .below(key, building_capacity(urban)),
                ),
            };
            if n >= building_capacity(urban) {
                return Err(bad("seed", "no such resident"));
            }
            let natural = resident_key(site, building, n);
            let s = stream(st.seed, D_GUEST).sub(natural.as_str());
            let sex = if s.unit("sex") < 0.5 {
                Sex::Female
            } else {
                Sex::Male
            };
            let retired = s.unit("band") < 0.18;
            let age = if retired {
                62.0 + s.unit("age") * 25.0
            } else {
                18.0 + s.unit("age") * 44.0
            };
            let mut init = PersonInit::new(natural, site);
            init.species = species_at(st, or, site, s.unit("species"));
            init.relation = Some(Relation::Neighbor);
            init.sex = Some(sex);
            init.age = Some(crate::life::kind_or_human(or, init.species).years(age));
            let (pid, ev) = st.add_person(or, init)?;
            if let Some(p) = st.people.get_mut(pid) {
                if p.card.is_none() {
                    p.card = Some(GuestCard {
                        source,
                        key: key.to_string(),
                        unit: None,
                        rank: None,
                        gear: Vec::new(),
                        way: None,
                        building: Some(building.to_string()),
                    });
                }
            }
            Ok((pid, ev))
        }
        GuestSource::Courier => {
            let site = site.ok_or_else(|| bad("settlement", "a courier needs a site"))?;
            let natural = courier_key(key);
            let s = stream(st.seed, D_GUEST).sub(natural.as_str());
            let mut init = PersonInit::new(natural, site);
            init.species = species_at(st, or, site, s.unit("species"));
            init.relation = Some(Relation::Courier);
            init.sex = Some(if s.unit("sex") < 0.5 {
                Sex::Female
            } else {
                Sex::Male
            });
            init.occupation = Some("courier".to_string());
            let (pid, ev) = st.add_person(or, init)?;
            if let Some(p) = st.people.get_mut(pid) {
                if p.card.is_none() {
                    p.card = Some(GuestCard {
                        source,
                        key: key.to_string(),
                        unit: None,
                        rank: None,
                        gear: Vec::new(),
                        way: None,
                        building: None,
                    });
                }
            }
            Ok((pid, ev))
        }
        GuestSource::Muster => {
            let card =
                muster.ok_or_else(|| bad("seed", "a muster guest needs its muster record"))?;
            let site = site.unwrap_or(card.settlement);
            let mut init = PersonInit::new(card.key(), site);
            init.species = species_at(
                st,
                or,
                site,
                stream(st.seed, D_GUEST)
                    .sub(card.key().as_str())
                    .unit("species"),
            );
            init.relation = Some(Relation::Soldier);
            init.sex = Some(card.sex);
            init.age =
                Some(crate::life::kind_or_human(or, init.species).years(f64::from(card.age)));
            init.occupation = Some(card.occupation.as_str().to_string());
            let (pid, mut ev) = st.add_person(or, init)?;
            let gear: Vec<String> = card.gear.iter().map(|g| g.as_str().to_string()).collect();
            let fresh = st.people.get(pid).is_some_and(|p| p.card.is_none());
            if let Some(p) = st.people.get_mut(pid) {
                if fresh {
                    // The generator record wins over the starter (w1 3.16).
                    let (_, lo, _) = levy_rule(card.way);
                    if let Some(job) = p.econ.job.as_mut() {
                        job.occupation = card.occupation.as_str().to_string();
                        job.years = Some(f64::from(card.job_years(lo as u32)));
                    }
                    p.card = Some(GuestCard {
                        source,
                        key: card.key(),
                        unit: Some(format!("{:?}", card.unit)),
                        rank: Some(card.rank.as_str().to_string()),
                        gear: gear.clone(),
                        way: Some(card.way),
                        building: None,
                    });
                }
            }
            if fresh {
                let now = st.now;
                let s = st.site(site)?;
                let (country, enemy, day) = (
                    s.polity,
                    s.polity_now
                        .as_ref()
                        .and_then(|n| crate::polity::service_enemy(&n.since)),
                    s.clock(st.epoch).local(now).day,
                );
                ev.extend(crate::polity::issue_kit(
                    st,
                    or,
                    pid,
                    country.map_or(Party::World, Party::Polity),
                    &crate::polity::things_of(&gear),
                    now,
                ));
                // A recruit of the roster serves in the open war of his country; the next midnight gives him a unit.
                if let (Some(country), Some(enemy)) = (country, enemy) {
                    st.society.drafted.insert(
                        pid,
                        crate::law::Drafted {
                            day,
                            enemy,
                            country,
                            site,
                        },
                    );
                    ev.push(SimEvent::Drafted { who: pid, enemy });
                }
            }
            Ok((pid, ev))
        }
    }
}

/// Is this person free at `now` (w1 3.16 `free_now`): exists, alive, not busy, not held by a scene.
pub fn free_now(st: &WorldState, pid: PersonId, now_min: i64) -> bool {
    st.people
        .get(pid)
        .is_some_and(|p| p.core.alive && p.plan.busy_until <= now_min && p.scene_held.is_none())
}

/// Settlement number of a site in the muster generator's id space \[NEW\]: cell * 64 + nth
/// (wrapping; it only keys the draws and recruit ids, so collisions across planets do not matter).
pub fn settlement_no(site: SiteId) -> u32 {
    site.cell
        .0
        .wrapping_mul(64)
        .wrapping_add(u32::from(site.nth))
}

/// The levy roster of a site (w1 3.16 Muster, s04b E.1): the we-society muster generator run on
/// the site's population, tech and the default culture pack, turned into muster cards in recruit
/// order. `size` is the asked size; the generator caps it by the population.
pub fn muster_cards(
    st: &WorldState,
    site: SiteId,
    way: we_contracts::world_acts::LevyWay,
    size: u32,
) -> SimResult<Vec<MusterCard>> {
    use we_contracts::keys::{ClassId, SpecKey, UnitId};
    use we_contracts::world::TierKey;
    let s = st
        .sites
        .get(site)
        .ok_or_else(|| bad("site", "unknown site"))?;
    let sn = settlement_no(site);
    let ms = we_society::muster::MusterSettlement {
        id: sn,
        population: s.population,
        urban: Some(s.urban_people()).filter(|n| *n > 0),
        size_tier: None,
        capital: false,
        iron_price: s.society.as_ref().map(|x| x.iron_price),
    };
    let m = we_society::muster::muster(
        crate::polity::conscription_of(way),
        None,
        &ms,
        st.seed.0,
        size,
        s.tech,
        we_society::culture::CulturePack::default_pack(),
    );
    let mut out = Vec::with_capacity(m.people.len());
    for r in &m.people {
        let rank = format!("{:?}", r.rank).to_lowercase();
        let occupation =
            ClassId::new(r.occupation.clone()).map_err(|e| bad("occupation", e.to_string()))?;
        let gear: Vec<SpecKey> = r
            .gear
            .iter()
            .filter_map(|g| SpecKey::new(g.replace(['_', ' '], "_")).ok())
            .collect();
        out.push(MusterCard {
            seed: st.seed,
            settlement: site,
            i: r.id.i,
            age: r.age,
            sex: r.sex,
            unit: UnitId((u64::from(sn) << 20) | u64::from(r.unit)),
            rank: TierKey::new(rank).map_err(|e| bad("rank", e.to_string()))?,
            gear,
            way,
            job: occupation.clone(),
            occupation,
        });
    }
    Ok(out)
}

/// Materialises recruit `i` of the site's levy roster as a Muster guest (idempotent by key).
pub fn materialize_recruit(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    way: we_contracts::world_acts::LevyWay,
    size: u32,
    i: u32,
) -> SimResult<(PersonId, Vec<SimEvent>)> {
    let cards = muster_cards(st, site, way, size)?;
    let card = cards
        .into_iter()
        .find(|c| c.i == i)
        .ok_or_else(|| bad("i", "no such recruit in the roster"))?;
    materialize(
        st,
        or,
        GuestSource::Muster,
        &card.key(),
        Some(site),
        Some(&card),
    )
}
