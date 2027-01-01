//! \[NEW\] A row of the menu before ids and ranks are assigned. What a row does when it is chosen cannot be set from outside: an
//! act, a verb of the world and a door want the leave of the judge that lets it begin (`dispatch::May`), so no row stands in
//! a menu that nobody has judged.

use super::*;
use crate::dispatch::May;
use we_contracts::control::{Frame, Quantity};
use we_contracts::keys::ClassId;
use we_contracts::scales::Role;

pub(super) struct Draft {
    pub verb: String,
    pub class: MoveClass,
    pub target: Option<EntityRef>,
    pub target_kind: TargetKind,
    pub cost: CostClass,
    pub urgent: bool,
    kind: MenuKind,
}

/// A row that the judges of an act do not know: the scene offers it by its own law, it only walks, or he does nothing.
pub(super) enum Step {
    Link(we_links::ActionId, Target),
    Fight(String, Option<ActorId>),
    Go(PlaceId),
    Leave(PlaceId),
    Travel(SiteId),
    /// One of `SAFE_VERBS`.
    Idle(&'static str),
    Wait,
}

/// An act about one thing or person, or about nobody.
pub(super) fn act_on(
    class: ClassId,
    patient: Option<EntityRef>,
    amount: Option<Quantity>,
) -> Frame {
    Frame {
        class,
        roles: patient.into_iter().map(|p| (Role::Patient, p)).collect(),
        amount,
        topic: None,
        due_days: None,
    }
}

impl Draft {
    fn row(verb: &str, minutes: f64, kind: MenuKind) -> Draft {
        Draft {
            verb: verb.to_string(),
            class: move_class(false, None, Some(verb)),
            target: None,
            target_kind: TargetKind::None,
            cost: stage::cost_class(minutes),
            urgent: false,
            kind,
        }
    }

    /// The row `verb` that does a free act.
    pub fn act(verb: &str, frame: Frame, may: May) -> Draft {
        Draft::row(verb, may.seconds() / 60.0, MenuKind::Free { frame })
    }

    /// The row of a verb of the world.
    pub fn world(verb: &str, target: Option<TargetRef>, may: May) -> Draft {
        let kind = MenuKind::World {
            verb: verb.to_string(),
            target,
        };
        Draft::row(verb, may.seconds() / 60.0, kind)
    }

    /// The row of a verb done to the door of a place.
    pub fn door(verb: &str, place: PlaceId, may: May) -> Draft {
        let kind = MenuKind::Door {
            verb: verb.to_string(),
            place,
        };
        Draft::row(verb, may.seconds() / 60.0, kind)
    }

    /// A row without a judge of its own.
    pub fn step(verb: &str, step: Step) -> Draft {
        let kind = match step {
            Step::Link(action, target) => MenuKind::Link { action, target },
            Step::Fight(key, target) => MenuKind::Fight { key, target },
            Step::Go(to) => MenuKind::Go { to },
            Step::Leave(to) => MenuKind::Leave { to },
            Step::Travel(to) => MenuKind::Travel { to },
            Step::Wait => MenuKind::Wait,
            Step::Idle(verb) => MenuKind::World {
                verb: verb.to_string(),
                target: None,
            },
        };
        Draft {
            cost: CostClass::Moments,
            ..Draft::row(verb, 0.0, kind)
        }
    }

    /// The row with what it is done to.
    pub fn at(mut self, target: EntityRef, kind: TargetKind) -> Draft {
        (self.target, self.target_kind) = (Some(target), kind);
        self
    }

    pub fn in_class(mut self, class: MoveClass) -> Draft {
        self.class = class;
        self
    }

    pub fn kind(&self) -> &MenuKind {
        &self.kind
    }

    pub fn into_kind(self) -> MenuKind {
        self.kind
    }
}
