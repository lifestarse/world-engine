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
