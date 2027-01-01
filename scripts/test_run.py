"""Runs the built test programs for scripts/test.sh and tells what came of it. All it needs stands in WE_TEST_*."""
import json, os, re, subprocess, sys, time
import xml.etree.ElementTree as xml
sys.path.insert(0, "scripts")
sys.dont_write_bytecode = True
import known_red

OUT, JOBS, PROFILE = os.environ["WE_TEST_OUT"], int(os.environ["WE_TEST_JOBS"]), os.environ["WE_TEST_PROFILE"]
LONGEST = 10


def programs():
    """The programs whose tests share what they made: name, path, the directory they run in."""
    built = json.load(open(f"{OUT}/programs.json"))["rust-binaries"]
    dirs = {p["id"]: os.path.dirname(p["manifest_path"]) for p in json.load(open(f"{OUT}/metadata.json"))["packages"]}
    one = os.environ["WE_TEST_ONE"].split()
    return [(n, b["binary-path"], dirs[b["package-id"]]) for n, b in sorted(built.items()) if n in one], len(built)


def kept():
    """What scripts/kept_tests.sh gives to nextest, for the programs that run without it."""
    env = dict(os.environ)
    if os.path.exists("scripts/kept_tests.sh"):
        told = subprocess.run(["bash", "scripts/kept_tests.sh"], capture_output=True, text=True)
        env.update(l.split("=", 1) for l in told.stdout.splitlines() if "=" in l)
    return env


def nextest(but):
    """All other programs, a process for each test. Gives (name, seconds, failed) and the exit code."""
    cmd = ["cargo-nextest", "nextest", "run", "--binaries-metadata", f"{OUT}/programs.json", "--cargo-metadata", f"{OUT}/metadata.json",
           "--no-fail-fast", "-P", PROFILE, "-j", str(JOBS), "--no-tests", "pass"]
    if but:
        cmd += ["-E", "not (" + " | ".join(f"binary_id(={n})" for n in but) + ")"]
    log = f"{OUT}/nextest.log"
    began = time.time()
    rc = subprocess.run(cmd, stdout=open(log, "w"), stderr=subprocess.STDOUT).returncode
    path = f"target/nextest/{PROFILE}/junit.xml"  # nextest's store lies in the workspace, whatever CARGO_TARGET_DIR says
    found = []
    if os.path.exists(path) and os.path.getmtime(path) >= began:
        for s in xml.parse(path).getroot().iter("testsuite"):
            if s.get("name", "").startswith("@setup-script"):
                continue
            for c in s.iter("testcase"):
                bad = c.find("failure") is not None or c.find("error") is not None
                found.append((f"{s.get('name')} {c.get('name')}", float(c.get("time") or 0), bad))
    text = open(log, errors="replace").read()
    lost = re.search(r"(\d+)/(\d+) tests were not run", text)
    ran = re.search(r"Summary .*? (\d+)(?:/\d+)? tests? run", text)
    return found, rc, log, int(lost[1]) if lost else 0, int(ran[1]) if ran else 0


def alone(name, path, where, env):
    """One program as one process: its tests share what they made. Gives its tests, and whether it came to its end."""
    log = f"{OUT}/{name.replace('::', '-')}.log"
    began = time.time()
    done = subprocess.run([path, f"--test-threads={JOBS}"], cwd=where, env=env, stdout=open(log, "w"), stderr=subprocess.STDOUT)
    text = open(log, errors="replace").read()
    tests = [(f"{name} {m[1]}", 0.0, m[2] == "FAILED") for m in re.finditer(r"^test (\S+)(?: - should panic)? \.\.\. .*?(ok|FAILED)$", text, re.M)]
    counted = re.search(r"test result: .*? (\d+) passed; (\d+) failed; (\d+) ignored", text)
    return tests, (int(counted[1]), int(counted[2]), int(counted[3])) if counted else None, time.time() - began, log, done.returncode


def main():
    one, all_programs = programs()
    found, rc, log, lost, ran = nextest([n for n, _, _ in one] if PROFILE == "default" else [])
    bad = [(t, log) for t, _, f in found if f]
    fine = {t for t, _, f in found if not f}
    told = known_red.red_of_nextest(open(log, errors="replace").read())
    long, passed = [(s, t) for t, s, _ in found], sum(not f for _, _, f in found)
    broken = []
    if rc not in (0, 100):
        broken.append(f"nextest ended with {rc}: {log}")
    if ran != len(found):
        broken.append(f"nextest ran {ran} tests, its report tells of {len(found)}: {log}")
    if lost:
        broken.append(f"{lost} tests were not run, nextest was stopped: {log}")
    if PROFILE == "default":
        env = kept() if one else {}
        for name, path, where in one:
            tests, counted, took, log1, code = alone(name, path, where, env)
            long.append((took, f"{name}, all its tests in one process"))
            bad += [(t, log1) for t, _, f in tests if f]
            fine |= {t for t, _, f in tests if not f}
            told.update(known_red.red_of_program(name, open(log1, errors="replace").read()))
            if counted is None:
                broken.append(f"{name} did not come to its end (exit {code}): {log1}")
            else:
                passed += counted[0]
                if counted[1] and not any(t.startswith(name + " ") for t, _ in bad):
                    broken.append(f"{name}: {counted[1]} failed: {log1}")
    print("== the longest")
    for s, t in sorted(long, reverse=True)[:LONGEST]:
        print(f"{s:6.1f} s  {t}")
    well = known_red.divide({t: told.get(t, "FAILED") for t, _ in bad}, fine)
    if bad or broken:
        print("== failed")
        for l in sorted({l for _, l in bad}):
            print(f"  {sum(l == of for _, of in bad)} tests: {l}")
        for b in broken:
            print(f"  {b}")
    print(f"== {passed} passed, {len(bad)} failed, {all_programs} programs")
    left = ["the slow list (scripts/test.sh --slow)"] if PROFILE == "default" else ["everything but the slow list (scripts/test.sh)"]
    print("NOT RUN here: " + "; ".join(left + ["doc tests, #[ignore] tests, nbody and the goldens in release (scripts/check.sh)"]))
    return 0 if well and not broken else 1


sys.exit(main())
