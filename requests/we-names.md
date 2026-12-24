# Requests from we-names

## 1. Approximate quantities need a home perception can reach

s05 3.12 keeps `round_sig` / `ApproxBand` / `handful_count` in the language-agnostic core "for perception".
They are implemented in `we_names::approx`, but `we-perception` (layer 2) depends only on contracts and checks
(ARCHITECTURE.md section 4), so it cannot call them. Options: add the edge `we-perception -> we-names`
(architecture change), or move the module to `we-checks`. The module is self-contained (no names types) and
can be copied as is.

## 2. WorldState.names

`NameRegistry` (we-names) holds both the name overrides and the `LanguageTree` of history-made language
splits (s05 8.3). Both are needed to resolve names in split languages, so `WorldState.names` alone is
enough; no extra field is needed. Name reads go through `NameRegistry::name_of(&NameService, &NameRequest)`.
`NameService` is not state: build it once per world from `NamesSettings` and keep it in the oracles bundle;
store `NameService::generator_hash()` in the snapshot (s05 8.10).

## 3. Spec erratum (s05 2.5)

The meaning list has 64 rows, not 65 (the Python file has 65 lines including the header).

## 4. Owner decision 7 applied

No Russian orthography/declension plugin and no Earth name data are built. The real-name bank mechanism is
generic (`RealNameBank::from_pack`; culture rules such as feminine surname forms and patronymics are data in
the pack). The `lang-ru` feature is not declared.

## 5. Workspace warning (not ours)

`cargo` warns "unused workspace dependency libm" (see requests/we-core.md item 1).

## 6. Pass 2: feature rules (FYI for we-society / we-history callers; no action needed)

- New `we_names::rule` module: `FeatureRule` (data-driven sound changes in a string notation, e.g.
  `"C > 0 / V _ #"`, `"V > harmony(back,round) !final"`); serialized as its notation string.
- `NameRegistry::split_language_with(parent, at, centuries, rules)` and `LanguageTree::split_with` let
  history attach rules to a split. `LanguageSplit` and `SplitNode` gained an optional `rules` field
  (omitted when empty, so old JSON still loads). `SplitNode` is no longer `Copy`.
- Splits now also draw one rule preset with p = 0.3 (own sub-stream), so split-language names changed:
  `GENERATOR_VERSION` is now 2. Base-language names are unchanged (the golden sample still passes).
- New error variant `NameError::BadRule`.

## 7. Pass 3: review fixes (FYI; no action needed)

- `NameRegistry` keys every entry point by `NameKey::normalized()` (a directly built `Raw("country:1")` is
  `State(1)`), and `assign` re-keys part records (`NameRecord::rekey`).
- Bank draws take the uniqueness variant (`<lang>|<key>|v<n>` for n > 0); `person_name` on bank cultures
  follows the father's line / house / mother's line and the marriage rule (`wife_keeps_surname`).
- New `NameService::person_names_unique` (s05 8.6 sibling uniqueness); a non-zero variant skips namesakes.
- `NamingConvention.feminine_surname_src` (optional) fixes B2 for native spellings in another script.
- Records validate plugin forms (invalid ones are frozen with source Guess); whole source = worst of parts.
- `GENERATOR_VERSION` is now 3 (bank feminine src changed). Procedural names are unchanged.

## Integration round 1 status (2026-12-20)

- RESOLVED: item 5 - the workspace warning is gone.
- OPEN: items 1-2 (a home for approximate quantities, `WorldState.names` use) - not implemented. we-sim now holds a `NameService` in `WorldOracles.names` and names newborns and generated residents with their sex.

## Integration round 2 status (2026-12-20)

- RESOLVED: we-society now asks for sexed person names (`NameRequest::person` with the known person's sex) and has `names_sex` / `contract_sex` helpers.
- OPEN: items 1-2; the 64-row meaning list question stays for DECISIONS.

## Integration round 3 status (2026-12-20)

- No item of this file was resolved in round 3; the OPEN items of round 2 stand.

## Owner decision (2026-12-20)
- RESOLVED by DECISIONS.md item 17.

## Integration 2, fixer attempt 1 status (2026-12-20)

- OPEN: item 1. Moving `approx` to we-checks needs edits in we-checks, we-perception and ARCHITECTURE.md section 4 / DECISIONS (a new we-names -> we-checks edge if the re-export at we-names lib.rs:40 is kept). we-names alone cannot fix it.
- OPEN: item 2 (s05 8.10). `NameService::generator_hash()` (service.rs:317) exists and is tested (tests/names.rs:568), but we-world does not store it in Snapshot/SnapshotRef or check it in `Engine::open`. The fix is in we-world (a new field, a SNAPSHOT_FORMAT bump, a stated re-bless).
- OPEN: spec s05 section 1 (line 14) still says "65-entry meaning list". Section 2.5 and DECISIONS 17 say 64, and data/meanings.tsv has 64 rows. The fix is a one-word edit to the spec, which this crate does not own.

## Integration v3, coordinator round 1 status (2026-12-21, chunk r1-names)

- RESOLVED: item 1. `approx` moved to `we_checks::approx`; the we-names module and its re-export are
  deleted (we-names never used them), so no `we-names -> we-checks` edge is added (ARCHITECTURE.md 4,
  rule 5 example). we-perception reaches it over its existing `checks` edge (tests/approx.rs).
- RESOLVED: item 2 (s05 8.10). The we-world snapshot stores `names_generator`
  (`NameService::generator_hash()`), `SNAPSHOT_FORMAT` is 4, and `Engine::open` refuses a save of
  another generator with `LoadError::NamesGenerator { save, engine }`; rollback refuses such a save
  point too. The format bump moves the we-world fingerprint goldens; they are not re-blessed here.
  `generator_hash()` returns `Result<Hash128, CanonError>`: facts without a canonical form are an
  error, no longer a hash of the error text. A save of another snapshot format is
  `LoadError::VersionMismatch` (exit 3 of the CLI, like `NamesGenerator`).
  - Why a refusal: the state stores the generated display names already given to persons and sites
    (`PersonCore.name`, `SiteState.name`) as text (DECISIONS 24). The names of people born or materialised later, and
    the name parts taken from parents and spouses, come from the generator, so another generator would
    give names that do not fit the stored ones.
  - CLI: every command that opens the world exits 3 with the error code `names_generator`.
    `we verify --replay` exits 3 too and lists the problem `names_generator`; `we verify` without
    `--replay` does not compute the hash and does not report it.
  - Golden keys expected to move (derived from the code; no test was run). The reason is the same for
    each: SNAPSHOT_FORMAT 3 -> 4 and the new snapshot field names_generator (s05 8.10); no world state
    changes.
    - `crates/we-world/tests/golden/genesis.json`: `genesis`, `after_30h`.
    - `crates/we-world/tests/golden/scenes.json`: `controlled_seed9`, `fight_seed5`.
    - `crates/we-world/tests/golden/matrix.json`:
      `bare_s3_p40.genesis`, `bare_s3_p40.d1`, `bare_s3_p40.d30`, `bare_s3_p40.y1`;
      `planet_s1_p8.genesis`, `planet_s1_p8.d1`, `planet_s1_p8.d30`, `planet_s1_p8.y1`,
      `planet_s1_p8.y1000`;
      `planet_s2_p8.genesis`, `planet_s2_p8.d1`, `planet_s2_p8.d30`, `planet_s2_p8.y1`,
      `planet_s2_p8.y1000`.
  - These keys must NOT move: `persons`, `seed`, `subdiv` and `year` of genesis.json, and
    `fight_scene_events` of scenes.json. If one does, the world itself changed and the reason above
    does not cover it.
  - Nothing was blessed: the golden files and BLESS_LOG.md are unchanged, so the three golden tests fail
    until a bless with this reason.
- RESOLVED: REQ-NAMES-DEC17. Spec s05 section 1 now says "64-entry meaning list, DECISIONS 17", and the
  data table of ARCHITECTURE.md (10.1) says "lexicon of 64 meanings (DECISIONS.md 17)". The we-names test
  `table_shape` (src/meaning.rs) asserts 64 rows.
