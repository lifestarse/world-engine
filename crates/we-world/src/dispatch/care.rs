//! \[NEW\] The rows of the menu for the care of wounds: they are done by the verbs of the world people without a controller
//! use, after the hands they need are free.

use super::*;
use we_contracts::effect::Effect;
use we_contracts::items::ItemAt;
use we_contracts::scales::{AidKind, PersonSlot, PlaceSlot, Role};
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
    pub(crate) fn hands_can_be_freed(&self, person: PersonId) -> bool {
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
        let verb = match asked {
            BANDAGE => BANDAGE,
            TOURNIQUET => TOURNIQUET,
            PRESS => PRESS,
            // To care for somebody is to do what his state asks for, as anybody beside him does.
            TEND => self.care_he_needs(person, patient),
            _ => return None,
        };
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
        self.empty_hands(person, hands, now);
        let target = who.map(|p| TargetRef::Actor(ActorId::Person(p)));
        let run = self.run_verb(person, verb, target, None);
        let mut minutes = run.minutes;
        if let (true, Some(p)) = (run.done, who) {
            // He sees the one he cares for faint or die, and does not go on as if nothing had happened.
            if let Some(m) = self.sinks_within(p, minutes) {
                minutes = m;
            }
        }
        self.emit(WorldEvent::Acted {
            person,
            verb: verb.to_string(),
            done: run.done,
            minutes: u32::try_from(minutes).unwrap_or(u32::MAX),
        });
        Some(FreeRun {
            done: run.done,
            going: false,
            minutes,
            seconds: minutes as f64 * 60.0,
            verb: verb.to_string(),
            feel: match (run.done, run.refusal) {
                (true, _) => Feel::Done,
                // It was tried and did not come off.
                (false, None | Some(RefuseReason::ContestLost)) => Feel::Partial,
                (false, Some(_)) => Feel::Refused,
            },
            refusal: run.refusal,
            degree: run.degree,
            by_leave: false,
        })
    }

    /// What somebody beside `patient` does for him: cloth on the wound that bleeds, else the hands on it; who does not
    /// bleed is laid well and watched.
    fn care_he_needs(&self, person: PersonId, patient: PersonId) -> &'static str {
        let Some(b) = self.st.people.get(patient).and_then(|p| p.body.as_ref()) else {
            return TEND;
        };
        if !b.wounds.iter().any(we_body::bleeding::bleeding_active) {
            return TEND;
        }
        // A dressed wound that still bleeds is only pressed.
        let bare = b.aid_target(AidKind::Bandage).is_some_and(|id| {
            b.wounds
                .iter()
                .any(|w| w.id == id && we_body::bleeding::bleeding_active(w))
        });
        if bare && we_sim::ports::has_bandage_in_reach(&self.st, ActorId::Person(person)) {
            BANDAGE
        } else {
            PRESS
        }
    }

    /// Frees so many of his hands: a thing goes back where it is carried, and what is carried in the hands alone (a
    /// staff) is laid down where he stands. The cloth for the wound stays in the hand.
    fn empty_hands(&mut self, person: PersonId, want: u8, at: Instant) {
        let me = ActorId::Person(person);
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
        let held: Vec<(ItemId, Option<PersonSlot>)> = self
            .st
            .items
            .on(me)
            .into_iter()
            .filter(|i| {
                i.at.in_hand_of(me) && !self.st.attached.contains(&i.id) && !serves(i.spec.as_str())
            })
            .map(|i| {
                let spec = i.spec.as_str();
                let slot = we_sim::gear::stow_slot(spec, i.kind)
                    .filter(|s| *s != PersonSlot::Bag || !we_sim::gear::too_big_for_bag(spec));
                (i.id, slot)
            })
            .collect();
        for (item, slot) in held {
            if we_sim::gear::hands_free(&self.st, person, works, None) >= want {
                return;
            }
            if let Some(slot) = slot {
                let to = ItemAt::Person { holder: me, slot };
                if self.apply_one(Effect::ItemMoved { item, to }, at) {
                    continue;
                }
            }
            let Some(holder) = self.st.whereabouts.place_of(me) else {
                return;
            };
            let to = ItemAt::Place {
                slot: PlaceSlot::Place,
                holder,
                pos: None,
            };
            self.apply_one(Effect::ItemMoved { item, to }, at);
        }
    }

    /// The first of the next `minutes` in which blood loss, under the hands that press now, takes the consciousness of a
    /// person, or the life of one who has none. None = he gets through them.
    fn sinks_within(&self, who: PersonId, minutes: i64) -> Option<i64> {
        let b = self.st.people.get(who)?.body.as_ref()?;
        if !b.vit.alive {
            return Some(1);
        }
        let volume = b.blood_volume_l();
        let end = if b.vit.conscious() {
            b.blood.faint_l(volume).min(b.blood.death_l(volume))
        } else {
            b.blood.death_l(volume)
        };
        (1..minutes).find(|m| {
            let lost = we_body::bleeding::total_loss_l(&b.wounds, *m as f64 * 60.0, &b.press);
            b.blood.lost_l + lost >= end
        })
    }
}
