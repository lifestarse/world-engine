//! \[NEW\] What the people of a settlement hold to: bread for a stranger, how two houses marry, what is done for the dead, days
//! without food, prayer, one table for all. A custom is learned as a craft is (`we_mind::mind::lore`): by the hours one was
//! shown it by who keeps it, out of the same store of the mind, with the same forgetting. An occasion shows it to those who are
//! there. What has no occasion any more is forgotten, and then nobody holds a breach of it against anyone.
//!
//! Who breaks it before those who keep it pays with his word (`debts`): they lend him nothing, tell it on, and bear him a
//! grudge. How often there is an occasion follows from the roads, the number of heads and the harvest.
use crate::debts::{deed, hears_word, owe, trusts};
use crate::events::SimEvent;
use crate::larder::{holder, need_day, need_of};
use crate::life;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::genesis::TechTier;
use we_contracts::larder::market;
use we_contracts::makeup;
use we_core::id::{PersonId, SiteId};
use we_core::time::Instant;
use we_mind::mind::lore::{Craft, Folk};
use we_mind::mind::skills::half_years;
use we_mind::person::money::main_ware;
use we_mind::person::ties::{DeedKind, TieRole};
use we_mind::person::trades::main_field;
use we_society::geo::Ground;

/// Bread and a roof for who comes from elsewhere.
pub const GUEST: &str = "guest";
/// What the house that takes a pair of hands gives to the house that loses them.
pub const WEDDING: &str = "wedding";
/// What is done for the dead, and the days of mourning.
pub const DEATH: &str = "death";
/// Days without food in the lean time before the harvest.
pub const FAST: &str = "fast";
/// Words to those who are held for the masters of things.
pub const PRAYER: &str = "prayer";
/// What was found or killed belongs to everybody there.
pub const SHARE: &str = "share";

/// \[A\] The most people who meet at one wedding or one grave.
const CIRCLE: f64 = 150.0;
/// \[A\] Weddings a year for each head: most marry once in a life of forty years.
const WEDDINGS_Y: f64 = 0.012;
/// \[A\] Guests a year from a settlement next door, and the part of the people who see one of them.
const GUESTS_Y: f64 = 6.0;
const SEEN_BY: f64 = 0.2;
/// \[A\] The part of the guests who show their hosts a custom these have lost.
const BRING: f64 = 0.02;
/// \[A\] Years since the people of a settlement came there with the customs of their home.
const OLD_Y: f64 = 500.0;
/// \[A\] Local days between two looks at the customs of every day.
const ROUND_D: i64 = 30;
/// \[A\] A custom stands while so many of the grown know it.
const STANDS: f64 = 0.5;
/// \[A\] The hope that a guest ever comes again to give back what he ate, over that for a neighbour.
const COMES_AGAIN: f64 = 0.5;
/// \[A\] What his good word is worth to a host where everybody holds to the right of the guest, against the meal.
const HIS_WORD: f64 = 0.5;
/// \[A\] A house that takes in a pair of hands gives so many days of its food for it.
const HANDS_D: f64 = 90.0;
/// \[A\] Hours that the talk about a breach shows of a custom.
const TALK_H: f64 = 0.5;
const YEAR_D: f64 = 365.25;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    steps: u8,
    step_h: f64,
    lasts_h: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    #[serde(rename = "about")]
    _about: String,
    customs: BTreeMap<String, Row>,
}

fn rows() -> &'static BTreeMap<String, Row> {
    static DATA: OnceLock<Data> = OnceLock::new();
    &DATA
        .get_or_init(|| {
            serde_json::from_str(include_str!("../data/customs.json"))
                .unwrap_or_else(|e| unreachable!("the shipped table of customs is valid: {e}"))
        })
        .customs
}

/// The name of a custom among what somebody can do (`MindState::trades`).
fn key(custom: &str) -> String {
    format!("custom.{custom}")
}

/// Hours of being shown a custom, of which `lore::SITS` have to be left.
fn whole_h(custom: &str) -> f64 {
    let row = rows().get(custom);
    row.map_or(f64::INFINITY, |r| f64::from(r.steps) * r.step_h)
}

/// How a settlement lives, as far as its customs go by it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Life {
    /// Heads who come together.
    circle: f64,
    /// Guests a year.
    guests: f64,
    /// Days of a year for which the land does not feed them.
    pub lean_d: f64,
    /// The part of their hours that food leaves them.
    pub leisure: f64,
    /// Somebody takes dues of them; and he sits elsewhere, and they never see him.
    pub lord: bool,
    pub far_lord: bool,
    /// Nothing they win can be kept: who has luck today has none tomorrow.
    hand_to_mouth: bool,
    /// Years one of them lives.
    life_y: f64,
}

impl Life {
    /// None = nobody knows such a settlement, or its age is one of machines.
    pub fn of(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<Life> {
        let s = st
            .sites
            .get(site)
            .filter(|s| s.tech < TechTier::Industrial)?;
        let near = crate::trade::near(st, or, site, at);
        let others = near.iter().filter(|n| n.site != site);
        let guests = others.map(|n| GUESTS_Y / (1.0 + n.days.max(0.0))).sum();
        let home = near.iter().find(|n| n.site == site);
        let fed = home.map_or(1.0, |n| n.fed - n.dues);
        let lord = home.is_some_and(|n| n.dues > 0.0);
        let first = st.residents(site).into_iter().next();
        let life_y = first
            .and_then(|p| st.people.get(p))
            .map_or(70.0, |p| p.mind.nature.life_y);
        Some(Life {
            circle: (s.population as f64).clamp(1.0, CIRCLE),
            guests,
            lean_d: YEAR_D * (1.0 - fed).clamp(0.0, 1.0),
            leisure: home.map_or(0.0, |n| crate::trade::leisure(n)),
            lord,
            far_lord: lord && home.and_then(|n| n.seat).is_some_and(|seat| seat != site),
            hand_to_mouth: hand_to_mouth(st, site),
            // Half of those who are born live half as long as their kind can.
            life_y: 0.5 * life_y,
        })
    }

    /// Hours a year in which one of them sees a custom kept.
    fn seen_h(&self, custom: &str) -> f64 {
        let times = match custom {
            GUEST => self.guests * SEEN_BY,
            WEDDING => self.circle * WEDDINGS_Y,
            DEATH => self.circle / self.life_y.max(1.0),
            FAST => self.lean_d,
            PRAYER => YEAR_D,
            SHARE if self.hand_to_mouth => YEAR_D,
            _ => 0.0,
        };
        times * rows().get(custom).map_or(0.0, |r| r.lasts_h)
    }

    /// Whether a people that has lived so for long still has a custom: a circle loses it as it loses a craft, and has it again from
    /// its guests. All they have for learning it are the hours in which it is seen.
    fn keeps(&self, custom: &str, f: &Folk) -> bool {
        let seen = self.seen_h(custom);
        let Some(r) = rows().get(custom).filter(|_| seen > 0.0) else {
            return false;
        };
        let craft = Craft {
            steps: r.steps,
            step_h: r.step_h,
            asked_h: seen,
            thing_half_y: 1.0,
        };
        let f = Folk { free_h: seen, ..*f };
        let again = self.guests * BRING + 1.0 / OLD_Y;
        craft.spread(self.circle, 1.0, &f, again) > STANDS
    }
}

/// Whether the people of a settlement live from what a day brings: they do not sow, or nothing is sown there.
fn hand_to_mouth(st: &WorldState, site: SiteId) -> bool {
    st.sites
        .get(site)
        .is_some_and(|s| s.tech.index() == 0 || !s.ground.contains(&Ground::Field))
}

fn grown(st: &WorldState, who: PersonId, at: Instant) -> bool {
    st.people.get(who).is_some_and(|p| {
        let n = &p.mind.nature;
        p.core.alive && n.age_y(at.minute().0) >= n.grown_y
    })
}

/// Whether somebody has a custom of his people in his head.
pub fn knows(st: &WorldState, who: PersonId, custom: &str, at: Instant) -> bool {
    let p = st.people.get(who);
    p.is_some_and(|p| {
        p.mind
            .knows_trade(&key(custom), whole_h(custom), at.minute().0)
    })
}

/// The part of the grown people of a settlement who know a custom. None = nobody grown is followed there, or its age is one of
/// machines.
pub fn kept(st: &WorldState, site: SiteId, custom: &str, at: Instant) -> Option<f64> {
    st.sites
        .get(site)
        .filter(|s| s.tech < TechTier::Industrial)?;
    let here = st.residents(site);
    let all: Vec<PersonId> = here.into_iter().filter(|p| grown(st, *p, at)).collect();
    if all.is_empty() {
        return None;
    }
    let know = all.iter().filter(|p| knows(st, **p, custom, at)).count();
    Some(know as f64 / all.len() as f64)
}

/// Whether a custom stands in a settlement. Where nobody can say it does.
pub fn stands(st: &WorldState, site: SiteId, custom: &str, at: Instant) -> bool {
    kept(st, site, custom, at).is_none_or(|k| k >= STANDS)
}

/// Those who are together see a custom kept for so many hours. It is shown by who knows it: where nobody does, nothing is.
fn seen(st: &mut WorldState, custom: &str, who: &[PersonId], hours: f64, at: Instant) {
    if !(hours > 0.0) || !who.iter().any(|p| knows(st, *p, custom, at)) {
        return;
    }
    let key = key(custom);
    for pid in who {
        if let Some(p) = st.people.get_mut(*pid).filter(|p| p.core.alive) {
            p.mind.shown(&key, hours);
        }
    }
}

/// An occasion for a custom before these people.
pub(crate) fn held(st: &mut WorldState, custom: &str, who: &[PersonId], at: Instant) {
    let hours = rows().get(custom).map_or(0.0, |r| r.lasts_h);
    seen(st, custom, who, hours, at);
}

/// What the customs of the people of `new` are when they come into the world: those that a settlement living so has kept, as the
/// years of each have shown them to him.
pub fn years_before(st: &mut WorldState, or: &WorldOracles, new: &BTreeSet<PersonId>, at: Instant) {
    let mut of_site: BTreeMap<SiteId, Vec<(&'static str, f64)>> = BTreeMap::new();
    for pid in new {
        let Some(p) = st.people.get(*pid) else {
            continue;
        };
        let (site, nature) = (p.home_site(), p.mind.nature);
        let young = life::kind_or_human(or, p.core.species).years(life::TENDED_Y);
        let years = p.core.age_years(at) - young;
        let held = of_site.entry(site).or_insert_with(|| {
            let folk = Folk {
                card: nature.card,
                grown_y: nature.grown_y,
                half_y: half_years(),
                free_h: 0.0,
            };
            let Some(life) = Life::of(st, or, site, at) else {
                return Vec::new();
            };
            let all = rows().keys().filter(|c| life.keeps(c, &folk));
            all.map(|c| (c.as_str(), life.seen_h(c))).collect()
        });
        if let Some(p) = st.people.get_mut(*pid) {
            for (custom, hours_y) in held.iter() {
                p.mind
                    .shown_before(&key(custom), *hours_y, years, at.minute().0);
            }
        }
    }
}

/// The occasions of everybody's days, once in `ROUND_D`: a house shows its own what it does at home, the settlement what the
/// nameless around do before all.
pub(crate) fn day(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant) {
    let Some(s) = st.sites.get(site) else { return };
    if s.clock(st.epoch).local(at).day.0.rem_euclid(ROUND_D) != 0 {
        return;
    }
    let Some(life) = Life::of(st, or, site, at) else {
        return;
    };
    let part = ROUND_D as f64 * f64::from(s.day_min()) / 1440.0 / YEAR_D;
    let here = st.residents(site);
    let nameless = 1.0 - (here.len() as f64 / life.circle).min(1.0);
    for custom in [WEDDING, DEATH] {
        seen(st, custom, &here, life.seen_h(custom) * part * nameless, at);
    }
    seen(st, GUEST, &here, life.seen_h(GUEST) * part, at);
    let mut houses: BTreeMap<PersonId, Vec<PersonId>> = BTreeMap::new();
    for pid in here {
        houses.entry(holder(st, pid)).or_default().push(pid);
    }
    let hungry = crate::trade::fed(st, site).is_some_and(|f| f < 1.0);
    for house in houses.values() {
        for custom in [PRAYER, SHARE] {
            seen(st, custom, house, life.seen_h(custom) * part, at);
        }
        if hungry {
            let hours = rows().get(FAST).map_or(0.0, |r| r.lasts_h);
            seen(st, FAST, house, hours * part * YEAR_D, at);
        }
    }
}

/// Who has broken a custom before these people. Those of them who know it hold it against him: his word is good no longer, and
/// they tell it on; whom it wronged bears him a grudge. They speak of it, and so it is shown once more. Where nobody
/// knows the custom nobody was wronged.
pub(crate) fn broken(
    st: &mut WorldState,
    or: &WorldOracles,
    custom: &str,
    (who, wronged): (PersonId, Option<PersonId>),
    saw: &[PersonId],
    at: Instant,
) -> Vec<SimEvent> {
    let holds: Vec<PersonId> = (saw.iter().copied())
        .filter(|p| *p != who && knows(st, *p, custom, at))
        .collect();
    let mut out = Vec::new();
    for judge in &holds {
        out.extend(hears_word(st, *judge, who, false, at));
        let role = if Some(*judge) == wronged {
            TieRole::Victim
        } else {
            TieRole::Witness
        };
        out.extend(deed(st, or, DeedKind::Insulted, (who, *judge), role, at));
    }
    if !holds.is_empty() {
        seen(st, custom, saw, TALK_H, at);
    }
    out
}

/// Whether somebody eats in a settlement that is not his.
fn is_guest(st: &WorldState, who: PersonId) -> bool {
    st.people
        .get(who)
        .is_some_and(|p| p.home_site() != p.core.site)
}

/// `trusts` as a host feels it: a guest seldom comes again to give anything back, but who lets one of good word go hungry loses
/// his own with all who hold to the right of the guest.
pub(crate) fn hope(st: &WorldState, host: PersonId, debtor: PersonId, at: Instant) -> f64 {
    let trust = trusts(st, host, debtor, at);
    if !is_guest(st, debtor) {
        return trust;
    }
    let site = st.people.get(host).map(|p| p.core.site);
    let minds = site.and_then(|s| kept(st, s, GUEST, at)).unwrap_or(0.0);
    let right = if good_word(trust) {
        minds * HIS_WORD
    } else {
        0.0
    };
    trust * COMES_AGAIN + right
}

/// Nothing bad is known of him.
fn good_word(trust: f64) -> bool {
    trust >= 0.5
}

/// A host has given a guest bread: their houses see how it is done.
pub(crate) fn hosted(st: &mut WorldState, host: PersonId, guest: PersonId, at: Instant) {
    if is_guest(st, guest) {
        let saw = house_with(st, host, guest);
        held(st, GUEST, &saw, at);
    }
}

/// A host has sent a guest away hungry.
pub(crate) fn sent_away(
    st: &mut WorldState,
    or: &WorldOracles,
    host: PersonId,
    guest: PersonId,
    at: Instant,
) -> Vec<SimEvent> {
    if !is_guest(st, guest) || !good_word(trusts(st, host, guest, at)) {
        return Vec::new();
    }
    let saw = house_with(st, host, guest);
    broken(st, or, GUEST, (host, Some(guest)), &saw, at)
}

/// The house of a host and his guest.
fn house_with(st: &WorldState, host: PersonId, guest: PersonId) -> Vec<PersonId> {
    let Some(site) = st.people.get(host).map(|p| p.core.site) else {
        return Vec::new();
    };
    let home = holder(st, host);
    let mut all = st.residents(site);
    all.retain(|p| *p == guest || holder(st, *p) == home);
    all
}

/// Whether everybody eats of what anybody has: where nothing can be kept, a full hand today is the only store for tomorrow.
pub(crate) fn one_table(st: &WorldState, site: SiteId, at: Instant) -> bool {
    hand_to_mouth(st, site) && stands(st, site, SHARE, at)
}

/// Whether the fields of a settlement have room for more hands than work there: then hands are what a house lacks, not ground.
fn lacks_hands(st: &WorldState, site: SiteId) -> bool {
    let Some(field) = main_field() else {
        return false;
    };
    let room = st
        .sites
        .get(site)
        .and_then(|s| s.round.room.get(field))
        .copied();
    room.is_some_and(|r| r > crate::holdings::hands_of(st, site, field).len() as f64)
}

/// `guest` leaves the house `from` for that of `host`, whose food `to` keeps. Where ground is scarce who leaves takes his part of it
/// along (`holdings::portion`), and nothing is paid. Where hands are scarce the ground stays with those who have to work it
/// alone, and the house that takes the hands pays for them: what it has over in food now, the rest as a debt. True = so
/// it was done.
pub(crate) fn hands_paid(
    st: &mut WorldState,
    or: &WorldOracles,
    (from, to): (PersonId, PersonId),
    guest: PersonId,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> bool {
    let Some(p) = st.people.get(guest) else {
        return false;
    };
    let site = p.core.site;
    let Some(spec) = main_ware().filter(|_| from != to && lacks_hands(st, site)) else {
        return false;
    };
    if !crate::holdings::of_houses(st, site) || !stands(st, site, WEDDING, at) {
        return false;
    }
    let day_min = st.sites.get(site).map_or(1440, |s| s.day_min());
    let kcal_kg = makeup::kcal_per_kg(spec.as_str()).max(1.0);
    let grams_of = |kcal: f64| (kcal / kcal_kg * 1000.0).clamp(0.0, 1e9).floor() as u32;
    let price = grams_of(need_day(p, day_min) * HANDS_D * 1440.0 / f64::from(day_min));
    let over = st.people.get(to).map_or(0.0, |p| p.econ.larder.kcal(false))
        - need_of(st, to) * market().shop_days;
    let has = crate::larder::grams_in(st, FoodAt::Of(Party::Person(to)), spec);
    let now = price.min(grams_of(over)).min(has.max(0.0) as u32);
    let mut left = price;
    if now > 0 {
        let fx = [Effect::Food {
            from: FoodAt::Of(Party::Person(to)),
            to: FoodAt::Of(Party::Person(from)),
            spec: spec.clone(),
            grams: now,
        }];
        match crate::effects::apply_effects(st, or, &fx, None, at) {
            Ok(rows) => {
                out.extend(rows);
                left -= now;
            }
            Err(e) => out.extend(st.gap("sim.customs.hands", format!("{to:?}:{e}"))),
        }
    }
    if left > 0 {
        out.extend(owe(st, or, (from, to), spec, left, at));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{oracles, site_a, world};
    use we_contracts::world::MindCard;

    fn folk() -> Folk {
        Folk {
            card: MindCard::default(),
            grown_y: 18.0,
            half_y: 5.0,
            free_h: 0.0,
        }
    }

    #[test]
    fn a_custom_lives_by_its_occasions() {
        let by_a_road = Life {
            circle: 150.0,
            guests: 20.0,
            lean_d: 40.0,
            leisure: 0.4,
            lord: false,
            far_lord: false,
            hand_to_mouth: false,
            life_y: 40.0,
        };
        let alone = Life {
            guests: 0.2,
            ..by_a_road
        };
        let f = folk();
        assert!(by_a_road.keeps(GUEST, &f) && !alone.keeps(GUEST, &f));
        assert!(alone.keeps(PRAYER, &f) && alone.keeps(DEATH, &f));
        // Nobody fasts by custom where there is no lean time, nor shares by it where each has his barn.
        let fat = Life {
            lean_d: 0.0,
            ..by_a_road
        };
        assert!(by_a_road.keeps(FAST, &f) && !fat.keeps(FAST, &f) && !fat.keeps(SHARE, &f));
    }

    #[test]
    fn who_knows_a_custom_shows_it_and_who_breaks_it_pays() {
        let or = oracles(false);
        let (mut st, ids) = world(3, &or);
        let (site, at) = (site_a(), st.now);
        let all = st.residents(site);
        held(&mut st, GUEST, &all, at);
        assert!(
            !all.iter().any(|p| knows(&st, *p, GUEST, at)),
            "nobody showed it"
        );
        assert!(broken(&mut st, &or, GUEST, (ids[0], None), &all, at).is_empty());
        let teach = |st: &mut WorldState, who: PersonId| {
            let p = st.people.get_mut(who).expect("he");
            p.mind.shown(&key(GUEST), 50.0);
            p.mind.sleep(at.minute().0);
        };
        teach(&mut st, ids[1]);
        for _ in 0..3 {
            held(&mut st, GUEST, &all, at);
        }
        for p in &all {
            st.people.get_mut(*p).expect("he").mind.sleep(at.minute().0);
        }
        assert!(knows(&st, ids[2], GUEST, at), "he saw it");
        let before = trusts(&st, ids[1], ids[0], at);
        broken(&mut st, &or, GUEST, (ids[0], None), &all, at);
        assert!(trusts(&st, ids[1], ids[0], at) < before);
    }
}
