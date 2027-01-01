//! Typed family facts from the world state (spec-acts ACTS-1; w2 3.14, s12 2 and 3.1-3.4).
//!
//! The act pipeline hands a family only the generic `we_acts::Facts`. The full family engines
//! (food spoilage and nutrition, craft recipes, body care, trades, ...) read typed facts, which
//! the world builds here from its own stores and stages on the family adapter right before the
//! attempt (`MaterialFamily::stage`; the social families in `super::social`).
//!
//! Families staged: food, craft, body care, trades, the field work, the gathering, the hunting and the
//! fishing of land/animals (its land store is the family state of `WorldState.acts`, saved with the world
//! and ticked by the day upkeep, see `land_typed`) and elements (`super::elements_typed`).
//!
//! The fire of a place (`WorldState::fires`), the hearth of a home among them, is a fire for every family: it cooks, it
//! heats craft work, and the core steps that need a fire at the place find it. Ovens, forges and the ranges of a later
//! time are not in the world state: in a building that may have one an act that lacks a fire is not staged
//! (`NO_HEARTH`). In the open and in a home that burns wood there is no such fire, so there the act is staged and
//! refused.
//!
//! Rule of this module: an act is staged only when the world holds every fact the typed engine
//! reads for it, or when the engine reads a missing fact as unknown (body care and trades:
//! "absent = unknown, never forbids"). A fact the world does not model (a derived hearth, a milk
//! animal, lactation, a food the food table does not know) is never guessed: the act then takes the
//! generic path as before and the reason is recorded as a gap (`world.acts.typed`).
use super::judge_free::{note, Gaps};
use super::residue::Staged;
use crate::engine::Engine;
use crate::surround;
use std::collections::{BTreeMap, BTreeSet};
use we_acts::{Facts, FamilyId};
use we_acts_material::common::{FoodPoison, PoisonAgent, PoisonSeverity};
use we_acts_material::food::{self, Foodstuff};
use we_acts_material::land;
use we_acts_material::typed::Typed;
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFrame, EntityFacts, RoleFill, SpeciesCaps};
use we_contracts::animals::WildStock;
use we_contracts::control::Quantity;
use we_contracts::items::Item;
use we_contracts::keys::{ClassId, SpecKey};
use we_contracts::larder::Lot;
use we_contracts::scales::{EntityKind, ItemKind, ItemState, PlaceKind, Role, Surface};
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::record::EventStore;
use we_environ::water::WaterKind;
use we_sim::oracles::RoomAir;

/// \[NEW\] \[unverified\] The most one drinks at once, kg: about one full stomach.
const MAX_DRINK_KG: f64 = 1.5;

/// \[NEW\] What is asked of the stage beside the frame and the facts.
#[derive(Copy, Clone)]
pub(crate) struct StageAsk<'a> {
    pub person: PersonId,
    pub family: Option<&'a FamilyId>,
    /// How much the controller named; an act that cannot use it is not staged, and the caller refuses it.
    pub amount: Option<&'a Quantity>,
    /// The step of the scene; None outside.
    pub step_s: Option<f64>,
    /// For the social families: what was agreed on, and whether `act_way` wants the typed engine.
    pub terms: &'a super::ActTerms,
    pub stage: bool,
    /// What an exchange finds around him, when he weighs many acts at once.
    pub around: Option<&'a super::judge_free::Around>,
}

/// Why an act was not staged (the detail of the `world.acts.typed` gap).
pub(crate) type NotStaged = String;

/// Why an act that lacks a fire is not staged indoors.
pub(crate) const NO_HEARTH: &str =
    "no fire burns here, and the ovens, forges and ranges of a building are not in the world state";

/// The families whose acts are about a person as such, also about a dead one; what they do with his remains they
/// find themselves.
pub(super) const OF_PERSONS: [&str; 4] = [
    "talk_society",
    "knowledge",
    "play_art_faith",
    we_acts_material::common::BODY_CARE,
];

/// Subject of the gap `we_sim::sky::MUD_GAP` of an act: one for the world, so it is reported once.
const ACT_MUD_ABOUT: &str = "rain on the ground of an act";
/// Subject of the gap `we_sim::sky::SNOW_GAP` of an act: one for the world, so it is reported once.
const ACT_SNOW_ABOUT: &str = "snow on the ground of an act";

/// The key of an act-made fire in the heat tables of the food and craft families.
const ACT_FIRE: &str = "campfire";

/// \[NEW\] \[unverified\] Outdoor light from which a dry place counts as sunlit for the food
/// family (sun drying), lx: full daylight; an overcast day gives 1 000 to 2 000 lx.
pub const SUN_LUX: f64 = 10_000.0;

/// The open state key of a whetted thing: the core rule "remove_substance sharp" (class `sharpen`,
/// we-acts `rules.tsv`) and the mark `sharp` of `craft.sharpen` (residue.rs `whet`) both leave it.
pub(super) const SHARPENED: &str = "sharpened";

/// 0 C in kelvin.
const ZERO_C_K: f64 = 273.15;

/// The land classes the world stages (`land_typed`): field work on the plot of the actor's place,
/// threshing its lots, and what the wild country around gives there (`WILD_CLASSES`).
pub const LAND_STAGED: [&str; 24] = [
    "tame",
    "feed_beast",
    "treat_beast",
    "milk",
    "take_eggs",
    "shear",
    "slaughter",
    "harness",
    "unharness",
    "lead",
    "herd",
    "plow",
    "sow",
    "plant",
    "weed",
    "reap",
    "thresh",
    "gather",
    "hunt",
    "set_trap",
    "check_trap",
    "fish",
    "butcher",
    "fell",
];

/// The staged land classes that live on the wild plants and animals of the place, its traps and what fell there.
const WILD_CLASSES: [&str; 7] = [
    "gather",
    "hunt",
    "set_trap",
    "check_trap",
    "fish",
    "butcher",
    "fell",
];

/// The namespace of the class ids of the land family ("land.plow"); it is not the family id.
const LAND_NS: &str = "land";

/// The item the land engine makes of reaped grain and threshes.
pub(super) const SHEAVES: &str = "sheaves";

/// Whether the ground of a place kind is soil a field can be worked in: a field is, a built,
/// paved or water place is not; None for a yard or a forest, whose ground the world does not
/// describe.
pub fn soil_of(kind: PlaceKind) -> Option<bool> {
    match kind {
        PlaceKind::Field => Some(true),
        PlaceKind::Yard | PlaceKind::Forest => None,
        PlaceKind::Room
        | PlaceKind::Hall
        | PlaceKind::Stairs
        | PlaceKind::Street
        | PlaceKind::Shop
        | PlaceKind::Cafe
        | PlaceKind::Market
        | PlaceKind::Station
        | PlaceKind::Pier
        | PlaceKind::Clinic
        | PlaceKind::Work
        | PlaceKind::Water => Some(false),
    }
}

/// A world item the act sees, with its generic facts.
pub(crate) struct Seen<'a> {
    pub item: &'a Item,
    pub facts: &'a EntityFacts,
}

/// The class key inside its family ("food.eat" -> "eat").
pub(crate) fn class_key<'a>(cls: &'a ClassId, family: &str) -> &'a str {
    let s = cls.as_str();
    s.strip_prefix(family)
        .and_then(|r| r.strip_prefix('.'))
        .unwrap_or(s)
}

/// Err when a role of the frame that takes an entity names something that resolved to nothing. The
/// family engines fill an open role with whatever fits, so such an act must not be staged: they would
/// do it with a thing the actor did not name. Unstaged, the judge sees the unresolved name
/// (`ThingNotSeen`, s11 3.3).
pub(crate) fn names_resolved(af: &ActFrame) -> Result<(), NotStaged> {
    match af
        .unbound
        .iter()
        .find(|u| u.role.is_none_or(Role::takes_entity))
    {
        Some(u) => Err(format!(
            "{}: the name given as {} resolves to nothing",
            af.cls,
            u.role.map_or("an unknown role", Role::key)
        )),
        None => Ok(()),
    }
}

/// The hands the actor can use for the act: the free ones and those that hold a thing the act itself
/// is done to or with (s11 8.4), as the core judge counts them. For the engines that take
/// `hands_free` as it is; the food engine adds the hands of its bound things itself.
pub(crate) fn usable_hands(af: &ActFrame, facts: &Facts) -> u8 {
    let own: Vec<&TargetRef> = af
        .roles
        .values()
        .filter_map(|f| match f {
            RoleFill::Entity(e) => Some(e),
            RoleFill::Text(_) => None,
        })
        .collect();
    facts.hands_for(&own) as u8
}

/// How many hands of the actor hold this thing (a two-handed one is in both, s11 8.4).
fn hands_on(facts: &Facts, id: &TargetRef) -> u8 {
    (facts.hands_for(&[id]) - facts.hands_for(&[])) as u8
}

/// \[NEW\] The lot of the land store some sheaves are, as the item record keeps no lot: the one that
/// weighs what they weigh, first among those of the place. Sheaves that lost mass (or wait for a
/// threshing to end) are the nearest lot of the place, when all its lots are of one crop.
pub(super) fn lot_of(sheaves: &Item, lots: &[(u64, land::Lot)], here: PlaceId) -> Option<u64> {
    let off = |l: &land::Lot| (l.grain_kg * (1.0 + l.straw) - sheaves.mass_kg).abs();
    let is_here = |l: &land::Lot| l.place == TargetRef::Place(here);
    let same = lots
        .iter()
        .filter(|(_, l)| off(l) <= 1e-6 * sheaves.mass_kg);
    if let Some((k, _)) = same.min_by_key(|(k, l)| (!is_here(l), *k)) {
        return Some(*k);
    }
    let near: Vec<&(u64, land::Lot)> = lots.iter().filter(|(_, l)| is_here(l)).collect();
    if near.windows(2).any(|w| w[0].1.crop != w[1].1.crop) {
        return None;
    }
    near.into_iter()
        .min_by(|a, b| off(&a.1).total_cmp(&off(&b.1)))
        .map(|(k, _)| *k)
}

fn role_entity(af: &ActFrame, r: Role) -> Option<TargetRef> {
    match af.roles.get(&r) {
        Some(RoleFill::Entity(e)) => Some(e.clone()),
        _ => None,
    }
}

/// \[NEW\] An animal that people keep as the land family reads it: it stands at hand, and its body says what it gives.
fn kept_met(m: &crate::scene::Met, body: &land::HerdBody) -> land::LaCreature {
    land::LaCreature {
        dist_m: 2.0,
        lactating: body.udder_kg > 0.0,
        game: false,
        ..game_met(m)
    }
}

/// \[NEW\] An animal of the wild as the land family reads it: he comes upon it where it would flee.
fn game_met(m: &crate::scene::Met) -> land::LaCreature {
    land::LaCreature {
        id: TargetRef::Actor(m.actor()),
        sp: m.name.clone(),
        card: m.card,
        kg: m.kg,
        alive: true,
        dist_m: m.card.flee_m(),
        breeding: false,
        trapped: false,
        lactating: false,
        owner: None,
        game: true,
    }
}

/// The abilities of a species under the keys the class tables of body care, trades and
/// play/art/faith name in `species` (s12 3.2.1 and 3.4.1, s13 8.1), from its card. Those judges
/// read missing abilities as a human's, so a known card is always passed on. Speech = words by any
/// channel, voice = words by sound: a species that talks by scent tells a story and does not sing. Legs and
/// lactation have no field in the card and are the human's; the body, the age and the household of a person
/// follow his species elsewhere (`we_sim::life::PersonKind`). The human card gives every ability these
/// tables grant a human.
pub(crate) fn abilities(sp: &SpeciesCaps) -> std::collections::BTreeSet<String> {
    [
        ("any", true),
        ("legs", true),
        ("lactation", true),
        ("hands", sp.has_hands()),
        ("mouth", sp.mouth),
        ("speech", sp.speech),
        ("voice", sp.voice),
    ]
    .into_iter()
    .filter(|(_, has)| *has)
    .map(|(k, _)| k.to_string())
    .collect()
}

/// How a food is cooked, if it is.
fn cook_of(t: &food::FoodThing) -> Option<&'static food::data::CookDef> {
    t.food.as_ref()?.def()?.cook.as_ref()
}

impl<S: EventStore> Engine<S> {
    /// Builds the typed facts of the act's family from the world and stages them on the
    /// family adapter for the next attempt of the actor (`MaterialFamily::stage`,
    /// `SocialFamily::stage`); the roles a material engine binds are copied into the frame
    /// (`MaterialFamily::prebind`). An act the world cannot give typed
    /// facts for is not staged and the reason recorded as a gap. `facts` are those of
    /// `own_facts`, which brings the fires and the matter near him to now.
    pub(crate) fn stage_act(
        &mut self,
        ask: StageAsk<'_>,
        af: &mut ActFrame,
        facts: &mut Facts,
    ) -> Staged {
        let acts = std::sync::Arc::clone(&self.acts);
        if ask
            .family
            .is_some_and(|f| f.as_str() == we_acts_material::common::LAND)
        {
            if let Some(site) = self.st.people.get(ask.person).map(|p| p.core.site) {
                self.read_wild(site);
            }
        }
        let mut gaps = Gaps::new();
        self.see_tools(ask.person, ask.family, ask.step_s.is_some(), facts);
        let typed = self.typed_facts(&acts.registry, &ask, af, facts, &mut gaps);
        let typed = typed.map(|(idx, mut t)| {
            match &mut t {
                Typed::Elements { frame, facts } => {
                    facts.heat_s = self.heating_time(frame, facts, self.st.now);
                }
                Typed::Food { facts: food, .. } => self.time_way(ask.person, facts, food),
                _ => {}
            }
            (idx, t)
        });
        let staged = self.put_on_stage(&acts, &ask, af, facts, typed, &mut gaps);
        self.report_gaps(gaps);
        staged
    }

    /// \[NEW\] As `stage_act`, for somebody who only looks whether he could do it: nothing of the world changes, and how long
    /// a heating takes stays open.
    pub(super) fn stage_look(
        &self,
        ask: StageAsk<'_>,
        af: &mut ActFrame,
        facts: &mut Facts,
    ) -> Staged {
        let acts = &*self.acts;
        let mut gaps = Gaps::new();
        self.see_tools(ask.person, ask.family, ask.step_s.is_some(), facts);
        let typed = self.typed_facts(&acts.registry, &ask, af, facts, &mut gaps);
        self.put_on_stage(acts, &ask, af, facts, typed, &mut gaps)
    }

    /// Who prepares food takes the pot and the knife that stand beside him, though he does not name them: what his household
    /// or nobody owns. In a scene only what he has on him or names is in reach. So at the start and in every re-check
    /// (`process_facts`): what stood beside him when he began stands there while he works.
    pub(super) fn see_tools(
        &self,
        person: PersonId,
        family: Option<&FamilyId>,
        in_scene: bool,
        facts: &mut Facts,
    ) {
        let food = family.is_some_and(|f| f.as_str() == we_acts_material::common::FOOD);
        let Some(here) = facts.place.id.filter(|_| food && !in_scene) else {
            return;
        };
        let me = ActorId::Person(person);
        let head = |p| we_sim::household::purse_head(&self.st, p).unwrap_or(p);
        let ours = |a: ActorId| a.person().is_some_and(|p| head(p) == head(person));
        let tools = &food::data().tools.tools;
        for it in self.st.items.at_place(here) {
            let id = TargetRef::Item(it.id);
            if it.hidden
                || it.state == ItemState::Broken
                || !tools.contains_key(it.spec.as_str())
                || it.owner.is_some_and(|a| !ours(a))
                || facts.entities.contains_key(&id)
                || !self.item_reach(me, it, None, Some(here))
            {
                continue;
            }
            let (open, tied) = (self.open_state(&id), self.st.attached.contains(&it.id));
            let seen = super::thing_facts(&self.acts.catalog, it, open, tied, me, false, true);
            if let Ok(seen) = seen {
                facts.entities.insert(id, seen);
            }
        }
    }

    /// The typed facts of an act of a material family and the place of the family in the registry.
    fn typed_facts(
        &self,
        reg: &super::FamilyRegistry,
        ask: &StageAsk<'_>,
        af: &ActFrame,
        facts: &Facts,
        gaps: &mut Gaps,
    ) -> Option<(usize, Typed)> {
        let fid = ask.family?;
        let of = |m: &we_acts_material::MaterialFamily| &we_acts::ActFamily::id(m) == fid;
        let idx = reg.material.iter().position(of)?;
        let (person, step_s) = (ask.person, ask.step_s);
        match self.material_typed(fid.as_str(), person, af, facts, ask.amount, step_s) {
            Ok(t) => Some((idx, t)),
            Err(why) => {
                note(gaps, "world.acts.typed", why);
                None
            }
        }
    }

    /// Stages the typed facts of a material family, or builds and stages those of a social one.
    fn put_on_stage(
        &self,
        acts: &super::ActsSetup,
        ask: &StageAsk<'_>,
        af: &mut ActFrame,
        facts: &mut Facts,
        typed: Option<(usize, Typed)>,
        gaps: &mut Gaps,
    ) -> Staged {
        let (reg, person) = (&acts.registry, ask.person);
        let Some(fid) = ask.family else {
            if ask.amount.is_some() {
                note(
                    gaps,
                    "world.acts.typed",
                    format!("{}: takes no amount", af.cls),
                );
            }
            return Staged::No;
        };
        let of = |m: &we_acts_social::family::SocialFamily| &we_acts::ActFamily::id(m) == fid;
        if let Some(idx) = reg.social.iter().position(of) {
            return self.stage_social(reg, idx, ask, af, facts, gaps);
        }
        let Some((idx, typed)) = typed else {
            return Staged::No;
        };
        if matches!(typed, Typed::Elements { .. } | Typed::Land { .. }) {
            self.act_ground_gaps(person, facts, gaps);
        }
        let fam = &reg.material[idx];
        if let Err(e) = fam.stage(&af.cls, typed) {
            note(gaps, "world.acts.stage", e);
            return Staged::No;
        }
        *af = fam.prebind(&acts.catalog, af, ActorId::Person(person), facts);
        Staged::Material { idx }
    }

    /// Reads the life of the open country around a site, once. It follows from the planet alone,
    /// so when it is read changes nothing.
    pub(crate) fn read_wild(&mut self, site: SiteId) {
        if !self.st.sites.contains(site) {
            return;
        }
        match we_sim::wild::read(&mut self.st, &self.or, site) {
            Ok(true) => {
                if let Some(s) = self.st.sites.get_mut(site) {
                    let tier = s.tech.index();
                    if let Some(w) = s.wild.as_mut().filter(|w| w.harvests <= 0.0) {
                        w.harvests = land::data::harvests_of(tier);
                    }
                }
            }
            Ok(false) => self.gap(
                "world.acts.wild",
                "no planet model: the wild life of the country is unknown",
            ),
            Err(e) => self.gap("world.acts.wild", format!("{site:?}: {e}")),
        }
    }

    /// The animals by kind at a place of this kind, as thick as they stand before what was taken there: those of the land in
    /// a field and a forest, those of the water in it and at a pier, none elsewhere or while nobody has read them.
    pub(crate) fn game_at(&self, site: SiteId, kind: PlaceKind) -> BTreeMap<String, WildStock> {
        let water = match kind {
            PlaceKind::Field | PlaceKind::Forest => false,
            PlaceKind::Water | PlaceKind::Pier => true,
            _ => return BTreeMap::new(),
        };
        let Some(s) = self.st.sites.get(site) else {
            return BTreeMap::new();
        };
        s.wild
            .as_ref()
            .map(|w| we_sim::wild::game(w, we_sim::wild::people_near(s), water))
            .unwrap_or_default()
    }

    /// A world item as a food: its key in the food table and its matter as it was last brought to
    /// (`Engine::bring_near` does that before the facts of an act are built). None when the spec is no food of the table or
    /// the thing has no matter of its own.
    pub(crate) fn food_of(&self, it: &Item) -> Option<Foodstuff> {
        let spec = it.spec.as_str();
        food::data().foods.get(spec)?;
        Some(Foodstuff {
            food: spec.to_string(),
            lump: it.lump.clone()?,
        })
    }

    /// The world items among the entities of the facts, in id order.
    pub(crate) fn seen_items<'a>(&'a self, facts: &'a Facts) -> Vec<Seen<'a>> {
        facts
            .entities
            .iter()
            .filter_map(|(id, e)| match id {
                TargetRef::Item(i) if e.kind == EntityKind::Thing => {
                    self.st.items.get(*i).map(|item| Seen { item, facts: e })
                }
                _ => None,
            })
            .collect()
    }

    /// Whether the place may have a fire the world does not know: a building may, but not a home that burns the wood of
    /// its own pile. An actor on the way is at no place, and his camp is not known either.
    pub(crate) fn fires_unknown(&self, person: PersonId, facts: &Facts) -> bool {
        let Some(here) = facts.place.id else {
            return true;
        };
        if !facts.place.indoors {
            return false;
        }
        let site = self.st.people.get(person).map(|p| p.core.site);
        let home = |s: SiteId| we_sim::fires::homes_at(&self.st, &self.or, s).contains_key(&here);
        !site.is_some_and(|s| we_sim::fires::by_wood(&self.st, s) && home(s))
    }

    /// Air temperature and relative humidity (percent) where the actor is (`place_air`).
    pub(crate) fn act_air(&self, person: PersonId, indoors: bool) -> Result<(f64, f64), NotStaged> {
        let site = self
            .st
            .people
            .get(person)
            .ok_or("the actor is not a person of the world")?
            .core
            .site;
        self.place_air(site, self.here_now(person), indoors)
    }

    /// Air temperature and relative humidity (percent) at a place: that of the room indoors
    /// (`we_sim::air::air_at`), the weather outside. Err says which is unknown; the room air is never taken from the
    /// weather outside.
    pub(super) fn place_air(
        &self,
        site: SiteId,
        place: Option<PlaceId>,
        indoors: bool,
    ) -> Result<(f64, f64), NotStaged> {
        let now = self.st.now;
        if indoors {
            let env = we_sim::air::air_at(&self.st, &self.or, site, place, now)
                .ok_or("the dwelling air is unknown (no weather)")?;
            let (Some(air), Some(rh)) = (env.air_c, env.rh) else {
                return Err("the dwelling air gives no temperature or humidity".into());
            };
            return Ok((air, (rh * 100.0).clamp(0.0, 100.0)));
        }
        let w = we_sim::sky::outside_weather(&self.st, &self.or, site, now)
            .ok_or("the weather is unknown")?;
        Ok((w.air_c, (w.rh * 100.0).clamp(0.0, 100.0)))
    }

    /// The weather and the open ground of a site now, in the outdoor light `lux`, as a scene out of doors
    /// there has them (`surround::outside_point`; the sun has no part in it). Err says what is unknown;
    /// the undecided ground is told by `act_ground_gaps`.
    pub(super) fn act_outside(
        &self,
        site: SiteId,
        lux: f64,
    ) -> Result<we_contracts::env::EnvPoint, NotStaged> {
        let now = self.st.now;
        let w = we_sim::sky::outside_weather(&self.st, &self.or, site, now)
            .ok_or("the weather is unknown")?;
        let ground = we_sim::sky::outside_ground(&self.st, &self.or, site, now)
            .ok_or("the weather is unknown")?;
        // A bare world has no terrain: its ground is level.
        let slope = match (&self.or.model, self.st.sites.get(site)) {
            (Some(_), Some(s)) => Some(
                we_sim::sky::slope_deg(&self.or, s.lat, s.lon)
                    .ok_or("the slope of the ground is unknown")?,
            ),
            _ => None,
        };
        // The point carries no pressure: an unknown one stays not a number and nobody reads it.
        let air = self
            .st
            .sites
            .get(site)
            .and_then(|s| self.or.place(&self.st, s.lat, s.lon, now));
        let hpa = air.map_or(f64::NAN, |x| 1000.0 * x.pressure_bar);
        Ok(surround::outside_point(
            &surround::sample_hour(&w, 0.0, hpa),
            lux,
            ground,
            slope,
        ))
    }

    /// Records what is undecided of the open ground an act is judged on, as a scene does
    /// (`Engine::ground_gaps`): older snow, and the mud of the rain where it could make some.
    fn act_ground_gaps(&self, person: PersonId, facts: &Facts, gaps: &mut Gaps) {
        let Some(here) = facts.place.id.filter(|_| !facts.place.indoors) else {
            return;
        };
        let Some(site) = self.st.people.get(person).map(|p| p.core.site) else {
            return;
        };
        let Some(ground) = we_sim::sky::outside_ground(&self.st, &self.or, site, self.st.now)
        else {
            return;
        };
        let kind = self
            .graphs
            .get(&site)
            .and_then(|g| g.place(here))
            .map(|p| p.kind);
        // Rain makes no mud of a pavement.
        let earth =
            kind.and_then(soil_of) != Some(false) || self.place_is_water(person, Some(here));
        if ground.mud_unknown && earth {
            note(gaps, we_sim::sky::MUD_GAP, ACT_MUD_ABOUT);
        }
        if ground.snow_unknown {
            note(gaps, we_sim::sky::SNOW_GAP, ACT_SNOW_ABOUT);
        }
    }

    /// The light at a place of a site now, lx (`we_sim::sky::light_in`).
    pub(crate) fn lux_at(&self, site: SiteId, here: Option<PlaceId>) -> Option<f64> {
        we_sim::sky::light_in(&self.st, &self.or, site, here, self.st.now)
    }

    /// The light on somebody in a running scene, lx: that of the scene and of its flames where he stands. None = the
    /// light of the scene is unknown.
    pub(crate) fn scene_lux(&self, run: &crate::scene::SceneRun, who: ActorId) -> Option<f64> {
        let env = run.scene.lux()?;
        let near = run
            .scene
            .actors
            .get(&who)
            .and_then(|a| a.pos)
            .map_or(0.0, |p| we_links::fire::flame_lux_at(&run.scene, p));
        Some(env + near)
    }

    /// Whether a thing was whetted (the core class `sharpen` or `craft.sharpen`) and not dulled since.
    pub(crate) fn is_sharp(&self, item: we_core::id::ItemId) -> bool {
        self.open_state(&TargetRef::Item(item))
            .is_some_and(|k| k.as_str() == SHARPENED)
    }

    /// The light where somebody is now, lx (`we_sim::sky::light_on`).
    pub(crate) fn act_lux(&self, person: PersonId) -> Option<f64> {
        we_sim::sky::light_on(&self.st, &self.or, person, self.st.now)
    }

    /// The fire of a place, while it burns with a flame.
    pub(crate) fn lit_fire_at(&self, place: Option<PlaceId>) -> Option<&we_sim::fires::Fire> {
        we_sim::fires::fire_at(&self.st, place?).filter(|f| f.lit())
    }

    /// Salt of the open water of a site, g/kg. None without a planet, or when no water is found near the site.
    fn open_water_salt(&self, site: SiteId) -> Option<f64> {
        let planet = &self.or.model.as_ref()?.planet;
        let s = self.st.sites.get(site)?;
        let sea = match surround::hydro_of(planet, s.lat, s.lon)?.kind? {
            WaterKind::River => return Some(0.0),
            kind => kind == WaterKind::Sea,
        };
        Some(planet.open_water_salt(planet.nearest(s.lat, s.lon), sea))
    }

    /// Is the place open water (the water place of a site)?
    pub(crate) fn place_is_water(&self, person: PersonId, place: Option<PlaceId>) -> bool {
        let Some(here) = place else { return false };
        let Some(p) = self.st.people.get(person) else {
            return false;
        };
        self.graphs
            .get(&p.core.site)
            .and_then(|g| g.place(here))
            .is_some_and(|pl| {
                pl.kind == we_contracts::scales::PlaceKind::Water
                    || pl.medium == we_contracts::scales::PlaceMedium::Water
            })
    }

    /// Typed facts of a food act (s12 3.1.1): the actor from the body facts, the things from
    /// the world items the act sees (food and its matter, tool row, where, mass, owner), the place from
    /// the weather, the light and the place graph, the heat from the lit things and the fire an act
    /// lit there, and the way it is cooked by with its time (`find_way`). `amount`: a mass or a share,
    /// for the classes that eat, drink and pour.
    pub(crate) fn food_typed(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &Facts,
        amount: Option<&Quantity>,
        step_s: Option<f64>,
    ) -> Result<Typed, NotStaged> {
        let d = food::data();
        let Some(c) = d.classes.get(cls) else {
            return Err(format!("food.{cls}: not a class of the food table"));
        };
        let amount = match amount {
            None => None,
            Some(q) if ["eat", "drink", "feed", "give_drink", "pour"].contains(&cls) => {
                let mass = q.kg().map(food::Amount::Kg);
                Some(
                    mass.or_else(|| q.share().map(food::Amount::Share))
                        .ok_or_else(|| format!("food.{cls}: the amount is no mass and no share"))?,
                )
            }
            Some(_) => return Err(format!("food.{cls}: takes no amount")),
        };
        if cls == "drink" && role_entity(af, Role::Patient).is_none() {
            match amount {
                Some(food::Amount::Share(_)) => {
                    return Err(format!("food.{cls}: a share of nothing named"))
                }
                Some(food::Amount::Kg(kg)) if kg > MAX_DRINK_KG => {
                    return Err(format!("food.{cls}: more than one can drink at once"))
                }
                _ => {}
            }
        }
        // Facts the world does not hold.
        if c.need.beast_milk || c.need.recipient || c.need.infant {
            return Err(format!(
                "food.{cls}: fed beings, infants and milk animals are not modelled"
            ));
        }
        if c.need.lactating {
            return Err(format!("food.{cls}: lactation is not modelled"));
        }
        let me = ActorId::Person(person);
        let b = &facts.body;
        let sp = &facts.species;
        let mut actor = food::FoodActor::human(me);
        actor.alive = self.st.people.get(person).is_some_and(|p| p.core.alive);
        actor.awake = b.conscious && !b.asleep;
        actor.hands = sp.hands;
        actor.hands_free = b.free_hands;
        actor.mouth = sp.mouth;
        actor.pace = facts.tempo();
        actor.craft = facts
            .skills
            .get(&we_core::scale::SkillId::CRAFT)
            .copied()
            .unwrap_or(0.0);
        actor.cold_hands = b.cold_hands;
        // The menu scale 0..9 of the food family from the need levels 0..1.
        actor.hunger = facts.needs.hunger * 9.0;
        actor.thirst = facts.needs.thirst * 9.0;
        actor.room_kcal = we_sim::effects::meal_room_kcal(&self.st, &self.or, person, self.st.now);
        // The human rule for the human card and for a people that eats everything; a species the biosphere
        // does not list was told by `species_caps_of`.
        actor.diet = self
            .native_of(person)
            .map(|p| p.diet.to_string())
            .filter(|d| d != "omnivore");
        actor.poison = self.food_poison(person);
        let mut ff = food::FoodFacts::new(actor);
        ff.now_min = self.st.now.minute().0;
        ff.step_s = step_s;
        let mut heat = Vec::new();
        for s in self.seen_items(facts) {
            let it = s.item;
            let key = it.spec.as_str();
            let stuff = self.food_of(it);
            // A broken thing is no working tool (a snapped knife does not cut): the food engine
            // reads the tool row only, so the item state decides here (REQ-ACTS-MAT-5).
            let tool = (it.state != ItemState::Broken && d.tools.tools.contains_key(key))
                .then(|| key.to_string());
            if it.kind == ItemKind::Food && stuff.is_none() {
                return Err(format!(
                    "food.{cls}: {key} has no row in the food table or no matter of its own"
                ));
            }
            if it.state == ItemState::Lit && d.tools.heat_modes.contains_key(key) {
                heat.push(food::HeatSrc {
                    kind: key.to_string(),
                    lit: true,
                });
            }
            let at = if s.facts.held {
                food::Where::Hand
            } else if s.facts.reach {
                food::Where::Near
            } else {
                food::Where::Far
            };
            let id = TargetRef::Item(it.id);
            ff.things.push(food::FoodThing {
                grips: hands_on(facts, &id),
                id,
                food: stuff,
                tool,
                at,
                mass_kg: Some(it.mass_kg),
                count: 1,
                owner: it.owner,
            });
        }
        // The water in the vessels at hand is where they are.
        for i in 0..ff.things.len() {
            let (vessel, at) = (&ff.things[i].id, ff.things[i].at);
            let water = match vessel {
                TargetRef::Item(v) => we_sim::vessel::water_in(&self.st, *v),
                _ => None,
            };
            let Some(it) = water.and_then(|w| self.st.items.get(w.item)) else {
                continue;
            };
            let id = TargetRef::Item(it.id);
            if ff.things.iter().all(|t| t.id != id) {
                ff.things.push(food::FoodThing {
                    grips: ff.things[i].grips,
                    id,
                    food: self.food_of(it),
                    tool: None,
                    at,
                    mass_kg: Some(it.mass_kg),
                    count: 1,
                    owner: it.owner,
                });
            }
        }
        let indoors = facts.place.indoors;
        let here = facts.place.id;
        if self.lit_fire_at(here).is_some() {
            heat.push(food::HeatSrc {
                kind: ACT_FIRE.to_string(),
                lit: true,
            });
        }
        let serves = |h: &food::HeatSrc| {
            d.tools
                .heat_modes
                .get(&h.kind)
                .is_some_and(|modes| modes.iter().any(|m| c.need.heat.contains(m)))
        };
        if !c.need.heat.is_empty() && !heat.iter().any(serves) && self.fires_unknown(person, facts)
        {
            return Err(format!("food.{cls}: {NO_HEARTH}"));
        }
        let (air_c, rh_pct) = self
            .act_air(person, indoors)
            .map_err(|why| format!("food.{cls}: {why}"))?;
        let Some(lux) = facts.place.lux.or_else(|| self.act_lux(person)) else {
            return Err(format!("food.{cls}: the light is unknown"));
        };
        if c.need.surface
            && !ff
                .things
                .iter()
                .any(|t| t.at.reach() && t.caps().iter().any(|k| k == "surface"))
        {
            return Err(format!(
                "food.{cls}: work surfaces of a place are not modelled"
            ));
        }
        // Dry means no precipitation at all: `place.rain` is the rain part alone, and snow falls from
        // a clouded sky too. Outdoors the weather is known here (`act_air` needs it).
        let site = self
            .st
            .people
            .get(person)
            .ok_or("the actor is not a person of the world")?
            .core
            .site;
        let dry =
            we_sim::sky::outside_weather(&self.st, &self.or, site, self.st.now).is_some_and(|w| {
                let (rain, snow) = we_sim::sky::rain_and_snow(&w);
                rain + snow <= 0.0
            });
        let water = self.place_is_water(person, here);
        let drinkable_thing = ff.things.iter().any(|t| {
            t.at.reach()
                && t.food
                    .as_ref()
                    .is_some_and(|s| s.keys().iter().any(|k| k == "drinkable"))
        });
        // Drinking from the place itself: is its water fresh or salt?
        let from_place =
            cls == "drink" && water && role_entity(af, Role::Patient).is_none() && !drinkable_thing;
        let salt_water = if from_place {
            let salt = self.open_water_salt(site).ok_or_else(|| {
                format!("food.{cls}: whether the water of the place is fresh or salt is not known")
            })?;
            salt > we_body::needs::KIDNEYS_BEAR_SALT
        } else {
            false
        };
        ff.place = food::FoodPlace {
            id: here.map(TargetRef::Place),
            water,
            salt_water,
            water_clean: we_sim::illness::water_fouled(&self.st, site, self.st.now).is_none(),
            air_c,
            rh_pct,
            sun: !indoors && dry && lux >= SUN_LUX,
            lux,
            heat,
            ..food::FoodPlace::default()
        };
        // Who names the vessel means the water in it.
        let in_vessel = |t: TargetRef| match t {
            TargetRef::Item(i) if ["drink", "pour", "give_drink"].contains(&cls) => {
                let water = we_sim::vessel::water_in(&self.st, i);
                TargetRef::Item(water.map_or(i, |w| w.item))
            }
            t => t,
        };
        let mut frame = food::FoodFrame::new(cls);
        frame.amount = amount;
        for r in [
            Role::Patient,
            Role::Instrument,
            Role::Material,
            Role::Destination,
            Role::Source,
            Role::Recipient,
        ] {
            if let Some(mut e) = role_entity(af, r) {
                if matches!(r, Role::Patient | Role::Source) {
                    e = in_vessel(e);
                }
                frame.roles.insert(r, food::Bind::Entity(e));
            }
        }
        self.find_way(c, site, (here, indoors), &frame, &mut ff)?;
        Ok(Typed::Food { frame, facts: ff })
    }

    /// Finds the way a cooking is done by and how long that takes, as everybody knows it (`larder::known_time`): the act is
    /// judged as if each way did, the one it comes to is looked up, and where it does not get the food done here the next is
    /// taken. So nothing is asked about a way that nobody would take. A pair that is missing never gets there.
    fn find_way(
        &self,
        c: &food::data::FoodClass,
        site: SiteId,
        (here, indoors): (Option<PlaceId>, bool),
        frame: &food::FoodFrame,
        ff: &mut food::FoodFacts,
    ) -> Result<(), NotStaged> {
        let classes = &food::data().classes;
        let method = |k: &str| classes.get(k).and_then(|c| c.method.clone());
        let through = c.resolve.iter().filter_map(|k| method(k));
        let ways: BTreeSet<String> = c.method.clone().into_iter().chain(through).collect();
        if ways.is_empty() {
            return Ok(());
        }
        if self.or.matter.is_none() {
            return Err("food: no laws of matter are described".to_string());
        }
        let air = self
            .cooking_air(site, here, indoors)
            .ok_or("food: the air is unknown")?;
        for t in &ff.things {
            let by = |w: &&String| cook_of(t).is_some_and(|k| k.ways.contains(*w));
            let open = ways.iter().filter(by);
            ff.heat_s
                .extend(open.map(|w| ((t.id.clone(), w.clone()), 0.0)));
        }
        let mut known = None;
        while let Ok(v) = food::judge(frame, ff) {
            let patient = v.frame.get(Role::Patient).cloned();
            let Some(pair) = patient.zip(method(&v.class)) else {
                break;
            };
            let long = ff.thing(&pair.0).and_then(|t| {
                let spec = SpecKey::new(t.food.as_ref()?.food.as_str()).ok()?;
                let kelvin = cook_of(t)?.core_c + ZERO_C_K;
                we_sim::larder::known_time(&self.or, &spec, &pair.1, &air, kelvin)
            });
            if let Some(s) = long {
                known = Some((pair, s));
                break;
            }
            ff.heat_s.remove(&pair);
        }
        ff.heat_s = known.into_iter().collect();
        Ok(())
    }

    /// How long the very piece that is cooked now takes by the way that was found, as the laws of matter tell it. Where
    /// they give no time he goes by what everybody knows.
    fn time_way(&self, person: PersonId, at: &Facts, ff: &mut food::FoodFacts) {
        let (Some(matter), Some(p)) = (&self.or.matter, self.st.people.get(person)) else {
            return;
        };
        if ff.heat_s.is_empty() {
            return;
        }
        let Some(air) = self.cooking_air(p.core.site, at.place.id, at.place.indoors) else {
            return;
        };
        let times = ff.heat_s.keys().filter_map(|(id, way)| {
            let t = ff.thing(id)?;
            let fs = t.food.as_ref()?;
            let lot = Lot {
                spec: SpecKey::new(fs.food.as_str()).ok()?,
                pieces: 1.0,
                lump: fs.lump.clone(),
                along_h: None,
            };
            let kelvin = cook_of(t)?.core_c + ZERO_C_K;
            let s = matter.seconds_to(&lot, way, &air, kelvin)?;
            Some(((id.clone(), way.clone()), s))
        });
        let times: Vec<_> = times.collect();
        ff.heat_s.extend(times);
    }

    /// The air in which somebody cooks now: that of the room indoors, else that of the weather.
    fn cooking_air(&self, site: SiteId, room: Option<PlaceId>, indoors: bool) -> Option<RoomAir> {
        let now = self.st.now;
        if indoors {
            return we_sim::sky::room_air(&self.st, &self.or, site, room, now);
        }
        let s = self.st.sites.get(site)?;
        let w = we_sim::sky::outside_weather(&self.st, &self.or, site, now)?;
        let planet = self.or.model.as_ref();
        let out = RoomAir {
            kelvin: w.air_c + ZERO_C_K,
            vapour_kpa: w.rh.clamp(0.0, 1.0) * we_body::thermal::p_sat_kpa(w.air_c),
            wind: w.wind_m_s,
            place: self.or.place(&self.st, s.lat, s.lon, now)?,
            life: s.population > 0
                || planet.is_some_and(|m| m.biosphere.is_some() || m.conditions.has_life),
        };
        (out.kelvin.is_finite() && out.vapour_kpa.is_finite() && out.wind.is_finite())
            .then_some(out)
    }

    /// The last food poisoning of a person as the food family reads it, on the clock of the world; None = none.
    fn food_poison(&self, person: PersonId) -> Option<FoodPoison> {
        let now = self.st.now;
        let p = self.st.people.get(person)?;
        let c = p.body.as_ref()?.latest_poisoning()?;
        // From the body's clock to the world's.
        let ago = p.body_min(now).map_or(0.0, |m| m - c.from_min);
        Some(FoodPoison {
            agent: if c.spoiled {
                PoisonAgent::Spoiled
            } else {
                PoisonAgent::Raw
            },
            severity: if c.severe {
                PoisonSeverity::Severe
            } else {
                PoisonSeverity::Mild
            },
            onset_min: c.onset_min as i64,
            duration_min: c.duration_min as i64,
            fluid_ml: c.fluid_ml,
            from_min: now.minute().0 - ago.floor() as i64,
            food: c.food.clone(),
        })
    }

    /// The capacities of the actor's body relative to the reference adult (1.0), None without
    /// a body.
    pub(crate) fn body_caps(&self, person: PersonId) -> Option<we_checks::actor::Capacities> {
        let b = self.st.people.get(person)?.body.as_ref()?;
        let ctx = self.st.step_ctx(person, self.st.now);
        Some(b.caps(&ctx, &self.or.body))
    }

    /// The body and place flags the world knows, under the precondition keys the body-care,
    /// trades and play/art/faith tables share (s12 3.2.1: a key left out is unknown and never
    /// forbids).
    pub(crate) fn known_flags(&self, person: PersonId, facts: &Facts) -> BTreeMap<String, bool> {
        let b = &facts.body;
        let alive = self.st.people.get(person).is_some_and(|p| p.core.alive);
        let in_water = b.posture == we_contracts::scales::CoarsePosture::InWater;
        [
            ("alive", alive),
            ("awake", !b.asleep),
            ("conscious", b.conscious),
            ("not_in_water", !in_water),
            ("light", facts.place.lux_ok),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
    }

    /// The entities the act sees (s11 Facts entities): what the actor holds and the role
    /// targets bound to what the person perceives.
    pub(crate) fn visible_of(facts: &Facts) -> std::collections::BTreeSet<TargetRef> {
        facts.entities.keys().cloned().collect()
    }

    /// Typed facts of a craft act (s12 3.3.1): the actor from the body (hand fitness and lifting
    /// strength scaled from the family's reference human by the body capacities), the things in
    /// reach from the item records, the place from the light, the place graph, the lit things and the
    /// fire an act lit there. `amount`: how many pieces to make (one when none is named).
    pub(crate) fn craft_typed(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &Facts,
        amount: Option<&Quantity>,
    ) -> Result<Typed, NotStaged> {
        use we_acts_material::craft::{
            self, CraftActor, CraftFacts, CraftFrame, CraftPlace, CraftThing,
        };
        if !craft::data().actions.classes.contains_key(cls) {
            return Err(format!("craft.{cls}: not a class of the craft table"));
        }
        let me = ActorId::Person(person);
        let b = &facts.body;
        let sp = &facts.species;
        let Some(caps) = self.body_caps(person) else {
            return Err(format!("craft.{cls}: the actor has no body"));
        };
        let mut a = CraftActor::human(me);
        a.able = self.st.people.get(person).is_some_and(|p| p.core.alive) && b.conscious;
        a.awake = !b.asleep;
        a.manip = Vec::new();
        if sp.hands > 0 {
            a.manip.push("hands".into());
        }
        if sp.mouth {
            a.manip.push("teeth".into());
        }
        a.hands_total = sp.hands;
        a.fine = caps.fine.clamp(0.0, 1.0);
        a.fine_ok = sp.fine;
        a.lift_kg = b.lift_kg.unwrap_or(a.lift_kg * caps.strength.max(0.0));
        a.in_water = b.posture == we_contracts::scales::CoarsePosture::InWater;
        a.exhausted = b.tired.min(4);
        a.skill = facts
            .skills
            .get(&we_core::scale::SkillId::CRAFT)
            .copied()
            .unwrap_or(0.0);
        let mut cf = CraftFacts::new(a);
        let mut heat = self
            .lit_fire_at(facts.place.id)
            .and_then(|_| CraftPlace::heat_of(ACT_FIRE));
        let mut bellows = false;
        for s in self.seen_items(facts) {
            if !s.facts.reach {
                continue;
            }
            let it = s.item;
            let key = it.spec.as_str();
            let mut t = CraftThing::of(TargetRef::Item(it.id), key, it.mass_kg);
            if let Some(made) = &it.made {
                t = t.made_of(&made.mat, made.work);
            }
            t.in_hand = s.facts.held;
            t.broken = it.state == ItemState::Broken;
            t.wet = it.state == ItemState::Wet;
            t.owner = it.owner;
            t.grips = it.grips.max(1);
            // Whetted (the core class `sharpen` or `craft.sharpen`): the craft engine lifts the caps of a sharp thing.
            if self.is_sharp(it.id) {
                t.marks.insert("sharp".into());
            }
            if it.state == ItemState::Lit {
                if let Some(c) = CraftPlace::heat_of(key) {
                    heat = Some(heat.map_or(c, |h: f64| h.max(c)));
                }
            }
            bellows |= key == "bellows" && it.state != ItemState::Broken;
            cf.things.push(t);
        }
        let lux = facts
            .place
            .lux
            .or_else(|| self.act_lux(person))
            .ok_or_else(|| format!("craft.{cls}: the light is unknown"))?;
        cf.place = CraftPlace {
            id: facts.place.id.map(TargetRef::Place),
            heat_c: heat,
            water: self.place_is_water(person, facts.place.id),
            surface: None,
            ground: None,
            // The work is seen by the eyes of his own species.
            lux: Some(self.work_lux(person, lux)),
            room_m2: None,
            bellows,
        };
        let mut frame = CraftFrame::class(cls);
        if let Some(q) = amount {
            frame.amount = q
                .count()
                .ok_or_else(|| format!("craft.{cls}: the amount is no number of pieces"))?;
        }
        frame.patient = role_entity(af, Role::Patient);
        frame.instrument = role_entity(af, Role::Instrument);
        frame.material = role_entity(af, Role::Material).into_iter().collect();
        // The forge of a building is not in the world: an act that needs more heat than the lit things in reach and the
        // fire of the place give is left to the generic path there.
        if let Err(r) = craft::judge(&frame, &cf) {
            if matches!(r.code.as_str(), "place.no_heat" | "place.heat_low")
                && self.fires_unknown(person, facts)
            {
                return Err(format!("craft.{cls}: {NO_HEARTH}"));
            }
        }
        Ok(Typed::Craft { frame, facts: cf })
    }

    /// Typed facts of a body-care act (s12 3.2.1). The things the act needs are named in the
    /// body-care vocabulary ("cloth", "blade", "water"), which the item records do not carry:
    /// `have` and the place props stay unknown (never forbidding), the rest comes from the body
    /// and the species card ([`abilities`]).
    pub(crate) fn body_care_typed(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &Facts,
        step_s: Option<f64>,
    ) -> Result<Typed, NotStaged> {
        use we_acts_material::body_care::{self, BcFacts, BcFrame};
        let mut frame = BcFrame::new(cls);
        if !body_care::data().classes.contains_key(&frame.class) {
            return Err(format!(
                "body_care.{cls}: not a class of the body-care table"
            ));
        }
        let mut x = BcFacts::new(ActorId::Person(person));
        x.caps = Some(abilities(&facts.species));
        x.flags = self.known_flags(person, facts);
        let patient_person = role_entity(af, Role::Patient)
            .and_then(|e| match e {
                TargetRef::Actor(a) | TargetRef::Part(a, _) => a.person(),
                _ => None,
            })
            .unwrap_or(person);
        if let Some(pb) = self
            .st
            .people
            .get(patient_person)
            .and_then(|p| p.body.as_ref())
        {
            let alive = self
                .st
                .people
                .get(patient_person)
                .is_some_and(|p| p.core.alive)
                && pb.vit.alive;
            let has_wound = pb.wounds.iter().any(|w| w.healed < 1.0);
            let still = pb.vit.unconscious()
                || pb.asleep()
                || pb.posture.is_lying()
                || matches!(
                    pb.posture,
                    we_contracts::scales::Posture::Sit | we_contracts::scales::Posture::Kneel
                );
            let can_swallow = alive
                && pb.vit.conscious()
                && matches!(
                    pb.airway,
                    we_body::types::AirwayState::Normal | we_body::types::AirwayState::Coughing
                );
            for (k, v) in [
                ("patient_has_wound", has_wound),
                ("patient_alive", alive),
                ("patient_conscious", pb.vit.conscious()),
                ("patient_asleep", pb.asleep()),
                ("patient_still", still),
                ("patient_unconscious", pb.vit.unconscious()),
                ("patient_can_swallow", can_swallow),
            ] {
                x.flags.insert(k.to_string(), v);
            }
        }
        // Things in reach mapped to the body-care vocabulary (s12 3.2.1): specs and their role synonyms.
        let table = self.or.body.cfg.substances.as_ref();
        let mut have = std::collections::BTreeSet::new();
        for s in self.seen_items(facts) {
            if !s.facts.reach || s.item.state == ItemState::Broken {
                continue;
            }
            let spec = s.item.spec.as_str();
            have.insert(spec.to_string());
            match spec {
                "bandage" => {
                    have.insert("bandage_cloth".into());
                }
                "rag" | "cloth" => {
                    have.insert("cloth".into());
                    have.insert("bandage_cloth".into());
                }
                "rope" | "cord" => {
                    have.insert("cord".into());
                }
                "needle" => {}
                "knife" | "blade" => {
                    have.insert("blade".into());
                    have.insert("metal".into());
                }
                "plank" => {
                    have.insert("board".into());
                }
                "boiled_water" => {
                    have.insert("water".into());
                }
                _ => {}
            }
            if let Some(sub) = table.and_then(|t| t.get(spec)) {
                use we_contracts::substances::SubstanceUse as U;
                match sub {
                    U::Drug { .. } => {
                        have.insert("drug".into());
                    }
                    U::Antidote { .. } => {
                        have.insert("antidote".into());
                    }
                    U::Drink { .. } => {}
                }
            }
        }
        x.have = Some(have);
        x.hands_free = Some(usable_hands(af, facts));
        x.visible = Some(Self::visible_of(facts));
        x.place_id = facts.place.id.map(TargetRef::Place);
        x.tempo = facts.tempo();
        x.step_min = step_s.map(|s| s / 60.0);
        for (r, k) in [
            (Role::Patient, "patient"),
            (Role::Instrument, "instrument"),
            (Role::Material, "material"),
            (Role::Place, "place"),
        ] {
            if let Some(e) = role_entity(af, r) {
                frame.roles.insert(k.to_string(), e);
            }
        }
        Ok(Typed::BodyCare { frame, facts: x })
    }

    /// Typed facts of a trades act (s12 3.4.1): like body care, the abilities of the species, the
    /// body flags, the people at the place and the roles; the trades vocabulary of tools, places
    /// and domains, rights and consent stay unknown (never forbidding). `amount`: how many times or pieces, for
    /// a class whose table row scales.
    pub(crate) fn trades_typed(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &Facts,
        amount: Option<&Quantity>,
        step_s: Option<f64>,
    ) -> Result<Typed, NotStaged> {
        use we_acts_material::trades::{self, TradesFacts};
        let mut roles = BTreeMap::new();
        for (r, k) in [
            (Role::Patient, "patient"),
            (Role::Instrument, "instrument"),
            (Role::Material, "material"),
            (Role::Recipient, "recipient"),
            (Role::Destination, "destination"),
            (Role::Source, "source"),
        ] {
            if let Some(e) = role_entity(af, r) {
                roles.insert(k.to_string(), e);
            }
        }
        let Some(frame) = trades::frame(cls, roles, None) else {
            return Err(format!("trades.{cls}: not a class of the trades table"));
        };
        let me = ActorId::Person(person);
        let mut x = TradesFacts::new(me);
        x.caps = Some(abilities(&facts.species));
        x.flags = self.known_flags(person, facts);
        x.hands_free = Some(usable_hands(af, facts));
        x.visible = Some(Self::visible_of(facts));
        x.place_id = facts.place.id.map(TargetRef::Place);
        x.people = facts.place.id.map(|here| {
            self.who_is_at(here)
                .into_iter()
                .map(ActorId::Person)
                .filter(|a| *a != me)
                .map(TargetRef::Actor)
                .collect()
        });
        x.mass_kg = Some(
            self.seen_items(facts)
                .into_iter()
                .filter(|s| s.facts.reach)
                .map(|s| (TargetRef::Item(s.item.id), s.item.mass_kg))
                .collect(),
        );
        if let Some(q) = amount {
            let scales = trades::data().classes.get(cls).is_some_and(|c| c.scale);
            let n = q
                .count()
                .filter(|_| scales)
                .ok_or_else(|| format!("trades.{cls}: takes no such amount"))?;
            x.amount = f64::from(n);
        }
        x.tempo = facts.tempo();
        x.step_min = step_s.map(|s| s / 60.0);
        Ok(Typed::Trades { frame, facts: x })
    }

    /// The sheaves a threshing takes and the lot of the land store that says what grain is in them:
    /// the sheaves named, else the first ones on the actor or lying at the place whose lot is known; those in
    /// an open container there are at hand too.
    /// None: nothing to thresh here (the engine refuses). Err: another thing was named, or the lots
    /// of the place have no sheaves any more (burnt, carried off), or nothing says what grain it is.
    fn threshed(
        &self,
        person: PersonId,
        here: PlaceId,
        named: Option<TargetRef>,
    ) -> Result<Option<(&Item, u64)>, NotStaged> {
        let id = FamilyId::new(we_acts_material::common::LAND).map_err(|e| e.to_string())?;
        let fam = self
            .acts
            .registry
            .material_of(&id)
            .ok_or("the land family is not registered")?;
        let lots: Vec<(u64, land::Lot)> = fam.with_land(|s| {
            s.lots
                .iter()
                .filter(|(_, l)| l.grain_kg > 0.0)
                .map(|(k, l)| (*k, l.clone()))
                .collect()
        });
        let direct: Vec<&Item> = self
            .st
            .items
            .on(ActorId::Person(person))
            .into_iter()
            .chain(self.st.items.at_place(here))
            .collect();
        let shut = |c: &Item| {
            self.st.locked.contains(&c.id)
                || self
                    .open_state(&TargetRef::Item(c.id))
                    .is_some_and(|k| ["closed", "locked"].contains(&k.as_str()))
        };
        let within: Vec<&Item> = direct
            .iter()
            .filter(|c| !shut(c))
            .flat_map(|c| self.st.items.inside(c.id))
            .collect();
        let mut sheaves = direct
            .into_iter()
            .chain(within)
            .filter(|it| it.spec.as_str() == SHEAVES);
        let unknown = "nothing says what grain is in the sheaves";
        if let Some(named) = named {
            let it = sheaves
                .find(|it| TargetRef::Item(it.id) == named)
                .ok_or("the patient named is no sheaves at hand")?;
            return Ok(Some((it, lot_of(it, &lots, here).ok_or(unknown)?)));
        }
        let mut seen = false;
        for it in sheaves.filter(|it| !it.hidden) {
            seen = true;
            if let Some(lot) = lot_of(it, &lots, here) {
                return Ok(Some((it, lot)));
            }
        }
        if seen {
            return Err(unknown.into());
        }
        if lots.iter().any(|(_, l)| l.place == TargetRef::Place(here)) {
            return Err("the sheaves reaped here are gone".into());
        }
        Ok(None)
    }

    /// Typed facts of a land act (s12 3.6.1). The plots, lots and traps live in the land store,
    /// which is the family state of `WorldState.acts` (saved with the world, ticked by the day
    /// upkeep). The world stages the field work it holds every fact for: plow, sow, plant,
    /// weed, reap and thresh, and what the wild country gives: gather, hunt, set_trap, check_trap, fish and
    /// butcher. The actor from the body facts and capacities, his hands as the act can
    /// use them (`usable_hands`: a hand that holds the seed he names can sow it), the things held
    /// and in reach from the item records (a broken one is no working tool, DECISIONS 40), the place
    /// from the place graph (a field has soil, a room, a street or open water has none), the air
    /// (`act_air`), the rain and snow that fall on him there with the ground of the site (`act_outside`: snow, mud on
    /// soil) and the light. Ground under a flood deeper than the ankle is water. Threshing takes the
    /// sheaves at hand (`threshed`). The wild animals and the fish are those of the country around the site
    /// (`game_at`) with the weights this planet gives them; a hunter who names nothing meets them by chance
    /// (`beasts_met`), another goes for the one he names. A butcher has the carcasses lying at the place at hand, or the dead thing he names.
    /// The trees and the grass are those that stand on the ground of the place (`Engine::growth_at`). The animals that people
    /// keep are those standing there (`Engine::kept_at`), and a plough is drawn by one of them in harness. The beast
    /// classes and a soil the world does not know (a yard, a forest) take the generic path with a gap. So does a plot class on a
    /// patient that is not the ground he stands on, and threshing of a thing that is no sheaves: nothing
    /// is ever put in the place of what he named.
    pub(crate) fn land_typed(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &Facts,
        step_s: Option<f64>,
    ) -> Result<Typed, NotStaged> {
        use we_acts_material::land::{LaActor, LaFacts, LaFrame, LaItem, LaPlace, LaRef};
        let d = land::data();
        let Some(c) = d.classes.get(cls) else {
            return Err(format!("land_animals.{cls}: not a class of the land table"));
        };
        if !LAND_STAGED.contains(&cls) {
            return Err(format!("land_animals.{cls}: not staged by the world"));
        }
        let me = ActorId::Person(person);
        let b = &facts.body;
        let sp = &facts.species;
        let Some(caps) = self.body_caps(person) else {
            return Err(format!("land_animals.{cls}: the actor has no body"));
        };
        let mut a = LaActor::human(me);
        a.alive = self.st.people.get(person).is_some_and(|p| p.core.alive);
        a.conscious = b.conscious;
        a.asleep = b.asleep;
        a.hands = sp.hands;
        a.free_hands = usable_hands(af, facts);
        // The grip of the species (human 1.0) and the reference adult's 40 kg, scaled by the body's strength.
        a.grip = (sp.grip * caps.strength).clamp(0.0, 1.0);
        a.grip_kg *= caps.strength.max(0.0);
        a.posture = b.posture.key().to_string();
        a.pain = b.pain.clamp(0.0, 1.0);
        a.speed_mult = facts.tempo();
        a.skills = facts
            .skills
            .iter()
            .filter_map(|(id, v)| id.builtin_name().map(|n| (n.to_string(), *v)))
            .collect();
        let Some(here) = facts.place.id else {
            return Err(format!("land_animals.{cls}: the actor is at no place"));
        };
        let site = self
            .st
            .people
            .get(person)
            .ok_or("the actor is not a person of the world")?
            .core
            .site;
        let Some(pl) = self.graphs.get(&site).and_then(|g| g.place(here)) else {
            return Err(format!(
                "land_animals.{cls}: {here:?} is not in the place graph"
            ));
        };
        let soil = soil_of(pl.kind);
        if c.place.needs.as_deref() == Some("soil") && soil.is_none() {
            return Err(format!(
                "land_animals.{cls}: the soil of a {} is not modelled",
                pl.kind.key()
            ));
        }
        let indoors = facts.place.indoors;
        let (t_c, _) = self
            .act_air(person, indoors)
            .map_err(|why| format!("land_animals.{cls}: {why}"))?;
        let lux = facts
            .place
            .lux
            .or_else(|| self.act_lux(person))
            .ok_or_else(|| format!("land_animals.{cls}: the light is unknown"))?;
        // The weather and the ground of a scene out of doors; under a roof nothing falls.
        let out = self
            .act_outside(site, lux)
            .map_err(|why| format!("land_animals.{cls}: {why}"))?;
        let (rain_mm, snow_mm) = if indoors {
            (0.0, 0.0)
        } else {
            (out.rain_mm, out.snow_mm)
        };
        let surface = match out.ground.surface {
            _ if indoors => None,
            Surface::Snow => Some("snow"),
            // Rain makes no mud of a pavement.
            Surface::Mud if soil != Some(false) => Some("mud"),
            // Nothing the acts read is known to lie there.
            _ => None,
        };
        // Under water deeper than the ankle there is no field to work.
        let flooded = we_sim::flood::at(&self.st, site, here, self.st.now).is_some_and(|w| {
            use we_contracts::env::{wade_level, SWIM_DEPTH_FRAC};
            use we_contracts::scales::WadeLevel;
            !matches!(
                wade_level(w.depth_m, crate::upkeep::DEFAULT_HEIGHT_M, SWIM_DEPTH_FRAC),
                Some(WadeLevel::Dry | WadeLevel::Ankle)
            )
        });
        let medium = if flooded {
            we_contracts::scales::PlaceMedium::Water
        } else {
            pl.medium
        };
        let day = self
            .st
            .now
            .minute()
            .0
            .div_euclid(we_core::time::STD_DAY_MINUTES);
        let wild_class = WILD_CLASSES.contains(&cls);
        let game = self.game_at(site, pl.kind);
        let open_land = matches!(pl.kind, PlaceKind::Field | PlaceKind::Forest);
        let wild_biome = || {
            self.st
                .sites
                .get(site)?
                .wild
                .as_ref()?
                .biome
                .filter(|_| open_land)
                .map(|b| b.key().to_string())
        };
        let biome = (pl.biome.as_ref())
            .map(|k| k.as_str().to_string())
            .or_else(wild_biome);
        // What grows in the country grows on its open land; on worked ground there is what was sown.
        let no_flora = BTreeMap::new();
        let flora = (self.st.sites.get(site))
            .and_then(|s| s.wild.as_ref())
            .map_or(&no_flora, |w| &w.flora);
        let tree_m = land::data::tree_m(flora);
        let (trees, grass) = self.growth_at(here, pl.area_m2, tree_m);
        let wet_days = if wild_class {
            self.wet_days(here, day)
        } else {
            0
        };
        let wet = rain_mm > 0.0 || wet_days > 0;
        let place = LaPlace {
            id: TargetRef::Place(here),
            owner: c
                .society
                .contains_key("owner_other")
                .then(|| {
                    self.ground_owner(person, site, here, c.patient.iter().any(|k| k == "plot"))
                })
                .flatten(),
            medium: medium.key().to_string(),
            soil: soil.unwrap_or(false),
            trees,
            grass,
            water: self.place_is_water(person, Some(here)),
            water_near: pl.kind == PlaceKind::Pier,
            biome,
            forage: if open_land {
                land::data::forage_at(flora, t_c, trees > 0, grass, wet)
            } else {
                BTreeMap::new()
            },
            tree_m,
            t_c,
            rain_mm,
            snow_mm,
            surface: surface.map(str::to_string),
            lux,
            richness: 1.0,
            wet_days,
            game,
            snow_we_mm: if indoors { 0.0 } else { out.ground.snow_we_mm },
        };
        let mut f = LaFacts::new(a, place);
        f.now_min = self.st.now.minute().0;
        f.day = day;
        f.crops = self.crops_at(site);
        let threshes = c.patient.iter().any(|k| k == "item:sheaves");
        let threshed = if threshes {
            self.threshed(person, here, role_entity(af, Role::Patient))
                .map_err(|why| format!("land_animals.{cls}: {why}"))?
        } else {
            None
        };
        // The engine uses up the sheaves it finds in the facts: a threshing sees only its own.
        let seen = self
            .seen_items(facts)
            .into_iter()
            .filter(|s| s.facts.reach && !(threshes && s.item.spec.as_str() == SHEAVES));
        let sheaves = threshed.map(|(it, _)| (it, it.at.in_hand_of(me)));
        // A carcass lying here is at hand like the sheaves, also when nobody named it.
        let lying = if cls == "butcher" {
            self.st.items.at_place(here)
        } else {
            Vec::new()
        };
        let carcasses = lying
            .into_iter()
            .filter(|it| {
                it.spec.as_str() == we_sim::remains::CARCASS
                    && !it.hidden
                    && !facts.entities.contains_key(&TargetRef::Item(it.id))
                    && self.item_reach(me, it, None, Some(here))
            })
            .map(|it| (it, false));
        for (it, held) in seen
            .map(|s| (s.item, s.facts.held))
            .chain(sheaves)
            .chain(carcasses)
        {
            let mut li = LaItem::new(TargetRef::Item(it.id), it.spec.as_str(), it.mass_kg);
            li.kind = Some(it.kind.key().to_string());
            // Seed of the best plant of the country that gives such a thing.
            let gives = f.crops.iter().filter(|(_, c)| c.good == li.spec);
            let best = gives.max_by(|a, b| a.1.net_c().total_cmp(&b.1.net_c()));
            li.crop = best.map(|(id, _)| id.clone());
            li.in_hand = held;
            li.owner = it.owner;
            li.broken = it.state == ItemState::Broken;
            // What he wears on his belt or carries is at his hand: the plan draws it first.
            if it.at.holder_actor() == Some(me) {
                f.held.push(li);
            } else {
                f.near.push(li);
            }
        }
        let of_beasts = c.patient.iter().any(|k| k == "creature" || k == "herd");
        let pulls = c.tools.iter().any(|t| t.with_.as_deref() == Some("draft"));
        if (of_beasts && cls != "hunt") || pulls {
            for m in self.beasts_at(site, here) {
                match self.kept(m.id) {
                    // Only one in harness that has the flesh for it draws a plough.
                    Some(b) if of_beasts || (!b.weak() && self.harnessed(m.id)) => {
                        f.creatures.push(kept_met(&m, &b))
                    }
                    None if matches!(cls, "tame" | "feed_beast") => f.creatures.push(game_met(&m)),
                    _ => {}
                }
            }
        }
        let mut frame = LaFrame::new(cls);
        if of_beasts && cls != "hunt" {
            match role_entity(af, Role::Patient) {
                Some(TargetRef::Actor(ActorId::Creature(id))) => {
                    let one = TargetRef::Actor(ActorId::Creature(id));
                    frame.patient = Some(if cls == "herd" {
                        LaRef::Herd(vec![one])
                    } else {
                        LaRef::Creature(one)
                    });
                }
                Some(TargetRef::Place(p)) if p == here => {}
                None => {}
                Some(_) => {
                    return Err(format!(
                        "land_animals.{cls}: the patient named is no animal at the place"
                    ))
                }
            }
        }
        if let Some((_, lot)) = threshed {
            frame.patient = Some(LaRef::Lot(lot));
        }
        if c.patient.iter().any(|k| k == "plot") {
            let plot = TargetRef::Place(here);
            if role_entity(af, Role::Patient).is_some_and(|p| p != plot) {
                return Err(format!(
                    "land_animals.{cls}: the patient named is not the plot the actor stands on"
                ));
            }
            frame.patient = Some(LaRef::Plot(plot));
        }
        if wild_class {
            match role_entity(af, Role::Patient) {
                None => {}
                Some(TargetRef::Place(p)) if p == here => {}
                Some(thing @ TargetRef::Item(_)) if cls == "butcher" => {
                    frame.patient = Some(LaRef::Carcass(thing));
                }
                // An animal he sees. One that is gone meanwhile is no patient: the family says so.
                Some(TargetRef::Actor(ActorId::Creature(id))) if cls == "hunt" => {
                    frame.patient = Some(LaRef::Creature(TargetRef::Actor(ActorId::Creature(id))));
                    f.creatures
                        .extend(self.beast_here(site, here, id).map(|m| game_met(&m)));
                }
                Some(_) => {
                    return Err(format!(
                        "land_animals.{cls}: the patient named is not the place the actor is at"
                    ))
                }
            }
        }
        // Who names nothing hunts the heaviest of what he comes upon.
        if cls == "hunt" && frame.patient.is_none() && !f.place.game.is_empty() {
            let hours = step_s.map_or(1.0, |s| s / 3600.0);
            match self.beasts_met(site, here, hours).first() {
                Some(m) => f.creatures.push(game_met(m)),
                None => f.searched_s = hours * 3600.0,
            }
        }
        frame.instrument = role_entity(af, Role::Instrument);
        frame.material = role_entity(af, Role::Material);
        Ok(Typed::Land {
            frame,
            facts: f,
            seconds: step_s,
        })
    }

    /// How many of the last three standard days brought at least a millimetre of water to open ground.
    fn wet_days(&self, here: PlaceId, day: i64) -> u32 {
        let world = super::DayWorld {
            eng: self,
            sites: Default::default(),
            hours: Default::default(),
            misses: Default::default(),
        };
        let at = TargetRef::Place(here);
        (1..=3)
            .filter(|k| {
                world
                    .day_weather(&at, day - k, we_acts::SnowPack::default())
                    .is_some_and(|w| w.rain_mm >= 1.0)
            })
            .count() as u32
    }

    /// Typed facts of an act of a material family; `Err` says why the world cannot stage it.
    pub(crate) fn material_typed(
        &self,
        family: &str,
        person: PersonId,
        af: &ActFrame,
        facts: &Facts,
        amount: Option<&Quantity>,
        step_s: Option<f64>,
    ) -> Result<Typed, NotStaged> {
        use we_acts_material::common as k;
        names_resolved(af)?;
        let cls = class_key(&af.cls, family);
        match family {
            k::BODY_CARE | k::LAND if amount.is_some() => {
                Err(format!("{}: takes no amount", af.cls))
            }
            k::FOOD => self.food_typed(person, cls, af, facts, amount, step_s),
            k::CRAFT => self.craft_typed(person, cls, af, facts, amount),
            k::BODY_CARE => self.body_care_typed(person, cls, af, facts, step_s),
            k::TRADES => self.trades_typed(person, cls, af, facts, amount, step_s),
            k::ELEMENTS => self.elements_typed(person, cls, af, facts, amount, step_s),
            k::LAND => self.land_typed(person, class_key(&af.cls, LAND_NS), af, facts, step_s),
            other => Err(format!("{other}: typed facts of this family are not built")),
        }
    }
}

#[cfg(test)]
mod tests;
