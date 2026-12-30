"""sym.py: what is already written, who writes what now, and no second copy of it. Run it as scripts/sym (own venv).

  search WORDS...            functions and types by meaning (English words, as in the code); also what other live branches just wrote
  claim NAME "INTENT" [--as WHO] [--anyway]   book a new shared function or type before writing it
  claim contracts "WHY"      open crates/we-contracts for a change
  claims | release NAME      the bookings and who holds which crate | give one back (NAME may be a crate)
  dupes [--new] [--baseline] copies in the tree; --new: only those not listed in scripts/copies.txt, exit 1 if any;
                             --baseline: list the present ones there as a debt
  allow A B "REASON"         two alike functions stay two; A and B as the refusal names them (written to scripts/copies.txt)
  hook                       the gate before every Edit and Write of an agent (JSON on stdin)
  commit-check               the same gate for what is staged (git pre-commit)
  --install                  lay the pre-commit hook

The index holds every version of a file once, by its hash, for all worktrees together: ~/.cache/we-sym/<repository>.db"""
import hashlib, json, os, re, sqlite3, subprocess, sys, time, zlib

HOME = os.path.expanduser("~/.cache/we-sym")
BOOKS = os.environ.get("WE_SYM_BOOKS", HOME)  # where the index lies (the test uses its own)
COPY = 0.80        # share of common 5-token runs from which two bodies are one body
MEANING = 0.90     # likeness of name, words and signature from which two functions do one thing ...
MEANING_BODY = 0.50  # ... when their bodies have this much in common too (not for the methods of a trait: they are meant to be alike)
MIN_TOKENS = 45    # below this a body is too short to be called a copy
LIVE = 24 * 3600   # a worktree touched since then is live: its new code counts for the others
LEASE = 2 * 3600   # a crate stays with its writer this long after the last write
CLAIM = 4 * 3600
KNOWN = 0.45       # a booking whose words are this near to an existing name is asked twice
# The only branches written on (owner, 2026-12-30): the common one, until main has taken it in, and main.
ONLY = os.environ.get("WE_SYM_BRANCHES", "main,feat/r16-universe").split(",")
SHARED = ("we-core", "we-contracts")  # a new public item here is booked first
VERSION = 2        # raise when parse() changes
PERM = 64


def git(wt, *a):
    r = subprocess.run(["git", "-C", wt, *a], capture_output=True)
    return r.stdout if r.returncode == 0 else None


def root_of(path):
    d = os.path.abspath(path)
    while d != "/":
        if os.path.exists(d + "/scripts/sym.py") and os.path.isdir(d + "/crates"):
            return d
        d = os.path.dirname(d)
    return None


def branch(wt):
    return (git(wt, "branch", "--show-current") or b"").decode().strip() or "(no branch)"


# ---------------------------------------------------------------- reading the code

_parser = None


def parser():
    global _parser
    if _parser is None:
        import tree_sitter, tree_sitter_rust
        _parser = tree_sitter.Parser(tree_sitter.Language(tree_sitter_rust.language()))
    return _parser


def leaves(node, src, out):
    t = node.type
    if t in ("line_comment", "block_comment", "attribute_item"):
        return
    if t in ("string_literal", "raw_string_literal", "char_literal") or not node.children:
        out.append((t, src[node.start_byte:node.end_byte].decode("utf8", "replace")))
        return
    for c in node.children:
        leaves(c, src, out)


def normal(node, src, name):
    """The body as tokens: own names of variables fall away, names of what is called, fields, types and numbers stay."""
    raw = []
    for part in ("parameters", "return_type", "body"):
        n = node.child_by_field_name(part)
        if n is not None:
            leaves(n, src, raw)
    seen, exact, loose = {}, [], []
    for i, (t, s) in enumerate(raw):
        after = raw[i + 1][1] if i + 1 < len(raw) else ""
        if s == "," and after in (")", "]", "}", ">"):
            continue
        if t == "identifier":
            before = raw[i - 1][1] if i else ""
            if s == name:
                s = "SELF"
            elif not (s[0].isupper() or after in ("(", "::", "!") or before == "::"):
                exact.append("v%d" % seen.setdefault(s, len(seen)))
                loose.append("v")
                continue
        exact.append(s)
        loose.append(s)
    return exact, loose


def words(name):
    return re.sub(r"([a-z0-9])([A-Z])", r"\1 \2", name).replace("_", " ").lower()


KINDS = {"function_item": "fn", "struct_item": "struct", "enum_item": "enum", "trait_item": "trait", "type_item": "type"}


def is_test(path):
    return re.search(r"/(tests|examples|benches|tests_\w+)/|[/_](tests?|fixtures|proptests)(_\w+)?\.rs$", "/" + path) is not None


def blob_of(src, path):
    """The name of what a file says. The same text as a test and as the engine itself is two things."""
    return hashlib.sha1(b"%d:%d:" % (VERSION, is_test(path)) + src).hexdigest()


def parse(src, path):
    """Every function and type of a file, as dicts."""
    out = []

    def walk(node, owner, of_trait, test):
        doc, attrs = [], ""
        for c in node.children:
            t = c.type
            text = src[c.start_byte:c.end_byte].decode("utf8", "replace")
            if t == "line_comment":
                if text.startswith("///"):
                    doc.append(text[3:].strip())
                continue
            if t == "attribute_item":
                attrs += text
                continue
            in_test = test or "cfg(test)" in attrs or "#[test]" in attrs or "proptest" in attrs
            body = c.child_by_field_name("body")
            if t == "mod_item" and body is not None:
                walk(body, owner, of_trait, in_test)
            elif t == "impl_item" and body is not None:
                ty = c.child_by_field_name("type")
                who = re.sub(r"<.*", "", src[ty.start_byte:ty.end_byte].decode("utf8", "replace"), flags=re.S).strip() if ty else ""
                walk(body, who, c.child_by_field_name("trait") is not None, in_test)
            elif t in KINDS:
                nm = c.child_by_field_name("name")
                name = src[nm.start_byte:nm.end_byte].decode() if nm else "?"
                exact, loose = normal(c, src, name)
                sig = src[c.start_byte:body.start_byte].decode("utf8", "replace") if body is not None else text
                grams = sorted({zlib.crc32("\x00".join(loose[i:i + 5]).encode()) for i in range(max(1, len(loose) - 4))})
                own = [x for x in loose if x[:1].isalpha() and x != "v"]
                out.append(dict(kind=KINDS[t], name=name, owner=owner, line=c.start_point[0] + 1,
                                pub=int(text.startswith("pub")), test=int(in_test), of_trait=int(of_trait),
                                doc=" ".join(doc)[:600], sig=" ".join(sig.split())[:400], ntok=len(loose),
                                exact=hashlib.sha1("\x00".join(exact).encode()).hexdigest()[:20], grams=grams,
                                body=" ".join(words(x) for x in own)[:2000]))
                if t == "trait_item" and body is not None:
                    walk(body, name, False, in_test)
            doc, attrs = [], ""

    walk(parser().parse(src).root_node, "", False, is_test(path))
    return out


# ---------------------------------------------------------------- the index

_model = None


def embed(texts):
    global _model
    import numpy as np
    if not texts:
        return np.zeros((0, 256), dtype=np.float32)
    if _model is None:
        os.environ["HF_HUB_OFFLINE"] = "1"
        from model2vec import StaticModel
        _model = StaticModel.from_pretrained(HOME + "/model")
    v = np.asarray(_model.encode(texts), dtype=np.float32)
    return v / np.maximum(np.linalg.norm(v, axis=1, keepdims=True), 1e-9)


def meaning(s):
    return "%s %s. %s. %s" % (words(s["owner"]), words(s["name"]), s["doc"], s["sig"])


def minhash(grams):
    import numpy as np
    rng = np.random.default_rng(7)
    a = rng.integers(1, 2**61, PERM, dtype=np.uint64) | np.uint64(1)
    b = rng.integers(0, 2**61, PERM, dtype=np.uint64)
    g = np.asarray(grams, dtype=np.uint64)[:, None]
    return ((g * a + b) >> np.uint64(32)).min(axis=0).astype(np.uint32)


FIELDS = "kind name owner line pub test of_trait doc sig ntok exact".split()


def _parse_file(job):
    path, rel = job
    with open(path, "rb") as f:
        src = f.read()
    return rel, blob_of(src, rel), parse(src, rel)


class Index:
    def __init__(self, wt):
        self.wt = wt
        common = git(wt, "rev-parse", "--path-format=absolute", "--git-common-dir").decode().strip()
        os.makedirs(BOOKS, exist_ok=True)
        self.db = sqlite3.connect(BOOKS + "/" + hashlib.sha1(common.encode()).hexdigest()[:12] + ".db", timeout=30)
        self.db.executescript("""
          pragma journal_mode=wal; pragma synchronous=off;
          create table if not exists sym(blob, idx, kind, name, owner, line, pub, test, of_trait, doc, sig, ntok, exact,
                                         grams blob, mh blob, vm blob, vb blob, primary key(blob, idx));
          create table if not exists done(blob primary key);
          create table if not exists tree(wt, path, blob, mtime, size, primary key(wt, path));
          create table if not exists live(wt primary key, at);
          create table if not exists claim(name primary key, intent, who, wt, at);
          create table if not exists lease(crate primary key, wt, at);""")

    def put(self, items):
        """items: (blob, symbols)"""
        import numpy as np
        new = [(b, ss) for b, ss in dict(items).items() if not self.db.execute("select 1 from done where blob=?", (b,)).fetchone()]
        flat = [(b, i, s) for b, ss in new for i, s in enumerate(ss)]
        vm = embed([meaning(s) for _, _, s in flat]).astype(np.float16)
        vb = embed([s["body"] or s["name"] for _, _, s in flat]).astype(np.float16)
        rows = [(b, i, *[s[f] for f in FIELDS], np.asarray(s["grams"], dtype=np.uint32).tobytes(),
                 minhash(s["grams"]).tobytes(), vm[n].tobytes(), vb[n].tobytes()) for n, (b, i, s) in enumerate(flat)]
        with self.db:
            self.db.executemany("insert or replace into sym values(%s)" % ",".join("?" * 17), rows)
            self.db.executemany("insert or ignore into done values(?)", [(b,) for b, _ in new])

    def sync(self):
        """Bring the index up to what lies in this worktree."""
        was = {p: (b, m, s) for p, b, m, s in self.db.execute("select path, blob, mtime, size from tree where wt=?", (self.wt,))}
        now, jobs = {}, []
        for d, dirs, files in os.walk(self.wt + "/crates"):
            dirs[:] = [x for x in dirs if x != "target" and not x.startswith(".")]
            for f in files:
                if f.endswith(".rs"):
                    st = os.stat(d + "/" + f)
                    rel = os.path.relpath(d + "/" + f, self.wt)
                    now[rel] = (st.st_mtime_ns, st.st_size)
                    if rel not in was or was[rel][1:] != now[rel]:
                        jobs.append((d + "/" + f, rel))
        if len(jobs) > 60:
            from multiprocessing import get_context
            with get_context("forkserver").Pool(6) as pool:
                got = pool.map(_parse_file, jobs, chunksize=8)
        else:
            got = [_parse_file(j) for j in jobs]
        self.put([(b, ss) for _, b, ss in got])
        with self.db:
            self.db.executemany("insert or replace into tree values(?,?,?,?,?)", [(self.wt, rel, b, *now[rel]) for rel, b, _ in got])
            self.db.executemany("delete from tree where wt=? and path=?", [(self.wt, p) for p in was if p not in now])
            self.db.execute("insert or replace into live values(?,?)", (self.wt, time.time()))

    def view(self, others=True):
        """All symbols of this worktree, and those of other live worktrees whose file differs from ours."""
        import numpy as np
        trees = [self.wt]
        if others:
            trees += [w for w, in self.db.execute("select wt from live where at>? and wt<>?", (time.time() - LIVE, self.wt)) if os.path.isdir(w)]
        rows, mine = [], set()
        for w in trees:
            got = self.db.execute("select t.path, s.* from tree t join sym s on s.blob=t.blob where t.wt=?", (w,)).fetchall()
            if w == self.wt:
                mine = {(r[0], r[1]) for r in got}
            else:
                have = {b for _, b in mine}
                got = [r for r in got if r[1] not in have]
            rows += [(w, *r) for r in got]
        syms = [dict(zip(["wt", "path", "blob", "idx"] + FIELDS, r)) for r in rows]
        for s, r in zip(syms, rows):
            s["grams"] = r[15]
        join = lambda i, ty, n: np.frombuffer(b"".join(r[i] for r in rows), dtype=ty).reshape(-1, n)
        return syms, join(16, np.uint32, PERM), join(17, np.float16, 256).astype(np.float32), join(18, np.float16, 256).astype(np.float32)


def key(s):
    crate = s["path"].split("/")[1] if s["path"].startswith("crates/") else s["path"]
    return "::".join(x for x in (crate, s["owner"], s["name"]) if x)


def where(s, wt):
    at = "%s:%s" % (s["path"], s["line"])
    return at if s["wt"] == wt else "%s (branch %s, just written)" % (at, branch(s["wt"]))


def common_share(a, b):
    import numpy as np
    x = np.frombuffer(a, dtype=np.uint32) if isinstance(a, bytes) else np.asarray(a, dtype=np.uint32)
    y = np.frombuffer(b, dtype=np.uint32) if isinstance(b, bytes) else np.asarray(b, dtype=np.uint32)
    n = len(np.intersect1d(x, y, assume_unique=True))
    return n / max(1, len(x) + len(y) - n)


def one_thing(s, o, sense, share):
    return share >= COPY or (sense >= MEANING and share >= MEANING_BODY and not (s["of_trait"] or o["of_trait"]))


# ---------------------------------------------------------------- the rules

def copies_file(wt):
    return wt + "/scripts/copies.txt"


def allowed(wt):
    out = set()
    if os.path.exists(copies_file(wt)):
        for line in open(copies_file(wt)):
            line = line.split("#")[0].strip()
            if " = " in line:
                out.add(frozenset(x.strip() for x in line.split(" = ", 1)))
    return out


def new_copies(ix, changes):
    """changes: [(path, old source or None, new source)]. What in the new sources is written already elsewhere."""
    import numpy as np
    paths = {p for p, _, _ in changes}
    fresh, rest = [], []
    for path, old, new in changes:
        before = {(s["owner"], s["name"]): s for s in parse(old, path)} if old else {}
        for s in parse(new, path):
            s.update(path=path, wt=ix.wt)
            b = before.get((s["owner"], s["name"]))
            s["before"] = b
            rest.append(s)
            if s["test"] or s["ntok"] < MIN_TOKENS or (b and b["exact"] == s["exact"]):
                continue
            fresh.append(s)
    if not fresh:
        return []
    syms, mh, vm, vb = ix.view()
    # the changed files as they will be, not as they were
    keep = [i for i, s in enumerate(syms) if not s["test"] and s["ntok"] >= MIN_TOKENS and s["path"] not in paths]
    here = [s for s in rest if not s["test"] and s["ntok"] >= MIN_TOKENS]
    pool = [syms[i] for i in keep] + here
    mh = np.concatenate([mh[keep]] + [minhash(s["grams"])[None] for s in here])
    vm = np.concatenate([vm[keep], embed([meaning(s) for s in here])])
    ok, out = allowed(ix.wt), []
    fm = embed([meaning(s) for s in fresh])
    for n, s in enumerate(fresh):
        near = (mh == minhash(s["grams"])).mean(axis=1)
        sense = vm @ fm[n]
        best = None
        for i in np.nonzero((near >= COPY - 0.2) | (sense >= MEANING))[0]:
            o = pool[i]
            if o is s or o["kind"] != s["kind"] or (o["name"] == s["name"] and o["owner"] == s["owner"] and o["path"] == s["path"]):
                continue
            if frozenset((key(s), key(o))) in ok:
                continue
            share = common_share(s["grams"], o["grams"])
            if not one_thing(s, o, sense[i], share):
                continue
            if s["before"] and common_share(s["before"]["grams"], o["grams"]) >= COPY:
                continue  # they were alike before this change
            if best is None or share > best[0]:
                best = (share, o)
        if best:
            share, o = best
            out.append("%s %s (%s:%d) is written already: %s, %s\n    %s\n    the bodies are %d%% the same. Call that one, or move the common part to a crate both may use. "
                       "Moving it? Take it out of the old place first. Two on purpose: scripts/sym allow '%s' '%s' \"why\""
                       % (s["kind"], s["name"], s["path"], s["line"], key(o), where(o, ix.wt), o["sig"][:240], round(share * 100), key(s), key(o)))
    return out


def new_shared(ix, changes):
    """New names: booked by somebody else, or in a shared crate and not booked."""
    out = []
    for path, old, new in changes:
        crate = path.split("/")[1] if path.startswith("crates/") else ""
        before = {s["name"] for s in parse(old, path)} if old else set()
        for s in parse(new, path):
            if s["name"] in before or s["test"] or s["of_trait"]:
                continue
            c = ix.db.execute("select who, wt, intent from claim where name=? and at>?", (s["name"], time.time() - CLAIM)).fetchone()
            if c and c[1] != ix.wt:
                out.append("%s is booked by %s (%s): %s. Wait for it or ask them; scripts/sym claims shows all" % (s["name"], c[0], c[1], c[2]))
            elif not c and crate in SHARED and s["pub"]:
                known = ix.db.execute("select 1 from tree t join sym s on s.blob=t.blob where t.wt=? and s.name=? and t.path like ?",
                                      (ix.wt, s["name"], "crates/%s/%%" % crate)).fetchone()
                if not known:
                    out.append("%s is a new shared name in %s: look whether it exists and book it first: scripts/sym claim %s \"what it does\"" % (s["name"], crate, s["name"]))
    return out


def frozen(ix, path):
    b = branch(ix.wt)
    if b not in ONLY:
        return ["%s: nothing is written on %s. There is one branch: %s (CLAUDE.md, Layers)" % (path, b, ", ".join(ONLY))]
    if path.startswith("crates/we-contracts/") and not ix.db.execute(
            "select 1 from claim where name='contracts' and wt=? and at>?", (ix.wt, time.time() - CLAIM)).fetchone():
        return ["%s: contracts are frozen. Must one change, say so first: scripts/sym claim contracts \"what and why\"; change it with all its callers, "
                "in a commit of its own, before what needs it (CLAUDE.md, Layers)" % path]
    return []


def lease(ix, path):
    layer = "/".join(path.split("/")[:2]) if path.startswith("crates/") else "laws" if path.startswith("laws/") else None
    if not layer:
        return []
    now = time.time()
    with ix.db:
        ix.db.execute("begin immediate")
        r = ix.db.execute("select wt, at from lease where crate=?", (layer,)).fetchone()
        if r and r[0] != ix.wt and now - r[1] < LEASE and os.path.isdir(r[0]):
            return ["%s has a writer: branch %s in %s, last write %d min ago. One writer per layer: take another crate, wait, or, when that work is over, scripts/sym release %s"
                    % (layer, branch(r[0]), r[0], (now - r[1]) / 60, layer)]
        ix.db.execute("insert or replace into lease values(?,?,?)", (layer, ix.wt, now))
    return []


# ---------------------------------------------------------------- the commands

def hook():
    d = json.load(sys.stdin)
    i = d.get("tool_input") or {}
    path = i.get("file_path") or ""
    wt = root_of(os.path.dirname(path))
    if not wt or d.get("tool_name") not in ("Edit", "Write"):
        return 0
    rel = os.path.relpath(os.path.abspath(path), wt)
    if not rel.startswith(("crates/", "laws/")):
        return 0
    ix = Index(wt)
    bad = frozen(ix, rel) or lease(ix, rel)
    if not bad and rel.endswith(".rs"):
        old = open(path, "rb").read() if os.path.exists(path) else None
        if d["tool_name"] == "Write":
            new = (i.get("content") or "").encode()
        else:
            a, b = (i.get("old_string") or "").encode(), (i.get("new_string") or "").encode()
            if old is None or not a or a not in old:
                return 0  # the edit itself will fail or makes a new file
            new = old.replace(a, b, -1 if i.get("replace_all") else 1)
        ix.sync()
        change = [(rel, old, new)]
        bad = new_shared(ix, change) + new_copies(ix, change)
        if not bad:  # at once visible to the others; the next sync reads the file as it came out
            blob = blob_of(new, rel)
            ix.put([(blob, parse(new, rel))])
            with ix.db:
                ix.db.execute("insert or replace into tree values(?,?,?,0,0)", (wt, rel, blob))
    if bad:
        print(json.dumps({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny",
                                                 "permissionDecisionReason": "write gate (scripts/sym):\n" + "\n".join(bad)}}))
    return 0


def commit_check(wt):
    if os.path.exists((git(wt, "rev-parse", "--path-format=absolute", "--git-path", "MERGE_HEAD") or b"/none").decode().strip()):
        return 0  # what is merged went through the gate on its own branch
    names = [p for p in (git(wt, "diff", "--cached", "--name-only", "-z", "--diff-filter=AMR", "--", "crates") or b"").decode().split("\0") if p]
    if not names:
        return 0
    ix = Index(wt)
    bad = [x for p in names for x in frozen(ix, p)]
    changes = [(p, git(wt, "show", "HEAD:" + p), git(wt, "show", ":" + p)) for p in names if p.endswith(".rs")]
    if changes:
        ix.sync()
        bad += new_copies(ix, changes)
    for b in bad:
        print("write gate: " + b, file=sys.stderr)
    return 1 if bad else 0


def dupes(ix, args):
    import numpy as np
    ix.sync()
    syms, mh, vm, _ = ix.view(others=False)
    pick = [i for i, s in enumerate(syms) if not s["test"] and s["ntok"] >= MIN_TOKENS]
    pairs, rows = set(), 4
    for at in range(0, len(pick), 1000):
        x, y = np.nonzero(vm[pick[at:at + 1000]] @ vm[pick].T >= MEANING)
        pairs.update((pick[at + a], pick[b]) for a, b in zip(x, y) if at + a < b and syms[pick[at + a]]["kind"] == syms[pick[b]]["kind"])
    for band in range(PERM // rows):
        box = {}
        for i in pick:
            box.setdefault((syms[i]["kind"], mh[i, band * rows:(band + 1) * rows].tobytes()), []).append(i)
        for same in box.values():
            if len(same) > 1:
                pairs.update((a, b) for n, a in enumerate(same) for b in same[n + 1:])
    ok = allowed(ix.wt)
    out = []
    for a, b in pairs:
        share = common_share(syms[a]["grams"], syms[b]["grams"])
        k = frozenset((key(syms[a]), key(syms[b])))
        if one_thing(syms[a], syms[b], float(vm[a] @ vm[b]), share) and len(k) == 2 and not ("--new" in args and k in ok):
            out.append((share * min(syms[a]["ntok"], syms[b]["ntok"]), share, a, b, k))
    out.sort(reverse=True, key=lambda x: x[0])
    if "--baseline" in args:
        with open(copies_file(ix.wt), "a") as f:
            if f.tell() == 0:
                f.write("# Copies that are known: A = B  # why. The gate refuses every other one. Lines marked debt wait for joining.\n")
            seen = set(ok)
            for _, share, a, b, k in out:
                if k not in seen:
                    seen.add(k)
                    f.write("%s = %s  # debt, %d%%\n" % (key(syms[a]), key(syms[b]), round(share * 100)))
        print("%d pairs in %s" % (len(seen), copies_file(ix.wt)))
        return 0
    for _, share, a, b, _ in out:
        print("%3d%% %4d tokens  %s (%s)  =  %s (%s)" % (round(share * 100), syms[a]["ntok"], key(syms[a]), where(syms[a], ix.wt), key(syms[b]), where(syms[b], ix.wt)))
    print("%d %spairs of copies" % (len(out), "new " if "--new" in args else ""))
    return 1 if out and "--new" in args else 0


def find(ix, text, n=12):
    import numpy as np
    syms, _, vm, vb = ix.view()
    q = embed([text])[0]
    score = 0.75 * (vm @ q) + 0.25 * (vb @ q)
    ask = set(words(text).split())
    for i, s in enumerate(syms):
        if s["test"]:
            score[i] -= 0.3
        score[i] += 0.12 * len(ask & set(words(s["name"]).split())) / max(1, len(ask))
    out, seen = [], set()
    for i in np.argsort(-score):
        if (key(syms[i]), syms[i]["path"]) not in seen:
            seen.add((key(syms[i]), syms[i]["path"]))
            out.append((float(score[i]), syms[i]))
        if len(out) == n:
            return out
    return out


def show(hits, wt):
    for sc, s in hits:
        print("%.2f %s  %s\n       %s" % (sc, key(s), where(s, wt), s["sig"][:200]) + ("\n       /// " + s["doc"][:200] if s["doc"] else ""))


def install(wt):
    p = git(wt, "rev-parse", "--path-format=absolute", "--git-common-dir").decode().strip() + "/hooks/pre-commit"
    if os.path.exists(p) and "we-sym" not in open(p).read():
        print("sym: %s is not mine, nothing done" % p, file=sys.stderr)
        return 2
    with open(p, "w") as f:
        f.write("#!/bin/bash\n# we-sym: no second copy, no contract changed in passing. Laid here by scripts/sym --install.\n"
                "cd \"$(git rev-parse --show-toplevel)\" || exit 0\n[ -x scripts/sym ] || exit 0  # a branch from before the gate\nexec scripts/sym commit-check\n")
    os.chmod(p, 0o755)
    print("sym: commits are guarded by " + p)
    return 0


def main(a):
    if not a or a[0] in ("-h", "--help"):
        print(__doc__)
        return 0
    if a[0] == "hook":
        return hook()
    wt = root_of(os.getcwd())
    if not wt:
        print("sym: not in a worktree of the engine", file=sys.stderr)
        return 2
    cmd, a = a[0], a[1:]
    if cmd == "--install":
        return install(wt)
    if cmd == "commit-check":
        return commit_check(wt)
    ix = Index(wt)
    if cmd == "search" and a:
        ix.sync()
        show(find(ix, " ".join(a)), wt)
        return 0
    if cmd == "dupes":
        return dupes(ix, a)
    if cmd == "allow" and len(a) == 3 and a[2].strip():
        with open(copies_file(wt), "a") as f:
            f.write("%s = %s  # %s\n" % (a[0], a[1], " ".join(a[2].split())))
        return 0
    if cmd == "claim":
        who = a.pop(a.index("--as") + 1) if "--as" in a else branch(wt)
        anyway = "--anyway" in a or "contracts" in a[:1]
        a = [x for x in a if x not in ("--as", "--anyway")]
        if len(a) == 2:
            ix.sync()
            hits = [h for h in find(ix, words(a[0]) + ". " + a[1], 5) if h[0] >= KNOWN]
            if hits and not anyway:
                print("perhaps it exists already; use it, or repeat with --anyway:")
                show(hits, wt)
                return 1
            with ix.db:
                ix.db.execute("begin immediate")
                ix.db.execute("delete from claim where at<?", (time.time() - CLAIM,))
                live = ix.db.execute("select name, intent, who, wt from claim").fetchall()
                if live:
                    v = embed([words(a[0]) + ". " + a[1]] + [words(n) + ". " + i for n, i, _, _ in live])
                    for (n, i, w, t), sim in zip(live, v[1:] @ v[0]):
                        if (w, t) != (who, wt) and (n == a[0] or (sim >= 0.75 and not anyway)):
                            print("booked already by %s (%s): %s, %s" % (w, t, n, i))
                            return 1
                ix.db.execute("insert or replace into claim values(?,?,?,?,?)", (a[0], a[1], who, wt, time.time()))
            print("booked %s for %s, %d h" % (a[0], who, CLAIM // 3600))
            return 0
    if cmd == "claims":
        for n, i, w, t, at in ix.db.execute("select * from claim where at>?", (time.time() - CLAIM,)):
            print("%s: %s | %s, %s, %d min ago" % (n, i, w, t, (time.time() - at) / 60))
        for c, t, at in ix.db.execute("select * from lease where at>?", (time.time() - LEASE,)):
            print("%s is written by %s, last %d min ago" % (c, t, (time.time() - at) / 60))
        return 0
    if cmd == "release" and len(a) == 1:
        with ix.db:
            n = ix.db.execute("delete from claim where name=?", (a[0],)).rowcount + ix.db.execute("delete from lease where crate=?", (a[0],)).rowcount
        print("released" if n else "nothing by that name")
        return 0 if n else 1
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
