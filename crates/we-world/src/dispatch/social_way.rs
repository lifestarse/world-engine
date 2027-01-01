//! The one place that decides which way an act goes: to the typed engine of its family, to the class table, to a verb of the
//! world, to a fight, or nowhere, with the reason. A class whose result nothing in the world holds does not come here
//! (`row_store::shut_classes`).

use super::judge_free::{note, Gaps};
use super::social::{addressee, person_of, role_of};
use super::typed::{abilities, class_key, names_resolved, usable_hands};
use super::*;
use crate::control::HKey;
use crate::scene::Met;
use we_acts::Prim;
use we_acts_social::common::ReasonKey;
use we_acts_social::family::{KNOWLEDGE, MOTION, TALK, THINGS, VIOLENCE};
use we_acts_social::motion::{self, Ability, EntKind, MActor, MCls, MFacts, MFrame, PEnt};
use we_acts_social::names::{synonym, AboutKind};
use we_contracts::control::Quantity;
use we_contracts::keys::SpecKey;
use we_contracts::scales::{CoarsePosture, PlaceMedium, Role};
use we_contracts::world_acts::ActTargetKind;

/// The class and the verb of looking for what is not in sight.
pub(super) const SEARCH: &str = "search";

/// The exchange classes the typed engine alone judges and resolves.
const THINGS_STAGED: &[&str] = &[
    "open", "close", "lock", "unlock", "give", "gift", "lend", "borrow", "return", "buy", "sell",
    "pay", "steal", "share", "barter", "hide", "pack", "put_in",
];

/// Classes that owe a deed: they need a person, a topic and a term.
const PROMISING: &[&str] = &["promise", "negotiate"];

/// What a frame says beside its roles.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ActTerms {
    /// The food of the stall it names and how many grams of it.
    pub ware: Option<(SpecKey, u32)>,
    pub topic: Option<String>,
    pub amount: Option<Quantity>,
    pub due_days: Option<u32>,
}

/// The way of an act.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ActWay {
    /// The typed engine of the family is its only judge and its only result.
    Stage,
    /// The class table: its core result is real. A material family has its typed facts beside it.
    Table,
    /// A verb of the catalog of the world.
    Verb {
        verb: &'static str,
        target: Option<TargetRef>,
        /// The food it is about and how many grams of it (buying at the stall).
        ware: Option<(SpecKey, u32)>,
    },
}

/// The class an act is done as: there is one class for one deed, whichever word or family names it (the table of
/// `we_acts_social::names`).
pub(super) fn alias(cls: &ClassId, about: &[AboutKind]) -> ClassId {
    synonym(cls.as_str(), about)
        .and_then(|to| ClassId::new(to).ok())
        .unwrap_or_else(|| cls.clone())
}

/// The move of a fight a class of violence starts with.
fn fight_key(cls: &str) -> Option<&'static str> {
    Some(match cls {
        "violence.attack" | "violence.strike" | "violence.beat" | "violence.stun"
        | "violence.execute" => "strike",
        "violence.grab" | "violence.capture" | "violence.wrestle" => "grab",
        "violence.shove" => "shove",
        "violence.restrain" => "keep",
        "violence.drag_off" => "drag",
        _ => return None,
    })
}

/// \[NEW\] To go after a foe: in a fight he runs up to him, and out of a room after him who got away (`SceneRun.after`).
/// It begins no fight.
pub(crate) const PURSUE: &str = "violence.pursue";

/// Whether an act of this class is a move of a fight: these can be named in a fight too.
pub(crate) fn is_fight_move(cls: &ClassId) -> bool {
    fight_key(cls.as_str()).is_some() || matches!(cls.as_str(), PURSUE | "violence.flee")
}

impl<S: EventStore> Engine<S> {
    /// The fight a free act opens: the key of its first move and whom it is against, a living other person at the
    /// same place or an animal there. None = the act is no violence against one of them.
    pub(crate) fn fight_of(
        &self,
        c: ControllerId,
        person: PersonId,
        frame: &Frame,
    ) -> Option<(&'static str, ActorId)> {
        let s = self.sessions.get(&c)?;
        let named = [Role::Patient, Role::Recipient].into_iter().find_map(|r| {
            match frame.roles.get(&r)? {
                EntityRef::Known(h) | EntityRef::Stranger(h) => match s.resolve(h.0)? {
                    HKey::Actor(a) => Some(a),
                    _ => None,
                },
                _ => None,
            }
        })?;
        Some((self.fight_with(person, &frame.class, named, None)?, named))
    }

    /// Whether he can go for an animal or somebody: the row of the menu that opens a fight. `seen`: the animals in sight.
    pub(crate) fn judge_fight(
        &self,
        person: PersonId,
        class: &ClassId,
        foe: ActorId,
        seen: &[Met],
    ) -> Result<May, RefuseReason> {
        let key = self.fight_with(person, class, foe, Some(seen));
        key.map(|_| May::of(0.0)).ok_or(RefuseReason::ThingNone)
    }

    /// The key of the first move of a fight a violence of this class opens against `named`. `seen`: the animals in sight,
    /// when they are known.
    fn fight_with(
        &self,
        person: PersonId,
        class: &ClassId,
        named: ActorId,
        seen: Option<&[Met]>,
    ) -> Option<&'static str> {
        let in_scene = || self.st.people.get(person)?.scene_held;
        let key = match fight_key(class.as_str()) {
            Some(key) => key,
            None if class.as_str() == PURSUE && in_scene().is_some() => "approach",
            None => return None,
        };
        let me = ActorId::Person(person);
        let now = self.st.now;
        let at = |a: ActorId| we_sim::agents::where_at(&self.st, a.person()?, now);
        let here = at(me)?;
        let there = match named {
            ActorId::Person(_) => self.lives(named) && at(named) == Some(here),
            ActorId::Creature(b) => {
                let site = self.st.people.get(person)?.core.site;
                self.beast_among(seen, (site, here), b).is_some()
            }
        };
        (named != me && there).then_some(key)
    }

    /// The way of an act of `person`, or why nobody can do it. `af` has the class as `alias` gives it.
    pub(super) fn act_way(
        &self,
        person: PersonId,
        af: &ActFrame,
        terms: &ActTerms,
        facts: &ActFacts,
        scene: Option<&crate::scene::SceneRun>,
        gaps: &mut Gaps,
    ) -> Result<ActWay, RefuseReason> {
        use ActWay::{Stage, Table};
        // A name nobody could resolve: the core refuses it as a thing that is not seen.
        if names_resolved(af).is_err() {
            return Ok(Table);
        }
        let full = af.cls.as_str();
        if let Some(way) = self.verb_way(person, af, scene)? {
            return Ok(way);
        }
        let Some(family) = [VIOLENCE, MOTION, KNOWLEDGE, THINGS, TALK]
            .into_iter()
            .find(|f| full.strip_prefix(f).is_some_and(|r| r.starts_with('.')))
        else {
            return Ok(Table);
        };
        let cls = class_key(&af.cls, family);
        let me = ActorId::Person(person);
        let other = addressee(af).filter(|p| *p != person);
        if family == MOTION {
            let (refused, gap) = self.motion_refusal(person, cls, af, facts);
            if let Some(g) = gap {
                note(gaps, "world.acts.typed", g);
            }
            if let Some(r) = refused {
                return Err(r);
            }
        }
        // Whom he could go after is in no fight with him, or not here.
        if full == PURSUE {
            return Err(RefuseReason::ThingNone);
        }
        // Violence against a person is a fight, and whoever comes here started none.
        if fight_key(full).is_some() && other.is_some_and(|p| self.lives(ActorId::Person(p))) {
            return Err(RefuseReason::NoOutcome);
        }
        // The animal he goes for is not here any more.
        let beast = role_of(af, Role::Patient).or_else(|| role_of(af, Role::Recipient));
        if fight_key(full).is_some()
            && matches!(beast, Some(TargetRef::Actor(ActorId::Creature(_))))
        {
            return Err(RefuseReason::ThingNone);
        }
        if scene.is_none() {
            let verb = match (family, cls) {
                (TALK, "meet") => Some("meet"),
                (TALK, "lie") => Some("lie"),
                (TALK, "gesture") => Some("gesture"),
                (TALK, "nod") => Some("nod"),
                (TALK, "point") => Some("point"),
                (TALK, "sign") => Some("sign"),
                (VIOLENCE, "hide") => Some("hide"),
                (VIOLENCE, "surrender") => Some("surrender"),
                (KNOWLEDGE, "read") => Some("read"),
                (KNOWLEDGE, "write") => Some("write"),
                _ => None,
            };
            if let Some(verb) = verb {
                if matches!(verb, "meet" | "lie") && other.is_none() {
                    return Err(RefuseReason::ThingNone);
                }
                let target = role_of(af, Role::Recipient).or_else(|| role_of(af, Role::Patient));
                return Ok(ActWay::Verb {
                    verb,
                    target,
                    ware: None,
                });
            }
        }
        match family {
            TALK if PROMISING.contains(&cls) => {
                if other.is_none_or(|p| !self.lives(ActorId::Person(p))) {
                    Err(RefuseReason::ThingNone)
                } else if terms.topic.is_none() || terms.due_days.unwrap_or(0) == 0 {
                    Err(RefuseReason::Unclear)
                } else {
                    Ok(Stage)
                }
            }
            TALK if matches!(cls, "accept" | "refuse" | "obey") => {
                match self.open_offer(me, other.map(ActorId::Person)) {
                    Some(_) => Ok(Stage),
                    None => Err(RefuseReason::ThingNone),
                }
            }
            TALK if matches!(
                cls,
                "say"
                    | "ask"
                    | "answer"
                    | "whisper"
                    | "shout"
                    | "call"
                    | "order"
                    | "meet"
                    | "lie"
                    | "gesture"
                    | "nod"
                    | "point"
                    | "sign"
            ) =>
            {
                Ok(Table)
            }
            TALK => Ok(Stage),
            THINGS if THINGS_STAGED.contains(&cls) => {
                // The stall has no seller to ask: its ware is bought by the verb of the world.
                if let Some(ware) = &terms.ware {
                    let seller = [Role::Source, Role::Recipient]
                        .into_iter()
                        .any(|r| role_of(af, r).as_ref().and_then(person_of).is_some());
                    if seller || scene.is_some() {
                        return Err(RefuseReason::ThingNone);
                    }
                    return Ok(ActWay::Verb {
                        verb: "buy",
                        target: None,
                        ware: Some(ware.clone()),
                    });
                }
                // The unit says pieces or coins; grams of a thing are no exchange.
                if terms.amount.as_ref().is_some_and(|q| q.count().is_none()) {
                    return Err(RefuseReason::Unclear);
                }
                let source = role_of(af, Role::Source).as_ref().and_then(person_of);
                let to = role_of(af, Role::Recipient).as_ref().and_then(person_of);
                if matches!(cls, "buy" | "borrow") && to.or(source).is_none_or(|p| p == person) {
                    return Err(RefuseReason::ThingNone);
                }
                Ok(Stage)
            }
            KNOWLEDGE if matches!(cls, "teach" | "learn" | "practice") => Ok(Stage),
            _ => Ok(Table),
        }
    }

    /// The acts of any family a verb of the world does: what is said of a door, looking for something, his work.
    fn verb_way(
        &self,
        person: PersonId,
        af: &ActFrame,
        scene: Option<&crate::scene::SceneRun>,
    ) -> Result<Option<ActWay>, RefuseReason> {
        let way = |verb: &'static str, target: Option<TargetRef>| {
            Some(ActWay::Verb {
                verb,
                target,
                ware: None,
            })
        };
        let full = af.cls.as_str();
        let thing = [Role::Patient, Role::Material]
            .into_iter()
            .filter_map(|r| role_of(af, r))
            .find(|t| matches!(t, TargetRef::Item(_)));
        if let Some(verb) = row_store::verb_of_class(&af.cls) {
            if scene.is_some() {
                return Err(RefuseReason::NoOutcome);
            }
            let named = we_sim::action::entry(verb).and_then(|e| e.target_kind);
            let target = match named {
                Some(ActTargetKind::Person) => role_of(af, Role::Patient),
                _ => None,
            };
            return Ok(way(verb, target));
        }
        if scene.is_some() {
            return Ok(None);
        }
        if full == SEARCH {
            return Ok(way(SEARCH, None));
        }
        let door = ["open", "close", "lock", "unlock"].into_iter().find(|v| {
            full == *v
                || full
                    .strip_prefix(THINGS)
                    .and_then(|r| r.strip_prefix('.'))
                    .is_some_and(|k| k == *v)
        });
        let Some(verb) = door.filter(|_| thing.is_none()) else {
            return Ok(None);
        };
        // Without a thing it is the door: of the place he names, or of the one he is in.
        let named = [Role::Patient, Role::Place, Role::Destination]
            .into_iter()
            .find_map(|r| match role_of(af, r)? {
                TargetRef::Place(p) => Some(p),
                _ => None,
            });
        let place = named
            .or_else(|| self.here_now(person))
            .ok_or(RefuseReason::ThingNone)?;
        let door = TargetRef::Door(we_sim::marks::door_of(place));
        Ok(way(verb, Some(door)))
    }

    /// Why the body, the ground or the thing do not allow a motion (s13 4), and what the motion laws could not tell.
    /// Walking and running are not asked here: the way and the scene own them.
    fn motion_refusal(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &ActFacts,
    ) -> (Option<RefuseReason>, Option<String>) {
        if matches!(
            cls,
            "walk" | "run" | "approach" | "retreat" | "travel" | "sidestep" | "turn"
        ) {
            return (None, None);
        }
        let Some(key) = MCls::from_key(cls) else {
            return (None, None);
        };
        let (me, now) = (ActorId::Person(person), self.st.now);
        let sheet = we_sim::action::sheet_of(&self.st, &self.or, person, now)
            .ok()
            .flatten();
        let body = self.st.people.get(person).and_then(|p| p.body.as_ref());
        let (Some(sheet), Some(body)) = (sheet, body) else {
            return (Some(RefuseReason::BodyDown), None);
        };
        let g = self.or.gravity_ms2();
        let lim = body.hold_limits(g, &self.st.step_ctx(person, now), &self.or.body);
        let b = &facts.body;
        let load = we_sim::gear::gear_kg(&self.st, person);
        let mut a = MActor::human(me);
        a.conscious = b.conscious;
        a.asleep = b.asleep;
        a.posture = body.posture;
        a.hands = usable_hands(af, facts);
        a.hands_max = facts.species.hands;
        a.hand_fn = 1.0 / facts.manual_factor();
        a.legs = b.speed_m_s.is_none_or(|v| v > 0.0);
        a.mass_kg = sheet.body.mass_kg;
        a.height_m = sheet.body.height_m;
        a.wade_max_m = we_contracts::env::SWIM_DEPTH_FRAC * a.height_m;
        a.load_kg = load;
        a.one_hand_kg = lim.one_hand_kg;
        a.carry_limit_kg = Some(lim.carry_kg);
        a.max_force_n = Some(lim.one_hand_kg * g * f64::from(lim.hands) / 2.0);
        if let Some(v) = facts.speed() {
            a.speeds.walk = Some(v);
        }
        a.abilities = [
            (Ability::Run, a.legs),
            (Ability::Swim, a.legs),
            (Ability::Fly, abilities(&facts.species).contains("fly")),
        ]
        .into_iter()
        .filter_map(|(k, can)| can.then_some(k))
        .collect();
        let site = self.st.people.get(person).map(|p| p.core.site);
        let place = site.and_then(|s| self.graphs.get(&s)?.place(facts.place.id?));
        let wet = place.is_some_and(|p| p.medium == PlaceMedium::Water);
        a.in_water = wet || b.posture == CoarsePosture::InWater;

        let mut x = MFacts::new(a);
        x.in_scene = false;
        x.g = Some(g);
        x.place.land = !wet;
        x.place.indoors = facts.place.indoors;
        x.place.lux = facts.place.lux.or_else(|| self.act_lux(person));
        x.place.id = facts.place.id;
        if let Some(w) = site
            .filter(|_| !facts.place.indoors)
            .and_then(|s| we_sim::sky::outside_weather(&self.st, &self.or, s, now))
        {
            x.place.wind_ms = w.wind_m_s;
            x.place.rain_mm_h = we_sim::sky::wetting_rain(&w);
        }
        for id in af.roles.values().filter_map(|f| match f {
            RoleFill::Entity(e) => Some(e),
            RoleFill::Text(_) => None,
        }) {
            let Some(e) = facts.entity(id) else { continue };
            let kind = match e.kind {
                EntityKind::Person | EntityKind::Myself => EntKind::Person,
                EntityKind::Beast => EntKind::Beast,
                EntityKind::Place => EntKind::Place,
                _ => EntKind::Thing,
            };
            let mut p = PEnt::new(kind, id.clone());
            p.dist_m = Some(if e.reach { 0.0 } else { f64::INFINITY });
            p.mass_kg = e.mass_kg;
            p.owner = e.owner;
            if let TargetRef::Item(i) = id {
                p.holder = self.st.items.holder_of(*i).map(TargetRef::Actor);
            }
            p.tags = e
                .words
                .iter()
                .cloned()
                .chain(e.props.iter().map(|k| k.as_str().to_string()))
                .collect();
            x.ents.insert(id.clone(), p);
        }
        let mut f = MFrame::new(key, me);
        f.patient = role_of(af, Role::Patient);
        if matches!(cls, "lead" | "follow") && f.patient.is_none() {
            f.patient = role_of(af, Role::Recipient);
        }
        f.instrument = role_of(af, Role::Instrument);
        f.source = role_of(af, Role::Source);
        f.destination = role_of(af, Role::Destination);
        f.place = role_of(af, Role::Place);
        if let Err(r) = motion::judge(&f, &x) {
            return (Some(r.reason.coarse()), None);
        }
        let cost = motion::cost(&f, &x);
        if let Some(r) = cost.refuse {
            return (Some(r.coarse()), None);
        }
        if matches!(cls, "carry" | "lift") {
            // What he already has on him is in the load.
            let more = match &f.patient {
                Some(TargetRef::Item(i)) if self.st.items.holder_of(*i) != Some(me) => {
                    self.st.items.get(*i).map_or(0.0, |it| {
                        we_space::items::load_kg(it) + self.st.items.contents_kg(*i)
                    })
                }
                _ => 0.0,
            };
            if more + load > lim.carry_kg {
                return (Some(RefuseReason::BodyWeak), None);
            }
        }
        (
            None,
            cost.gap.map(|g| format!("{MOTION}.{cls}: {}", g.what)),
        )
    }

    /// Whether a plan opens a thing whose lock is shut. The exchange family judges the lock itself, with the keys; no
    /// other class knows of it.
    pub(super) fn opens_locked(&self, cat: &ActsCatalog, af: &ActFrame) -> bool {
        let own = af
            .cls
            .as_str()
            .strip_prefix(THINGS)
            .and_then(|r| r.strip_prefix('.'));
        if own.is_some_and(|k| THINGS_STAGED.contains(&k)) {
            return false;
        }
        let shut = |e: &TargetRef| matches!(e, TargetRef::Item(i) if self.st.locked.contains(i));
        we_acts::decompose(cat, af).is_ok_and(|p| {
            p.steps
                .iter()
                .any(|s| s.prim == Prim::Open && s.entity(Role::Patient).is_some_and(shut))
        })
    }

    /// The promised deeds an act kept: those named by its class, to the persons its frame names, or to anybody when it
    /// names none.
    pub(super) fn keep_promises(&mut self, person: PersonId, af: &ActFrame) {
        use we_mind::person::obligations::Owed;
        let named: Vec<PersonId> = af
            .roles
            .values()
            .filter_map(|f| match f {
                RoleFill::Entity(e) => person_of(e),
                RoleFill::Text(_) => None,
            })
            .filter(|p| *p != person)
            .collect();
        let kept: Vec<_> = self
            .st
            .obligations
            .open_of(person)
            .into_iter()
            .filter(|o| {
                o.debtor == person && matches!(&o.what, Owed::Deed(t) if t == af.cls.as_str())
            })
            .filter(|o| named.is_empty() || named.contains(&o.creditor))
            .map(|o| o.id)
            .collect();
        for id in kept {
            if let Err(e) = self.st.obligations.fulfil(id) {
                self.gap(
                    "world.acts.social.apply",
                    format!("{}:{e}", af.cls.as_str()),
                );
            }
        }
    }
}
