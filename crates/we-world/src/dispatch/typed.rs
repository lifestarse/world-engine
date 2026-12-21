//! Typed family facts from the world state (spec-acts ACTS-1; w2 3.14, s12 2 and 3.1).
//!
//! The act pipeline hands a family only the generic `we_acts::Facts`. The full family engines
//! (food spoilage and nutrition, craft recipes, ...) read typed facts, which the world builds
//! here from its own stores and stages on the family adapter right before the attempt
//! (`MaterialFamily::stage_next`, `SocialFamily::stage`).
//!
//! Rule of this module: an act is staged only when the world holds every fact the typed engine
//! reads for it. A fact the world does not model (a hearth, a milk animal, lactation, a food
//! the food table does not know) is never guessed: the act then takes the generic path as
//! before and the reason is recorded once as a gap (`world.acts.typed`).
use super::residue::Staged;
use crate::engine::Engine;
use std::collections::BTreeMap;
use we_acts::{ActsCatalog, Facts, FamilyId};
use we_acts_material::food::{self, FoodState};
use we_acts_material::typed::Typed;
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFrame, EntityFacts, RoleFill};
use we_contracts::items::Item;
use we_contracts::keys::{ClassId, StateKey};
use we_contracts::scales::{EntityKind, ItemKind, ItemState, Role};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId};
use we_core::record::EventStore;

/// Why an act was not staged (the detail of the `world.acts.typed` gap).
pub(crate) type NotStaged = String;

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

/// The food state of a world item: the stored one (`ActsExt.food`), else the fresh state of
/// its spec in the food table (a spoiled item starts at the spoiled level). None when the spec
/// is not a food of the table.
pub fn food_state_of(stored: &BTreeMap<ItemId, FoodState>, it: &Item) -> Option<FoodState> {
    if let Some(s) = stored.get(&it.id) {
        return Some(s.clone());
    }
    let key = it.spec.as_str();
    food::data().foods.get(key)?;
    let spoil = if it.state == ItemState::Broken { spoiled_from() } else { 0.0 };
    Some(food::new_state(key, &[], spoil))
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

fn role_entity(af: &ActFrame, r: Role) -> Option<TargetRef> {
    match af.roles.get(&r) {
        Some(RoleFill::Entity(e)) => Some(e.clone()),
        _ => None,
    }
}

impl<S: EventStore> Engine<S> {
    /// Fills the generic facts of the world items among the entities (s11 3.8): the spec word,
    /// the props of kind, word and state from the catalogue, the mass, the state and the owner
    /// of the item registry, and the item kind. Without them every core step with a prop or
    /// tool need refuses (spec-acts ACTS-3), so no family hook is ever reached.
    pub(crate) fn fill_thing_facts(&self, cat: &ActsCatalog, actor: ActorId, facts: &mut Facts) {
        let ids: Vec<ItemId> = facts
            .act
            .entities
            .iter()
            .filter_map(|(id, e)| match id {
                TargetRef::Item(i) if e.kind == EntityKind::Thing => Some(*i),
                _ => None,
            })
            .collect();
        for id in ids {
            let Some(it) = self.st.items.get(id) else { continue };
            let Some(e) = facts.act.entities.get_mut(&TargetRef::Item(id)) else { continue };
            if e.words.is_empty() {
                e.words = vec![it.spec.as_str().to_string()];
            }
            let state = StateKey::new(it.state.key()).ok();
            e.props = cat.thing_props(Some(it.kind), &e.words, state.as_ref(), &[]);
            e.mass_kg = Some(it.mass_kg);
            e.state = state;
            if e.owner.is_none() {
                e.owner = it.owner;
            }
            e.mine = e.mine || it.owner == Some(actor);
            facts.item_kinds.insert(TargetRef::Item(id), it.kind);
        }
    }

    /// Builds the typed facts of the act's family from the world and stages them on the
    /// family adapter for the next attempt of the actor; the roles the typed engine binds are
    /// copied into the frame (`MaterialFamily::prebind`). An act the world cannot give typed
    /// facts for is left to the generic path and the reason recorded as a gap.
    pub(crate) fn stage_act(
        &mut self,
        reg: &super::FamilyRegistry,
        cat: &ActsCatalog,
        family: Option<&FamilyId>,
        person: PersonId,
        af: &mut ActFrame,
        facts: &Facts,
        step_s: Option<f64>,
    ) -> Staged {
        let Some(fid) = family else { return Staged::No };
        let Some(idx) = reg.material.iter().position(|m| &we_acts::ActFamily::id(m) == fid) else {
            return Staged::No;
        };
        let fam = &reg.material[idx];
        let typed = match self.material_typed(fid.as_str(), person, af, facts, step_s) {
            Ok(t) => t,
            Err(why) => {
                self.gap("world.acts.typed", why);
                return Staged::No;
            }
        };
        if let Err(e) = fam.stage_next(&self.st.acts, &af.cls, typed) {
            self.gap("world.acts.stage", e);
            return Staged::No;
        }
        *af = fam.prebind(cat, af, ActorId::Person(person), facts);
        Staged::Material { idx }
    }

    /// The world items among the entities of the facts, in id order.
    pub(crate) fn seen_items<'a>(&'a self, facts: &'a Facts) -> Vec<Seen<'a>> {
        facts
            .act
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
    /// indoors, the weather outside. None when the weather is unknown.
    pub(crate) fn act_air(&self, person: PersonId, indoors: bool) -> Option<(f64, f64)> {
        let site = self.st.people.get(person)?.core.site;
        let now = self.st.now;
        let (w, _) = we_sim::sky::outside_env(&self.st, &self.or, site, now)?;
        let rh = (w.rh * 100.0).clamp(0.0, 100.0);
        if indoors {
            let air = we_sim::sky::sheltered_env(&self.st, &self.or, site, now)
                .and_then(|e| e.air_c)
                .unwrap_or(w.air_c);
            return Some((air, rh));
        }
        Some((w.air_c, rh))
    }

    /// Light where the actor is, lx (the 2 % daylight factor of a windowed room indoors).
    pub(crate) fn act_lux(&self, person: PersonId, indoors: bool) -> Option<f64> {
        let site = self.st.people.get(person)?.core.site;
        let lux = self.lux_of(site, self.st.now)?;
        Some(if indoors { lux * crate::surround::DF_WINDOW } else { lux })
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
    /// the weather, the light and the place graph.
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
        let b = &facts.act.body;
        let sp = &facts.act.species;
        let mut actor = food::FoodActor::human(me);
        actor.alive = self.st.people.get(person).is_some_and(|p| p.core.alive);
        actor.awake = b.conscious && !b.asleep;
        actor.hands = sp.hands;
        actor.hands_free = b.free_hands;
        actor.mouth = sp.mouth;
        actor.pace = facts.tempo();
        actor.craft = facts.act.skills.get(&we_core::scale::SkillId::CRAFT).copied().unwrap_or(0.0);
        actor.cold_hands = b.cold_hands;
        // The menu scale 0..9 of the food family from the need levels 0..1.
        actor.hunger = facts.act.needs.hunger * 9.0;
        actor.thirst = facts.act.needs.thirst * 9.0;
        let mut ff = food::FoodFacts::new(actor);
        ff.now_min = self.st.now.minute().0;
        ff.step_s = step_s;
        let mut heat = Vec::new();
        for s in self.seen_items(facts) {
            let it = s.item;
            let key = it.spec.as_str();
            let state = food_state_of(&self.acts_ext.food, it);
            let tool = d.tools.tools.contains_key(key).then(|| key.to_string());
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
            ff.things.push(food::FoodThing {
                id: TargetRef::Item(it.id),
                food: state,
                tool,
                at,
                mass_kg: Some(it.mass_kg),
                count: 1,
                owner: it.owner,
            });
        }
        if !c.need.heat.is_empty() && heat.is_empty() {
            return Err(format!("food.{cls}: hearths and fires of a place are not modelled"));
        }
        let indoors = facts.act.place.indoors;
        let here = facts.act.place.id;
        let Some((air_c, rh_pct)) = self.act_air(person, indoors) else {
            return Err(format!("food.{cls}: the weather is unknown"));
        };
        let Some(lux) = self.act_lux(person, indoors) else {
            return Err(format!("food.{cls}: the light is unknown"));
        };
        if c.need.surface && !ff.things.iter().any(|t| t.at.reach() && t.caps().iter().any(|k| k == "surface")) {
            return Err(format!("food.{cls}: work surfaces of a place are not modelled"));
        }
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
            sun: !indoors && !facts.act.place.rain && lux >= SUN_LUX,
            lux,
            heat,
            ..food::FoodPlace::default()
        };
        let mut frame = food::FoodFrame::new(cls);
        for r in [Role::Patient, Role::Instrument, Role::Material, Role::Destination, Role::Source, Role::Recipient] {
            if let Some(e) = role_entity(af, r) {
                frame.roles.insert(r, food::Bind::Entity(e));
            }
        }
        Ok(Typed::Food { frame, facts: ff })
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
        let cls = class_key(&af.cls, family);
        match family {
            k::FOOD => self.food_typed(person, cls, af, facts, step_s),
            other => Err(format!("{other}: typed facts of this family are not built yet")),
        }
    }
}
