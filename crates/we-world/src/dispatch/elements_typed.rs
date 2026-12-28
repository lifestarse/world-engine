//! Typed facts of the elements acts from the world state (s12 3.5; REQ-ACTS-MAT-ELEM): fire, water, ground
//! and shelter.
//!
//! What the world knows: the body of the actor and the things he holds or has at hand (with the water in his
//! vessels, `ElementStore.water`), the fire an act lit at his place (`ElementStore.fires`), the shelters built
//! at a place (`LinkWorldData.features`), the weather, the light, the kind of the place and, with a planet
//! model, the depth and flow of the water at a water place.
//!
//! What it does not know: how deep the frost is where the weather of the last months is unknown, what ice or puddles lie on it, and snow and mud
//! beyond what the snowpack of the site and the weather of the last hours tell (`Engine::act_outside`),
//! the temperature of open water (the ports read it from the weather history, the facts do not), cover at a
//! place that states none and has no finished shelter, the water supply of a building, the fuel that lies at
//! a place (branches, grass, leaves), and the fires a scene derives for a room (`NO_HEARTH`). Such a fact is
//! never replaced by a default. The act is judged with the unknown facts at their best (`unknown`): if it
//! could be done then, its outcome hangs on what nobody knows, and it is not staged; if it is refused even
//! so, the refusal is certain and the act is staged to be refused.
use super::elements::{shelter_share, too_wet};
use super::typed::{fires_unknown, soil_of, usable_hands, NotStaged, Seen, NO_HEARTH};
use crate::engine::Engine;
use crate::places::site_graph;
use crate::surround;
use we_acts::Facts;
use we_acts_material::craft::CraftActor;
use we_acts_material::elements::{self, ElClass, ElFacts, ElFire, ElFrame, ElItem, ElWater};
use we_acts_material::typed::Typed;
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFrame, RoleFill, SlotUse};
use we_contracts::control::Quantity;
use we_contracts::items::ItemAt;
use we_contracts::scales::{ItemState, PersonSlot, Role, Surface};
use we_contracts::space::Place;
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::record::EventStore;
use we_links::fire::acts::FIRE_MIN_O2_BAR;

/// What a broken thing still is: stuff to burn, eat, heat or dry. It is no tool, no vessel and no cover.
const BROKEN_KEEPS: [&str; 8] = [
    "fuel", "tinder", "food", "heatable", "fabric", "dryable", "water", "pourable",
];

/// The classes that take something, or the actor, to another place: their destination may be elsewhere.
const GOES: [&str; 4] = ["carry_fire", "carry_water", "light", "shelter"];

/// The kind of `ElFacts.water_near` that is a river, a lake or the sea.
const OPEN_WATER: &str = "open";

/// Deeper frost than this hinders who digs, m. // [unverified]
const FROST_HINDERS_M: f64 = 0.02;
/// The classes that dig.
const DIGS: [&str; 3] = ["dig_ditch", "dig_pit", "drain"];

const FROST_UNKNOWN: &str = "how deep the ground is frozen is not known";
const NO_LYING_SNOW: &str = "lying snow is not modelled";
const NO_COVER: &str = "cover from wind and rain is not modelled";
const NO_PLACE_FUEL: &str = "the fuel of the place is not modelled";

/// The water at a place, as `ElFacts.water_near` names it: by a tag of the place, else by its kind
/// (`elements_world.json` place_water), else open water when the place itself is water. The judge and the
/// ports both ask here, so a draw that is allowed has its source.
pub(super) fn water_near(pl: &Place, in_water: bool) -> Option<String> {
    let table = &elements::data().world.place_water;
    let tagged = pl.tags.iter().find_map(|t| table.tags.get(t.as_str()));
    tagged
        .or_else(|| table.kinds.get(pl.kind.key()))
        .cloned()
        .or_else(|| in_water.then(|| OPEN_WATER.to_string()))
}

/// What the world does not know about the surroundings of an act.
struct Gaps {
    /// Fires a scene would derive for the place.
    fires: bool,
    /// Depth and flow of the open water here.
    flow: bool,
    /// The place itself is water.
    in_water: bool,
    cover: bool,
}

/// A world item as the elements family sees it. `water_kg`: the water in it. The plain `pot` of the item
/// catalogue is the `small_pot` of the element tables.
fn el_item(s: &Seen<'_>, water_kg: Option<f64>) -> ElItem {
    let it = s.item;
    let spec = it.spec.as_str();
    let row = if spec == "pot" { "small_pot" } else { spec };
    let mut x = ElItem::of(TargetRef::Item(it.id), row, Some(it.kind.key()), it.mass_kg);
    x.spec = spec.to_string();
    x.lit = it.state == ItemState::Lit;
    x.wet = it.state == ItemState::Wet;
    x.worn = matches!(
        it.at,
        ItemAt::Person {
            slot: PersonSlot::Worn,
            ..
        }
    );
    x.in_hand = s.facts.held;
    x.owner = it.owner;
    if it.state == ItemState::Broken {
        x.tags.retain(|t| BROKEN_KEEPS.contains(&t.as_str()));
    } else {
        // One litre of water is one kilogram.
        x.cap_kg = we_space::items::capacity_l(spec);
        x.fill_water_kg = water_kg;
    }
    x
}

/// The classes that take a mass of water, snow or fuel: their amount is in kilograms.
const TAKES_KG: [&str; 7] = [
    "kindle",
    "feed",
    "set_fire",
    "draw_water",
    "pour",
    "melt_snow",
    "drain",
];

/// The frame of the family from the act frame: entities by role key, the text roles as words and a number.
/// `amount`: how much the controller named. Metres and cubic metres cannot be said yet, so any other class
/// refuses one.
fn el_frame(cls: &str, af: &ActFrame, amount: Option<&Quantity>) -> Result<ElFrame, &'static str> {
    let mut frame = ElFrame::new(cls);
    for (role, fill) in &af.roles {
        match fill {
            RoleFill::Entity(e) => {
                frame.roles.insert(role.key().to_string(), e.clone());
            }
            RoleFill::Text(t) => match role {
                Role::Manner => frame.manner = Some(t.clone()),
                Role::Topic => frame.topic = Some(t.clone()),
                Role::Amount => {
                    let n = t
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|x| x.is_finite() && *x >= 0.0);
                    frame.amount = Some(n.ok_or("the amount is not a number")?);
                }
                _ => return Err("a role that takes a thing is given as text"),
            },
        }
    }
    if let Some(q) = amount {
        if !TAKES_KG.contains(&cls.strip_prefix("el.").unwrap_or(cls)) {
            return Err("takes no amount");
        }
        frame.amount = Some(q.kg().ok_or("the amount is no mass")?);
    }
    frame.destination_person = matches!(frame.roles.get("destination"), Some(TargetRef::Actor(_)));
    Ok(frame)
}

/// The role that names a place other than `here` where the act works only on what is here.
fn elsewhere<'a>(key: &str, frame: &'a ElFrame, here: &TargetRef) -> Option<&'a str> {
    if key == "flee_fire" {
        return None;
    }
    frame
        .roles
        .iter()
        .find(|(r, e)| {
            matches!(e, TargetRef::Place(_))
                && *e != here
                && !(r.as_str() == "destination" && GOES.contains(&key))
        })
        .map(|(r, _)| r.as_str())
}

/// The shelter an act would build: the kind its manner names when it is feasible, else the first feasible.
fn shelter_pick(frame: &ElFrame, f: &ElFacts) -> Option<String> {
    let kinds = elements::shelter_kinds(f);
    let named = frame.manner.as_deref().filter(|m| kinds.contains(m));
    named.or(kinds.first().copied()).map(str::to_string)
}

/// The facts an act of class `c` hangs on that the world does not know, and the facts `f` with them as good
/// for the act as they could be. `frame` is bound.
fn unknown(
    c: &ElClass,
    frame: &ElFrame,
    f: &ElFacts,
    here: &TargetRef,
    g: &Gaps,
) -> (Vec<&'static str>, ElFacts) {
    let key = c.key.strip_prefix("el.").unwrap_or(&c.key);
    let fails = |need: &str| elements::need(need, c, frame, f).is_err();
    let indoors = f.env.indoors;
    let mut best = f.clone();
    let mut miss = Vec::new();

    let lacks_fire = match key {
        "feed" | "warm_self" | "heat_thing" | "boil" | "melt_snow" | "dry" => {
            !f.fires.iter().any(|x| x.lit)
        }
        "fan" | "carry_fire" => f.fires.is_empty(),
        // A torch or a candle is named by itself, and its state is known.
        "extinguish" => {
            f.fires.is_empty() && !matches!(frame.roles.get("patient"), Some(TargetRef::Item(_)))
        }
        "kindle" | "set_fire" => elements::flame_method(f).is_none(),
        _ => false,
    };
    if g.fires && lacks_fire {
        miss.push(NO_HEARTH);
        best.fires.push(ElFire {
            id: here.clone(),
            lit: true,
            smoulder: false,
            dist_m: Some(0.0),
        });
    }
    // The branches, grass or leaves of the place allow the act (s12 3.5.2), but the port has no such fuel.
    if matches!(key, "kindle" | "feed") && !fails("fuel") && !elements::fuel_at_hand(c, frame, f) {
        miss.push(NO_PLACE_FUEL);
    }

    let reads_flow = matches!(key, "dam" | "draw_water" | "wallow")
        || (g.in_water && matches!(key, "kindle" | "set_fire"));
    if g.flow && reads_flow {
        miss.push("the depth and flow of the water here are not known");
        best.env.water = ElWater {
            depth_m: 0.1,
            flow_ms: 0.1,
            wade: "ankle".into(),
            ..ElWater::default()
        };
    }
    if matches!(key, "dam" | "drain") && f.water_near.as_deref() == Some(OPEN_WATER) {
        miss.push("the temperature of the water here is not known");
    }
    if indoors
        && ((key == "draw_water" && fails("water_source"))
            || (key == "boil" && fails("water_in_container")))
    {
        miss.push("the water supply of a building is not modelled");
        best.water_near = Some("well".into());
    }

    // The place he goes to for shelter, when it is not the one where he is.
    let goes_to = frame
        .roles
        .get("destination")
        .filter(|d| matches!(d, TargetRef::Place(_)) && *d != here);
    match key {
        // Only the cover of that place counts, whatever roof he leaves.
        "shelter" if goes_to.is_some() => {
            if f.dest_cover.is_none() {
                miss.push(NO_COVER);
                best.dest_cover = Some(true);
            }
        }
        // The ground outdoors as it was left by the weather before now.
        _ if indoors => {}
        "dig_ditch" | "dig_pit" => {
            if f.frozen_ground.is_none() {
                miss.push(FROST_UNKNOWN);
            }
        }
        "drain" => {
            if fails("standing_water") {
                miss.push("standing water is not modelled");
                best.standing_water = true;
            }
            // Without a vessel he digs a channel.
            let mut things = f.held.iter().chain(&f.near);
            if f.frozen_ground.is_none() && !things.any(|i| i.has("bail") || i.has("container")) {
                miss.push(FROST_UNKNOWN);
            }
        }
        "break_ice" => {
            miss.push("ice and its thickness are not modelled");
            best.ice = true;
        }
        "melt_snow" if fails("snow_or_ice_at_hand") => {
            miss.push(NO_LYING_SNOW);
            best.env.surface = Some("snow".into());
        }
        "wallow" if !g.flow && fails("wallow_medium") => {
            miss.push("mud and snow left on the ground are not modelled");
            best.env.surface = Some("mud".into());
        }
        "build_shelter" => {
            best.materials.insert("snow".into());
            if shelter_pick(frame, &best) != shelter_pick(frame, f) {
                miss.push(NO_LYING_SNOW);
            }
        }
        "shelter"
            if g.cover && !f.materials.contains("branches") && !f.materials.contains("stones") =>
        {
            miss.push(NO_COVER);
            best.env.cover.push("cover".into());
        }
        "dry" if g.cover && fails("not_raining_open") => {
            miss.push(NO_COVER);
            best.env.cover.push("cover".into());
        }
        _ => {}
    }
    (miss, best)
}

impl<S: EventStore> Engine<S> {
    /// Depth, flow and wading level of the open water of a site for this body (w3 3.16), without its
    /// temperature. None without a planet model, or when no water is found near the site.
    fn open_water(&self, person: PersonId, site: SiteId) -> Option<ElWater> {
        let model = self.or.model.as_ref()?;
        let s = self.st.sites.get(site)?;
        let hydro = surround::hydro_of(&model.planet, s.lat, s.lon)?;
        let body = self.st.people.get(person)?.body.as_ref();
        let height_m = body
            .map(|b| b.profile.cm / 100.0)
            .filter(|h| h.is_finite() && *h > 0.0)
            .unwrap_or(crate::upkeep::DEFAULT_HEIGHT_M);
        let hpa = model
            .weather
            .site(we_sky::weather::engine::WeatherPoint::new(s.lat, s.lon))
            .ok()?
            .p_s_hpa;
        let w = surround::water_here(&hydro, None, height_m, &model.planet.channel_law(), hpa)?;
        Some(ElWater {
            depth_m: w.depth_m,
            flow_ms: w.flow_ms,
            wade: w.wade.key().to_string(),
            kind: Some(w.kind.as_str().to_string()),
            temp_c: None,
        })
    }

    /// Typed facts of an elements act (s12 3.5.1): the actor from the body facts, the things he holds and has
    /// at hand from the item records (a broken one is no tool or vessel, DECISIONS 40) and the water store,
    /// the fire of the place from the store of act-made fires, the surroundings from the weather, the light
    /// and the place graph. Err names the class and the fact the world lacks (see the module docs).
    pub(crate) fn elements_typed(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &Facts,
        amount: Option<&Quantity>,
        step_s: Option<f64>,
    ) -> Result<Typed, NotStaged> {
        let key = cls.strip_prefix("el.").unwrap_or(cls);
        let err = |why: &str| format!("elements.{key}: {why}");
        let frame = el_frame(cls, af, amount).map_err(err)?;
        let Some(c) = elements::data().classes.get(&frame.class) else {
            return Err(err("not a class of the elements table"));
        };
        let me = ActorId::Person(person);
        let row = self
            .st
            .people
            .get(person)
            .ok_or_else(|| err("the actor is not a person of the world"))?;
        let site = row.core.site;
        let here = facts
            .place
            .id
            .ok_or_else(|| err("the actor is at no place"))?;
        let graph = self
            .graphs
            .get(&site)
            .ok_or_else(|| err("the site has no place graph"))?;
        let pl = graph
            .place(here)
            .ok_or_else(|| err("the place is not in the place graph"))?;
        let at = TargetRef::Place(here);
        // Only a finished shelter is cover.
        let built = |p: PlaceId| shelter_share(&self.link.features, p) >= 1.0;
        if let Some(role) = elsewhere(key, &frame, &at) {
            return Err(err(&format!(
                "the place named as {role} is not where the actor is"
            )));
        }

        let mut f = ElFacts::human(me);
        f.at = Some(at.clone());
        if let Some(s) = step_s {
            f.step_s = s;
        }
        // The body.
        let (b, sp) = (&facts.body, &facts.species);
        f.able = row.core.alive && b.conscious && !b.asleep;
        f.abilities.hands = sp.hands;
        f.abilities.dig = sp.dig;
        f.abilities.fire = sp.fire;
        f.hands_free = usable_hands(af, facts);
        let slots = facts.grasp_slots();
        let mut hands = slots.iter().filter(|s| s.kind.is_hand()).peekable();
        f.hands_bound = hands.peek().is_some() && hands.all(|s| s.state == SlotUse::Lost);
        f.hand_factor = 1.0 / facts.manual_factor();
        f.winded = b.tired >= 4;
        // The things.
        for s in self.seen_items(facts) {
            if !s.facts.reach && !s.facts.held {
                continue;
            }
            let x = el_item(
                &s,
                self.acts_ext.elements.water.get(&s.item.id).map(|w| w.kg),
            );
            if x.in_hand {
                f.held.push(x);
            } else {
                f.near.push(x);
            }
        }
        // The fire of the place. The place is the finest position the world keeps: who is there is at its
        // fire. A torch or a candle to put out is itself the fire.
        f.fires = match frame.roles.get("patient") {
            Some(id @ TargetRef::Item(_)) if key == "extinguish" => {
                let lit = f.held.iter().chain(&f.near).any(|i| i.id == *id && i.lit);
                lit.then(|| ElFire {
                    id: id.clone(),
                    lit: true,
                    smoulder: false,
                    dist_m: Some(0.0),
                })
                .into_iter()
                .collect()
            }
            _ => {
                let fire = self
                    .acts_ext
                    .elements
                    .fires
                    .get(&here)
                    .filter(|x| x.burning());
                fire.map(|x| ElFire {
                    id: at.clone(),
                    lit: x.lit(),
                    smoulder: x.smoulder(),
                    dist_m: Some(0.0),
                })
                .into_iter()
                .collect()
            }
        };
        // Weather, light and ground.
        let indoors = facts.place.indoors;
        let (air_c, _) = self.act_air(person, indoors).map_err(|why| err(&why))?;
        let lux = facts
            .place
            .lux
            .or_else(|| self.act_lux(person))
            .ok_or_else(|| err("the light is unknown"))?;
        let in_water = self.place_is_water(person, Some(here));
        f.env.indoors = indoors;
        f.env.air_c = air_c;
        f.env.lux = Some(lux);
        let surface = if indoors {
            f.env.footing = Some("good".into());
            Some("dry")
        } else {
            // The weather and the ground of a scene out of doors.
            let out = self.act_outside(site, lux).map_err(|why| err(&why))?;
            f.env.wind_ms = out.wind_ms;
            f.env.rain_mm = out.rain_mm;
            f.env.snow_mm = out.snow_mm;
            f.env.snow_we_mm = out.ground.snow_we_mm;
            f.env.footing = Some(out.ground.footing.key().to_string());
            let covered = built(here) || pl.cover.is_some_and(|share| share > 0.0);
            f.env.cover = covered.then(|| "cover".to_string()).into_iter().collect();
            match out.ground.surface {
                Surface::Snow => Some("snow"),
                // Rain makes no mud of a pavement.
                Surface::Mud if in_water || soil_of(pl.kind) != Some(false) => Some("mud"),
                // Nothing the acts read is known to lie there.
                _ => None,
            }
        };
        if !indoors && DIGS.contains(&key) {
            let frost_m = self.frost_m(site, self.st.now);
            f.frozen_ground = frost_m.map(|m| m > FROST_HINDERS_M);
        }
        f.env.surface = surface.map(str::to_string);
        f.materials = ElFacts::place_materials(pl.kind.key(), surface, indoors);
        // Water: the place graph says where a site has it.
        f.water_near = water_near(pl, in_water);
        let mut flow = f.water_near.as_deref() == Some(OPEN_WATER);
        if in_water {
            if let Some(water) = self.open_water(person, site) {
                f.env.water = water;
                flow = false;
            }
        }
        // The air of the place, as in the scenes (`WorldOracles::place`).
        let air = self
            .st
            .sites
            .get(site)
            .and_then(|s| self.or.place(&self.st, s.lat, s.lon, self.st.now))
            .ok_or_else(|| err("the air pressure is unknown"))?;
        f.o2_ok = air.o2_bar >= FIRE_MIN_O2_BAR;
        // The home of the people who live there: his own when he is one of them, else the first of them by id.
        // An offence and its victim are stored, so the residents come from the saved state: `Engine.graphs`
        // still has those who died since it was built. Water houses nobody.
        let homes = site_graph(&self.st, site, false).home_of;
        let owner_at = |place: PlaceId| {
            if homes.get(&person) == Some(&place) {
                return Some(me);
            }
            homes
                .iter()
                .find(|(_, p)| **p == place)
                .map(|(who, _)| ActorId::Person(*who))
        };
        f.place_owner = owner_at(here);
        f.dest_owner = match frame.roles.get("destination") {
            Some(TargetRef::Place(to)) if *to != here => owner_at(*to),
            _ => None,
        };
        // The stack an act laid here and that does not burn.
        let laid = self
            .acts_ext
            .elements
            .fires
            .get(&here)
            .filter(|x| x.can_be_lit());
        f.laid_fuel = laid.is_some();
        // The walk to another place is part of the act (s12 3.5.2).
        if matches!(key, "carry_fire" | "carry_water" | "shelter") {
            if let Some(TargetRef::Place(to)) = frame.roles.get("destination").filter(|d| **d != at)
            {
                f.move_s = Some(self.walk_s(site, here, *to, facts.speed()).map_err(err)?);
                if key == "shelter" {
                    let dest = graph
                        .place(*to)
                        .ok_or_else(|| err("the destination is not in the place graph"))?;
                    let roof = graph.indoors(*to);
                    // What lies on the ground adds no branches and no stones, so it is not asked.
                    let materials = ElFacts::place_materials(dest.kind.key(), None, roof);
                    let covered = elements::gives_cover(
                        roof,
                        built(*to) || dest.cover.is_some_and(|share| share > 0.0),
                        &materials,
                    );
                    f.dest_cover = (covered || dest.cover.is_some()).then_some(covered);
                }
            }
        }

        // What hangs on the things the engine will take.
        let bound = elements::bind(&frame, &f);
        let taken = |role: &str| {
            bound
                .roles
                .get(role)
                .and_then(|id| f.held.iter().chain(&f.near).find(|i| i.id == *id))
        };
        // Wood with more water than its fibres hold, or a thing called wet whose matter is not known.
        let wet_fuel = |role: &str| {
            taken(role).is_some_and(|i| {
                let lump = match &i.id {
                    TargetRef::Item(id) => self.st.items.get(*id).and_then(|it| it.lump.as_ref()),
                    _ => None,
                };
                lump.map_or(i.wet, too_wet)
            })
        };
        let fuel_wet = match key {
            // Without new fuel it is the stack that is lit.
            "kindle" if !bound.roles.contains_key("material") => {
                laid.is_some_and(|x| too_wet(&x.fuel))
            }
            "kindle" => wet_fuel("material"),
            "set_fire" => wet_fuel("patient"),
            _ => false,
        };
        let load_ok = match taken("instrument").filter(|_| key == "carry_water") {
            Some(vessel) => {
                let caps = self
                    .body_caps(person)
                    .ok_or_else(|| err("the actor has no body"))?;
                // The lift of the reference adult scaled by the strength of the body, as in the craft facts.
                let lift = b
                    .lift_kg
                    .unwrap_or(CraftActor::human(me).lift_kg * caps.strength.max(0.0));
                vessel.kg + vessel.fill_water_kg.unwrap_or(0.0) <= lift
            }
            None => true,
        };
        f.fuel_wet = fuel_wet;
        f.load_ok = load_ok;

        let gaps = Gaps {
            fires: fires_unknown(facts),
            flow,
            in_water,
            cover: !indoors && pl.cover.is_none() && !built(here),
        };
        let (missing, best) = unknown(c, &bound, &f, &at, &gaps);
        if missing.is_empty() {
            return Ok(Typed::Elements { frame, facts: f });
        }
        match elements::judge(&frame, &best) {
            Ok(_) => Err(err(&missing.join("; "))),
            // Refused whatever the unknown facts are. The act is staged with them at their best, so the
            // reason given is one that is certain.
            Err(_) => Ok(Typed::Elements { frame, facts: best }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests_typed::{elements_facts, frame, gaps, with_nothing_at};
    use super::*;
    use crate::control::HKey;
    use we_acts_material::elements::ElGrade;
    use we_contracts::control::{EntityRef, Handle};
    use we_contracts::effect::OffenceKind;
    use we_contracts::keys::ControllerId;
    use we_contracts::space::Address;
    use we_core::record::MemStore;

    /// `who` lives in this house from now on.
    fn lives_in(e: &mut Engine<MemStore>, who: PersonId, house: u32) {
        e.st.people.get_mut(who).unwrap().ext.address = Some(Address {
            street: 900,
            house,
            flat: None,
        });
    }

    /// The living people of the site of `who` but himself, by id.
    fn neighbours(e: &Engine<MemStore>, who: PersonId) -> Vec<PersonId> {
        let site = e.st.people.get(who).unwrap().core.site;
        let mut all: Vec<PersonId> =
            e.st.people
                .iter()
                .filter(|(p, x)| *p != who && x.core.alive && x.core.site == site)
                .map(|(p, _)| p)
                .collect();
        all.sort();
        all
    }

    /// The offences, with their victims, of a shelter `who` takes where he is, or at `to`.
    fn shelter(
        e: &mut Engine<MemStore>,
        c: ControllerId,
        who: PersonId,
        to: Option<PlaceId>,
    ) -> Vec<(OffenceKind, Option<PersonId>)> {
        let mut act = frame("el.shelter");
        if let Some(to) = to {
            let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Place(to));
            act.roles
                .insert(Role::Destination, EntityRef::Place(Handle(h)));
        }
        e.st.society.raw.clear();
        let r = e.dispatch_free_in(c, who, &act, None, None);
        assert!(gaps(e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
        assert!(r.done, "{r:?} log {:?}", e.st.acts.log.last());
        e.st.society
            .raw
            .iter()
            .map(|x| (x.kind, x.victim))
            .collect()
    }

    /// DECISIONS 51: the trespass is against who lives where he takes shelter, not where he comes from.
    #[test]
    fn shelter_elsewhere_is_judged_by_the_place_it_is_taken_at() {
        let (mut e, c, who, street) = with_nothing_at(133, "street");
        let other = neighbours(&e, who)[0];
        lives_in(&mut e, who, 1);
        for p in neighbours(&e, who) {
            lives_in(&mut e, p, 2);
        }
        e.refresh_places();
        let homes = &e.graphs[&e.st.people.get(who).unwrap().core.site].home_of;
        let (own, others) = (homes[&who], homes[&other]);
        assert_ne!(own, others);
        let trespass = vec![(OffenceKind::Trespassed, Some(other))];
        for (from, to, want) in [
            (street, others, &trespass),
            (own, others, &trespass),
            (others, others, &trespass),
            (others, own, &vec![]),
            (others, street, &vec![]),
            (street, own, &vec![]),
        ] {
            assert!(crate::engine::put(&mut e.st, ActorId::Person(who), from));
            assert_eq!(
                shelter(&mut e, c, who, Some(to)),
                *want,
                "{from:?} to {to:?}"
            );
        }
    }

    /// s12 3.5.2: a shelter taken elsewhere has the cap of the cover there. When nobody has stated that cover the
    /// act is not staged and the gap says so, whatever roof he leaves.
    #[test]
    fn shelter_elsewhere_needs_the_cover_of_that_place() {
        let (mut e, c, who, home) = with_nothing_at(135, "home");
        let site = e.st.people.get(who).unwrap().core.site;
        let field = e.graphs[&site].keys["field"];
        let mut act = frame("el.shelter");
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Place(field));
        act.roles
            .insert(Role::Destination, EntityRef::Place(Handle(h)));
        e.dispatch_free_in(c, who, &act, None, None);
        assert_eq!(
            gaps(&e, "world.acts.typed"),
            [format!("elements.shelter: {NO_COVER}")]
        );

        let cap = |e: &mut Engine<MemStore>, to: PlaceId| {
            let (frame, facts) = elements_facts(
                e,
                who,
                "el.shelter",
                &[(Role::Destination, TargetRef::Place(to))],
            )
            .unwrap();
            elements::judge(&frame, &facts).unwrap().cap
        };
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), home));
        for (share, want) in [(0.5, None), (0.0, Some(ElGrade::Partial))] {
            let places = &mut e.graphs.get_mut(&site).unwrap().graph.places;
            places.iter_mut().find(|p| p.id == field).unwrap().cover = Some(share);
            assert_eq!(cap(&mut e, field), want, "cover {share}");
        }
        // Back from the bare field to his roof.
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), field));
        assert_eq!(cap(&mut e, home), None);
    }

    /// Two people share a home and the one with the lower id dies. Until midnight the place graph
    /// still has the dead one, in the running world and in a reopened one: the victim is the living one in both.
    /// `who` stays attached all the time, as `attach` builds the place graphs anew.
    #[test]
    fn the_victim_of_a_trespass_is_the_same_after_a_reopen() {
        let left = || {
            let (mut e, c, who, _) = with_nothing_at(134, "street");
            let hosts = neighbours(&e, who);
            assert!(hosts.len() >= 2, "{hosts:?}");
            lives_in(&mut e, who, 1);
            for p in &hosts {
                lives_in(&mut e, *p, 2);
            }
            e.refresh_places();
            let home = e.graphs[&e.st.people.get(who).unwrap().core.site].home_of[&hosts[0]];
            assert!(crate::engine::put(&mut e.st, ActorId::Person(who), home));
            let now = e.st.now;
            we_sim::life::apply_deaths(&mut e.st, &e.or, &[(hosts[0], "t".to_string())], now);
            (e, c, who, hosts)
        };
        let ((mut kept, c, who, hosts), (mut other, ..)) = (left(), left());
        other.close().unwrap();
        let mut reopened = Engine::open(other.into_store(), None).unwrap();
        let site = kept.st.people.get(who).unwrap().core.site;
        let knows_the_dead = |e: &Engine<MemStore>| e.graphs[&site].home_of.contains_key(&hosts[0]);
        assert!(
            knows_the_dead(&kept) && reopened.graphs == kept.graphs,
            "both still have him in the graph"
        );
        for e in [&mut kept, &mut reopened] {
            assert_eq!(
                shelter(e, c, who, None),
                [(OffenceKind::Trespassed, Some(hosts[1]))]
            );
            assert!(e.st.society.raw[0].victim_alive);
        }
        assert_eq!(reopened.st.society.raw, kept.st.society.raw);
        assert_eq!(reopened.fingerprint().unwrap(), kept.fingerprint().unwrap());
    }
}
