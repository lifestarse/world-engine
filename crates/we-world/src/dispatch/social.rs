//! Typed facts and outcomes of the social act families in the world (spec-acts ACTS-1; s13).
//!
//! Which of its ways an act of these families goes is chosen in one place (`super::social_way`). The ones that
//! are staged are judged and resolved by the typed engine of their family: the world stages the typed facts on
//! the family adapter (`SocialFamily::stage`) right before the attempt, the adapter's hooks run the engine
//! with the pipeline's own roll, and after the attempt the world takes the typed outcome
//! (`SocialFamily::take_outcome`) and brings its rows to their owners.
//!
//! - **Play/art/faith**: always staged. Its facts are optional by design (absent = unknown, never forbids).
//!   Its partners are the people the frame names, not everybody around: s13 8.3.8 takes the partners out of
//!   the audience, and the first of them is the opponent (s13 8.3.5).
//! - **Things and exchange**: money, goods, the thing, its owner and its lock go to the world in one batch, so
//!   they change hands together or not at all (`apply_things`); debts go to the obligations. The act is
//!   judged by the stock, the purse and the prices of the place (`price_here`). A loan asked for is given by
//!   whoever is close enough and has the thing.
//! - **Knowledge**: teaching, learning and practice leave their marks at the skill of the one who learns.
//! - **Talk**: ties, moods and the deeds owed. A promise has a term (`Frame::due_days`); who keeps it by the act
//!   it names is free of it, and the obligations tell when it runs out.
//!
//! Violence goes to the fight scene and motion through the class table after the motion judge; neither is staged.
//!
//! People of the engine answer at once. A partner another controller drives is asked: the act leaves an
//! `Offer` that he sees and answers with `talk_society.accept` or `talk_society.refuse`.
//!
//! The offence of an act is told before its other rows: the thing is still the victim's then, and a wound finds
//! its offence. The mind rows of one act go as one batch under the name of the act, so each person moved
//! keeps one memory of it, weighed by the summed deltas (s07 3.3). A mood row of the play/art/faith table is an
//! ordinal step ("improve", "relieve"); `fx_mood` gives it its size. A row whose owner the world has no store or
//! no contract effect for (society records but a marriage, the other symbolic play/art/faith deltas,
//! estimates, processes, flags of an actor, a trace whose key is no `TraceKey`) is recorded as the gap
//! `world.acts.social`, never dropped silently. The outcome of an act that takes time is held
//! (`ActsExt.held_social`) and lands when the act is done; one that is broken off leaves nothing. A finished rite of
//! the dead moves the remains into the ground, under stones, into water or into the open (`do_rite`); on a pyre they
//! lie from the beginning of the act (`begin_rite`), and the fire's own laws say what is left. How long a rite takes
//! follows from the body, the ground and the hands (`crate::rites`).
//!
//! Food is matter and no count: it changes hands here as an item. A lot of a larder or a stall becomes an item before the
//! act, and a purchase at a stall is the verb `buy` (`super::free_acts`, `super::social_way`).
use super::judge_free::{note, Around, Gaps};
use super::residue::{HeldSocial, SocialEnd, Staged};
use super::social_way::ActTerms;
use super::typed::{abilities, class_key, names_resolved, usable_hands, NotStaged, StageAsk};
use crate::engine::Engine;
use crate::rites::{self, Over};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_acts::system::AttemptReport;
use we_acts::{ActFamily, Facts};
use we_acts_material::elements::{self, ElItem};
use we_acts_social::common::{Ent, MoodAxis, ReasonKey, RollCtx, SocEffect, TieAxis as SocTie};
use we_acts_social::contract::{effect_source, lower_made, lower_one, taken_of, used_material};
use we_acts_social::family::{
    lower_act, lower_trace, SocialFamily, KNOWLEDGE, MOTION, PAF, TALK, THINGS, VIOLENCE,
};
use we_acts_social::knowledge::{KCls, KFacts, KFrame, KHearer};
use we_acts_social::paf::{self, EKind, FxWhat, PafClass, PafFacts, PafFrame};
use we_acts_social::staging::Staged as SocStaged;
use we_acts_social::talk::{self, RecordKind, TActor, TCls, TFacts, TFrame, TRecipient, TWitness};
use we_acts_social::things::{
    self, HoldCap, Party, Slot, Watcher, XCls, XEnt, XFacts, XFrame, XItem, XSpecies,
};
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFrame, RoleFill, SlotUse};
use we_contracts::effect::{Effect, StoreOwner};
use we_contracts::items::{Item, ItemAt};
use we_contracts::keys::{ClassId, GoodId, SpecKey, StateKey};
use we_contracts::lump::Bed;
use we_contracts::makeup::is_food;
use we_contracts::scales::{
    EntityKind, HearLevel, ItemKind, ItemState, LangLevel, PersonSlot, PlaceSlot, RefuseReason,
    Role, SightLevel,
};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::record::EventStore;
use we_core::scale::{Degree, SkillId};
use we_core::time::Instant;
use we_mind::person::money::{food_price, goods, unit_price};
use we_mind::person::obligations::{NewObligation, ObligationKind, Owed};
use we_mind::person::ties::TieAxis;
use we_mind::EffectSource;
use we_sim::events::SimEvent;
use we_sim::state::Way;
use we_space::route::route;

/// How far apart two people are who can touch, and two who cannot, m: the daily mode keeps no positions, and an act
/// that needs a touch reads only on which side of `talk::REACH_M` they are. \[unverified\]
const TOUCHING_M: f64 = 0.5;
const APART_M: f64 = 2.0;

/// Row of the elements tables with the rates of digging, and its key for who has no tool.
const DIG_ROW: &str = "dig_pit";
const BARE_HANDS: &str = "hands";

/// What one person asks of another who has to answer himself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    /// The exchange that happens when he accepts, with its own actor (for a loan asked for: the lender).
    Things(XFrame),
    /// A deed or a tie; `record`: what is proposed, `due_min`: the minute its term ends.
    Talk {
        f: TFrame,
        record: RecordKind,
        due_min: Option<i64>,
    },
    /// The work somebody has for him who asked for it.
    Job(we_sim::work::Post),
}

/// An offer to a person whom a controller drives, open until he answers, leaves, or a day has passed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub id: u64,
    pub from: ActorId,
    pub to: ActorId,
    pub cls: ClassId,
    pub ask: Ask,
    pub made: Instant,
}

/// \[NEW\] One step of a symbolic mood row, in permille of the axis (DECISIONS.md, "One step of a
/// symbolic mood row"). s13 8.1 calls the tokens ordinal steps and leaves their size to the mind
/// spec. A step is the weakest appraisal of s07 3.3 (strength 1): the pleasure and the arousal of
/// joy, and the stress of distress. The "much" tokens are two steps. \[unverified\]
const STEP_PLEASURE: i32 = 20;
const STEP_AROUSAL: i32 = 10;
const STEP_STRESS: i32 = 10;

/// The axis and the size of a symbolic mood row, of the play/art/faith and the body-care tables
/// (`super::residue`). None = no mood axis ("omen"), or a step without a decided size ("calm",
/// "calm_if_welcome", "improve_if_welcome", "worsen" of arousal).
pub(super) fn fx_mood(key: &str, delta: &str) -> Option<(MoodAxis, i32)> {
    Some(match (key, delta) {
        ("p", "improve") => (MoodAxis::Pleasure, STEP_PLEASURE),
        ("p", "improve_much") => (MoodAxis::Pleasure, 2 * STEP_PLEASURE),
        ("p", "worsen") => (MoodAxis::Pleasure, -STEP_PLEASURE),
        ("a", "up") => (MoodAxis::Arousal, STEP_AROUSAL),
        ("a", "down") => (MoodAxis::Arousal, -STEP_AROUSAL),
        ("stress", "raise") => (MoodAxis::Stress, STEP_STRESS),
        ("stress", "relieve") => (MoodAxis::Stress, -STEP_STRESS),
        ("stress", "relieve_much") => (MoodAxis::Stress, -2 * STEP_STRESS),
        _ => return None,
    })
}

/// \[NEW\] One step of a symbolic tie row of the play/art/faith table. s13 leaves its size open; it is the least that a tie
/// can move. \[unverified\]
const STEP_TIE: i32 = 1;

/// Writes the symbolic tie rows as ties toward who did the act. Any other row, and a step without a size, stays as it is.
fn ties_toward(rows: &mut [SocEffect], actor: ActorId) {
    for e in rows {
        let SocEffect::Fx {
            who,
            what,
            key,
            delta,
        } = &*e
        else {
            continue;
        };
        let axis = SocTie::ALL.into_iter().find(|a| a.key() == key);
        let delta = match delta.as_str() {
            "up" => STEP_TIE,
            "down" => -STEP_TIE,
            _ => continue,
        };
        if let (true, Some(axis)) = (what == FxWhat::Tie.key(), axis) {
            *e = SocEffect::Tie {
                who: who.clone(),
                toward: actor,
                axis,
                delta,
            };
        }
    }
}

/// The contract effects of a row the world has an owner for; None = a gap. The lowering is the
/// family's own (`contract::lower_one`).
fn lower_soc(e: &SocEffect) -> Option<Vec<Effect>> {
    match e {
        // A tie to oneself is no tie (the contract refuses it).
        SocEffect::Tie {
            who: Ent::Actor(a),
            toward,
            ..
        } if a == toward => None,
        // An owner given up with no new one (a new owner went with the pipeline's owner change).
        SocEffect::Mood { .. } | SocEffect::Tie { .. } | SocEffect::Owner { to: None, .. } => {
            lower_one(e)
        }
        // Worn, or put in the bag: the pipeline knows the hand and where a thing is laid.
        SocEffect::Item {
            to: Ent::Actor(_),
            slot: Some(_),
            ..
        } => lower_one(e),
        // Hidden and shown again; how well it is hidden has no field in the item record.
        SocEffect::State {
            who: Ent::Item(_),
            key,
            vals,
            ..
        } if key == "hidden" && vals.is_empty() => lower_one(e),
        // What the pipeline's bare `Learn` cannot say: the fields of a fact, who told it.
        SocEffect::Known { .. } => lower_one(e),
        // A mark is practice the class table knows nothing of; a use the pipeline did not carry.
        SocEffect::SkillMark { .. } | SocEffect::SkillUsed { .. } => lower_one(e),
        SocEffect::Fx {
            who,
            what,
            key,
            delta,
        } if what == FxWhat::Mood.key() => {
            let (axis, delta) = fx_mood(key, delta)?;
            lower_one(&SocEffect::Mood {
                who: who.clone(),
                axis,
                delta,
            })
        }
        _ => None,
    }
}

/// The other party of an act (s07 3.3 "versus or target"): the opponent of a contest, else the
/// person it is done to or for, or of an exchange the one it comes from.
fn other_party(s: &SocStaged, af: &ActFrame) -> Option<PersonId> {
    if let SocStaged::Paf { f, x, .. } = s {
        if let Some(c) = paf::class(&f.cls).filter(|c| c.versus.is_some() || c.topic_skill) {
            return paf::opponent(c, f, x).and_then(ActorId::person);
        }
    }
    let me = s.actor().person();
    let source = matches!(s, SocStaged::Things { .. }).then_some(Role::Source);
    [Role::Patient, Role::Recipient]
        .into_iter()
        .chain(source)
        .filter_map(|r| person_of(&role_of(af, r)?))
        .find(|p| Some(*p) != me)
}

pub(super) fn role_of(af: &ActFrame, r: Role) -> Option<TargetRef> {
    match af.roles.get(&r) {
        Some(RoleFill::Entity(e)) => Some(e.clone()),
        _ => None,
    }
}

pub(super) fn person_of(e: &Ent) -> Option<PersonId> {
    match e {
        TargetRef::Actor(ActorId::Person(p)) => Some(*p),
        _ => None,
    }
}

/// The person a frame speaks to: its recipient, else its patient.
pub(super) fn addressee(af: &ActFrame) -> Option<PersonId> {
    [Role::Recipient, Role::Patient]
        .into_iter()
        .find_map(|r| person_of(&role_of(af, r)?))
}

/// The variant name of a social family effect (the detail of a `world.acts.social` gap).
pub(crate) fn soc_kind(e: &SocEffect) -> &'static str {
    match e {
        SocEffect::Time { .. } => "time",
        SocEffect::Wound { .. } => "wound",
        SocEffect::State { .. } => "state",
        SocEffect::Grab { .. } => "grab",
        SocEffect::Item { .. } => "item",
        SocEffect::Owner { .. } => "owner",
        SocEffect::Door { .. } => "door",
        SocEffect::Known { .. } => "known",
        SocEffect::Estimate { .. } => "estimate",
        SocEffect::Posture { .. } => "posture",
        SocEffect::Move { .. } => "move",
        SocEffect::Tie { .. } => "tie",
        SocEffect::Mood { .. } => "mood",
        SocEffect::SkillMark { .. } => "skill_mark",
        SocEffect::SkillUsed { .. } => "skill_used",
        SocEffect::Perceive { .. } => "perceive",
        SocEffect::Rehearse { .. } => "rehearse",
        SocEffect::Made { .. } => "made",
        SocEffect::Money { .. } => "money",
        SocEffect::Goods { .. } => "goods",
        SocEffect::Obligation { .. } => "obligation",
        SocEffect::Settle { .. } => "settle",
        SocEffect::Record(_) => "record",
        SocEffect::Fx { .. } => "fx",
        SocEffect::Request { .. } => "request",
        SocEffect::Need { .. } => "need",
    }
}

impl<S: EventStore> Engine<S> {
    /// Builds and stages the typed facts of a social act on `reg.social[idx]`. `stage`: the way of the act is the
    /// typed engine (`ActWay::Stage`); play/art/faith always goes it. Any other is left to the class table. An act
    /// the world cannot give typed facts for is not staged and the reason recorded.
    pub(crate) fn stage_social(
        &self,
        reg: &super::FamilyRegistry,
        idx: usize,
        ask: &StageAsk<'_>,
        af: &ActFrame,
        facts: &mut Facts,
        gaps: &mut Gaps,
    ) -> Staged {
        let (person, terms, stage) = (ask.person, ask.terms, ask.stage);
        let fam = &reg.social[idx];
        let fid = fam.id();
        let family = fid.as_str();
        let cls = class_key(&af.cls, family);
        // The social judge, cost and MET hooks know the actor only from the facts' Myself entity: they
        // find his staging by it, and on the class-table path who the buyer is. A frame that does not
        // name him has none.
        let actor = ActorId::Person(person);
        let me = TargetRef::Actor(actor);
        let state = self.open_state(&me).cloned();
        let myself = super::role_entity(
            &self.acts.catalog,
            actor,
            EntityKind::Myself,
            &me,
            state,
            None,
        );
        facts.entities.entry(me).or_insert(myself);
        if !stage && family != PAF {
            if terms.amount.is_some() {
                let about = format!("{family}.{cls}: takes no amount");
                note(gaps, "world.acts.typed", about);
            }
            return Staged::No;
        }
        let staged = match self.social_typed(family, cls, ask, af, facts) {
            Ok(s) => s,
            Err(why) => {
                note(gaps, "world.acts.typed", why);
                return Staged::No;
            }
        };
        if family == PAF && cls == rites::BURY {
            let site = self.st.people.get(person).map(|p| p.core.site);
            if site.is_some_and(|s| {
                we_sim::burial::frost_m(&self.st, &self.or, s, self.st.now).is_none()
            }) {
                note(gaps, "world.rite.frost", "how deep the ground is frozen");
            }
        }
        let target = other_party(&staged, af);
        let due_min = self.due_of(person, terms);
        let ask = match &staged {
            SocStaged::Things { f, .. } => Some(Box::new(Ask::Things(f.clone()))),
            SocStaged::Talk { f, .. } => {
                let record = talk::class(f.cls).record.unwrap_or(RecordKind::Proposal);
                Some(Box::new(Ask::Talk {
                    f: f.clone(),
                    record,
                    due_min,
                }))
            }
            _ => None,
        };
        match fam.stage(staged) {
            Ok(_) => Staged::Social {
                idx,
                target,
                ask,
                due_min,
            },
            Err(e) => {
                note(gaps, "world.acts.stage", e);
                Staged::No
            }
        }
    }

    /// The minute a term of an act of `person` ends, from now on his clock. None = no term was named.
    fn due_of(&self, person: PersonId, terms: &ActTerms) -> Option<i64> {
        let days = i64::from(terms.due_days.filter(|d| *d > 0)?);
        let day = i64::from(self.st.clock_of(person).day_minutes());
        Some(
            self.st
                .now
                .minute()
                .0
                .saturating_add(days.saturating_mul(day)),
        )
    }

    fn social_typed(
        &self,
        family: &str,
        cls: &str,
        ask: &StageAsk<'_>,
        af: &ActFrame,
        facts: &Facts,
    ) -> Result<SocStaged, NotStaged> {
        let (person, step_s, terms) = (ask.person, ask.step_s, ask.terms);
        names_resolved(af)?;
        let n = we_acts_material::route::next_act_n(&self.st.acts);
        let roll = |fam: &str, other: Option<Ent>| {
            RollCtx::new(
                fam,
                cls,
                ActorId::Person(person),
                other,
                self.st.now.total_ms(),
                n,
            )
        };
        match family {
            PAF if terms.amount.is_some() => Err(format!("{PAF}.{cls}: takes no amount")),
            PAF => {
                let (f, x) = self.paf_typed(person, cls, af, facts, step_s)?;
                let roll = roll(PAF, f.patient.clone());
                Ok(SocStaged::Paf { f, x, roll })
            }
            THINGS => {
                let (f, x) = self.things_typed(cls, ask, af, facts)?;
                let roll = roll(THINGS, role_of(af, Role::Patient));
                Ok(SocStaged::Things { f, x, roll })
            }
            KNOWLEDGE if terms.amount.is_some() => {
                Err(format!("{KNOWLEDGE}.{cls}: takes no amount"))
            }
            KNOWLEDGE => {
                let (f, x) = self.knowledge_typed(person, cls, af, facts, step_s, terms)?;
                let roll = roll(KNOWLEDGE, f.recipient.map(Ent::Actor));
                Ok(SocStaged::Knowledge {
                    f,
                    x,
                    roll,
                    fraction: 1.0,
                })
            }
            TALK => {
                let (f, x) = self.talk_typed(person, cls, af, facts, step_s, terms)?;
                let roll = roll(TALK, f.recipient.map(Ent::Actor));
                Ok(SocStaged::Talk { f, x, roll })
            }
            MOTION | VIOLENCE => Err(format!("{family}.{cls}: not staged, see act_way")),
            other => Err(format!(
                "{other}.{cls}: typed facts of this family are not built"
            )),
        }
    }

    /// The skill levels of a person as his sheet has them. Empty = no body, or stored data that make no sheet (the
    /// attempt reports that).
    pub(super) fn skills_of(&self, p: PersonId) -> BTreeMap<SkillId, u8> {
        match we_sim::action::sheet_of(&self.st, &self.or, p, self.st.now) {
            Ok(Some(s)) => s.memory.skills,
            _ => BTreeMap::new(),
        }
    }

    /// How `a` sees `b` now (-100..=100), from the base of their kinship on.
    fn tie_of(&self, a: PersonId, b: PersonId, axis: TieAxis) -> i32 {
        let bases = we_sim::kin::pair_bases(&self.st, a, b);
        let day_min = self.st.clock_of(a).day_minutes();
        i32::from(self.st.ties.value(
            a,
            b,
            axis,
            self.st.now.minute().0,
            &bases,
            day_min,
            &self.or.mind.ties,
        ))
    }

    /// The fair price of a unit of a household good at a site. None = no price is known for it.
    pub(crate) fn price_here(&self, site: SiteId, g: &GoodId) -> Option<u32> {
        let prices = we_sim::prices::site_prices(&self.st, &self.or, site, self.st.now)?;
        u32::try_from(unit_price(g, prices).ok()?.0).ok()
    }

    /// The typed frame and facts of an exchange (s13 6). With a thing as patient the amount is its price; with a
    /// good it is a count of it; with neither it is money.
    fn things_typed(
        &self,
        cls: &str,
        ask: &StageAsk<'_>,
        af: &ActFrame,
        facts: &Facts,
    ) -> Result<(XFrame, XFacts), NotStaged> {
        let (person, terms) = (ask.person, ask.terms);
        let Some(key) = XCls::from_key(cls) else {
            return Err(format!("{THINGS}.{cls}: not a class of the things table"));
        };
        let me = ActorId::Person(person);
        let ent = |r: Role| match role_of(af, r)? {
            TargetRef::Item(i) => Some(XEnt::Item(i)),
            TargetRef::Place(p) => Some(XEnt::Place(p)),
            TargetRef::Door(d) => Some(XEnt::Door(d)),
            TargetRef::Actor(a) => Some(XEnt::Person(a)),
            _ => None,
        };
        let mut f = XFrame::new(key, me);
        f.instrument = ent(Role::Instrument);
        f.material = ent(Role::Material);
        f.source = ent(Role::Source);
        f.destination = ent(Role::Destination);
        let to = match role_of(af, Role::Recipient) {
            Some(TargetRef::Actor(a)) => Some(a),
            _ => None,
        };
        let from = match &f.source {
            Some(XEnt::Person(a)) if matches!(key, XCls::Buy | XCls::Borrow) => Some(*a),
            _ => None,
        };
        f.recipient = to.or(from).into_iter().collect();
        // The engine asks the source of a purchase: who is only named as the recipient is it.
        if key == XCls::Buy && !matches!(f.source, Some(XEnt::Person(_))) {
            f.source = f.recipient.first().map(|a| XEnt::Person(*a));
        }
        f.patient = ent(Role::Patient).into_iter().collect();
        if let Some(q) = &terms.amount {
            let Some(n) = q.count() else {
                return Err(format!(
                    "{THINGS}.{cls}: an amount is a number of pieces or coins"
                ));
            };
            f.amount = Some(n);
            match &q.good {
                Some(g) if is_food(g.as_str()) => {
                    return Err(format!(
                        "{THINGS}.{cls}: {} is a thing one takes in the hand, no count",
                        g.as_str()
                    ))
                }
                Some(g) if f.patient.is_empty() => f.patient.push(XEnt::Counted(g.clone())),
                Some(g) => {
                    return Err(format!(
                        "{THINGS}.{cls}: {} and another thing named at once",
                        g.as_str()
                    ))
                }
                None if f.patient.is_empty() && key != XCls::Pay => f.patient.push(XEnt::Cash),
                None => {}
            }
        }
        let mut x = self.things_facts(person, facts, ask.around)?;
        self.price_food(person, &f, &mut x);
        Ok((f, x))
    }

    /// The price of the food an exchange names, by the weight of the very piece.
    fn price_food(&self, person: PersonId, f: &XFrame, x: &mut XFacts) {
        let Some(site) = self.st.people.get(person).map(|p| p.core.site) else {
            return;
        };
        for e in f.patient.iter().chain(&f.material) {
            let XEnt::Item(i) = e else { continue };
            let Some(it) = self.st.items.get(*i).filter(|it| is_food(it.spec.as_str())) else {
                continue;
            };
            let prices = we_sim::prices::site_prices(&self.st, &self.or, site, self.st.now);
            // What the market does not sell has no price.
            let price = prices.and_then(|p| food_price(&it.spec, grams_of(it), p).ok());
            if let Some(price) = price.and_then(|p| u32::try_from(p.0).ok()) {
                x.prices.entry(it.spec.to_string()).or_insert(price);
            }
        }
    }

    /// What a person knows and has for an exchange here: what is around him (`exchange_at`), and his own body and eyes as
    /// `facts` have them. `around`: what was found for him already, when he weighs many acts at once.
    fn things_facts(
        &self,
        person: PersonId,
        facts: &Facts,
        around: Option<&Around>,
    ) -> Result<XFacts, NotStaged> {
        let here = facts.place.id;
        let found = around.map(|a| a.get_or_init(|| (here, self.exchange_at(person, here))));
        let mut x = match found {
            Some((at, x)) if *at == here => x.clone()?,
            _ => self.exchange_at(person, here)?,
        };
        let sp = &facts.species;
        x.species = XSpecies {
            hands: sp.hands,
            mouth: sp.mouth,
            fine: sp.fine,
            speech: sp.speech,
            trade: sp.speech,
        };
        x.awake = facts.body.conscious && !facts.body.asleep;
        x.lux = facts.place.lux.or_else(|| self.act_lux(person));
        x.inside = facts.place.indoors;
        x.wet = facts.place.rain;
        x.manual = facts.manual_factor();
        x.visible
            .extend(self.seen_items(facts).iter().map(|s| s.item.id));
        x.known = x.visible.clone();
        Ok(x)
    }

    /// The part of the facts of an exchange that hangs on the world alone, for a person at a place: the things on him and on
    /// everybody present, those lying there, purses, stocks, debts, prices, and who of the others looks on.
    fn exchange_at(&self, person: PersonId, here: Option<PlaceId>) -> Result<XFacts, NotStaged> {
        let (me, now) = (ActorId::Person(person), self.st.now);
        let mut x = XFacts::new(me);
        x.place = here;
        x.minute = now.minute().0;
        x.present = here
            .map(|p| we_sim::agents::people_at(&self.st, p, now))
            .unwrap_or_default()
            .into_iter()
            .map(ActorId::Person)
            .collect();
        x.present.retain(|a| *a != me && self.lives(*a));
        x.asleep = x
            .present
            .iter()
            .copied()
            .filter(|a| !self.attends(*a))
            .collect();

        // The things: on people, at the place, and what lies in either.
        let mut roots: Vec<&we_contracts::items::Item> = self.st.items.on(me);
        for a in &x.present {
            roots.extend(self.st.items.on(*a));
        }
        roots.extend(here.map(|p| self.st.items.at_place(p)).unwrap_or_default());
        let contents = self.st.items.contents();
        while let Some(it) = roots.pop() {
            if x.items.contains_key(&it.id) {
                continue;
            }
            roots.extend(contents.get(&it.id).into_iter().flatten());
            let (slot, holder) = match &it.at {
                ItemAt::Person { slot, holder } => (
                    match slot {
                        PersonSlot::Hand => Slot::Hand,
                        PersonSlot::Belt => Slot::Belt,
                        PersonSlot::Sheath => Slot::Sheath,
                        PersonSlot::Bag => Slot::Bag,
                        PersonSlot::Worn => Slot::Worn,
                        PersonSlot::Back => Slot::Back,
                    },
                    Ent::Actor(*holder),
                ),
                ItemAt::Place {
                    slot: PlaceSlot::Place,
                    holder,
                    ..
                } => (Slot::Place, Ent::Place(*holder)),
                ItemAt::Place {
                    slot: PlaceSlot::Transport,
                    holder,
                    ..
                } => (Slot::Transport, Ent::Place(*holder)),
                ItemAt::In { container } => (Slot::In, Ent::Item(*container)),
            };
            let spec = it.spec.as_str();
            let mut row = XItem::new(
                spec,
                it.kind,
                slot,
                holder.clone(),
                we_space::items::load_kg(it),
            );
            if it.kind == ItemKind::Container {
                row = row.as_container();
                if let Some(k) = self
                    .open_state(&Ent::Item(it.id))
                    .map(StateKey::as_str)
                    .filter(|k| matches!(*k, "open" | "closed"))
                {
                    x.store.open.insert(it.id, k == "open");
                }
            }
            row.owner = it.owner;
            row.size = Some(it.size);
            row.grips = it.grips;
            row.hidden = it.hidden;
            row.broken = it.state == ItemState::Broken;
            row.key_for = we_space::doors::item_keys_from_specs([spec])
                .first()
                .map(|i| Ent::Item(*i));
            if self.st.locked.contains(&it.id) {
                x.store.locked.insert(it.id, true);
            }
            if holder == Ent::Actor(me)
                || (matches!(slot, Slot::Place | Slot::Transport) && !it.hidden)
            {
                x.visible.insert(it.id);
            }
            x.items.insert(it.id, row);
        }

        let g = self.or.gravity_ms2();
        for a in std::iter::once(me).chain(x.present.iter().copied()) {
            let Some((p, who)) = a.person().and_then(|p| Some((p, self.st.people.get(p)?))) else {
                continue;
            };
            let stock = who
                .econ
                .stock
                .0
                .iter()
                .map(|(g, n)| (g.to_string(), *n))
                .collect();
            x.things.insert(a, stock);
            x.cash.insert(
                a,
                u32::try_from(who.econ.wallet.cash.0.max(0)).unwrap_or(u32::MAX),
            );
            if let Some(b) = &who.body {
                let lim = b.hold_limits(g, &self.st.step_ctx(p, now), &self.or.body);
                x.hold.insert(
                    a,
                    HoldCap {
                        max_kg: lim.carry_kg,
                        grips: lim.hands,
                    },
                );
            }
            let trade = self
                .skills_of(p)
                .get(&SkillId::PERSUASION)
                .copied()
                .unwrap_or(0);
            if a == me {
                x.trade_skill = trade;
            } else {
                x.parties.insert(
                    a,
                    Party {
                        agent: self.driven(p),
                        agreed: false,
                        generosity: 0.0,
                        trade_skill: trade,
                        trust: self.tie_of(p, person, TieAxis::Trust),
                    },
                );
            }
        }
        if let Some(site) = self.st.people.get(person).map(|p| p.core.site) {
            for g in [goods::SOAP, goods::WATER] {
                if let Some(price) = self.price_here(site, &we_mind::person::money::good(g)) {
                    x.prices.insert(g.to_string(), price);
                }
            }
        }
        for o in self.st.obligations.open_of(person) {
            let good = match &o.what {
                Owed::Cash => None,
                Owed::Good(g) => Some(g.to_string()),
                Owed::Food { spec, .. } => Some(spec.to_string()),
                Owed::Deed(_) => continue,
            };
            x.debts.push(things::Debt {
                debtor: ActorId::Person(o.debtor),
                creditor: ActorId::Person(o.creditor),
                good,
                amount: o.owed(),
            });
        }
        let seeing = self.observers_daily(me, now);
        x.watchers = seeing
            .iter()
            .map(|o| Watcher {
                id: o.observer,
                sees: o.seen > SightLevel::None,
            })
            .collect();

        let reaction = self
            .st
            .people
            .get(person)
            .and_then(|p| p.body.as_ref())
            .map_or(f64::INFINITY, |b| {
                crate::stage::reaction_ms(
                    b.caps(&self.st.step_ctx(person, now), &self.or.body)
                        .reaction,
                )
            });
        let ground = we_body::locomotion::MoveEnv::default();
        let Some(port) =
            we_links::timing::PersonTiming::new(&self.st, &self.or, me, now, &ground, reaction)
        else {
            return Err(format!("{THINGS}: nobody can time the hands of {person:?}"));
        };
        x.timing = things::timing(&port, me);
        Ok(x)
    }

    /// The typed frame and facts of teaching, learning and practice (s13 5): the topic is the name of a skill, the
    /// other is the pupil or the teacher.
    fn knowledge_typed(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &Facts,
        step_s: Option<f64>,
        terms: &ActTerms,
    ) -> Result<(KFrame, KFacts), NotStaged> {
        let Some(key) = KCls::from_key(cls) else {
            return Err(format!(
                "{KNOWLEDGE}.{cls}: not a class of the knowledge table"
            ));
        };
        let me = ActorId::Person(person);
        let langs = |p: PersonId| -> Vec<(String, LangLevel)> {
            self.st
                .people
                .get(p)
                .map(|x| {
                    x.langs
                        .iter()
                        .map(|l| (l.lang.to_string(), l.level))
                        .collect()
                })
                .unwrap_or_default()
        };
        let native = |v: &[(String, LangLevel)]| {
            v.iter()
                .find(|l| l.1 == LangLevel::Native)
                .map(|l| l.0.clone())
                .unwrap_or_default()
        };
        let mut x = KFacts::human(me);
        let (sp, b) = (&facts.species, &facts.body);
        x.species.hands = Some(sp.hands);
        x.species.fine = Some(sp.fine);
        x.species.speech = Some(sp.speech);
        x.body.conscious = b.conscious;
        x.body.asleep = b.asleep;
        x.body.free_hands = usable_hands(af, facts);
        x.body.tempo = facts.tempo();
        x.body.cold_hands = b.cold_hands;
        x.body.hurt_hands = b.hurt_hands;
        x.body.lift_kg = b.lift_kg;
        x.body.vision = None;
        x.place.id = facts.place.id;
        x.place.lux_ok = Some(facts.place.lux_ok);
        x.place.indoors = facts.place.indoors;
        x.skills = self.skills_of(person);
        let mine = langs(person);
        x.mind.literacy = None;
        x.mind.native = native(&mine);
        x.mind.langs = Some(mine);
        x.sky = None;
        if let Some(s) = step_s {
            x.step_s = s;
        }
        let other = addressee(af).filter(|p| *p != person);
        x.recipient = other.map(|p| {
            let id = ActorId::Person(p);
            let known = langs(p);
            KHearer {
                id,
                present: self.beside(person, p),
                seen: true,
                hears: self.attends(id).then_some(HearLevel::Words),
                native: native(&known),
                langs: known,
                skills: self.skills_of(p),
            }
        });
        let mut f = KFrame::new(key, me);
        f.topic = terms.topic.clone();
        f.recipient = other.map(ActorId::Person);
        Ok((f, x))
    }

    /// Whether two people are at one place now.
    fn beside(&self, a: PersonId, b: PersonId) -> bool {
        self.here_now(a)
            .is_some_and(|x| self.here_now(b) == Some(x))
    }

    /// The typed frame and facts of a talk act (s13 7): the ties of the one it is for, who hears it, and the offer
    /// it answers.
    fn talk_typed(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &Facts,
        step_s: Option<f64>,
        terms: &ActTerms,
    ) -> Result<(TFrame, TFacts), NotStaged> {
        let Some(key) = TCls::from_key(cls) else {
            return Err(format!("{TALK}.{cls}: not a class of the talk table"));
        };
        let amount = match &terms.amount {
            None => None,
            Some(q) if q.good.is_none() && q.count().is_some() => q.count(),
            Some(_) => return Err(format!("{TALK}.{cls}: an amount is a sum of money")),
        };
        let me = ActorId::Person(person);
        let (sp, b) = (&facts.species, &facts.body);
        let dry = b.posture != we_contracts::scales::CoarsePosture::InWater;
        let mut a = TActor::person(me);
        a.conscious = b.conscious && !b.asleep;
        a.speech = None;
        a.speaks = sp.speech;
        a.voice = sp.voice && dry;
        a.air = dry;
        a.mouth = sp.mouth;
        a.hands_free = usable_hands(af, facts);
        a.arms = b.slots.as_ref().map_or(sp.hands, |v| {
            v.iter()
                .filter(|s| s.kind.is_hand() && s.state != SlotUse::Lost)
                .count() as u8
        });
        a.mobile = b.speed_m_s.is_none_or(|v| v > 0.0);
        let on_me = self.st.items.on(me);
        let in_hand = |it: &&we_contracts::items::Item| {
            matches!(
                it.at,
                ItemAt::Person {
                    slot: PersonSlot::Hand,
                    ..
                }
            )
        };
        a.held = on_me
            .into_iter()
            .filter(in_hand)
            .map(|it| Ent::Item(it.id))
            .collect();
        let mut x = TFacts::new(a);
        x.pace = facts.tempo();
        x.place = facts.place.id;
        if let Some(s) = step_s {
            x.step_s = s;
        }
        // Two people are married by their word before each other: no custom here asks for more. \[unverified\]
        x.rite = true;
        // An answer goes to whoever made the offer.
        let offer = matches!(key, TCls::Accept | TCls::Refuse | TCls::Obey)
            .then(|| self.open_offer(me, addressee(af).map(ActorId::Person)))
            .flatten();
        let other = addressee(af)
            .or_else(|| offer?.from.person())
            .filter(|p| *p != person);
        x.recipient = other.map(|p| {
            let id = ActorId::Person(p);
            let near = facts.entities.get(&Ent::Actor(id)).is_none_or(|e| e.reach);
            let awake = self.attends(id);
            // A post was offered where he asked for work: he takes it without going there again.
            let posted = offer.is_some_and(|o| matches!(o.ask, Ask::Job(_)));
            let near = near || posted;
            let awake = awake || posted;
            TRecipient {
                present: posted || self.beside(person, p),
                dist_m: if near { TOUCHING_M } else { APART_M },
                hears: Some(if awake {
                    HearLevel::Words
                } else {
                    HearLevel::None
                }),
                sees: awake,
                agent: self.driven(p),
                close: self.tie_of(p, person, TieAxis::Close),
                trust: self.tie_of(p, person, TieAxis::Trust),
                conscious: awake,
                alive: self.lives(id),
                kin: we_sim::kin::pair_bases(&self.st, p, person).contains_key(&(p, person)),
                employed: false,
                ..TRecipient::near(id)
            }
        });
        let around = facts
            .place
            .id
            .map(|p| self.who_is_at(p))
            .unwrap_or_default();
        x.audience = around
            .into_iter()
            .map(ActorId::Person)
            .filter(|a| *a != me && a.person() != other && self.attends(*a))
            .map(|id| TWitness {
                id,
                hears: Some(HearLevel::Words),
                sees: true,
            })
            .collect();
        if let Some(o) = offer {
            let (record, topic) = match &o.ask {
                Ask::Talk { f, record, .. } => (Some(*record), f.topic.clone()),
                Ask::Things(_) | Ask::Job(_) => (None, None),
            };
            x.pending = Some(talk::Pending {
                id: o.id,
                cls: offered_class(&o.cls),
                proposal: record,
                from: o.from,
                to: o.to,
                topic,
                authority: false,
            });
        }
        let mut f = TFrame::new(key, me, other.map(ActorId::Person));
        f.topic = terms.topic.clone();
        f.amount = amount;
        Ok((f, x))
    }

    /// Typed facts of a play/art/faith act (s13 9): the abilities of the species ([`abilities`];
    /// the judge reads missing ones as a human's), the body flags and usable hands, what the act
    /// sees with its kinds and owners, the partners (`partners_of`) and the people who watch, the
    /// local day, and the customs of the faith of the country. The props of things in the family's own
    /// vocabulary ("sacred", "playable") and bans are not in the world and stay unknown.
    fn paf_typed(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &Facts,
        step_s: Option<f64>,
    ) -> Result<(PafFrame, PafFacts), NotStaged> {
        let Some(class) = paf::class(cls) else {
            return Err(format!(
                "{PAF}.{cls}: not a class of the play/art/faith table"
            ));
        };
        let me = ActorId::Person(person);
        let mut f = PafFrame::new(cls, me);
        f.patient = role_of(af, Role::Patient);
        f.instrument = role_of(af, Role::Instrument);
        f.material = role_of(af, Role::Material);
        f.source = role_of(af, Role::Source);
        f.destination = role_of(af, Role::Destination);
        f.recipient = match role_of(af, Role::Recipient) {
            Some(TargetRef::Actor(a)) => Some(a),
            Some(other) => {
                return Err(format!(
                    "{PAF}.{cls}: the recipient {other:?} is not an actor"
                ))
            }
            None => None,
        };
        // The way he wants it done, by its name ("cremate").
        f.manner = match af.roles.get(&Role::Topic) {
            Some(RoleFill::Text(t)) if class.variants.contains_key(t.as_str()) => Some(t.clone()),
            _ => None,
        };
        let have = abilities(&facts.species);
        let site = self
            .st
            .people
            .get(person)
            .and_then(|p| self.st.sites.get(p.core.site));
        let year =
            site.and_then(|s| crate::stage::year_at(&self.or, self.st.epoch, s.lon, self.st.now));
        // The customs of the faith of his country, with its feasts over the year of the planet.
        let lives_in = self.st.people.get(person).map(|p| p.core.site);
        let customs = lives_in.and_then(|s| rites::customs_at(&self.st, &self.or, s));
        let mut x = PafFacts {
            customs,
            caps: Some(
                paf::Caps::ALL
                    .iter()
                    .copied()
                    .filter(|c| have.contains(c.key()))
                    .collect(),
            ),
            flags: self.known_flags(person, facts),
            hands_free: Some(usable_hands(af, facts)),
            visible: Some(Self::visible_of(facts)),
            place_id: facts.place.id,
            tempo: facts.tempo(),
            day_min: self.st.step_ctx(person, self.st.now).day_min,
            year_days: year.map(|y| y.0),
            year_frac: year.map(|y| y.1),
            ..PafFacts::default()
        };
        if let Some(s) = step_s {
            x.step_min = s / 60.0;
        }
        for (id, e) in &facts.entities {
            let kind = match (e.kind, id) {
                (EntityKind::Person | EntityKind::Myself, TargetRef::Actor(ActorId::Person(p))) => {
                    if self.st.people.get(*p).is_some_and(|q| q.core.alive) {
                        EKind::Person
                    } else {
                        EKind::Corpse
                    }
                }
                (EntityKind::Person | EntityKind::Myself, _) => EKind::Person,
                (EntityKind::Beast, _) => EKind::Beast,
                (EntityKind::Place, _) => EKind::Place,
                _ if self.dead_in(id).is_some() => EKind::Corpse,
                (
                    EntityKind::Thing | EntityKind::Substance | EntityKind::Part | EntityKind::Text,
                    _,
                ) => EKind::Thing,
            };
            x.kinds.insert(id.clone(), kind);
            if let Some(o) = e.owner {
                x.owners.insert(id.clone(), o);
            }
        }
        if let Some(e) = &f.patient {
            let dead = person_of(e).filter(|p| !self.lives(ActorId::Person(*p)));
            let near = match dead.map(|p| we_sim::remains::remains_of(&self.st, p)) {
                // The dead are where what is left of them is.
                Some(left) => left
                    .and_then(|i| self.st.items.get(i))
                    .is_some_and(|it| self.item_reach(me, it, None, facts.place.id)),
                None => facts.entity(e).is_some_and(|e| e.reach || e.held),
            };
            x.flags.insert("patient_near".into(), near);
        }
        x.place = Some(self.paf_place(facts));
        // The engine takes the partners out of the audience itself (`paf::resolve`).
        x.audience = facts.place.id.map(|here| {
            let there = self.who_is_at(here).into_iter().map(ActorId::Person);
            there
                .filter(|a| *a != me && self.attends(*a))
                .collect::<Vec<_>>()
        });
        x.partners = self.partners_of(class, &f, x.audience.as_deref());
        // The engine counts the recipient of the frame as a partner whatever the list says, so a dead
        // one leaves the frame too. The list is made first: an act that names a dead man names
        // somebody, and is not done with whoever is around instead.
        f.recipient = f.recipient.filter(|a| self.lives(*a));
        // So does a dead patient of an act that needs a partner and is done to nobody: there the
        // patient is only another name of the partner. Any other act keeps him (a burial).
        if class.patient == paf::PatientKind::None && class.needs.iter().any(|n| n == "partner") {
            f.patient = f
                .patient
                .filter(|e| self.dead_in(e).is_none())
                .filter(|e| !matches!(e, Ent::Actor(a) if !self.lives(*a)));
        }
        if class.name == rites::BURY {
            self.ask_ground(person, class, &mut f, &mut x);
        }
        Ok((f, x))
    }

    /// Asks the matter how the burial can be done: the way he named, else the first way of custom that the ground, the
    /// tool and the hands allow (`rites::need_over`), and how long it takes them. When none does, the act is refused for
    /// what the first one lacks.
    fn ask_ground(&self, person: PersonId, class: &PafClass, f: &mut PafFrame, x: &mut PafFacts) {
        let body = f.patient.as_ref().and_then(|e| self.remains_named(e));
        let body = body.and_then(|i| self.st.items.get(i));
        let (Some(here), Some(it)) = (x.place_id, body) else {
            return;
        };
        let (Some(lump), Some(site)) = (
            it.lump.as_ref(),
            self.st.people.get(person).map(|p| p.core.site),
        ) else {
            return;
        };
        let me = ActorId::Person(person);
        let helpers = x.partners.iter().flatten().filter(|a| **a != me).count();
        let hands = (1 + helpers).min(we_sim::burial::most_hands(lump.kg())) as u32;
        let tool = self.dig_tool(me, here, f.instrument.as_ref());
        let asked = place_named(f);
        let ways: Vec<Way> = match (&f.manner, &x.customs) {
            (Some(m), _) => rites::way_of(m).into_iter().collect(),
            (None, Some(c)) if !c.burial.is_empty() => {
                c.burial.iter().filter_map(|m| rites::way_of(m)).collect()
            }
            _ => rites::WAYS.to_vec(),
        };
        let mut lacks = None;
        for way in ways {
            let done = self.rite_need(site, way, here, asked, lump, &tool, hands);
            match done {
                Ok(need) => {
                    f.manner = Some(rites::mode_of(way).to_string());
                    x.work_min = Some(need.hours * 60.0 / f64::from(hands));
                    if let (Some(v), Some(p)) = (variant(class, way), x.place.as_mut()) {
                        // He goes there with the body.
                        p.extend(v.place.iter().cloned());
                    }
                    return;
                }
                Err(what) => {
                    lacks.get_or_insert((way, what));
                }
            }
        }
        let Some((way, what)) = lacks else { return };
        f.manner = Some(rites::mode_of(way).to_string());
        let v = variant(class, way);
        if v.is_some_and(|v| !v.material.is_empty()) && what != "hands" {
            f.material = None;
            x.have = Some(Default::default());
        }
        if let (Some(v), Some(p)) = (v, x.place.as_mut()) {
            p.retain(|prop| !v.place.contains(prop));
        }
        // Too few to move the body. A class that does not ask for strength still cannot be done on what is out of reach.
        if what == "hands" {
            x.flags.insert("can_lift".into(), false);
            x.flags.insert("patient_near".into(), false);
        }
    }

    /// \[NEW\] How many minutes it takes a person alone to lay the dead body `item` away from where he is, by the first
    /// way of custom that the ground, his tool and his strength allow (`ask_ground`). None = he cannot.
    pub(crate) fn burial_minutes(&self, person: PersonId, item: ItemId) -> Option<f64> {
        let me = ActorId::Person(person);
        let here = self.here_now(person)?;
        let lump = self.st.items.get(item)?.lump.as_ref()?;
        let site = self.st.people.get(person)?.core.site;
        let tool = self.dig_tool(me, here, None);
        let customs = rites::customs_at(&self.st, &self.or, site);
        let ways: Vec<Way> = match customs {
            Some(c) if !c.burial.is_empty() => {
                c.burial.iter().filter_map(|m| rites::way_of(m)).collect()
            }
            _ => rites::WAYS.to_vec(),
        };
        ways.into_iter().find_map(|way| {
            let need = self.rite_need(site, way, here, None, lump, &tool, 1);
            need.ok().map(|n| n.hours * 60.0)
        })
    }

    /// What a way needs that is begun at `here`, with the carrying to the place where it can be done.
    #[allow(clippy::too_many_arguments)]
    fn rite_need(
        &self,
        site: SiteId,
        way: Way,
        here: PlaceId,
        asked: Option<PlaceId>,
        lump: &we_contracts::lump::Lump,
        tool: &str,
        hands: u32,
    ) -> Result<we_sim::oracles::RiteNeed, &'static str> {
        let from = asked.filter(|_| way != Way::Cremate).unwrap_or(here);
        let to = self.rite_place(site, way, from).ok_or("open")?;
        let mut ground = self.ground_now(to, self.st.now);
        // He lays the body on a fire that burns; its fuel was brought when it was laid.
        if way == Way::Cremate {
            ground.wood = self.lit_fire_at(Some(to)).is_some();
        }
        let graph = &self.graphs.get(&site).ok_or("open")?.graph;
        let over = Over {
            body_m: route(graph, here, to, &Default::default())
                .metres_hi
                .ok_or("open")?,
            wood_m: None,
        };
        rites::need_over(way, lump.kg(), &ground, tool, hands, over)
    }

    /// The key of the rates of digging for the best tool he has with him or that lies at the place; only for the one he
    /// named, when he named one.
    fn dig_tool(&self, me: ActorId, here: PlaceId, named: Option<&Ent>) -> String {
        let rates = elements::data().world.work.get(DIG_ROW);
        let mut near: Vec<&Item> = match named {
            Some(Ent::Item(i)) => self.st.items.get(*i).into_iter().collect(),
            _ => {
                let mut v = self.st.items.carried(me);
                v.extend(
                    self.st
                        .items
                        .at_place(here)
                        .into_iter()
                        .filter(|i| !i.hidden),
                );
                v
            }
        };
        near.retain(|it| it.state != ItemState::Broken);
        let rate = |tag: &str| rates.and_then(|r| r.rate_m3_h.get(tag)).copied();
        let tags = near.into_iter().flat_map(|it| {
            ElItem::of(
                Ent::Item(it.id),
                it.spec.as_str(),
                Some(it.kind.key()),
                it.mass_kg,
            )
            .tags
        });
        let best = tags
            .chain([BARE_HANDS.to_string()])
            .filter_map(|t| Some((rate(&t)?, t)))
            .max_by(|(a, x), (b, y)| a.total_cmp(b).then(y.cmp(x)));
        best.map_or_else(|| BARE_HANDS.to_string(), |(_, t)| t)
    }

    /// The partners of a play/art/faith act: the living people the frame names, the recipient
    /// before the patient, so that a challenged person is the opponent whoever else is around. An
    /// act that cannot be done alone (s13 8.3.4 "partner") and names nobody is done with the
    /// people who attend. Any other act that names nobody has no known partner (None), and who
    /// is around only watches.
    fn partners_of(
        &self,
        class: &PafClass,
        f: &PafFrame,
        attending: Option<&[ActorId]>,
    ) -> Option<Vec<ActorId>> {
        let patient = f
            .patient
            .as_ref()
            .and_then(|e| person_of(e).or_else(|| self.dead_in(e)))
            .map(ActorId::Person);
        let mut named: Vec<ActorId> = f
            .recipient
            .into_iter()
            .chain(patient)
            .filter(|a| *a != f.actor)
            .collect();
        if !named.is_empty() {
            named.dedup();
            named.retain(|a| self.lives(*a));
            return Some(named);
        }
        if class.needs.iter().any(|n| n == "partner") {
            return attending.map(|v| v.iter().copied().filter(|a| a.person().is_some()).collect());
        }
        None
    }

    /// The place of an act in the words of the family: what the catalogue says of it, room to move, and a grave where
    /// somebody lies in the ground.
    fn paf_place(&self, facts: &Facts) -> std::collections::BTreeSet<String> {
        let mut out: std::collections::BTreeSet<String> = facts
            .place
            .props
            .iter()
            .map(|p| p.as_str().to_string())
            .collect();
        if out.contains("open") || out.contains("floor") {
            out.insert("open_space".into());
        }
        let lies = facts.place.id.map(|p| self.st.items.at_place(p));
        let grave = lies.unwrap_or_default().into_iter().any(|it| {
            it.hidden
                && it.lump.as_ref().is_some_and(|l| {
                    l.bed != Bed::Open && l.was.as_ref().is_some_and(|w| w.person.is_some())
                })
        });
        if grave {
            out.insert("grave".into());
        }
        out
    }

    /// The thing a dead person became, by himself or by that thing.
    fn remains_named(&self, e: &Ent) -> Option<ItemId> {
        let id = match e {
            Ent::Item(i) => Some(*i),
            e => person_of(e).and_then(|p| we_sim::remains::remains_of(&self.st, p)),
        };
        id.filter(|i| self.st.items.get(*i).is_some())
    }

    /// The dead person whose matter a thing is.
    fn dead_in(&self, e: &Ent) -> Option<PersonId> {
        let Ent::Item(i) = e else { return None };
        self.st.items.get(*i)?.lump.as_ref()?.was.as_ref()?.person
    }

    /// Whether an actor is alive as far as the world knows: a person by his record, a beast at a
    /// place is taken to be.
    pub(super) fn lives(&self, a: ActorId) -> bool {
        a.person()
            .is_none_or(|p| self.st.people.get(p).is_some_and(|q| q.core.alive))
    }

    /// Whether somebody at the place can watch or join in: alive, conscious and not asleep. A
    /// person whose body is not modelled yet, or a beast, is taken to be awake.
    pub(super) fn attends(&self, a: ActorId) -> bool {
        self.lives(a)
            && a.person()
                .and_then(|p| self.st.people.get(p)?.body.as_ref())
                .is_none_or(|b| b.vit.conscious() && !b.asleep())
    }

    /// After the attempt of a staged social act: drops a staging the pipeline refused before the
    /// outcome hook, with the gap of an act nobody timed (DECISIONS 64), and brings the typed outcome
    /// to the world's stores, or holds it until an act that takes time is done. `target`: the other party,
    /// `asked`: what was asked of him and the term (`Staged::Social`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn settle_social(
        &mut self,
        fam: &SocialFamily,
        actor: ActorId,
        target: Option<PersonId>,
        (ask, due_min): (Option<Box<Ask>>, Option<i64>),
        cls: &ClassId,
        report: &AttemptReport,
        at: Instant,
    ) -> SocialEnd {
        // Left over when the pipeline refused the act before the outcome hook.
        let left = fam.unstage(actor, cls);
        if let Some(g) = left.as_ref().and_then(SocStaged::gap) {
            self.gap(
                "world.acts.social",
                format!("{}:gap:{}", cls.as_str(), g.what),
            );
        }
        let Some(run) = fam.take_outcome(actor, cls) else {
            if report.ledger.ok && left.is_some() {
                self.gap(
                    "world.acts.social",
                    format!("{}: the staged outcome was not run", cls.as_str()),
                );
            }
            return SocialEnd::default();
        };
        // The words of a promise are said by the class table itself.
        if let Some(d) = &run.delegate {
            self.gap(
                "world.acts.social",
                format!("{}:delegate:{d}", cls.as_str()),
            );
        }
        let Some(outcome) = run.outcome else {
            return SocialEnd::default();
        };
        let mut held = HeldSocial {
            family: fam.id().as_str().to_string(),
            cls: cls.clone(),
            actor,
            target,
            outcome,
            ask,
            due_min,
        };
        self.begin_rite(&held, at);
        if let Some(pid) = report.process {
            // What the attempt alone is an offence of is told now, the rest when something came of it.
            let law = std::mem::take(&mut held.outcome.law);
            let (then, now) = law
                .into_iter()
                .partition(|l| we_acts::needs_result(l.kind.kind()));
            held.outcome.law = now;
            for fx in self.law_rows(&held) {
                self.apply_soc_effects(cls, &[fx], None, at);
            }
            held.outcome.law = then;
            self.acts_ext.held_social.insert(pid, held);
            return SocialEnd::default();
        }
        self.settle_outcome(&held, at)
    }

    /// The offences of a social act against others. One with no person for its doer, or against himself, is a gap.
    fn law_rows(&mut self, h: &HeldSocial) -> Vec<Effect> {
        let mut law = Vec::new();
        for l in &h.outcome.law {
            match (l.actor.person(), l.victim.as_ref().and_then(person_of)) {
                (Some(a), v) if v != Some(a) => {
                    law.push(Effect::Offence {
                        kind: l.kind.kind(),
                        actor: a,
                        victim: v,
                        taken: taken_of(l, &h.outcome.effects),
                    });
                }
                _ => self.gap(
                    "world.acts.social",
                    format!("{}:law:{}", h.cls.as_str(), l.kind.key()),
                ),
            }
        }
        law
    }

    /// The parts of the typed outcome of a social act that is done, each to its owner.
    pub(super) fn settle_outcome(&mut self, h: &HeldSocial, at: Instant) -> SocialEnd {
        let (cls, o) = (&h.cls, &h.outcome);
        let target = h.target.map(|p| Ent::Actor(ActorId::Person(p)));
        let src = effect_source(cls.as_str(), h.actor, target.as_ref());
        let src = src.as_ref();
        let class = class_key(cls, &h.family);
        // The offence first: the thing is still the victim's, and a wound finds its offence.
        let law = self.law_rows(h);
        let mut rows = self.with_terms(h);
        // What a rite does with the body is done to the body (below) and is no row of a store.
        let rite = take_rite(&mut rows);
        ties_toward(&mut rows, h.actor);
        let mut end = SocialEnd::default();
        if h.family == THINGS {
            // The offence of a deed that did not happen is none: it goes with the batch.
            let landed = self.apply_things(cls, law, &rows, src, at);
            end.ok = landed && o.result == "ok";
            if !landed {
                end.refusal = Some(RefuseReason::CostMoney);
            }
            let asked = rows.iter().any(|e| matches!(e, SocEffect::Request { .. }));
            if let (true, true, Some(Ask::Things(f))) = (end.ok, asked, h.ask.as_deref()) {
                end = self.ask_for_things(h, f, at);
            }
        } else {
            for fx in law {
                self.apply_soc_effects(cls, &[fx], src, at);
            }
            let answers = h.family == TALK && matches!(class, "accept" | "refuse" | "obey");
            if answers {
                let own = |e: &&SocEffect| {
                    !matches!(
                        e,
                        SocEffect::Record(_)
                            | SocEffect::Obligation { .. }
                            | SocEffect::State {
                                who: Ent::Actor(_),
                                ..
                            }
                    )
                };
                let ties: Vec<SocEffect> = rows.iter().filter(own).cloned().collect();
                self.apply_soc(cls, &ties, src, at);
                let from = match h.ask.as_deref() {
                    Some(Ask::Talk { f, .. }) => f.recipient,
                    _ => None,
                };
                end = self.answer(h.actor, from, class == "accept", at);
            } else {
                match (h.family.as_str(), o.result.as_str()) {
                    (TALK, "pending") => {
                        // The record of a proposal is the offer itself.
                        self.make_offer(
                            h.actor,
                            h.target.map(ActorId::Person),
                            cls,
                            h.ask.as_deref().cloned(),
                            at,
                        );
                    }
                    _ => self.apply_soc(cls, &rows, src, at),
                }
                if h.family == TALK && matches!(o.result.as_str(), "refused" | "unheard") {
                    let why = if o.result == "refused" {
                        Some(RefuseReason::OtherRefused)
                    } else {
                        None
                    };
                    end = SocialEnd {
                        ok: false,
                        refusal: why,
                        ..SocialEnd::default()
                    };
                }
            }
        }
        if let Some(r) = rite {
            self.do_rite(&r, h.actor, at);
        }
        // The outcome hook laid every trace with a valid key.
        for t in o.traces.iter().filter(|t| lower_trace(t).is_none()) {
            self.gap(
                "world.acts.social",
                format!("{}:trace:{}", cls.as_str(), t.kind),
            );
        }
        if let Some(p) = o.process.as_ref().filter(|p| p.cls != cls.as_str()) {
            self.gap(
                "world.acts.social",
                format!("{}:process:{}", cls.as_str(), p.cls),
            );
        }
        for g in &o.gaps {
            self.gap(
                "world.acts.social",
                format!("{}:gap:{}", cls.as_str(), g.what),
            );
        }
        end
    }

    /// The body lies on the pyre while the rite lasts, so it is laid there when the rite begins. Any other way is done at
    /// the end (`do_rite`).
    fn begin_rite(&mut self, h: &HeldSocial, at: Instant) {
        if h.family != PAF {
            return;
        }
        let rite = take_rite(&mut h.outcome.effects.clone());
        if let Some(r) = rite.filter(|r| rites::way_of(&r.mode) == Some(Way::Cremate)) {
            self.lay_on_pyre(&r, h.actor, at);
        }
    }

    /// Lays the remains on the fire at the place of who does it. What becomes of them there is of the laws, and goes on
    /// after the rite.
    fn lay_on_pyre(&mut self, r: &Rite, by: ActorId, at: Instant) {
        let mode = r.mode.as_str();
        let Some(here) = we_sim::agents::actor_at(&self.st, by, at) else {
            self.gap("world.rite.no_place", format!("{mode}: {by}"));
            return;
        };
        self.burn_fires(at);
        let Some(stands_at) = self.lit_fire_at(Some(here)).map(|f| f.fuel.aged_to) else {
            self.gap("world.rite.no_fire", format!("{here:?}"));
            return;
        };
        // The fire takes it over at the mark of its own clock where it stands.
        let Some(body) = self.move_remains(r, here, Bed::Open, stands_at.min(at)) else {
            return;
        };
        if !self.lay_on(here, body) {
            self.gap("world.rite.no_fire", format!("{here:?}"));
            return;
        }
        // The fire has laid him away when it leaves no flesh of him (`we_sim::burial`), not when the rite is over.
        let dead = person_of(&r.body).or_else(|| self.dead_in(&r.body));
        if let Some((dead, hand)) = dead.zip(by.person()) {
            we_sim::burial::on_pyre(&mut self.st, dead, hand, here, at);
        }
    }

    /// Brings the remains to `at` and moves them: until then they aged where they lay before. Who waited to bury this dead
    /// has nothing to do any more. None = nothing is left of them, or they could not be moved; the gap is recorded.
    fn move_remains(&mut self, r: &Rite, to: PlaceId, bed: Bed, at: Instant) -> Option<ItemId> {
        let dead = person_of(&r.body).or_else(|| self.dead_in(&r.body));
        if let Some(body) = self.remains_named(&r.body) {
            if self.lies_on_fire(body) {
                // On the fire it is the fire that brings it to now.
                self.burn_fires(at);
                for f in self.st.fires.values_mut() {
                    f.laid_on.retain(|i| *i != body);
                }
            }
            self.bring_item(body, at);
        }
        let body = self.remains_named(&r.body);
        let moved = body.filter(|b| we_sim::remains::shift(&mut self.st, *b, to, bed, None, at));
        if moved.is_none() {
            self.gap("world.rite.no_remains", format!("{}: {:?}", r.mode, r.body));
            return None;
        }
        if let Some(p) = dead {
            we_sim::burial::drop_row(&mut self.st, p);
        }
        moved
    }

    /// Does to the remains what the finished rite says. Custom chose the way (`Rite::mode`) and has no say in what the
    /// matter does after it: that is of the laws, by where it lies now.
    fn do_rite(&mut self, r: &Rite, by: ActorId, at: Instant) {
        let mode = r.mode.as_str();
        let Some(way) = rites::way_of(mode) else {
            self.gap("world.rite.unknown", mode);
            return;
        };
        let dead = person_of(&r.body).or_else(|| self.dead_in(&r.body));
        let bed = match way {
            // It lies there since the rite began (`lay_on_pyre`) and burns as the laws of the fire have it.
            Way::Cremate => {
                self.burn_fires(at);
                return;
            }
            Way::Inhume => Bed::Ground,
            Way::Cairn => Bed::Stones,
            Way::Water | Way::Expose => Bed::Open,
        };
        let site = by.person().and_then(|p| self.st.people.get(p));
        let site = site.map(|p| p.core.site);
        let from = r
            .place
            .or_else(|| we_sim::agents::actor_at(&self.st, by, at));
        let to = site
            .zip(from)
            .and_then(|(site, from)| self.rite_place(site, way, from));
        match to {
            Some(to) => {
                if let Some(item) = self.move_remains(r, to, bed, at) {
                    self.log_rite(dead, item, way, to, by, at);
                }
            }
            None => self.gap("world.rite.no_place", format!("{mode}: {by}")),
        }
    }

    /// The record of a funeral that somebody did by hand, the same as of one that the people of a settlement did.
    fn log_rite(
        &mut self,
        dead: Option<PersonId>,
        item: ItemId,
        way: Way,
        place: PlaceId,
        by: ActorId,
        at: Instant,
    ) {
        let hand = by.person();
        let site = hand
            .and_then(|p| self.st.people.get(p))
            .map(|p| p.core.site);
        if let (Some(who), Some(hand), Some(site)) = (dead, hand, site) {
            self.log_sim(vec![SimEvent::Buried {
                who,
                item,
                site,
                way,
                place: place.to_string(),
                hands: vec![hand],
                begin: at,
                at,
            }]);
        }
    }

    /// Whether a thing lies on a fire.
    fn lies_on_fire(&self, item: ItemId) -> bool {
        let mut fires = self.st.fires.values();
        fires.any(|f| f.laid_on.contains(&item))
    }

    /// The rows of an outcome with the term its frame named: a loan and a deal run out then, and a promise, whose
    /// words alone the family knows, owes the deed it names.
    fn with_terms(&self, h: &HeldSocial) -> Vec<SocEffect> {
        let mut rows = h.outcome.effects.clone();
        if let Some(due) = h.due_min {
            for e in &mut rows {
                if let SocEffect::Obligation { due_min, .. } = e {
                    *due_min = Some(due);
                }
            }
        }
        if let (Some(Ask::Talk { f, due_min, .. }), Some(to)) = (h.ask.as_deref(), h.target) {
            if f.cls == TCls::Promise {
                rows.push(SocEffect::Obligation {
                    kind: "society.promise".into(),
                    debtor: Ent::Actor(h.actor),
                    creditor: Ent::Actor(ActorId::Person(to)),
                    good: f.topic.clone(),
                    amount: 1,
                    due_min: *due_min,
                });
            }
        }
        rows
    }

    /// Every row of a things act in one call of `apply_effects`, after its offences: money, goods, the thing, its
    /// owner and its lock land together or not at all. False = the world refused it (an empty purse, a stock that
    /// is not there): nothing of the act happened.
    fn apply_things(
        &mut self,
        cls: &ClassId,
        law: Vec<Effect>,
        rows: &[SocEffect],
        src: Option<&EffectSource>,
        at: Instant,
    ) -> bool {
        let mut fx = law;
        let mut debts = Vec::new();
        let mut settles = Vec::new();
        for e in rows {
            match e {
                // The pipeline charged the time; a request is answered by `ask_for_things`.
                SocEffect::Time { .. } | SocEffect::Request { .. } => {}
                SocEffect::Obligation { .. } => match self.new_obligation(e, rows, at) {
                    Some(n) => debts.push(n),
                    None => {
                        self.gap(
                            "world.acts.social",
                            format!("{}:{}", cls.as_str(), soc_kind(e)),
                        );
                        return false;
                    }
                },
                SocEffect::Settle {
                    debtor,
                    creditor,
                    good,
                    amount,
                } => settles.push((debtor, creditor, good.as_deref(), *amount)),
                SocEffect::State {
                    who: Ent::Item(i),
                    key,
                    on,
                    vals,
                } if vals.is_empty() && (key == "locked" || key == "open") => {
                    let to = match (key.as_str(), on) {
                        ("locked", true) => "locked",
                        ("locked", false) => "unlocked",
                        ("open", true) => "open",
                        _ => "closed",
                    };
                    if let Ok(to) = StateKey::new(to) {
                        fx.push(Effect::EntityState {
                            entity: TargetRef::Item(*i),
                            from: None,
                            to,
                        });
                    }
                }
                // The offence and the owner of the record say it.
                SocEffect::State { key, .. } if key == "stolen" => {}
                other => match lower_one(other) {
                    Some(v) => fx.extend(v),
                    // Food is no count: without it the rest of the exchange does not happen either.
                    None if matches!(other, SocEffect::Goods { .. }) => {
                        self.gap(
                            "world.acts.social",
                            format!("{}:{}", cls.as_str(), soc_kind(other)),
                        );
                        return false;
                    }
                    None => self.gap(
                        "world.acts.social",
                        format!("{}:{}", cls.as_str(), soc_kind(other)),
                    ),
                },
            }
        }
        if !fx.is_empty() {
            match we_sim::apply_effects(&mut self.st, &self.or, &fx, src, at) {
                Ok(ev) => self.log_sim(ev),
                Err(err) => {
                    self.gap("world.acts.social.apply", format!("{}:{err}", cls.as_str()));
                    return false;
                }
            }
        }
        for n in debts {
            // `new_obligation` checked what the store asks for.
            if let Err(err) = self.st.obligations.add(n) {
                self.gap("world.acts.social.apply", format!("{}:{err}", cls.as_str()));
            }
        }
        for (debtor, creditor, good, amount) in settles {
            let food_g = good
                .filter(|g| is_food(g))
                .map(|g| self.grams_given(rows, g));
            self.settle_debts(cls, debtor, creditor, good, amount, food_g);
        }
        true
    }

    /// The obligation of a journal row. None = it is none the store keeps: a party that is no person, nothing owed,
    /// or no term.
    fn new_obligation(
        &self,
        e: &SocEffect,
        rows: &[SocEffect],
        at: Instant,
    ) -> Option<NewObligation> {
        let SocEffect::Obligation {
            kind,
            debtor,
            creditor,
            good,
            amount,
            due_min,
        } = e
        else {
            return None;
        };
        let (debtor, creditor) = (person_of(debtor)?, person_of(creditor)?);
        let made = at.minute().0;
        let due = (*due_min)?;
        let (kind, what, amount) = match kind.as_str() {
            "debt" => {
                match good {
                    None => (ObligationKind::Debt, Owed::Cash, *amount),
                    // Food is owed by the weight that changed hands, as one helping.
                    Some(g) if is_food(g) => {
                        let grams = self.grams_given(rows, g);
                        if grams == 0 {
                            return None;
                        }
                        let spec = SpecKey::new(g.clone()).ok()?;
                        (ObligationKind::Debt, Owed::Food { spec, grams }, 1)
                    }
                    Some(g) => {
                        let good = GoodId::new(g.clone()).ok()?;
                        (ObligationKind::Debt, Owed::Good(good), *amount)
                    }
                }
            }
            "society.promise" | "society.oath" => (
                ObligationKind::Promise,
                Owed::Deed(good.clone()?),
                (*amount).max(1),
            ),
            "society.deal" => (
                ObligationKind::Contract,
                Owed::Deed(good.clone()?),
                (*amount).max(1),
            ),
            _ => return None,
        };
        if debtor == creditor || amount == 0 || due < made {
            return None;
        }
        let here = we_sim::agents::where_at(&self.st, debtor, at);
        let present = here
            .map(|p| we_sim::agents::people_at(&self.st, p, at))
            .unwrap_or_default();
        let witnesses = present
            .into_iter()
            .filter(|p| self.attends(ActorId::Person(*p)))
            .collect();
        Some(NewObligation {
            kind,
            debtor,
            creditor,
            what,
            amount,
            due,
            made,
            witnesses,
            terms: Vec::new(),
        })
    }

    /// The weight of the food of one sort that the rows of an exchange hand over, g.
    fn grams_given(&self, rows: &[SocEffect], spec: &str) -> u32 {
        let items = rows.iter().filter_map(|e| match e {
            SocEffect::Item {
                item: Ent::Item(i), ..
            } => self.st.items.get(*i),
            _ => None,
        });
        items
            .filter(|it| it.spec.as_str() == spec)
            .fold(0, |sum: u32, it| sum.saturating_add(grams_of(it)))
    }

    /// What was given back or paid lowers what is owed, the oldest debt first. `food_g`: the weight of the food given
    /// back; of it only whole helpings count, 1 g short is allowed (it dries on the way).
    fn settle_debts(
        &mut self,
        cls: &ClassId,
        debtor: &Ent,
        creditor: &Ent,
        good: Option<&str>,
        amount: u32,
        food_g: Option<u32>,
    ) {
        let (Some(debtor), Some(creditor)) = (person_of(debtor), person_of(creditor)) else {
            return;
        };
        let mut open: Vec<_> = self
            .st
            .obligations
            .open_of(debtor)
            .into_iter()
            .filter(|o| o.debtor == debtor && o.creditor == creditor)
            .filter(|o| match &o.what {
                Owed::Cash => good.is_none(),
                Owed::Good(g) => good == Some(g.as_str()),
                Owed::Food { spec, .. } => good == Some(spec.as_str()),
                Owed::Deed(_) => false,
            })
            .map(|o| match (&o.what, food_g) {
                // Weight is counted out in helpings, all else in pieces.
                (Owed::Food { grams, .. }, Some(_)) => (o.id, o.owed(), (*grams).max(1)),
                _ => (o.id, o.owed(), 1),
            })
            .collect();
        open.sort_by_key(|(id, ..)| *id);
        let mut left = food_g.map_or(amount, |g| g.saturating_add(1));
        let mut settled = false;
        for (id, owed, unit) in open {
            let part = (left / unit).min(owed);
            if part == 0 {
                continue;
            }
            match self.st.obligations.settle(id, part) {
                Ok(()) => {
                    left -= part * unit;
                    settled = true;
                }
                Err(err) => self.gap("world.acts.social.apply", format!("{}:{err}", cls.as_str())),
            }
        }
        if food_g.is_some() && !settled {
            self.gap(
                "world.acts.social",
                format!("{}:settle: less food than was lent", cls.as_str()),
            );
        }
    }

    /// A partner was asked for an exchange. One another controller drives gets the offer. Who is only asked to
    /// lend and is moved by the engine lends when he is close enough to the asker and has the thing.
    fn ask_for_things(&mut self, h: &HeldSocial, f: &XFrame, at: Instant) -> SocialEnd {
        let refused = SocialEnd {
            ok: false,
            refusal: Some(RefuseReason::OtherRefused),
            ..SocialEnd::default()
        };
        let Some(other) = h.target else {
            return refused;
        };
        let them = ActorId::Person(other);
        let asked = if f.cls == XCls::Borrow {
            let mut lend = XFrame::new(XCls::Lend, them).to(h.actor);
            lend.patient = f.patient.clone();
            lend.amount = f.amount;
            lend
        } else {
            f.clone()
        };
        if self.driven(other) {
            self.make_offer(h.actor, Some(them), &h.cls, Some(Ask::Things(asked)), at);
            return SocialEnd::default();
        }
        let Some(me) = h.actor.person() else {
            return refused;
        };
        if f.cls != XCls::Borrow || self.tie_of(other, me, TieAxis::Close) < talk::WELCOME_CLOSE {
            return refused;
        }
        match self.carry_out(&asked, &h.cls, h.due_min, at) {
            Ok(()) => SocialEnd::default(),
            // He would, but he has none to give.
            Err(_) => refused,
        }
    }

    /// An exchange both sides agreed to, judged by how things stand now and done at once. Err = why nothing moved.
    fn carry_out(
        &mut self,
        f: &XFrame,
        cls: &ClassId,
        due: Option<i64>,
        at: Instant,
    ) -> Result<(), RefuseReason> {
        let doer = f.actor.person().ok_or(RefuseReason::ThingNone)?;
        let acts = std::sync::Arc::clone(&self.acts);
        let facts = self.own_facts(doer, &acts.catalog, None);
        let mut x = self.things_facts(doer, &facts, None).map_err(|why| {
            self.gap("world.acts.typed", why);
            RefuseReason::World
        })?;
        self.price_food(doer, f, &mut x);
        // The thing was named when it was offered.
        for e in &f.patient {
            if let XEnt::Item(i) = e {
                x.visible.insert(*i);
                x.known.insert(*i);
            }
        }
        for p in x.parties.values_mut() {
            p.agent = false;
            p.agreed = true;
        }
        if let Some(r) = things::judge(f, &x).refusal {
            return Err(r.reason.coarse());
        }
        let other = f.recipient.first().copied().or(match &f.source {
            Some(XEnt::Person(a)) => Some(*a),
            _ => None,
        });
        let target = other.map(Ent::Actor);
        let n = we_acts_material::route::next_act_n(&self.st.acts);
        let roll = RollCtx::new(
            THINGS,
            f.cls.key(),
            f.actor,
            target.clone(),
            at.total_ms(),
            n,
        );
        let run = SocStaged::Things {
            f: f.clone(),
            x,
            roll,
        }
        .run_at(Degree::Success);
        let Some(o) = run.outcome else {
            return Err(RefuseReason::NoOutcome);
        };
        let held = HeldSocial {
            family: THINGS.to_string(),
            cls: cls.clone(),
            actor: f.actor,
            target: other.and_then(ActorId::person),
            outcome: o,
            ask: None,
            due_min: due,
        };
        let end = self.settle_outcome(&held, at);
        if end.ok {
            Ok(())
        } else {
            Err(end.refusal.unwrap_or(RefuseReason::OtherRefused))
        }
    }

    /// Stores what was asked of a person who answers himself; a new offer of the same kind takes the place of the old.
    pub(super) fn make_offer(
        &mut self,
        from: ActorId,
        to: Option<ActorId>,
        cls: &ClassId,
        ask: Option<Ask>,
        at: Instant,
    ) {
        let (Some(to), Some(ask)) = (to, ask) else {
            self.gap(
                "world.acts.social",
                format!("{}: an offer to nobody", cls.as_str()),
            );
            return;
        };
        self.acts_ext
            .offers
            .retain(|_, o| !(o.from == from && o.to == to && o.cls == *cls));
        let id = self.acts_ext.next_offer;
        self.acts_ext.next_offer += 1;
        self.acts_ext.offers.insert(
            id,
            Offer {
                id,
                from,
                to,
                cls: cls.clone(),
                ask,
                made: at,
            },
        );
    }

    /// Whether an offer still stands: both are at one place, and not a day of the one who is asked has passed. A post waits
    /// for its man wherever he is.
    fn stands(&self, o: &Offer, now: Instant) -> bool {
        let at = |a: ActorId| we_sim::agents::where_at(&self.st, a.person()?, now);
        let day =
            o.to.person()
                .map_or(0, |p| i64::from(self.st.clock_of(p).day_minutes()));
        (matches!(o.ask, Ask::Job(_)) || at(o.from).is_some_and(|x| at(o.to) == Some(x)))
            && self.lives(o.from)
            && now.minute().0 - o.made.minute().0 < day
    }

    /// The offers a person can answer now, oldest first.
    pub(crate) fn offers_to(&self, p: ActorId) -> Vec<&Offer> {
        self.acts_ext
            .offers
            .values()
            .filter(|o| o.to == p && self.stands(o, self.st.now))
            .collect()
    }

    /// The offer `me` answers: that of `from`, else the only one open.
    pub(super) fn open_offer(&self, me: ActorId, from: Option<ActorId>) -> Option<&Offer> {
        let mut open = self.offers_to(me);
        if let Some(a) = from {
            open.retain(|o| o.from == a);
            // The newest thing he said.
            return open.pop();
        }
        if open.len() == 1 {
            open.pop()
        } else {
            None
        }
    }

    /// Drops the offers nobody can answer any more.
    pub(super) fn prune_offers(&mut self, at: Instant) {
        let gone: Vec<u64> = self
            .acts_ext
            .offers
            .values()
            .filter(|o| !self.stands(o, at))
            .map(|o| o.id)
            .collect();
        for id in gone {
            self.acts_ext.offers.remove(&id);
        }
    }

    /// The answer of `me` to an offer; it is gone in every case. An accepted exchange happens now, or not at all when
    /// one of them can no longer do his part; an accepted deed is owed until its term.
    fn answer(
        &mut self,
        me: ActorId,
        from: Option<ActorId>,
        accept: bool,
        at: Instant,
    ) -> SocialEnd {
        let Some(id) = self.open_offer(me, from).map(|o| o.id) else {
            return SocialEnd {
                ok: false,
                refusal: Some(RefuseReason::ThingNone),
                ..SocialEnd::default()
            };
        };
        let Some(o) = self.acts_ext.offers.remove(&id).filter(|_| accept) else {
            return SocialEnd::default();
        };
        match o.ask {
            Ask::Job(post) => {
                let taken = me
                    .person()
                    .is_some_and(|p| we_sim::work::take_post(&mut self.st, p, &post));
                SocialEnd {
                    ok: taken,
                    refusal: (!taken).then_some(RefuseReason::Already),
                    ..SocialEnd::default()
                }
            }
            Ask::Things(f) => match self.carry_out(&f, &o.cls, None, at) {
                Ok(()) => SocialEnd::default(),
                Err(why) => SocialEnd {
                    ok: false,
                    refusal: Some(why),
                    ..SocialEnd::default()
                },
            },
            Ask::Talk { f, record, due_min } => {
                let to = Ent::Actor(o.to);
                let src = effect_source(o.cls.as_str(), o.from, Some(&to));
                let row = match record {
                    RecordKind::Marriage => {
                        let mut r =
                            talk::SocialRecord::new(RecordKind::Marriage, o.from, Some(o.to));
                        r.topic = f.topic;
                        SocEffect::Record(r)
                    }
                    _ if due_min.is_some() => SocEffect::Obligation {
                        kind: format!("society.{}", record.key()),
                        debtor: Ent::Actor(o.from),
                        creditor: to,
                        good: f.topic,
                        amount: f.amount.unwrap_or(1),
                        due_min,
                    },
                    // A plain request or a challenge: that he agreed is all there is to it.
                    _ => return SocialEnd::default(),
                };
                self.apply_soc(&o.cls, &[row], src.as_ref(), at);
                SocialEnd::default()
            }
        }
    }

    fn apply_soc_effects(
        &mut self,
        cls: &ClassId,
        fx: &[Effect],
        src: Option<&EffectSource>,
        at: Instant,
    ) {
        match we_sim::apply_effects(&mut self.st, &self.or, fx, src, at) {
            Ok(ev) => self.log_sim(ev),
            Err(err) => self.gap("world.acts.social.apply", format!("{}:{err}", cls.as_str())),
        }
    }

    /// The rows of one typed social outcome, to their owners. The mind's rows are one batch: s07
    /// 3.3 gives one memory per person and act, weighed by the summed deltas.
    pub(crate) fn apply_soc(
        &mut self,
        cls: &ClassId,
        rows: &[SocEffect],
        src: Option<&EffectSource>,
        at: Instant,
    ) {
        let mut mind = Vec::new();
        let mut used: Vec<ItemId> = rows.iter().filter_map(used_material).collect();
        for e in rows.iter().filter(|e| !in_pipeline(e)) {
            // A thing made, or words set down on one, where its maker is.
            if let SocEffect::Made { by, .. } = e {
                let at_place = by.person().and_then(|p| self.here_now(p));
                match lower_made(e, &mut used, at_place) {
                    Some(fx) => self.apply_soc_effects(cls, &[fx], src, at),
                    None => self.gap(
                        "world.acts.social",
                        format!("{}:made:of nothing", cls.as_str()),
                    ),
                }
                continue;
            }
            if let SocEffect::Record(r) = e {
                if r.kind == RecordKind::Marriage {
                    match (r.by.person(), r.to.and_then(ActorId::person)) {
                        (Some(a), Some(b)) => {
                            match we_sim::vital::wed(&mut self.st, &self.or, a, b, at) {
                                Ok(ev) => self.log_sim(ev),
                                Err(code) => self.gap(
                                    "world.acts.social",
                                    format!("{}:record:marriage:{code}", cls.as_str()),
                                ),
                            }
                        }
                        _ => self.gap(
                            "world.acts.social",
                            format!("{}:record:marriage:nobody", cls.as_str()),
                        ),
                    }
                    continue;
                }
                // The deed of a deal, an oath or a betrothal is owed by the obligation beside it.
                if matches!(r.kind, RecordKind::Deal | RecordKind::Oath) {
                    continue;
                }
            }
            if let SocEffect::Obligation { kind, .. } = e {
                // The marriage itself is the record's.
                if kind == "society.marriage" {
                    continue;
                }
                if let Some(n) = self.new_obligation(e, rows, at) {
                    if let Err(err) = self.st.obligations.add(n) {
                        self.gap("world.acts.social.apply", format!("{}:{err}", cls.as_str()));
                    }
                    continue;
                }
            }
            let Some(fx) = lower_soc(e) else {
                self.gap(
                    "world.acts.social",
                    format!("{}:{}", cls.as_str(), soc_kind(e)),
                );
                continue;
            };
            let (own, other): (Vec<Effect>, Vec<Effect>) =
                fx.into_iter().partition(|x| x.owner() == StoreOwner::Mind);
            mind.extend(own);
            if !other.is_empty() {
                self.apply_soc_effects(cls, &other, src, at);
            }
        }
        if !mind.is_empty() {
            self.apply_soc_effects(cls, &mind, src, at);
        }
    }
}

/// What a finished rite does with a dead body: the way custom or the actor chose, and where it is brought when the act
/// named a place.
struct Rite {
    mode: String,
    body: Ent,
    place: Option<PlaceId>,
}

/// The key of the record row of a burial.
const FUNERAL: &str = "funeral";

/// Takes the rite rows out of an outcome. None = it has none.
fn take_rite(rows: &mut Vec<SocEffect>) -> Option<Rite> {
    let mut body = None;
    let mut place = None;
    rows.retain(|e| {
        let SocEffect::Fx {
            who,
            what,
            key,
            delta,
        } = e
        else {
            return true;
        };
        // The funeral itself is told by the event of the burial (`log_rite`).
        if what == FxWhat::Record.key() {
            return key != FUNERAL;
        }
        if what != FxWhat::Rite.key() {
            return true;
        }
        match (key.as_str(), who) {
            ("body", b) => body = Some((delta.clone(), b.clone())),
            ("place", Ent::Place(p)) => place = Some(*p),
            _ => {}
        }
        false
    });
    body.map(|(mode, body)| Rite { mode, body, place })
}

/// The place a frame names as the end of the way.
fn place_named(f: &PafFrame) -> Option<PlaceId> {
    match f.destination {
        Some(Ent::Place(p)) => Some(p),
        _ => None,
    }
}

/// What the table of a burial says of a way.
fn variant(class: &PafClass, way: Way) -> Option<&paf::PVariant> {
    class.variants.get(rites::mode_of(way))
}

/// The weight of a thing in whole grams.
fn grams_of(it: &Item) -> u32 {
    (it.mass_kg * 1000.0).round() as u32
}

/// The talk class an offer was made by; an exchange is asked for like any request.
fn offered_class(cls: &ClassId) -> TCls {
    TCls::from_key(class_key(cls, TALK)).unwrap_or(TCls::Request)
}

/// The pipeline charged the time itself and carries what the outcome hook lowered.
fn in_pipeline(e: &SocEffect) -> bool {
    matches!(e, SocEffect::Time { .. }) || lower_act(e).is_some()
}

#[cfg(test)]
mod tests;
