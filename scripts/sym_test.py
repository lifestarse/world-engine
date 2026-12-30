"""The write gate on a small repository of its own: run it as
  ~/.cache/we-sym/venv/bin/python scripts/sym_test.py
Each case says what must be refused and what must pass."""
import json, os, shutil, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
T = tempfile.mkdtemp(prefix="symtest")
ENV = dict(os.environ, WE_SYM_BRANCHES="main,other", WE_SYM_BOOKS=T + "/books", GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
A, B, bad = T + "/a", T + "/b", 0
AREA = """/// Area of a triangle by its three sides, by the formula of Heron.
pub fn triangle_area(a: f64, b: f64, c: f64) -> f64 {
    let half = (a + b + c) / 2.0;
    let square = half * (half - a) * (half - b) * (half - c);
    if square <= 0.0 { return 0.0; }
    let root = square.sqrt();
    root
}
"""
RENAMED = AREA.replace("triangle_area", "heron").replace("half", "p").replace("square", "q").replace("root", "r").replace("Area of a triangle by its three sides, by the formula of Heron.", "Something.")
REWRITTEN = """/// Area of a triangle from its three sides, by the formula of Heron.
pub fn area_of_triangle(a: f64, b: f64, c: f64) -> f64 {
    let half = (a + b + c) / 2.0;
    let square = half * (half - a) * (half - b) * (half - c);
    square.max(0.0).sqrt()
}
"""
OTHER = """/// Wages of a crew for so many days, the master takes double.
pub fn wages(crew: &[u32], days: u32, pay: u32) -> u64 {
    let mut sum = 0u64;
    for (i, share) in crew.iter().enumerate() {
        let part = if i == 0 { 2 } else { 1 };
        sum += u64::from(*share) * u64::from(days) * u64::from(pay) * part;
    }
    sum
}
"""


def sh(cwd, *a, inp=None):
    return subprocess.run(a, cwd=cwd, env=ENV, input=inp, capture_output=True, text=True)


def sym(cwd, *a, inp=None):
    return sh(cwd, sys.executable, cwd + "/scripts/sym.py", *a, inp=inp)


def write(root, path, text, do=True, old=None):
    """What the gate says to a Write (or, with old, an Edit); written when it passes."""
    full = root + "/" + path
    i = {"file_path": full, "content": text} if old is None else {"file_path": full, "old_string": old, "new_string": text}
    r = sym(root, "hook", inp=json.dumps({"tool_name": "Write" if old is None else "Edit", "tool_input": i}))
    if r.returncode or r.stderr:
        return "BROKEN " + r.stderr
    if r.stdout:
        return json.loads(r.stdout)["hookSpecificOutput"]["permissionDecisionReason"]
    if do:
        os.makedirs(os.path.dirname(full), exist_ok=True)
        t = text if old is None else open(full).read().replace(old, text, 1)
        open(full, "w").write(t)
    return ""


def case(name, got, want):
    global bad
    ok = (want in got) if want else got == ""
    bad += not ok
    print("%s  %s%s" % ("ok  " if ok else "FAIL", name, "" if ok else "\n      wanted %r, got %r" % (want or "to pass", got)))


try:
    for d in ("one", "two", "we-core", "we-contracts"):
        os.makedirs(A + "/crates/%s/src" % d)
        open(A + "/crates/%s/src/lib.rs" % d, "w").write("pub fn %s() {}\n" % d.replace("-", "_"))
    os.makedirs(A + "/scripts")
    shutil.copy(HERE + "/sym.py", A + "/scripts/sym.py")
    open(A + "/crates/one/src/lib.rs", "w").write(AREA)
    sh(A, "git", "init", "-qb", "main"); sh(A, "git", "add", "."); sh(A, "git", "commit", "-qm", "x")
    sh(A, "git", "worktree", "add", "-qb", "other", B)

    case("a new function passes", write(A, "crates/two/src/wages.rs", OTHER), "")
    case("a copy with other names is refused", write(A, "crates/two/src/h.rs", RENAMED), "one::triangle_area")
    case("the same thing in other words is refused", write(A, "crates/two/src/h.rs", REWRITTEN), "one::triangle_area")
    case("a copy in a test passes", write(A, "crates/two/src/tests.rs", RENAMED), "")
    case("a copy inside one file is refused", write(A, "crates/one/src/lib.rs", AREA + RENAMED), "one::triangle_area")
    case("a change of a function passes", write(A, "crates/one/src/lib.rs", "/ 4.0", old="/ 2.0", do=False), "")
    case("a new name for a function passes", write(A, "crates/one/src/lib.rs", RENAMED, do=False), "")
    sym(A, "allow", "two::heron", "one::triangle_area", "the test wants two")
    case("two on purpose pass", write(A, "crates/two/src/h.rs", RENAMED, do=False), "")
    os.remove(A + "/scripts/copies.txt")

    case("a crate with a writer is closed to another branch", write(B, "crates/two/src/x.rs", "pub fn x() {}\n"), "has a writer")
    sym(A, "release", "crates/two")
    case("given back, it is open", write(B, "crates/two/src/x.rs", "pub fn x() {}\n"), "")
    sym(A, "release", "crates/one")
    case("what another branch just wrote is seen", write(B, "crates/one/src/pay.rs", OTHER.replace("wages", "crew_cost")), "just written")

    case("a contract is frozen", write(A, "crates/we-contracts/src/lib.rs", "pub struct New;\n"), "frozen")
    sym(A, "claim", "contracts", "the test wants a new struct")
    case("said first, a contract may change", write(A, "crates/we-contracts/src/lib.rs", "pub fn we_contracts() {}\n"), "")
    sym(A, "release", "contracts")
    sh(B, "git", "switch", "-qc", "third")
    case("a third branch is refused", write(B, "crates/one/src/x.rs", "pub fn x1() {}\n"), "There is one branch")
    sh(B, "git", "switch", "-q", "other")
    case("a shared name wants a booking", write(A, "crates/we-core/src/n.rs", "pub fn norm() {}\n"), "book it first")
    r = sym(A, "claim", "triangle_area2", "area of a triangle by its three sides")
    case("booking what exists is refused", r.stdout, "perhaps it exists")
    r = sym(A, "claim", "norm", "length of a vector in space", "--as", "ann")
    case("booking a new thing", r.stdout, "booked norm")
    r = sym(A, "claim", "norm", "how long a vector is", "--as", "bob")
    case("the same name for another writer is refused", r.stdout, "booked already by ann")
    case("the booked name passes", write(A, "crates/we-core/src/n.rs", "pub fn norm() {}\n"), "")
    case("the booked name in another branch is refused", write(B, "crates/one/src/n.rs", "pub fn norm() {}\n"), "is booked by ann")

    sym(A, "--install")
    os.chmod(A + "/scripts/sym.py", 0o755)
    open(A + "/scripts/sym", "w").write("#!/bin/bash\nexec %s \"$(dirname \"$0\")/sym.py\" \"$@\"\n" % sys.executable)
    os.chmod(A + "/scripts/sym", 0o755)
    open(A + "/crates/two/src/h.rs", "w").write(RENAMED)  # past the gate, by a shell
    sh(A, "git", "add", ".")
    case("a commit of a copy written past the gate is refused", sh(A, "git", "commit", "-qm", "y").stderr, "one::triangle_area")
    case("dupes tells it too", sym(A, "dupes", "--new").stdout, "1 new pairs")
    sh(A, "git", "rm", "-qf", "crates/two/src/h.rs")
    case("without it the commit passes", sh(A, "git", "commit", "-qm", "y").stderr, "")
finally:
    shutil.rmtree(T)
print("%d failed" % bad)
sys.exit(1 if bad else 0)
