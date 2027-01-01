"""Divides the red tests of a run into new ones, known ones (scripts/known_red.txt) and cured ones, so that nobody compares by hand.
scripts/test_run.py does it at the end of every run. For a run of nextest over some crates:
    python3 scripts/known_red.py LOG...      (the output of nextest; who passed stands in the report of the same run, target/nextest)
Exit code: 1 while anything is red, known or not, or a line of the list is out of date; 2 a wrong call. The list hides nothing."""
import glob, hashlib, os, re, sys
import xml.etree.ElementTree as xml

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LIST = os.path.join(ROOT, "scripts/known_red.txt")
LONGEST = 240
FINE = {"PASS", "SLOW", "LEAK", "SETUP", "SETUP PASS", "START", "TERMINATING"}


def known():
    """By name: since when it is red, and what it says."""
    rows = [l.rstrip("\n").split(" | ", 2) for l in open(LIST, encoding="utf-8") if l.strip() and not l.startswith("#")]
    return {name: (since, told) for name, since, told in rows}


def told(text):
    """What the panics in the output of one test say, without the place in the code and the number of the thread."""
    found, now = set(), None
    for line in [l.strip() for l in text.splitlines()] + [""]:
        if re.match(r"thread '.*' (\(\d+\) )?panicked at ", line):
            now = []
        elif now is not None and (not line or line.startswith("note: run with ")):
            found.add(" ".join(now).replace(ROOT + "/", ""))
            now = None
        elif now is not None:
            now.append(line)
    whole = " // ".join(sorted(found))  # threads panic in any order
    return whole if len(whole) <= LONGEST else f"{whole[:LONGEST]}... #{hashlib.md5(whole.encode()).hexdigest()[:8]}"


def red_of_nextest(text):
    """By name what each red test of a nextest log says."""
    red = {}
    parts = re.split(r"^ *([A-Z][A-Z -]*?) +\[[ >]*[\d.]+s\] \([^)]*\) (\S+ \S+)$", text, flags=re.M)
    for how, name, after in zip(parts[1::3], parts[2::3], parts[3::3]):
        if how not in FINE:
            said = told(after) or {"TIMEOUT": "timed out"}.get(how, how)
            if name not in red or told(after):
                red[name] = said
    return red


def red_of_program(name, text):
    """The same for a test program that ran all its tests in one process."""
    parts = re.split(r"^---- (\S+) stdout ----$", text, flags=re.M)
    said = {t: told(after) for t, after in zip(parts[1::2], parts[2::2])}
    return {f"{name} {t}": said.get(t) or "FAILED" for t in re.findall(r"^test (\S+)(?: - should panic)? \.\.\. .*?FAILED$", text, re.M)}


def passed_by_report(text):
    """Who passed in the run of this log, from the report of nextest. None: the report is of another run."""
    run = re.search(r"Nextest run ID (\S+)", text)
    for path in glob.glob(os.path.join(ROOT, "target/nextest/*/junit.xml")):
        report = xml.parse(path).getroot()
        if run and report.get("uuid") == run[1]:
            return {f"{s.get('name')} {c.get('name')}" for s in report.iter("testsuite") for c in s.iter("testcase")
                    if c.find("failure") is None and c.find("error") is None}
    return None


def divide(red, passed):
    """Prints the three parts. Gives whether all is well."""
    rows = known()
    same = [t for t in red if t in rows and rows[t][1] == red[t]]
    other = [t for t in red if t in rows and rows[t][1] != red[t]]
    new = [t for t in red if t not in rows]
    cured = [t for t in rows if t in passed and t not in red]
    print(f"== red: {len(new)} new, {len(other)} known that say something else now, {len(same)} known, {len(cured)} cured")
    for t in new:
        print(f"  NEW    {t} | {red[t]}")
    for t in other:
        print(f"  OTHER  {t} | {red[t]}\n         the list: {rows[t][1]}")
    for t in same:
        print(f"  known  {t} | since {rows[t][0]}")
    for t in cured:
        print(f"  CURED  {t}: take its line out of scripts/known_red.txt")
    return not (red or cured)


def main(logs):
    if not logs:
        print(__doc__, file=sys.stderr)
        return 2
    red, passed = {}, set()
    for log in logs:
        text = open(log, errors="replace").read()
        if not re.search(r"Summary .*? tests? run", text):
            print(f"{log} is not the log of a whole run of nextest", file=sys.stderr)
            return 2
        red.update(red_of_nextest(text))
        fine = passed_by_report(text)
        if fine is None:
            print(f"{log}: the report of this run is gone, so cured tests cannot be told")
        passed |= fine or set()
    return 0 if divide(red, passed) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
