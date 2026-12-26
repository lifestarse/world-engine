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
    match cls.as_str().strip_prefix(we_acts_material::common::FOOD).and_then(|r| r.strip_prefix('.')) {
        Some(key) => !staged && food::data().classes.get(key).is_some_and(|c| c.method.is_some()),
        None => true,
    }
}

/// The contract of an act of class `cls` without the state `cooked` when the act does not cook
/// (`cooks`). `staged`: the act ran on a material family engine.
pub(super) fn food_contract(cls: &ClassId, staged: bool, contract: &[Effect]) -> Vec<Effect> {
    let keep_cooked = cooks(cls, staged);
    contract
        .iter()
        .filter(|e| keep_cooked || !matches!(e, Effect::EntityState { to, .. } if to.as_str() == COOKED))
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
    s.strip_prefix(family).and_then(|r| r.strip_prefix('.')).unwrap_or(s)
}

/// Err when a role of the frame that takes an entity names something that resolved to nothing. The
/// family engines fill an open role with whatever fits, so such an act must not be staged: they would
/// do it with a thing the actor did not name. Unstaged, the judge sees the unresolved name
/// (`ThingNotSeen`, s11 3.3).
pub(crate) fn names_resolved(af: &ActFrame) -> Result<(), NotStaged> {
    match af.unbound.iter().find(|u| u.role.is_none_or(Role::takes_entity)) {
        Some(u) => Err(format!("{}: the name given as {} resolves to nothing", af.cls, u.role.map_or("an unknown role", Role::key))),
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
        let straw = land::data().crops.crops.get(&l.crop).map_or(1.0, |c| c.straw);
        (l.grain_kg * (1.0 + straw) - sheaves.mass_kg).abs()
    };
    let is_here = |l: &land::Lot| l.place == TargetRef::Place(here);
    let same = lots.iter().filter(|(_, l)| off(l) <= 1e-6 * sheaves.mass_kg);
    if let Some((k, _)) = same.min_by_key(|(k, l)| (!is_here(l), *k)) {
        return Some(*k);
    }
    let near: Vec<&(u64, land::Lot)> = lots.iter().filter(|(_, l)| is_here(l)).collect();
    if near.windows(2).any(|w| w[0].1.crop != w[1].1.crop) {
        return None;
    }
    near.into_iter().min_by(|a, b| off(&a.1).total_cmp(&off(&b.1))).map(|(k, _)| *k)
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
        let Some(idx) = reg.material.iter().position(|m| &we_acts::ActFamily::id(m) == fid) else {
            return match reg.social.iter().position(|m| &we_acts::ActFamily::id(m) == fid) {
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
                Effect::EntityState { entity: TargetRef::Item(id), to, .. } if to.as_str() == COOKED => {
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
        let site = self.st.people.get(person).ok_or("the actor is not a person of the world")?.core.site;
        let now = self.st.now;
        if indoors {
            let env = we_sim::sky::sheltered_env(&self.st, &self.or, site, now)
                .ok_or("the dwelling air is unknown (no weather)")?;
            let (Some(air), Some(rh)) = (env.air_c, env.rh) else {
                return Err("the dwelling air gives no temperature or humidity".into());
            };
            return Ok((air, (rh * 100.0).clamp(0.0, 100.0)));
        }
        let w = we_sim::sky::outside_weather(&self.st, &self.or, site, now).ok_or("the weather is unknown")?;
        Ok((w.air_c, (w.rh * 100.0).clamp(0.0, 100.0)))
    }

    /// The weather and the open ground of a site now, in the outdoor light `lux`, as a scene out of doors
    /// there has them (`surround::outside_point`; the sun has no part in it). Err says what is unknown;
    /// the undecided ground is told by `act_ground_gaps`.
    pub(super) fn act_outside(&self, site: SiteId, lux: f64) -> Result<we_contracts::env::EnvPoint, NotStaged> {
        let now = self.st.now;
        let w = we_sim::sky::outside_weather(&self.st, &self.or, site, now).ok_or("the weather is unknown")?;
        let ground = we_sim::sky::outside_ground(&self.st, &self.or, site, now).ok_or("the weather is unknown")?;
        // A bare world has no terrain: its ground is level.
        let slope = match (&self.or.model, self.st.sites.get(site)) {
            (Some(_), Some(s)) => Some(we_sim::sky::slope_deg(&self.or, s.lat, s.lon).ok_or("the slope of the ground is unknown")?),
            _ => None,
        };
        Ok(surround::outside_point(&surround::sample_hour(&w, 0.0), lux, ground, slope))
    }

    /// Records what is undecided of the open ground an act is judged on, as a scene does
    /// (`Engine::ground_gaps`): older snow, and the mud of the rain where it could make some.
    fn act_ground_gaps(&mut self, person: PersonId, facts: &Facts) {
        let Some(here) = facts.place.id.filter(|_| !facts.place.indoors) else { return };
        let Some(site) = self.st.people.get(person).map(|p| p.core.site) else { return };
        let Some(ground) = we_sim::sky::outside_ground(&self.st, &self.or, site, self.st.now) else { return };
        let kind = self.graphs.get(&site).and_then(|g| g.place(here)).map(|p| p.kind);
        // Rain makes no mud of a pavement.
        let earth = kind.and_then(soil_of) != Some(false) || self.place_is_water(person, Some(here));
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
        self.acts_ext.elements.fires.get(&place?).filter(|f| f.source.lit && f.burning())
    }

    /// Is the place open water (the water place of a site)?
    pub(crate) fn place_is_water(&self, person: PersonId, place: Option<PlaceId>) -> bool {
        let Some(here) = place else { return false };
        let Some(p) = self.st.people.get(person) else { return false };
        self.graphs.get(&p.core.site).and_then(|g| g.place(here)).is_some_and(|pl| {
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
            return Err(format!("food.{cls}: fed beings, infants and milk animals are not modelled"));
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
        actor.craft = facts.skills.get(&we_core::scale::SkillId::CRAFT).copied().unwrap_or(0.0);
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
            let tool = (it.state != ItemState::Broken && d.tools.tools.contains_key(key)).then(|| key.to_string());
            if it.kind == ItemKind::Food && state.is_none() {
                return Err(format!("food.{cls}: the food table has no row for {key}"));
            }
            if it.state == ItemState::Lit && d.tools.heat_modes.contains_key(key) {
                heat.push(food::HeatSrc { kind: key.to_string(), lit: true });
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
            heat.push(food::HeatSrc { kind: ACT_FIRE.to_string(), lit: true });
        }
        let serves = |h: &food::HeatSrc| d.tools.heat_modes.get(&h.kind).is_some_and(|modes| modes.iter().any(|m| c.need.heat.contains(m)));
        if !c.need.heat.is_empty() && !heat.iter().any(serves) && fires_unknown(facts) {
            return Err(format!("food.{cls}: {NO_HEARTH}"));
        }
        let (air_c, rh_pct) = self.act_air(person, indoors).map_err(|why| format!("food.{cls}: {why}"))?;
        let Some(lux) = self.act_lux(person) else {
            return Err(format!("food.{cls}: the light is unknown"));
        };
        if c.need.surface && !ff.things.iter().any(|t| t.at.reach() && t.caps().iter().any(|k| k == "surface")) {
            return Err(format!("food.{cls}: work surfaces of a place are not modelled"));
        }
        // Dry means no precipitation at all: `place.rain` is the rain part alone, and snow falls from
        // a clouded sky too. Outdoors the weather is known here (`act_air` needs it).
        let site = self.st.people.get(person).ok_or("the actor is not a person of the world")?.core.site;
        let dry = we_sim::sky::outside_weather(&self.st, &self.or, site, self.st.now).is_some_and(|w| {
            let (rain, snow) = we_sim::sky::rain_and_snow(&w);
            rain + snow <= 0.0
        });
        let water = self.place_is_water(person, here);
        // Drinking from the place itself reads whether its water is clean and fresh; the world
        // knows neither.
        let drinkable_thing = ff.things.iter().any(|t| {
            t.at.reach() && t.food.as_ref().is_some_and(|s| s.keys().iter().any(|k| k == "drinkable"))
        });
        if cls == "drink" && water && role_entity(af, Role::Patient).is_none() && !drinkable_thing {
            return Err(format!("food.{cls}: the water quality of a place is not modelled"));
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
        let holds_water = |t: &food::FoodThing| t.at.reach() && matches!(&t.id, TargetRef::Item(i) if self.acts_ext.elements.water.contains_key(i));
        if ff.things.iter().any(holds_water) {
            let named = role_entity(af, Role::Patient);
            let vessel_named = named.as_ref().is_some_and(|p| ff.things.iter().any(|t| t.id == *p && t.food.is_none() && holds_water(t)));
            let water_thing = ff.things.iter().any(|t| t.at.reach() && t.food.as_ref().is_some_and(|s| s.food == "water"));
            let needs_it = (c.need.water && !water && !water_thing) || (cls == "drink" && named.is_none() && !drinkable_thing);
            if vessel_named || needs_it {
                return Err(format!("food.{cls}: the water in a vessel is not a food of the food engine yet"));
            }
        }
        let mut frame = food::FoodFrame::new(cls);
        for r in [Role::Patient, Role::Instrument, Role::Material, Role::Destination, Role::Source, Role::Recipient] {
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
    pub(crate) fn craft_typed(&self, person: PersonId, cls: &str, af: &ActFrame, facts: &Facts) -> Result<Typed, NotStaged> {
        use we_acts_material::craft::{self, CraftActor, CraftFacts, CraftFrame, CraftPlace, CraftThing};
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
        a.skill = facts.skills.get(&we_core::scale::SkillId::CRAFT).copied().unwrap_or(0.0);
        let mut cf = CraftFacts::new(a);
        let mut heat = self.lit_fire_at(facts.place.id).and_then(|_| CraftPlace::heat_of(ACT_FIRE));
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
            if self.open_state(&t.id).is_some_and(|k| k.as_str() == SHARPENED) {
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
        let lux = self.act_lux(person).ok_or_else(|| format!("craft.{cls}: the light is unknown"))?;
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
            if matches!(r.code.as_str(), "place.no_heat" | "place.heat_low") && fires_unknown(facts) {
                return Err(format!("craft.{cls}: {NO_HEARTH}"));
            }
        }
        Ok(Typed::Craft { frame, facts: cf })
    }

    /// Typed facts of a body-care act (s12 3.2.1). The things the act needs are named in the
    /// body-care vocabulary ("cloth", "blade", "water"), which the item records do not carry:
    /// `have` and the place props stay unknown (never forbidding), the rest comes from the body
    /// and the species card ([`abilities`]).
    pub(crate) fn body_care_typed(&self, person: PersonId, cls: &str, af: &ActFrame, facts: &Facts, step_s: Option<f64>) -> Result<Typed, NotStaged> {
        use we_acts_material::body_care::{self, BcFacts, BcFrame};
        let mut frame = BcFrame::new(cls);
        if !body_care::data().classes.contains_key(&frame.class) {
            return Err(format!("body_care.{cls}: not a class of the body-care table"));
        }
        let mut x = BcFacts::new(ActorId::Person(person));
        x.caps = Some(abilities(&facts.species));
        x.flags = self.known_flags(person, facts);
        x.hands_free = Some(usable_hands(af, facts));
        x.visible = Some(Self::visible_of(facts));
        x.place_id = facts.place.id.map(TargetRef::Place);
        x.tempo = facts.tempo();
        x.step_min = step_s.map(|s| s / 60.0);
        for (r, k) in [(Role::Patient, "patient"), (Role::Instrument, "instrument"), (Role::Material, "material"), (Role::Place, "place")] {
            if let Some(e) = role_entity(af, r) {
                frame.roles.insert(k.to_string(), e);
            }
        }
        Ok(Typed::BodyCare { frame, facts: x })
    }

    /// Typed facts of a trades act (s12 3.4.1): like body care, the abilities of the species, the
    /// body flags, the people at the place and the roles; the trades vocabulary of tools, places
    /// and domains, rights and consent stay unknown (never forbidding).
    pub(crate) fn trades_typed(&self, person: PersonId, cls: &str, af: &ActFrame, facts: &Facts, step_s: Option<f64>) -> Result<Typed, NotStaged> {
        use we_acts_material::trades::{self, TradesFacts};
        let mut roles = BTreeMap::new();
        for (r, k) in [(Role::Patient, "patient"), (Role::Instrument, "instrument"), (Role::Material, "material"), (Role::Recipient, "recipient"), (Role::Destination, "destination"), (Role::Source, "source")] {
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
            self.st.whereabouts.who_at(here).into_iter().filter(|a| *a != me).map(TargetRef::Actor).collect()
        });
        x.tempo = facts.tempo();
        x.step_min = step_s.map(|s| s / 60.0);
        Ok(Typed::Trades { frame, facts: x })
    }

    /// The sheaves a threshing takes and the lot of the land store that says what grain is in them:
    /// the sheaves named, else the first ones on the actor or lying at the place whose lot is known.
    /// None: nothing to thresh here (the engine refuses). Err: another thing was named, or the lots
    /// of the place have no sheaves any more (burnt, carried off), or nothing says what grain it is.
    fn threshed(&self, person: PersonId, here: PlaceId, named: Option<TargetRef>) -> Result<Option<(&Item, u64)>, NotStaged> {
        let id = FamilyId::new(we_acts_material::common::LAND).map_err(|e| e.to_string())?;
        let fam = self.acts.registry.material_of(&id).ok_or("the land family is not registered")?;
        let lots: Vec<(u64, land::Lot)> =
            fam.with_land(|s| s.lots.iter().filter(|(_, l)| l.grain_kg > 0.0).map(|(k, l)| (*k, l.clone())).collect());
        let at_hand = self.st.items.on(ActorId::Person(person)).into_iter().chain(self.st.items.at_place(here));
        let mut sheaves = at_hand.filter(|it| it.spec.as_str() == SHEAVES);
        let unknown = "nothing says what grain is in the sheaves";
        if let Some(named) = named {
            let it = sheaves.find(|it| TargetRef::Item(it.id) == named).ok_or("the patient named is no sheaves at hand")?;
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
    pub(crate) fn land_typed(&self, person: PersonId, cls: &str, af: &ActFrame, facts: &Facts, step_s: Option<f64>) -> Result<Typed, NotStaged> {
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
        let site = self.st.people.get(person).ok_or("the actor is not a person of the world")?.core.site;
        let Some(pl) = self.graphs.get(&site).and_then(|g| g.place(here)) else {
            return Err(format!("land_animals.{cls}: {here:?} is not in the place graph"));
        };
        let soil = soil_of(pl.kind);
        if c.place.needs.as_deref() == Some("soil") && soil.is_none() {
            return Err(format!("land_animals.{cls}: the soil of a {} is not modelled", pl.kind.key()));
        }
        let indoors = facts.place.indoors;
        let (t_c, _) = self.act_air(person, indoors).map_err(|why| format!("land_animals.{cls}: {why}"))?;
        let lux = self.act_lux(person).ok_or_else(|| format!("land_animals.{cls}: the light is unknown"))?;
        // The weather and the ground of a scene out of doors; under a roof nothing falls.
        let out = self.act_outside(site, lux).map_err(|why| format!("land_animals.{cls}: {why}"))?;
        let (rain_mm, snow_mm) = if indoors { (0.0, 0.0) } else { (out.rain_mm, out.snow_mm) };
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
        f.day = self.st.now.minute().0.div_euclid(we_core::time::STD_DAY_MINUTES);
        let threshes = c.patient.iter().any(|k| k == "item:sheaves");
        let threshed = if threshes {
            self.threshed(person, here, role_entity(af, Role::Patient)).map_err(|why| format!("land_animals.{cls}: {why}"))?
        } else {
            None
        };
        // The engine uses up the sheaves it finds in the facts: a threshing sees only its own.
        let seen = self.seen_items(facts).into_iter().filter(|s| s.facts.reach && !(threshes && s.item.spec.as_str() == SHEAVES));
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
        if let Some(alt) = c.tools.iter().find(|t| t.with_.as_deref() == Some("draft") && f.held.iter().any(|i| i.tool_tags().contains(&t.tag))) {
            return Err(format!("land_animals.{cls}: a {} needs a draft animal; animals are not modelled", alt.tag));
        }
        let mut frame = LaFrame::new(cls);
        frame.patient = threshed.map(|(_, lot)| LaRef::Lot(lot));
        if c.patient.iter().any(|k| k == "plot") {
            let plot = TargetRef::Place(here);
            if role_entity(af, Role::Patient).is_some_and(|p| p != plot) {
                return Err(format!("land_animals.{cls}: the patient named is not the plot the actor stands on"));
            }
            frame.patient = Some(LaRef::Plot(plot));
        }
        frame.instrument = role_entity(af, Role::Instrument);
        frame.material = role_entity(af, Role::Material);
        Ok(Typed::Land { frame, facts: f, seconds: step_s })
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
mod tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::control::{ControlMode, HKey};
    use crate::dispatch::tests::native_model;
    use std::sync::Arc;
    use we_acts_material::{body_care, judge_typed, trades};
    use we_acts_social::paf;
    use we_contracts::control::{EntityRef, Frame, Handle};
    use we_contracts::genesis::GenesisSpec;
    use we_contracts::items::ItemAt;
    use we_contracts::keys::{ControllerId, SpecKey, SpeciesId, StateKey};
    use we_contracts::scales::{ItemSize, PersonSlot};
    use we_core::id::{ItemId, WorldSeed};
    use we_core::record::MemStore;

    fn world(seed: u64, cfg: EngineConfig) -> (Engine<MemStore>, PersonId) {
        let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 3;
        let e = Engine::genesis(WorldSeed(seed), &spec, cfg, MemStore::new()).unwrap();
        let who = e.info().head.unwrap();
        (e, who)
    }

    fn in_hand(e: &mut Engine<MemStore>, who: PersonId, kind: ItemKind, spec: &str, kg: f64) -> ItemId {
        let me = ActorId::Person(who);
        let at = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        e.st.items.create(&mut e.st.ids, kind, SpecKey::new(spec).unwrap(), kg, ItemSize::Small, at, Some(me))
    }

    fn state_change(item: ItemId, key: &str) -> Effect {
        Effect::EntityState { entity: TargetRef::Item(item), from: None, to: StateKey::new(key).unwrap() }
    }

    fn food_now(e: &Engine<MemStore>, item: ItemId) -> FoodState {
        e.food_of(e.st.items.get(item).unwrap()).expect("a food of the table")
    }

    /// Food cooked on the core path ("heat cookable" leaves the open state `cooked`) is cooked for
    /// the food engine too, with a stored food state or without one: no raw-meat risk. It stays so
    /// when the next act replaces the open state key.
    #[test]
    fn food_cooked_on_the_core_path_is_not_raw_for_the_food_engine() {
        for next in ["cut", "cool", "coated"] {
            let (mut e, who) = world(71, EngineConfig::bare());
            let item = in_hand(&mut e, who, ItemKind::Food, "meat", 0.5);
            let left = |e: &mut Engine<MemStore>, key: &str| {
                let now = e.st.now;
                e.apply_act_contract(&[state_change(item, key)], false, now, "t.contract");
                assert_eq!(e.st.entity_states.get(&TargetRef::Item(item)).map(|k| k.as_str()), Some(key));
            };

            let raw = food_now(&e, item);
            assert!(raw.has(FoodLabel::Raw) && food::food_risk_permille(&raw, 1.0) > 0, "{raw:?}");
            left(&mut e, next);
            assert_eq!(food_now(&e, item), raw, "{next} does not cook it");

            left(&mut e, COOKED);
            let done = food_now(&e, item);
            assert!(done.has(FoodLabel::Cooked) && !done.has(FoodLabel::Raw) && done.cook >= 1.0, "{done:?}");
            assert_eq!((done.food.as_str(), food::food_risk_permille(&done, 1.0)), ("meat", 0));
            left(&mut e, next);
            assert_eq!(food_now(&e, item), done, "cooked, then {next}");

            // A state the food engine stored before the heating keeps the rest of what it says.
            let mut sliced = food::new_state("meat", &[FoodLabel::Sliced, FoodLabel::Under], 0.2);
            sliced.cook = 0.6;
            e.acts_ext.food.insert(item, sliced);
            left(&mut e, COOKED);
            let done = food_now(&e, item);
            let labels: std::collections::BTreeSet<FoodLabel> = [FoodLabel::Sliced, FoodLabel::Cooked].into_iter().collect();
            assert_eq!((done.labels, done.spoil, done.cook), (labels, 0.2, 1.0));
        }
    }

    /// Cooked food that a later act or scene spoils is spoiled for the food engine too, and still
    /// cooked. The kept state must not hide what the item record says.
    #[test]
    fn cooked_food_spoiled_later_is_spoiled_for_the_food_engine() {
        let (mut e, who) = world(74, EngineConfig::bare());
        let item = in_hand(&mut e, who, ItemKind::Food, "meat", 0.5);
        let now = e.st.now;
        e.apply_act_contract(&[state_change(item, COOKED)], false, now, "t.contract");
        let cooked = food_now(&e, item);
        assert_eq!((food::food_level(&cooked), food::food_risk_permille(&cooked, 1.0)), (food::SpoilLevel::Fresh, 0));

        let spoil = Effect::ItemState { item, from: None, to: ItemState::Broken };
        e.apply_act_contract(&[spoil], false, now, "t.contract");
        let bad = food_now(&e, item);
        assert!(food::food_level(&bad) >= food::SpoilLevel::Spoiled, "{bad:?}");
        assert!(food::food_risk_permille(&bad, 1.0) > 0, "{bad:?}");
        assert_eq!(FoodState { spoil: cooked.spoil, ..bad }, cooked, "only the spoilage changed");

        // Food that has gone further than the record can say keeps its own spoilage.
        let rotten = food::new_state("meat", &[], spoiled_from() + 1.0);
        e.acts_ext.food.insert(item, rotten.clone());
        assert_eq!(food_now(&e, item), rotten);
    }

    /// Food used up on the core path takes its food state with it; the state of other food stays.
    #[test]
    fn food_used_up_by_a_contract_leaves_no_food_state() {
        use we_contracts::effect::ThingSpec;
        let (mut e, who) = world(75, EngineConfig::bare());
        let by = ActorId::Person(who);
        let used = in_hand(&mut e, who, ItemKind::Food, "meat", 0.5);
        let other = in_hand(&mut e, who, ItemKind::Food, "fish", 0.5);
        let now = e.st.now;
        e.apply_act_contract(&[state_change(used, COOKED), state_change(other, COOKED)], false, now, "t.contract");
        assert!(e.acts_ext.food.contains_key(&used) && e.acts_ext.food.contains_key(&other));

        let spec = ThingSpec {
            spec: SpecKey::new("mixture").unwrap(),
            kind: ItemKind::Food,
            mass_kg: 0.5,
            from: vec![used],
            state: ItemState::Whole,
        };
        let at = e.st.whereabouts.place_of(by).unwrap();
        e.apply_act_contract(&[state_change(used, COOKED), Effect::ItemMade { spec, by, at }], false, now, "t.contract");
        assert!(e.st.items.get(used).is_none(), "used up: {:?}", e.st.gaps);
        assert_eq!(e.acts_ext.food.keys().copied().collect::<Vec<_>>(), [other]);
    }

    /// A `heat` step is cooking only in a class that cooks, and a staged food act leaves the word to
    /// the food engine. The other effects of the contract stay.
    #[test]
    fn only_an_unstaged_cooking_act_leaves_food_cooked() {
        let item = ItemId(1);
        let contract = [state_change(item, "coated"), state_change(item, COOKED)];
        for (cls, staged, cooked) in [
            ("cook", false, true),
            ("heat", false, true),
            ("food.boil", false, true),
            ("food.roast", false, true),
            ("food.boil", true, false),
            ("food.roast", true, false),
            ("food.thaw", false, false),
            ("food.thaw", true, false),
            ("food.melt", false, false),
        ] {
            let got = food_contract(&ClassId::new(cls).unwrap(), staged, &contract);
            let want = if cooked { &contract[..] } else { &contract[..1] };
            assert_eq!(got, want, "{cls}, staged {staged}");
        }
    }

    /// A person of a small world with nothing on him, and his controller.
    fn bare_handed(seed: u64) -> (Engine<MemStore>, PersonId, ControllerId) {
        let (mut e, who) = world(seed, EngineConfig::bare());
        let c = e.attach(who, ControlMode::External).unwrap();
        let carried: Vec<ItemId> = e.st.items.on(ActorId::Person(who)).iter().map(|it| it.id).collect();
        for id in carried {
            e.st.remove_item(id).unwrap();
        }
        (e, who, c)
    }

    fn to_bag(e: &mut Engine<MemStore>, who: PersonId, id: ItemId) {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: ActorId::Person(who) };
    }

    /// The engine frame of an act on items.
    fn act(cls: &str, roles: &[(Role, ItemId)]) -> ActFrame {
        ActFrame {
            cls: ClassId::new(cls).unwrap(),
            lemma: None,
            roles: roles.iter().map(|(r, id)| (*r, RoleFill::Entity(TargetRef::Item(*id)))).collect(),
            unbound: Vec::new(),
            source: we_contracts::scales::FrameSource::Free,
        }
    }

    /// The controller's frame of an act on items, through his handles.
    fn told(e: &mut Engine<MemStore>, c: ControllerId, cls: &str, roles: &[(Role, ItemId)]) -> Frame {
        let s = e.sessions.get_mut(&c).unwrap();
        Frame {
            class: ClassId::new(cls).unwrap(),
            roles: roles.iter().map(|(r, id)| (*r, EntityRef::Thing(Handle(s.handle(HKey::Item(*id)))))).collect(),
            amount: None,
        }
    }

    /// REQ-ACTS-MAT-5: a knife whetted with the core class `sharpen` works better in the craft engine
    /// than the same knife before (s12 3.3.2: the mark "sharp" lifts every cap by 15 %).
    #[test]
    fn a_whetted_knife_has_a_sharper_edge() {
        use we_acts_material::craft;
        let (mut e, who, _) = bare_handed(77);
        let knife = in_hand(&mut e, who, ItemKind::Tool, "knife", 0.15);
        let stick = in_hand(&mut e, who, ItemKind::Misc, "stick", 1.0);
        let af = act("craft.cut", &[(Role::Patient, stick), (Role::Instrument, knife)]);
        let acts = std::sync::Arc::clone(&e.acts);
        let edge = |e: &mut Engine<MemStore>| {
            let facts = e.act_facts(who, &acts.catalog);
            let Typed::Craft { frame, facts } = e.craft_typed(who, "cut", &af, &facts).unwrap() else { panic!("not a craft act") };
            let cap = facts.thing(&TargetRef::Item(knife)).unwrap().cap("edge").unwrap();
            (cap, craft::judge(&frame, &facts).unwrap().tool_q)
        };
        assert_eq!(edge(&mut e), (1.0, 1.0));
        let now = e.st.now;
        e.apply_act_contract(&[state_change(knife, SHARPENED)], false, now, "t.contract");
        let (cap, q) = edge(&mut e);
        assert!((cap - 1.15).abs() < 1e-9 && (q - 1.15).abs() < 1e-9, "cap {cap}, tool quality {q}");
    }

    /// REQ-ACTS-MAT-5: the core plan of polishing asks for no tool, so only the craft engine can tell
    /// that the whetstone is broken.
    #[test]
    fn a_broken_whetstone_does_not_polish() {
        use we_contracts::scales::RefuseReason;
        let (mut e, who, c) = bare_handed(78);
        let stick = in_hand(&mut e, who, ItemKind::Misc, "stick", 1.0);
        let stone = in_hand(&mut e, who, ItemKind::Tool, "whetstone", 0.3);
        let polish = told(&mut e, c, "craft.polish", &[(Role::Patient, stick)]);
        e.st.items.get_mut(stone).unwrap().state = ItemState::Broken;
        assert!(!e.dispatch_free_in(c, who, &polish, None).done);
        let log = e.st.acts.log.last().unwrap();
        assert_eq!(log.refusal.as_ref().map(|r| r.reason), Some(RefuseReason::ThingNoTool), "{log:?}");

        // Whole, it is let through to the roll (which may still fail).
        e.st.items.get_mut(stone).unwrap().state = ItemState::Whole;
        e.dispatch_free_in(c, who, &polish, None);
        let log = e.st.acts.log.last().unwrap();
        assert!(log.ok && log.refusal.is_none(), "{log:?}");
        assert!(!e.st.gaps.seen().any(|(k, _)| k.as_str() == "world.acts.typed"), "staged: {:?}", e.st.gaps);
    }

    /// s11 8.4: the hands that hold the thing of the act are usable. A plank that fills both hands is
    /// handed over by the one who holds it.
    #[test]
    fn a_two_handed_thing_in_the_hands_can_be_delivered() {
        let (mut e, who, c) = bare_handed(79);
        let other = e.st.people.keys().find(|p| *p != who).unwrap();
        let plank = in_hand(&mut e, who, ItemKind::Float, "plank", 6.0);
        e.st.items.get_mut(plank).unwrap().grips = 2;
        let mut deliver = told(&mut e, c, "tr.deliver", &[(Role::Patient, plank)]);
        let to = e.sessions.get_mut(&c).unwrap().handle(HKey::Actor(ActorId::Person(other)));
        deliver.roles.insert(Role::Recipient, EntityRef::Stranger(Handle(to)));
        let r = e.dispatch_free_in(c, who, &deliver, None);
        assert!(r.done, "{r:?} log {:?} gaps {:?}", e.st.acts.log.last(), e.st.gaps);
        assert!(!e.st.gaps.seen().any(|(k, _)| k.as_str() == "world.acts.typed"), "staged: {:?}", e.st.gaps);
    }

    /// The body-care and trades engines get the hands usable for the act: a held two-handed thing
    /// fills both unless the act is done with it.
    #[test]
    fn hands_that_hold_the_thing_of_the_act_are_usable() {
        let (mut e, who, _) = bare_handed(80);
        let rope = in_hand(&mut e, who, ItemKind::Rope, "rope", 2.0);
        e.st.items.get_mut(rope).unwrap().grips = 2;
        let acts = std::sync::Arc::clone(&e.acts);
        let facts = e.act_facts(who, &acts.catalog);
        for (roles, hands) in [(vec![], 0), (vec![(Role::Instrument, rope)], 2)] {
            let af = act("body_care.sit_down", &roles);
            let Typed::BodyCare { facts: x, .. } = e.body_care_typed(who, "sit_down", &af, &facts, None).unwrap() else { panic!("not a body-care act") };
            assert_eq!(x.hands_free, Some(hands), "body care, {roles:?}");
            let af = act("tr.deliver", &roles);
            let Typed::Trades { facts: x, .. } = e.trades_typed(who, "tr.deliver", &af, &facts, None).unwrap() else { panic!("not a trades act") };
            assert_eq!(x.hands_free, Some(hands), "trades, {roles:?}");
        }
    }

    /// The food engine counts both hands on a held plank as usable when it kneads on it, and none
    /// when they hold something else.
    #[test]
    fn dough_is_kneaded_on_the_plank_in_both_hands() {
        let (mut e, who, _) = bare_handed(81);
        let dough = in_hand(&mut e, who, ItemKind::Food, "dough", 0.5);
        to_bag(&mut e, who, dough);
        let plank = in_hand(&mut e, who, ItemKind::Float, "plank", 6.0);
        e.st.items.get_mut(plank).unwrap().grips = 2;
        let af = act("food.knead", &[(Role::Patient, dough), (Role::Instrument, plank)]);
        let acts = std::sync::Arc::clone(&e.acts);
        let judged = |e: &mut Engine<MemStore>| {
            let facts = e.act_facts(who, &acts.catalog);
            let typed = e.food_typed(who, "knead", &af, &facts, None).unwrap();
            we_acts_material::judge_typed(&typed, None).map(|_| ()).map_err(|r| r.code)
        };
        assert_eq!(judged(&mut e), Ok(()));

        to_bag(&mut e, who, plank);
        let rope = in_hand(&mut e, who, ItemKind::Rope, "rope", 2.0);
        e.st.items.get_mut(rope).unwrap().grips = 2;
        assert_eq!(judged(&mut e), Err("hands_busy".to_string()));
    }

    /// s11 3.3, test 11: a name that resolves to nothing is refused as not seen. The family engine does
    /// not take another thing in its place, be it the food or the tool.
    #[test]
    fn a_vanished_thing_is_not_replaced_by_another() {
        use we_contracts::scales::RefuseReason;
        let (mut e, who, c) = bare_handed(82);
        let refused = |e: &Engine<MemStore>| e.st.acts.log.last().unwrap().refusal.as_ref().map(|r| r.reason);
        let gone = in_hand(&mut e, who, ItemKind::Food, "bread", 0.5);
        let bread = in_hand(&mut e, who, ItemKind::Food, "bread", 0.5);
        let eat = told(&mut e, c, "food.eat", &[(Role::Patient, gone)]);
        e.st.remove_item(gone).unwrap();
        let before = e.st.items.get(bread).unwrap().clone();
        assert!(!e.dispatch_free_in(c, who, &eat, None).done);
        assert_eq!(refused(&e), Some(RefuseReason::ThingNotSeen), "{:?}", e.st.acts.log.last());
        assert_eq!(e.st.items.get(bread), Some(&before));

        let lost = in_hand(&mut e, who, ItemKind::Tool, "knife", 0.15);
        let cut = told(&mut e, c, "food.cut", &[(Role::Patient, bread), (Role::Instrument, lost)]);
        e.st.remove_item(lost).unwrap();
        in_hand(&mut e, who, ItemKind::Tool, "knife", 0.15);
        // One hand is free for a knife.
        to_bag(&mut e, who, bread);
        let before = e.st.items.get(bread).unwrap().clone();
        assert!(!e.dispatch_free_in(c, who, &cut, None).done);
        assert_eq!(refused(&e), Some(RefuseReason::ThingNotSeen), "{:?}", e.st.acts.log.last());
        assert_eq!(e.st.items.get(bread), Some(&before));
    }

    /// A bare-handed person on a field of his site (the street of the derived graph, made a field)
    /// with his controller, and the plot of the field.
    fn on_field(seed: u64) -> (Engine<MemStore>, PersonId, ControllerId, TargetRef) {
        let (mut e, who, c) = bare_handed(seed);
        let site = e.st.people.get(who).unwrap().core.site;
        let g = e.graphs.get_mut(&site).unwrap();
        let field = g.street;
        g.graph.places.iter_mut().find(|p| p.id == field).unwrap().kind = PlaceKind::Field;
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), field));
        (e, who, c, TargetRef::Place(field))
    }

    /// The land frame and facts the world builds for an act, staged by its full class id.
    fn land_facts(e: &mut Engine<MemStore>, who: PersonId, af: &ActFrame) -> Result<(we_acts_material::land::LaFrame, we_acts_material::land::LaFacts), NotStaged> {
        let acts = std::sync::Arc::clone(&e.acts);
        let facts = e.act_facts(who, &acts.catalog);
        // Threshing reads the lots of the land store, which the dispatch loads before the staging.
        acts.load_states(&e.st.acts);
        let typed = e.material_typed(we_acts_material::common::LAND, who, af, &facts, None);
        acts.release_states();
        match typed? {
            Typed::Land { frame, facts, .. } => Ok((frame, facts)),
            other => panic!("not a land act: {other:?}"),
        }
    }

    /// The grip of the species reaches the land engine (s12 3.6.2 body gate, s11 3.4): plowing asks for a
    /// grip of 0.5, so a species with a weaker one is refused, and one as strong as a human's is not.
    #[test]
    fn land_acts_are_judged_by_the_grip_of_the_species() {
        use we_acts_material::land::{self, LandStore};
        let (mut e, who, _, _) = on_field(85);
        in_hand(&mut e, who, ItemKind::Tool, "spade", 2.0);
        let acts = Arc::clone(&e.acts);
        let mut facts = e.act_facts(who, &acts.catalog);
        assert_eq!(facts.species, we_acts::human_caps());
        for (grip, want) in [(1.0, Ok(())), (0.4, Err("species_cannot".to_string()))] {
            facts.species.grip = grip;
            let Typed::Land { frame, facts: seen, .. } = e.land_typed(who, "plow", &act("land.plow", &[]), &facts, None).unwrap() else {
                panic!("not a land act");
            };
            assert_eq!(land::judge(&frame, &seen, &LandStore::default()).map(|_| ()).map_err(|r| r.code), want, "grip {grip}");
        }
    }

    /// DECISIONS 40 for the land family: a broken spade named as the tool does not plow, and the whole
    /// stick in the other hand does not take its place. Not named, it is passed over for the stick.
    #[test]
    fn a_named_broken_spade_does_not_plow() {
        use we_acts_material::land::{self, LandStore};
        let (mut e, who, c, _) = on_field(83);
        let spade = in_hand(&mut e, who, ItemKind::Tool, "spade", 2.0);
        let stick = in_hand(&mut e, who, ItemKind::Misc, "stick", 0.8);
        let judged = |e: &mut Engine<MemStore>, roles: &[(Role, ItemId)]| {
            let (frame, facts) = land_facts(e, who, &act("land.plow", roles)).unwrap();
            land::judge(&frame, &facts, &LandStore::default()).map(|r| r.tool.and_then(|t| t.item)).map_err(|r| r.code)
        };
        let named = [(Role::Instrument, spade)];
        assert_eq!(judged(&mut e, &named), Ok(Some(TargetRef::Item(spade))));
        e.st.items.get_mut(spade).unwrap().state = ItemState::Broken;
        assert_eq!(judged(&mut e, &named), Err("no_tool".to_string()));
        assert_eq!(judged(&mut e, &[]), Ok(Some(TargetRef::Item(stick))));

        // In the world the act is not done and leaves no plot behind.
        let plow = told(&mut e, c, "land.plow", &named);
        let r = e.dispatch_free_in(c, who, &plow, None);
        assert!(!r.done, "{r:?}");
        assert!(!e.st.acts.log.last().unwrap().ok, "{:?}", e.st.acts.log.last());
        let land = FamilyId::new(we_acts_material::common::LAND).unwrap();
        assert_eq!(e.st.acts.family_state.get(&land), None, "the plot is unchanged");
        assert!(!e.st.gaps.seen().any(|(k, _)| k.as_str() == "world.acts.typed"), "staged: {:?}", e.st.gaps);

        // In reach but not in the hand it is known as broken too.
        to_bag(&mut e, who, spade);
        let (_, facts) = land_facts(&mut e, who, &act("land.plow", &[])).unwrap();
        let broken = |items: &[land::LaItem]| items.iter().map(|i| (i.id.clone(), i.broken)).collect::<Vec<_>>();
        assert_eq!(broken(&facts.near), [(TargetRef::Item(spade), true)]);
        assert_eq!(broken(&facts.held), [(TargetRef::Item(stick), false)]);
    }

    /// s11 8.4 for the land family: the hand that holds a thing of the act is usable, the hand that
    /// holds another thing is not. With a spade in one hand and a rope in the other he plows with the
    /// spade; with seed and a rope he sows the seed he names, and has no hand to sow with otherwise.
    #[test]
    fn land_acts_have_the_hands_that_hold_their_things() {
        use we_acts_material::land::{self, LandStore};
        let (mut e, who, _, plot) = on_field(84);
        let rope = in_hand(&mut e, who, ItemKind::Rope, "rope", 1.0);
        let spade = in_hand(&mut e, who, ItemKind::Tool, "spade", 2.0);
        let seed = in_hand(&mut e, who, ItemKind::Misc, "wheat", 1.0);
        for id in [rope, spade, seed] {
            e.st.items.get_mut(id).unwrap().grips = 1;
        }
        let judged = |e: &mut Engine<MemStore>, cls: &str, roles: &[(Role, ItemId)], store: &LandStore| {
            let (frame, facts) = land_facts(e, who, &act(cls, roles)).unwrap();
            (facts.actor.free_hands, land::judge(&frame, &facts, store).map(|_| ()).map_err(|r| r.code))
        };

        to_bag(&mut e, who, seed);
        let wild = LandStore::default();
        assert_eq!(judged(&mut e, "land.plow", &[(Role::Instrument, spade)], &wild), (1, Ok(())));
        assert_eq!(judged(&mut e, "land.plow", &[], &wild).0, 0);

        to_bag(&mut e, who, spade);
        e.st.items.get_mut(seed).unwrap().at = ItemAt::Person { slot: PersonSlot::Hand, holder: ActorId::Person(who) };
        let mut tilled = LandStore::default();
        tilled.plot(&plot).tilled = 1.0;
        assert_eq!(judged(&mut e, "land.sow", &[(Role::Material, seed)], &tilled), (1, Ok(())));
        assert_eq!(judged(&mut e, "land.sow", &[], &tilled), (0, Err("no_tool".to_string())));
    }

    /// A plot class works the ground the actor stands on. Another thing named as its patient is not
    /// replaced by the plot: the act is not staged.
    #[test]
    fn a_named_patient_is_not_replaced_by_the_plot() {
        let (mut e, who, _, plot) = on_field(85);
        let spade = in_hand(&mut e, who, ItemKind::Tool, "spade", 2.0);
        let bread = in_hand(&mut e, who, ItemKind::Food, "bread", 0.5);
        let mut af = act("land.plow", &[(Role::Instrument, spade), (Role::Patient, bread)]);
        let why = land_facts(&mut e, who, &af).unwrap_err();
        assert!(why.contains("not the plot"), "{why}");
        af.roles.insert(Role::Patient, RoleFill::Entity(plot.clone()));
        let (frame, _) = land_facts(&mut e, who, &af).unwrap();
        assert_eq!(frame.patient, Some(we_acts_material::land::LaRef::Plot(plot)));
    }

    /// The land family has the air and the rain of the place of the actor: rain falls on the field,
    /// not on a threshing floor under a roof, where the air is that of the dwelling.
    #[test]
    fn rain_does_not_fall_on_a_threshing_floor_indoors() {
        let mut cfg = EngineConfig::bare();
        cfg.bare_weather.as_mut().unwrap().precip_mm_h = 2.0;
        let (mut e, who) = world(86, cfg);
        let site = e.st.people.get(who).unwrap().core.site;
        let (home, open) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);
        for (at, indoors, rain) in [(open, false, 2.0), (home, true, 0.0)] {
            assert!(crate::engine::put(&mut e.st, ActorId::Person(who), at));
            let (_, facts) = land_facts(&mut e, who, &act("land.thresh", &[])).unwrap();
            assert_eq!((facts.place.rain_mm, facts.place.snow_mm), (rain, 0.0), "indoors {indoors}");
            assert_eq!(facts.place.t_c, e.act_air(who, indoors).unwrap().0, "indoors {indoors}");
        }
    }

    /// The land acts have the ground the weather of the hour makes (s12 3.6.2 `surface_not`): no weeding
    /// in falling snow, no threshing on open ground in the rain. Rain makes no mud of a pavement, and snow
    /// is not counted as rain too.
    #[test]
    fn falling_snow_and_rain_make_the_ground_of_land_acts() {
        use we_acts_material::land::{self, LandStore};
        let (mut e, who, _, plot) = on_field(87);
        // The rain of three hours is more than the owner's threshold (s01 3.9).
        e.or.cfg.mud_rain_mm = Some(5.0);
        let site = e.st.people.get(who).unwrap().core.site;
        let (home, field) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);
        let weather = |e: &mut Engine<MemStore>, air_c: f64, snow_mm_h: f64| {
            let mut w = EngineConfig::bare().bare_weather.unwrap();
            (w.air_c, w.precip_mm_h, w.snow_mm_h) = (air_c, 2.0, snow_mm_h);
            e.or.weather = Some(std::sync::Arc::new(crate::genesis::ConstWeather(w)));
        };
        let code = |e: &mut Engine<MemStore>, cls: &str, store: &LandStore| {
            let (mut frame, mut facts) = land_facts(e, who, &act(cls, &[])).unwrap();
            if cls == "land.thresh" {
                frame.patient = store.lots.keys().next().map(|k| land::LaRef::Lot(*k));
                // The sheaves of the lot.
                facts.near.push(land::LaItem::new(TargetRef::Item(ItemId(u64::MAX)), SHEAVES, 11.5));
            }
            land::judge(&frame, &facts, store).map(|_| ()).map_err(|r| r.code)
        };
        let ground = |e: &mut Engine<MemStore>| {
            let p = land_facts(e, who, &act("land.thresh", &[])).unwrap().1.place;
            (p.surface, p.rain_mm, p.snow_mm)
        };
        let mut store = LandStore::default();
        store.plot(&plot).weeds = 0.5;
        store.lots.insert(1, land::Lot { crop: "wheat".into(), grain_kg: 5.0, place: plot.clone(), owner: None });
        assert_eq!(code(&mut e, "land.weed", &store), Ok(()));
        assert_eq!(code(&mut e, "land.thresh", &store), Ok(()));

        // The sample splits the snow off, or leaves it to the frost.
        for snow_mm_h in [2.0, 0.0] {
            weather(&mut e, -5.0, snow_mm_h);
            assert_eq!(ground(&mut e), (Some("snow".into()), 0.0, 2.0));
            assert_eq!(code(&mut e, "land.weed", &store), Err("frozen_ground".to_string()));
        }
        weather(&mut e, 8.0, 0.0);
        assert_eq!(ground(&mut e), (Some("mud".into()), 2.0, 0.0));
        assert_eq!(code(&mut e, "land.thresh", &store), Err("bad_surface".to_string()));
        assert_eq!(code(&mut e, "land.weed", &store), Ok(()), "wet soil can be weeded");

        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), home));
        assert_eq!(ground(&mut e), (None, 0.0, 0.0));
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), field));
        e.graphs.get_mut(&site).unwrap().graph.places.iter_mut().find(|p| p.id == field).unwrap().kind = PlaceKind::Street;
        assert_eq!(ground(&mut e), (None, 2.0, 0.0));
    }

    /// s01 3.9: without the owner's threshold rain makes no mud for an act either, and the act on open
    /// earth records the gap; one on a pavement or in dry weather does not.
    #[test]
    fn an_act_on_open_earth_records_the_undecided_mud() {
        let told_mud = |rain_mm_h: f64, mud_rain_mm: Option<f64>, paved: bool| {
            let (mut e, who, c, _) = on_field(88);
            e.or.cfg.mud_rain_mm = mud_rain_mm;
            let mut w = EngineConfig::bare().bare_weather.unwrap();
            (w.air_c, w.precip_mm_h) = (8.0, rain_mm_h);
            e.or.weather = Some(std::sync::Arc::new(crate::genesis::ConstWeather(w)));
            if paved {
                let site = e.st.people.get(who).unwrap().core.site;
                let g = e.graphs.get_mut(&site).unwrap();
                let here = g.street;
                g.graph.places.iter_mut().find(|p| p.id == here).unwrap().kind = PlaceKind::Street;
            }
            let (_, facts) = land_facts(&mut e, who, &act("land.thresh", &[])).unwrap();
            let muddy = facts.place.surface.as_deref() == Some("mud");
            let thresh = told(&mut e, c, "land.thresh", &[]);
            e.dispatch_free_in(c, who, &thresh, None);
            let gap = e.st.gaps.seen().any(|(k, about)| k.as_str() == we_sim::sky::MUD_GAP && about == Some(ACT_MUD_ABOUT));
            (muddy, gap)
        };
        assert_eq!(told_mud(2.0, None, false), (false, true));
        assert_eq!(told_mud(2.0, Some(5.0), false), (true, false), "a decided threshold");
        assert_eq!(told_mud(2.0, None, true), (false, false), "a pavement");
        assert_eq!(told_mud(0.0, None, false), (false, false), "no rain");
    }

    /// The mass of the things of a spec in the world, kg.
    fn kg_of(e: &Engine<MemStore>, spec: &str) -> f64 {
        e.st.items.iter().filter(|it| it.spec.as_str() == spec).map(|it| it.mass_kg).sum()
    }

    /// A field with one lot of reaped wheat and its sheaves lying there, reaped by the actor in the world.
    fn reaped(seed: u64) -> (Engine<MemStore>, PersonId, ControllerId, ItemId) {
        use we_acts_material::land::LandStore;
        let (mut e, who, c, plot) = on_field(seed);
        let sickle = in_hand(&mut e, who, ItemKind::Tool, "sickle", 0.5);
        let mut store = LandStore::default();
        let p = store.plot(&plot);
        (p.crop, p.tilled, p.sown, p.density, p.ripe) = (Some("wheat".to_string()), 1.0, 1.0, 1.0, true);
        let ripe = we_contracts::simple::SimpleValue::of(&store).unwrap();
        let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
        let reap = told(&mut e, c, "land.reap", &[]);
        for _ in 0..60 {
            // A fumble cuts the hand, and a hurt hand reaps nothing more.
            e.st.people.get_mut(who).unwrap().body.as_mut().unwrap().wounds.clear();
            e.st.acts.family_state.insert(id.clone(), ripe.clone());
            e.dispatch_free_in(c, who, &reap, None);
            let made: Vec<ItemId> = e.st.items.iter().filter(|it| it.spec.as_str() == SHEAVES).map(|it| it.id).collect();
            if let [sheaves] = made[..] {
                assert!(!e.st.gaps.seen().any(|(k, _)| k.as_str() == "world.acts.made_lost"), "the sheaves are made: {:?}", e.st.gaps);
                to_bag(&mut e, who, sickle);
                return (e, who, c, sheaves);
            }
        }
        panic!("nothing reaped: log {:?} gaps {:?}", e.st.acts.log.last(), e.st.gaps);
    }

    fn stored_land(e: &Engine<MemStore>) -> we_acts_material::land::LandStore {
        let id = FamilyId::new(we_acts_material::common::LAND).unwrap();
        serde_json::from_value(e.st.acts.family_state[&id].get().clone()).unwrap()
    }

    /// s12 3.6.2: threshing uses up the sheaves it makes grain and straw of. They lie on the field, named by
    /// nobody, and the mass they lose is the mass of what is made.
    #[test]
    fn threshing_uses_up_the_sheaves() {
        let (mut e, who, c, _) = reaped(88);
        let thresh = told(&mut e, c, "land.thresh", &[]);
        let all = |e: &Engine<MemStore>| (kg_of(e, SHEAVES), kg_of(e, "wheat"), kg_of(e, "straw"));
        let grain = |e: &Engine<MemStore>| stored_land(e).lots.values().map(|l| l.grain_kg).sum::<f64>();
        let (before, lot) = (all(&e), grain(&e));
        let mut tries = 0;
        while kg_of(&e, "wheat") <= before.1 {
            tries += 1;
            assert!(tries < 60, "nothing threshed: log {:?} gaps {:?}", e.st.acts.log.last(), e.st.gaps);
            e.st.people.get_mut(who).unwrap().body.as_mut().unwrap().wounds.clear();
            e.dispatch_free_in(c, who, &thresh, None);
        }
        let after = all(&e);
        let (lost, wheat, straw) = (before.0 - after.0, after.1 - before.1, after.2 - before.2);
        assert!(lost > 0.0 && (lost - wheat - straw).abs() < 1e-6, "lost {lost}, wheat {wheat}, straw {straw}");
        assert!((lot - grain(&e) - wheat).abs() < 1e-6, "the lot has the grain left in the sheaves");
        assert!(!e.st.gaps.seen().any(|(k, _)| k.as_str() == "world.acts.typed"), "staged: {:?}", e.st.gaps);
        assert!(!e.st.gaps.seen().any(|(k, _)| k.as_str() == "world.acts.made_lost"), "grain and straw are made: {:?}", e.st.gaps);
    }

    /// Threshing takes the sheaves named and nothing else: a loaf is not replaced by the lot of the place,
    /// and a lot whose sheaves are gone gives no grain.
    #[test]
    fn threshing_needs_the_sheaves_themselves() {
        use we_acts_material::land::LaRef;
        let (mut e, who, c, sheaves) = reaped(89);
        let lot = *stored_land(&e).lots.keys().next().unwrap();
        let mine = TargetRef::Item(sheaves);
        let (frame, facts) = land_facts(&mut e, who, &act("land.thresh", &[(Role::Patient, sheaves)])).unwrap();
        assert_eq!(frame.patient, Some(LaRef::Lot(lot)));
        assert_eq!(facts.near.iter().filter(|i| i.id == mine).count(), 1, "{:?}", facts.near);

        // Carried to another place they are still that wheat.
        let site = e.st.people.get(who).unwrap().core.site;
        let (home, field) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);
        let lying = e.st.items.get(sheaves).unwrap().at.clone();
        to_bag(&mut e, who, sheaves);
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), home));
        let (frame, _) = land_facts(&mut e, who, &act("land.thresh", &[])).unwrap();
        assert_eq!(frame.patient, Some(LaRef::Lot(lot)));
        e.st.items.get_mut(sheaves).unwrap().at = lying;
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), field));

        let bread = in_hand(&mut e, who, ItemKind::Food, "bread", 0.5);
        to_bag(&mut e, who, bread);
        let why = land_facts(&mut e, who, &act("land.thresh", &[(Role::Patient, bread)])).unwrap_err();
        assert!(why.contains("no sheaves"), "{why}");
        let (land, wheat, kg) = (stored_land(&e), kg_of(&e, "wheat"), kg_of(&e, SHEAVES));
        let named = told(&mut e, c, "land.thresh", &[(Role::Patient, bread)]);
        e.dispatch_free_in(c, who, &named, None);
        assert_eq!((stored_land(&e).lots, kg_of(&e, "wheat"), kg_of(&e, SHEAVES)), (land.lots.clone(), wheat, kg));

        e.st.remove_item(sheaves).unwrap();
        let why = land_facts(&mut e, who, &act("land.thresh", &[])).unwrap_err();
        assert!(why.contains("are gone"), "{why}");
        let thresh = told(&mut e, c, "land.thresh", &[]);
        for _ in 0..5 {
            e.dispatch_free_in(c, who, &thresh, None);
        }
        assert_eq!((stored_land(&e).lots, kg_of(&e, "wheat")), (land.lots, wheat));
    }

    /// The food engine knows no water in a vessel yet. A drink from it, or a boiling that would use it, is a gap
    /// that says so and no certain refusal; without any water the boiling is refused for the lack of it.
    #[test]
    fn the_water_in_a_vessel_is_a_gap_of_the_food_acts() {
        use super::super::elements::HeldWater;
        let (mut e, who, _, place) = on_field(90);
        let TargetRef::Place(place) = place else { panic!("no place") };
        super::super::tests_typed::put_fire(&mut e, who, place, true);
        let pot = in_hand(&mut e, who, ItemKind::Container, "small_pot", 0.8);
        let meat = in_hand(&mut e, who, ItemKind::Food, "meat", 0.5);
        to_bag(&mut e, who, meat);
        let acts = std::sync::Arc::clone(&e.acts);
        let stage = |e: &mut Engine<MemStore>, cls: &str, roles: &[(Role, ItemId)]| {
            let facts = e.act_facts(who, &acts.catalog);
            e.food_typed(who, cls, &act(&format!("food.{cls}"), roles), &facts, None)
        };
        let boil = [(Role::Patient, meat), (Role::Instrument, pot)];
        let Typed::Food { frame, facts } = stage(&mut e, "boil", &boil).unwrap() else { panic!("not a food act") };
        assert_eq!(food::judge(&frame, &facts).err().map(|r| r.code), Some("no_water".to_string()));

        e.acts_ext.elements.water.insert(pot, HeldWater { kg: 1.5, temp_c: 15.0, boiled: false });
        let cases: [(&str, &[(Role, ItemId)]); 3] = [("boil", &boil), ("drink", &[(Role::Patient, pot)]), ("drink", &[])];
        for (cls, roles) in cases {
            let why = stage(&mut e, cls, roles).unwrap_err();
            assert!(why.contains("the water in a vessel is not a food"), "{cls} {roles:?}: {why}");
        }
        // An act that needs no water is not held up by it.
        assert!(stage(&mut e, "eat", &[(Role::Patient, meat)]).is_ok());
    }

    /// Raw meat thawed over a lit torch is still raw, with the risk of raw meat.
    #[test]
    fn thawed_meat_is_still_raw() {
        let (mut e, who) = world(72, EngineConfig::bare());
        let me = ActorId::Person(who);
        let c = e.attach(who, ControlMode::External).unwrap();
        // Free hands: whatever genesis put in them goes to the bag.
        let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for id in carried {
            e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        }
        let torch = in_hand(&mut e, who, ItemKind::Light, "torch", 0.5);
        e.st.items.get_mut(torch).unwrap().state = ItemState::Lit;
        let meat = in_hand(&mut e, who, ItemKind::Food, "meat", 0.5);
        let raw = food_now(&e, meat);
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(meat));
        let thaw = Frame {
            class: ClassId::new("food.thaw").unwrap(),
            roles: [(Role::Patient, EntityRef::Thing(Handle(h)))].into_iter().collect(),
            amount: None,
        };
        // The heating step has a roll; the dice of each attempt differ.
        let mut tries = 0;
        while !e.dispatch_free_in(c, who, &thaw, None).done {
            tries += 1;
            assert!(tries < 20, "no thawing succeeded: log {:?} gaps {:?}", e.st.acts.log.last(), e.st.gaps);
            e.st.items.get_mut(meat).unwrap().at = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        }
        assert!(!e.st.gaps.seen().any(|(k, _)| k.as_str() == "world.acts.typed"), "staged: {:?}", e.st.gaps);
        let state = food_now(&e, meat);
        assert!(state.has(FoodLabel::Raw) && !state.has(FoodLabel::Cooked), "{state:?}");
        assert_eq!(food::food_risk_permille(&state, 1.0), food::food_risk_permille(&raw, 1.0));
        assert_ne!(e.st.entity_states.get(&TargetRef::Item(meat)).map(|k| k.as_str()), Some(COOKED));
    }

    /// Acts have the light the observation and the scene have: the daylight factor of the light
    /// class of the room, the sky share under a canopy, the open sky else. A home is a room with a
    /// window (s09 `LIGHT_OF`), light enough for hand work on a dull day (3 000 lx outside).
    #[test]
    fn acts_have_the_light_of_their_place() {
        use crate::surround::{DF_INNER, DF_WINDOW};
        use we_contracts::scales::Light;
        let mut cfg = EngineConfig::bare();
        cfg.bare_lux = Some(3_000.0);
        let (mut e, who) = world(73, cfg);
        let site = e.st.people.get(who).unwrap().core.site;
        let (home, open) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);
        let acts = std::sync::Arc::clone(&e.acts);
        let seen = |e: &mut Engine<MemStore>, at: PlaceId| {
            assert!(crate::engine::put(&mut e.st, ActorId::Person(who), at));
            (e.act_lux(who).unwrap(), e.act_facts(who, &acts.catalog).place.lux_ok)
        };
        let (lux, ok) = seen(&mut e, home);
        assert!((lux - 3_000.0 * DF_WINDOW).abs() < 1e-9 && ok, "a home is a windowed room: {lux}");
        assert_eq!(seen(&mut e, open), (3_000.0, true));
        let g = e.graphs.get_mut(&site).unwrap();
        g.graph.places.iter_mut().find(|p| p.id == home).unwrap().light = Light::Indoor;
        g.graph.places.iter_mut().find(|p| p.id == open).unwrap().sky_light = Some(0.002);
        let (lux, ok) = seen(&mut e, home);
        assert!((lux - 3_000.0 * DF_INNER).abs() < 1e-9 && !ok, "an inner room: {lux}");
        let (lux, ok) = seen(&mut e, open);
        assert!((lux - 6.0).abs() < 1e-9 && !ok, "{lux}");
    }

    /// REQ-ACTS-MAT-5: a broken needle neither sews nor mends a torn shirt, and broken bellows do
    /// not blow a fire up. The whole ones do.
    #[test]
    fn a_broken_craft_tool_does_not_work() {
        use we_acts_material::craft;
        let (mut e, who) = world(76, EngineConfig::bare());
        let me = ActorId::Person(who);
        let shirt = in_hand(&mut e, who, ItemKind::Clothing, "shirt", 0.3);
        let needle = in_hand(&mut e, who, ItemKind::Tool, "needle", 0.005);
        in_hand(&mut e, who, ItemKind::Misc, "thread", 0.05);
        let bellows = in_hand(&mut e, who, ItemKind::Tool, "bellows", 2.0);
        e.st.items.get_mut(shirt).unwrap().state = ItemState::Broken;
        // Both hands free, everything within reach.
        let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
        for id in carried {
            e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot: PersonSlot::Bag, holder: me };
        }
        let acts = std::sync::Arc::clone(&e.acts);
        let staged = |e: &mut Engine<MemStore>, cls: &str| {
            let af = ActFrame {
                cls: ClassId::new(format!("craft.{cls}")).unwrap(),
                lemma: None,
                roles: [(Role::Patient, shirt), (Role::Instrument, needle)]
                    .into_iter()
                    .map(|(r, id)| (r, RoleFill::Entity(TargetRef::Item(id))))
                    .collect(),
                unbound: Vec::new(),
                source: we_contracts::scales::FrameSource::Free,
            };
            let facts = e.act_facts(who, &acts.catalog);
            match e.craft_typed(who, cls, &af, &facts).unwrap() {
                Typed::Craft { frame, facts } => (craft::judge(&frame, &facts), facts.place.bellows),
                other => panic!("{other:?}"),
            }
        };
        for cls in ["sew", "repair"] {
            for id in [needle, bellows] {
                e.st.items.get_mut(id).unwrap().state = ItemState::Whole;
            }
            let (ruling, blown) = staged(&mut e, cls);
            assert_eq!(ruling.unwrap().tool, Some(TargetRef::Item(needle)), "{cls}");
            assert!(blown, "{cls}");
            for id in [needle, bellows] {
                e.st.items.get_mut(id).unwrap().state = ItemState::Broken;
            }
            let (ruling, blown) = staged(&mut e, cls);
            assert_eq!(ruling.unwrap_err().code, "things.no_tool", "{cls}");
            assert!(!blown, "{cls}");
        }
    }

    /// Passing the human card on changes nothing for a human: every class of the three tables
    /// has the species verdict it has with unknown abilities.
    #[test]
    fn the_human_card_has_every_ability_the_tables_grant_a_human() {
        let human = abilities(&we_acts::human_caps());
        for (k, c) in &body_care::data().classes {
            assert_eq!(
                body_care::species_ok(&c.species, Some(&human)),
                body_care::species_ok(&c.species, None),
                "body_care.{k}: {}",
                c.species
            );
        }
        for (k, c) in &trades::data().classes {
            assert!(human.contains(&c.species), "trades.{k}: {}", c.species);
        }
        for c in paf::Caps::ALL {
            assert!(human.contains(c.key()), "play_art_faith: {}", c.key());
        }
    }

    /// The hands of a person's species reach the typed judges of body care and trades. Standing
    /// guard is work for a species with hands (s12 3.4.1) that names no free hand in its needs, so only
    /// the species card can refuse it: a body that cannot grip is refused, a human is not.
    #[test]
    fn body_care_and_trades_judge_a_native_by_its_own_hands() {
        use we_contracts::scales::RefuseReason;
        let model = native_model(&[(78, 0.4), (79, 0.12)]);
        let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 3;
        for (species, can) in [(None, true), (Some(SpeciesId(78)), true), (Some(SpeciesId(79)), false)] {
            let mut e = Engine::genesis(WorldSeed(82), &spec, EngineConfig::bare(), MemStore::new()).unwrap();
            e.or.model = Some(Arc::clone(&model));
            let who = e.info().head.unwrap();
            e.st.people.get_mut(who).unwrap().core.species = species;
            // Washing the hands needs hands, sitting down needs none.
            let acts = Arc::clone(&e.acts);
            let facts = e.act_facts(who, &acts.catalog);
            let refused = |cls: &str| {
                let af = ActFrame {
                    cls: ClassId::new(format!("body_care.{cls}").as_str()).unwrap(),
                    lemma: None,
                    roles: Default::default(),
                    unbound: Vec::new(),
                    source: we_contracts::scales::FrameSource::Free,
                };
                let typed = e.body_care_typed(who, cls, &af, &facts, None).unwrap();
                judge_typed(&typed, None).err().map(|r| r.reason())
            };
            assert_eq!(refused("wash_hands") == Some(RefuseReason::SpeciesCannot), !can, "{species:?} washes the hands");
            assert_eq!(refused("sit_down"), None, "{species:?} sits down");
            // The same through the whole act pipeline.
            let c = e.attach(who, ControlMode::External).unwrap();
            let guard = Frame { class: ClassId::new("tr.stand_guard").unwrap(), roles: Default::default(), amount: None };
            e.dispatch_free_in(c, who, &guard, None);
            let row = e.st.acts.log.last().unwrap();
            assert_eq!((row.class.as_str(), row.family.as_str()), ("tr.stand_guard", "trades"));
            let want = (!can).then_some(RefuseReason::SpeciesCannot);
            assert_eq!(row.refusal.as_ref().map(|r| r.reason), want, "{species:?} stands guard: gaps {:?}", e.st.gaps);
        }
    }
}
