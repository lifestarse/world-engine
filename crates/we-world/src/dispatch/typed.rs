//! Typed family facts from the world state (spec-acts ACTS-1; w2 3.14, s12 2 and 3.1-3.4).
//!
//! The act pipeline hands a family only the generic `we_acts::Facts`. The full family engines
//! (food spoilage and nutrition, craft recipes, body care, trades, ...) read typed facts, which
//! the world builds here from its own stores and stages on the family adapter right before the
//! attempt (`MaterialFamily::stage`; the social families in `super::social`).
//!
//! Families staged: food, craft, body care, trades and the field work of land/animals (its land
//! store is the family state of `WorldState.acts`, saved with the world and ticked by the day
//! upkeep, see `land_typed`) and elements (`super::elements_typed`).
//!
//! The fire an act lit at a place (`ElementStore.fires`) is a fire for every family: it cooks, it
//! heats craft work, and the core steps that need a fire at the place find it. The hearths and
//! lamps a scene derives for a room (`hearths::derive`) are not in the world state, and neither
//! are ovens and forges: indoors an act that lacks a fire is not staged (`NO_HEARTH`). Outdoors
//! there is no such fire, so there the act is staged and refused.
//!
//! Rule of this module: an act is staged only when the world holds every fact the typed engine
//! reads for it, or when the engine reads a missing fact as unknown (body care and trades:
//! "absent = unknown, never forbids"). A fact the world does not model (a derived hearth, a milk
//! animal, lactation, a food the food table does not know) is never guessed: the act then takes the
//! generic path as before and the reason is recorded as a gap (`world.acts.typed`).
use super::elements::ActFire;
use super::residue::Staged;
use crate::engine::Engine;
use crate::surround;
use std::collections::BTreeMap;
use we_acts::{ActsCatalog, Facts, FamilyId};
use we_acts_material::food::{self, FoodLabel, FoodState};
use we_acts_material::land;
use we_acts_material::typed::Typed;
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFrame, EntityFacts, RoleFill, SpeciesCaps};
use we_contracts::effect::Effect;
use we_contracts::items::Item;
use we_contracts::keys::ClassId;
use we_contracts::scales::{EntityKind, ItemKind, ItemState, PlaceKind, Role, Surface};
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::record::EventStore;

/// Why an act was not staged (the detail of the `world.acts.typed` gap).
pub(crate) type NotStaged = String;

/// Why an act that lacks a fire is not staged indoors.
pub(crate) const NO_HEARTH: &str =
    "no fire that an act lit burns here, and the hearth and lamps a scene derives for a room (hearths::derive) and the ovens and forges of a building are not in the world state";

/// Subject of the gap `we_sim::sky::MUD_GAP` of an act: one for the world, so it is reported once.
const ACT_MUD_ABOUT: &str = "rain on the ground of an act";
/// Subject of the gap `we_sim::sky::SNOW_GAP` of an act: one for the world, so it is reported once.
const ACT_SNOW_ABOUT: &str = "snow on the ground of an act";

/// The key of an act-made fire in the heat tables of the food and craft families.
const ACT_FIRE: &str = "campfire";

/// Whether the place may have a fire the world does not know: a building may, open ground has only
/// what acts lit there. An actor on the way is at no place, and his camp is not known either.
pub(crate) fn fires_unknown(facts: &Facts) -> bool {
    facts.place.indoors || facts.place.id.is_none()
}

/// \[NEW\] \[unverified\] Outdoor light from which a dry place counts as sunlit for the food
/// family (sun drying), lx: full daylight; an overcast day gives 1 000 to 2 000 lx.
pub const SUN_LUX: f64 = 10_000.0;

/// The spoil share a world item marked spoiled starts from: the lower bound of the "spoiled"
/// level of the food table (`food_spoil.json` levels), since `ItemState::Broken` on food says
/// "spoiled" (we-acts lowers the state key "spoiled" to it) and nothing finer.
pub fn spoiled_from() -> f64 {
    let levels = &food::data().spoil.levels;
    let at = levels.iter().position(|(k, _)| k == "spoiled");
    match at {
        Some(i) if i > 0 => levels[i - 1].1,
        _ => 1.0,
    }
}

/// The open state key the core rule "heat cookable" leaves on a thing (we-acts `rules.tsv`).
const COOKED: &str = "cooked";

/// The open state key of a whetted thing: the core rule "remove_substance sharp" (class `sharpen`,
/// we-acts `rules.tsv`) and the mark `sharp` of `craft.sharpen` (residue.rs `whet`) both leave it.
pub(super) const SHARPENED: &str = "sharpened";

/// The food state of a food cooked through on the core path: no longer raw or underdone, doneness
/// at least 1. It stays the same food with its other labels and its spoilage, since the core rule
/// names no cooking method and makes no new thing.
fn cooked_through(mut s: FoodState) -> FoodState {
    if !s.has(FoodLabel::Cooked) {
        s.labels.remove(&FoodLabel::Raw);
        s.labels.remove(&FoodLabel::Under);
        s.labels.insert(FoodLabel::Cooked);
        s.cook = s.cook.max(1.0);
    }
    s
}

/// Whether the state `cooked` that an act of class `cls` leaves means its food is done. The core
/// rule leaves it after every `heat` step on food, also when the step only thaws or melts it. So a
/// food class cooks only when the food table gives it a cooking method, and a staged one
/// (`staged`) never by this state: its engine says itself what became of the food, often later
/// (`FoodSet`). Outside the food family the core rule holds.
fn cooks(cls: &ClassId, staged: bool) -> bool {
    match cls
        .as_str()
        .strip_prefix(we_acts_material::common::FOOD)
        .and_then(|r| r.strip_prefix('.'))
    {
        Some(key) => {
            !staged
                && food::data()
                    .classes
                    .get(key)
                    .is_some_and(|c| c.method.is_some())
        }
        None => true,
    }
}

/// The contract of an act of class `cls` without the state `cooked` when the act does not cook
/// (`cooks`). `staged`: the act ran on a material family engine.
pub(super) fn food_contract(cls: &ClassId, staged: bool, contract: &[Effect]) -> Vec<Effect> {
    let keep_cooked = cooks(cls, staged);
    contract
        .iter()
        .filter(|e| {
            keep_cooked || !matches!(e, Effect::EntityState { to, .. } if to.as_str() == COOKED)
        })
        .cloned()
        .collect()
}

/// The land classes the world stages (`land_typed`): field work on the plot of the actor's
/// place and threshing its lots.
pub const LAND_STAGED: [&str; 6] = ["plow", "sow", "plant", "weed", "reap", "thresh"];

/// The namespace of the class ids of the land family ("land.plow"); it is not the family id.
const LAND_NS: &str = "land";

/// The item the land engine makes of reaped grain and threshes.
const SHEAVES: &str = "sheaves";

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
fn lot_of(sheaves: &Item, lots: &[(u64, land::Lot)], here: PlaceId) -> Option<u64> {
    let off = |l: &land::Lot| {
        let straw = land::data()
            .crops
            .crops
            .get(&l.crop)
            .map_or(1.0, |c| c.straw);
        (l.grain_kg * (1.0 + straw) - sheaves.mass_kg).abs()
    };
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

/// The abilities of a species under the keys the class tables of body care, trades and
/// play/art/faith name in `species` (s12 3.2.1 and 3.4.1, s13 8.1), from its card. Those judges
/// read missing abilities as a human's, so a known card is always passed on. Legs and
/// lactation have no field in the card and are the human's, as the bodies of a running world are
/// (gap `world.genesis.species_body`). The human card gives every ability these tables grant a human.
pub(crate) fn abilities(sp: &SpeciesCaps) -> std::collections::BTreeSet<String> {
    [
        ("any", true),
        ("legs", true),
        ("lactation", true),
        ("hands", sp.has_hands()),
        ("mouth", sp.mouth),
        ("speech", sp.speech),
        ("voice", sp.speech),
    ]
    .into_iter()
    .filter(|(_, has)| *has)
    .map(|(k, _)| k.to_string())
    .collect()
}

impl<S: EventStore> Engine<S> {
    /// Builds the typed facts of the act's family from the world and stages them on the
    /// family adapter for the next attempt of the actor (`MaterialFamily::stage`,
    /// `SocialFamily::stage`); the roles a material engine binds are copied into the frame
    /// (`MaterialFamily::prebind`). An act the world cannot give typed
    /// facts for is left to the generic path and the reason recorded as a gap. `facts` are those of
    /// `act_facts`, which burns the fires acts lit down to now.
    pub(crate) fn stage_act(
        &mut self,
        reg: &super::FamilyRegistry,
        cat: &ActsCatalog,
        family: Option<&FamilyId>,
        person: PersonId,
        af: &mut ActFrame,
        facts: &mut Facts,
        step_s: Option<f64>,
    ) -> Staged {
        let Some(fid) = family else { return Staged::No };
        let Some(idx) = reg
            .material
            .iter()
            .position(|m| &we_acts::ActFamily::id(m) == fid)
        else {
            return match reg
                .social
                .iter()
                .position(|m| &we_acts::ActFamily::id(m) == fid)
            {
                Some(idx) => self.stage_social(reg, idx, person, af, facts, step_s),
                None => Staged::No,
            };
        };
        let fam = &reg.material[idx];
        let mut typed = match self.material_typed(fid.as_str(), person, af, facts, step_s) {
            Ok(t) => t,
            Err(why) => {
                self.gap("world.acts.typed", why);
                return Staged::No;
            }
        };
        if matches!(typed, Typed::Elements { .. } | Typed::Land { .. }) {
            self.act_ground_gaps(person, facts);
        }
        if let Typed::Elements { frame, facts } = &mut typed {
            facts.heat_s = self.heating_time(frame, facts, self.st.now);
        }
        if let Err(e) = fam.stage(&af.cls, typed) {
            self.gap("world.acts.stage", e);
            return Staged::No;
        }
        *af = fam.prebind(cat, af, ActorId::Person(person), facts);
        Staged::Material { idx }
    }

    /// The food state of a world item: the one the world keeps for it (`ActsExt.food`, written by
    /// the food engine and by `keep_cooked`), else the fresh state of its spec in the food table.
    /// Food whose item record says spoiled (`ItemState::Broken`) is at least at the spoiled level:
    /// contracts and scenes spoil the record without knowing the kept state. None when the spec is
    /// not a food of the table.
    pub(crate) fn food_of(&self, it: &Item) -> Option<FoodState> {
        let mut s = match self.acts_ext.food.get(&it.id) {
            Some(s) => s.clone(),
            None => {
                let key = it.spec.as_str();
                food::data().foods.get(key)?;
                food::new_state(key, &[], 0.0)
            }
        };
        if it.state == ItemState::Broken {
            s.spoil = s.spoil.max(spoiled_from());
        }
        Some(s)
    }

    /// Brings the food states of the world in step with applied contract effects. Cooking is
    /// written into them: a thing has one open state key and the next act replaces it ("cooked",
    /// then "cut"), but cooked food stays cooked. A thing the food table does not know has no food
    /// state to keep. The things an `ItemMade` used up are gone, and their food states with them.
    pub(super) fn keep_cooked(&mut self, applied: &[Effect]) {
        for e in applied {
            match e {
                Effect::EntityState {
                    entity: TargetRef::Item(id),
                    to,
                    ..
                } if to.as_str() == COOKED => {
                    if let Some(s) = self.st.items.get(*id).and_then(|it| self.food_of(it)) {
                        self.acts_ext.food.insert(*id, cooked_through(s));
                    }
                }
                Effect::ItemMade { spec, .. } => {
                    for used in &spec.from {
                        self.acts_ext.food.remove(used);
                    }
                }
                _ => {}
            }
        }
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

    /// Air temperature and relative humidity (percent) where the actor is: the dwelling air
    /// (`we_sim::sky::sheltered_env`) indoors, the weather outside. Err says which is unknown;
    /// the room air is never taken from the weather outside.
    pub(crate) fn act_air(&self, person: PersonId, indoors: bool) -> Result<(f64, f64), NotStaged> {
        let site = self
            .st
            .people
            .get(person)
            .ok_or("the actor is not a person of the world")?
            .core
            .site;
        let now = self.st.now;
        if indoors {
            let env = we_sim::sky::sheltered_env(&self.st, &self.or, site, now)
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
        Ok(surround::outside_point(
            &surround::sample_hour(&w, 0.0),
            lux,
            ground,
            slope,
        ))
    }

    /// Records what is undecided of the open ground an act is judged on, as a scene does
    /// (`Engine::ground_gaps`): older snow, and the mud of the rain where it could make some.
    fn act_ground_gaps(&mut self, person: PersonId, facts: &Facts) {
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
            self.gap(we_sim::sky::MUD_GAP, ACT_MUD_ABOUT);
        }
        if ground.snow_unknown {
            self.gap(we_sim::sky::SNOW_GAP, ACT_SNOW_ABOUT);
        }
    }

    /// The light at a place of a site now, lx: indoors the outdoor light times the daylight factor
    /// of the light class of the place, as the scene environment has it (`surround::inside_point`),
    /// outdoors times the share of the sky under a canopy (no share = open sky). Without a place of
    /// the graph (somebody on the way) it is the outdoor light. None = the outdoor light is unknown.
    pub(crate) fn lux_at(&self, site: SiteId, here: Option<PlaceId>) -> Option<f64> {
        let lux = self.lux_of(site, self.st.now)?;
        let place = here.and_then(|h| self.graphs.get(&site)?.place(h));
        let share = place.map_or(1.0, |p| {
            crate::surround::daylight_factor(p.light).unwrap_or_else(|| p.sky_light.unwrap_or(1.0))
        });
        Some(lux * share)
    }

    /// The light where the actor is, lx (`lux_at`).
    pub(crate) fn act_lux(&self, person: PersonId) -> Option<f64> {
        let site = self.st.people.get(person)?.core.site;
        self.lux_at(site, self.st.whereabouts.place_of(ActorId::Person(person)))
    }

    /// The fire an act lit at a place, while it burns with a flame.
    pub(crate) fn lit_fire_at(&self, place: Option<PlaceId>) -> Option<&ActFire> {
        self.acts_ext
            .elements
            .fires
            .get(&place?)
            .filter(|f| f.source.lit && f.burning())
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
    /// the world items the act sees (food state, tool row, where, mass, owner), the place from
    /// the weather, the light and the place graph, the heat from the lit things and the fire an act
    /// lit there.
    pub(crate) fn food_typed(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &Facts,
        step_s: Option<f64>,
    ) -> Result<Typed, NotStaged> {
        let d = food::data();
        let Some(c) = d.classes.get(cls) else {
            return Err(format!("food.{cls}: not a class of the food table"));
        };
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
        let mut ff = food::FoodFacts::new(actor);
        ff.now_min = self.st.now.minute().0;
        ff.step_s = step_s;
        let mut heat = Vec::new();
        for s in self.seen_items(facts) {
            let it = s.item;
            let key = it.spec.as_str();
            let state = self.food_of(it);
            // A broken thing is no working tool (a snapped knife does not cut): the food engine
            // reads the tool row only, so the item state decides here (REQ-ACTS-MAT-5).
            let tool = (it.state != ItemState::Broken && d.tools.tools.contains_key(key))
                .then(|| key.to_string());
            if it.kind == ItemKind::Food && state.is_none() {
                return Err(format!("food.{cls}: the food table has no row for {key}"));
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
                food: state,
                tool,
                at,
                mass_kg: Some(it.mass_kg),
                count: 1,
                owner: it.owner,
            });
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
        if !c.need.heat.is_empty() && !heat.iter().any(serves) && fires_unknown(facts) {
            return Err(format!("food.{cls}: {NO_HEARTH}"));
        }
        let (air_c, rh_pct) = self
            .act_air(person, indoors)
            .map_err(|why| format!("food.{cls}: {why}"))?;
        let Some(lux) = self.act_lux(person) else {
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
        // Drinking from the place itself reads whether its water is clean and fresh; the world
        // knows neither.
        let drinkable_thing = ff.things.iter().any(|t| {
            t.at.reach()
                && t.food
                    .as_ref()
                    .is_some_and(|s| s.keys().iter().any(|k| k == "drinkable"))
        });
        if cls == "drink" && water && role_entity(af, Role::Patient).is_none() && !drinkable_thing {
            return Err(format!(
                "food.{cls}: the water quality of a place is not modelled"
            ));
        }
        ff.place = food::FoodPlace {
            id: here.map(TargetRef::Place),
            water,
            air_c,
            rh_pct,
            sun: !indoors && dry && lux >= SUN_LUX,
            lux,
            heat,
            ..food::FoodPlace::default()
        };
        // The water in a vessel (`ElementStore.water`) is no thing of the food engine: an act that would take
        // it is not refused as if there were none.
        let holds_water = |t: &food::FoodThing| {
            t.at.reach()
                && matches!(&t.id, TargetRef::Item(i) if self.acts_ext.elements.water.contains_key(i))
        };
        if ff.things.iter().any(holds_water) {
            let named = role_entity(af, Role::Patient);
            let vessel_named = named.as_ref().is_some_and(|p| {
                ff.things
                    .iter()
                    .any(|t| t.id == *p && t.food.is_none() && holds_water(t))
            });
            let water_thing = ff
                .things
                .iter()
                .any(|t| t.at.reach() && t.food.as_ref().is_some_and(|s| s.food == "water"));
            let needs_it = (c.need.water && !water && !water_thing)
                || (cls == "drink" && named.is_none() && !drinkable_thing);
            if vessel_named || needs_it {
                return Err(format!(
                    "food.{cls}: the water in a vessel is not a food of the food engine yet"
                ));
            }
        }
        let mut frame = food::FoodFrame::new(cls);
        for r in [
            Role::Patient,
            Role::Instrument,
            Role::Material,
            Role::Destination,
            Role::Source,
            Role::Recipient,
        ] {
            if let Some(e) = role_entity(af, r) {
                frame.roles.insert(r, food::Bind::Entity(e));
            }
        }
        Ok(Typed::Food { frame, facts: ff })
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
    /// fire an act lit there.
    pub(crate) fn craft_typed(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &Facts,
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
            t.in_hand = s.facts.held;
            t.broken = it.state == ItemState::Broken;
            t.wet = it.state == ItemState::Wet;
            t.owner = it.owner;
            t.grips = it.grips.max(1);
            // Whetted (the core class `sharpen` or `craft.sharpen`): the craft engine lifts the caps of a sharp thing.
            if self
                .open_state(&t.id)
                .is_some_and(|k| k.as_str() == SHARPENED)
            {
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
        let lux = self
            .act_lux(person)
            .ok_or_else(|| format!("craft.{cls}: the light is unknown"))?;
        cf.place = CraftPlace {
            id: facts.place.id.map(TargetRef::Place),
            heat_c: heat,
            water: self.place_is_water(person, facts.place.id),
            surface: None,
            ground: None,
            lux: Some(lux),
            room_m2: None,
            bellows,
        };
        let mut frame = CraftFrame::class(cls);
        frame.patient = role_entity(af, Role::Patient);
        frame.instrument = role_entity(af, Role::Instrument);
        frame.material = role_entity(af, Role::Material).into_iter().collect();
        // The hearth or the forge of a building is not in the world: an act that needs more heat than
        // the lit things in reach and the fire an act lit here give is left to the generic path there.
        if let Err(r) = craft::judge(&frame, &cf) {
            if matches!(r.code.as_str(), "place.no_heat" | "place.heat_low") && fires_unknown(facts)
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
    /// and domains, rights and consent stay unknown (never forbidding).
    pub(crate) fn trades_typed(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &Facts,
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
            self.st
                .whereabouts
                .who_at(here)
                .into_iter()
                .filter(|a| *a != me)
                .map(TargetRef::Actor)
                .collect()
        });
        x.tempo = facts.tempo();
        x.step_min = step_s.map(|s| s / 60.0);
        Ok(Typed::Trades { frame, facts: x })
    }

    /// The sheaves a threshing takes and the lot of the land store that says what grain is in them:
    /// the sheaves named, else the first ones on the actor or lying at the place whose lot is known.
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
        let at_hand = self
            .st
            .items
            .on(ActorId::Person(person))
            .into_iter()
            .chain(self.st.items.at_place(here));
        let mut sheaves = at_hand.filter(|it| it.spec.as_str() == SHEAVES);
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
    /// weed, reap and thresh. The actor from the body facts and capacities, his hands as the act can
    /// use them (`usable_hands`: a hand that holds the seed he names can sow it), the things held
    /// and in reach from the item records (a broken one is no working tool, DECISIONS 40), the place
    /// from the place graph (a field has soil, a room, a street or open water has none), the air
    /// (`act_air`), the rain and snow that fall on him there with the ground of the site (`act_outside`: snow, mud on
    /// soil) and the light. Threshing takes the
    /// sheaves at hand (`threshed`). Trees, forage, grass, water nearby, creatures, herds and carcasses
    /// are not in the world: those classes, the beast classes, a soil the world does not know (a yard, a forest) and a draft tool
    /// (a plough needs a draft animal) take the generic path with a gap. So does a plot class on a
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
            return Err(format!("land_animals.{cls}: trees, forage, grass, water nearby, creatures and herds of a place are not modelled"));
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
        let lux = self
            .act_lux(person)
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
        let place = LaPlace {
            id: TargetRef::Place(here),
            owner: None,
            medium: pl.medium.key().to_string(),
            soil: soil.unwrap_or(false),
            trees: 0,
            grass: false,
            water: self.place_is_water(person, Some(here)),
            water_near: false,
            biome: pl.biome.as_ref().map(|k| k.as_str().to_string()),
            t_c,
            rain_mm,
            snow_mm,
            surface: surface.map(str::to_string),
            lux,
            richness: 1.0,
            wet_days: 0,
            fish_density: 0.0,
        };
        let mut f = LaFacts::new(a, place);
        f.now_min = self.st.now.minute().0;
        f.day = self
            .st
            .now
            .minute()
            .0
            .div_euclid(we_core::time::STD_DAY_MINUTES);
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
        for (it, held) in seen.map(|s| (s.item, s.facts.held)).chain(sheaves) {
            let mut li = LaItem::new(TargetRef::Item(it.id), it.spec.as_str(), it.mass_kg);
            li.kind = Some(it.kind.key().to_string());
            li.in_hand = held;
            li.broken = it.state == ItemState::Broken;
            if held {
                f.held.push(li);
            } else {
                f.near.push(li);
            }
        }
        if let Some(alt) = c.tools.iter().find(|t| {
            t.with_.as_deref() == Some("draft")
                && f.held.iter().any(|i| i.tool_tags().contains(&t.tag))
        }) {
            return Err(format!(
                "land_animals.{cls}: a {} needs a draft animal; animals are not modelled",
                alt.tag
            ));
        }
        let mut frame = LaFrame::new(cls);
        frame.patient = threshed.map(|(_, lot)| LaRef::Lot(lot));
        if c.patient.iter().any(|k| k == "plot") {
            let plot = TargetRef::Place(here);
            if role_entity(af, Role::Patient).is_some_and(|p| p != plot) {
                return Err(format!(
                    "land_animals.{cls}: the patient named is not the plot the actor stands on"
                ));
            }
            frame.patient = Some(LaRef::Plot(plot));
        }
        frame.instrument = role_entity(af, Role::Instrument);
        frame.material = role_entity(af, Role::Material);
        Ok(Typed::Land {
            frame,
            facts: f,
            seconds: step_s,
        })
    }

    /// Typed facts of an act of a material family; `Err` says why the world cannot stage it.
    pub(crate) fn material_typed(
        &self,
        family: &str,
        person: PersonId,
        af: &ActFrame,
        facts: &Facts,
        step_s: Option<f64>,
    ) -> Result<Typed, NotStaged> {
        use we_acts_material::common as k;
        names_resolved(af)?;
        let cls = class_key(&af.cls, family);
        match family {
            k::FOOD => self.food_typed(person, cls, af, facts, step_s),
            k::CRAFT => self.craft_typed(person, cls, af, facts),
            k::BODY_CARE => self.body_care_typed(person, cls, af, facts, step_s),
            k::TRADES => self.trades_typed(person, cls, af, facts, step_s),
            k::ELEMENTS => self.elements_typed(person, cls, af, facts, step_s),
            k::LAND => self.land_typed(person, class_key(&af.cls, LAND_NS), af, facts, step_s),
            other => Err(format!("{other}: typed facts of this family are not built")),
        }
    }
}

#[cfg(test)]
mod tests;
