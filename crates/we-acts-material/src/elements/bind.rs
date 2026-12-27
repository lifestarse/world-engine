//! Binding of the roles an elements frame leaves open (REQ-ACTS-MAT-ELEM).
//!
//! The judge, the plan and the cost find their things by predicate: any fuel at hand, any igniter, any
//! lit fire in reach. A port needs the thing itself, not the fact that there is one, so 'bind' names it:
//! by the same facts and in the same order (held before near, tags in the order of the predicate).
//! A vessel to fill is the one with the most room, not the first.
//! Only the roles the plan of the class takes ('data/elements_classes.json') are filled. A role the
//! frame names is never replaced, and a role with nothing to bind stays open (branches of the forest,
//! bare hands, the ice of a pond have no entity in the facts). When the frame names only a patient
//! and the plan works with another role ("burn the letter", "carry the pot"), the patient is that
//! thing ('work_on_patient').

use super::{
    data, dig_tool, flame_method, has_bail, ice_tool, shelter_method, ElFacts, ElFire, ElFrame,
    ElItem,
};
use we_contracts::actions::EntityId;

struct Binder<'a> {
    f: &'a ElFacts,
    fr: ElFrame,
}

impl<'a> Binder<'a> {
    /// A thing that already has a role in this act, or that is itself one of the fires, is not taken
    /// for another role: the pot one pours into is not the pot one pours from, and a burning log is not
    /// the fuel for its own fire.
    fn free(&self, i: &ElItem) -> bool {
        !self.fr.roles.values().any(|r| *r == i.id) && !self.f.fires.iter().any(|x| x.id == i.id)
    }

    /// The first free thing with the first of the tags that has one; held things before near ones.
    fn item(&self, tags: &[&str]) -> Option<&'a ElItem> {
        let f = self.f;
        tags.iter()
            .find_map(|t| f.all().find(|i| i.has(t) && self.free(i)))
    }

    /// The free vessel with the most room for water: by the tags in their order, held before near. One
    /// that takes no more water comes only when there is no other.
    fn roomy(&self, tags: &[&str]) -> Option<&'a ElItem> {
        let f = self.f;
        let most = |items: &'a [ElItem], t: &str| {
            let mut best: Option<&'a ElItem> = None;
            for i in items
                .iter()
                .filter(|i| i.has(t) && room_kg(i) > 0.0 && self.free(i))
            {
                if best.is_none_or(|b| room_kg(i) > room_kg(b)) {
                    best = Some(i);
                }
            }
            best
        };
        tags.iter()
            .find_map(|t| most(&f.held, t).or_else(|| most(&f.near, t)))
            .or_else(|| self.item(tags))
    }

    /// What to warm: a thing to heat, else water in its vessel, else an empty vessel.
    fn to_heat(&self) -> Option<&'a ElItem> {
        let f = self.f;
        self.item(&["heatable", "food"])
            .or_else(|| f.all().find(|i| i.water() && self.free(i)))
            .or_else(|| self.item(&["container"]))
    }

    /// The first free held thing that is water or holds it.
    fn water(&self) -> Option<&'a ElItem> {
        let f = self.f;
        f.held.iter().find(|i| i.water() && self.free(i))
    }

    /// What 'flame_method' found: a lit light in hand, else the nearest lit fire at hand; an igniter.
    /// Friction works with sticks of the place, which are no thing of the facts.
    fn flame(&self) -> Option<&'a EntityId> {
        let f = self.f;
        match flame_method(f)? {
            "flame_at_hand" => {
                let reach = data().world.thresholds.fire_reach_m;
                let light = f
                    .held
                    .iter()
                    .find(|i| i.lit && i.has("light") && self.free(i));
                light
                    .map(|i| &i.id)
                    .or_else(|| nearest(f, |x| x.lit && within(x, reach)).map(|x| &x.id))
            }
            "igniter" => self.item(&["igniter"]).map(|i| &i.id),
            _ => None,
        }
    }

    /// Wood to burn, which is no tinder.
    fn wood(&self) -> Option<&'a ElItem> {
        let f = self.f;
        f.all()
            .find(|i| i.burns() && !i.has("tinder") && self.free(i))
    }

    /// Fuel to burn; tinder (paper, letters) only when there is nothing else.
    fn fuel(&self) -> Option<&'a ElItem> {
        let f = self.f;
        self.wood()
            .or_else(|| f.all().find(|i| i.burns() && self.free(i)))
    }

    /// A cover to smother a fire with; clothes on the body are not taken off for it unasked. The key call
    /// names it to the port ('cover').
    fn smother(&self) -> Option<&'a ElItem> {
        let f = self.f;
        ["smother", "smother_tool"]
            .iter()
            .find_map(|t| f.all().find(|i| i.has(t) && !i.worn && self.free(i)))
    }

    /// The vessel of a drain: the largest one held (the one 'cost' counts the dips of), else one near.
    fn bail(&self) -> Option<&'a ElItem> {
        let f = self.f;
        let mut best: Option<&'a ElItem> = None;
        for i in f
            .held
            .iter()
            .filter(|i| (i.has("bail") || i.has("container")) && self.free(i))
        {
            if best.is_none_or(|b| i.dip_kg() > b.dip_kg()) {
                best = Some(i);
            }
        }
        best.or_else(|| self.item(&["bail", "container"]))
    }

    fn fill(&mut self, role: &str, id: Option<&EntityId>) {
        if let Some(id) = id {
            self.fr
                .roles
                .entry(role.to_string())
                .or_insert_with(|| id.clone());
        }
    }

    fn fill_item(&mut self, role: &str, i: Option<&ElItem>) {
        self.fill(role, i.map(|i| &i.id));
    }

    /// The thing the frame names as the patient is the one the act works with, in the role the plan has
    /// for it, unless the frame names that role too. No other thing is searched for then, even if the
    /// named one will not do: the judge refuses it ('fit'). A fire is not a thing to burn or carry.
    fn work_on_patient(&mut self, role: &str) {
        let f = self.f;
        let named = self
            .fr
            .roles
            .get("patient")
            .filter(|p| matches!(p, EntityId::Item(_)) && !f.fires.iter().any(|x| x.id == **p))
            .cloned();
        self.fill(role, named.as_ref());
    }

    /// The vessel and what is heated in it. The vessel that holds the water is itself the thing heated,
    /// and so is an empty one: the plan scoops the water into it first.
    fn boil(&mut self) {
        let f = self.f;
        // "boil the kettle": the thing named as the patient is the vessel.
        let named = self
            .fr
            .roles
            .get("patient")
            .and_then(|p| f.all().find(|i| i.id == *p && i.has("fireproof")));
        let filled = f
            .held
            .iter()
            .find(|i| i.has("fireproof") && i.water() && self.free(i));
        let vessel = named.or(filled).or_else(|| self.roomy(&["fireproof"]));
        self.fill_item("instrument", vessel);
        let Some(vessel) = self.fr.roles.get("instrument").cloned() else {
            return;
        };
        let holds = f.held.iter().any(|i| i.id == vessel && i.water());
        let other = if holds { None } else { self.water() };
        self.fill("patient", Some(other.map_or(&vessel, |i| &i.id)));
    }
}

/// kg of water a vessel still takes; a thing without a capacity takes none.
fn room_kg(i: &ElItem) -> f64 {
    i.cap_kg
        .map_or(0.0, |cap| cap - i.fill_water_kg.unwrap_or(0.0))
}

fn within(x: &ElFire, m: f64) -> bool {
    x.dist_m.is_some_and(|d| d <= m)
}

/// Metres to a fire; one at an unknown distance comes last.
fn dist(x: &ElFire) -> f64 {
    x.dist_m.unwrap_or(f64::INFINITY)
}

fn nearest(f: &ElFacts, ok: impl Fn(&ElFire) -> bool) -> Option<&ElFire> {
    f.fires
        .iter()
        .filter(|x| ok(x))
        .min_by(|a, b| dist(a).total_cmp(&dist(b)))
}

/// The fire of 'fire_lit_reach' and 'fire_lit_near': the nearest lit one within 'reach_m', or any
/// distance away for an actor that can walk to it.
fn lit_fire(f: &ElFacts, reach_m: f64) -> Option<&EntityId> {
    let walks = f.can_move_to_fire();
    nearest(f, |x| x.lit && (walks || within(x, reach_m))).map(|x| &x.id)
}

/// The fire of 'fire_reach' (lit or smouldering): one at hand before one farther off, a lit one before
/// a smouldering one, then the nearest.
fn burning_fire(f: &ElFacts) -> Option<&EntityId> {
    let reach = data().world.thresholds.fire_reach_m;
    let rank = |x: &ElFire| (!within(x, reach), !x.lit);
    f.fires
        .iter()
        .filter(|x| x.lit || x.smoulder)
        .min_by(|a, b| rank(a).cmp(&rank(b)).then(dist(a).total_cmp(&dist(b))))
        .map(|x| &x.id)
}

/// The frame with its open roles bound to the things at hand. 'judge', 'plan_of', 'cost' and 'outcome'
/// all work on this frame; binding a bound frame again changes nothing.
pub fn bind(fr: &ElFrame, f: &ElFacts) -> ElFrame {
    let mut b = Binder { f, fr: fr.clone() };
    let Some(c) = data().classes.get(&fr.class) else {
        return b.fr;
    };
    let t = &data().world.thresholds;
    match c.key.as_str() {
        "el.kindle" => {
            b.work_on_patient("material");
            // A stack that lies ready needs no letter to burn; without wood to add it is lit as it is, and
            // the open role tells the port so.
            b.fill_item("material", if f.laid_fuel { b.wood() } else { b.fuel() });
            b.fill("instrument", b.flame());
            // The plan blows on what it has just lit.
            let lit = b.fr.roles.get("material").cloned();
            b.fill("patient", lit.as_ref());
        }
        "el.feed" => {
            b.work_on_patient("material");
            b.fill_item("material", b.fuel());
            b.fill("destination", lit_fire(f, t.fire_reach_m));
        }
        "el.fan" => b.fill("patient", burning_fire(f)),
        "el.carry_fire" => {
            b.fill("patient", burning_fire(f));
            b.fill_item(
                "instrument",
                b.item(&["coal_carrier", "fireproof", "torch"]),
            );
        }
        "el.extinguish" => {
            b.fill("patient", burning_fire(f));
            let with = if f.water_held() {
                b.water()
            } else {
                b.smother()
            };
            b.fill_item("instrument", with);
        }
        // What to set on fire is the actor's choice: the patient is not guessed.
        "el.set_fire" => b.fill("instrument", b.flame()),
        "el.flee_fire" => b.fill("source", burning_fire(f)),
        "el.warm_self" => b.fill("source", lit_fire(f, t.warm_reach_m)),
        "el.heat_thing" => {
            b.fill_item("patient", b.to_heat());
            b.fill("source", lit_fire(f, t.fire_reach_m));
        }
        "el.dry" => {
            b.fill_item("patient", b.item(&["wet"]));
            // Without a lit fire this near the judge takes the port of the open air.
            b.fill(
                "source",
                nearest(f, |x| x.lit && within(x, t.warm_reach_m)).map(|x| &x.id),
            );
        }
        "el.boil" => {
            b.boil();
            b.fill("source", lit_fire(f, t.fire_reach_m));
        }
        "el.light" => b.fill_item(
            "instrument",
            f.held.iter().find(|i| i.lit && i.has("light")),
        ),
        "el.draw_water" => b.fill_item(
            "destination",
            b.roomy(&["water_holder", "container", "sheet"]),
        ),
        "el.carry_water" | "el.pour" => {
            b.work_on_patient("instrument");
            b.fill_item("instrument", b.water());
        }
        "el.dig_ditch" | "el.dig_pit" => {
            b.fill_item("instrument", dig_tool(f).and_then(|t| b.item(&[t])))
        }
        "el.drain" => {
            let with = if has_bail(f) {
                b.bail()
            } else {
                dig_tool(f).and_then(|t| b.item(&[t]))
            };
            b.fill_item("instrument", with);
        }
        "el.break_ice" => b.fill_item("instrument", ice_tool(f).and_then(|t| b.item(&[t]))),
        "el.melt_snow" => {
            b.fill_item(
                "patient",
                f.held.iter().find(|i| i.spec == "snow" || i.spec == "ice"),
            );
            b.fill_item("instrument", b.roomy(&["fireproof"]));
            b.fill("source", lit_fire(f, t.fire_reach_m));
        }
        "el.build_shelter" => {
            b.fill_item("instrument", b.item(&["blade"]));
            let tag = shelter_method(fr, f)
                .and_then(|k| data().world.shelter_kinds.get(&k))
                .and_then(|k| k.needs_tag.as_deref());
            b.fill_item("material", tag.and_then(|t| b.item(&[t])));
        }
        // el.dam, el.shelter and el.wallow take only the place and the actor.
        _ => {}
    }
    // s12 3.5.2 plan_of: the actor and the place default to themselves.
    let takes = |role: &str| c.plan.iter().any(|s| s.roles.values().any(|r| r == role));
    if takes("place") {
        b.fill("place", f.at.as_ref());
    }
    if takes("actor") {
        b.fill("actor", Some(&EntityId::Actor(f.actor)));
    }
    b.fr
}

#[cfg(test)]
mod tests {
    use super::super::{judge, outcome, PortCall};
    use super::*;
    use we_core::id::{ActorId, ItemId, PersonId, PlaceId};
    use we_core::scale::Degree;

    fn thing(n: u64) -> EntityId {
        EntityId::Item(ItemId(n))
    }

    fn item(n: u64, spec: &str) -> ElItem {
        ElItem::of(thing(n), spec, None, 1.0)
    }

    fn vessel(n: u64, spec: &str, cap_kg: f64, water_kg: f64) -> ElItem {
        let mut v = ElItem::of(thing(n), spec, Some("container"), 0.5);
        v.cap_kg = Some(cap_kg);
        v.fill_water_kg = (water_kg > 0.0).then_some(water_kg);
        v
    }

    fn holding(held: Vec<ElItem>) -> ElFacts {
        let mut f = ElFacts::human(ActorId::Person(PersonId(1)));
        f.held = held;
        f
    }

    fn by_a_fire(held: Vec<ElItem>) -> ElFacts {
        let mut f = holding(held);
        f.fires.push(ElFire {
            id: thing(90),
            lit: true,
            smoulder: false,
            dist_m: Some(1.0),
        });
        f
    }

    fn named(class: &str, roles: &[(&str, EntityId)]) -> ElFrame {
        let mut fr = ElFrame::new(class);
        fr.roles
            .extend(roles.iter().map(|(r, id)| (r.to_string(), id.clone())));
        fr
    }

    fn bound(fr: &ElFrame, f: &ElFacts, role: &str) -> Option<EntityId> {
        let b = bind(fr, f);
        assert_eq!(bind(&b, f), b, "a bound frame binds to itself");
        b.roles.get(role).cloned()
    }

    /// The call of the first step 'prim' of an act that succeeds.
    fn call(fr: &ElFrame, f: &ElFacts, prim: &str) -> PortCall {
        let r = judge(fr, f).unwrap();
        outcome(fr, &r, Some(Degree::Success), f)
            .unwrap()
            .port_calls
            .into_iter()
            .find(|c| c.primitive == prim)
            .unwrap()
    }

    #[test]
    fn the_thing_named_as_patient_is_the_one_that_burns() {
        let f = holding(vec![
            item(1, "letter"),
            item(2, "firewood"),
            item(3, "flint_steel"),
            item(4, "torch"),
        ]);
        for n in [1, 4] {
            let ignite = call(&named("kindle", &[("patient", thing(n))]), &f, "ignite");
            assert_eq!(
                (&ignite.roles["patient"], &ignite.roles["instrument"]),
                (&thing(n), &thing(3))
            );
        }
        // A named material is kept beside the named patient.
        assert_eq!(
            bound(
                &named("kindle", &[("patient", thing(1)), ("material", thing(2))]),
                &f,
                "material"
            ),
            Some(thing(2))
        );

        let g = by_a_fire(vec![item(1, "letter"), item(2, "firewood")]);
        let feed = call(&named("feed", &[("patient", thing(1))]), &g, "place");
        assert_eq!(
            (&feed.roles["patient"], &feed.roles["destination"]),
            (&thing(1), &thing(90))
        );
        // The fire itself is not its own fuel, by whatever name it goes.
        assert_eq!(
            bound(&named("feed", &[("patient", thing(90))]), &g, "material"),
            Some(thing(2))
        );
        assert_eq!(
            bound(
                &named("feed", &[("patient", EntityId::Place(PlaceId(4)))]),
                &g,
                "material"
            ),
            Some(thing(2))
        );
    }

    /// A stack that lies ready (a kindle that did not catch) burns by itself: a letter is not laid on it
    /// unasked, wood at hand is, and with nothing at hand it is lit all the same.
    #[test]
    fn a_laid_stack_is_lit_without_new_fuel() {
        let kindle = ElFrame::new("kindle");
        let flint = || item(1, "flint_steel");
        for held in [vec![flint()], vec![flint(), item(2, "letter")]] {
            let mut f = holding(held);
            f.laid_fuel = true;
            assert_eq!(
                (
                    bound(&kindle, &f, "material"),
                    bound(&kindle, &f, "patient")
                ),
                (None, None)
            );
            let ignite = call(&kindle, &f, "ignite");
            assert_eq!(
                (ignite.roles.get("patient"), &ignite.roles["instrument"]),
                (None, &thing(1))
            );
        }
        let mut f = holding(vec![flint(), item(2, "letter"), item(3, "firewood")]);
        f.laid_fuel = true;
        assert_eq!(call(&kindle, &f, "ignite").roles["patient"], thing(3));
        // The letter named is burnt with it.
        assert_eq!(
            call(&named("kindle", &[("patient", thing(2))]), &f, "ignite").roles["patient"],
            thing(2)
        );
        // Without the stack there is nothing to light.
        assert_eq!(
            judge(&kindle, &holding(vec![flint()])).unwrap_err().code,
            "no_fuel"
        );
    }

    #[test]
    fn the_vessel_named_as_patient_is_carried_and_poured() {
        let home = EntityId::Place(PlaceId(8));
        // Alone, and with another filled vessel before it.
        for held in [
            vec![vessel(2, "small_pot", 1.5, 1.0)],
            vec![
                vessel(1, "flask", 0.75, 0.5),
                vessel(2, "small_pot", 1.5, 1.0),
            ],
        ] {
            let f = holding(held);
            let to = |class: &str| {
                named(
                    class,
                    &[("patient", thing(2)), ("destination", home.clone())],
                )
            };
            assert_eq!(
                call(&to("carry_water"), &f, "carry").roles["patient"],
                thing(2)
            );
            assert_eq!(call(&to("pour"), &f, "pour").roles["source"], thing(2));
        }
    }

    #[test]
    fn water_is_drawn_into_the_vessel_with_the_most_room() {
        let draw = ElFrame::new("draw_water");
        let mut f = holding(vec![
            vessel(1, "flask", 0.75, 0.75),
            vessel(2, "mug", 0.3, 0.0),
            vessel(3, "bucket", 10.0, 0.0),
        ]);
        f.env.rain_mm = 5.0;
        assert_eq!(call(&draw, &f, "place").roles["destination"], thing(3));
        // Held before near, but an empty one that lies near before a full one in the hand.
        f.near.push(f.held.remove(2));
        assert_eq!(bound(&draw, &f, "destination"), Some(thing(2)));
        f.held.remove(1);
        assert_eq!(bound(&draw, &f, "destination"), Some(thing(3)));
        // Only a full one: it is named, and the port says that it takes no more.
        f.near.clear();
        assert_eq!(bound(&draw, &f, "destination"), Some(thing(1)));
    }

    /// The call that puts the fire out names its cover, so the port need not look for one: the cloak on the
    /// shoulders and the broken spade (the facts give it no tag of a tool) are not named, a blanket is.
    #[test]
    fn the_cover_bound_is_named_to_the_port() {
        let quench = ElFrame::new("extinguish");
        let mut cloak = item(1, "cloak");
        cloak.worn = true;
        let mut spade = item(2, "spade");
        spade.tags.clear();
        let mut f = by_a_fire(vec![cloak, spade]);
        assert_eq!(call(&quench, &f, "extinguish").roles.get("cover"), None);
        f.near.push(item(3, "blanket"));
        let put_out = call(&quench, &f, "extinguish");
        assert_eq!(
            (&put_out.roles["patient"], put_out.roles.get("cover")),
            (&thing(90), Some(&thing(3)))
        );
    }

    #[test]
    fn a_filled_kettle_is_heated_before_an_empty_flask() {
        let heat = ElFrame::new("heat_thing");
        let mut f = by_a_fire(vec![
            vessel(1, "flask", 0.75, 0.0),
            vessel(2, "kettle", 1.5, 1.0),
        ]);
        assert_eq!(call(&heat, &f, "heat").roles["patient"], thing(2));
        f.held.push(item(3, "portion"));
        assert_eq!(bound(&heat, &f, "patient"), Some(thing(3)));
        f.held.truncate(1);
        assert_eq!(bound(&heat, &f, "patient"), Some(thing(1)));
    }

    /// The vessel bound is one the port can fill: a full one and one of unknown capacity are not.
    #[test]
    fn snow_and_poured_over_water_go_into_a_vessel_with_room() {
        let f = by_a_fire(vec![
            vessel(1, "mug", 0.3, 0.3),
            item(2, "clay_pot"),
            vessel(3, "small_pot", 1.5, 0.5),
            item(4, "snow"),
        ]);
        assert_eq!(
            bound(&ElFrame::new("melt_snow"), &f, "instrument"),
            Some(thing(3))
        );
        assert_eq!(
            bound(
                &named("melt_snow", &[("instrument", thing(1))]),
                &f,
                "instrument"
            ),
            Some(thing(1))
        );

        let g = by_a_fire(vec![
            item(2, "clay_pot"),
            vessel(5, "mug", 0.3, 0.0),
            vessel(6, "small_pot", 1.5, 0.0),
            vessel(7, "flask", 0.75, 0.7),
        ]);
        let b = bind(&ElFrame::new("boil"), &g);
        assert_eq!(
            (&b.roles["instrument"], &b.roles["patient"]),
            (&thing(6), &thing(7))
        );
        let b = bind(&named("boil", &[("instrument", thing(5))]), &g);
        assert_eq!(
            (&b.roles["instrument"], &b.roles["patient"]),
            (&thing(5), &thing(7))
        );
    }
}
