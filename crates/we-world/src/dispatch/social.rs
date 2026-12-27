//! Typed facts and outcomes of the social act families in the world (spec-acts ACTS-1; s13).
//!
//! The world stages the typed facts of a social act on its family adapter
//! (`SocialFamily::stage`) right before the attempt; the adapter's hooks then run the full typed
//! engine with the pipeline's own roll, append what `we_acts::ActEffect` can carry (posture,
//! states, things handed to a person, owner changes, bare facts that were seen, traces) to the
//! pipeline's effects and keep the typed outcome. After the attempt the world takes that outcome
//! (`SocialFamily::take_outcome`) and routes the rest to its owners: moods and ties to the mind,
//! an item given up to nobody or hidden to the item record (`Effect::ItemOwner`,
//! `Effect::ItemHidden`; a new owner goes with the pipeline's owner change), facts with fields or
//! not seen (heard) to the knowledge store, offences to the law. The rows are lowered by the
//! family's own `contract::lower_one`. The mind rows of one act go as one batch
//! under the name of the act, so each person moved keeps one memory of it, weighed by the summed
//! deltas (s07 3.3). A mood row of the play/art/faith table is an ordinal step ("improve",
//! "relieve"); `fx_mood` gives it its size. A row whose owner the world has no store or no
//! contract effect for (money and goods between parties, society records, the other symbolic
//! play/art/faith deltas, estimates, requests, processes, flags of an actor, a trace whose key is
//! no `TraceKey`) is recorded as the gap `world.acts.social`, never dropped silently. So are the
//! moods and ties of an act that became a long process: nobody holds them until the work is done,
//! and they are not felt when it starts.
//!
//! Families staged here: play/art/faith, whose facts are optional by design (absent = unknown,
//! never forbids). Its partners are the people the frame names, not everybody around: s13 8.3.8
//! takes the partners out of the audience, and the first of them is the opponent (s13 8.3.5).
//! The violence, motion, knowledge, things/exchange and talk engines read facts the world does
//! not model yet (body sheets of both sides, the place geometry, door and key records, beliefs of
//! hearers); their acts take the class-table path and say why (`world.acts.typed`).
use super::residue::Staged;
use super::typed::{abilities, class_key, names_resolved, usable_hands, NotStaged};
use crate::engine::Engine;
use we_acts::system::AttemptReport;
use we_acts::{ActFamily, Facts};
use we_acts_social::common::{Ent, MoodAxis, Outcome, RollCtx, SocEffect};
use we_acts_social::contract::{effect_source, lower_one};
use we_acts_social::family::{
    lower_act, lower_trace, SocialFamily, KNOWLEDGE, MOTION, PAF, TALK, THINGS, VIOLENCE,
};
use we_acts_social::paf::{self, EKind, FxWhat, PafClass, PafFacts, PafFrame};
use we_acts_social::staging::Staged as SocStaged;
use we_contracts::actions::TargetRef;
use we_contracts::acts::{ActFrame, RoleFill};
use we_contracts::effect::{Effect, StoreOwner};
use we_contracts::keys::ClassId;
use we_contracts::scales::{EntityKind, Role};
use we_core::id::{ActorId, PersonId};
use we_core::record::EventStore;
use we_core::time::Instant;
use we_mind::EffectSource;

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
        // Hidden and shown again; how well it is hidden has no field in the item record.
        SocEffect::State {
            who: Ent::Item(_),
            key,
            vals,
            ..
        } if key == "hidden" && vals.is_empty() => lower_one(e),
        // What the pipeline's bare `Learn` cannot say: the fields of a fact, who told it.
        SocEffect::Known { .. } => lower_one(e),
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
/// person it is done to or for.
fn other_party(s: &SocStaged, af: &ActFrame) -> Option<PersonId> {
    if let SocStaged::Paf { f, x, .. } = s {
        if let Some(c) = paf::class(&f.cls).filter(|c| c.versus.is_some() || c.topic_skill) {
            return paf::opponent(c, f, x).and_then(ActorId::person);
        }
    }
    let me = s.actor().person();
    [Role::Patient, Role::Recipient]
        .into_iter()
        .filter_map(|r| person_of(&role_of(af, r)?))
        .find(|p| Some(*p) != me)
}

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
        let typed = self.social_typed(family, cls, person, af, facts, step_s);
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
        let staged = match typed {
            Ok(s) => s,
            Err(why) => {
                self.gap("world.acts.typed", why);
                return Staged::No;
            }
        };
        let target = other_party(&staged, af);
        match fam.stage(staged) {
            Ok(_) => Staged::Social { idx, target },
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
        names_resolved(af)?;
        match family {
            PAF => {
                let (f, x) = self.paf_typed(person, cls, af, facts, step_s)?;
                let n = we_acts_material::route::next_act_n(&self.st.acts);
                let roll = RollCtx::new(
                    PAF,
                    cls,
                    ActorId::Person(person),
                    f.patient.clone(),
                    self.st.now.total_ms(),
                    n,
                );
                Ok(SocStaged::Paf { f, x, roll })
            }
            VIOLENCE => Err(format!(
                "{family}.{cls}: the body sheets, armour and weapons of both sides are not staged"
            )),
            MOTION => Err(format!(
                "{family}.{cls}: the geometry, footing and obstacles of a place are not modelled"
            )),
            KNOWLEDGE => Err(format!(
                "{family}.{cls}: the beliefs and literacy of hearers are not staged"
            )),
            THINGS => Err(format!(
                "{family}.{cls}: the doors, keys, containers and goods records are not staged"
            )),
            TALK => Err(format!(
                "{family}.{cls}: the hearers' ties, language and pending offers are not staged"
            )),
            other => Err(format!(
                "{other}.{cls}: typed facts of this family are not built"
            )),
        }
    }

    /// Typed facts of a play/art/faith act (s13 9): the abilities of the species ([`abilities`];
    /// the judge reads missing ones as a human's), the body flags and usable hands, what the act
    /// sees with its kinds and owners, the partners (`partners_of`) and the people who watch, the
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
        let have = abilities(&facts.species);
        let mut x = PafFacts {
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
        // The engine takes the partners out of the audience itself (`paf::resolve`).
        x.audience = facts.place.id.map(|here| {
            let mut v = self.st.whereabouts.who_at(here);
            v.retain(|a| *a != me && self.attends(*a));
            v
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
                .filter(|e| !matches!(e, Ent::Actor(a) if !self.lives(*a)));
        }
        Ok((f, x))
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
        let patient = f.patient.as_ref().and_then(person_of).map(ActorId::Person);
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

    /// Whether an actor is alive as far as the world knows: a person by his record, a beast at a
    /// place is taken to be.
    fn lives(&self, a: ActorId) -> bool {
        a.person()
            .is_none_or(|p| self.st.people.get(p).is_some_and(|q| q.core.alive))
    }

    /// Whether somebody at the place can watch or join in: alive, conscious and not asleep. A
    /// person whose body is not modelled yet, or a beast, is taken to be awake.
    fn attends(&self, a: ActorId) -> bool {
        self.lives(a)
            && a.person()
                .and_then(|p| self.st.people.get(p)?.body.as_ref())
                .is_none_or(|b| b.vit.conscious() && !b.asleep())
    }

    /// After the attempt of a staged social act: drops a staging the pipeline refused before the
    /// outcome hook, with the gap of an act nobody timed (DECISIONS 64), and routes the typed outcome
    /// to the world's stores. `target`: the other party (`Staged::Social`).
    pub(crate) fn settle_social(
        &mut self,
        fam: &SocialFamily,
        actor: ActorId,
        target: Option<PersonId>,
        cls: &ClassId,
        report: &AttemptReport,
        at: Instant,
    ) {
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
            return;
        };
        if let Some(d) = &run.delegate {
            self.gap(
                "world.acts.social",
                format!("{}:delegate:{d}", cls.as_str()),
            );
        }
        let Some(o) = run.outcome else { return };
        let target = target.map(|p| Ent::Actor(ActorId::Person(p)));
        let src = effect_source(cls.as_str(), actor, target.as_ref());
        self.settle_outcome(cls, &o, src.as_ref(), report.process.is_some(), at);
    }

    /// The parts of a typed social outcome, each to its owner. `going`: the act became a process
    /// and is not done yet.
    fn settle_outcome(
        &mut self,
        cls: &ClassId,
        o: &Outcome,
        src: Option<&EffectSource>,
        going: bool,
        at: Instant,
    ) {
        if going {
            // The world has no queue for them yet (requests/we-acts-social.md 12).
            for e in o.effects.iter().filter(|e| !in_pipeline(e)) {
                self.gap(
                    "world.acts.social",
                    format!("{}:going:{}", cls.as_str(), soc_kind(e)),
                );
            }
        } else {
            self.apply_soc(cls, &o.effects, src, at);
        }
        // The outcome hook laid every trace with a valid key.
        for t in o.traces.iter().filter(|t| lower_trace(t).is_none()) {
            self.gap(
                "world.acts.social",
                format!("{}:trace:{}", cls.as_str(), t.kind),
            );
        }
        for l in &o.law {
            match (l.actor.person(), l.victim.as_ref().and_then(person_of)) {
                (Some(a), v) if v != Some(a) => {
                    self.apply_soc_effects(
                        cls,
                        &[Effect::Offence {
                            kind: l.kind.kind(),
                            actor: a,
                            victim: v,
                        }],
                        src,
                        at,
                    );
                }
                _ => self.gap(
                    "world.acts.social",
                    format!("{}:law:{}", cls.as_str(), l.kind.key()),
                ),
            }
        }
        if let Some(p) = &o.process {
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
    }

    fn apply_soc_effects(
        &mut self,
        cls: &ClassId,
        fx: &[Effect],
        src: Option<&EffectSource>,
        at: Instant,
    ) {
        match we_sim::apply_effects(&mut self.st, &self.or, fx, src, at) {
            Ok(ev) => {
                self.log_sim(ev);
                self.keep_cooked(fx);
            }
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
        for e in rows.iter().filter(|e| !in_pipeline(e)) {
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

/// The pipeline charged the time itself and carries what the outcome hook lowered.
fn in_pipeline(e: &SocEffect) -> bool {
    matches!(e, SocEffect::Time { .. }) || lower_act(e).is_some()
}

#[cfg(test)]
mod tests;
