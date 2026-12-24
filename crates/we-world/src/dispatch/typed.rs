//! Typed family facts from the world state (spec-acts ACTS-1; w2 3.14, s12 2 and 3.1-3.4).
//!
//! The act pipeline hands a family only the generic `we_acts::Facts`. The full family engines
//! (food spoilage and nutrition, craft recipes, body care, trades, ...) read typed facts, which
//! the world builds here from its own stores and stages on the family adapter right before the
//! attempt (`MaterialFamily::stage_next`; the social families in `super::social`).
//!
//! Families staged: food, craft, body care, trades and the field work of land/animals (its land
//! store is the family state of `WorldState.acts`, saved with the world and ticked by the day
//! upkeep, see `land_typed`). Elements (water, ice, ground, fires and air of a place) are not.
//!
//! Rule of this module: an act is staged only when the world holds every fact the typed engine
//! reads for it, or when the engine reads a missing fact as unknown (body care and trades:
//! "absent = unknown, never forbids"). A fact the world does not model (a hearth, a milk animal,
//! lactation, a food the food table does not know) is never guessed: the act then takes the
//! generic path as before and the reason is recorded as a gap (`world.acts.typed`).
use super::residue::Staged;
use crate::engine::Engine;
use std::collections::BTreeMap;
use we_acts::{ActsCatalog, Facts, FamilyId};
use we_acts_material::food::{self, FoodState};
use we_acts_material::typed::Typed;
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFrame, EntityFacts, RoleFill};
use we_contracts::items::Item;
use we_contracts::keys::ClassId;
use we_contracts::scales::{EntityKind, ItemKind, ItemState, PlaceKind, Role};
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

/// The land classes the world stages (`land_typed`): field work on the plot of the actor's
/// place and threshing its lots.
pub const LAND_STAGED: [&str; 6] = ["plow", "sow", "plant", "weed", "reap", "thresh"];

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

fn role_entity(af: &ActFrame, r: Role) -> Option<TargetRef> {
    match af.roles.get(&r) {
        Some(RoleFill::Entity(e)) => Some(e.clone()),
        _ => None,
    }
}

impl<S: EventStore> Engine<S> {
    /// Builds the typed facts of the act's family from the world and stages them on the
    /// family adapter for the next attempt of the actor (`MaterialFamily::stage_next`,
    /// `SocialFamily::stage`); the roles a material engine binds are copied into the frame
    /// (`MaterialFamily::prebind`). An act the world cannot give typed
    /// facts for is left to the generic path and the reason recorded as a gap.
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
        let (w, _) = we_sim::sky::outside_env(&self.st, &self.or, site, now).ok_or("the weather is unknown")?;
        Ok((w.air_c, (w.rh * 100.0).clamp(0.0, 100.0)))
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
        let (air_c, rh_pct) = self.act_air(person, indoors).map_err(|why| format!("food.{cls}: {why}"))?;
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
        let b = &facts.act.body;
        let alive = self.st.people.get(person).is_some_and(|p| p.core.alive);
        let in_water = b.posture == we_contracts::scales::CoarsePosture::InWater;
        [
            ("alive", alive),
            ("awake", !b.asleep),
            ("conscious", b.conscious),
            ("not_in_water", !in_water),
            ("light", facts.act.place.lux_ok),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
    }

    /// The entities the act sees (s11 Facts entities): what the actor holds and the role
    /// targets bound to what the person perceives.
    pub(crate) fn visible_of(facts: &Facts) -> std::collections::BTreeSet<TargetRef> {
        facts.act.entities.keys().cloned().collect()
    }

    /// Typed facts of a craft act (s12 3.3.1): the actor from the body (hand fitness and lifting
    /// strength scaled from the family's reference human by the body capacities), the things in
    /// reach from the item records, the place from the light, the place graph and the lit things.
    pub(crate) fn craft_typed(&self, person: PersonId, cls: &str, af: &ActFrame, facts: &Facts) -> Result<Typed, NotStaged> {
        use we_acts_material::craft::{self, CraftActor, CraftFacts, CraftFrame, CraftPlace, CraftThing};
        if !craft::data().actions.classes.contains_key(cls) {
            return Err(format!("craft.{cls}: not a class of the craft table"));
        }
        let me = ActorId::Person(person);
        let b = &facts.act.body;
        let sp = &facts.act.species;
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
        a.skill = facts.act.skills.get(&we_core::scale::SkillId::CRAFT).copied().unwrap_or(0.0);
        let mut cf = CraftFacts::new(a);
        let mut heat: Option<f64> = None;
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
            if it.state == ItemState::Lit {
                if let Some(c) = CraftPlace::heat_of(key) {
                    heat = Some(heat.map_or(c, |h: f64| h.max(c)));
                }
            }
            bellows |= key == "bellows";
            cf.things.push(t);
        }
        let indoors = facts.act.place.indoors;
        let lux = self.act_lux(person, indoors).ok_or_else(|| format!("craft.{cls}: the light is unknown"))?;
        cf.place = CraftPlace {
            id: facts.act.place.id.map(TargetRef::Place),
            heat_c: heat,
            water: self.place_is_water(person, facts.act.place.id),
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
        // Heat of a place (a hearth, a forge of a smithy) is not in the world: an act that needs
        // more heat than the lit things in reach give is left to the generic path, not refused.
        if let Err(r) = craft::judge(&frame, &cf) {
            if r.code == "place.no_heat" && heat.is_none() {
                return Err(format!("craft.{cls}: hearths and forges of a place are not modelled"));
            }
        }
        Ok(Typed::Craft { frame, facts: cf })
    }

    /// Typed facts of a body-care act (s12 3.2.1). The things the act needs are named in the
    /// body-care vocabulary ("cloth", "blade", "water"), which the item records do not carry:
    /// `have` and the place props stay unknown (never forbidding), the rest comes from the body.
    pub(crate) fn body_care_typed(&self, person: PersonId, cls: &str, af: &ActFrame, facts: &Facts, step_s: Option<f64>) -> Result<Typed, NotStaged> {
        use we_acts_material::body_care::{self, BcFacts, BcFrame};
        let mut frame = BcFrame::new(cls);
        if !body_care::data().classes.contains_key(&frame.class) {
            return Err(format!("body_care.{cls}: not a class of the body-care table"));
        }
        let mut x = BcFacts::new(ActorId::Person(person));
        x.flags = self.known_flags(person, facts);
        x.hands_free = Some(facts.act.body.free_hands);
        x.visible = Some(Self::visible_of(facts));
        x.place_id = facts.act.place.id.map(TargetRef::Place);
        x.tempo = facts.tempo();
        x.step_min = step_s.map(|s| s / 60.0);
        for (r, k) in [(Role::Patient, "patient"), (Role::Instrument, "instrument"), (Role::Material, "material"), (Role::Place, "place")] {
            if let Some(e) = role_entity(af, r) {
                frame.roles.insert(k.to_string(), e);
            }
        }
        Ok(Typed::BodyCare { frame, facts: x })
    }

    /// Typed facts of a trades act (s12 3.4.1): like body care, the body flags, the people at
    /// the place and the roles; the trades vocabulary of tools, places and domains, rights and
    /// consent stay unknown (never forbidding).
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
        x.flags = self.known_flags(person, facts);
        x.hands_free = Some(facts.act.body.free_hands);
        x.visible = Some(Self::visible_of(facts));
        x.place_id = facts.act.place.id.map(TargetRef::Place);
        x.people = facts.act.place.id.map(|here| {
            self.st.whereabouts.who_at(here).into_iter().filter(|a| *a != me).map(TargetRef::Actor).collect()
        });
        x.tempo = facts.tempo();
        x.step_min = step_s.map(|s| s / 60.0);
        Ok(Typed::Trades { frame, facts: x })
    }

    /// Typed facts of a land act (s12 3.6.1). The plots, lots and traps live in the land store,
    /// which is the family state of `WorldState.acts` (saved with the world, ticked by the day
    /// upkeep). The world stages the field work it holds every fact for: plow, sow, plant,
    /// weed, reap and thresh. The actor from the body facts and capacities, the things held
    /// and in reach from the item records, the place from the place graph (a field has soil,
    /// a room, a street or open water has none), the weather and the light. Trees, forage,
    /// grass, water nearby, creatures, herds and carcasses are not in the world: those classes,
    /// the beast classes, a soil the world does not know (a yard, a forest) and a draft tool
    /// (a plough needs a draft animal) take the generic path with a gap.
    pub(crate) fn land_typed(&self, person: PersonId, cls: &str, af: &ActFrame, facts: &Facts, step_s: Option<f64>) -> Result<Typed, NotStaged> {
        use we_acts_material::land::{self, LaActor, LaFacts, LaFrame, LaItem, LaPlace, LaRef};
        let d = land::data();
        let Some(c) = d.classes.get(cls) else {
            return Err(format!("land_animals.{cls}: not a class of the land table"));
        };
        if !LAND_STAGED.contains(&cls) {
            return Err(format!("land_animals.{cls}: trees, forage, grass, water nearby, creatures and herds of a place are not modelled"));
        }
        let me = ActorId::Person(person);
        let b = &facts.act.body;
        let sp = &facts.act.species;
        let Some(caps) = self.body_caps(person) else {
            return Err(format!("land_animals.{cls}: the actor has no body"));
        };
        let mut a = LaActor::human(me);
        a.alive = self.st.people.get(person).is_some_and(|p| p.core.alive);
        a.conscious = b.conscious;
        a.asleep = b.asleep;
        a.hands = sp.hands;
        a.free_hands = b.free_hands;
        // The grip of the reference adult (1.0, 40 kg) scaled by the body's strength.
        a.grip = caps.strength.clamp(0.0, 1.0);
        a.grip_kg *= caps.strength.max(0.0);
        a.posture = b.posture.key().to_string();
        a.pain = b.pain.clamp(0.0, 1.0);
        a.speed_mult = facts.tempo();
        a.skills = facts
            .act
            .skills
            .iter()
            .filter_map(|(id, v)| id.builtin_name().map(|n| (n.to_string(), *v)))
            .collect();
        let Some(here) = facts.act.place.id else {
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
        let (w, _) = we_sim::sky::outside_env(&self.st, &self.or, site, self.st.now)
            .ok_or_else(|| format!("land_animals.{cls}: the weather is unknown"))?;
        let indoors = facts.act.place.indoors;
        let lux = self.act_lux(person, indoors).ok_or_else(|| format!("land_animals.{cls}: the light is unknown"))?;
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
            t_c: w.air_c,
            rain_mm: w.precip_mm_h.max(0.0),
            snow_mm: w.snow_mm_h.max(0.0),
            // The ground cover (snow lying, ice, mud) is not in the world: no cover forbids.
            surface: None,
            lux,
            richness: 1.0,
            wet_days: 0,
            fish_density: 0.0,
        };
        let mut f = LaFacts::new(a, place);
        f.now_min = self.st.now.minute().0;
        f.day = self.st.now.minute().0.div_euclid(we_core::time::STD_DAY_MINUTES);
        for s in self.seen_items(facts) {
            if !s.facts.reach {
                continue;
            }
            let it = s.item;
            let mut li = LaItem::new(TargetRef::Item(it.id), it.spec.as_str(), it.mass_kg);
            li.kind = Some(it.kind.key().to_string());
            li.in_hand = s.facts.held;
            if s.facts.held {
                f.held.push(li);
            } else {
                f.near.push(li);
            }
        }
        if let Some(alt) = c.tools.iter().find(|t| t.with_.as_deref() == Some("draft") && f.held.iter().any(|i| i.tags().contains(&t.tag))) {
            return Err(format!("land_animals.{cls}: a {} needs a draft animal; animals are not modelled", alt.tag));
        }
        let mut frame = LaFrame::new(cls);
        if c.patient.iter().any(|k| k == "plot") {
            frame.patient = Some(LaRef::Plot(TargetRef::Place(here)));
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
        let cls = class_key(&af.cls, family);
        match family {
            k::FOOD => self.food_typed(person, cls, af, facts, step_s),
            k::CRAFT => self.craft_typed(person, cls, af, facts),
            k::BODY_CARE => self.body_care_typed(person, cls, af, facts, step_s),
            k::TRADES => self.trades_typed(person, cls, af, facts, step_s),
            // The element engine reads the water, ice, snow and ground of a place, its fires and
            // its air supply, none of which the world models.
            k::ELEMENTS => Err(format!("elements.{cls}: water, ice, ground, fires and air of a place are not modelled")),
            k::LAND => self.land_typed(person, cls, af, facts, step_s),
            other => Err(format!("{other}: typed facts of this family are not built")),
        }
    }
}
