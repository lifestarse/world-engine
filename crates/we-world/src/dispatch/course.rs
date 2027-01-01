//! \[NEW\] The door of a free act: what it is before the body, the place and its family are asked. It is done as another class
//! than the word says, its food lies in a store, it buys or lays in. Who does the act goes by this, and so does who only
//! wants to know whether it can be done (`judge_free`); nothing here changes the world.

use super::free_acts::party_of;
use super::judge_free::May;
use super::social_way::alias;
use super::*;
use we_acts_social::names::AboutKind;
use we_contracts::effect::{FoodAt, Party};
use we_contracts::items::ItemAt;
use we_contracts::keys::SpecKey;
use we_contracts::larder::Larder;
use we_contracts::makeup;
use we_contracts::scales::{FrameSource, ItemKind, ItemSize, PersonSlot, PlaceSlot, Role, Volume};

/// The act of paying for a ware.
pub(super) const BUY: &str = "things_exchange.buy";
/// The act that wants its food raw.
const COOK: &str = "food.cook";
/// What people may do with the ware of a stall before they pay.
pub(super) const LOOKS: [&str; 6] = [
    "food.sniff",
    "food.taste",
    "smell",
    "taste",
    "look",
    "things_exchange.weigh",
];
/// The classes that lay a thing into something: with a store of food as the end of the way they lay it in there.
pub(super) const LAYS_IN: [&str; 3] = ["food.store", "put_in", "things_exchange.put_in"];

/// What the roles of an act name, in keys of the world; None = a name nobody could resolve.
pub(super) type Keys = BTreeMap<Role, Option<HKey>>;

/// Food that an act names in a store.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Named {
    pub role: Role,
    pub at: FoodAt,
    pub spec: SpecKey,
}

/// How a free act goes on.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Course {
    /// By the judges of its family, as it is.
    Act,
    /// It buys so many pieces of a ware of the shop.
    Buy(String, u32),
    /// It lays a thing into this store.
    LayIn(FoodAt),
    /// It buys food of the stall.
    Ware(Named),
    /// Its food is taken out of a store into the hand first.
    Taken(Vec<Named>),
}

/// Whether an act takes what is raw out of a store first.
pub(super) fn wants_raw(class: &ClassId) -> bool {
    class.as_str() == COOK
}

/// The food in stores that the roles name.
fn named_food(roles: &Keys) -> Vec<Named> {
    let named = roles.iter().filter_map(|(role, key)| {
        let Some(HKey::Lot { at, no }) = key else {
            return None;
        };
        Some(Named {
            role: *role,
            at: *at,
            spec: SpecKey::new(makeup::spec_at(*no)?).ok()?,
        })
    });
    named.collect()
}

/// Grams of a piece of a food, no more than the `left`: what is left of the last piece is a piece too.
pub(crate) fn piece_g(spec: &SpecKey, left: u32) -> Option<u32> {
    let kg = makeup::of(spec.as_str())?.unit_kg?;
    Some(((kg * 1000.0).round().max(1.0) as u32).min(left.max(1)))
}

impl<S: EventStore> Engine<S> {
    /// What the roles of a frame name.
    pub(super) fn keys_of(&self, c: ControllerId, person: PersonId, frame: &Frame) -> Keys {
        let session = self.sessions.get(&c);
        let key = |target: &EntityRef| match target {
            EntityRef::Me => Some(HKey::Actor(ActorId::Person(person))),
            EntityRef::Known(h)
            | EntityRef::Stranger(h)
            | EntityRef::Thing(h)
            | EntityRef::Place(h) => session.and_then(|s| s.resolve(h.0)),
        };
        frame.roles.iter().map(|(r, t)| (*r, key(t))).collect()
    }

    /// The class an act is done as (`alias`), and whether the thing it calls its material is what it is about: the clothes
    /// somebody dresses himself in.
    pub(super) fn real_class(
        &self,
        person: PersonId,
        class: &ClassId,
        roles: &Keys,
        topic: Option<&str>,
    ) -> (ClassId, bool) {
        let real = alias(class, &self.about(person, roles, topic));
        let me = HKey::Actor(ActorId::Person(person));
        let himself = match roles.get(&Role::Patient) {
            None => true,
            Some(who) => who.as_ref() == Some(&me),
        };
        let other_word = real != *class && himself && roles.contains_key(&Role::Material);
        (real, other_word)
    }

    /// What an act is about, as far as its class hangs on it (`alias`).
    fn about(&self, person: PersonId, roles: &Keys, topic: Option<&str>) -> Vec<AboutKind> {
        let food = match roles.get(&Role::Patient) {
            Some(Some(HKey::Lot { .. })) => true,
            Some(Some(HKey::Item(i))) => {
                (self.st.items.get(*i)).is_some_and(|it| self.food_of(it).is_some())
            }
            _ => false,
        };
        let water = topic.is_some_and(|t| t.to_lowercase().contains("ditch"))
            || roles.values().flatten().any(|key| match key {
                HKey::Place(p) => self.place_is_water(person, Some(*p)),
                HKey::Item(i) => {
                    (self.st.items.get(*i)).is_some_and(|it| it.spec.as_str() == "water")
                }
                _ => false,
            });
        [(food, AboutKind::Food), (water, AboutKind::Water)]
            .into_iter()
            .filter_map(|(is, kind)| is.then_some(kind))
            .collect()
    }

    /// How an act goes on, or why it does not. `class` as `real_class` gives it; `ware`: the ware of the shop it buys. In a
    /// scene no store is at hand.
    pub(super) fn course(
        &self,
        person: PersonId,
        class: &ClassId,
        roles: &Keys,
        ware: Option<(String, u32)>,
        scene: Option<&crate::scene::SceneRun>,
    ) -> Result<Course, RefuseReason> {
        let (me, cls) = (ActorId::Person(person), class.as_str());
        // Who has no voice left (a wound in the throat, no breath) opens his mouth, and nothing is heard.
        if cls == crate::observe::CALL_CLASS {
            let seconds = scene.map_or(60.0, |r| r.spec.step_seconds());
            let bodied = self.st.people.get(person).is_some_and(|p| p.body.is_some());
            if bodied && self.voice(me, seconds, Volume::Shout).0 == 0 {
                return Err(RefuseReason::SpeechNoBreath);
            }
        }
        if scene.is_some() {
            return Ok(Course::Act);
        }
        if let Some((good, n)) = ware {
            return Ok(Course::Buy(good, n));
        }
        let named = named_food(roles);
        if named.is_empty() {
            // Who lays food in at home and names no store means that of his household.
            let homely = LAYS_IN.contains(&cls)
                && !roles.keys().any(|r| *r != Role::Patient)
                && self.about(person, roles, None).contains(&AboutKind::Food);
            if homely {
                let purse = we_sim::household::purse_head(&self.st, person).unwrap_or(person);
                let home = FoodAt::Of(Party::Person(purse));
                if self.store_out_of_reach(person, home).is_none() {
                    return Ok(Course::LayIn(home));
                }
            }
            return Ok(Course::Act);
        }
        let far = named
            .iter()
            .find_map(|n| self.store_out_of_reach(person, n.at));
        if let Some(why) = far {
            return Err(why);
        }
        let into = named.iter().find(|n| n.role != Role::Patient);
        if let Some(into) = into.filter(|_| LAYS_IN.contains(&cls)) {
            return Ok(Course::LayIn(into.at));
        }
        let ware = named.iter().find(|n| matches!(n.at, FoodAt::Market(_)));
        match ware {
            Some(ware) if cls == BUY => Ok(Course::Ware(ware.clone())),
            Some(_) if !LOOKS.contains(&cls) => Err(RefuseReason::CostMoney),
            _ => Ok(Course::Taken(named)),
        }
    }

    /// The thing that is laid into a store by an act of this class, or why it does not go in there. The store is no thing the judge of
    /// the acts knows, but who lays something in does it with his body and his hands as in any other act, and that judge says
    /// whether he can.
    pub(super) fn goes_in(
        &self,
        person: PersonId,
        cls: &ClassId,
        what: Option<&HKey>,
        into: FoodAt,
    ) -> Result<ItemId, RefuseReason> {
        let me = ActorId::Person(person);
        if !matches!(into, FoodAt::Of(_)) {
            // Nobody lays his things onto the stall of another.
            return Err(RefuseReason::ThingUnfit);
        }
        let it = match what {
            Some(HKey::Lot { .. }) => return Err(RefuseReason::Already),
            Some(HKey::Item(i)) => self.st.items.get(*i),
            _ => None,
        };
        let it = it.ok_or(RefuseReason::ThingNone)?;
        if !self.item_reach(me, it, None, self.act_place(me, None)) {
            return Err(RefuseReason::ThingNoReach);
        }
        // What belongs to somebody else does not become food of the house by being laid there. Water and what burns are no
        // food of a larder.
        let ours = |a: ActorId| a == me || into == FoodAt::Of(party_of(a));
        let keeps = makeup::is_food(it.spec.as_str())
            && (it.lump.as_ref()).is_some_and(|l| l.alight == 0.0 && l.kg() > 0.0);
        if it.owner.is_some_and(|a| !ours(a)) || self.st.attached.contains(&it.id) || !keeps {
            return Err(RefuseReason::ThingUnfit);
        }
        let af = ActFrame {
            cls: cls.clone(),
            lemma: None,
            roles: BTreeMap::from([(Role::Patient, RoleFill::Entity(TargetRef::Item(it.id)))]),
            unbound: Vec::new(),
            source: FrameSource::Menu,
        };
        let cat = &self.acts.catalog;
        let plan = we_acts::decompose(cat, &af).map_err(|no| no.reason)?;
        let look = self.look_about(person, &[], &[it.id], None);
        let facts = look.ok_or(RefuseReason::World)?.facts;
        let ruling = we_acts::judge_family_plan(cat, &plan, &facts, true);
        match ruling.ok {
            true => Ok(it.id),
            false => Err(ruling.reason.unwrap_or(RefuseReason::Unclear)),
        }
    }

    /// Judges an act about a piece of food in a store as if he had it in his hand already: it is put there, the act is
    /// judged as any other, and it is taken away again. No number is drawn for it and nothing stays of it.
    pub(crate) fn judge_stored(
        &mut self,
        person: PersonId,
        cls: &ClassId,
        at: FoodAt,
        spec: &SpecKey,
    ) -> Result<May, RefuseReason> {
        let no = makeup::spec_no(spec.as_str()).ok_or(RefuseReason::ThingUnfit)?;
        let key = HKey::Lot { at, no };
        let roles = Keys::from([(Role::Patient, Some(key.clone()))]);
        // What is refused at the door needs nothing in his hand.
        let (real, _) = self.real_class(person, cls, &roles, None);
        self.course(person, &real, &roles, None, None)?;
        let lot = self.lot_seen(at, spec, wants_raw(&real));
        let lot = lot.ok_or(RefuseReason::ThingNone)?;
        let piece = piece_g(spec, (lot.lump.kg() * 1000.0).round() as u32);
        let kg = f64::from(piece.ok_or(RefuseReason::Unclear)?) / 1000.0;
        let one = Larder(vec![lot]).take(spec, kg).pop();
        let mut lump = one.ok_or(RefuseReason::ThingNone)?.lump;
        lump.shape_as(spec.as_str());
        let to = self.goes_to(person).ok_or(RefuseReason::BodyNoHands)?;
        let size = ItemSize::of_largest_m(lump.shape.size_m).unwrap_or(ItemSize::Huge);
        let mut ids = self.st.ids.clone();
        let me = ActorId::Person(person);
        let (kind, mass) = (ItemKind::Food, lump.kg());
        let id = (self.st.items).create(&mut ids, kind, spec.clone(), mass, size, to, Some(me));
        if let Some(it) = self.st.items.get_mut(id) {
            it.set_lump(lump);
        }
        let af = ActFrame {
            cls: cls.clone(),
            lemma: None,
            roles: BTreeMap::from([(Role::Patient, RoleFill::Entity(TargetRef::Item(id)))]),
            unbound: Vec::new(),
            source: FrameSource::Menu,
        };
        let may = match self.look_about(person, &[], &[id], None) {
            Some(mut look) => {
                look.stored.insert(id, key);
                self.judge_free(person, &look, &af)
            }
            None => Err(RefuseReason::World),
        };
        self.st.items.remove(id);
        may
    }

    /// Where a thing goes that he takes out of a store (`we_sim::larder::in_hand`): into a free hand, else before his feet.
    /// None = he has no hand to take it with.
    fn goes_to(&self, person: PersonId) -> Option<ItemAt> {
        let works = self.st.people.get(person)?.body.as_ref()?.hands_work();
        if !works.contains(&true) {
            return None;
        }
        if we_sim::gear::hands_free(&self.st, person, works, None) > 0 {
            return Some(ItemAt::Person {
                slot: PersonSlot::Hand,
                holder: ActorId::Person(person),
            });
        }
        Some(ItemAt::Place {
            slot: PlaceSlot::Place,
            holder: self.here_now(person)?,
            pos: None,
        })
    }
}
