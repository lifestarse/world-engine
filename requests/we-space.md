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

Code and tests are written, but not built: no build or test run has confirmed anything below.

- RESOLVED: items 2, 3, 5 - `Place.key`, `we_contracts::space::Address` and the parent rule (DECISIONS.md 32).
- RESOLVED: item 4 - `Percept.dist_m` and `Percept.place`; `view::PerceptAt` is deleted. The scene pass of we-links fills
  both for sight and touch, the general pass of we-perception fills `dist_m` (it does not know the place).
- RESOLVED: items 7, 8 - `Body::hold_limits` and `we_body::timing::item_seconds` (DECISIONS.md 33); `items::HoldCtx` holds
  the limits as data, `ITEM_SECONDS` is deleted.
- OPEN, we-contracts / we-society: `HomeSetup.address` is still free text, not an `Address` (requests/we-world.md).
- OPEN, we-body: `HoldLimits` does not know a grip that needs both hands; the item registry counts the grips itself.
- RESOLVED: `add_dwelling` returns `SpaceError::NoStreet` when the stairs of a building open onto no street; it fell back to
  "street.home" and then to `PlaceId(0)`.
- OPEN: `Hide { in_bag: true }` of a thing on the floor reports `TooHeavy` also when both hands are full (`CannotHold`).
