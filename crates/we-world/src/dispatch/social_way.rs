//! The one place that decides which way an act of the five social families goes: to the typed engine of its family,
//! to the class table, to a verb of the world, to a fight, or nowhere, with the reason.
//!
//! No act of these families ends as done with nothing behind it: a class whose result no store or law of the
//! world holds yet is refused with `NoOutcome` (`NO_OUTCOME`).

use super::social::{addressee, person_of, role_of};
use super::typed::{abilities, class_key, names_resolved, usable_hands};
use super::*;
use crate::control::HKey;
use we_acts::Prim;
use we_acts_social::common::ReasonKey;
use we_acts_social::family::{KNOWLEDGE, MOTION, TALK, THINGS, VIOLENCE};
use we_acts_social::motion::{self, Ability, EntKind, MActor, MCls, MFacts, MFrame, PEnt};
use we_contracts::actions::ActionRequest;
use we_contracts::control::Quantity;
use we_contracts::keys::{SpecKey, VerbKey};
use we_contracts::scales::{CoarsePosture, Degree, PlaceMedium, Role};

/// Classes whose result no store or law of the world holds yet.
pub(super) const NO_OUTCOME: &[&str] = &[
    "violence.choke",
    "violence.bind",
    "violence.gag",
    "violence.blindfold",
    "violence.disarm",
    "violence.rob",
    "violence.guard",
    "violence.torture",
    "violence.poison",
    "violence.ambush",
    "violence.lock_in",
    "violence.shield",
    "violence.break_barrier",
    "violence.break_free",
    "violence.break_door",
    "violence.breakthrough",
    "violence.pursue",
    "violence.defend",
    "motion.mount",
    "motion.dismount",
    "motion.ride",
    "motion.drive",
    "motion.row",
    "motion.sail",
    "motion.lead",
    "motion.load",
    "motion.unload",
    "knowledge.test_self",
    "knowledge.count",
    "knowledge.reckon",
    "knowledge.measure",
    "knowledge.weigh",
    "knowledge.orient",
    "knowledge.forecast",
    "knowledge.time_by_sky",
    "knowledge.recall",
    "knowledge.memorize",
    "knowledge.translate",
    "things_exchange.haggle",
    "things_exchange.weigh",
    "talk_society.permit",
    "talk_society.forbid",
    "talk_society.judge",
    "talk_society.hire",
    "talk_society.dismiss",
    "talk_society.exile",
];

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
pub(crate) enum SocialWay {
    /// The typed engine of the family is its only judge and its only result.
    Stage,
    /// The class table: its core result is real.
    Table,
    /// A verb of the catalog of the world.
    Verb {
        verb: &'static str,
        target: Option<TargetRef>,
        /// The food it is about and how many grams of it (buying at the stall).
        ware: Option<(SpecKey, u32)>,
    },
    Refuse(RefuseReason),
}

/// What a verb of the world left.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct VerbRun {
    pub done: bool,
    pub minutes: i64,
    pub refusal: Option<RefuseReason>,
    pub degree: Option<Degree>,
}

/// What an act is done to, as far as its class hangs on it.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct About {
    /// Its patient is a food.
    pub food: bool,
    /// It names water or a ditch.
    pub water: bool,
}

/// The class an act is done as: a threat is one, whichever family names it, and to bind oneself is to promise. There is
/// one cooking, that of the food family, also when somebody says that he heats a food; and people dig as the family of
/// earth and water has it, a ditch where water is named, else a pit.
pub(super) fn alias(cls: &ClassId, about: About) -> ClassId {
    let to = match cls.as_str() {
        "violence.threaten" => "talk_society.threaten",
        "bind" => "talk_society.promise",
        "cook" => "food.cook",
        "heat" if about.food => "food.cook",
        "dig" if about.water => "el.dig_ditch",
        "dig" => "el.dig_pit",
        _ => return cls.clone(),
    };
    ClassId::new(to).unwrap_or_else(|_| cls.clone())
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

/// Whether an act of this class against a person is a move of a fight: these can be named in a fight too.
pub(crate) fn is_fight_move(cls: &ClassId) -> bool {
    fight_key(cls.as_str()).is_some()
}

impl<S: EventStore> Engine<S> {
    /// The fight a free act opens: the key of its first move and whom it is against, a living other person at the
    /// same place. None = the act is no violence against a person.
    pub(crate) fn fight_of(
        &self,
        c: ControllerId,
        person: PersonId,
        frame: &Frame,
    ) -> Option<(&'static str, ActorId)> {
        let key = fight_key(frame.class.as_str())?;
        let me = ActorId::Person(person);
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
        let now = self.st.now;
        let at = |a: ActorId| self.st.whereabouts.place_at(a, now);
        let there = at(me).is_some_and(|p| at(named) == Some(p));
        (named != me && named.person().is_some() && self.lives(named) && there)
            .then_some((key, named))
    }

    /// The way of an act of `person`; an act of any other family goes to its own. `af` has the class as `alias` gives it.
    pub(super) fn social_way(
        &mut self,
        person: PersonId,
        af: &ActFrame,
        terms: &ActTerms,
        facts: &ActFacts,
        scene: Option<&crate::scene::SceneRun>,
    ) -> SocialWay {
        use SocialWay::{Refuse, Stage, Table};
        let full = af.cls.as_str();
        let Some(family) = [VIOLENCE, MOTION, KNOWLEDGE, THINGS, TALK]
            .into_iter()
            .find(|f| full.strip_prefix(f).is_some_and(|r| r.starts_with('.')))
        else {
            return Table;
        };
        // A name nobody could resolve: the core refuses it as a thing that is not seen.
        if names_resolved(af).is_err() {
            return Table;
        }
        let cls = class_key(&af.cls, family);
        let me = ActorId::Person(person);
        let other = addressee(af).filter(|p| *p != person);
        if family == MOTION {
            let (refused, gap) = self.motion_refusal(person, cls, af, facts);
            if let Some(g) = gap {
                self.gap("world.acts.typed", g);
            }
            if let Some(r) = refused {
                return Refuse(r);
            }
        }
        if NO_OUTCOME.contains(&full) {
            return Refuse(RefuseReason::NoOutcome);
        }
        // Violence against a person is a fight, and whoever comes here started none.
        if fight_key(full).is_some() && other.is_some_and(|p| self.lives(ActorId::Person(p))) {
            return Refuse(RefuseReason::NoOutcome);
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
                    return Refuse(RefuseReason::ThingNone);
                }
                let target = role_of(af, Role::Recipient).or_else(|| role_of(af, Role::Patient));
                return SocialWay::Verb {
                    verb,
                    target,
                    ware: None,
                };
            }
        }
        match family {
            TALK if PROMISING.contains(&cls) => {
                if other.is_none_or(|p| !self.lives(ActorId::Person(p))) {
                    Refuse(RefuseReason::ThingNone)
                } else if terms.topic.is_none() || terms.due_days.unwrap_or(0) == 0 {
                    Refuse(RefuseReason::Unclear)
                } else {
                    Stage
                }
            }
            TALK if matches!(cls, "accept" | "refuse" | "obey") => {
                match self.open_offer(me, other.map(ActorId::Person)) {
                    Some(_) => Stage,
                    None => Refuse(RefuseReason::ThingNone),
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
                Table
            }
            TALK => Stage,
            THINGS if THINGS_STAGED.contains(&cls) => {
                // The stall has no seller to ask: its ware is bought by the verb of the world.
                if let Some(ware) = &terms.ware {
                    let seller = [Role::Source, Role::Recipient]
                        .into_iter()
                        .any(|r| role_of(af, r).as_ref().and_then(person_of).is_some());
                    if seller || scene.is_some() {
                        return Refuse(RefuseReason::ThingNone);
                    }
                    return SocialWay::Verb {
                        verb: "buy",
                        target: None,
                        ware: Some(ware.clone()),
                    };
                }
                // The unit says pieces or coins; grams of a thing are no exchange.
                if terms.amount.as_ref().is_some_and(|q| q.count().is_none()) {
                    return Refuse(RefuseReason::Unclear);
                }
                let source = role_of(af, Role::Source).as_ref().and_then(person_of);
                let to = role_of(af, Role::Recipient).as_ref().and_then(person_of);
                if matches!(cls, "buy" | "borrow") && to.or(source).is_none_or(|p| p == person) {
                    return Refuse(RefuseReason::ThingNone);
                }
                Stage
            }
            KNOWLEDGE if matches!(cls, "teach" | "learn" | "practice") => Stage,
            _ => Table,
        }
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

    /// An act done as a verb of the catalog of the world, as the menu does it outside scenes. `ware` goes to it as the
    /// args `good` and `grams`.
    pub(super) fn run_verb(
        &mut self,
        person: PersonId,
        verb: &str,
        target: Option<TargetRef>,
        ware: Option<&(SpecKey, u32)>,
    ) -> VerbRun {
        let refused = VerbRun {
            done: false,
            minutes: 1,
            refusal: Some(RefuseReason::NoOutcome),
            degree: None,
        };
        let Ok(key) = VerbKey::new(verb) else {
            return refused;
        };
        let mut req = ActionRequest::new(ActorId::Person(person), key);
        if we_sim::action::entry(verb).is_some_and(|e| e.contest.is_some()) {
            req.versus = match &target {
                Some(TargetRef::Actor(a)) => Some(*a),
                _ => None,
            };
        }
        req.target = target;
        if let Some((spec, grams)) = ware {
            match SimpleValue::new(serde_json::json!({ "good": spec.as_str(), "grams": grams })) {
                Ok(args) => req.args = args,
                Err(e) => {
                    self.gap("world.acts.social", format!("{verb}: {e}"));
                    return refused;
                }
            }
        }
        let now = self.st.now;
        let mut exec = we_sim::ports::LocalExecutor;
        let (out, ev) = we_sim::action::run(&mut self.st, &self.or, &mut exec, &req, Some(now));
        self.log_sim(ev);
        let lost = !out.done
            && out
                .check
                .as_ref()
                .and_then(|m| m.get("won"))
                .and_then(|won| won.get().as_bool())
                == Some(false);
        let refusal = self
            .why(&out.verdict)
            .or(lost.then_some(RefuseReason::ContestLost));
        VerbRun {
            done: out.done,
            minutes: i64::from(out.cost.minutes).max(1),
            refusal,
            degree: out.degree,
        }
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
