# S05 — Names, Languages, Morphology

Source subsystem (Python, read-only reference): `engine/sim/names/` — `types.py`, `langgen.py`, `earth.py`, `make.py`, `decline.py`, `numerals.py`, `api.py`, data in `sim/names/data/`, tests in `sim/names/tests/`.
Consumers seen in Python: `sim/society/polity_geo.py` (settlement/province names), `sim/society/service_map.py` / `service_home.py` (language per province, currency), `sim/world/world_names.py` (person names), `sim/society/kin.py` (kin terms; uses the declension plugin).

---

## 1. Purpose and scope

The names subsystem gives every nameable thing in the world (person, family/lineage, settlement, river, mountain, province, state, language, faith, street, workplace, currency) a **name that is a pure, deterministic function of its request**: (world seed, language id, kind, key, sex), plus what the caller adds: the uniqueness variant (8.6), a contact language (8.4) and terrain (8.7), and for a person the kin facts (lineage keys, the parents' given names, grandparents as namesakes, the spouse's family name) and renown (8.5) and the living siblings the name must differ from (8.6). The names subsystem itself stores nothing in the world snapshot except explicit overrides (renames, names given by agents) and the language splits made by history (the `LanguageTree` of 8.3); the world state also keeps the display names already given to persons and sites as text, and the copies of the settlement name in the knowledge ledger: the residents' own `home.city` fact and its retold form `about.<teller>.home.city` (DECISIONS 24). Re-deriving a name from the same request gives the same result, in any order and in any process. A person's kin facts and living siblings change with time (a marriage, a death), so a request built later can give another name: the name given is therefore kept as text and is not replaced by a new derivation (DECISIONS 24).

It simulates:

1. **Procedural languages** ("conlangs"). Each world has numbered languages `L0, L1, …`. Every 4 consecutive languages form a **family** sharing a proto-language: phoneme inventory with Zipf-like frequencies, 2–4 syllable templates, a proto-lexicon (one root per meaning of a 64-entry meaning list, DECISIONS 17), and proto-morphemes (name-class suffixes: male, female, city, river, …). Each daughter language keeps its own subset of morphemes, picks a stress rule, and a chain of 3–6 regular **sound changes** applied to all roots and morphemes. Related languages therefore produce visibly related names.
2. **Name generation** from a language: compose 1–2 roots (meaningful from the lexicon, or meaningless random syllables for people) plus a class morpheme, join with linking vowels/consonants, compute stress, grammatical gender and (for the inflection plugin) declinability. Reject and retry on length limits and forbidden substrings.
3. **Earth name bank** (optional data pack): real given names and surnames per culture (12 culture files from a Wikidata CC0 export, 2026-11-24), weighted by frequency, with culture-specific name order (given-family vs family-given), patronymics, gendered surname forms and marriage surname rules.
4. **Morphology** (optional plugin): Python renders everything in Russian Cyrillic and declines names in 6 cases × 2 numbers by Rosenthal's rules. In Rust this becomes a **language-agnostic core** (phonemes, gender/noun class, number, animacy, stress) plus pluggable **Orthography** (phonemes → script) and **Inflector** (record → case/number forms) traits. Russian Cyrillic + Russian declension is one plugin, kept for parity; the core never requires it.
5. **Numerals** (optional plugin): Russian number words in all cases and noun agreement. Only two language-agnostic mechanics survive: plural-category classification (belongs to the inflector) and **approximate-quantity estimation** ("about 40 coins", "a handful"), which lives outside this subsystem, in `we_checks::approx` — §3.12.

Out of scope: kinship graph and kin terms (society/kin), who knows whose name (perception/knowledge), the political map assigning languages to provinces (society/polity geo). This subsystem only exposes functions those call.

---

## 2. Data model (Rust sketches)

### 2.1 Identifiers and keys

```rust
pub struct WorldSeed(pub u64);

/// Python: lang_seed string "<world_seed>-L<k>". Family = k / 4.
#[derive(Clone, Copy, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct LanguageId { pub world: WorldSeed, pub index: u32 }
impl LanguageId { pub fn family(&self) -> FamilyId { FamilyId { world: self.world, index: self.index / 4 } } }
pub struct FamilyId { pub world: WorldSeed, pub index: u32 }
// Python also accepts free-form seeds without "-L<k>": family = int_be(sha256("names-family-of|"+seed)[0..4]) % 1000.
// Rust: LanguageId is always structured; drop free seeds (or keep a FreeSeed(String) variant for tools only).
// Canonical string form "<world>-L<index>" is what enters hashes.

/// Python KINDS, in this order.
#[derive(Clone, Copy, Eq, PartialEq, Hash, Debug)]
pub enum NameKind { Person, Family, Place, Province, State, Language, Faith, Street, Workplace, Currency }
/// Place sub-kind: Python derives it from the key prefix "river:" / "mountain:" (else city).
pub enum PlaceSub { City, River, Mountain }

/// Stable key of the named entity. Python string keys:
///   "country:<id>" (State), "province:<id>", "s:<settlement_id>" (city), "river:<n>", "mountain:<n>",
///   "person:<id>", "currency:<country_id>", street/workplace keys, "<key>#<i>" for compound parts.
/// The canonical string (same as Python) is what enters the hash, so names stay stable.
pub enum NameKey {
    State(u32), Province(u32), Settlement(u32), River(u32), Mountain(u32),
    Person(u64), Family(u64), Street(u64), Workplace(u64), Currency(u32), Faith(u32), LanguageName(u32),
    Part(Box<NameKey>, u8),
    Raw(String),
}
impl NameKey { pub fn canonical(&self) -> String; }

pub enum Sex { M, F }
pub enum Gender { M, F, N }        // grammatical gender / noun class (3-way in parity mode)
pub enum Number { Sg, Pl }
pub enum NameOrder { GivenFamily, FamilyGiven }
/// Provenance of inflected forms; worst-of when combining: Data < Rule < Guess.
pub enum FormSource { Data, Rule, Guess }
```

### 2.2 Phonology

```rust
/// Python phoneme strings: 5 vowels, 20 consonants (digraph phonemes sh zh ch ts, glide j).
pub enum Phoneme { A, E, I, O, U, P, B, T, D, K, G, M, N, S, Z, F, V, H, L, R, Sh, Zh, Ch, Ts, J }
pub const VOWELS: [Phoneme; 5] = [A, E, I, O, U];
pub const PROTO_CONS: [Phoneme; 16] = [P,B,T,D,K,G,M,N,S,Z,F,V,H,L,R,Sh];  // order matters (sampling)
pub const CORE_CONS:  [Phoneme; 5]  = [T,K,N,M,S];                         // always present
pub const STOPS:      [Phoneme; 7]  = [P,B,T,D,K,G,F];                     // F counts as a "stop" for CC onsets
pub const LIQUIDS:    [Phoneme; 2]  = [R,L];
pub const BAD_CLUSTERS: [(Phoneme,Phoneme); 2] = [(T,L),(D,L)];
pub const CODA_POOL:  [Phoneme; 9]  = [N,M,R,L,S,K,T,J,Sh];
pub enum SyllableTemplate { CV, V, VC, CCV, CCVC, CVC }
pub const TEMPLATE_POOL: [SyllableTemplate; 5] = [CVC, V, VC, CCV, CCVC];  // CV always first
pub enum StressRule { Initial, Penult, Final, Weight }                     // STRESS_RULES order
pub type Morph = SmallVec<[Phoneme; 8]>;
pub enum SoundChangeKind { Voice, Devoice, PalatK, PalatT, PalatS, Spirant, VShift, Liquid, Nasal, Fortition } // CHANGE_POOL order
pub struct SoundChange { pub kind: SoundChangeKind, pub a: Option<Phoneme>, pub b: Option<Phoneme> }
```

### 2.3 Morpheme slots and shapes

```rust
/// Python SLOTS = keys of SHAPES in this order (order matters for RNG consumption).
pub enum Slot { Male, Female, City, River, Mountain, Province, State, Family, Language, Faith, Street, Workplace, Currency }
/// Shape alphabet: 'C' onset consonant (non-j, weighted), 'K' coda (uniform among codas),
/// 'V' vowel (weighted), literal lowercase vowels ('a','e','i','o') as themselves.
```

| Slot | Shapes (shape, weight) |
|---|---|
| male | (VK,4) (K,3) (VCVK,2) (a,1) (o,1) |
| female | (a,4) (ia,3) (Ca,3) (VCa,3) (e,1) (VK,1) |
| city | (VK,4) (K,2) (VCa,2) (a,2) (o,1) |
| river | (a,3) (VK,2) (Ca,2) (i,1) |
| mountain | (VK,3) (Ca,2) (a,2) |
| province | (ia,3) (VCa,3) (VK,2) |
| state | (ia,4) (VK,2) (VCa,2) |
| family | (VK,4) (K,2) (VCVK,2) |
| language | (VK,3) (K,2) (a,1) |
| faith | (a,3) (VK,2) (VCa,2) |
| street | (a,2) (VK,3) (Ca,1) |
| workplace | (VK,3) (a,2) (o,1) |
| currency | (VK,3) (a,2) (K,1) |

* `PICK` (how many of the 3 proto-morphemes a language keeps): male 2, female 2, city 2, every other slot 1.
* Kind → slot: Person → Male/Female by sex; Place → River/Mountain/City by key prefix; Family, Province, State, Language, Faith, Street, Workplace, Currency → same-named slot.
* `GENERIC` gender (gender of the implicit head noun, used for indeclinables): city m, river f, mountain f, province f, state f, family m, language m, faith f, street f, workplace n, currency f.
* `ANIMATE` kinds: Person, Family.
* `ROOTS` (min,max roots per word): person (1,1), family (1,1), place (1,2), province (1,2), state (1,2), language (1,1), faith (1,1), street (1,2), workplace (1,1), currency (1,1).

### 2.4 Language

```rust
pub struct ProtoLanguage {               // one per (world, family); shared by its 4 daughters
    pub consonants: Vec<(Phoneme, f32)>,  // weighted (Zipf-like), 10..=15 entries
    pub vowels: Vec<(Phoneme, f32)>,      // 3..=5
    pub codas: Vec<Phoneme>,              // 2..=4
    pub templates: Vec<SyllableTemplate>, // 2..=4, first is CV
    pub link_vowel: Phoneme,
    pub link_cons: Phoneme,
    pub roots: BTreeMap<MeaningId, Morph>,     // 1 or 2 syllables per meaning
    pub morphemes: BTreeMap<Slot, [Morph; 3]>, // 3 candidates per slot
}
pub struct Language {
    pub id: LanguageId,
    pub family: FamilyId,
    pub proto: Arc<ProtoLanguage>,
    pub stress: StressRule,
    pub changes: Vec<SoundChange>,             // 3..=6, applied in order
    pub morphemes: BTreeMap<Slot, Vec<Morph>>, // PICK[slot] entries, evolved & cleaned
    pub roots: BTreeMap<MeaningId, Morph>,     // evolved proto roots
}
```

### 2.5 Meanings

```rust
pub struct MeaningId(pub u16);
pub struct Meaning { pub key: &'static str, pub for_places: bool, pub for_people: bool }
```
Data: `sim/names/data/meanings.tsv`, header `id gloss use` (tab-separated), 64 data rows after the header (corrected per DECISIONS 17), `use` ⊆ {p = places/things, h = humans}. **Embed** (tiny). In Rust keep only key + flags; the Russian gloss column moves to the Russian plugin's localisation table. Row order matters (RNG choice over the pool). Rows (key use): water ph, stone ph, river p, mountain p, sun ph, moon ph, star ph, sky ph, wind ph, fire ph, earth p, sea p, lake p, forest p, tree p, field p, flower ph, bird ph, wolf ph, bear ph, horse ph, fish p, deer ph, eagle ph, light ph, dark p, white ph, black p, red ph, gold ph, silver ph, iron p, salt p, bread p, home p, gate p, bridge p, road p, tower p, wall p, old p, new p, high p, great ph, far p, east p, west p, north p, south p, spring ph, summer ph, winter ph, rain ph, snow ph, morning ph, night ph, people p, mother ph, peace ph, strong h, brave h, wise h, joy h, hope h.

### 2.6 Draft and record

```rust
/// Python "Draft": generator output before inflection (DRAFT_FIELDS src ru g anim stress indecl gloss, + parts, order, num).
pub struct NameDraft {
    pub phonemes: Option<Morph>,  // generated names; None for bank names
    pub src: String,              // phoneme string, or native spelling for bank names (지훈, 王, Александр)
    pub display: String,          // Python "ru": nominative singular in the active orthography
    pub gender: Gender,           // set by the final morpheme (generated) or by sex (people)
    pub animate: bool,
    pub stress: Option<u8>,       // 1-based syllable of display; None = unknown
    pub indeclinable: bool,       // inflector hint
    pub meanings: Vec<MeaningId>, // Python gloss = space-joined Russian glosses
    pub number: Number,           // Sg unless pluralia tantum
    pub order: Option<NameOrder>,
    pub parts: Vec<NamePart>,     // compound (given, patronymic, family) in written order
}
pub enum PartRole { Given, Patronymic, Family }
pub struct NamePart { pub role: PartRole, pub draft: NameDraft }

/// Python "Record" (RECORD_FIELDS v k id lang src ru g anim num indecl stress order f pl parts gloss by; version 1).
pub struct NameRecord {
    pub version: u8,              // RECORD_VERSION = 1
    pub kind: NameKind,
    pub key: NameKey,
    pub lang: Option<LanguageId>, // None for names from outside (agent-given, renamed)
    pub draft: NameDraft,
    pub forms: Option<InflectedForms>,     // plugin view, not core state
    pub part_records: Vec<NameRecord>,     // key = Part(key, i)
}
pub struct InflectedForms {
    pub sg: Vec<String>,          // one per plugin case; Russian: 6 (nom gen dat acc ins loc)
    pub pl: Option<Vec<String>>,  // Russian: only Currency kind (PLURAL_KINDS) + dictionary words
    pub indeclinable: bool,       // all sg forms equal
    pub source: FormSource,
}
```
Validity (Python `make.validate`): sg length = case count, all non-empty, sg[0] == display; pl same shape if present; indeclinable ⇒ all sg equal; enum values valid. pl forced to None for every kind except Currency.

### 2.7 Earth bank

```rust
pub struct CultureCode([u8; 2]);   // be bg de en es hu ja ko ru uk vi zh
pub enum BankKind { Given, Family }
pub enum DisplayBy { Label, Translit } // Russian Wikidata label vs practical transcription rule
pub struct BankRow {
    pub kind: BankKind, pub sex: Option<Sex>,  // sex only for Given
    pub src: String,                           // native spelling
    pub display: String,                       // Python "ru"
    pub stress: Option<u8>, pub indeclinable: bool,
    pub weight: u32,                           // bearers in Wikidata, capped at 5% of pool sum
    pub display_by: DisplayBy,
}
pub struct Pool { pub rows: Vec<BankRow>, pub cum: Vec<u64>, pub total: u64 } // file order = weight desc
pub struct CultureBank { pub code: CultureCode, pub header: Vec<String>, pub male: Pool, pub female: Pool, pub family: Pool, pub excluded: bool }
pub struct NamingConvention {
    pub order: NameOrder,                  // FamilyGiven for EAST_ORDER = {ko, zh, vi, ja, hu}
    pub patronymic: bool,                  // PATRONYMIC_CULTURES = {ru, be}
    pub gendered_surname: bool,            // RU_SURNAME_CULTURES = {ru, uk, be, bg}
    pub joined_src: bool,                  // JOINED_SRC = {ko, zh, ja}: native parts written without space
    pub wife_keeps_surname: bool,          // WIFE_KEEPS = {ko, zh, vi, es}; children always take the father's
}
```
Data files: `sim/names/data/earth/<culture>.csv` (425–712 lines each). Format: leading lines starting with "#" are header marks; then CSV header `kind,sex,src,ru,stress,indecl,weight,ru_by`; indecl "0"/"1"; stress empty or int. **Load at runtime** from a data-pack directory (cargo feature `earth-bank`; optionally include_str!). Semantic header marks: line starting with `# excluded:` excludes the culture; `# below-target-kept:` documents an accepted short pool; `# weight-cap <pool> <name>: a -> b` documents caps. `patronymic_except.tsv` (15 rows) belongs to the Russian plugin.

Bank targets: CAPS = {m: 200, f: 200, family: 300}; MAX_SHARE = 0.05. Rule: a culture is excluded if any pool has fewer than CAPS/2 rows, unless marked below-target-kept. Current state: vi excluded (family 138 < 150); ko kept with 122 surnames. Active cultures = sorted file names, not excluded, all three pools non-empty: be bg de en es hu ja ko ru uk zh (11).
Transcription systems used to build display forms (keep citations): Korean — Kontsevich (from Hangul; overrides the Wikidata label); Chinese — Palladius (from pinyin); Japanese — Polivanov (from kana); Cyrillic and Latin sources — standard practical transcription rules.

---

## 3. Algorithms

### 3.1 Hashing and RNG streams

Python hash primitives, both over the UTF-8 string `"|".join(str(p) for p in parts)`:
* **unit float** (`earth._h`, identical to `polity_base._h`): u = int_be(sha256(s)[0..6]) / 2^48 ∈ [0,1).
* **seeded PRNG** (`langgen._rng`): `random.Random(int_be(sha256(s)[0..8]))` — CPython Mersenne Twister; randint/sample/shuffle/choice are CPython-specific algorithms.

Rust: one engine-wide primitive `stream(tags) -> Rng` (SHA-256 of the joined tags → seed a counter PRNG such as ChaCha8 or PCG64), and `unit(tags)` kept **bit-exact** with Python (6 bytes / 2^48), so Earth-bank picks and culture_for match Python exactly. The langgen streams are not bit-compatible without emulating CPython random; **decision: do not reproduce Python conlang names bit-for-bit**; regenerate golden vectors from Rust. (Optional cargo feature `py-compat`: MT19937 + CPython _randbelow/sample/shuffle semantics if old saves must keep names.)

Stream tags (keep exactly; they define independence):

| Purpose | Tags |
|---|---|
| proto-language | ("names-proto", world, fam) |
| proto root of meaning | ("names-root", world, fam, meaning_key) |
| root length | ("names-rlen", world, fam, meaning_key): random() < 0.55 ⇒ 1 syllable, else 2 |
| proto-morpheme i of slot | ("names-morph", world, fam, slot, i); its shape from ("names-shape", world, fam, slot, i) |
| daughter language | ("names-lang", lang_seed) |
| word attempt | ("names-word", lang_seed, kind, key, sex or "", attempt) |
| Earth given name | unit("earth", culture, key, "given", sex) |
| Earth surname | unit("earth", culture, key, "family") |
| Earth father (patronymic) | unit("earth", culture, key, "father") |
| culture of language k | unit(world_seed, "earth-culture", k) |

Helpers:
* weighted(r, pairs): x = r.random() × Σw; for (item, w): x −= w; if x < 0 return item; fallback last item.
* zipf(r, items): shuffle items with r; weight at position i (0-based) = round(1/(i+1)^0.8 + 0.15, 4) → 1.15, 0.7243, 0.5652, 0.4799, 0.4259, 0.3885, 0.3608, 0.3395, 0.3224, 0.3085, 0.2969, 0.287 …

### 3.2 Proto-language (per world × family)

r = stream("names-proto", world, fam); in this order:
1. extra = PROTO_CONS minus CORE_CONS (11 items, PROTO_CONS order); cons = CORE_CONS ++ r.sample(extra, r.randint(5, 9)) → 10–14 consonants.
2. If no liquid in cons: append r.choice(LIQUIDS).
3. vowels = [a, i, u] ++ [v for v in (e, o) if r.random() < 0.7] → 3–5 vowels.
4. codas = [c in CODA_POOL if c ∈ cons or c == j]; codas = r.sample(codas, min(len, r.randint(2, 4))). (j is always coda-eligible though never an onset consonant.)
5. templates = [CV] ++ r.sample(TEMPLATE_POOL, r.randint(1, 3)). If cons has no stop or no liquid: drop templates starting with CC, fallback [CV, CVC]; if fewer than 2: append CVC. (Dead in practice, see B4.)
6. consonants = zipf(r, cons); vowels = zipf(r, vowels).
7. link_vowel = r.choice(vowel list); link_cons = r.choice([c ∈ cons if c ∈ {n,r,l,v,s}] or cons).
8. Roots, per meaning in table order: n = 1 if stream("names-rlen",…).random() < 0.55 else 2; root = syllables(stream("names-root",…), n).
9. Proto-morphemes, per slot in Slot order, i in 0..3: shape = weighted(stream("names-shape",…,slot,i), SHAPES[slot]); morph = shape_fill(stream("names-morph",…,slot,i), shape).

onsets = consonants without j (weights kept).

syllables(r, n) → phonemes; for i in 0..n:
* t = r.choice(templates); if t starts with V and (i > 0 or r.random() < 0.5): t = "C" + t (random() drawn only when i == 0).
* t starts with CC: first = weighted(r, onsets ∩ STOPS) (none if empty); liq = onsets ∩ LIQUIDS minus (first, x) ∈ BAD_CLUSTERS; if first and liq: push first, weighted(r, liq); else push weighted(r, onsets); consume 2 chars.
* else t starts with C: push weighted(r, onsets); consume 1.
* push weighted(r, vowels).
* if the remaining template ends with C and has length > 1 (i.e. "VC"): push r.choice(codas).

shape_fill(r, shape): C → weighted onset; K → uniform coda; V → weighted vowel; literal vowel → itself.

### 3.3 Daughter language

r = stream("names-lang", lang_seed):
1. changes = [pick(r, kind) for kind in r.sample(CHANGE_POOL, r.randint(3, 6))]; parameter pairs: Spirant ∈ {(p,f),(b,v),(k,h),(g,h)}; VShift ∈ {(a,o),(o,u),(e,i),(u,o),(i,e)}; Liquid ∈ {(r,l),(l,r)}; Fortition ∈ {(v,b),(h,k),(z,d),(f,p)}; others unparameterised.
2. For each slot in Slot order: chosen = sorted(r.sample(range(3), PICK[slot])); evolve each; clean_morphemes (§3.4).
3. roots = evolve(every proto root).
4. stress = r.choice(STRESS_RULES) — drawn **after** step 2.

apply_change(change, tokens): neighbours are read from the *input* sequence (simultaneous application), output is a copy:

| kind | condition at position i | result |
|---|---|---|
| Voice | x ∈ {p,t,k,s,f,sh}, prev ∈ VOWELS, next ∈ VOWELS | p→b t→d k→g s→z f→v sh→zh |
| Devoice | x ∈ {b,d,g,z,v,zh}, i is last | inverse map |
| PalatK | x ∈ {k,g}, next ∈ {i,e} | k→ch, g→zh |
| PalatT | x ∈ {t,d}, next == i | t→ts, d→z |
| PalatS | x == s, next == i | sh |
| Nasal | x == n, next ∈ {p,b} | m |
| VShift a>b | x == a and i < last | b (final vowel never shifts → gender-bearing ending kept) |
| Spirant / Liquid / Fortition a>b | x == a | b |

Properties (tested): length preserved; consonant stays consonant, vowel stays vowel; final vowel unchanged. evolve = fold in order.

### 3.4 Forbidden-substring filtering

* `banned.tsv` — copy of a book's canon list. **Drop**; replace with world-config reserved_substrings (empty default).
* `ROUGH` — 42 Russian profane/crude substrings hard-coded in `langgen.py` (e.g. хуй, пизд, бля, еба, сук, жоп, гей, лох …). Moves into the Russian orthography plugin as forbidden_substrings(). [NEW] the Latin orthography plugin ships its own short list.

rough_morpheme(m): true if for any left context in {(), (t), (a)} the rendering of (left ++ m), with the left context's letters cut off the front, lower-cased, contains a forbidden substring.

clean_morphemes(chosen): if none rough → unchanged. Else pool = evolved proto-morphemes 0..3 of the slot, then evolved spare proto-morphemes i = 3..259 (same tags/shape scheme), filtered non-rough and not already chosen; each rough chosen morpheme is replaced by pool.pop_front(); empty pool → error (never observed).

### 3.5 Word generation

word(lang, kind, key, sex): Person requires sex (m/f), other kinds ignore it. slot = slot_of(kind, key, sex). Meaning pool = meanings with h for animate kinds, p otherwise.

Attempt a (0 ≤ a < ATTEMPTS = 64), r = stream("names-word", lang, kind, key, sex or "", a):
1. n_roots = r.randint(lo, hi) from ROOTS[kind].
2. Each root: if kind animate and r.random() < 0.6: stem = evolve(changes, syllables(r, proto, r.choice([1,1,2]))) — meaningless; else (mid) = r.choice(pool entries whose gloss is not yet used); stem = lang.roots[mid]; record meaning.
3. If Person and r.random() < 0.3: append one more evolved 1-syllable meaningless stem.
4. morph = r.choice(lang.morphemes[slot]).

Loop: for link in link_options(lang) (outer) × for a in 0..64 (inner; attempts computed once and reused):
1. tokens = join(stems ++ [morph], link): between consecutive non-empty pieces, consonant+consonant inserts link_vowel; vowel+vowel inserts link.
2. display = render(tokens).
3. Reject if syllables(display) > MAX_SYLLABLES (4) or len(display) > MAX_LETTERS (12) or display contains a forbidden substring.
4. stress = stress_of(rule, tokens, display).
5. (gender, indecl) = classify(display, kind, slot, sex, stress).
6. Russian parity mode: reject if stop_hit(draft) (§3.5.1).
7. Accept: draft {src = phoneme string, display, gender, animate = kind ∈ ANIMATE, stress, indecl, meanings}.
All rejected → error (Python RuntimeError "cannot compose name … in 64 attempts and N links").

link_options(lang) = [link_cons] ++ [c ∈ (n, r, l, v, s) present among consonants] ++ [other consonants in Zipf order], j excluded, de-duplicated, link_cons first.

stress_of(rule, tokens, display): n = vowel phonemes; n ≤ 1 → 1. Initial 1; Penult n−1; Final n; Weight → n if last token is a consonant else n−1. Then if s == n and display ends with a vowel letter preceded by a vowel letter → s = n−1 (a stressed final -а after a vowel would make the Russian word indeclinable).

classify(display, kind, slot, sex, stress) (Russian-parity; language-agnostic mode uses morpheme_gender, which gives the same gender):
* generic = sex for Person else GENERIC[slot]; last = last letter (lower).
* last ∈ "оеиуюэы" → (generic, indecl true).
* last ∈ "ая": sav = (stress == syllables) and previous letter is a vowel; g = sex for Person else f; → (generic if sav else g, sav).
* else Person → (sex, indecl = sex == f) (Russian feminine names on a consonant don't decline); non-person → (m, false).

morpheme_gender(slot, morph, sex) (test invariant draft.g == morpheme_gender): last phoneme a vowel other than a → generic; male/female slot → sex; last == a → f; else m.

#### 3.5.1 Lexical-collision filter (Russian plugin)
stop_hit(draft): if normalize(display) (lower, ё→е) is a real personal name (animate rows of `ru_words.tsv`: лев, павел, пётр) → none. Else hit if display or any of its 6 declined forms is in `ru_stopwords.tsv` (≈701k ordinary Russian word forms from pymorphy3 2.0.6 / pymorphy3-dicts-ru 2.4.417150 / OpenCorpora 0.92 rev. 417150, excluding proper-noun grammemes Geox Name Orgn Patr Surn Trad; ё written as е; 13.4 MB). Purpose: generated names must not be ordinary words (Луна, Потом, Дурака).
Rust: plugin method is_common_word(&str), backed by an FST (fst crate) built offline (~2–3 MB). Load at runtime, optional. See B6.

### 3.6 Orthography: Russian Cyrillic (parity plugin)

render(tokens), per token x with prev/next:
* x == j and next is a vowel → emit nothing (merged).
* x vowel and prev == j → a→я, e→е, u→ю, o→йо, i→и.
* x ∈ {a, u} and prev == i → a→я, u→ю ("ia" → "ия").
* x == e and (no prev or prev is a vowel) → э.
* else: p п, b б, t т, d д, k к, g г, m м, n н, s с, z з, f ф, v в, h х, l л, r р, sh ш, zh ж, ch ч, ts ц, j й, a а, e е, i и, o о, u у.
* Capitalise first letter.
Invariants: each vowel phoneme gives exactly one vowel letter (syllables(display) == vowel phonemes); never ь or ы; never жы шы чя щя кы гы хы чю щю жя шя жю шю цю ця. syllables(display) = count of аеёиоуыэюя.
[NEW] Latin orthography: phoneme names (sh, zh, ch, ts, j), capitalised. Limits counted in phonemes (see B6).

### 3.7 Earth bank

* pool.pick(u) = rows[min(bisect_right(cum, u × total), len − 1)].
* culture_for(seed, k) = cultures[floor(unit(seed, "earth-culture", k) × len(cultures))].
* person(culture, key, sex) (Python key = "<lang_seed>|<entity key>"):
  1. given = pool[sex].pick(unit("earth", culture, key, "given", sex)); part gender = sex.
  2. fam_row = family.pick(unit("earth", culture, key, "family")); part gender = sex; if f: display = surname_form(display, f, culture).
  3. culture ∈ EAST_ORDER → parts [family, given], FamilyGiven.
  4. Else [given, (patronymic if culture has one: father = male.pick(unit(…, "father")).display; patronymic(father, sex)), family], GivenFamily.
  5. Whole: src = part srcs joined by "" (joined_src) or " "; display = part displays joined by " "; gender = sex; animate; stress None; indecl false.
* family(culture, key) = family.pick(unit("earth", culture, key, "family")), masculine base form.
* culture_of_name(name): words = normalized split. Per active culture, index: display (plus feminine surname form for gendered cultures) → max weight. Culture qualifies if every word is indexed; score = Σ weights; strictly greater wins (ties → earlier in sorted order). Empty → None. Examples: "Ольга Петрова" → ru; "Ким Чонхун" → ko; "Рю Ан" → ko; "Тавриск Келадович" → None; "Нгуен Тхи" ≠ vi.

Russian-specific helpers (Russian plugin; hooked via NamingConvention):
* surname_form(base, sex, culture): only if sex f and culture gendered: ends ов/ев/ёв/ин/ын → +а; ends ский/цкий/ской/цкой/ый/ой → drop 2 + ая; ends ий → drop 2 + (ая if preceding letter ∈ кгхжшчщц else яя); else unchanged. Иванов→Иванова, Пушкин→Пушкина, Достоевский→Достоевская, Толстой→Толстая, Шевченко(uk)→Шевченко, Дарвин(en)→Дарвин.
* patronymic(father, sex): exceptions first — Илья→Ильич/Ильинична, Лука→Лукич/Лукинична, Фома→Фомич/Фоминична, Кузьма→Кузьмич/Кузьминична, Никита→Никитич/Никитична, Иона→Ионович/Ионовна, Лев→Львович/Львовна, Павел→Павлович/Павловна, Пётр→Петрович/Петровна, Георгий→Георгиевич/Георгиевна, Дмитрий→Дмитриевич/Дмитриевна, Яков→Яковлевич/Яковлевна, Михаил→Михайлович/Михайловна, Даниил→Данилович/Даниловна, Гавриил→Гаврилович/Гавриловна. Rule: ends ий and len > 3 → stem = drop 2 + ь, евич/евна (Василий→Васильевич, Юрий→Юрьевич); ends й or ь → drop 1, евич/евна (Сергей→Сергеевич, Николай→Николаевич, Игорь→Игоревич); ends а/я → drop 1, ич/ична; ends ж ч ш щ ц → +евич/евна; ends е и о у ы э ю → +вич/вна; else +ович/овна (Иван→Иванович).

Assembly (`make.Maker`):
* make(lang, kind, key, sex, culture, family): culture given and kind ∈ {Person, Family} → Earth draft with bank key "<lang>|<key>"; otherwise langgen (other kinds use the language even on Earth).
* family override (lineage surname, base form): only Person with culture; lookup in the culture's surname index (any gender form, normalized) must match the base exactly else error; replaces the family part (index 0 for FamilyGiven, last otherwise) with the sex-adjusted form; recompute src/display.
* wife_keeps(culture); family_name(culture, key) = family(culture, key).display; family_of(full, culture) = base surname of first word (EAST_ORDER) or last word, if in the bank, else None.
* Whole draft inflected; each part becomes a sub-record keyed "<key>#<i>", kind = part.k if set else parent kind; whole source = worst of whole and parts.
* Cache: LRU 65 536 entries over all inputs, returning deep copies. Rust: concurrent LRU of Arc<NameRecord> (immutable, no copies).

### 3.8 External / renamed names (guess)

For a string not produced by the generator (agent-given, renamed) with optional sex:
* whitespace normalised; words = split.
* gender: sex known → sex, no alternatives. Unknown: person/family kinds → f if last letter ∈ "ая" else m, alternatives {m, f}; other kinds: "ая" → f; "ео" → n; "ь" → f with alternatives {m, f}; else m.
* Multi-word person → GivenFamily, each word a part with that gender.
* Inflect with the chosen gender and with each alternative; source = Guess if any alternative's forms differ, else the inflector's source. lang = None.
Examples: guess("Анна", f) gen "Анны", Rule; guess("Женя Шульц", None) → Guess (Шульца vs Шульц), 2 parts; guess("Тавриск", street) ins "Тавриском", Rule; guess("Обь", place) → Guess; guess("Рю Ан", f) → six × "Рю Ан".

### 3.9 Name registry (Python api.Names)

Python builds a per-world read-only card index from (1) world-provided cards, (2) settlements/provinces/countries of the political map, (3) contacts; a card whose display equals the current world name is reused, otherwise (renamed) it is re-guessed at read time. Text helpers (render "{s:17|gen}" templates, find form occurrences, check mis-declined capitalised words with MIN_STEM 4 and MAX_TAIL 3) exist only to produce/verify LLM prose → **dropped**. Rust replacement: NameRegistry world component (§4).

### 3.10 Russian declension plugin (decline.py, rules after D. E. Rosenthal)

Cases [nom, gen, dat, acc, ins, loc] (aliases им род дат вин тв предл). Letter classes: VOWELS аеёиоуыэюя; INDECL_END оеёиуюэы; VELAR_HUSH гкхжчшщ; HUSH жчшщ; HUSH_C жчшщц. PERSON_KINDS {person, family}; PLACE_KINDS {place, province, state, street}; hyphen LINKS {на при над под у де ла ди дю фон ван дер ле}; RU cultures {ru, uk, be, bg}. Output capitalisation follows the model (all caps if model all caps and len > 1; capitalised if model is).

decline(draft, kind, culture, num):
1. Has parts → compound.
2. draft.indecl → six × display; pl six × display if Currency; source Data.
3. role = family if kind == family else given; decline_word.
4. pl: dictionary word and kind not a person-kind → dictionary pl; elif Currency → plural_word. If num == pl and pl → f = pl. indecl = all f equal.

decline_word(word, g, anim, stress, culture, kind, role) → (6 forms, source):
1. empty or last char not a letter → six × word, Rule.
2. lower(word) in dictionary → dictionary forms, Data.
3. internal "-" → hyphen rule.
4. ru = culture ∈ RU. If ru and role family and person-kind → ru_surname; elif ru and place-kind → adjective(place = true). If a result: masculine animate with gen ≠ nom → acc = gen; masculine inanimate → acc = nom; return.
5. indecl test: last ∈ INDECL_END → indeclinable unless (ru, place-kind, g == n, last ∈ "ое", len > 2); g == f and last ∉ "аяь" → indecl; last == а after a vowel → indecl (Моруа, Гарсиа, Леа); last == я after a vowel and ending stressed → indecl. Indecl → six × word, Rule.
6. s = word without last letter, prev = second-to-last letter, hit = (stress == syllables) or unknown:
   * а: gen = s + (и if prev ∈ VELAR_HUSH else ы); ins = prev ∈ HUSH_C ? (ой if hit else ей; Guess if unknown) : ой → [w, gen, s+е, s+у, ins, s+е].
   * я: de = s + (и if prev == и else е); ins = s + (ёй if hit else ей), Guess if unknown and prev ≠ и → [w, s+и, de, s+ю, ins, de].
   * е/о (reached only for Russian neuter places): е after HUSH_C → [w, s+а, s+у, w, s+ем, s+е] (Погребище); other е → [w, s+я, s+ю, w, s+ем, s+(и if prev == и else е)] (Подмосковье); о → [w, s+а, s+у, w, s+(ем if prev ∈ HUSH_C else ом), s+е] (Иваново → в Иванове).
   * ь: g f → [w, s+и, s+и, w, s+ью, s+и] (Обь, Оби, Обью); else [w, s+я, s+ю, s+я, s+ем, s+е].
   * й: [w, s+я, s+ю, s+я, s+ем, s+(и if prev == и else е)].
   * consonant: st = fleeting(word) if ru and (place-kind or role family) else word. fleeting: "-ец" (len ≥ 4) → drop 2 + (йц if preceded by vowel, ьц if preceded by л, else ц) (Елец→Ельц-, Бабаец→Бабайц-, Гришанец→Гришанц-); "-ёнок/-енок/-онок" with len > 5 → drop 2 + к (Гавриленок→Гавриленк-). ins = ом if last ∉ HUSH_C or (st ≠ word and place-kind) else ем (Ельцом but Гришанцем). If last ∈ HUSH_C and st == word and syllables > 1: ins = ом if hit else ем, Guess if unknown (Ильичом; monosyllables Шульцем, Бушем). → [w, st+а, st+у, st+а, st+ins, st+е].
   * Finally, unless (anim and g == m): acc = nom.
7. Hyphen: any later segment ∈ LINKS → decline first segment, keep the tail (Ростов-на-Дону); elif role family, ru, person-kind and the first segment has a Russian-surname shape → decline every segment, join, worst source; else decline last segment, keep head.

ru_surname: ends ых/их and len > 3 → indeclinable (Rule); m and ends ов/ев/ёв/ин/ын → [w, w+а, w+у, w+а, w+ым, w+е]; f and ends ова/ева/ёва/ина/ына → s = drop 1: [w, s+ой, s+ой, s+у, s+ой, s+ой]; else adjective.

adjective(w, g, stress, place) (len ≥ 4; end = last 2, k = 3rd from end, s = drop 2):
* m and (end ый, or ends ской/цкой/ский/цкий/ний, or end ой and not place, or end ий with k ∈ гкх and the 4th-from-end not a vowel): soft ий (k ∉ гкх) → [w, s+его, s+ему, w, s+им, s+ем]; else y = им if k ∈ VELAR_HUSH else ым → [w, s+ого, s+ому, w, s+y, s+ом].
* n and end ое/ее: ее → soft set; ое → hard set.
* f and end ая: e = ой, except k ∈ HUSH → ой if hit else ей (Guess if unknown) → [w, s+e, s+e, s+ую, s+e, s+e].
* f and end яя → [w, s+ей, s+ей, s+юю, s+ей, s+ей].
Public adjective(word, g, anim, num) also handles plural ые/ие → [w, s+yх, s+yм, w, s+yми, s+yх]; animate (pl or m) → acc = gen.

plural_word(word, g, anim) (Currency): dictionary pl if any; indeclinable → unchanged; а → nom = s+(и if prev ∈ VELAR_HUSH else ы), gen = zero(s): [nom, gen, s+ам, nom, s+ами, s+ах]; я → gen = s[..−1]+ий if prev == и, s+й if prev vowel, s[..−1]+ей if prev == ь, else s+ь: [s+и, gen, s+ям, s+и, s+ями, s+ях]; ь/й → a = а if prev ∈ HUSH else я; gen = s+(ев if й else ей): [s+и, gen, s+a+м, s+и, s+a+ми, s+a+х]; е/о → [s+а, zero(s), s+ам, s+а, s+ами, s+ах]; consonant → gen = w+(ей if last ∈ HUSH, ев if ц, else ов), nom = w+(и if VELAR_HUSH else ы): [nom, gen, w+ам, nom, w+ами, w+ах]; anim → acc = gen. zero(stem): ends к preceded by a consonant: preceded by й/ь → drop 2 + ек; else insert (е if HUSH_C else о) before к (марок, копеек, ложек); else stem.

Compound: roles = all family for kind family; all given for non-person or < 2 parts; FamilyGiven → [family, given…]; else [given…, family]. FamilyGiven: all parts but the last frozen (Rule) — "Ким Ир Сен" gen "Ким Ир Сена"; "Рю Ан" (f) wholly indeclinable. Part with indecl → frozen, Data. Else decline_word with the part's own gender/anim/stress. Whole forms = parts joined by " " per case; indecl = all parts indecl; source = worst.
Fleeting vowels other than -ец/-ёнок (Павел, Египет) are not derived by rule; such words go in the dictionary.

Data: `ru_words.tsv` (28 rows; header word g anim num f pl; forms "|"-separated; pl "-" if none) — embed in plugin. `decline_cases.tsv` (57 Rosenthal cases with expected forms; columns ru kind g anim culture stress indecl order by f pl note) — port as test fixture. `oracle_except.tsv` (358 rows) — exceptions vs the pymorphy3 oracle, port only with that test.

### 3.11 Inflector contract (language-agnostic)

```rust
pub trait Inflector: Send + Sync {
    fn cases(&self) -> &'static [&'static str];   // ["nom"] for analytic languages
    fn inflect(&self, d: &NameDraft, kind: NameKind, culture: Option<CultureCode>, num: Number) -> InflectedForms; // incl. per-part forms
    fn guess(&self, text: &str, sex: Option<Sex>, kind: NameKind) -> (NameDraft, InflectedForms);
    fn plural_category(&self, n: u64) -> PluralCategory;   // One | Few | Many (+ Zero/Two/Other for other plugins)
}
pub struct NullInflector; // cases ["nom"], forms [display]
```

### 3.12 Numerals and approximate quantity

Russian number words (number_words for 0..10^12+ in all cases and genders; words_number inverse; money_line) → Russian plugin only; full tables are in `numerals.py`, port its tests verbatim if the plugin is built. Russian plural category: 11 ≤ n mod 100 ≤ 14 → many; n mod 10 == 1 → one; 2..4 → few; else many. Noun after a number: one → sg[case]; case nom, or acc unless (anim and n < 5) → gen sg for few, gen pl for many; acc animate few → gen pl; other cases → pl[case]. Animate accusative of the numeral itself: 1 always as genitive (not feminine); 2–4 only when the whole number is < 5.

Language-agnostic mechanics, meant for perception. They are kept as `we_checks::approx`, not in we-names (ARCHITECTURE.md section 4, rule 5):
* round_sig(n) = n if n < 10 else round(n / 10^(d−1)) × 10^(d−1), d = digit count. Python round is half-to-even (25 → 20, 35 → 40, 1450 → 1000, 160 → 200, 37 → 40). Rust: implement half-to-even for parity (see B11).
* ApproxBand(n): 0 → None; 1 → One; 2 → Pair; 3–4 → Few; 5–14 → AboutTen; else About(round_sig(n)), with About(10/100/1000) as the round-number phrases.
* Unit counting: k = max(1, round(n / per_unit)) units (handfuls, packs).
* handful_count(coin_volume_ml, packing = 0.6) = max(1, floor(HANDFUL_ML × packing / coin_volume_ml)); HANDFUL_ML = 100.0 (adult handful about 100–150 ml, reference estimate); random disk packing about 0.6; PACK_NOTES = 100 (a banknote bundle = 100 notes). Belongs to economy/perception; listed because it lived here.

---

## 4. Public API

```rust
pub struct NamesSettings {   // plain data; the plugins and the bank are given to NameService, not set here
    pub enabled: bool,                        // Python names_id "n1" vs None (no names)
    pub reserved_substrings: Vec<String>,
    pub max_syllables: u8,   // 4
    pub max_phonemes: u8,    // 12 (Python MAX_LETTERS), counted in phonemes (B6)
    pub attempts: u16,       // 64
    pub record_cache: u32,   // 65 536 records (3.7); never changes a name
}
pub trait Orthography: Send + Sync {
    fn render(&self, p: &[Phoneme]) -> String;
    fn syllables(&self, s: &str) -> u8;
    fn forbidden_substrings(&self) -> &[String];
    fn is_common_word(&self, _s: &str) -> bool { false }
}
pub struct NameService { /* settings, plugins, bank + caches */ }
impl NameService {
    pub fn new(settings: NamesSettings) -> Result<NameService, NameError>;   // Latin orthography, NullInflector, no bank
    pub fn with_canonical_orthography(self, o: Arc<dyn Orthography>) -> NameService; // default Latin [NEW]; RussianCyrillic for parity; its filters take part in generation (B6)
    pub fn with_display_orthography(self, o: Arc<dyn Orthography>) -> NameService;   // only renders
    pub fn with_inflector(self, i: Arc<dyn Inflector>) -> NameService;       // default NullInflector; Russian optional
    pub fn with_bank(self, b: Arc<RealNameBank>) -> NameService;             // Earth bank; default none
    pub fn generator_hash(&self) -> Result<Hash128, CanonError>;             // [NEW] what it covers: section 5, Snapshot
    pub fn language(&self, id: LanguageId) -> Arc<Language>;
    pub fn proto(&self, fam: FamilyId) -> Arc<ProtoLanguage>;
    pub fn word(&self, lang: LanguageId, kind: NameKind, key: &NameKey, sex: Option<Sex>) -> Result<NameDraft, NameError>;
    pub fn explain(&self, lang: LanguageId, kind: NameKind, key: &NameKey, sex: Option<Sex>) -> Result<(NameDraft, WordTrace), NameError>;
    pub fn make(&self, req: &NameRequest) -> Result<Arc<NameRecord>, NameError>;
    pub fn guess(&self, text: &str, sex: Option<Sex>, kind: NameKind, key: Option<NameKey>) -> NameRecord;
    pub fn cultures(&self) -> &[CultureCode];
    pub fn culture_for(&self, world: WorldSeed, lang_index: u32) -> Option<CultureCode>;
    pub fn culture_of_name(&self, name: &str) -> Option<CultureCode>;
    pub fn convention(&self, c: CultureCode) -> &NamingConvention;
    pub fn family_name(&self, c: CultureCode, key: &str) -> Result<String, NameError>;
    pub fn family_of(&self, full: &str, c: CultureCode) -> Option<String>;
    pub fn form(&self, rec: &NameRecord, case: &str, num: Number) -> Result<String, NameError>;
}
pub struct WordTrace { pub attempt: u16, pub slot: Slot, pub morpheme: Morph, pub morpheme_gender: Gender, pub stems: Vec<Morph>, pub link: Phoneme }
pub struct NameRequest { pub lang: LanguageId, pub kind: NameKind, pub key: NameKey, pub sex: Option<Sex>,
                         pub culture: Option<CultureCode>, pub lineage_surname: Option<String> }
pub enum NameError { UnknownKind, SexRequired, BadSex, LineageWithoutCulture, SurnameNotInBank, Exhausted, UnknownCase, NoPlural, BankMissing }
```

World-state component [NEW, replaces api.Names]:
```rust
pub struct NameRegistry { overrides: BTreeMap<NameKey, NameOverride>, languages: LanguageTree }   // only deviations from derived names, plus the language splits made by history (8.3)
pub struct NameOverride { pub record: NameRecord, pub since: Tick, pub cause: RenameCause }
pub enum RenameCause { AgentGiven { by: AgentId }, PolityDecree { polity: u32 }, Marriage, Adoption, Conquest, Founding }
impl NameRegistry {
    pub fn name_of(&self, svc: &NameService, w: &WorldView, key: &NameKey) -> Arc<NameRecord>; // override or derived
    pub fn rename(&mut self, key: NameKey, text: &str, cause: RenameCause, at: Tick) -> NameEvent;
}
pub enum NameEvent { Assigned { key: NameKey, tick: Tick }, Renamed { key: NameKey, old: String, new: String, cause: RenameCause, tick: Tick } }
```
Person-name resolution (Python world_names.person_record): language = language of the person's settlement's province (card settlement → card home → polity settlement → controlled agent's settlement → first settlement); culture = culture_for(seed, k) only if the planet preset is Earth; sex from card else hash sex. Reading names never mutates state (Python test: fingerprint unchanged by reads; snapshot/restore preserves fingerprint).

---

## 5. Dependencies and cross-cutting needs

* **Core RNG/hash**: unit(tags) bit-exact SHA-256/48-bit; stream(tags) PRNG. No global mutable RNG; every name is a pure function of its inputs.
* **IDs**: WorldSeed u64; ids for persons, settlements, provinces, states, currencies.
* **Society / polity geo**: geo.lang[province] → language index; currency language = language of the capital's province; polity events compare province vs state language (cultural friction) → need LanguageId equality and [NEW] Language::distance.
* **Cosmos / planet**: planet preset Earth enables the Earth bank.
* **Kinship**: father's given name for patronymics [NEW], lineage surname for children, marriage surname rule.
* **Person/body**: sex (Python fallback = hash sex via first_home.person_sex).
* **Time base / event log**: Tick for NameEvent.
* **Snapshot**: overrides + language splits (`LanguageTree`, 8.3: made by history, so not derivable from the seed); derived name records and their parts are never serialized, only the display text of persons and sites (and the copies of a site name in the knowledge ledger, `home.city` and the retold `about.<teller>.home.city`) is kept in the world state (DECISIONS 24). [NEW] The snapshot stores `generator_hash`, which covers what decides which names exist: the generator and RNG versions, the meaning table, the canonical orthography (its id and forbidden substrings; a common-word list, `is_common_word`, only through the id, so a changed list needs a new id), the real-name bank data if a bank is used, and the settings that decide output (`enabled`, `reserved_substrings`, `max_syllables`, `max_phonemes`, `attempts`). Any changed byte of the data used must change it (Python test_6; tests/tools excluded). The settings, the orthography and the bank are not stored themselves. Not hashed: `record_cache` (a cache size never changes a name), the display orthography (it only renders) and the inflector (it only adds case forms to a name already made).

---

## 6. Invariants and test cases to port

Determinism / purity
* Same input → same draft regardless of call order or cache clears; mutating a returned record does not affect later results.
* Reading names never mutates world state.

Languages (50 languages: worlds {42, 7, 100, 5, 2026} × k 0..9)
* language("42-L3").family == 0, "42-L4" → 1; parse "42-L13" → (42, 13).
* Same family ⇒ identical proto roots and proto-morphemes; different family or world ⇒ different.
* templates 2..=4; changes 3..=6; stress ∈ rules; morpheme slots = all 13 with PICK counts; roots for all meanings; all phoneme weights > 0.
* Sound changes keep length, C/V class, final vowel.
* No language keeps a rough morpheme; (e,b,a) is rough; family with such proto-morpheme still produces provinces.
* link_options: first is link_cons, unique, no j, all consonants.

Words (every kind × 20 keys × 50 languages; keys cycle s:/river:/mountain:)
* display capitalised, rest lower-case, Russian letters only, no ь/ы, none of the forbidden pairs; src matches [a-z]+; 1 ≤ syllables ≤ 4; len ≤ 12; 1 ≤ stress ≤ syllables; animate ⇔ person/family; vowel letters == vowel phonemes.
* gender == morpheme_gender; person gender == sex; last ∈ INDECL_END ⇒ indecl; last ∈ "ая" ⇒ declinable and (non-person ⇒ f); consonant-final ⇒ indecl == (g == f) and non-person ⇒ m.
* Variety: > 25 distinct female names of 40 keys per language; > 25 distinct cities of 40; some city has a meaning.
* Taking a substring of the unconstrained result as forbidden makes regeneration avoid it with a later attempt index; deterministic.
* Person without sex / bad sex / unknown kind → errors; Place ignores sex.
* Every world language yields every kind for 200 keys without exhaustion. Regression: language "201236277154787-L14" has state morpheme (u,k); some of 50 states must use a non-default link (avoids "-сук").
* No generated name or any of its 6 forms is a common Russian word over 10 000 names (except real names such as Лев).
* stop_hit: Потом → "потом"; Луна → "луна"; Дурака → "дурака"; Асан (place) → "асана" (via genitive); Лев animate → none; Кунук → none.

Python sample outputs (orientation only; Rust conlang RNG will differ): language 42-L3 — consonants l b n s p f k t m g z h; vowels a i u o; codas t m; templates CV VC CVC; link o/l; stress Final; changes [palat_k, vshift i>e, palat_t, palat_s, nasal, spirant b>v]; person:1 (m) "Лулат"; person:2 (f) "Отовола"; s:17 "Фашилам" (east); river:3 "Зоти" (indecl f); country:1 "Лотоламем"; currency:1 "Хамсетом" (pl gen "Хамсетомов").

Earth bank (reproducible bit-exact since unit() is ported exactly)
* Files: be bg de en es hu ja ko ru uk vi zh; exact columns; rows unique by (kind, sex, display); counts ≤ CAPS; weights descending; no weight > 5% of pool; header begins "# source: Wikidata"; excluded = {vi}; de/es/hu contain no English forms (Джон, Смит, Саймон, Пол); de Paul→Пауль, Simon→Зимон; hu family Simon→Шимон; ko 임→Им, 송→Сон, 류→Рю (Kontsevich), never Лим/Сонг/Вань.
* cultures() = 11 sorted codes; culture_for(42, 0..60) deterministic, ≥ 6 distinct, never vi; Python culture_for(42, 0..8) = es hu ru en zh ja ru de.
* person shape: ru/be → 3 parts, middle ends ич or на; East → 2 parts family-given; others 2 parts; part gender = sex. Python: person("ru", "42-L0|person:5", f) = "Галина Игнатьевна Попова"; person("ko", same key, m) = "Юн Конхи" (src 윤건희).
* Female surnames in gendered cultures = surname_form(family(key)).
* Patronymics: Иван→Иванович/Ивановна, Сергей→Сергеевич, Николай→Николаевич, Василий→Васильевич, Юрий→Юрьевич, Игорь→Игоревич, Илья→Ильич/Ильинична, Лев→Львович, Пётр→Петрович, Фома→Фомич/Фоминична, + all 15 exception rows.

Assembly (fakes in test_api)
* Plural only for currency (gen pl "Доров" for "Дор"); Earth culture applies only to person/family; part keys "person:7#0"; part kinds from part.k; record JSON-serializable.

Russian plugin
* All 57 rows of decline_cases.tsv (forms, pl, source).
* "Ким Ир Сен" (ko) part gens [Ким, Ир, Сена]; Тавриск → Тавриск Тавриска Тавриску Тавриск Тавриском Тавриске; "книжная полка" ins "книжной полкой" (Data), gen pl "книжных полок"; Дарвин family: en/None ins "Дарвином", ru "Дарвиным".
* Synthetic 10 000-name property test (check_forms): 6 non-empty forms, f[0] = word, indecl ⇒ equal, common prefix ≥ len − 2, no new forbidden pairs, capitalisation kept, declension type consistent with gender/ending.
* Numerals: 1001001 → "миллион одна тысяча один"; 123 ins → "ста двадцатью тремя"; 1999 gen → "тысячи девятисот девяноста девяти"; 21000 acc → "двадцать одну тысячу"; 2 acc anim → "двух"; 22 acc anim → "двадцать два"; 21 acc anim → "двадцать одного"; money 21 → "двадцать один рубль", 2 dat → "двум рублям"; plural classes for 1,2,5,11,12,21,22,111,0 = one few many many many one few many many; approx 37 → "около сорока", 7 → "с десяток рублей", 2 → "пара рублей", 60 with handful 20 → "три горсти"; handful_count(1.0) ∈ {59, 60}.

---

## 7. Known bugs / issues in the Python version

* **B1 — part records disagree with whole-name forms.** make._build inflects each part separately with kind = part.k or the parent kind; a person surname part then gets role "given": "Попова" → gen "Поповы", dat "Попове" while the whole name correctly reads "Галины Игнатьевны Поповой". In family-given names the frozen first part ("Юн") is declined in its own part record ("Юна") while the whole keeps it fixed. Rust: the inflector returns per-part forms from the compound pass (Python _compound already computes them; make discards them) and part records reuse them.
* **B2 — female surname src.** The part src stays the masculine bank spelling ("Попов") while display is "Попова"; whole src "Галина Игнатьевна Попов". Rust: store base lexeme (src, base display) separately from the gendered surface form.
* **B3 — patronymic from a random father.** Earth persons get a patronymic from a hashed random male name unrelated to the real father; uk and bg (which use patronymics) are excluded. Rust: derive from the real father when the kin graph knows him; hash fallback only for unmodelled fathers; conventions per culture as data.
* **B4 — dead branch** in proto template filtering (stops and liquids always present). Keep as a guard or remove explicitly.
* **B5 — wasted retries.** The outer link loop re-tests identical words when no vowel-vowel junction exists: up to 64 × (#consonants) identical rejects before failing. Rust: skip (attempt, link) when the join has no V+V junction and link is not the first.
* **B6 — world content depends on display language.** Acceptance uses Russian rendering length (12 letters), Russian profanity, a 13 MB Russian word list and Russian declension, so switching display language would change which names exist. Rust: the world name is the phoneme sequence; core limits are phonemic. Choose a canonical orthography at world creation (part of world config/seed, recorded in snapshot) whose filters participate in generation; other orthographies only render.
* **B7 — two inconsistent "worst source" orders.** make._worse: data < rule < guess; decline._worst: guess, then data, then rule. Rust: one ordering Data < Rule < Guess.
* **B8 — rename loses language and history.** Renamed entities are re-guessed (lang None) on every read. Rust: explicit Renamed event + override record.
* **B9 — CPython RNG dependence.** Conlang outputs depend on CPython random internals; accept divergence (3.1).
* **B10 — tests coupled to book canon and networkx.** banned.tsv must equal the book's canon list; test_langgen and test_earth import society (networkx) just for that and fail to import without networkx (observed here: import errors; test_api + test_numerals pass, 26 tests). Rust: no canon; reserved substrings are config.
* **B11 — approx rounding uses banker's rounding** (25 → 20, 250 → 200). Deterministic but probably unintended; pick half-to-even for parity or half-up and update tests — decide once.
* **B12 — ties in culture_of_name** silently resolved by sorted order. Document.
* **B13 — global cache shared across worlds** (lru_cache on module functions) with deep copies on every call; harmless but slow. Rust: per-service Arc caches.

---

## 8. Improvements for the Rust design

1. **Split core and presentation.** Core = phonemes, morpheme structure, meanings, gender/noun class, animacy, stress, order. Presentation = Orthography + Inflector plugins. Russian behind cargo feature lang-ru; Latin + NullInflector default.
2. **Feature-based phonemes** [NEW]: Phoneme { place, manner, voice, height, backness }; sound changes become feature rules (e.g. voiceless stop → voiced between vowels) with the 10 Python kinds as presets; enables lenition, vowel harmony, final-consonant loss without code changes.
3. **Languages evolve in history** [NEW]: instead of fixed slots k with family k/4, a language tree tied to polity history. When a polity splits or a distant colony is founded, spawn a daughter = parent + 1–2 sound changes per century of separation (stream ("lang-split", parent, tick)). Language::distance(a, b) = tree distance + count of non-shared changes; used by society (friction) and perception (mutual intelligibility: an agent understands speech in languages within distance d, partially beyond).
4. **Contact and loanwords** [NEW]: settlements on a language border take a root from the neighbouring language with probability ∝ contact intensity.
5. **Naming conventions as data** [NEW]: per culture/language: part order, patronymic/matronymic from the real parent, surname inheritance (patrilineal / matrilineal / house / none), marriage rule (keep / take / double), given-name reuse (child named after a grandparent with probability p), earned epithets (a meaning id such as brave/wise attached when renown in a trait crosses a threshold). Procedural-language persons in Python are single words; add family names from the Family slot inherited through the kin graph. The house of the house rule is the head at the root of the household (DECISIONS 24). A patronymic whose stem ends in a consonant and whose morpheme begins with a vowel has one direct form; when that is forbidden, the link vowel and a linking consonant part them. A patronymic or an epithet that the convention calls for but the language cannot compose (every linking consonant gives a forbidden text) is an error (`NameError::Exhausted`), never a name without that part. A parent name without phonemes (a bank or outside name) gives no patronymic.
6. **Uniqueness within scope** [NEW]: no two settlements in a province, no two living siblings, share a name; on collision advance the attempt counter deterministically in entity-id order.
7. **Meanings as ids**, glosses localised by plugins. Geography-aware toponyms [NEW]: coastal cities weight sea/salt/fish, mountain towns stone/high/eagle, using terrain tags of the location instead of uniform choice.
8. **NameRegistry world component** with events instead of rescanning the world; agents' knowledge stores NameKey, not strings (version 1 does not do this yet: the `home.city` fact and its retold form `about.<teller>.home.city` in the knowledge ledger hold the display text, DECISIONS 24).
9. **Immutable caches**: Arc<Language>, Arc<NameRecord> in a concurrent LRU.
10. **Data-pack integrity**: generator_hash over the data actually used, stored in snapshot; mismatch on load → error.
11. **Earth bank validation tool** at build time (CAPS, MAX_SHARE, exclusion rule, transcription reference) instead of unit tests reading CSVs.
12. **Approximate-quantity perception** [NEW location]: approx_band + round_sig as an agent's glance estimate in the perception subsystem, built on the one implementation in `we_checks::approx` (3.12) and not on a second copy (perception does not call it yet: requests/we-names.md, open item for 8.12); later noise may scale with attention or skill.

---

## Dropped

* api.Names render/find/check — template substitution and regex scanning of prose for name forms and mis-declined names; exists only to write/verify LLM-generated Russian text.
* banned.tsv — copy of a book canon forbidden-name list; replaced by generic config.
* numerals.py Russian wording (number_words, words_number, money_line, approx_words strings) — prose; only as optional Russian plugin; the inflector keeps the plural category, and the approx bands live in `we_checks::approx` (3.12).
* ru_stopwords builder (sim/tools/names_build_stopwords.py) and pymorphy3 oracle tests — offline Russian-lexicon tooling; the plugin may ship a prebuilt FST.
* sim/tools/names_probe.py and its tests — CLI pretty-printer for humans.
* Heroine/first-life home naming (street:home, workplace:home, "heroine culture" justification for keeping ko) — book-specific; keys become generic Street/Workplace keys.
* NAMES_ID = "n1" / maker() handshake and the "golden" no-names mode — replaced by NamesSettings.enabled.
