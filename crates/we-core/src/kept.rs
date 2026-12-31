//! \[NEW\] What a program has reckoned once and need not reckon again: results of pure functions, kept in files between its
//! runs. A world is derived anew at every load (ARCHITECTURE.md 8.1); the dear steps of that are asked here first.
//!
//! A result is found by the function, everything the function reads and the program itself, so another build never sees it.
//! A file that is missing, cut or changed is no error: the result is reckoned as if nothing were kept. Nothing here can
//! change a result (one that does not read back equal, say for a field its record leaves out, is not kept), and the saves
//! know nothing of it. Until [`keep_in`] is called nothing is kept.
//!
//! The tests of the workspace make the same planets and histories hundreds of times, each test in a process of its own. Their runner
//! (`scripts/kept_tests.sh`) names a directory in `WE_KEPT_TESTS` and what they were built of in `WE_KEPT_BUILD`; with both a test
//! process keeps its results there. A test of the making itself calls [`reckon_all`].
use crate::canon::{from_json_bytes, hash128, to_canon_bytes, Hash128};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// All files together take no more than this; the oldest go first.
const MOST_BYTES: u64 = 512 << 20;

static PLACE: OnceLock<Option<(PathBuf, Hash128)>> = OnceLock::new();

/// Keep the results of this run in a directory. `program` tells this build from every other. The first call counts.
pub fn keep_in(dir: PathBuf, program: Hash128) {
    let _ = PLACE.set(Some((dir, program)));
}

/// Nothing is kept in this process and nothing read: everything is reckoned. To be called before the first result.
pub fn reckon_all() {
    let _ = PLACE.set(None);
}

/// The place of a test process, as its runner said.
fn of_tests() -> Option<(PathBuf, Hash128)> {
    let said = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    let build = said("WE_KEPT_BUILD")?;
    Some((
        said("WE_KEPT_TESTS")?.into(),
        hash128(build.as_encoded_bytes()),
    ))
}

/// The result of `make`, a pure function of `key`, from an earlier run if one has it.
pub fn kept<T: Serialize + DeserializeOwned + PartialEq>(
    what: &str,
    key: &impl Serialize,
    make: impl FnOnce() -> T,
) -> T {
    match try_kept(what, key, || Ok::<T, std::convert::Infallible>(make())) {
        Ok(v) => v,
        Err(never) => match never {},
    }
}

/// [`kept`] of a function that may fail; a failure is not kept.
pub fn try_kept<T: Serialize + DeserializeOwned + PartialEq, E>(
    what: &str,
    key: &impl Serialize,
    make: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let Some((dir, program)) = PLACE.get_or_init(of_tests) else {
        return make();
    };
    in_place(dir, *program, what, key, make)
}

fn in_place<T: Serialize + DeserializeOwned + PartialEq, E>(
    dir: &Path,
    program: Hash128,
    what: &str,
    key: &impl Serialize,
    make: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    // A key that is not plain data names nothing.
    let Ok(name) = to_canon_bytes(&(program, what, key)) else {
        return make();
    };
    let path = dir.join(format!("{what}-{}.json", hash128(&name).hex()));
    let read = || std::fs::read(&path).ok().and_then(|b| opened(&b));
    if let Some(v) = read() {
        return Ok(v);
    }
    // Whoever asks while another reckons it waits for him. A lock that cannot be had costs time and nothing else.
    let _alone = alone(dir, &path);
    if let Some(v) = read() {
        return Ok(v);
    }
    let made = make()?;
    let Ok(body) = to_canon_bytes(&made) else {
        return Ok(made);
    };
    // The run that made it goes on with what the later ones will read, to the last bit.
    let Some(read) = from_json_bytes(&body).ok().filter(|r| *r == made) else {
        return Ok(made);
    };
    // A full or a locked disk costs time and nothing else.
    let _ = put(dir, &path, &body);
    Ok(read)
}

/// The lock of one result; it is let go with the file, also when the program dies.
fn alone(dir: &Path, path: &Path) -> Option<std::fs::File> {
    std::fs::create_dir_all(dir).ok()?;
    let lock = std::fs::File::create(path.with_extension("lock")).ok()?;
    lock.lock().ok()?;
    Some(lock)
}

/// A file is the hash of the result and the result.
fn opened<T: DeserializeOwned>(file: &[u8]) -> Option<T> {
    let (hash, body) = file.split_at_checked(16)?;
    if hash128(body).0 != hash {
        return None;
    }
    from_json_bytes(body).ok()
}

fn put(dir: &Path, path: &Path, body: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    make_room(dir, body.len() as u64)?;
    // Two programs may write at once: each its own file, and the name changes hands whole.
    let own = path.with_extension(format!("{}.tmp", std::process::id()));
    let file = [&hash128(body).0[..], body].concat();
    std::fs::write(&own, file)
        .and_then(|()| std::fs::rename(&own, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&own);
        })
}

fn make_room(dir: &Path, bytes: u64) -> std::io::Result<()> {
    let mut files = Vec::new();
    for f in std::fs::read_dir(dir)? {
        let f = f?;
        let m = f.metadata()?;
        if m.is_file() {
            files.push((m.modified()?, f.path(), m.len()));
        }
    }
    files.sort();
    let mut all = bytes + files.iter().map(|f| f.2).sum::<u64>();
    for (_, path, len) in files {
        if all <= MOST_BYTES {
            break;
        }
        std::fs::remove_file(path)?;
        all -= len;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_is_reckoned_once_for_each_key_and_program() {
        let dir = std::env::temp_dir().join(format!("we-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let runs = std::cell::Cell::new(0);
        let ask = |program: u8, key: u32| -> Result<Vec<f64>, ()> {
            in_place(&dir, Hash128([program; 16]), "test", &key, || {
                runs.set(runs.get() + 1);
                Ok(vec![0.1 + 0.2, f64::from(key), -0.0])
            })
        };
        let first = ask(1, 7);
        assert_eq!(first, ask(1, 7));
        assert_eq!(runs.get(), 1);
        // The run that made it and the one that reads it have the same bits.
        assert!(first.is_ok_and(|v| v[2].is_sign_positive()));
        let _ = (ask(1, 8), ask(2, 7));
        assert_eq!(runs.get(), 3);
        // A damaged file is reckoned anew, and a failure is not kept.
        for f in std::fs::read_dir(&dir).unwrap() {
            std::fs::write(f.unwrap().path(), b"0123456789abcdef[1.0]").unwrap();
        }
        assert_eq!(ask(1, 7), Ok(vec![0.1 + 0.2, 7.0, 0.0]));
        assert_eq!(runs.get(), 4);
        let bad = in_place(&dir, Hash128::ZERO, "test", &0, || Err::<u8, _>("no"));
        assert_eq!(bad, Err("no"));
        assert_eq!(
            in_place(&dir, Hash128::ZERO, "test", &0, || Ok::<u8, ()>(3)),
            Ok(3)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
