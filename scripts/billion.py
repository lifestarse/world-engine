#!/usr/bin/env -S python3 -I
"""A thousand million different cases of the judge, and lives of some dozens of acts beside them: in no everyday, slow or full run.

Usage: scripts/billion.py [start] [--cases N]   builds the program, and goes on where the last run stopped (default: 1e9 cases)
       scripts/billion.py stop | status         stops it (what is being worked out is done again next time); tells how far it is
       scripts/billion.py case N | life N | block N     one case, one life or one block again, told in words, with the program of the run
       scripts/billion.py measure [STATES]      how many different answers each dimension of the list gives
The run is the unit we-billion of systemd in wecalm.slice (everything else goes first), at most 10 threads and 8 GB. What a case is stands in
crates/we-world/src/dispatch/tests_every_act/billion.rs; that program works out a block by its number and knows no clock and no files.
Files, in $CARGO_TARGET_DIR/we-billion: progress.json, faults.json (by cause, a few examples each, never more than ROWS causes), and
the program itself. Another program begins anew: the files of the one before are kept once, as *.old.json.
Environment: CARGO and CARGO_TARGET_DIR (default: wecargo and the target dir of the tests on this machine, else cargo and target)."""
import collections
import hashlib
import json
import os
import queue
import shutil
import signal
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ENTRY = "dispatch::tests_every_act::billion::a_block_of_the_billion_is_worked_out_by_its_number"
UNIT = "we-billion"
WORKERS = 10
MEMORY = "8G"
CASES = 1_000_000_000
# A worker above this is replaced by a fresh one, kB.
WORKER_KB = 700_000
# A block takes seconds; one that takes so long hangs.
HANGS_S = 1800
SAVE_S = 10
ROWS, EXAMPLES, WORDS = 1000, 3, 500

WECARGO, TARGET = Path("/mnt/D/we-wt/wecargo"), Path("/mnt/D/we-target/main-tests/target")
CARGO = os.environ.get("CARGO") or (str(WECARGO) if WECARGO.exists() else "cargo")
TARGET = Path(os.environ.get("CARGO_TARGET_DIR") or (TARGET if TARGET.exists() else ROOT / "target"))
OUT = TARGET / "we-billion"
PROGRAM, PROGRESS, FAULTS = OUT / "program", OUT / "progress.json", OUT / "faults.json"


def built():
    """The optimised program, with the checks of overflow on: a number that runs over is a fault and no answer."""
    env = {**os.environ, "CARGO_TARGET_DIR": str(TARGET), "CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS": "true"}
    call = [CARGO, "test", "--no-run", "--release", "--locked", "-p", "we-world", "--lib", "--message-format", "json"]
    out = subprocess.run(call, cwd=ROOT, env=env, stdout=subprocess.PIPE, text=True)
    rows = [json.loads(line) for line in out.stdout.splitlines() if line.startswith("{")]
    for row in rows:
        if row.get("reason") == "compiler-message" and row["message"]["level"] == "error":
            print(row["message"]["rendered"], file=sys.stderr)
    found = [r["executable"] for r in rows if r.get("executable") and r["target"]["name"] == "we_world"]
    if out.returncode or not found:
        sys.exit("billion.py: the program does not build, nothing was run")
    return Path(found[-1])


def print_of(program):
    return hashlib.blake2b(Path(program).read_bytes(), digest_size=16).hexdigest()


def put(path, value):
    """The whole file or the one before, whenever the program is killed."""
    new = path.with_suffix(".new")
    new.write_text(json.dumps(value, ensure_ascii=False, indent=1) + "\n")
    new.replace(path)


def ordered(order, **more):
    call = [str(PROGRAM), "--exact", ENTRY, "--nocapture"]
    return subprocess.Popen(call, env={**os.environ, "WE_BILLION": order}, text=True, **more)


def active():
    return subprocess.run(["systemctl", "is-active", "-q", UNIT]).returncode == 0


def start(cases):
    if active():
        sys.exit("billion.py: it is running already; see `scripts/billion.py status`")
    program = built()
    OUT.mkdir(parents=True, exist_ok=True)
    now = print_of(program)
    if PROGRESS.exists() and json.loads(PROGRESS.read_text())["program"] != now:
        print("billion.py: the program is another one than that of the last run: the count begins anew (the old files: *.old.json)")
        for path in (PROGRESS, FAULTS):
            if path.exists():
                path.replace(path.with_suffix(".old.json"))
    if not PROGRAM.exists() or print_of(PROGRAM) != now:
        shutil.copy2(program, OUT / "program.new")
        (OUT / "program.new").replace(PROGRAM)
    call = ["systemd-run", f"--unit={UNIT}", "--slice=wecalm.slice", "--collect", "-q", "-p", f"MemoryMax={MEMORY}", "-p", "MemorySwapMax=0"]
    call += ["-p", "Nice=19", "-p", "KillMode=mixed", "-p", "TimeoutStopSec=60", "--setenv", f"CARGO_TARGET_DIR={TARGET}"]
    call += [sys.executable, "-I", str(Path(__file__).resolve()), "run", str(cases)]
    if subprocess.run(call).returncode:
        sys.exit("billion.py: systemd did not take it")
    print(f"billion.py: it runs; how far it is: {PROGRESS}; what broke: {FAULTS}")


class Run:
    def __init__(self, cases):
        self.cases = cases
        fresh = {"program": print_of(PROGRAM), "below": 0, "beyond": [], "seconds": 0.0}
        fresh.update({k: 0 for k in ("cases", "allowed", "done", "steps", "lives", "broken_blocks")})
        self.p = json.loads(PROGRESS.read_text()) if PROGRESS.exists() else fresh
        rows = json.loads(FAULTS.read_text())["causes"] if FAULTS.exists() else []
        self.causes = {tuple(r["cause"]): r for r in rows}
        self.more = self.p.get("causes_over_the_limit", 0)
        self.before, self.began = self.p["seconds"], time.monotonic()
        # Where it was lately, for the speed.
        self.lately = collections.deque([(self.began, self.p["cases"])], maxlen=31)
        self.todo = self.p["below"]
        self.beyond = set(self.p["beyond"])
        self.out = queue.Queue()
        self.stop = False

    def next(self):
        while self.todo in self.beyond:
            self.todo += 1
        self.todo += 1
        return self.todo - 1

    def note(self, cause, times, again, words):
        row = self.causes.get(tuple(cause))
        if row is None:
            if len(self.causes) >= ROWS:
                self.more += times
                return
            row = self.causes[tuple(cause)] = {"cause": cause, "times": 0, "examples": []}
        row["times"] += times
        if len(row["examples"]) < EXAMPLES:
            row["examples"].append({"again": f"scripts/billion.py {again}", "words": words[:WORDS]})

    def over(self, block, found):
        """A block is worked out, or broke the program."""
        if found is None:
            self.p["broken_blocks"] += 1
            self.note(["the program", "died or hung", "a whole block"], 1, f"block {block}", "")
        else:
            for k in ("cases", "allowed", "done", "steps"):
                self.p[k] += found[k]
            self.p["lives"] += 1
            for f in found["faults"]:
                self.note(f["cause"], f["times"], f["again"], f["words"])
        self.beyond.add(block)
        while self.p["below"] in self.beyond:
            self.beyond.remove(self.p["below"])
            self.p["below"] += 1

    def save(self):
        now = time.monotonic()
        self.lately.append((now, self.p["cases"]))
        (t0, c0), (t1, c1) = self.lately[0], self.lately[-1]
        speed = (c1 - c0) / max(t1 - t0, 1e-9)
        left = max(self.cases - self.p["cases"], 0)
        self.p.update(beyond=sorted(self.beyond), seconds=round(self.before + now - self.began, 1))
        self.p.update(cases_left=left, cases_a_second=round(speed), hours_left=round(left / speed / 3600, 2) if speed else None)
        self.p.update(causes_of_faults=len(self.causes), causes_over_the_limit=self.more, told_at=time.strftime("%Y-%m-%d %H:%M:%S"))
        rows = sorted(self.causes.values(), key=lambda r: -r["times"])
        # The faults go first: killed between the two, a few are counted twice and none is lost.
        put(FAULTS, {"program": self.p["program"], "times_over_the_limit": self.more, "causes": rows})
        put(PROGRESS, self.p)

    def worker(self, cpu):
        """Feeds one process with blocks, one at a time, until the whole is done."""
        # The process takes this over from the thread that starts it.
        os.sched_setaffinity(0, {cpu})
        proc = None
        while True:
            block = self.ask()
            if block is None:
                break
            if proc is None:
                proc = ordered("blocks", stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
                self.procs.add(proc)
            hang = threading.Timer(HANGS_S, proc.kill)
            hang.start()
            found = None
            try:
                proc.stdin.write(f"{block}\n")
                proc.stdin.flush()
                for line in proc.stdout:
                    if line.startswith("@"):
                        found = json.loads(line[1:])
                        break
            except (OSError, ValueError):
                pass
            hang.cancel()
            self.out.put((block, found))
            if found is None or self.heavy(proc):
                proc.kill()
                proc.wait()
                self.procs.discard(proc)
                proc = None
        if proc:
            proc.kill()
        self.out.put(None)

    @staticmethod
    def heavy(proc):
        try:
            rows = Path(f"/proc/{proc.pid}/status").read_text().splitlines()
            return next((int(r.split()[1]) for r in rows if r.startswith("VmRSS")), 0) > WORKER_KB
        except OSError:
            return True

    def ask(self):
        with self.lock:
            return None if self.stop or self.p["cases"] >= self.cases else self.next()

    def go(self):
        self.lock, self.procs = threading.Lock(), set()

        def halt(*_):
            self.stop = True
            for proc in list(self.procs):
                proc.kill()

        signal.signal(signal.SIGTERM, halt)
        signal.signal(signal.SIGINT, halt)
        # Each worker has a thread of the processor of its own, so that the engine in it starts no more of them than that.
        cpus = sorted(os.sched_getaffinity(0))[:WORKERS]
        threads = [threading.Thread(target=self.worker, args=(cpu,)) for cpu in cpus]
        for t in threads:
            t.start()
        running, saved = len(threads), time.monotonic()
        while running:
            try:
                got = self.out.get(timeout=1)
            except queue.Empty:
                got = ()
            if got is None:
                running -= 1
            elif got and not (self.stop and got[1] is None):
                with self.lock:
                    self.over(*got)
            if time.monotonic() - saved > SAVE_S:
                self.save()
                saved = time.monotonic()
        self.save()


def status():
    print("it runs" if active() else "it does not run")
    if PROGRESS.exists():
        p = json.loads(PROGRESS.read_text())
        p["beyond"] = len(p["beyond"])
        print(json.dumps(p, indent=1))
        for row in json.loads(FAULTS.read_text())["causes"][:20]:
            print(row["times"], " | ".join(row["cause"]), "->", row["examples"][0]["again"])


def measure(states):
    def one(k):
        out = ordered(f"measure {k}", stdout=subprocess.PIPE).communicate()[0]
        return json.loads(next(line[1:] for line in out.splitlines() if line.startswith("@")))

    with ThreadPoolExecutor(WORKERS) as pool:
        told = list(pool.map(one, range(states)))
    for rows in zip(*(t["dimensions"] for t in told)):
        kinds = [n for r in rows for n in r["kinds"]]
        alike = {}
        for v, value in enumerate(rows[0]["values"]):
            alike.setdefault(tuple(r["answers"][v] for r in rows), []).append(value)
        depend = 100 * sum(n > 1 for n in kinds) / len(kinds)
        print(f"{rows[0]['name']}: {len(rows[0]['values'])} values, {len(alike)} unlike each other; {sum(kinds) / len(kinds):.2f} answers "
              f"a case on the average, {depend:.1f} % of the cases depend on it")
        for row in alike.values():
            if len(row) > 1:
                print("    alike:", ", ".join(row))
    classes = [set().union(*(t["classes"][c] for t in told)) for c in range(len(told[0]["classes"]))]
    print(f"{len(classes)} classes, {sum(len(c) == 1 for c in classes)} with one answer everywhere, "
          f"{sum(not any(a.startswith('Ok') for a in c) for c in classes)} never allowed; {len(told)} states")


def main(args):
    cases = int(float(args[args.index("--cases") + 1])) if "--cases" in args else CASES
    what = args[0] if args and not args[0].startswith("--") else "start"
    if what == "start":
        start(cases)
    elif what == "run":
        Run(int(args[1])).go()
    elif what == "stop":
        sys.exit(subprocess.run(["systemctl", "stop", UNIT]).returncode)
    elif what == "status":
        status()
    elif what in ("case", "life", "block", "measure"):
        if not PROGRAM.exists():
            OUT.mkdir(parents=True, exist_ok=True)
            shutil.copy2(built(), PROGRAM)
        if what == "measure":
            measure(int(args[1]) if len(args) > 1 else 60)
        else:
            sys.exit(ordered(f"{what} {args[1]}").wait())
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
