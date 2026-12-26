# Requests from we-space

Each one has a local workaround in we-space; none of them blocks the build.

1. **we-contracts scales: `TravelMode::Bicycle`.** The bicycle maps to `TravelMode::Mount` in `Transit.mode` and `Trip.mode` for now (we-space `transport::TransportMode::travel`).
2. **we-contracts space: a `Place.key: String` natural-key field.** `Place.name` currently carries the natural dotted key ("bld.s3.h7.f1.hall", "pub.shop", "street.home"). A separate field would leave `name` free for display.
3. **we-contracts space: an `Address {street, house, flat}` type.** It currently lives in we-space `graph::Address`, and `Place.address` holds only its string form.
4. **we-contracts perception: optional `dist_m` and `place` on `Percept`.** These would feed `view::place_view`. In the meantime we-space offers `view::PerceptAt` / `SeenEntry::from_percept` / `place_view_percepts`, so perception can pass Percepts in together with an optional distance and place.
5. **we-contracts space: a parent rule that lets a room's parent be any place in the graph, or a building pseudo-place.** Today room parents are set to the dwelling's entry place (hall/room) so that `PlaceGraph::check` passes.
6. **we-core: `math::asin` and `math::cbrt` are used.** Please keep them exported.
7. **we-body: a public `can_hold(kg, held_kg, hands)` and a `load_ok(kg)`.** `items::HoldCtx` takes these as closures for now.
8. **we-body (or a shared timing table): seconds for item cost keys.** we-space ships a default `items::ITEM_SECONDS` table, marked [NEW] [unverified], and `item_seconds(key, Option<&table>)` lets a caller table override it. An authoritative table should replace these defaults.

## Integration round 1 status (2026-12-20)

- OPEN: nothing in this file was implemented upstream in this round; every local workaround named above is still in place and still needed.

## Integration round 2 status (2026-12-20)

- RESOLVED: item 1 - `TravelMode::Bicycle`; `TransportMode::Bicycle` maps to it and `TransportMode::of_travel` maps back.
- RESOLVED: item 6 - `math::asin` and `math::cbrt` stay exported.
- RESOLVED: whereabouts - `WhereaboutsRegistry.people` serialises as pairs, its event buffer is not part of the snapshot, `rows()` / `from_rows()` added.
- OPEN: items 2-5, 7, 8.

## Integration round 3 status (2026-12-20)

- No item of this file was resolved in round 3; the OPEN items of round 2 stand.

## Integration round 5 (we-space fixer) status (2026-12-21)

- FIXED SPEC5-06: `graph::path` is now a binary-heap Dijkstra with lazy deletion and a predecessor per node; the s09 3.5 tie-break (weight via total_cmp, hops, lexicographic place sequence) is unchanged and is proven against the previous full-label search (`graph::path_reference`, test-only) by a proptest and a tied grid test. A 20 000-place line: ~27 s before, milliseconds now.
- FIXED SPEC5-07 (we-space side): `transport::G` and the crowd gravity are `we_core::units::G0` (was 9.81). New `transport::cart_speed_ms_g`, `transport::bike_speed_ms_g`, `crowd::crush_force_g`, `crowd::crush_events_g` take a planet's own g; the old signatures are wrappers at G0.
- REQUEST (we-acts-social): pass `planet.body.gravity_g * G0` to `cart_speed_ms_g` (motion.rs cart speed) and to any bicycle speed call.
- REQUEST (we-links): pass the planet's g to `crowd::crush_events_g` in space.rs (crowd crush step).
- FIXED SPEC5-08: `TransportMode::travel` doc no longer says Bicycle maps to Mount.

## r1-space-place-graph status (2026-12-25)

Merged into main in 0b40d43 (2026-12-26): `wecargo test --workspace --no-fail-fast` on the merged tree: 4020 passed, 0 failed,
3 ignored, goldens included. The goldens that
moved after 0fd7e41 are in requests/we-sim.md (r1-space-place-graph).

- RESOLVED (merge 0b40d43): items 2, 3, 5 - `Place.key`, `we_contracts::space::Address` and the parent rule (DECISIONS.md 61; for the parent rule see
  the known limit in the next line).
- Known limit (item 5): the site graph of we-world (`places::site_graph`) has one place per dwelling, no stairs and no parents, so
  the parent rule and the addresses of buildings with flats ("s3.h7") apply only to graphs of the we-space generator
  (`build_places`, `add_dwelling`), which only tests of we-space call so far.
- RESOLVED (merge 0b40d43): item 4 - `Percept.dist_m` and `Percept.place`; `view::PerceptAt` is deleted. The scene pass of we-links fills
  both for sight and touch, the general pass of we-perception fills `dist_m` (it does not know the place).
  Known limit: they are filled in the scenes of the world, but their only reader, `view::place_view_percepts`, is called only by
  tests so far.
- PARTLY (merge 0b40d43): items 7, 8 - the upstream part is there: `Body::hold_limits` and `we_body::timing::item_seconds` (DECISIONS.md 62);
  `items::HoldCtx` holds the limits as data, `ITEM_SECONDS` is deleted. But only tests call `ItemRegistry::act` and
  `ItemOutcome::seconds`, so the item verbs of a running world follow neither table yet.
- OPEN, we-sim (items 7, 8): `item_act` (ports.rs) moves a thing without asking `Body::hold_limits`, so anybody can pick up any
  mass. The judge only counts the free hands of the species (`gear::hands_free`) for take, pick_up, hand_over, put_on and
  draw, not for take_off, and nobody checks the receiver of a hand_over. The seconds come from `action::duration_s`
  (take 2, hand_over 3, draw 1.5 for every slot; no time for put, throw, hide_item, put_on, take_off, search and stow),
  not from `item_seconds`, so cold or hurt hands do not slow these verbs.
- OPEN, we-world (item 7): the act pipeline does not ask `Body::hold_limits` either. `BodyCaps.lift_kg` is never set outside
  tests, so `grasp` and `carry` pass for any mass; the craft acts and `el.carry_water` use 40 kg times the strength, and
  `XFacts::can_hold` of we-acts-social 25 kg without a row in `XFacts.hold`. What is wanted is in requests/we-world.md
  (r1-space-place-graph).
- OPEN, we-links (item 8): draw and stow of a scene (touch.rs) take their seconds from `LinkConfig.draw_s` (sheath 1, belt 1.5,
  back 4, bag 5), the same for every body. The body table has sheath 1.5, belt 1, back 3, bag 8, and stow = 1.5 times draw.
  Wanted: `item_seconds` for the body of the actor, and `LinkConfig.draw_s` deleted.
- OPEN, we-contracts / we-society: `HomeSetup.address` is still free text, not an `Address` (requests/we-world.md).
- RESOLVED: a thing of two grips needs two free hands. `HoldLimits::can_hold` knows only the hands in use, so the hold check of
  `ItemRegistry::act` adds the grips of the new thing and compares them with `HoldLimits.hands` (test
  `a_two_handed_thing_needs_both_hands`).
- RESOLVED: `add_dwelling` returns `SpaceError::NoStreet` when the stairs of a building open onto no street; it fell back to
  "street.home" and then to `PlaceId(0)`.
- OPEN: `Hide { in_bag: true }` of a thing on the floor reports `TooHeavy` also when both hands are full (`CannotHold`).
