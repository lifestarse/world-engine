//! Typed facts and outcomes of the social act families in the world (spec-acts ACTS-1; s13).
//!
//! The world stages the typed facts of a social act on its family adapter
//! (`SocialFamily::stage`) right before the attempt; the adapter's hooks then run the full typed
//! engine with the pipeline's own roll, append what `we_acts::ActEffect` can carry (posture,
//! states, owner changes, learned facts, traces) to the pipeline's effects and keep the typed
//! outcome. After the attempt the world takes that outcome (`SocialFamily::take_outcome`) and
//! routes the rest to its owners: moods and ties to the mind, offences to the law. A row whose
//! owner the world has no store or no contract effect for (money and goods between parties,
//! society records, symbolic play/art/faith deltas, estimates, requests, processes) is recorded
//! as the gap `world.acts.social`, never dropped silently.
//!
//! Families staged here: play/art/faith, whose facts are optional by design (absent = unknown,
//! never forbids). The violence, motion, knowledge, things/exchange and talk engines read facts
//! the world does not model yet (body sheets of both sides, the place geometry, door and key
//! records, beliefs of hearers); their acts take the class-table path and say why
//! (`world.acts.typed`).
use super::residue::Staged;
use super::typed::{abilities, class_key, NotStaged};
use crate::engine::Engine;
use we_acts::{ActFamily, Facts};
use we_acts_social::common::{Ent, MoodAxis as SocMood, RollCtx, SocEffect, TieAxis};
use we_acts_social::family::{lower_act, SocialFamily, KNOWLEDGE, MOTION, PAF, TALK, THINGS, VIOLENCE};
use we_acts_social::paf::{self, EKind, PafFacts, PafFrame};
use we_acts_social::staging::Staged as SocStaged;
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFrame, EntityFacts, RoleFill};
use we_contracts::effect::Effect;
use we_contracts::keys::ClassId;
use we_contracts::scales::{EntityKind, MoodAxis, Role, TieScale};
use we_core::id::{ActorId, PersonId};
use we_core::record::EventStore;
use we_core::time::Instant;

fn role_of(af: &ActFrame, r: Role) -> Option<TargetRef> {
    match af.roles.get(&r) {
        Some(RoleFill::Entity(e)) => Some(e.clone()),
        _ => None,
    }
}

fn person_of(e: &Ent) -> Option<PersonId> {
    match e {
        TargetRef::Actor(ActorId::Person(p)) => Some(*p),
        _ => None,
    }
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

fn tie_scale(a: TieAxis) -> TieScale {
    match a {
        TieAxis::Close => TieScale::Close,
        TieAxis::Trust => TieScale::Trust,
        TieAxis::Respect => TieScale::Respect,
        TieAxis::Grudge => TieScale::Grudge,
        TieAxis::Fear => TieScale::Fear,
    }
}

impl<S: EventStore> Engine<S> {
    /// Builds and stages the typed facts of a social act on `reg.social[idx]`; an act the world
    /// cannot give typed facts for is left to the class-table path and the reason recorded.
    pub(crate) fn stage_social(
        &mut self,
        reg: &super::FamilyRegistry,
        idx: usize,
        person: PersonId,
        af: &ActFrame,
        facts: &mut Facts,
        step_s: Option<f64>,
    ) -> Staged {
        let fam = &reg.social[idx];
        let fid = fam.id();
        let family = fid.as_str();
        let cls = class_key(&af.cls, family);
        let staged = match self.social_typed(family, cls, person, af, facts, step_s) {
            Ok(s) => s,
            Err(why) => {
                self.gap("world.acts.typed", why);
                return Staged::No;
            }
        };
        match fam.stage(staged) {
            Ok(_) => {
                // The social hooks find the staging by the actor of the facts' Myself entity
                // (`we_acts_social::family::actor_of`); a frame that does not name the actor
                // has none.
                let me = TargetRef::Actor(ActorId::Person(person));
                facts.act.entities.entry(me).or_insert(EntityFacts {
                    kind: EntityKind::Myself,
                    words: Vec::new(),
                    props: Vec::new(),
                    reach: true,
                    held: false,
                    mass_kg: None,
                    owner: None,
                    state: None,
                    mine: false,
                });
                Staged::Social { idx }
            }
            Err(e) => {
                self.gap("world.acts.stage", e);
                Staged::No
            }
        }
    }

    fn social_typed(
        &self,
        family: &str,
        cls: &str,
        person: PersonId,
        af: &ActFrame,
        facts: &Facts,
        step_s: Option<f64>,
    ) -> Result<SocStaged, NotStaged> {
        match family {
            PAF => {
                let (f, x) = self.paf_typed(person, cls, af, facts, step_s)?;
                let ms = i64::try_from(self.st.now.total_ms())
                    .map_err(|_| format!("{PAF}.{cls}: the world clock is out of range"))?;
                let n = we_acts_material::route::next_act_n(&self.st.acts);
                let roll = RollCtx::new(PAF, cls, ActorId::Person(person), f.patient.clone(), ms, n);
                Ok(SocStaged::Paf { f, x, roll })
            }
            VIOLENCE => Err(format!("{family}.{cls}: the body sheets, armour and weapons of both sides are not staged")),
            MOTION => Err(format!("{family}.{cls}: the geometry, footing and obstacles of a place are not modelled")),
            KNOWLEDGE => Err(format!("{family}.{cls}: the beliefs and literacy of hearers are not staged")),
            THINGS => Err(format!("{family}.{cls}: the doors, keys, containers and goods records are not staged")),
            TALK => Err(format!("{family}.{cls}: the hearers' ties, language and pending offers are not staged")),
            other => Err(format!("{other}.{cls}: typed facts of this family are not built")),
        }
    }

    /// Typed facts of a play/art/faith act (s13 9): the abilities of the species ([`abilities`];
    /// the judge reads missing ones as a human's), the body flags and free hands, what the act
    /// sees with its kinds and owners, the people at the place as partners and audience, the
    /// local day. The props of things in the family's own vocabulary ("sacred", "playable"),
    /// local customs, bans and the calendar of feasts are not in the world and stay unknown.
    fn paf_typed(
        &self,
        person: PersonId,
        cls: &str,
        af: &ActFrame,
        facts: &Facts,
        step_s: Option<f64>,
    ) -> Result<(PafFrame, PafFacts), NotStaged> {
        if paf::class(cls).is_none() {
            return Err(format!("{PAF}.{cls}: not a class of the play/art/faith table"));
        }
        let me = ActorId::Person(person);
        let mut f = PafFrame::new(cls, me);
        f.patient = role_of(af, Role::Patient);
        f.instrument = role_of(af, Role::Instrument);
        f.material = role_of(af, Role::Material);
        f.source = role_of(af, Role::Source);
        f.destination = role_of(af, Role::Destination);
        f.recipient = match role_of(af, Role::Recipient) {
            Some(TargetRef::Actor(a)) => Some(a),
            Some(other) => return Err(format!("{PAF}.{cls}: the recipient {other:?} is not an actor")),
            None => None,
        };
        let have = abilities(&facts.act.species);
        let mut x = PafFacts {
            caps: Some(paf::Caps::ALL.iter().copied().filter(|c| have.contains(c.key())).collect()),
            flags: self.known_flags(person, facts),
            hands_free: Some(facts.act.body.free_hands),
            visible: Some(Self::visible_of(facts)),
            place_id: facts.act.place.id,
            tempo: facts.tempo(),
            day_min: self.st.step_ctx(person, self.st.now).day_min,
            ..PafFacts::default()
        };
        if let Some(s) = step_s {
            x.step_min = s / 60.0;
        }
        for (id, e) in &facts.act.entities {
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
                (EntityKind::Thing | EntityKind::Substance | EntityKind::Part | EntityKind::Text, _) => EKind::Thing,
            };
            x.kinds.insert(id.clone(), kind);
            if let Some(o) = e.owner {
                x.owners.insert(id.clone(), o);
            }
        }
        if let Some(here) = facts.act.place.id {
            let people: Vec<ActorId> = self.st.whereabouts.who_at(here);
            x.partners = Some(people.clone());
            x.audience = Some(people.into_iter().filter(|a| *a != me).collect());
        }
        Ok((f, x))
    }

    /// After the attempt of a staged social act: drops a staging the pipeline refused before the
    /// outcome hook and routes the typed outcome to the world's stores.
    pub(crate) fn settle_social(&mut self, fam: &SocialFamily, actor: ActorId, cls: &ClassId, ok: bool, at: Instant) {
        // Left over when the pipeline refused the act before the outcome hook.
        let left = fam.unstage(actor, cls).is_some();
        let Some(run) = fam.take_outcome(actor, cls) else {
            if ok && left {
                self.gap("world.acts.social", format!("{}: the staged outcome was not run", cls.as_str()));
            }
            return;
        };
        if let Some(d) = &run.delegate {
            self.gap("world.acts.social", format!("{}:delegate:{d}", cls.as_str()));
        }
        let Some(o) = run.outcome else { return };
        for e in &o.effects {
            self.apply_soc(cls, e, at);
        }
        for l in &o.law {
            match (l.actor.person(), l.victim.as_ref().and_then(person_of)) {
                (Some(a), v) if v != Some(a) => {
                    self.apply_soc_effect(Effect::Offence { kind: l.kind.kind(), actor: a, victim: v }, at);
                }
                _ => self.gap("world.acts.social", format!("{}:law:{}", cls.as_str(), l.kind.key())),
            }
        }
        if let Some(p) = &o.process {
            self.gap("world.acts.social", format!("{}:process:{}", cls.as_str(), p.cls));
        }
        for g in &o.gaps {
            self.gap("world.acts.social", format!("{}:gap:{}", cls.as_str(), g.what));
        }
    }

    fn apply_soc_effect(&mut self, e: Effect, at: Instant) {
        match we_sim::apply_effects(&mut self.st, &self.or, std::slice::from_ref(&e), None, at) {
            Ok(ev) => self.log_sim(ev),
            Err(err) => self.gap("world.acts.social.apply", format!("{}:{err}", e.kind())),
        }
    }

    /// One row of a typed social outcome, to its owner.
    pub(crate) fn apply_soc(&mut self, cls: &ClassId, e: &SocEffect, at: Instant) {
        // The pipeline charged the time and applied what the outcome hook lowered.
        if matches!(e, SocEffect::Time { .. }) || lower_act(e).is_some() {
            return;
        }
        let unrouted = format!("{}:{}", cls.as_str(), soc_kind(e));
        match e {
            SocEffect::Mood { who, axis, delta } => {
                let axis = match axis {
                    SocMood::Pleasure => Some(MoodAxis::Pleasure),
                    SocMood::Arousal => Some(MoodAxis::Arousal),
                    // The contract mood has no stress axis.
                    SocMood::Stress => None,
                };
                match (person_of(who), axis) {
                    (Some(p), Some(axis)) => {
                        let delta = (*delta).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
                        self.apply_soc_effect(Effect::Mood { who: p, axis, delta }, at);
                    }
                    _ => self.gap("world.acts.social", unrouted),
                }
            }
            SocEffect::Tie { who, toward: ActorId::Person(b), axis, delta } => match person_of(who) {
                Some(a) if a != *b => {
                    let delta = (*delta).clamp(i32::from(i8::MIN), i32::from(i8::MAX)) as i8;
                    self.apply_soc_effect(Effect::Tie { a, b: *b, scale: tie_scale(*axis), delta }, at);
                }
                _ => self.gap("world.acts.social", unrouted),
            },
            _ => self.gap("world.acts.social", unrouted),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineConfig;
    use std::sync::Arc;
    use we_acts_social::paf::PReason;
    use we_contracts::genesis::GenesisSpec;
    use we_contracts::scales::FrameSource;
    use we_contracts::world::SpeciesProfile;
    use we_core::id::WorldSeed;
    use we_core::record::MemStore;

    /// Playing with a beast and a burial are for a species with hands (s13 8.1) and name no free
    /// hand in their needs, so only the species card can refuse them to a body that cannot grip.
    #[test]
    fn play_and_rites_judge_a_native_by_its_own_hands() {
        let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 3;
        let mut e = Engine::genesis(WorldSeed(82), &spec, EngineConfig::bare(), MemStore::new()).unwrap();
        let who = e.info().head.unwrap();
        let acts = Arc::clone(&e.acts);
        let mut facts = e.act_facts(who, &acts.catalog);
        let no_grip = SpeciesProfile { manipulator: 0.12, ..we_cosmos::life::species::human_profile() };
        for (card, can) in [(we_acts::human_caps(), true), (super::super::species_caps(&no_grip), false)] {
            facts.act.species = card;
            for cls in ["play_beast", "bury"] {
                let af = ActFrame {
                    cls: ClassId::new(cls).unwrap(),
                    lemma: None,
                    roles: Default::default(),
                    unbound: Vec::new(),
                    source: FrameSource::Free,
                };
                let (f, x) = e.paf_typed(who, cls, &af, &facts, None).unwrap();
                assert_eq!(paf::judge(&f, &x) == Some(PReason::Species), !can, "{cls}");
            }
        }
    }
}
