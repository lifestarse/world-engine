//! Fire (s09 2.8, 3.17): fuels and spread, sources, wildland cells, compartment fire, smoke, radiant heat and
//! burns, kindling and hearths.

pub mod compartment;
pub mod dose;
pub mod fuel;
pub mod hearths;
pub mod kindle;
pub mod radiant;
pub mod smoke;
pub mod sources;
pub mod wild;

use serde::{Deserialize, Serialize};
use we_core::rng::{KeyHasher, KeyPart};

macro_rules! small_id {
    ($(#[$m:meta])* $name:ident, $tag:literal) => {
        $(#[$m])*
        #[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u32);
        impl KeyPart for $name {
            fn absorb(&self, h: &mut KeyHasher) {
                h.dense($tag, self.0);
            }
        }
    };
}

small_id!(
    /// A wildland fire cell (one scene cell or a hand-built patch).
    FireCellId, "environ.fire_cell");
small_id!(
    /// A fire source (candle, lamp, torch, campfire).
    SourceId, "environ.fire_source");
small_id!(
    /// A room of a building fire.
    RoomId, "environ.fire_room");

/// What a fire event is about.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FireTarget {
    Cell(FireCellId),
    Source(SourceId),
    Room(RoomId),
}

/// Kind of a fire event (s09 4 events table).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FireEventKind {
    Ignited,
    KindleFailed,
    Spread,
    BurntOut,
    OutRain,
    SourceOut,
    Extinguished,
    /// Flashover: the room reached its full heat release.
    RoomFull,
    RoomDecay,
    RoomOut,
    RoomSpread,
}

/// One fire event, stamped with the fire clock (s since the fire state began).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FireEvent {
    pub t_s: f64,
    pub kind: FireEventKind,
    pub target: FireTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<FireTarget>,
}

/// RNG domains of this crate.
pub const DOMAIN_IGNITE: we_core::rng::Domain = we_core::rng::Domain("environ.fire.ignite");
pub const DOMAIN_KINDLE: we_core::rng::Domain = we_core::rng::Domain("environ.fire.kindle");
