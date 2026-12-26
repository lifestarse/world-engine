//! Senses: pure functions of the five channels at discrete levels (s08 2.3, 3.9-3.19), attention,
//! bearing, recognition, labels, language understanding, and per-observer handles.

pub mod appearance;
pub mod attention;
pub mod bearing;
pub mod channels;
pub mod core;
pub mod handles;
pub mod labels;
pub mod light;
pub mod observer;
pub mod plain;
pub mod recognize;
pub mod rooms;
pub mod sound;
pub mod traces;
pub mod understand;

pub use self::core::{heard_ids, perceive_all, perceive_one, who_hears, NoWake, SenseCtx, WakeOracle};
pub use attention::{select_attention, Focus, Noticed, Selection};
pub use bearing::{Bearing, Side, Vertical};
pub use handles::{HandleBook, RefKind};
pub use labels::{Label, LabelRegistry};
pub use observer::{senses_of, DepthWake, SenseTraits, SpeciesSenses, WakeRule};
pub use recognize::{recognize, Acquaintance, Familiarity, Recognition};
pub use traces::{perceive_traces, TraceAt};
pub use understand::{heard_text, FamilyDistance, HeardText, LangDistance};

#[cfg(test)]
mod tests;
