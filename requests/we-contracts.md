# Requests from we-contracts

## 1. we-core: let ActorId be a canonical map key (KEY_MARKER)

`we_core::id::ActorId` is an enum with data (`{"person":N}`) and does not opt in to
`canon::KEY_MARKER`, so `canon::to_canon_string` rejects any `BTreeMap<ActorId, _>`
("map key must be a string, integer, bool, unit variant, id or a KEY_MARKER type").
SiteId already opts in (id.rs ~224). Please do the same for ActorId (text form = canonical JSON of the
value; Deserialize reads both forms).

Workaround in we-contracts: `we_contracts::validate::pairs` / `opt_pairs` serde adapters write such maps
as sorted `[[key, value], ...]` lists (used by FightState, FightArena, RearInfo, ActFacts.entities,
Moment.seen_outcomes). If ActorId opts in, the adapters can be dropped (wire format change).

## 2. Workspace: unused dependency warning

Root Cargo.toml declares `libm` as a workspace dependency that no crate uses yet (cargo warns on every
build). Not a we-contracts problem; noted for the owner of the root manifest.

## 3. we-contracts dropped smallvec and indexmap

The crate's Cargo.toml no longer lists `smallvec` and `indexmap` (unused; cargo warned). No workspace
change needed.

## 4. Info for downstream crates (pass 3, no action needed upstream)

- `BodyConfig.substances` is now `Option<we_contracts::substances::SubstanceTable>` (typed drink/drug/antidote
  rows with an optional PK `SubstanceSpec`), not a free `SimpleMap`. The JSON shape is
  `{"<thing>": {"drink": {"ethanol_g": .., "fed": ..}} | {"drug": {"substance": .., "dose_mg": .., "spec": {..}}} | {"antidote": {"substance": ..}}}`.
- New `we_contracts::social::LegalCode` (s01 8.8): we-society should build `Country.law` with
  `LegalCode::resolve(&cfg.law, polity_death, polity_fine)`; the world law step uses `fine_cut` / `executes`.
- New `IntentIssue::IdText` variant (speech text carrying world-id text; normalize_intent redacts it). Code that
  matches IntentIssue exhaustively must add the arm. The scene/world crate should assert
  `Observation::id_leaks().is_empty()` before it hands an observation to a controller.

## 5. Info for downstream crates (pass 4, no action needed upstream)

- New `we_contracts::perception::SpeechRate { syl_per_s, word_syl }` and `SpeechRates { default, by_lang: BTreeMap<LangId, SpeechRate> }`
  (s01 8.7 per-language speech timing). `BodyConfig.speech_by_lang` (new, default empty) holds per-language entries;
  `BodyConfig::speech_rate()` / `speech_rates()` build them. `SpeechRate::cut(text, max_syllables)` is the world's
  physical truncation of an over-budget line. we-names: please expose a rate per generated language (or leave the
  default); an adapter above layer 1 maps the names crate's numeric language id to `LangId`.
- `Observation` has a new optional field `numeric: Option<NumericDetail>` (s01 4.3 `ObservationDetail::Numeric`
  debug mode). Struct literals of `Observation` must add `numeric: None`. Before handing an observation to a
  controller, the world/scene crate should call `obs.boundary_leaks(ObservationDetail::Coarse)` (world-id text,
  engine numbers, non-finite debug numbers, unheard text) and expect it to be empty, or call `obs.coarse()`.
- The prelude now also re-exports `we_core::gap::{Gap, Known}` and `we_core::canon::Hash128`.

## Integration round 1 status (2026-12-20)

- RESOLVED: item 2 - the unused-dependency warnings are gone (`indexmap` removed from the workspace and from the crates that listed it without using it).
- OPEN: item 1 (ActorId as a canonical map key / KEY_MARKER) - not implemented; the `WhereaboutsRegistry` snapshot workaround in we-world and the string-keyed maps in we-links stay.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 - `ActorId` is a KEY_MARKER type (`$we_key:ActorId`) with `canon::from_key_or_value`; test `actor_is_a_canonical_map_key`.
- NOTE: new contract fields this round: TieScale Close/Trust, OffenceKind Wounded/Abducted/Robbed/Disobeyed, PerceptFlag Stale, TravelMode Bicycle, FightStatus Fainted/Dead, FactValue Blurred, BodyEnv.water_clean, WaterAt.temp_hours_needed, PerceptionEnv.visibility_m, KnownPerson.sex.

## Integration round 3 status (2026-12-20)

- RESOLVED: requests we-sim 24 (`Effect::ItemHidden`), we-fight 1 (`FightStatus::Grabbed`), we-body 6 / we-sim 22 (`keys::WoundId` re-exports `we_core::id::WoundId`), we-mind 2 (units of `Effect::Need` documented).
