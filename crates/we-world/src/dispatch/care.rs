//! \[NEW\] The rows of the menu for the care of wounds: they are done by the verbs of the world people without a controller
//! use, after the hands they need are free.

use super::*;
use we_contracts::scales::Role;
use we_sim::action::{BANDAGE, PRESS, TEND};

/// The classes of these rows stand in no catalogue: only a row of the menu carries one.
const CARE: &str = "care_row.";
const TOURNIQUET: &str = "tourniquet";

/// The class of the row for a verb of care.
pub(crate) fn care_class(verb: &str) -> Option<ClassId> {
    ClassId::new(format!("{CARE}{verb}")).ok()
}

impl<S: EventStore> Engine<S> {
    /// Whether a verb of care that fails for want of a hand could be done once he puts away or lays down what he holds.
    fn hands_can_be_freed(&self, person: PersonId) -> bool {
        let works = self
            .st
            .people
            .get(person)
            .and_then(|p| p.body.as_ref())
            .map_or([false; 2], |b| b.hands_work());
        let me = ActorId::Person(person);
        works.contains(&true)
            && self
                .st
                .items
                .on(me)
                .into_iter()
                .any(|i| i.at.in_hand_of(me) && !self.st.attached.contains(&i.id))
    }

    /// The verb a row of care is done by; None = it is no such row.
    fn care_verb(&self, asked: &str, person: PersonId, patient: PersonId) -> Option<&'static str> {
        match asked {
            BANDAGE => Some(BANDAGE),
            TOURNIQUET => Some(TOURNIQUET),
            PRESS => Some(PRESS),
            // To care for somebody is to do what his state asks for, as anybody beside him does.
            TEND => Some(we_sim::care::help_verb(
                &self.st,
                person,
                patient,
                self.st.now,
            )),
            _ => None,
        }
    }

    /// Whether a row of care can be done to himself (`who` None) or to somebody, now or once he has put away what his hands
    /// hold.
    pub(crate) fn judge_care(
        &self,
        person: PersonId,
        verb: &str,
        who: Option<PersonId>,
    ) -> Result<May, RefuseReason> {
        let verb = self.care_verb(verb, person, who.unwrap_or(person));
        let verb = verb.ok_or(RefuseReason::NoOutcome)?;
        let target = who.map(|p| TargetRef::Actor(ActorId::Person(p)));
        let ask = VerbAsk::of(verb, target);
        self.judge_request(person, &ask, self.hands_can_be_freed(person))
    }

    /// The act of a row of care; None = the frame is none.
    pub(super) fn care_act(
        &mut self,
        c: ControllerId,
        person: PersonId,
        frame: &Frame,
    ) -> Option<FreeRun> {
        let asked = frame.class.as_str().strip_prefix(CARE)?;
        let who = frame.roles.get(&Role::Patient).and_then(|r| match r {
            EntityRef::Known(h) | EntityRef::Stranger(h) => {
                match self.sessions.get(&c)?.resolve(h.0)? {
                    HKey::Actor(ActorId::Person(p)) => Some(p),
                    _ => None,
                }
            }
            _ => None,
        });
        let patient = who.unwrap_or(person);
        // His state now, not that of the last time somebody looked.
        let now = self.st.now;
        self.catch_up(patient, now);
        let verb = self.care_verb(asked, person, patient)?;
        let hands = match verb {
            TEND => 0,
            PRESS => self
                .st
                .people
                .get(patient)
                .and_then(|p| p.body.as_ref())
                .map_or(1, |b| {
                    b.wounds
                        .iter()
                        .filter(|w| we_body::bleeding::bleeding_active(w))
                        .count()
                        .clamp(1, 2) as u8
                }),
            _ => 1,
        };
        self.empty_hands(person, hands);
        let target = who.map(|p| TargetRef::Actor(ActorId::Person(p)));
        let run = self.run_world_verb(person, &VerbAsk::of(verb, target));
        let minutes = run.minutes;
        if let (true, Some(p), Some(s)) = (run.done, who, self.sessions.get_mut(&c)) {
            // He sees what becomes of him meanwhile (`watch_the_cared_for`).
            s.tending = Some((p, now.minute().0.saturating_add(minutes)));
        }
        Some(FreeRun {
            done: run.done,
            going: false,
            minutes,
            seconds: minutes as f64 * 60.0,
            verb: verb.to_string(),
            feel: run.feel(),
            refusal: run.refusal,
            degree: run.degree,
            by_leave: false,
        })
    }

    /// Frees so many of his hands (`we_sim::gear::out_of_hands`). The cloth for the wound stays in the hand.
    fn empty_hands(&mut self, person: PersonId, want: u8) {
        let works = self
            .st
            .people
            .get(person)
            .and_then(|p| p.body.as_ref())
            .map_or([false; 2], |b| b.hands_work());
        let want = want.min(works.iter().filter(|w| **w).count() as u8);
        let serves = |spec: &str| {
            we_sim::ports::BANDAGE_SPECS.contains(&spec)
                || we_sim::ports::TOURNIQUET_SPECS.contains(&spec)
        };
        let short = want.saturating_sub(we_sim::gear::hands_free(&self.st, person, works, None));
        let here = we_sim::agents::where_at(&self.st, person, self.st.now);
        let idle =
            we_sim::gear::out_of_hands(&self.st, person, short, here, |i| serves(i.spec.as_str()));
        self.stow(idle);
    }
}
