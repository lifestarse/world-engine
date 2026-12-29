//! Runs a free act through its family: the way it leads, whom it walks up to, when it ends, what it costs the body and
//! the gap of a missing sheet.

use super::social_way::{alias, About, SocialWay};
use super::*;
use crate::control::NoWay;
use we_contracts::control::{AmountUnit, Handle, Quantity};
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::keys::SpecKey;
use we_contracts::makeup;
use we_contracts::scales::{Manner, NeedKey, PlaceKind, Role};
use we_sim::larder::{self, FoodNo};

/// The effort of standing by, MET: what the minutes the clock adds to an act are lived at.
const REST_MET: f64 = 1.0;
/// \[NEW\] \[unverified\] Putting a small thing into the bag, s.
const STOW_S: i64 = 3;

/// The classes that say how much of a food they take; for any other the amount only says how much leaves the store.
const TAKES_MASS: [&str; 5] = [
    "food.eat",
    "food.drink",
    "food.feed",
    "food.give_drink",
    "food.pour",
];
/// What people may do with the ware of a stall before they pay.
const LOOKS: [&str; 6] = [
    "food.sniff",
    "food.taste",
    "smell",
    "taste",
    "look",
    "things_exchange.weigh",
];
/// The classes that lay a thing into something: with a store of food as the end of the way they lay it in there.
const LAYS_IN: [&str; 3] = ["food.store", "put_in", "things_exchange.put_in"];

/// Food that an act names in a store.
#[derive(Clone, Debug, PartialEq)]
struct Named {
    role: Role,
    at: FoodAt,
    spec: SpecKey,
}

/// Food taken out of a store into the hand for an act.
struct InHand {
    item: ItemId,
    /// Where it came from.
    at: FoodAt,
}

fn why_no_food(no: &FoodNo) -> RefuseReason {
    match no {
        FoodNo::NotThere | FoodNo::NotEnough { .. } => RefuseReason::ThingNone,
        FoodNo::NoRow | FoodNo::NotFood => RefuseReason::ThingUnfit,
        FoodNo::NoHands => RefuseReason::BodyNoHands,
    }
}

impl<S: EventStore> Engine<S> {
    /// A person whose stored data make no character sheet: a gap, once per person. His act is
    /// judged without skills.
    pub(super) fn no_sheet(&mut self, person: PersonId, e: &we_sim::SimError) {
        let ev = we_sim::action::sheet_gap(&mut self.st, person, e);
        self.log_sim(ev.into_iter().collect());
    }

    /// The free act of a person, inside a scene when `scene` is given (w3 3.12 step 4 "free
    /// act"): the step length bounds the act, the scene cast are its observers (with the levels
    /// at which each perceives the actor this moment) and an actor out of arm's reach is not in
    /// reach of the act. A thing a role names is in reach only where it is (`item_reach`), outside
    /// scenes from where the act has led the actor by then (`reach_along`). Outside scenes those at the place
    /// see and hear it (`observers_daily`), and it costs the body the effort of its MET.
    ///
    /// `manner`: how the controller has him do it; it fills the role of the classes that take one. Which way an
    /// act of the social families goes is chosen by `social_way`.
    ///
    /// Food in a store that the frame names is taken into the hand first, and the act is done with that thing; when it is
    /// refused, or only looked at the food, the food goes back. In a scene no store is at hand.
    pub(crate) fn dispatch_free_in(
        &mut self,
        c: ControllerId,
        person: PersonId,
        frame: &Frame,
        scene: Option<&crate::scene::SceneRun>,
        manner: Option<Manner>,
    ) -> FreeRun {
        if scene.is_none() {
            if let Some(run) = self.care_act(c, person, frame) {
                return run;
            }
        }
        // Who has no voice left (a wound in the throat, no breath) opens his mouth, and nothing is heard.
        if frame.class.as_str() == crate::observe::CALL_CLASS {
            let me = ActorId::Person(person);
            let seconds = scene.map_or(60.0, |r| r.spec.step_seconds());
            let bodied = self.st.people.get(person).is_some_and(|p| p.body.is_some());
            if bodied
                && self
                    .voice(me, seconds, we_contracts::scales::Volume::Shout)
                    .0
                    == 0
            {
                return self.no_food_act(person, frame, RefuseReason::SpeechNoBreath);
            }
        }
        let mut frame = frame.clone();
        frame.class = alias(&frame.class, self.about(c, person, &frame));
        let named = match scene {
            None => self.named_food(c, &frame),
            Some(_) => Vec::new(),
        };
        if named.is_empty() {
            // Who lays food in at home and names no store means that of his household.
            let homely = scene.is_none()
                && LAYS_IN.contains(&frame.class.as_str())
                && !frame.roles.keys().any(|r| *r != Role::Patient)
                && self.about(c, person, &frame).food;
            if homely {
                let purse = we_sim::household::purse_head(&self.st, person).unwrap_or(person);
                let home = FoodAt::Of(Party::Person(purse));
                if self.store_out_of_reach(person, home).is_none() {
                    return self.lay_in(c, person, &frame, home);
                }
            }
            return self.free_act(c, person, &frame, scene, manner, None);
        }
        let class = frame.class.as_str().to_string();
        if let Some(why) = named
            .iter()
            .find_map(|n| self.store_out_of_reach(person, n.at))
        {
            return self.no_food_act(person, &frame, why);
        }
        let into = named.iter().find(|n| n.role != Role::Patient);
        if let Some(into) = into.filter(|_| LAYS_IN.contains(&class.as_str())) {
            return self.lay_in(c, person, &frame, into.at);
        }
        let ware = named.iter().find(|n| matches!(n.at, FoodAt::Market(_)));
        if let Some(ware) = ware {
            if class == "things_exchange.buy" {
                return self.buy_ware(c, person, frame, ware, manner);
            }
            if !LOOKS.contains(&class.as_str()) {
                return self.no_food_act(person, &frame, RefuseReason::CostMoney);
            }
        }
        let mut held: Vec<InHand> = Vec::new();
        for n in &named {
            let amount = frame.amount.as_ref().filter(|_| n.role == Role::Patient);
            let taken = self
                .grams_of(n, amount)
                .ok_or(RefuseReason::Unclear)
                .and_then(|grams| {
                    let raw = class == "food.cook";
                    Ok((grams, self.take_in_hand(person, n, grams, raw)?))
                });
            let (grams, item) = match taken {
                Ok(x) => x,
                Err(why) => {
                    self.put_back(held);
                    return self.no_food_act(person, &frame, why);
                }
            };
            held.push(InHand { item, at: n.at });
            let handle = self
                .sessions
                .get_mut(&c)
                .map(|s| s.handle(HKey::Item(item)));
            if let Some(h) = handle {
                frame.roles.insert(n.role, EntityRef::Thing(Handle(h)));
            }
            if amount.is_some_and(|q| q.share().is_none()) {
                frame.amount = TAKES_MASS.contains(&class.as_str()).then_some(Quantity {
                    n: grams,
                    unit: AmountUnit::Gram,
                    good: None,
                });
            }
        }
        let run = self.free_act(c, person, &frame, None, manner, None);
        if run.feel == Feel::Refused || LOOKS.contains(&class.as_str()) {
            self.put_back(held);
        }
        run
    }

    /// What the act of a frame is about, as far as its class hangs on it (`alias`).
    fn about(&self, c: ControllerId, person: PersonId, frame: &Frame) -> About {
        let session = self.sessions.get(&c);
        let key = |target: &EntityRef| match target {
            EntityRef::Thing(h) | EntityRef::Place(h) => session.and_then(|s| s.resolve(h.0)),
            _ => None,
        };
        let food = match frame.roles.get(&Role::Patient).and_then(key) {
            Some(HKey::Lot { .. }) => true,
            Some(HKey::Item(i)) => {
                (self.st.items.get(i)).is_some_and(|it| self.food_of(it).is_some())
            }
            _ => false,
        };
        let ditch = |t: &String| t.to_lowercase().contains("ditch");
        let water = frame.topic.as_ref().is_some_and(ditch)
            || frame.roles.values().any(|r| match key(r) {
                Some(HKey::Place(p)) => self.place_is_water(person, Some(p)),
                Some(HKey::Item(i)) => {
                    (self.st.items.get(i)).is_some_and(|it| it.spec.as_str() == "water")
                }
                _ => false,
            });
        About { food, water }
    }

    /// The food in stores that a frame names, by role.
    fn named_food(&self, c: ControllerId, frame: &Frame) -> Vec<Named> {
        let Some(s) = self.sessions.get(&c) else {
            return Vec::new();
        };
        let named = frame.roles.iter().filter_map(|(role, target)| {
            let EntityRef::Thing(h) = target else {
                return None;
            };
            let Some(HKey::Lot { at, no }) = s.resolve(h.0) else {
                return None;
            };
            Some(Named {
                role: *role,
                at,
                spec: SpecKey::new(makeup::spec_at(no)?).ok()?,
            })
        });
        named.collect()
    }

    /// Why a person does not get at a store now: that of a household is his own and in the dwelling where it is kept (who
    /// has no home carries it with him), that of a market is where the market is.
    pub(crate) fn store_out_of_reach(&self, person: PersonId, at: FoodAt) -> Option<RefuseReason> {
        let far = Some(RefuseReason::ThingNoReach);
        let Some(p) = self.st.people.get(person) else {
            return far;
        };
        let here = self.st.whereabouts.place_of(ActorId::Person(person));
        let graph = self.graphs.get(&p.core.site);
        match at {
            FoodAt::Of(Party::Person(purse)) => {
                if purse != person && we_sim::household::purse_head(&self.st, person) != Some(purse)
                {
                    return far;
                }
                let homeless = (self.st.people.get(purse))
                    .is_some_and(|h| h.ext.address.is_none() || h.ext.displaced.is_some());
                let home = graph.and_then(|g| g.home_of.get(&purse)).copied();
                far.filter(|_| !homeless && (home.is_none() || home != here))
            }
            FoodAt::Market(site) => {
                let stall = here
                    .and_then(|h| graph?.place(h))
                    .is_some_and(|x| x.kind == PlaceKind::Market);
                far.filter(|_| site != p.core.site || !stall)
            }
            _ => far,
        }
    }

    /// How many grams of a food in a store an amount says, one piece when nothing is said; None = the amount is no such
    /// thing.
    fn grams_of(&self, n: &Named, amount: Option<&Quantity>) -> Option<u32> {
        let row = makeup::of(n.spec.as_str())?;
        let larder = match n.at {
            FoodAt::Of(Party::Person(p)) => &self.st.people.get(p)?.econ.larder,
            FoodAt::Market(s) => &self.st.sites.get(s)?.market.larder,
            _ => return None,
        };
        // What is left of the last piece is a piece too.
        let piece = row.unit_kg.map(|kg| (kg * 1000.0).round().max(1.0) as u32);
        let one = piece.map(|g| g.min(larder.grams(&n.spec).max(1)));
        let Some(q) = amount else { return one };
        if let Some(kg) = q.kg() {
            return Some((kg * 1000.0).round() as u32).filter(|g| *g > 0);
        }
        match q.count() {
            Some(n) => piece.map(|g| g.saturating_mul(n)),
            // A share is one of the piece.
            None => q.share().and(one),
        }
    }

    /// Takes so many grams out of a store and gives the thing they are now. Of several pieces the heaviest is the one the
    /// act is about; the others go back.
    fn take_in_hand(
        &mut self,
        person: PersonId,
        n: &Named,
        grams: u32,
        raw: bool,
    ) -> Result<ItemId, RefuseReason> {
        let now = self.st.now;
        let kg = f64::from(grams) / 1000.0;
        let mut items =
            larder::in_hand(&mut self.st, &self.or, person, n.at, &n.spec, kg, raw, now)
                .map_err(|no| why_no_food(&no))?;
        let mass = |e: &Self, id: &ItemId| e.st.items.get(*id).map_or(0.0, |it| it.mass_kg);
        items.sort_by(|a, b| mass(self, b).total_cmp(&mass(self, a)));
        let mut items = items.into_iter();
        let item = items.next().ok_or(RefuseReason::ThingNone)?;
        let rest = items.map(|item| InHand { item, at: n.at }).collect();
        self.put_back(rest);
        Ok(item)
    }

    /// Lays food back into the stores it was taken from, as far as it is still there. What does not go in stays where it
    /// is.
    fn put_back(&mut self, held: Vec<InHand>) {
        let now = self.st.now;
        for h in held {
            if self.st.items.get(h.item).is_none() {
                continue;
            }
            if let Err(no) = larder::put_by(&mut self.st, &self.or, h.item, h.at, now) {
                self.gap("world.acts.larder", format!("not put back: {no:?}"));
            }
        }
    }

    /// An act that was not begun: with food out of a store, or a call without a voice.
    fn no_food_act(&mut self, person: PersonId, frame: &Frame, why: RefuseReason) -> FreeRun {
        let acts = Arc::clone(&self.acts);
        let family = acts.registry.route(&acts.catalog, &frame.class);
        let family = family.map_or_else(|| "core".to_string(), |f| family_key(&f));
        let run = FreeRun {
            done: false,
            going: false,
            minutes: 1,
            seconds: 0.0,
            verb: frame.class.as_str().to_string(),
            feel: Feel::Refused,
            refusal: Some(why),
            degree: None,
            by_leave: false,
        };
        self.refused_act(ActorId::Person(person), family, run, why)
    }

    /// Lays a thing in reach into the store of his household.
    fn lay_in(
        &mut self,
        c: ControllerId,
        person: PersonId,
        frame: &Frame,
        into: FoodAt,
    ) -> FreeRun {
        let me = ActorId::Person(person);
        if !matches!(into, FoodAt::Of(_)) {
            // Nobody lays his things onto the stall of another.
            return self.no_food_act(person, frame, RefuseReason::ThingUnfit);
        }
        let key = match frame.roles.get(&Role::Patient) {
            Some(EntityRef::Thing(h)) => self.sessions.get(&c).and_then(|s| s.resolve(h.0)),
            _ => None,
        };
        let item = match key {
            Some(HKey::Item(i)) => self.st.items.get(i),
            Some(HKey::Lot { .. }) => {
                return self.no_food_act(person, frame, RefuseReason::Already);
            }
            _ => None,
        };
        let Some(it) = item else {
            return self.no_food_act(person, frame, RefuseReason::ThingNone);
        };
        let id = it.id;
        if !self.item_reach(me, it, None, self.act_place(me, None)) {
            return self.no_food_act(person, frame, RefuseReason::ThingNoReach);
        }
        // What belongs to somebody else does not become food of the house by being laid there.
        let ours = |a: ActorId| a == me || into == FoodAt::Of(party_of(a));
        if it.owner.is_some_and(|a| !ours(a)) || self.st.attached.contains(&id) {
            return self.no_food_act(person, frame, RefuseReason::ThingUnfit);
        }
        let now = self.st.now;
        if let Err(no) = larder::put_by(&mut self.st, &self.or, id, into, now) {
            return self.no_food_act(person, frame, why_no_food(&no));
        }
        let spent = Span::seconds(STOW_S);
        self.apply_one(Effect::Time { who: me, spent }, now + spent);
        let verb = frame.class.as_str().to_string();
        let acts = Arc::clone(&self.acts);
        let family = acts.registry.route(&acts.catalog, &frame.class);
        self.emit(WorldEvent::FamilyAct {
            actor: me,
            family: family.map_or_else(|| "core".to_string(), |f| family_key(&f)),
            class: verb.clone(),
            done: true,
            seconds: spent.as_seconds_f64(),
        });
        FreeRun {
            done: true,
            going: false,
            minutes: 1,
            seconds: spent.as_seconds_f64(),
            verb,
            feel: Feel::Done,
            refusal: None,
            degree: None,
            by_leave: false,
        }
    }

    /// Buys food of the stall. The verb of the world pays, and what he bought is with him, not at home: he has it in the hand
    /// or, with both full, before his feet.
    fn buy_ware(
        &mut self,
        c: ControllerId,
        person: PersonId,
        mut frame: Frame,
        ware: &Named,
        manner: Option<Manner>,
    ) -> FreeRun {
        let Some(grams) = self.grams_of(ware, frame.amount.as_ref()) else {
            return self.no_food_act(person, &frame, RefuseReason::Unclear);
        };
        frame.roles.remove(&ware.role);
        frame.amount = None;
        let bought = Some((ware.spec.clone(), grams));
        // The verb books it into the larder of his household. What lay there of the same food waits aside meanwhile, so
        // that what comes out again is what he bought.
        let head = we_sim::household::purse_head(&self.st, person);
        let purses: Vec<PersonId> = std::iter::once(person)
            .chain(head.filter(|h| *h != person))
            .collect();
        let aside: Vec<(PersonId, Vec<we_contracts::larder::Lot>)> = purses
            .iter()
            .filter_map(|id| {
                let larder = &mut self.st.people.get_mut(*id)?.econ.larder;
                let (same, rest) = larder
                    .drain()
                    .into_iter()
                    .partition(|l| l.spec == ware.spec);
                larder.0 = rest;
                Some((*id, same))
            })
            .collect();
        let run = self.free_act(c, person, &frame, None, manner, bought);
        if run.done {
            for purse in &purses {
                let at = FoodAt::Of(Party::Person(*purse));
                let there = Named { at, ..ware.clone() };
                let (kg, now) = (f64::from(grams) / 1000.0, self.st.now);
                // Who has no hand at all has it laid in at home.
                if larder::in_hand(
                    &mut self.st,
                    &self.or,
                    person,
                    there.at,
                    &there.spec,
                    kg,
                    false,
                    now,
                )
                .is_ok()
                {
                    break;
                }
            }
        }
        for (id, lots) in aside {
            if let Some(p) = self.st.people.get_mut(id) {
                for lot in lots {
                    p.econ.larder.put(lot);
                }
            }
        }
        run
    }

    /// A free act whose class and roles are those it is done with. `ware`: the food of the stall it buys, and how many
    /// grams.
    fn free_act(
        &mut self,
        c: ControllerId,
        person: PersonId,
        frame: &Frame,
        scene: Option<&crate::scene::SceneRun>,
        manner: Option<Manner>,
        ware: Option<(SpecKey, u32)>,
    ) -> FreeRun {
        let class = frame.class.clone();
        let verb = class.as_str().to_string();
        let actor = ActorId::Person(person);
        let fail = |verb: String| FreeRun {
            done: false,
            going: false,
            minutes: 1,
            seconds: 0.0,
            verb,
            feel: Feel::Refused,
            refusal: Some(RefuseReason::World),
            degree: None,
            by_leave: false,
        };
        // A journey to another settlement has one law, that of its verb.
        if NEEDS_A_WAY.contains(&verb.as_str()) {
            let site = frame.roles.values().find_map(|r| match r {
                EntityRef::Place(h) => match self.sessions.get(&c)?.resolve(h.0)? {
                    HKey::Site(s) => Some(s),
                    _ => None,
                },
                _ => None,
            });
            if let Some(to) = site {
                if scene.is_some() {
                    return FreeRun {
                        refusal: Some(RefuseReason::ExitByLeave),
                        by_leave: true,
                        ..fail(verb)
                    };
                }
                let out = self.travel(person, to);
                let refusal = self.why(&out.verdict);
                return FreeRun {
                    done: out.done,
                    going: false,
                    minutes: i64::from(out.cost.minutes).max(1),
                    seconds: f64::from(out.cost.minutes) * 60.0,
                    verb,
                    feel: if out.done { Feel::Done } else { Feel::Refused },
                    refusal,
                    degree: out.degree,
                    by_leave: false,
                };
            }
        }
        // The registry of the engine (built once, ACTS-10); the Arc keeps it borrowable while
        // the engine itself is changed below.
        let acts = Arc::clone(&self.acts);
        let (reg, cat) = (&acts.registry, &acts.catalog);
        let fams = match reg.families() {
            Ok(f) => f,
            Err(e) => {
                self.gap("world.dispatch.families", format!("{verb}: {e}"));
                return fail(verb);
            }
        };
        let mut facts = self.own_facts(person, cat, scene);
        if let Some(p) = self.st.people.get(person) {
            let site = p.core.site;
            if self.lux_of(site, self.st.now).is_none() {
                self.gap(
                    "world.dispatch.lux",
                    format!("{site:?}: light unknown, taken as dark"),
                );
            }
        }
        // Who speaks of the dead, buries one or cares for a body means the person.
        let of_persons = reg
            .route(cat, &class)
            .is_some_and(|f| typed::OF_PERSONS.contains(&f.as_str()));
        let mut roles = BTreeMap::new();
        let mut unbound = Vec::new();
        for (role, target) in &frame.roles {
            let key = match target {
                EntityRef::Me => Some(HKey::Actor(actor)),
                EntityRef::Known(h)
                | EntityRef::Stranger(h)
                | EntityRef::Thing(h)
                | EntityRef::Place(h) => self.sessions.get(&c).and_then(|s| s.resolve(h.0)),
            };
            // Who does something to a dead person does it to what is left of him, a thing like any other.
            let key = match key {
                Some(HKey::Actor(ActorId::Person(dead))) if !of_persons => {
                    let left = we_sim::remains::remains_of(&self.st, dead);
                    Some(left.map_or(HKey::Actor(ActorId::Person(dead)), HKey::Item))
                }
                k => k,
            };
            let (id, kind) = match key {
                Some(HKey::Actor(a)) => (
                    TargetRef::Actor(a),
                    if a == actor {
                        EntityKind::Myself
                    } else {
                        EntityKind::Person
                    },
                ),
                Some(HKey::Item(i)) => (TargetRef::Item(i), EntityKind::Thing),
                Some(HKey::Place(p)) => (TargetRef::Place(p), EntityKind::Place),
                // No other act reaches a settlement, who was only heard is nobody one can act on, and food in a store
                // was taken out of it before, or cannot be reached (in a scene).
                Some(HKey::Site(_) | HKey::Unseen(_) | HKey::Lot { .. }) | None => {
                    unbound.push(Unbound::role(*role, ref_name(target)));
                    continue;
                }
            };
            if facts.entities.contains_key(&id) {
                // A held thing keeps its facts; the role only names it.
                roles.insert(*role, RoleFill::Entity(id));
                continue;
            }
            if let TargetRef::Item(i) = id {
                // A thing named by a role has the facts of its item record (s11 3.8).
                let Some(it) = self.st.items.get(i) else {
                    self.gap(
                        "world.dispatch.item",
                        format!("{i:?}: named by a role, not in the item registry"),
                    );
                    unbound.push(Unbound::role(*role, ref_name(target)));
                    continue;
                };
                match thing_facts(
                    cat,
                    it,
                    self.open_state(&id),
                    self.st.attached.contains(&i),
                    actor,
                    false,
                    self.item_reach(actor, it, scene, self.act_place(actor, scene)),
                ) {
                    Ok(f) => {
                        facts.entities.insert(id.clone(), f);
                        roles.insert(*role, RoleFill::Entity(id));
                    }
                    Err(e) => {
                        self.gap("world.dispatch.thing", e);
                        unbound.push(Unbound::role(*role, ref_name(target)));
                    }
                }
                continue;
            }
            let seen = self.role_facts(cat, actor, kind, &id, scene);
            facts.entities.insert(id.clone(), seen);
            roles.insert(*role, RoleFill::Entity(id));
        }
        name_destination(cat, &class, &mut roles, &unbound);
        // A thing that does not fit into another is not put there: for this act it is no container.
        if let (
            Some(RoleFill::Entity(TargetRef::Item(p))),
            Some(RoleFill::Entity(TargetRef::Item(into))),
        ) = (roles.get(&Role::Patient), roles.get(&Role::Destination))
        {
            if !self.st.items.fits(*p, *into) {
                if let Some(e) = facts.entities.get_mut(&TargetRef::Item(*into)) {
                    e.props.retain(|k| k.as_str() != "container");
                }
            }
        }
        if let Some(m) = manner.filter(|_| self.takes_manner(&class)) {
            roles
                .entry(Role::Manner)
                .or_insert_with(|| RoleFill::Text(m.key().to_string()));
        }
        let terms = ActTerms {
            ware,
            topic: frame
                .topic
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            amount: frame.amount.clone(),
            due_days: frame.due_days,
        };
        if let Some(t) = &terms.topic {
            roles
                .entry(Role::Topic)
                .or_insert_with(|| RoleFill::Text(t.clone()));
        }
        let mut af = ActFrame {
            cls: class.clone(),
            lemma: None,
            roles,
            unbound,
            source: we_contracts::scales::FrameSource::Free,
        };
        // A frame with no plan is refused by the attempt. In a scene no act leads elsewhere (below).
        let plan = we_acts::decompose(cat, &af);
        if let (None, Ok(plan)) = (scene, &plan) {
            self.reach_along(cat, actor, plan, &mut facts);
        }
        let hands = plan.as_ref().is_ok_and(|p| takes_hands(cat, p));
        let mut stowing = Span::ZERO;
        if let (None, true, Ok(plan)) = (scene, hands, &plan) {
            let put = self.free_hands_for(person, cat, plan, &af, &facts);
            if !put.is_empty() {
                stowing = Span::seconds(STOW_S * put.len() as i64);
                let own = self.own_facts(person, cat, None);
                facts.body = own.body;
                for id in put.into_iter().map(TargetRef::Item) {
                    if let Some(f) = own.entities.get(&id) {
                        facts.entities.insert(id, f.clone());
                    }
                }
            }
        }
        let fam_id = reg.route(cat, &class);
        let family = fam_id
            .as_ref()
            .map(family_key)
            .unwrap_or_else(|| "core".to_string());
        let now = self.st.now;
        // An act that carries the actor to another place takes at least the minutes of his own way
        // there, as the Go move does. Nobody gets there without a walking speed or on a road nobody
        // knows, nor out of a scene: a scene is left by its Leave move (DECISIONS.md 54).
        let mut walk = None;
        // A walk that names neither a place to go to nor somebody or something to walk up to leads nowhere: it is
        // refused, not done where he stands. A name nobody could resolve keeps its own refusal.
        let to_somewhere = af.roles.contains_key(&Role::Destination)
            || af.roles.values().any(|f| match f {
                RoleFill::Entity(TargetRef::Actor(a)) => *a != actor,
                RoleFill::Entity(TargetRef::Item(_)) => true,
                _ => false,
            });
        if NEEDS_A_WAY.contains(&verb.as_str()) && af.unbound.is_empty() && !to_somewhere {
            return self.refused_act(actor, family, fail(verb), RefuseReason::ThingNone);
        }
        let leads_to = way_of(cat, &af, self.act_place(actor, scene));
        if leads_to.is_some() && scene.is_none() {
            // Out of a cell nobody walks by an act of his own. In a scene the way out is refused below in any case.
            if we_sim::law::in_custody(&self.st, person) {
                return self.refused_act(actor, family, fail(verb), RefuseReason::LawCustody);
            }
            if we_sim::marks::held_fast(&self.st, person).is_some() {
                return self.refused_act(actor, family, fail(verb), RefuseReason::BodyHeld);
            }
        }
        if self.opens_locked(cat, &af) {
            return self.refused_act(actor, family, fail(verb), RefuseReason::ThingUnfit);
        }
        let stage = match self.social_way(person, &af, &terms, &facts, scene) {
            SocialWay::Stage => true,
            SocialWay::Table => false,
            SocialWay::Refuse(why) => return self.refused_act(actor, family, fail(verb), why),
            SocialWay::Verb {
                verb: of_world,
                target,
                ware,
            } => {
                let run = self.run_verb(person, of_world, target, ware.as_ref());
                let seconds = run.minutes as f64 * 60.0;
                self.emit(WorldEvent::FamilyAct {
                    actor,
                    family,
                    class: verb.clone(),
                    done: run.done,
                    seconds,
                });
                if run.done {
                    self.keep_promises(person, &af);
                }
                return FreeRun {
                    done: run.done,
                    going: false,
                    minutes: run.minutes,
                    seconds,
                    verb,
                    feel: match (run.done, run.refusal) {
                        (true, _) => Feel::Done,
                        // The roll or the contest was lost: it was tried.
                        (false, None | Some(RefuseReason::ContestLost)) => Feel::Partial,
                        (false, Some(_)) => Feel::Refused,
                    },
                    refusal: run.refusal,
                    degree: run.degree,
                    by_leave: false,
                };
            }
        };
        if let Some(to) = leads_to {
            if scene.is_some() {
                let run = self.refused_act(actor, family, fail(verb), RefuseReason::ExitByLeave);
                return FreeRun {
                    by_leave: true,
                    ..run
                };
            }
            let minutes = match self.way_minutes(person, to, now) {
                Ok(m) => m,
                Err(no) => {
                    let why = match no {
                        NoWay::CannotWalk => RefuseReason::BodyPosture,
                        NoWay::Unknown => RefuseReason::PlaceNoRoad,
                        NoWay::Locked => RefuseReason::PlaceLocked,
                    };
                    return self.refused_act(actor, family, fail(verb), why);
                }
            };
            // Read before the act moves him.
            walk = Some((
                Span::minutes(minutes.max(1)),
                self.go_ground_gaps(person, to, now),
                self.go_pace(person, to, now),
            ));
        }
        // Who puts his hands to something new has left the attended work still in progress.
        if hands {
            self.acts_ext.router.cancel(actor);
        }
        // The staging and role binding below read the family states (the land store).
        acts.load_states(&self.st.acts);
        // The typed family facts of the world, staged on the family for this attempt (ACTS-1).
        let staged = self.stage_act(
            reg,
            cat,
            fam_id.as_ref(),
            person,
            &mut af,
            &mut facts,
            frame.amount.as_ref(),
            scene.map(|r| r.spec.step_seconds()),
            &terms,
            stage,
        );
        if frame.amount.is_some() && staged == residue::Staged::No {
            // How much was said and nobody could read it: doing some other amount is not what he asked for.
            self.settle_adapters(&acts, &verb);
            return self.refused_act(actor, family, fail(verb), RefuseReason::Unclear);
        }
        let mut sheets = BTreeMap::new();
        match we_sim::action::sheet_of(&self.st, &self.or, person, now) {
            Ok(Some(sheet)) => {
                sheets.insert(actor, sheet);
            }
            Ok(None) => {}
            Err(e) => self.no_sheet(person, &e),
        }
        let roller = we_acts::system::SheetRoller {
            judge: &self.or.judge,
            dice: we_checks::dice::DiceSource::new(self.seed, we_checks::dice::DiceScope::Act),
            sheets: &sheets,
        };
        let observers: Vec<we_acts::notice::ObserverView> = scene
            .map(|run| observers_of(run, actor))
            .unwrap_or_else(|| self.observers_daily(actor, now));
        let ctx = we_acts::system::AttemptCtx {
            cat,
            families: &fams,
            rules: Default::default(),
            now,
            step_s: scene.map(|r| r.spec.step_seconds()),
            roller: &roller,
            observers: &observers,
        };
        let mut report = self
            .st
            .acts
            .attempt(&ctx, &mut self.st.ids, actor, &facts, &af);
        let mut done = report.observation.done;
        let going = report.observation.going;
        let mut feel = report.observation.feel;
        let mut refusal = report.observation.refused.as_ref().map(|r| r.reason);
        let mut seconds = report.ledger.seconds;
        // The way is charged when the act did move him: a failed one leaves him where he is.
        let mut undecided = Vec::new();
        let mut met = report.ledger.met;
        if let Some((way, ground, pace)) = walk.filter(|_| moves(&report.contract, actor)) {
            seconds = seconds.max(way.as_seconds_f64());
            for fx in &mut report.contract {
                if let we_contracts::effect::Effect::Time { who, spent } = fx {
                    if *who == actor {
                        *spent = (*spent).max(way);
                    }
                }
            }
            undecided = ground;
            met = pace.and_then(we_acts::walk_met);
        }
        if stowing > Span::ZERO {
            for fx in &mut report.contract {
                if let we_contracts::effect::Effect::Time { who, spent } = fx {
                    if *who == actor {
                        *spent = *spent + stowing;
                        seconds += stowing.as_seconds_f64();
                    }
                }
            }
        }
        if scene.is_none() {
            // In a scene the scene charges the effort of the moment. It stands in one batch with the Time effect,
            // which says what the body has already lived.
            let spent = report.contract.iter().find_map(|e| match e {
                we_contracts::effect::Effect::Time { who, spent } if *who == actor => Some(*spent),
                _ => None,
            });
            if let Some(spent) = spent.filter(|s| *s > Span::ZERO) {
                match met {
                    Some(met) => {
                        let delta = effort_of(met, spent);
                        if delta != 0 {
                            report.contract.push(we_contracts::effect::Effect::Need {
                                who: person,
                                need: NeedKey::Fatigue,
                                delta,
                            });
                        }
                    }
                    None => self.gap("world.acts.effort", verb.clone()),
                }
            }
        }
        // The things a staged act makes come with their mass and food state in the residue.
        let residue_makes = matches!(staged, residue::Staged::Material { .. });
        if residue_makes {
            if let Some(pid) = report.process {
                // A long act: its finished or broken-off contract must not make them again.
                self.acts_ext.staged_procs.insert(pid);
            }
        }
        let end = act_end(&report.contract, actor, now);
        self.apply_act_contract(
            &report.contract,
            residue_makes,
            end,
            "world.dispatch.effects",
        );
        for (code, about) in undecided {
            self.gap(code, about);
        }
        if done || going {
            // Who works, breaks or speaks is seen, and his hands let go of whom he held.
            self.st.marks.acted(actor, verb.as_str());
        }
        let end = self.settle_act(reg, &staged, actor, &af.cls, &report, &facts, now);
        if !end.ok {
            // The other did not agree, or the world could not carry it out.
            done = false;
            feel = match (end.refusal, feel) {
                (Some(_), _) => Feel::Refused,
                (None, Feel::Done | Feel::DoneSlow) => Feel::Partial,
                (None, f) => f,
            };
        }
        if let Some(d) = end.degree.filter(|d| end.ok && !going && !d.is_success()) {
            // The end speaks, not the roll the act began with.
            done = false;
            feel = we_acts::outcome::feel_of(d);
        }
        let waits = end.waits && !going && feel != Feel::Refused;
        if waits {
            // It is still in the heat: how it came out is told when it is known (`residue_due`).
            done = false;
            feel = Feel::Going;
        }
        refusal = refusal.or(end.refusal);
        self.note_deed(&report.noticed, now, now);
        if done && !going {
            self.keep_promises(person, &af);
        }
        self.emit(WorldEvent::FamilyAct {
            actor,
            family,
            class: verb.clone(),
            done,
            seconds,
        });
        // State an adapter keeps past the act lives only in the cache: a save would lose it.
        self.settle_adapters(&acts, &verb);
        let minutes = if seconds.is_finite() && seconds > 0.0 {
            (seconds / 60.0).ceil() as i64
        } else {
            1
        };
        FreeRun {
            done,
            going,
            minutes,
            seconds: if seconds.is_finite() {
                seconds.max(0.0)
            } else {
                0.0
            },
            verb,
            feel,
            refusal,
            degree: if going || waits {
                None
            } else {
                // A success the end does not deny keeps the degree of its roll.
                end.degree
                    .filter(|d| !d.is_success())
                    .or(report.ledger.degree)
            },
            by_leave: false,
        }
    }

    /// \[NEW\] Puts away into the bag what the hands still hold from an act before and this one does not name, as many
    /// small things as it needs hands for: the flint after the fire, the half-eaten bread. What is too large for a bag
    /// stays, and the act is refused for want of a hand. Returns what was put away.
    fn free_hands_for(
        &mut self,
        person: PersonId,
        cat: &ActsCatalog,
        plan: &we_acts::Plan,
        af: &ActFrame,
        facts: &we_acts::Facts,
    ) -> Vec<ItemId> {
        use we_contracts::items::ItemAt;
        use we_contracts::scales::{ItemSize, PersonSlot};
        let named: BTreeSet<ItemId> = af
            .roles
            .values()
            .filter_map(|f| match f {
                RoleFill::Entity(TargetRef::Item(i)) => Some(*i),
                _ => None,
            })
            .collect();
        let asked = plan
            .steps
            .iter()
            .flat_map(|s| &cat.prim(s.prim).needs)
            .filter_map(|n| match n {
                we_acts::Need::Hands(n) => Some(usize::from(*n)),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        let want = asked
            .max(named.len())
            .min(usize::from(we_body::locomotion::HANDS));
        let short = want.saturating_sub(usize::from(typed::usable_hands(af, facts)));
        if short == 0 {
            return Vec::new();
        }
        let idle: Vec<ItemId> = self
            .st
            .items
            .on(ActorId::Person(person))
            .into_iter()
            .filter(|it| {
                matches!(
                    it.at,
                    ItemAt::Person {
                        slot: PersonSlot::Hand,
                        ..
                    }
                ) && it.size == ItemSize::Small
                    && !named.contains(&it.id)
                    && !self.st.attached.contains(&it.id)
            })
            .map(|it| it.id)
            .take(short)
            .collect();
        let now = self.st.now;
        idle.into_iter()
            .filter(|item| {
                self.apply_one(
                    we_contracts::effect::Effect::ItemMoved {
                        item: *item,
                        to: ItemAt::Person {
                            holder: ActorId::Person(person),
                            slot: PersonSlot::Bag,
                        },
                    },
                    now,
                )
            })
            .collect()
    }

    /// An act that was not begun: it is told as such, with its reason.
    fn refused_act(
        &mut self,
        actor: ActorId,
        family: String,
        run: FreeRun,
        why: RefuseReason,
    ) -> FreeRun {
        self.emit(WorldEvent::FamilyAct {
            actor,
            family,
            class: run.verb.clone(),
            done: false,
            seconds: 0.0,
        });
        FreeRun {
            refusal: Some(why),
            ..run
        }
    }

    /// Whether the way a person does an act of this class (`Manner`) is read by a step of its plan. Two readers
    /// of the role mean something else by it: what is built (`el.*`) and the posture taken.
    pub(crate) fn takes_manner(&self, class: &ClassId) -> bool {
        use we_acts::StepBind;
        let cat = &self.acts.catalog;
        !class.as_str().starts_with("el.")
            && class.as_str() != "posture"
            && cat.class(class).is_some_and(|c| {
                c.plan.iter().any(|t| match &t.bind {
                    StepBind::AllKnown => cat.prim(t.prim).roles.contains(&Role::Manner),
                    StepBind::Explicit(l) => l.iter().any(|(_, theirs)| *theirs == Role::Manner),
                })
            })
    }
}

/// Whose goods those of an actor are; a creature has none in the books.
fn party_of(a: ActorId) -> Party {
    a.person().map_or(Party::World, Party::Person)
}

/// What `spent` of an act of this MET takes from a body, tenths of a MET minute: the act itself, and the rest of
/// its last begun minute at ease.
pub(super) fn effort_of(met: f64, spent: Span) -> i32 {
    let s = spent.as_seconds_f64() / 60.0;
    let whole = spent.as_minutes_ceil() as f64;
    (10.0 * (met * s + REST_MET * (whole - s))).round() as i32
}

/// Does a plan take the hands of its actor? Going, talking, a nod, a look and thinking do not.
pub(super) fn takes_hands(cat: &ActsCatalog, plan: &we_acts::Plan) -> bool {
    use we_acts::{Prim, PrimGroup};
    plan.steps.iter().any(|s| {
        matches!(
            cat.prim(s.prim).group,
            PrimGroup::Thing | PrimGroup::Matter | PrimGroup::BodyEx
        ) || matches!(
            s.prim,
            Prim::Grasp
                | Prim::Carry
                | Prim::ExertForce
                | Prim::Throw
                | Prim::Strike
                | Prim::Search
                | Prim::WriteMark
                | Prim::TransferPossession
                | Prim::Exchange
                | Prim::ControlCreature
        )
    })
}

impl<S: EventStore> Engine<S> {
    /// Whom a free act of plain going leads `actor` up to: the other person its frame names.
    pub(crate) fn walks_up_to(
        &self,
        c: ControllerId,
        actor: ActorId,
        frame: &Frame,
    ) -> Option<ActorId> {
        let class = frame.class.as_str();
        if class != "motion.approach" && !NEEDS_A_WAY.contains(&class) {
            return None;
        }
        let s = self.sessions.get(&c)?;
        frame.roles.values().find_map(|r| match r {
            EntityRef::Known(h) | EntityRef::Stranger(h) => match s.resolve(h.0)? {
                HKey::Actor(a) if a != actor => Some(a),
                _ => None,
            },
            _ => None,
        })
    }
}

/// Gives an act of moving the destination its `move_self` step reads when the frame names the place it
/// leads to in the role `place` or `patient` only. An act of another family can be about a place without
/// going there.
pub(super) fn name_destination(
    cat: &ActsCatalog,
    class: &ClassId,
    roles: &mut BTreeMap<we_contracts::scales::Role, RoleFill>,
    unbound: &[Unbound],
) {
    use we_contracts::scales::Role;
    let Some(def) = cat.class(class) else { return };
    let moving = family_key(&def.family) == "motion"
        || ["move_self", "climb", "crawl", "violence.flee"].contains(&class.as_str());
    if !moving
        || !def.plan.iter().any(|s| s.prim == we_acts::Prim::MoveSelf)
        || roles.contains_key(&Role::Destination)
        || unbound.iter().any(|u| u.for_role(Role::Destination))
    {
        return;
    }
    let named = [Role::Place, Role::Patient]
        .iter()
        .filter_map(|r| roles.get(r))
        .find(|f| matches!(f, RoleFill::Entity(TargetRef::Place(_))))
        .cloned();
    if let Some(to) = named {
        roles.insert(Role::Destination, to);
    }
}

/// The place other than `here` where the plan of a frame leaves its actor: the destination of the last
/// `move_self` step that leads away. None = the act keeps him where he is.
pub(super) fn way_of(cat: &ActsCatalog, af: &ActFrame, here: Option<PlaceId>) -> Option<PlaceId> {
    // A frame that has no plan moves nobody: the attempt refuses it with its reason.
    let plan = we_acts::decompose(cat, af).ok()?;
    plan.steps
        .iter()
        .rev()
        .filter(|s| s.prim == we_acts::Prim::MoveSelf)
        .find_map(
            |s| match s.entity(we_contracts::scales::Role::Destination) {
                Some(TargetRef::Place(p)) if Some(*p) != here => Some(*p),
                _ => None,
            },
        )
}

/// Whether a contract moves the actor to a place.
pub(super) fn moves(contract: &[we_contracts::effect::Effect], actor: ActorId) -> bool {
    contract
        .iter()
        .any(|e| matches!(e, we_contracts::effect::Effect::Move { who, .. } if *who == actor))
}

/// When what `contract` reports of `who` from `from` on is over: its Time effect says how long the act, or
/// the reported tick of a long act, took. A long act that only starts, or is broken off, has none.
pub(super) fn act_end(
    contract: &[we_contracts::effect::Effect],
    who: ActorId,
    from: Instant,
) -> Instant {
    let spent = contract.iter().rev().find_map(|e| match e {
        we_contracts::effect::Effect::Time { who: w, spent } if *w == who => Some(*spent),
        _ => None,
    });
    from.saturating_add(spent.unwrap_or(we_core::time::Span::ZERO))
}
