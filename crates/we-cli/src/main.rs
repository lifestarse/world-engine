//! `we`: the command-line front of the world engine (ARCHITECTURE.md 10.3).
use std::io::Write;

fn main() {
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let code = we_cli::run_cli(std::env::args_os(), &mut input, &mut out);
    let _ = out.flush();
    drop(out);
    std::process::exit(code);
}
