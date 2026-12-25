//! Binding of the roles an elements frame leaves open (REQ-ACTS-MAT-ELEM).
//!
//! The judge, the plan and the cost find their things by predicate: any fuel at hand, any igniter, any
//! lit fire in reach. A port needs the thing itself, not the fact that there is one, so 'bind' names it:
//! by the same facts and in the same order (held before near, tags in the order of the predicate).
//! Only the roles the plan of the class takes ('data/elements_classes.json') are filled. A role the
//! frame names is never replaced, and a role with nothing to bind stays open (branches of the forest,
//! bare hands, the ice of a pond have no entity in the facts).

use super::{data, dig_tool, flame_method, has_bail, ice_tool, shelter_method, ElFacts, ElFire, ElFrame, ElItem};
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
        tags.iter().find_map(|t| f.all().find(|i| i.has(t) && self.free(i)))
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
                let light = f.held.iter().find(|i| i.lit && i.has("light") && self.free(i));
                light.map(|i| &i.id).or_else(|| nearest(f, |x| x.lit && within(x, reach)).map(|x| &x.id))
            }
            "igniter" => self.item(&["igniter"]).map(|i| &i.id),
            _ => None,
        }
    }

    /// Fuel to burn; tinder (paper, letters) only when there is nothing else.
    fn fuel(&self) -> Option<&'a ElItem> {
        let f = self.f;
        f.all().find(|i| i.has("fuel") && !i.has("tinder") && self.free(i)).or_else(|| self.item(&["fuel"]))
    }

    /// A cover to smother a fire with; clothes on the body are not taken off for it unasked.
    fn smother(&self) -> Option<&'a ElItem> {
        let f = self.f;
        ["smother", "smother_tool"].iter().find_map(|t| f.all().find(|i| i.has(t) && !i.worn && self.free(i)))
    }

    /// The vessel of a drain: the largest one held (the one 'cost' counts the dips of), else one near.
    fn bail(&self) -> Option<&'a ElItem> {
        let f = self.f;
        let mut best: Option<&'a ElItem> = None;
        for i in f.held.iter().filter(|i| (i.has("bail") || i.has("container")) && self.free(i)) {
            if best.is_none_or(|b| i.dip_kg() > b.dip_kg()) {
                best = Some(i);
            }
        }
        best.or_else(|| self.item(&["bail", "container"]))
    }

    fn fill(&mut self, role: &str, id: Option<&EntityId>) {
        if let Some(id) = id {
            self.fr.roles.entry(role.to_string()).or_insert_with(|| id.clone());
        }
    }

    fn fill_item(&mut self, role: &str, i: Option<&ElItem>) {
        self.fill(role, i.map(|i| &i.id));
    }

    /// The vessel and what is heated in it. The vessel that holds the water is itself the thing heated,
    /// and so is an empty one: the plan scoops the water into it first.
    fn boil(&mut self) {
        let f = self.f;
        // "boil the kettle": the thing named as the patient is the vessel.
        let named = self.fr.roles.get("patient").and_then(|p| f.all().find(|i| i.id == *p && i.has("fireproof")));
        let filled = f.held.iter().find(|i| i.has("fireproof") && i.water() && self.free(i));
        let vessel = named.or(filled).or_else(|| self.item(&["fireproof"]));
        self.fill_item("instrument", vessel);
        let Some(vessel) = self.fr.roles.get("instrument").cloned() else { return };
        let holds = f.held.iter().any(|i| i.id == vessel && i.water());
        let other = if holds { None } else { self.water() };
        self.fill("patient", Some(other.map_or(&vessel, |i| &i.id)));
    }
}

fn within(x: &ElFire, m: f64) -> bool {
    x.dist_m.is_some_and(|d| d <= m)
}

/// Metres to a fire; one at an unknown distance comes last.
fn dist(x: &ElFire) -> f64 {
    x.dist_m.unwrap_or(f64::INFINITY)
}

fn nearest(f: &ElFacts, ok: impl Fn(&ElFire) -> bool) -> Option<&ElFire> {
    f.fires.iter().filter(|x| ok(x)).min_by(|a, b| dist(a).total_cmp(&dist(b)))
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
    f.fires.iter().filter(|x| x.lit || x.smoulder).min_by(|a, b| rank(a).cmp(&rank(b)).then(dist(a).total_cmp(&dist(b)))).map(|x| &x.id)
}

/// The frame with its open roles bound to the things at hand. 'judge', 'plan_of', 'cost' and 'outcome'
/// all work on this frame; binding a bound frame again changes nothing.
pub fn bind(fr: &ElFrame, f: &ElFacts) -> ElFrame {
    let mut b = Binder { f, fr: fr.clone() };
    let Some(c) = data().classes.get(&fr.class) else { return b.fr };
    let t = &data().world.thresholds;
    match c.key.as_str() {
        "el.kindle" => {
            b.fill_item("material", b.fuel());
            b.fill("instrument", b.flame());
            // The plan blows on what it has just lit.
            let lit = b.fr.roles.get("material").cloned();
            b.fill("patient", lit.as_ref());
        }
        "el.feed" => {
            b.fill_item("material", b.fuel());
            b.fill("destination", lit_fire(f, t.fire_reach_m));
        }
        "el.fan" => b.fill("patient", burning_fire(f)),
        "el.carry_fire" => {
            b.fill("patient", burning_fire(f));
            b.fill_item("instrument", b.item(&["coal_carrier", "fireproof", "torch"]));
        }
        "el.extinguish" => {
            b.fill("patient", burning_fire(f));
            let with = if f.water_held() { b.water() } else { b.smother() };
            b.fill_item("instrument", with);
        }
        // What to set on fire is the actor's choice: the patient is not guessed.
        "el.set_fire" => b.fill("instrument", b.flame()),
        "el.flee_fire" => b.fill("source", burning_fire(f)),
        "el.warm_self" => b.fill("source", lit_fire(f, t.warm_reach_m)),
        "el.heat_thing" => {
            b.fill_item("patient", b.item(&["heatable", "food", "water", "container"]));
            b.fill("source", lit_fire(f, t.fire_reach_m));
        }
        "el.dry" => {
            b.fill_item("patient", b.item(&["wet"]));
            // Without a lit fire this near the judge takes the port of the open air.
            b.fill("source", nearest(f, |x| x.lit && within(x, t.warm_reach_m)).map(|x| &x.id));
        }
        "el.boil" => {
            b.boil();
            b.fill("source", lit_fire(f, t.fire_reach_m));
        }
        "el.light" => b.fill_item("instrument", f.held.iter().find(|i| i.lit && i.has("light"))),
        "el.draw_water" => b.fill_item("destination", b.item(&["water_holder", "container", "sheet"])),
        "el.carry_water" | "el.pour" => b.fill_item("instrument", b.water()),
        "el.dig_ditch" | "el.dig_pit" => b.fill_item("instrument", dig_tool(f).and_then(|t| b.item(&[t]))),
        "el.drain" => {
            let with = if has_bail(f) { b.bail() } else { dig_tool(f).and_then(|t| b.item(&[t])) };
            b.fill_item("instrument", with);
        }
        "el.break_ice" => b.fill_item("instrument", ice_tool(f).and_then(|t| b.item(&[t]))),
        "el.melt_snow" => {
            b.fill_item("patient", f.held.iter().find(|i| i.spec == "snow" || i.spec == "ice"));
            b.fill_item("instrument", b.item(&["fireproof"]));
            b.fill("source", lit_fire(f, t.fire_reach_m));
        }
        "el.build_shelter" => {
            b.fill_item("instrument", b.item(&["blade"]));
            let tag = shelter_method(fr, f).and_then(|k| data().world.shelter_kinds.get(&k)).and_then(|k| k.needs_tag.as_deref());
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
