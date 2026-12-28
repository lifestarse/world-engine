//! The command line of `we` (ARCHITECTURE.md 10.3), parsed by clap.
use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

/// The `we` command: JSON output only (`--pretty` for indented JSON).
#[derive(Debug, Parser)]
#[command(
    name = "we",
    version,
    about = "Deterministic world engine; JSON output only"
)]
pub struct Cli {
    /// Indent the JSON output (JSON-lines commands stay one object per line).
    #[arg(long, global = true)]
    pub pretty: bool,
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// Create a world in a new save directory.
    New(NewArgs),
    /// Advance a world by a span or up to an instant.
    Run(RunArgs),
    /// The god view as JSON (read-only).
    Inspect(InspectArgs),
    /// Embody a person and print their observations.
    Observe(ObserveArgs),
    /// Headless JSON-lines session on stdin/stdout.
    Serve(ServeArgs),
    /// Check chain, anchor, snapshots, manifest, versions, snapshot format and names generator;
    /// exits 3 when another build wrote the save.
    Verify(VerifyArgs),
    /// Return the world to a save point.
    Rollback(RollbackArgs),
    /// Undecided configuration keys and the default configuration.
    Config(ConfigArgs),
    /// \[NEW\] Physical laws without a world: try a contact, check files, work out a formula, run described things.
    #[command(after_help = LAWS_HELP)]
    Laws(LawsArgs),
}

#[derive(Debug, Args)]
pub struct NewArgs {
    /// The save directory (or give it with `--out`).
    #[arg(required_unless_present = "out", conflicts_with = "out")]
    pub dir: Option<PathBuf>,
    /// \[NEW\] The save directory, as an option.
    #[arg(long)]
    pub out: Option<PathBuf>,
    #[arg(long)]
    pub seed: u64,
    /// GenesisSpec JSON (missing keys take their defaults).
    #[arg(long)]
    pub genesis: Option<PathBuf>,
    /// EngineConfig JSON merged over the defaults.
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// Data packs directory (not used in v1, DECISIONS 12; recorded as a gap).
    #[arg(long = "data-dir")]
    pub data_dir: Option<PathBuf>,
    /// \[NEW\] Start from the bare preset (no planet, constant weather) instead of the defaults.
    #[arg(long)]
    pub bare: bool,
    /// \[NEW\] Override GenesisSpec.persons.
    #[arg(long)]
    pub persons: Option<u32>,
}

/// Exactly one way to say how far to run.
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub struct SpanArgs {
    /// Standard days (1 440 minutes).
    #[arg(long)]
    pub days: Option<f64>,
    /// Standard years (525 600 minutes).
    #[arg(long)]
    pub years: Option<f64>,
    #[arg(long)]
    pub minutes: Option<i64>,
    /// An instant, not before the clock of the world: m<minute>[+<ms>ms] or a minute number.
    #[arg(long)]
    pub until: Option<String>,
}

#[derive(Debug, Args)]
pub struct RunArgs {
    pub dir: PathBuf,
    #[command(flatten)]
    pub span: SpanArgs,
    /// Snapshot every this many committed rows (sets EngineConfig.snapshot_every_rows, kept in the save).
    #[arg(long = "save-every")]
    pub save_every: Option<u64>,
    /// No progress lines, only the summary.
    #[arg(long)]
    pub quiet: bool,
    /// \[NEW\] EngineConfig JSON merged over the saved configuration for this and later runs.
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// \[NEW\] Stop at the first external decision instead of deferring it to the NPC policy.
    #[arg(long = "no-defer")]
    pub no_defer: bool,
    /// \[NEW\] Live every day in detail: advance in slices no longer than the engine's
    /// `skip_threshold_days`, so a long run never folds into a long skip (ARCHITECTURE.md 7.3).
    /// Slower, and the end state differs from one long advance.
    #[arg(long)]
    pub live: bool,
}

#[derive(Debug, Args)]
pub struct InspectArgs {
    pub dir: PathBuf,
    #[command(subcommand)]
    pub what: Option<InspectWhat>,
}

#[derive(Debug, Subcommand)]
pub enum InspectWhat {
    World,
    Planet,
    Sky {
        /// <lat>,<lon> in degrees.
        #[arg(long, allow_hyphen_values = true)]
        at: String,
    },
    Weather {
        #[arg(long, allow_hyphen_values = true)]
        at: String,
        /// Hourly samples from the current hour on, 1 to 336.
        #[arg(long, default_value_t = 1)]
        hours: u32,
    },
    Site {
        id: String,
    },
    Polity {
        id: u32,
    },
    Person {
        id: String,
    },
    People {
        #[arg(long)]
        site: Option<String>,
    },
    Events {
        #[arg(long)]
        since: Option<u64>,
        /// Prefix of the event kind.
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
    },
    Gaps,
    Fingerprint,
    /// \[NEW\] The open scenes.
    Scenes,
}

#[derive(Debug, Args)]
pub struct ObserveArgs {
    pub dir: PathBuf,
    /// \[NEW\] The person to embody, as a positional argument (or give it with `--person`).
    #[arg(required_unless_present = "person", conflicts_with = "person")]
    pub who: Option<String>,
    #[arg(long)]
    pub person: Option<String>,
    /// Decisions to observe.
    #[arg(long, default_value_t = 1)]
    pub steps: u32,
    /// Read one Intent JSON line per decision from stdin (else the NPC policy decides).
    #[arg(long)]
    pub interactive: bool,
    /// \[NEW\] Most world minutes to run while waiting for one decision.
    #[arg(long = "budget-min", default_value_t = 1440)]
    pub budget_min: i64,
    /// \[NEW\] Work on an in-memory copy; the save is not changed.
    #[arg(long = "dry-run")]
    pub dry_run: bool,
    /// \[NEW\] Stay attached at the end (the session is saved; a later observe of the same person continues it, later
    /// runs defer it).
    #[arg(long)]
    pub keep: bool,
}

#[derive(Debug, Args)]
pub struct ServeArgs {
    pub dir: PathBuf,
    /// Allow the god-only operations (inspect, events, subscribe, watch, scenes).
    #[arg(long)]
    pub god: bool,
    /// \[NEW\] Serve an in-memory copy; the save is not changed.
    #[arg(long = "dry-run")]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct VerifyArgs {
    /// The save directory.
    pub dir: PathBuf,
    /// \[NEW\] Also open the world read-only (full snapshot load, oracle drift, replay).
    #[arg(long)]
    pub replay: bool,
}

#[derive(Debug, Args)]
pub struct RollbackArgs {
    pub dir: PathBuf,
    /// The save point (a seq) to return to; without it the save points are listed.
    #[arg(long)]
    pub to: Option<u64>,
}

#[derive(Debug, Args)]
pub struct ConfigArgs {
    /// Undecided keys. Unset, they produce gaps, never guesses, except
    /// sim.hazards.grain_demand_elasticity, which takes its spec default (-0.3) without a gap.
    #[arg(long)]
    pub pending: bool,
    /// The full configuration.
    #[arg(long)]
    pub defaults: bool,
    /// \[NEW\] Start from the bare preset.
    #[arg(long)]
    pub bare: bool,
    /// \[NEW\] Start from the configuration of a save.
    #[arg(long)]
    pub dir: Option<PathBuf>,
    /// \[NEW\] EngineConfig JSON merged over the base, validated.
    #[arg(long)]
    pub config: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct LawsArgs {
    #[command(subcommand)]
    pub what: LawsWhat,
}

#[derive(Debug, Subcommand)]
pub enum LawsWhat {
    /// What happens when two described things meet, by the ordinary laws.
    ///
    /// The answer names the limit that gave first, what is left of both things and the pieces. A number
    /// that the laws lack is named in `not_known`. A `first` of null means that nothing gave way if
    /// `not_known` is empty or holds only `edge.wear` and `flake.half_of_core`; with any other name it
    /// cannot be told.
    #[command(after_long_help = TRY_HELP)]
    Try {
        /// JSON file: the things `a` and `b` and how they are brought together (`drive`).
        file: PathBuf,
    },
    /// Check files with formulas, kinds, laws or things, row by row.
    ///
    /// The rows are checked against the shipped library, book and things. The answer lists each row of
    /// the given files with its faults and notes; a shipped row is listed only if it has a fault now.
    /// "changed" names the settings of the shipped book that a file changes. A world constant that
    /// replaces constants of formulas says so in the notes of its row. "hash" is there only if the
    /// book is accepted. Nothing is placed: two laws that move the same thing by the same path between the
    /// same two nodes are refused only by `we laws run` and `why`. Exit code 0: no fault; 1: a fault.
    #[command(after_long_help = CHECK_HELP)]
    Check {
        /// JSON files, read in this order.
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Leave out the shipped book and things, keep the library; the files must then hold the whole book.
        #[arg(long)]
        alone: bool,
        /// Directory with the shipped files, such as library.json, book.json, things.json and matter.json (default: laws/ of the repository).
        #[arg(long = "laws-dir", value_name = "DIR")]
        laws_dir: Option<PathBuf>,
    },
    /// Work out one formula of the shipped library.
    ///
    /// The answer gives the value with its unit, how sure the formula is (status), where it holds, the
    /// range of each input and the sources. If several formulas give the same quantity, "group" names
    /// the preferred one. "world" names constants that the shipped book replaces. A value outside a
    /// range has no answer: the error code is then "gap".
    #[command(after_long_help = CALC_HELP)]
    Calc {
        /// The id of the formula; for an unknown one, similar ids are named.
        id: String,
        /// One input each, with its unit.
        #[arg(value_name = "NAME=VALUE")]
        given: Vec<String>,
        /// Directory with library.json and book.json (default: laws/ of the repository).
        #[arg(long = "laws-dir", value_name = "DIR")]
        laws_dir: Option<PathBuf>,
    },
    /// Put the things of a file into an empty world and let time pass by the laws of the book.
    ///
    /// The answer first tells for each thing which laws it wakes and which events would happen at once, and under "nearly" which
    /// laws lack a single word there, perhaps a forgotten one; then the state of every
    /// node and link at each `--at` and at the end, the events, the gaps, what the outside gave and took, and whether the
    /// books close to the last grain. Places, speeds and heights are told like all other states, and so is what a node hears
    /// (`gets.<carrier>.<felt>`). A gap is something that the laws cannot tell; it is never replaced by a guess. With
    /// `--seen-from` the answer also tells what of all that is sent is felt at that distance, and when it gets there.
    #[command(after_long_help = RUN_HELP)]
    Run {
        /// JSON file with things, or with a book and things (as `we laws check` takes it).
        file: PathBuf,
        /// How long: a number and ms, s, m (or min), h, d or y (365 days), such as 90s or 1.5h; m is minutes.
        #[arg(long = "for", value_name = "TIME")]
        span: String,
        /// Tell the state at this time after the start too, not later than --for; may be given several times.
        #[arg(long, value_name = "TIME")]
        at: Vec<String>,
        /// Tell under "seen" what arrives at this distance from each sender: a number and mm, cm, m or km, such as 30m or
        /// 12.7km; m is metres here. May be given several times.
        #[arg(long = "seen-from", value_name = "DISTANCE")]
        seen_from: Vec<String>,
        /// Directory with the shipped files, such as library.json, book.json, things.json and matter.json (default: laws/ of the repository).
        #[arg(long = "laws-dir", value_name = "DIR")]
        laws_dir: Option<PathBuf>,
    },
    /// Why a law does or does not act on a thing: every word that it lacks there.
    ///
    /// The thing is placed alone. "places" lists each node or link where the letters of the law fit. A place
    /// where it does not act names every lacking word with its unit and meaning, and another reason, if there is
    /// one, under "because". Where it acts, "because" tells why its condition cannot be worked out now, or why it
    /// does nothing or only a part of what it says, if that is so. A law that moves mass between two nodes also
    /// needs the height of both, if one has it. The place that lacks least comes first. If the letters fit nowhere,
    /// "hint" says what the law needs.
    #[command(after_long_help = WHY_HELP)]
    Why {
        /// The name of a thing of the shipped files or of `--file`.
        thing: String,
        /// The id of a law; for an unknown one, similar ids are named.
        law: String,
        /// JSON file with things, or with a book and things.
        #[arg(long, value_name = "FILE")]
        file: Option<PathBuf>,
        /// Directory with the shipped files, such as library.json, book.json, things.json and matter.json (default: laws/ of the repository).
        #[arg(long = "laws-dir", value_name = "DIR")]
        laws_dir: Option<PathBuf>,
    },
}

/// Stands at the end of the help of `we laws`.
const LAWS_HELP: &str =
    "How to describe things, kinds, laws and carriers in a file: laws/GUIDE.md.";

/// The long help of `we laws try`; its example is a file that the command accepts.
const TRY_HELP: &str = r#"Example: a flint hammerstone strikes a flint core 6 mm behind its rim.

{
  "a": {"kg": 0.6, "matter": {"mat": "flint",
    "form": {"l_m": 0.076, "w_m": 0.076, "t_m": 0.076, "round": true}}},
  "b": {"kg": 1.0, "matter": {"mat": "flint", "rim_deg": 75,
    "form": {"l_m": 0.09, "w_m": 0.07, "t_m": 0.062}}},
  "drive": {"how": "blow", "speed_m_s": 3.0, "body_kg": 75, "rim_m": 0.006}
}

Sizes are in metres, longest first; "mat" is a row of the material table.
"rim_m" is how far behind the rim of b the blow lands, "rim_deg" the angle there.
A thing may have "water_kg_per_kg", and its matter an "edge" with "tip_m",
"angle_deg" and "len_m".
Other drives: "press" with "force_n"; "bend" (of b) with "force_n", "span_m"
and "one_end". "with_edge": true in a blow or a press: the edge of a goes first."#;

/// The long help of `we laws check`; its example is a file that the command accepts.
const CHECK_HELP: &str = r#"Example: a new kind, a new word, a law that uses the word, and a thing.
Save it as pan.json and run: we laws check pan.json

{
  "book": {
    "kinds": {
      "copper": {"of": {"Cu": 1}, "h": "0 J kg^-1", "c_p": "385 J kg^-1 K^-1"}
    },
    "words": {
      "handle": ["W K^-1", "heat that a handle carries off per degree"]
    },
    "laws": [
      {"id": "handle.carries", "on": ["a", "b"],
       "do": [{"energy": "l.handle*(a.T-b.T)", "from": "a", "to": "b"}],
       "path": "touch", "status": "estimate"}
    ]
  },
  "things": {
    "hot_pan": {
      "nodes": {
        "pan": {"stuff": {"copper": "1 kg"}, "T": "450 K"},
        "kitchen": {"outside": true, "stuff": {"nitrogen": "1e6 kg"}}
      },
      "links": [{"a": "pan", "b": "kitchen", "par": {"handle": "2 W K^-1"}}]
    }
  }
}

"nitrogen" and the path "touch" come from the shipped book. A file may also hold
only a book, only things by name, or a list of formulas. A row may repeat a
shipped one word for word; another row with the same id is refused."#;

/// The long help of `we laws calc`; its examples work.
const CALC_HELP: &str = r#"Examples: the pressure of steam over boiling water, and how far a radio mast reaches.

  we laws calc water.saturation_pressure "T=373.15 K"
  we laws calc radio.horizon ke=1.333 "Rp=6.371e6 m" "h1=100 m" "h2=0 m"

A value is a number, a blank and a unit; put quotes around it. A number without a
unit is taken only where the unit is 1. Call a formula without inputs to see
which ones it needs."#;

/// The long help of `we laws run`; its example is a file that the command accepts.
const RUN_HELP: &str = r#"Example: a hot pan that cools through its handle, by a law of its own, and an event
in which it calls. Save it as pan.json and run:

  we laws run pan.json --for 10m --at 1m --at 3m
  we laws run pan.json --for 10m --seen-from 34m --seen-from 1km

{
  "book": {
    "kinds": {
      "copper": {"of": {"Cu": 1}, "h": "0 J kg^-1", "c_p": "385 J kg^-1 K^-1"}
    },
    "words": {
      "handle": ["W K^-1", "heat that a handle carries off per degree"],
      "safe": ["K", "temperature below which a hand may touch it"],
      "ready": ["1", "1: it may be touched"]
    },
    "carriers": {
      "call": {"sends": {"P": "W"}, "speed": "340 m s^-1", "feel": {"loud": "P/(4*pi*r^2)"}}
    },
    "laws": [
      {"id": "handle.carries", "on": ["a", "b"],
       "do": [{"energy": "l.handle*(a.T-b.T)", "from": "a", "to": "b"}],
       "path": "touch", "status": "estimate"},
      {"id": "safe.to.touch", "on": ["a"], "event": true,
       "when": "a.T<a.safe and a.ready<0.5",
       "do": [{"state": "a.ready", "by": "1"}, {"send": "call", "with": {"P": "0.01 W"}}],
       "status": "decided"}
    ]
  },
  "things": {
    "hot_pan": {
      "nodes": {
        "pan": {"stuff": {"copper": "1 kg"}, "T": "450 K",
                "par": {"safe": "320 K"}, "state": {"ready": "0"}},
        "kitchen": {"outside": true, "stuff": {"nitrogen": "1e6 kg"}}
      },
      "links": [{"a": "pan", "b": "kitchen", "par": {"handle": "2 W K^-1"}}]
    }
  }
}

The pan has 450 K at the start, about 407 K after 1 minute, and may be touched after
about 5 minutes. A time is a number and a unit: ms, s, m (or min), h, d (86400 s)
or y (365 days). m is always minutes. All things of the file are placed at time 0,
in the order of their names; a link to a node of another thing ("other.node")
needs that thing to come first. What a law sends (heat rays, light, a sound) is told
to every node that hears it, after the time it needs for the way.

--seen-from needs no such node. "seen" lists, for each instant of "states" and each
distance, everything that is sent and what is felt of it there. The call of the pan
needs 100 ms for 34 m. "sent_at_ms" and "arrives_at_ms" are null for what lasts, such
as light. Of each law at each place only the last pulse is told, and it may still be on
its way: compare "arrives_at_ms" with "at_ms". "faint": too weak for anybody to feel it.
A carrier that reads a direction or a word of the hearer, such as the wind there, needs
a node that hears it; without one "gaps" says so. "gaps" also names what was sent
outside the range in which its carrier is true, and which law stands still because it
would move mass between two nodes and only one of them has a height. Units are told in
kg, m, s, K, cd and so on: W/m^2 is "kg s^-3", lux is "m^-2 cd".

How to write such files, and what this build does not do yet: laws/GUIDE.md."#;

/// The long help of `we laws why`; its example is a file that the command accepts.
const WHY_HELP: &str = r#"Example: why does this pan send no heat rays? Save it as pan.json and run:

  we laws why hot_pan radiate --file pan.json
  we laws why hot_pan carried.by.air --file pan.json

{
  "hot_pan": {
    "nodes": {
      "pan": {"stuff": {"iron": "1 kg"}, "T": "450 K", "par": {"lid": "0.1 m^2"}},
      "kitchen": {"outside": true, "stuff": {"nitrogen": "1e6 kg"}}
    },
    "links": [{"a": "pan", "b": "kitchen", "par": {"draught": "2 W K^-1"}}]
  }
}

The first answer names the word "l.view", which the link lacks, with its unit and
meaning. The second law acts. In a law, a, b and c are the ends of a link and
l is the link itself. "acts": the law has every word it needs here; "now": its
condition "when" holds at the start too."#;

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    /// The one listed key that takes a default instead of a gap is named where the owner reads about
    /// the list (DECISIONS 29).
    #[test]
    fn pending_help_names_the_key_that_takes_a_default() {
        let cli = Cli::command();
        let config = cli.find_subcommand("config").unwrap();
        let pending = config
            .get_arguments()
            .find(|a| a.get_id() == "pending")
            .unwrap();
        let help = pending.get_help().unwrap().to_string();
        let key = "sim.hazards.grain_demand_elasticity";
        assert!(we_world::EngineConfig::default().pending().contains(&key));
        assert!(
            help.contains(&format!(
                "except {key}, which takes its spec default (-0.3)"
            )),
            "{help}"
        );
    }

    #[test]
    fn new_and_observe_take_their_target_either_way() {
        for argv in [
            vec!["we", "new", "d", "--seed", "42"],
            vec!["we", "new", "--seed", "42", "--out", "d"],
        ] {
            match Cli::try_parse_from(argv).unwrap().cmd {
                Cmd::New(n) => assert_eq!(n.dir.or(n.out), Some(PathBuf::from("d"))),
                other => panic!("{other:?}"),
            }
        }
        assert!(Cli::try_parse_from(["we", "new", "--seed", "42"]).is_err());
        assert!(Cli::try_parse_from(["we", "new", "d", "--seed", "42", "--out", "e"]).is_err());
        for argv in [
            vec!["we", "observe", "d", "p_00"],
            vec!["we", "observe", "d", "--person", "p_00"],
        ] {
            match Cli::try_parse_from(argv).unwrap().cmd {
                Cmd::Observe(o) => assert_eq!(o.who.or(o.person).as_deref(), Some("p_00")),
                other => panic!("{other:?}"),
            }
        }
        assert!(Cli::try_parse_from(["we", "observe", "d"]).is_err());
    }

    #[test]
    fn laws_try_takes_one_file() {
        match Cli::try_parse_from(["we", "laws", "try", "two.json"])
            .unwrap()
            .cmd
        {
            Cmd::Laws(LawsArgs {
                what: LawsWhat::Try { file },
            }) => {
                assert_eq!(file, PathBuf::from("two.json"));
            }
            other => panic!("{other:?}"),
        }
        assert!(Cli::try_parse_from(["we", "laws"]).is_err());
        assert!(Cli::try_parse_from(["we", "laws", "try"]).is_err());
        assert!(Cli::try_parse_from(["we", "laws", "try", "a", "b"]).is_err());
    }

    #[test]
    fn laws_check_takes_files_and_two_flags() {
        let argv = [
            "we",
            "laws",
            "check",
            "a.json",
            "b.json",
            "--alone",
            "--laws-dir",
            "d",
        ];
        match Cli::try_parse_from(argv).unwrap().cmd {
            Cmd::Laws(LawsArgs {
                what:
                    LawsWhat::Check {
                        files,
                        alone,
                        laws_dir,
                    },
            }) => {
                assert_eq!(files, [PathBuf::from("a.json"), PathBuf::from("b.json")]);
                assert!(alone);
                assert_eq!(laws_dir, Some(PathBuf::from("d")));
            }
            other => panic!("{other:?}"),
        }
        match Cli::try_parse_from(["we", "laws", "check", "a.json"])
            .unwrap()
            .cmd
        {
            Cmd::Laws(LawsArgs {
                what: LawsWhat::Check {
                    alone, laws_dir, ..
                },
            }) => assert_eq!((alone, laws_dir), (false, None)),
            other => panic!("{other:?}"),
        }
        assert!(Cli::try_parse_from(["we", "laws", "check"]).is_err());
        assert!(Cli::try_parse_from(["we", "laws", "check", "a.json", "--laws-dir"]).is_err());
    }

    #[test]
    fn laws_calc_takes_an_id_and_inputs() {
        let argv = [
            "we",
            "laws",
            "calc",
            "x.y",
            "M=70 kg",
            "T=-5 K",
            "--laws-dir",
            "d",
        ];
        match Cli::try_parse_from(argv).unwrap().cmd {
            Cmd::Laws(LawsArgs {
                what:
                    LawsWhat::Calc {
                        id,
                        given,
                        laws_dir,
                    },
            }) => {
                assert_eq!(id, "x.y");
                assert_eq!(given, ["M=70 kg", "T=-5 K"]);
                assert_eq!(laws_dir, Some(PathBuf::from("d")));
            }
            other => panic!("{other:?}"),
        }
        // Without inputs the command itself says what is needed.
        assert!(Cli::try_parse_from(["we", "laws", "calc", "x.y"]).is_ok());
        assert!(Cli::try_parse_from(["we", "laws", "calc"]).is_err());
        assert!(Cli::try_parse_from(["we", "laws", "calc", "x.y", "--alone"]).is_err());
    }

    #[test]
    fn laws_run_takes_one_span_several_instants_and_several_distances() {
        let argv = [
            "we",
            "laws",
            "run",
            "a.json",
            "--for",
            "2h",
            "--at",
            "30m",
            "--at",
            "1.5 h",
            "--seen-from",
            "30m",
            "--seen-from",
            "12.7 km",
            "--laws-dir",
            "d",
        ];
        match Cli::try_parse_from(argv).unwrap().cmd {
            Cmd::Laws(LawsArgs {
                what:
                    LawsWhat::Run {
                        file,
                        span,
                        at,
                        seen_from,
                        laws_dir,
                    },
            }) => {
                assert_eq!((file, span.as_str()), (PathBuf::from("a.json"), "2h"));
                assert_eq!(at, ["30m", "1.5 h"]);
                assert_eq!(seen_from, ["30m", "12.7 km"]);
                assert_eq!(laws_dir, Some(PathBuf::from("d")));
            }
            other => panic!("{other:?}"),
        }
        match Cli::try_parse_from(["we", "laws", "run", "a.json", "--for", "2h"])
            .unwrap()
            .cmd
        {
            Cmd::Laws(LawsArgs {
                what:
                    LawsWhat::Run {
                        at,
                        seen_from,
                        laws_dir,
                        ..
                    },
            }) => assert_eq!((at.len(), seen_from.len(), laws_dir), (0, 0, None)),
            other => panic!("{other:?}"),
        }
        assert!(Cli::try_parse_from(["we", "laws", "run", "a.json"]).is_err());
        assert!(Cli::try_parse_from(["we", "laws", "run", "--for", "2h"]).is_err());
        assert!(Cli::try_parse_from(["we", "laws", "run", "a", "b", "--for", "2h"]).is_err());
        assert!(
            Cli::try_parse_from(["we", "laws", "run", "a", "--for", "2h", "--for", "3h"]).is_err()
        );
        assert!(
            Cli::try_parse_from(["we", "laws", "run", "a", "--for", "2h", "--seen-from"]).is_err()
        );
    }

    #[test]
    fn laws_why_takes_a_thing_and_a_law() {
        let argv = [
            "we",
            "laws",
            "why",
            "x",
            "y.z",
            "--file",
            "a.json",
            "--laws-dir",
            "d",
        ];
        match Cli::try_parse_from(argv).unwrap().cmd {
            Cmd::Laws(LawsArgs {
                what:
                    LawsWhat::Why {
                        thing,
                        law,
                        file,
                        laws_dir,
                    },
            }) => {
                assert_eq!((thing.as_str(), law.as_str()), ("x", "y.z"));
                assert_eq!(file, Some(PathBuf::from("a.json")));
                assert_eq!(laws_dir, Some(PathBuf::from("d")));
            }
            other => panic!("{other:?}"),
        }
        assert!(Cli::try_parse_from(["we", "laws", "why", "x", "y"]).is_ok());
        assert!(Cli::try_parse_from(["we", "laws", "why", "x"]).is_err());
        assert!(Cli::try_parse_from(["we", "laws", "why", "x", "y", "z"]).is_err());
    }

    #[test]
    fn run_needs_exactly_one_span() {
        assert!(Cli::try_parse_from(["we", "run", "d"]).is_err());
        assert!(Cli::try_parse_from(["we", "run", "d", "--days", "1", "--years", "1"]).is_err());
        let c = Cli::try_parse_from(["we", "run", "d", "--days", "2.5", "--quiet"]).unwrap();
        match c.cmd {
            Cmd::Run(r) => {
                assert_eq!(r.span.days, Some(2.5));
                assert!(r.quiet);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn inspect_takes_the_selector_after_the_dir() {
        let c = Cli::try_parse_from(["we", "inspect", "d", "sky", "--at", "-33.5,151"]).unwrap();
        match c.cmd {
            Cmd::Inspect(i) => match i.what {
                Some(InspectWhat::Sky { at }) => assert_eq!(at, "-33.5,151"),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
        let c = Cli::try_parse_from(["we", "--pretty", "inspect", "d"]).unwrap();
        assert!(c.pretty);
        assert!(matches!(
            c.cmd,
            Cmd::Inspect(InspectArgs { what: None, .. })
        ));
    }
}
