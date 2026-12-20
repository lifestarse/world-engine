//! Knowledge: the sealed per-agent epistemic ledger (s08 2.2, 3.1-3.8, 3.20-3.21, 8.1-8.5).

pub mod bridge;
pub mod evidence;
pub mod experiment;
pub mod ledger;
pub mod port;
pub mod refs;
pub mod rumor;
pub mod salience;
pub mod seed;
pub mod telling;
pub mod upkeep;
pub mod value;

pub use evidence::{EvidenceId, GodView, WorldEvidence};
pub use experiment::{ExperimentResult, Oracle, Query};
pub use ledger::{at_years, years, Belief, Fate, KnowerMemory, Learn, Ledger, LedgerSnapshot, Ranked, Record, RecordId, Suspension, Verdict};
pub use port::{AgentPort, Claim, PortVerdict, SelfCard, View, ViewItem};
pub use refs::{Fact, PersonRef, PortProvenance, Provenance, Subject, TellerRef};
pub use salience::{salience, MindPort, SalienceEvent};
pub use seed::KnowledgeService;
pub use telling::{HeardUtterance, Tie};
pub use value::Value;

#[cfg(test)]
mod tests;
