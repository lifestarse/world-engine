//! Exit codes and the JSON error envelope of the CLI (ARCHITECTURE.md 10.3).
//!
//! Exit codes (all from 10.3): 0 ok, 1 usage, 2 verification failed, 3 version mismatch, 4 runtime
//! failure (I/O, a locked save, a save whose snapshot a writer kept replacing during the read
//! (`busy`), a genesis that found no place, an engine error; DECISIONS.md 20).
//! Exit 3 covers a save written by another record or snapshot format, engine, RNG or embedded-data
//! version (`version_mismatch`) or by another names generator (`names_generator`, s05 8.10). A
//! manifest.json that names this build but disagrees with the log is damage: exit 2,
//! `manifest_mismatch`.
use crate::inspect::InspectError;
use serde_json::{json, Value};
use we_core::record::StoreError;
use we_world::{
    AttachError, ControlError, EngineError, GenesisError, LoadError, RollbackError, SceneError,
};

/// Everything went well.
pub const EXIT_OK: i32 = 0;
/// Bad command line or bad input file (10.3).
pub const EXIT_USAGE: i32 = 1;
/// The save failed verification (10.3).
pub const EXIT_VERIFY: i32 = 2;
/// The save was written by another record or snapshot format, engine, RNG or embedded-data version
/// (10.3), or by another names generator (s05 8.10).
pub const EXIT_VERSION: i32 = 3;
/// A runtime failure (10.3): I/O, a locked save, a save whose snapshot a writer kept replacing
/// during the read (`busy`), a genesis that found no place, an engine error.
pub const EXIT_RUNTIME: i32 = 4;

/// A failure of one command: an exit code, a stable snake_case code and a detail text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliError {
    pub exit: i32,
    pub code: &'static str,
    pub detail: String,
}

impl CliError {
    pub fn new(exit: i32, code: &'static str, detail: impl Into<String>) -> CliError {
        CliError {
            exit,
            code,
            detail: detail.into(),
        }
    }
    pub fn usage(code: &'static str, detail: impl Into<String>) -> CliError {
        CliError::new(EXIT_USAGE, code, detail)
    }
    pub fn runtime(code: &'static str, detail: impl Into<String>) -> CliError {
        CliError::new(EXIT_RUNTIME, code, detail)
    }
    pub fn verify(code: &'static str, detail: impl Into<String>) -> CliError {
        CliError::new(EXIT_VERIFY, code, detail)
    }
    /// The JSON line printed for this error.
    pub fn to_json(&self) -> Value {
        json!({
            "ok": false,
            "exit": self.exit,
            "error": {"code": self.code, "detail": self.detail},
        })
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

impl From<StoreError> for CliError {
    fn from(e: StoreError) -> CliError {
        let d = e.to_string();
        match e {
            // `found` is manifest.json. If it names this build, the manifest row of the log does
            // not (`Record::versions`, or the copy of the log for `--dry-run`): the save is
            // damaged, and no other build would open it.
            StoreError::VersionMismatch { found } if found == we_world::engine::versions() => {
                CliError::verify(
                    "manifest_mismatch",
                    "manifest.json names this build but differs from the manifest row of the log",
                )
            }
            StoreError::VersionMismatch { .. } => {
                CliError::new(EXIT_VERSION, "version_mismatch", d)
            }
            StoreError::ManifestMissing => CliError::verify("manifest_missing", d),
            StoreError::Corrupt(_) => CliError::verify("corrupt", d),
            StoreError::ChainBroken(_) => CliError::verify("chain_broken", d),
            StoreError::Locked => CliError::runtime("locked", d),
            StoreError::ReadOnly(_) => CliError::runtime("read_only", d),
            StoreError::NotKept(_) => CliError::usage("not_kept", d),
            StoreError::BeforeSeal => CliError::usage("before_seal", d),
            StoreError::StaleSeq { .. } => CliError::runtime("stale_seq", d),
            StoreError::Io(_) => CliError::runtime("io", d),
        }
    }
}

impl From<GenesisError> for CliError {
    fn from(e: GenesisError) -> CliError {
        let d = e.to_string();
        match e {
            GenesisError::Config(_) => CliError::usage("config", d),
            GenesisError::Spec(_) => CliError::usage("genesis_spec", d),
            GenesisError::NotEmpty => CliError::usage("not_empty", d),
            GenesisError::Store(s) => CliError::from(s),
            GenesisError::Cosmos(_)
            | GenesisError::NoSuitablePlace { .. }
            | GenesisError::Sim(_)
            | GenesisError::Acts(_) => CliError::runtime("genesis", d),
        }
    }
}

impl From<LoadError> for CliError {
    fn from(e: LoadError) -> CliError {
        let d = e.to_string();
        match e {
            LoadError::VersionMismatch { .. } => CliError::new(EXIT_VERSION, "version_mismatch", d),
            LoadError::NamesGenerator { .. } => CliError::new(EXIT_VERSION, "names_generator", d),
            LoadError::Store(s) => CliError::from(s),
            LoadError::Empty => CliError::runtime("empty", d),
            LoadError::Snapshot(_) => CliError::verify("snapshot", d),
            LoadError::Drift(_) => CliError::verify("drift", d),
            LoadError::Replay(_) => CliError::verify("replay", d),
            LoadError::Genesis(g) => CliError::from(g),
            LoadError::WorldKeys(_) => CliError::usage("config", d),
        }
    }
}

impl From<RollbackError> for CliError {
    fn from(e: RollbackError) -> CliError {
        let d = e.to_string();
        match e {
            RollbackError::NotKept(_) => CliError::usage("not_kept", d),
            RollbackError::Store(s) => CliError::from(s),
            // A save point of another build is a build mismatch, exactly as on open (10.2).
            RollbackError::VersionMismatch { .. } => {
                CliError::new(EXIT_VERSION, "version_mismatch", d)
            }
            RollbackError::NamesGenerator { .. } => {
                CliError::new(EXIT_VERSION, "names_generator", d)
            }
            RollbackError::Snapshot(_) => CliError::verify("snapshot", d),
            RollbackError::Commit(_) => CliError::runtime("commit_failed", d),
        }
    }
}

/// Stable code of an attach failure (also the protocol error code).
pub fn attach_code(e: &AttachError) -> &'static str {
    match e {
        AttachError::UnknownPerson(_) => "unknown_person",
        AttachError::Dead(_) => "dead",
        AttachError::NoBody(_) => "no_body",
        AttachError::Taken(..) => "taken",
        AttachError::Commit(_) => "commit_failed",
    }
}

/// Stable code of a controller-port failure.
pub fn control_code(e: &ControlError) -> &'static str {
    match e {
        ControlError::NotAttached(_) => "not_attached",
        ControlError::Died(_) => "died",
        ControlError::NotAsked(_) => "not_asked",
        ControlError::OnAutopilot(_) => "autopilot",
        ControlError::Observation(_) => "observation",
        ControlError::Commit(_) => "commit_failed",
        ControlError::Engine(e) => engine_code(e),
    }
}

/// Stable code of a scene failure.
pub fn scene_code(e: &SceneError) -> &'static str {
    match e {
        SceneError::StartBeforeClock => "scene_before_clock",
        SceneError::Spec(_) => "scene_spec",
        SceneError::Actor(_) => "scene_actor",
        SceneError::Held(_) => "scene_held",
        SceneError::NoPlace(_) => "scene_no_place",
        SceneError::Link(_) => "scene_link",
        SceneError::Unknown => "unknown_scene",
        SceneError::Commit(_) => "commit_failed",
    }
}

/// Protocol error code of a failed rollback. Every variant is named, so a new one needs its own decision.
pub fn rollback_code(e: &RollbackError) -> &'static str {
    match e {
        RollbackError::NotKept(_) => "not_kept",
        RollbackError::Commit(_) => "commit_failed",
        RollbackError::VersionMismatch { .. } => "version_mismatch",
        RollbackError::NamesGenerator { .. } => "names_generator",
        RollbackError::Store(_) | RollbackError::Snapshot(_) => "rollback",
    }
}

/// Stable code of an engine failure (also the protocol error code).
pub fn engine_code(e: &EngineError) -> &'static str {
    match e {
        EngineError::Store(_) => "store",
        EngineError::Sim(_) => "sim",
        EngineError::Snapshot(_) => "snapshot",
        EngineError::Scene(s) => scene_code(s),
        EngineError::SpanTooLong { .. } => "span_too_long",
        EngineError::Laws(_) => "laws",
        EngineError::Commit(_) => "commit_failed",
    }
}

impl From<AttachError> for CliError {
    fn from(e: AttachError) -> CliError {
        match e {
            // Not a usage error: the save could not be written.
            AttachError::Commit(_) => CliError::runtime(attach_code(&e), e.to_string()),
            _ => CliError::usage(attach_code(&e), e.to_string()),
        }
    }
}

/// A failure of the engine itself (a step, a snapshot) is a runtime failure. Only a span no run may cover and
/// laws that are not accepted are the user's mistake.
impl From<EngineError> for CliError {
    fn from(e: EngineError) -> CliError {
        match e {
            EngineError::Store(s) => CliError::from(s),
            EngineError::SpanTooLong { .. } | EngineError::Laws(_) => {
                CliError::usage(engine_code(&e), e.to_string())
            }
            other => CliError::runtime(engine_code(&other), other.to_string()),
        }
    }
}

/// Only a selector that names something unknown or asks for more than one answer holds is the user's mistake; a log that cannot be read or
/// a world without a fingerprint is a runtime failure.
impl From<InspectError> for CliError {
    fn from(e: InspectError) -> CliError {
        match e.code {
            "not_found" | "hours" => CliError::usage(e.code, e.detail),
            _ => CliError::runtime(e.code, e.detail),
        }
    }
}

impl From<ControlError> for CliError {
    fn from(e: ControlError) -> CliError {
        match e {
            ControlError::Engine(inner) => CliError::from(inner),
            other => CliError::runtime(control_code(&other), other.to_string()),
        }
    }
}

impl From<std::io::Error> for CliError {
    fn from(e: std::io::Error) -> CliError {
        CliError::runtime("io", e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_errors_map_to_the_spec_exit_codes() {
        let other = we_core::canon::Versions {
            engine: "0.0.0".into(),
            ..we_world::engine::versions()
        };
        let vm = CliError::from(StoreError::VersionMismatch { found: other });
        assert_eq!((vm.exit, vm.code), (EXIT_VERSION, "version_mismatch"));
        assert_eq!(
            CliError::from(StoreError::Corrupt("x".into())).exit,
            EXIT_VERIFY
        );
        assert_eq!(CliError::from(StoreError::Locked).exit, EXIT_RUNTIME);
        assert_eq!(
            CliError::from(StoreError::NotKept(we_core::id::EventSeq(3))).exit,
            EXIT_USAGE
        );
        let e = CliError::usage("bad", "detail");
        let j = e.to_json();
        assert_eq!(j["ok"], false);
        assert_eq!(j["exit"], 1);
        assert_eq!(j["error"]["code"], "bad");
    }

    /// A manifest.json of this build over the log of another one is a damaged save (exit 2) on
    /// every path that opens a store, not a save to be opened with another build (exit 3).
    #[test]
    fn a_manifest_of_this_build_that_disagrees_with_the_log_is_damage() {
        let mismatch = || StoreError::VersionMismatch {
            found: we_world::engine::versions(),
        };
        let errors = [
            CliError::from(mismatch()),
            CliError::from(LoadError::Store(mismatch())),
            CliError::from(GenesisError::Store(mismatch())),
            CliError::from(RollbackError::Store(mismatch())),
            CliError::from(EngineError::Store(mismatch())),
        ];
        for e in errors {
            assert_eq!((e.exit, e.code), (EXIT_VERIFY, "manifest_mismatch"), "{e}");
            assert!(e.detail.contains("manifest row of the log"), "{e}");
        }
    }

    #[test]
    fn a_broken_person_is_not_a_bad_scene_spec() {
        let broken = we_links::population::ActorError::NoBody(we_core::id::PersonId(1));
        let code = engine_code(&EngineError::Scene(SceneError::Actor(broken)));
        assert_eq!(code, "scene_actor");
        assert_ne!(code, scene_code(&SceneError::Spec("x".into())));
    }

    #[test]
    fn load_errors_keep_version_and_verification_apart() {
        let vm = LoadError::VersionMismatch {
            save: "a".into(),
            engine: "b".into(),
        };
        assert_eq!(CliError::from(vm).exit, EXIT_VERSION);
        assert_eq!(
            CliError::from(LoadError::Drift("d".into())).exit,
            EXIT_VERIFY
        );
        // A save of another names generator is a build mismatch, with its own stable code (s05 8.10).
        let ng = CliError::from(LoadError::NamesGenerator {
            save: we_core::canon::Hash128::ZERO,
            engine: we_core::canon::Hash128::ZERO,
        });
        assert_eq!((ng.exit, ng.code), (EXIT_VERSION, "names_generator"));
        assert_eq!(CliError::from(LoadError::Empty).exit, EXIT_RUNTIME);
        assert_eq!(
            CliError::from(GenesisError::Config("c".into())).exit,
            EXIT_USAGE
        );
    }

    /// Rollback makes the same two snapshot checks as open (ARCHITECTURE.md 10.2), so a save point
    /// of another build gets the same exit and codes; only a damaged one fails verification.
    #[test]
    fn rollback_errors_keep_version_and_verification_apart() {
        let vm = CliError::from(RollbackError::VersionMismatch {
            save: "snapshot format 1".into(),
            engine: "snapshot format 2".into(),
        });
        assert_eq!((vm.exit, vm.code), (EXIT_VERSION, "version_mismatch"));
        assert!(
            vm.detail.contains("snapshot format 1") && vm.detail.contains("snapshot format 2"),
            "both sides are named: {}",
            vm.detail
        );
        let ng = CliError::from(RollbackError::NamesGenerator {
            save: we_core::canon::Hash128::ZERO,
            engine: we_core::canon::Hash128::ZERO,
        });
        assert_eq!((ng.exit, ng.code), (EXIT_VERSION, "names_generator"));
        let damaged = CliError::from(RollbackError::Snapshot("x".into()));
        assert_eq!((damaged.exit, damaged.code), (EXIT_VERIFY, "snapshot"));
    }

    /// The serve protocol tells a save point of another build from a damaged one too.
    #[test]
    fn rollback_protocol_codes_name_a_save_point_of_another_build() {
        let zero = we_core::canon::Hash128::ZERO;
        let codes = [
            (RollbackError::NotKept(we_core::id::EventSeq(3)), "not_kept"),
            (RollbackError::Commit("x".into()), "commit_failed"),
            (
                RollbackError::VersionMismatch {
                    save: "a".into(),
                    engine: "b".into(),
                },
                "version_mismatch",
            ),
            (
                RollbackError::NamesGenerator {
                    save: zero,
                    engine: zero,
                },
                "names_generator",
            ),
            (RollbackError::Store(StoreError::Locked), "rollback"),
            (RollbackError::Snapshot("x".into()), "rollback"),
        ];
        for (e, code) in codes {
            assert_eq!(rollback_code(&e), code, "{e}");
        }
    }

    /// Only the cosmos knows the fan-out of the address tree, so a planet path outside it passes the
    /// check of the spec file. It is still a bad input file, not a failed genesis (DECISIONS.md 41).
    #[test]
    fn a_planet_path_outside_the_tree_is_a_bad_genesis_spec() {
        let spec: we_contracts::genesis::GenesisSpec =
            serde_json::from_value(json!({"planet_preset": {"path": [0, 0, 0, 0, 12]}})).unwrap();
        let cfg = we_world::EngineConfig {
            cosmos_subdiv: 2,
            ..we_world::EngineConfig::default()
        };
        let Err(e) = we_world::genesis::derive(we_core::id::WorldSeed(1), &spec, &cfg) else {
            panic!("a world on a planet that does not exist");
        };
        let cli = CliError::from(e);
        assert_eq!((cli.exit, cli.code), (EXIT_USAGE, "genesis_spec"), "{cli}");
        assert!(cli.detail.contains("there is no planet 12"), "{cli}");
        // A failure of the model is not blamed on the input file.
        let model = CliError::from(GenesisError::Cosmos("no sky".into()));
        assert_eq!((model.exit, model.code), (EXIT_RUNTIME, "genesis"));
    }

    /// Nor can the check of the spec file know which species a planet has.
    #[test]
    fn a_species_the_planet_does_not_have_is_a_bad_genesis_spec() {
        let species = we_contracts::keys::SpeciesId(12345);
        let spec = we_contracts::genesis::GenesisSpec {
            species: Some(species),
            ..Default::default()
        };
        let cfg = we_world::EngineConfig {
            cosmos_subdiv: 2,
            ..we_world::EngineConfig::default()
        };
        let Err(e) = we_world::genesis::derive(we_core::id::WorldSeed(1), &spec, &cfg) else {
            panic!("a world of a species that does not exist");
        };
        let cli = CliError::from(e);
        assert_eq!((cli.exit, cli.code), (EXIT_USAGE, "genesis_spec"), "{cli}");
        assert!(cli.detail.contains(&species.to_string()), "{cli}");
    }

    /// A world without a fingerprint (its snapshot does not serialize) is a runtime failure with
    /// its own code, never a usage error and never a zero hash (external review B1).
    #[test]
    fn engine_errors_are_runtime_failures_with_stable_codes() {
        let snap = CliError::from(EngineError::Snapshot("canon: non-finite number".into()));
        assert_eq!((snap.exit, snap.code), (EXIT_RUNTIME, "snapshot"));
        let scene = CliError::from(EngineError::Scene(SceneError::Unknown));
        assert_eq!((scene.exit, scene.code), (EXIT_RUNTIME, "unknown_scene"));
        assert_eq!(
            CliError::from(EngineError::Store(StoreError::Locked)).exit,
            EXIT_RUNTIME
        );
    }

    /// far-skip-rollup#1: a span no run may cover is a bad argument, not a failed engine.
    #[test]
    fn a_span_that_is_too_long_is_a_usage_error() {
        let e = CliError::from(EngineError::SpanTooLong {
            max_years: we_world::engine::MAX_RUN_YEARS,
        });
        assert_eq!((e.exit, e.code), (EXIT_USAGE, "span_too_long"));
        assert!(e.detail.contains("at most 10000 years"), "{e}");
    }

    #[test]
    fn laws_that_are_refused_are_a_usage_error() {
        let e = CliError::from(EngineError::Laws("t: unknown kind odd".into()));
        assert_eq!((e.exit, e.code), (EXIT_USAGE, "laws"));
        assert!(e.detail.contains("t: unknown kind odd"), "{e}");
    }

    /// An engine failure inside a controller call keeps the engine's own code ("snapshot",
    /// "sim", a scene code), on the CLI and on the protocol, instead of a generic "engine".
    #[test]
    fn control_engine_errors_keep_the_engine_code() {
        let e = ControlError::Engine(EngineError::Snapshot("canon: non-finite number".into()));
        assert_eq!(control_code(&e), "snapshot");
        let cli = CliError::from(e);
        assert_eq!((cli.exit, cli.code), (EXIT_RUNTIME, "snapshot"));
        let scene = ControlError::Engine(EngineError::Scene(SceneError::Unknown));
        assert_eq!(control_code(&scene), "unknown_scene");
        assert_eq!(
            CliError::from(ControlError::Engine(EngineError::Sim("x".into()))).code,
            "sim"
        );
    }
}
