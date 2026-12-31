//! `we`: the command-line front of the world engine (ARCHITECTURE.md 10.3).
use std::io::Write;
use std::path::PathBuf;

fn main() {
    if let Some((dir, program)) = kept_place() {
        we_core::kept::keep_in(dir, program);
    }
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let code = we_cli::run_cli(std::env::args_os(), &mut input, &mut out);
    let _ = out.flush();
    drop(out);
    std::process::exit(code);
}

/// Where the program keeps what it has reckoned (`we_core::kept`), and what tells it from every other build: its file.
/// `WE_KEPT` names another directory; empty = keep nothing.
fn kept_place() -> Option<(PathBuf, we_core::canon::Hash128)> {
    let dir = match std::env::var_os("WE_KEPT") {
        Some(own) => Some(PathBuf::from(own)).filter(|d| !d.as_os_str().is_empty())?,
        None => std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cache")))?
            .join("world-engine"),
    };
    let file = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
    let made = file.modified().ok()?;
    let since = made.duration_since(std::time::UNIX_EPOCH).ok()?;
    let program = format!("{} {}", file.len(), since.as_nanos());
    Some((dir, we_core::canon::hash128(program.as_bytes())))
}
