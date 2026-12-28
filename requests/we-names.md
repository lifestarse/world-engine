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
- OPEN: item 2 (s05 8.10). `NameService::generator_hash()` (service.rs:317) exists and is tested (we-names/tests/names/registry_hash_and_rules.rs:103), but we-world does not store it in Snapshot/SnapshotRef or check it in `Engine::open`. The fix is in we-world (a new field, a SNAPSHOT_FORMAT bump, a stated re-bless).
- OPEN: spec s05 section 1 (line 14) still says "65-entry meaning list". Section 2.5 and DECISIONS 17 say 64, and data/meanings.tsv has 64 rows. The fix is a one-word edit to the spec, which this crate does not own.

## Integration v3, coordinator round 1 status (2026-12-21, chunk r1-names)

- RESOLVED (merge 8f1916c): REQ-NAMES-1-2, item 1. `approx` moved to `we_checks::approx`; the we-names module and its re-export are
  deleted (we-names never used them), so no `we-names -> we-checks` edge is added (ARCHITECTURE.md 4,
  rule 5 example). we-perception can reach it over its existing `checks` edge. This closes the move only:
  `crates/we-perception/tests/approx.rs` calls `we_checks::approx` directly and exercises no perception code.
- OPEN: s05 8.12 (`approx_band` + `round_sig` in perception as an agent's glance estimate) has no consumer.
  No code outside `crates/we-checks/src/approx.rs` and that test calls the module, so no observer in a running
  world gets "about 40" or "a handful". The contract types carry no quantity: `Source` and `Percept`
  (`crates/we-contracts/src/perception.rs`) have no count field.
  - Needed: an optional count on `Source` (we-contracts), filled by we-world for counted things; an optional
    glance estimate on `Percept`, set by we-perception from `approx_band` when the source is seen well enough.
    `we-contracts` and `we-checks` are both layer 1, so `Percept` cannot name `we_checks::approx::ApproxBand`
    (ARCHITECTURE.md 4, rule 2): the contract needs its own vocabulary type, which we-perception fills.
  - Done when: a test through the perception entry point (not through `we_checks`) shows an observer who sees
    37 coins getting `About(40)` and never the exact 37.
  - Owner: we-perception, with we-contracts and we-world (also to be listed in requests/we-perception.md).
- RESOLVED (merge 8f1916c): REQ-NAMES-1-2, item 2, the generator hash only (s05 8.10); the use of `WorldState.names` is the next OPEN
  item. The we-world snapshot stores `names_generator`
  (`NameService::generator_hash()`), `SNAPSHOT_FORMAT` was raised to 4, and `Engine::open` refuses a save of
  another generator with `LoadError::NamesGenerator { save, engine }`; rollback refuses such a save
  point too. The format bump moves the we-world fingerprint goldens; they are re-blessed (see below).
  `generator_hash()` returns `Result<Hash128, CanonError>`: facts without a canonical form are an
  error, no longer a hash of the error text. A save of another snapshot format is
  `LoadError::VersionMismatch` (exit 3 of the CLI, like `NamesGenerator`).
  - Why a refusal: the state stores the generated display names already given to persons and sites
    (`PersonCore.name`, `SiteState.name`, and the copies of the latter in the knowledge ledger: the
    `home.city` facts and the retold `about.<teller>.home.city` facts) as text (DECISIONS 24).
    The names of people born or materialised later, with the parts taken from recorded parents and from the
    spouse, come from the generator, so another generator would
    give names that do not fit the stored ones. Some do not fit even under the same generator: see the
    OPEN item "kin names from the stored names" below.
  - One service per world: `genesis::Derived.names` is shared by `SocietyEngine::new(tech, names)` and
    `WorldOracles.names`, so the hash covers the names of the political map and of the genesis home too. The
    names on `PolityWorld` cards (`we_society::polity::make_name`) are outside the hash and are not in the
    save; moving them to the shared service is OPEN in requests/we-society.md.
  - A person the generator cannot name is the gap `sim.names.person` (`we_sim::vital::NAME_GAP`), at
    genesis, when materialised and at birth; before, the person stayed unnamed without a trace.
  - CLI: every command that opens the world exits 3 with the error code `names_generator`.
    `we verify`, with and without `--replay`, exits 3 too and lists the problem `names_generator` (it
    compares the snapshot with `we_world::engine::names_generator()`).
  - Golden keys that moved. The reason is the same for
    each: SNAPSHOT_FORMAT 3 -> 4 and the new snapshot field names_generator (s05 8.10), whose value also
    contains GENERATOR_VERSION (now 4). In most worlds no world state changes. Six cases change person names
    too, which is a second reason for the same keys. Of the golden worlds only that of `fight_seed5` is concerned (case 1).
    1. A world whose settlement language draws `SurnameRule::House`: one house name per household.
    2. A person whose patronymic or matronymic cannot be composed from the parent's given name: unnamed with a
       gap; before, named without it.
    3. A person married under a `Take` language whose own line's surname cannot be composed: named; before,
       unnamed.
    4. A person with a sibling who cannot be named: named; before, unnamed.
    5. A person whose name uses a word of a relative that cannot be composed: unnamed with a gap; before, named
       without that word. The word is the spouse's family name under `Take` or `Double` (before: the own
       surname only), the given name of the parent in a patronymic or matronymic (before: no such part), or the
       given name of the grandparent drawn as namesake (before: another grandparent's name or a new word). Test:
       `a_relative_who_cannot_be_named_matters_only_where_the_name_uses_him`.
    6. A person whose name uses a word of a relative that composes, while another word of that relative's name
       does not (a matronymic from a mother whose own surname cannot be composed; under `Take` or `Double` the
       surname of a spouse whose given name cannot be composed): the name now has the relative's word;
       before, one failed word dropped the relative entirely. In the same way a grandparent who cannot be named
       now counts in the namesake draw, so the draw can give another result.
    In each case the given name of a sibling with a larger id can change too, because given names are kept apart
    in id order (s05 8.6). Where the namesake draw of case 6 gives a person another given name, the patronymic or
    matronymic of the children and the given name of a grandchild named after that person follow it. The keys:
    - `crates/we-world/tests/golden/genesis.json`: `genesis`, `after_30h`.
    - `crates/we-world/tests/golden/scenes.json`: `controlled_seed9`, `fight_seed5`.
    - `crates/we-world/tests/golden/matrix.json`:
      `bare_s3_p40.genesis`, `bare_s3_p40.d1`, `bare_s3_p40.d30`, `bare_s3_p40.y1`;
      `planet_s1_p8.genesis`, `planet_s1_p8.d1`, `planet_s1_p8.d30`, `planet_s1_p8.y1`,
      `planet_s1_p8.y1000`;
      `planet_s2_p8.genesis`, `planet_s2_p8.d1`, `planet_s2_p8.d30`, `planet_s2_p8.y1`,
      `planet_s2_p8.y1000`.
  - These keys must NOT move: `persons` (the number of people, not their names), `seed`, `subdiv` and
    `year` of genesis.json, and `fight_scene_events` of scenes.json. If one does, more than person names
    changed in the world, and the reasons above do not cover it.
  - Blessed through `check_golden`, one reason per key in BLESS_LOG.md. Checked first: without the format bump and
    the new field every key gives its old value again, except `fight_seed5`, where the partner and the child of
    household `genesis.hh.0` now have the house name of the head (case 1); with the old own-name key that value
    comes back too. The keys that must not move did not.
- RESOLVED: `SurnameRule::House` gets a real house key (`we_sim::vital::house_of`: the head at the root of the
  household, DECISIONS 24); before, everybody had a family name of their own. Test:
  `a_household_shares_its_house_name`. `vital::name_request` also generates only the relatives' words that the
  convention uses, so a relative who cannot be named fails only the names that need him. Test:
  `a_relative_who_cannot_be_named_matters_only_where_the_name_uses_him`. The same holds for siblings:
  `vital::name_record` leaves a sibling who cannot be named out of the uniqueness group (s05 8.6), and a sibling
  whose married name alone fails still holds the given name from before the marriage. Tests:
  `a_sibling_who_cannot_be_named_does_not_unname_the_others`,
  `a_sister_without_a_married_name_still_holds_her_given_name`. The choice of the grandparent is tested by
  `a_namesake_has_the_given_name_of_the_grandparent_drawn`.
- CHANGED: `NameService::person_name` returns `NameError::Exhausted` (kind `patronymic` or `epithet`) when that
  part cannot be composed; before, the name came back without it. `GENERATOR_VERSION` is 4 for this reason;
  every name that still composes is unchanged. Tests: `a_patronymic_that_cannot_be_composed_is_an_error`,
  `an_epithet_that_cannot_be_composed_is_an_error` (src/service.rs).
- CHANGED: `person_name` generates the own line's surname only where the name uses it (not for a married person
  under `MarriageRule::Take`), so a birth surname that cannot be composed fails only the names that contain it.
  Test: `a_birth_surname_that_cannot_be_composed_fails_only_the_names_that_use_it` (src/service.rs).
- OPEN: the people of the entry above stay unnamed (gap `sim.names.person`). Needed: try the spare patronymic
  morphemes of the language before giving the error. Done when: a test shows a person named with a second
  morpheme where the first gives only forbidden texts. This changes generated names, so it needs another
  `GENERATOR_VERSION` bump. Owner: we-names.
- OPEN: with `MarriageRule::Take` in a procedural language both spouses take each other's surname:
  `vital::name_request` sets `spouse_family` for both and `NameService::person_name` ignores the sex (the bank
  path is wife-only). Needed: a rule for who takes whose name, in the convention. Done when: a test shows a
  couple with one surname in a `Take` language. Owner: we-names with we-sim.
- OPEN: item 2, the use of `WorldState.names`. The registry is part of the state but nothing outside we-names
  writes it or reads a name through it: `assign`, `rename`, `revert`, `split_language`,
  `split_language_with`, `name_of` and `display_of` are called only by the we-names tests and by each other.
  The only use in the engine is `st.names.languages()` in `we_sim::vital` (`name_request`, `name_record`),
  which passes a language tree that is always empty. Person and site names are read from the text in
  `PersonCore.name` and `SiteState.name`, so an override written to the registry would show nowhere.
  - Needed: (a) one rename path that writes the override and, in the same step, every stored copy of the text
    (`PersonCore.name`, `SiteState.name`, `home.city` and the retold `about.<teller>.home.city`:
    DECISIONS 24), and emits the `NameEvent`;
    (b) `name_request` / `name_record` ask the registry for an override before they derive a name; (c) a
    secession in we-society (`PKind::Secession`, polity.rs; today it makes no new language) leads to a
    `split_language` call (s05 8.3), and a site can record the daughter language
    (`SiteState.name_lang` is an index of a base language only).
  - Done when: a we-world test renames a person and a site through that path, and both the observation and a
    reopened snapshot show the new names; a we-sim test shows that a child of a renamed parent takes the name
    parts from the override, and that a person born at a site of a split language is named in the daughter
    language.
  - Owner: we-sim and we-world, with we-names, and we-society for the splits.
- OPEN: kin names from the stored names (DECISIONS 24, known limit). `we_sim::vital::name_request` /
  `name_record` re-derive a relative's name and never read `PersonCore.name`, so a newborn's patronymic or
  matronymic, family name or namesake can differ from the name shown for the relative, with the same generator.
  - Cases: (a) genesis kin keep the one-word name of we-society (`SocietyEngine::person_name`: language seed
    `planet.seed ^ seed`, society person id, no kin; we-world genesis.rs `populate` stores `k.name`);
    (b) a head named by `GenesisSpec.name`; (c) a relative whose given name was moved by sibling uniqueness
    (s05 8.6) or by a namesake seen at full `NAME_DEPTH`; (d) a relative named in another settlement's
    language who then moved; (e) genesis kin and roster residents, who have no recorded parents:
    `Roster::draw` and the genesis kin loop of `populate` (we-world genesis.rs) never set `PersonInit.mother`
    or `father`, so a roster child gets a family name of his own line, no patronymic and no sibling
    uniqueness; also, when the head died before the household was materialised, its members have no head and
    share no house name. Sibling uniqueness has the same fault: a newborn is compared with the re-derived
    names of the siblings, not with the stored ones. (f) Names are resolved in id order and person ids are
    hashes, not birth order, so a newborn with a smaller id than a living elder sibling is not compared with him
    at all and can get his stored given name.
  - Needed: leave `init.name` unset for generated genesis kin, so that `name_people` names them through
    `vital::person_name`; register a spec name as a `NameRegistry` override that `name_request` reads for
    parents and spouse; take a relative's name parts from the record that was given, not from a shallower new
    derivation. For (e): set the parents of a child from the head and the partner by sex, and for an elder set
    the head's mother or father.
  - Done when: a test shows that a roster child has the head's Family part in a patrilineal language; and a
    test shows that a newborn of a genesis husband, in a patrilineal language with patronymics,
    has the family name and the patronymic base found in the father's stored name, and the same for a parent
    named in the spec; and a we-sim test shows that a newborn with a smaller id than a named living sibling gets a
    different given name. This changes generated names, and for (e) heredity too (`make_profile`), so world-state
    goldens move for that reason.
  - Owner: we-world and we-sim, with we-names.
- OPEN: `SocietyEngine::name` / `person_name` (we-society engine.rs) replace a `NameError` by a placeholder
  ("N" + id, "Street n") without a gap. Persons are renamed or reported by `genesis::name_people`; a
  settlement, a province, a country and the home street (`HomeSetup.address`) keep the placeholder unreported.
  The done-when test is in the matching item of requests/we-society.md. Owner: we-society with we-world.
- RESOLVED (merge 8f1916c): REQ-NAMES-DEC17. Spec s05 section 1 now says "64-entry meaning list, DECISIONS 17", and the
  data table of ARCHITECTURE.md (10.1) says "lexicon of 64 meanings (DECISIONS.md 17)". The we-names test
  `table_shape` (src/meaning.rs) asserts 64 rows.
