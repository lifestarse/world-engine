//! we-cli: the `we` binary (ARCHITECTURE.md 10.3) and the headless JSON-lines protocol of
//! `we serve` (10.4).
//!
//! * [`args`]: the clap command line.
//! * [`commands`]: `new`, `run`, `inspect`, `verify`, `rollback`, `config`, `serve`,
//!   `laws`.
//! * [`laws`]: `we laws check` and `we laws calc` (files of laws, kinds and things).
//! * [`laws_run`]: `we laws run` and `we laws why` (things in a world of their own, with the laws of the book).
//! * [`laws_seen`]: `we laws run --seen-from` (what arrives at a distance, and when).
//! * [`observe`]: `we observe` (embodiment from the command line).
//! * [`serve`]: the protocol envelope over `we_world::Engine` (no sockets, no async).
//! * [`inspect`]: the god view selectors shared by `we inspect` and the `inspect` op.
//! * [`store`]: saves on disk, in-memory forks for `--dry-run`, config and genesis files.
//! * [`json`]: wire values and the accepted text forms of ids, points and instants.
//! * [`error`]: exit codes and the JSON error envelope.
//!
//! All output is JSON (one object, or JSON lines); there is no prose output. Everything the CLI
//! does goes through the deterministic engine: no system time, no unordered maps in outputs.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used))]

pub mod args;
pub mod commands;
pub mod error;
pub mod inspect;
pub mod json;
pub mod laws;
pub mod laws_run;
pub mod laws_seen;
pub mod observe;
pub mod serve;
pub mod store;
#[cfg(test)]
mod unreadable;

pub use commands::{Io, Outcome};
pub use error::{CliError, EXIT_OK, EXIT_RUNTIME, EXIT_USAGE, EXIT_VERIFY, EXIT_VERSION};
pub use inspect::Selector;
pub use serve::Server;

use clap::Parser;
use std::ffi::OsString;
use std::io::{BufRead, Write};

/// Runs `we` with `args` (the first item is the program name) on the given input and output;
/// returns the exit code. Usage errors are JSON too (`{"ok":false,"exit":1,"error":...}`);
/// `--help` and `--version` answer `{"ok":true,"help":"..."}`.
pub fn run_cli<I, T>(args: I, input: &mut dyn BufRead, out: &mut dyn Write) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = match args::Cli::try_parse_from(args) {
        Ok(c) => c,
        Err(e) => {
            use clap::error::ErrorKind;
            let (v, code) = match e.kind() {
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => (
                    serde_json::json!({"ok": true, "help": e.to_string()}),
                    EXIT_OK,
                ),
                _ => (
                    CliError::usage("usage", e.to_string().trim_end().to_string()).to_json(),
                    EXIT_USAGE,
                ),
            };
            let _ = writeln!(out, "{}", json::render(&v, false));
            let _ = out.flush();
            return code;
        }
    };
    let mut io = Io {
        input,
        out,
        pretty: cli.pretty,
    };
    match commands::dispatch(&cli.cmd, &mut io) {
        Ok(o) => {
            if let Some(v) = &o.value {
                if io.emit(v).is_err() {
                    return EXIT_RUNTIME;
                }
            }
            o.exit
        }
        Err(e) => {
            let _ = io.emit(&e.to_json());
            e.exit
        }
    }
}
