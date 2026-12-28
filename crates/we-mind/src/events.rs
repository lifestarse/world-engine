//! Typed event payloads of this crate (s07 4 "Events emitted"). Each payload has a stable kind
//! "mind.<name>"; `MindEvent` wraps them so systems can return one list and turn it into record events.

use crate::agency::schedule::Role;
use crate::mind::mood::MemoryEvent;
use crate::person::exchange::What;
use crate::person::money::IncomeKind;
use crate::person::obligations::ObligationBroken;
use crate::person::ties::TieChange;
use crate::person::work::WorkEvent;
use serde::{Deserialize, Serialize};
use we_contracts::effect::Party;
use we_contracts::keys::VerbKey;
use we_core::canon::CanonError;
use we_core::event::{Audience, Event, EventPayload, Scope};
use we_core::id::{ActorId, PersonId};
use we_core::scale::SkillId;
use we_core::time::Instant;
use we_core::units::Money;

macro_rules! payload {
    ($(#[$m:meta])* $name:ident, $kind:literal { $($f:ident : $t:ty),* $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        pub struct $name { $(pub $f: $t),* }
        impl EventPayload for $name {
            const KIND: &'static str = $kind;
        }
    };
}

payload!(/// A skill grew during sleep.
    SkillGained, "mind.skill_gained" { pid: PersonId, skill: SkillId, gain: u8 });
payload!(/// [NEW explicit] Mood and stress changed.
    MoodChanged, "mind.mood_changed" { pid: PersonId, dp: i32, da: i32, dstress: i32 });
payload!(/// An event was remembered.
    Memory, "mind.memory" { pid: PersonId, ev: MemoryEvent });
payload!(/// The daily policy chose an action.
    ActionChosen, "mind.action_chosen" { pid: PersonId, verb: VerbKey, role: Option<Role>, target: Option<PersonId>, pm: i64, minutes: u32 });
payload!(/// The world refused a chosen action.
    ActionRefused, "mind.action_refused" { pid: PersonId, verb: VerbKey, law: String, pm: i64 });
payload!(/// A wage was paid.
    Wage, "mind.wage" { from: Party, to: PersonId, amount: Money });
payload!(/// Rent was paid.
    RentPaid, "mind.rent_paid" { pid: PersonId, to: Party, amount: Money });
payload!(/// A non-wage income was paid.
    IncomeSettled, "mind.income_settled" { pid: PersonId, kind: IncomeKind, from: Party, amount: Money });
payload!(/// Late, Absent, Displeasure, Deduction, Warning or Fired.
    WorkIncident, "mind.work_incident" { event: WorkEvent });
payload!(/// An obligation fell overdue.
    ObligationOverdue, "mind.obligation_broken" { broken: ObligationBroken });
payload!(/// A tie changed.
    TieChanged, "mind.tie_changed" { change: TieChange, cause: String });
payload!(/// Money or goods changed hands.
    Transfer, "mind.transfer" { from: Party, to: Party, what: What, amount: i64 });
payload!(/// A theft was attempted.
    Theft, "mind.theft" { thief: PersonId, victim: PersonId, ok: bool, detected: bool });
payload!(/// [NEW] Fear changed.
    FearChanged, "mind.fear_changed" { pid: PersonId, fear: f64 });
payload!(/// [NEW] A closed-form background day was summarised.
    BackgroundDay, "mind.background_day" { pid: PersonId, day: i64, meals: u32, wage: Money, rent_paid: Money });

/// Every event kind of this crate with its audience.
pub const KIND_AUDIENCES: &[(&str, Audience)] = &[
    (SkillGained::KIND, Audience::Engine),
    (MoodChanged::KIND, Audience::Engine),
    (Memory::KIND, Audience::Engine),
    (ActionChosen::KIND, Audience::Engine),
    (ActionRefused::KIND, Audience::Engine),
    (Wage::KIND, Audience::Engine),
    (RentPaid::KIND, Audience::Engine),
    (IncomeSettled::KIND, Audience::Engine),
    (WorkIncident::KIND, Audience::Engine),
    (ObligationOverdue::KIND, Audience::Engine),
    (TieChanged::KIND, Audience::Engine),
    (Transfer::KIND, Audience::Engine),
    (Theft::KIND, Audience::Engine),
    (FearChanged::KIND, Audience::Engine),
    (BackgroundDay::KIND, Audience::Engine),
];

/// One event of this crate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MindEvent {
    SkillGained(SkillGained),
    MoodChanged(MoodChanged),
    Memory(Memory),
    ActionChosen(ActionChosen),
    ActionRefused(ActionRefused),
    Wage(Wage),
    RentPaid(RentPaid),
    IncomeSettled(IncomeSettled),
    WorkIncident(WorkIncident),
    ObligationOverdue(ObligationOverdue),
    TieChanged(TieChanged),
    Transfer(Transfer),
    Theft(Theft),
    FearChanged(FearChanged),
    BackgroundDay(BackgroundDay),
}

impl MindEvent {
    /// The person the event is about (the record's actor).
    pub fn actor(&self) -> Option<PersonId> {
        match self {
            MindEvent::SkillGained(e) => Some(e.pid),
            MindEvent::MoodChanged(e) => Some(e.pid),
            MindEvent::Memory(e) => Some(e.pid),
            MindEvent::ActionChosen(e) => Some(e.pid),
            MindEvent::ActionRefused(e) => Some(e.pid),
            MindEvent::Wage(e) => Some(e.to),
            MindEvent::RentPaid(e) => Some(e.pid),
            MindEvent::IncomeSettled(e) => Some(e.pid),
            MindEvent::WorkIncident(_) => None,
            MindEvent::ObligationOverdue(e) => Some(e.broken.debtor),
            MindEvent::TieChanged(e) => Some(e.change.a),
            MindEvent::Transfer(e) => match e.from {
                Party::Person(p) => Some(p),
                _ => None,
            },
            MindEvent::Theft(e) => Some(e.thief),
            MindEvent::FearChanged(e) => Some(e.pid),
            MindEvent::BackgroundDay(e) => Some(e.pid),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            MindEvent::SkillGained(_) => SkillGained::KIND,
            MindEvent::MoodChanged(_) => MoodChanged::KIND,
            MindEvent::Memory(_) => Memory::KIND,
            MindEvent::ActionChosen(_) => ActionChosen::KIND,
            MindEvent::ActionRefused(_) => ActionRefused::KIND,
            MindEvent::Wage(_) => Wage::KIND,
            MindEvent::RentPaid(_) => RentPaid::KIND,
            MindEvent::IncomeSettled(_) => IncomeSettled::KIND,
            MindEvent::WorkIncident(_) => WorkIncident::KIND,
            MindEvent::ObligationOverdue(_) => ObligationOverdue::KIND,
            MindEvent::TieChanged(_) => TieChanged::KIND,
            MindEvent::Transfer(_) => Transfer::KIND,
            MindEvent::Theft(_) => Theft::KIND,
            MindEvent::FearChanged(_) => FearChanged::KIND,
            MindEvent::BackgroundDay(_) => BackgroundDay::KIND,
        }
    }

    /// The record envelope.
    pub fn to_event(&self, at: Instant, scope: Scope) -> Result<Event, CanonError> {
        let ev = match self {
            MindEvent::SkillGained(e) => Event::new(at, scope, e),
            MindEvent::MoodChanged(e) => Event::new(at, scope, e),
            MindEvent::Memory(e) => Event::new(at, scope, e),
            MindEvent::ActionChosen(e) => Event::new(at, scope, e),
            MindEvent::ActionRefused(e) => Event::new(at, scope, e),
            MindEvent::Wage(e) => Event::new(at, scope, e),
            MindEvent::RentPaid(e) => Event::new(at, scope, e),
            MindEvent::IncomeSettled(e) => Event::new(at, scope, e),
            MindEvent::WorkIncident(e) => Event::new(at, scope, e),
            MindEvent::ObligationOverdue(e) => Event::new(at, scope, e),
            MindEvent::TieChanged(e) => Event::new(at, scope, e),
            MindEvent::Transfer(e) => Event::new(at, scope, e),
            MindEvent::Theft(e) => Event::new(at, scope, e),
            MindEvent::FearChanged(e) => Event::new(at, scope, e),
            MindEvent::BackgroundDay(e) => Event::new(at, scope, e),
        }?;
        Ok(match self.actor() {
            Some(p) => ev.by(ActorId::Person(p)),
            None => ev,
        })
    }
}

/// Queue events as record payloads.
pub fn from_agency(e: &crate::agency::queue::AgencyEvent) -> Option<MindEvent> {
    use crate::agency::queue::AgencyEvent as A;
    match e {
        A::Chosen {
            pid,
            verb,
            role,
            target,
            pm,
            minutes,
        } => Some(MindEvent::ActionChosen(ActionChosen {
            pid: *pid,
            verb: verb.clone(),
            role: *role,
            target: *target,
            pm: *pm,
            minutes: *minutes,
        })),
        A::Refused { pid, verb, law, pm } => Some(MindEvent::ActionRefused(ActionRefused {
            pid: *pid,
            verb: verb.clone(),
            law: law.clone(),
            pm: *pm,
        })),
        A::Idle { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::person::verbs::vkey;

    #[test]
    fn kinds_unique_and_roundtrip() {
        assert!(we_core::event::check_kinds(&[KIND_AUDIENCES, we_checks::KIND_AUDIENCES]).is_ok());
        let evs = vec![
            MindEvent::SkillGained(SkillGained {
                pid: PersonId(1),
                skill: SkillId::CRAFT,
                gain: 3,
            }),
            MindEvent::ActionChosen(ActionChosen {
                pid: PersonId(1),
                verb: vkey("eat"),
                role: Some(Role::Eat),
                target: None,
                pm: 5,
                minutes: 30,
            }),
            MindEvent::FearChanged(FearChanged {
                pid: PersonId(2),
                fear: 12.5,
            }),
            MindEvent::Transfer(Transfer {
                from: Party::World,
                to: Party::Person(PersonId(3)),
                what: What::Cash,
                amount: 4,
            }),
        ];
        for e in &evs {
            let rec = e.to_event(Instant::at_minute(10), Scope::World).unwrap();
            assert_eq!(rec.kind, e.kind());
        }
        let rec = evs[0]
            .to_event(Instant::at_minute(10), Scope::World)
            .unwrap();
        assert_eq!(rec.decode::<SkillGained>().unwrap().unwrap().gain, 3);
        assert_eq!(rec.actor, Some(ActorId::Person(PersonId(1))));
    }
}
