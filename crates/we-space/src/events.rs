//! Typed event payloads of the space crate (s09 4, events table). Kinds are `"space.<name>"`.

use serde::{Deserialize, Serialize};
use we_contracts::keys::{DoorId, ExitId, SideId, ZoneId};
use we_contracts::scales::DoorState;
use we_core::event::{Audience, EventPayload};
use we_core::id::{ActorId, ItemId, PlaceId};

macro_rules! payload {
    ($name:ident, $kind:literal) => {
        impl EventPayload for $name {
            const KIND: &'static str = $kind;
        }
    };
}

/// A person was put into the world at a place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placed {
    pub person: ActorId,
    pub place: PlaceId,
}
payload!(Placed, "space.placed");

/// A person left a place for another.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Left {
    pub person: ActorId,
    pub place: PlaceId,
    pub to: PlaceId,
}
payload!(Left, "space.left");

/// A person arrived.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Arrived {
    pub person: ActorId,
    pub place: PlaceId,
}
payload!(Arrived, "space.arrived");

/// The state of a door changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DoorChanged {
    pub door: DoorId,
    pub from: DoorState,
    pub to: DoorState,
    pub actor: Option<ActorId>,
    pub verb: crate::doors::DoorVerb,
}
payload!(DoorChanged, "space.door_changed");

/// A door made a sound (knock, slam, ring, break).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DoorSound {
    pub door: DoorId,
    pub kind: crate::doors::DoorSoundKind,
    /// Level at 1 m, dB SPL; None = inputs missing.
    pub level_db: Option<f64>,
}
payload!(DoorSound, "space.door_sound");

/// A door was broken open.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DoorBroken {
    pub door: DoorId,
    pub force_n: f64,
    pub strength_n: f64,
}
payload!(DoorBroken, "space.door_broken");

/// An item changed place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemMoved {
    pub item: ItemId,
    pub from: we_contracts::items::ItemAt,
    pub to: we_contracts::items::ItemAt,
    pub actor: Option<ActorId>,
}
payload!(ItemMoved, "space.item_moved");

/// An item changed owner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OwnerChanged {
    pub item: ItemId,
    pub from: Option<ActorId>,
    pub to: Option<ActorId>,
}
payload!(OwnerChanged, "space.owner_changed");

/// A hidden item was found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemFound {
    pub item: ItemId,
    pub actor: ActorId,
}
payload!(ItemFound, "space.item_found");

/// A member left a formation slot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RankLeft {
    pub side: SideId,
    pub rank: u32,
    pub file: u32,
    pub person: ActorId,
}
payload!(RankLeft, "space.rank_left");

/// A gap of the front rank was taken by a member from behind (who walks there).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GapFilled {
    pub side: SideId,
    pub rank: u32,
    pub file: u32,
    pub person: ActorId,
}
payload!(GapFilled, "space.gap_filled");

/// More enemies on a member than friends beside him.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnemyOutnumber {
    pub person: ActorId,
    pub enemies: Vec<ActorId>,
    pub own: u32,
}
payload!(EnemyOutnumber, "space.enemy_outnumber");

/// An enemy on an open flank.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnemyFlank {
    pub person: ActorId,
    pub enemies: Vec<ActorId>,
}
payload!(EnemyFlank, "space.enemy_flank");

/// An enemy in the rear.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnemyRear {
    pub person: ActorId,
    pub enemies: Vec<ActorId>,
}
payload!(EnemyRear, "space.enemy_rear");

/// A fugitive was caught.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Caught {
    pub fugitive: ActorId,
    pub pursuer: ActorId,
    pub at_s: f64,
}
payload!(Caught, "space.caught");

/// A fugitive left through an exit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Exited {
    pub fugitive: ActorId,
    pub exit: ExitId,
    pub to: Option<PlaceId>,
}
payload!(Exited, "space.exited");

/// A fugitive is out of every pursuer's senses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Escaped {
    pub fugitive: ActorId,
    pub place: PlaceId,
}
payload!(Escaped, "space.escaped");

/// Chest compression in a crowd.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChestCompression {
    pub person: Option<ActorId>,
    pub force_n: f64,
    pub ventilation: f64,
    pub seconds: f64,
}
payload!(ChestCompression, "space.chest_compression");

/// Knocked down by a crowd.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KnockedDown {
    pub person: Option<ActorId>,
    pub force_n: f64,
    pub at_s: f64,
}
payload!(KnockedDown, "space.knocked_down");

/// A zone was taken.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ZoneTaken {
    pub zone: ZoneId,
    pub side: SideId,
}
payload!(ZoneTaken, "space.zone_taken");

/// A zone is contested.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ZoneContested {
    pub zone: ZoneId,
    pub sides: Vec<SideId>,
}
payload!(ZoneContested, "space.zone_contested");

/// Every kind owned by the crate with its audience.
pub const KINDS: &[(&str, Audience)] = &[
    (Placed::KIND, Audience::Engine),
    (Left::KIND, Audience::Engine),
    (Arrived::KIND, Audience::Engine),
    (DoorChanged::KIND, Audience::Engine),
    (DoorSound::KIND, Audience::Engine),
    (DoorBroken::KIND, Audience::Engine),
    (ItemMoved::KIND, Audience::Engine),
    (OwnerChanged::KIND, Audience::Engine),
    (ItemFound::KIND, Audience::Engine),
    (RankLeft::KIND, Audience::Engine),
    (GapFilled::KIND, Audience::Engine),
    (EnemyOutnumber::KIND, Audience::Engine),
    (EnemyFlank::KIND, Audience::Engine),
    (EnemyRear::KIND, Audience::Engine),
    (Caught::KIND, Audience::Engine),
    (Exited::KIND, Audience::Engine),
    (Escaped::KIND, Audience::Engine),
    (ChestCompression::KIND, Audience::Engine),
    (KnockedDown::KIND, Audience::Engine),
    (ZoneTaken::KIND, Audience::Engine),
    (ZoneContested::KIND, Audience::Engine),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_unique_and_prefixed() {
        assert!(we_core::event::check_kinds(&[KINDS]).is_ok());
        assert!(KINDS.iter().all(|(k, _)| k.starts_with("space.")));
    }
}
