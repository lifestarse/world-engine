# Upstream requests from we-body

1. **we-contracts `BodyEnv`: add `water_clean: Option<bool>`** (s06 3.26 step 2: wounds in water get dirty_water
   unless the water is clean). Until then we-body marks every wound immersed in any water as dirty.
2. **we-contracts `BodyEnv` (or a sibling `MoveEnv`): add `lux`, `slope`, ground surface** so locomotion
   (`we_body::locomotion::MoveEnv`) can be filled from the environment instead of the caller.
3. we-checks `Judge::attack`: defender-side disadvantage. Worked around: `we_body::body::strike` asks the kernel for the attack without a defence and rolls the dodge/parry itself (key `key.sub("def")`, the kernel's own key) with the disadvantage, comparing by `opposed()`. A native `AttackOpts` defence-disadvantage field would still be cleaner (the sealed AttackRecord then says hit for a blow the wrapper's defence stopped).
4. **we-checks `actor::Wound`: optional `healed` (0..1) and `tourniquet` fields.** we-body bakes healing progress and
   tourniquet limb loss into the Actor sheet's body attributes (`we_body::caps::bake`) so that
   `capacities(sheet) == Body::caps()`; native fields would remove the baking.
5. **we-contracts `BodyEventKind` is narrower than s06 2** (no HeatExhaustion, InfectionCleared, Fever/Sepsis add_c,
   LimbThreat/LimbLost, Frostbite, ReleasedHold...). we-body defines its own `types::BodyEventKind`; a mapping or a wider
   contract enum is needed when events cross crates.
6. **Two `WoundId` types** (`we_checks::ids::WoundId` and `we_contracts::keys::WoundId`): we-body uses the checks one
   and converts via `.0`. One shared id would be cleaner.
7. **SpeciesId for fauna:** `we_body::animals::fauna` keys species by name (String); a constructor for
   `we_contracts::keys::SpeciesId` from a name would let it return `BTreeMap<SpeciesId, AnimalSpecies>` as the spec API says.
8. Root workspace: `libm` is an unused workspace dependency (warning only).
9. **Workspace dependency for RON or TOML** (s06 8.11 data files): `BodyParams::from_json` exists; a `ron` or `toml` workspace dependency would allow the hand-edited formats.
   Worked around in pass 3: `we_body::toml_lite` (a dependency-free TOML subset reader/writer) backs `BodyParams::{from_toml, to_toml}` and `illness::illnesses_from_toml`. A real `toml`/`ron` dependency would still be preferable for full-spec parsing (dates, multi-line strings); lower priority now.
10. **we-contracts `FightPorts::aid` takes `ActorSheet`s, we-body's `Body::aid_by` takes a we-checks `Actor` helper plus the patient `Body`**: the fight crate needs an adapter (or the port should take the patient body).

Pass 4 update: RON is now covered locally as well, by crates/we-body/src/ron_lite.rs (a subset reader and writer, BodyParams::{from_ron, to_ron}, illness::illnesses_from_ron). The ron/toml workspace dependency (item 9) is now optional, needed only for full-format fidelity. A hold breaking partway through a step is now handled by care::step_pair, so that item needs nothing upstream.

## Integration round 1 status (2026-12-20)

- RESOLVED: item 8 - the unused workspace `libm` warning is gone.
- OPEN: items 1-7, 9, 10 - not implemented; workarounds stay.
- NOTE (integration finding): `Body::pain` is 0..100 while we-world read it as 0..1 (every thirsty person was "severely hurt"); fixed on the we-world side with `observe::pain01`. A doc line on the field already says 0..100; a typed scale would prevent a repeat.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 - `BodyEnv.water_clean: Option<bool>`; a wound in water gets dirty_water only when the water is not known clean (test `wounds_in_clean_water_stay_clean`).
- RESOLVED: item 3 - `we_checks::combat::AttackOpts.defense_disadvantage`; `body::strike` no longer rolls the melee defence itself (the sealed record keeps the defence); missiles still turn it into attacker advantage (owner rule).
- NOTE: `care::hold_in_water` is now called by the world scene for every hold (its NotInWater / HolderCannotAct / TooHeavy reasons become `hold_failed{cause}`); `Body::hold_in_water` stays the raw setter.
- OPEN: items 2, 4, 5, 6 (two WoundId types), 7, 9, 10.

## Integration round 3 status (2026-12-20)

- RESOLVED: item 6 - one `WoundId` type for the workspace (`we_core::id::WoundId`; `we_checks::ids::WoundId` and `we_contracts::keys::WoundId` re-export it, the derivations are the `we_checks::WoundIds` trait); `types::Wound` -> contract wound no longer converts the id.
- NOTE: item 8 - `libm` is used by we-core (`we_core::math`), so the workspace dependency stays; the build has no warnings.
- NEW: `Reserves::{felt_dehydration_pct, drink_to_satiety_ml, owed_kcal, owed_water_ml}`, `NeedsView.felt_water_level`, `DRINK_BOUT_MAX_ML`.
- OPEN: items 2, 4, 5, 7, 9, 10.
