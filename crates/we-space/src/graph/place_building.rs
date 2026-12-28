//! Builds the places of a settlement, its dwellings and their entrances, work place areas, and the forest and field around it.

use super::*;

pub(super) fn joins_for(class: HousingClass, n: u32) -> Vec<Join> {
    let j = |a: &str, b: &str, k: LinkKind, d: Option<DoorKind>, l: bool| (a.to_string(), b.to_string(), k, d, l);
    let door = Some(DoorKind::Door);
    let mut out = Vec::new();
    let n = match class {
        HousingClass::Flat | HousingClass::House => n.max(1),
        _ => 1,
    };
    match class {
        HousingClass::Flat => {
            out.push(j("hall", "kitchen", LinkKind::Door, door, false));
            for i in 0..n {
                out.push(j("hall", &format!("room{i}"), LinkKind::Door, door, false));
            }
            out.push(j("hall", "stairs", LinkKind::Stairs, door, true));
            out.push(j("stairs", "street", LinkKind::Door, door, false));
        }
        HousingClass::RoomInFlat => {
            out.push(j("hall", "kitchen", LinkKind::Door, door, false));
            out.push(j("hall", "room0", LinkKind::Door, door, true));
            out.push(j("hall", "stairs", LinkKind::Stairs, door, true));
            out.push(j("stairs", "street", LinkKind::Door, door, false));
        }
        HousingClass::Dorm => {
            out.push(j("room0", "hall", LinkKind::Door, door, true));
            out.push(j("hall", "kitchen", LinkKind::Opening, None, false));
            out.push(j("hall", "stairs", LinkKind::Stairs, None, false));
            out.push(j("stairs", "street", LinkKind::Door, door, false));
        }
        HousingClass::House => {
            out.push(j("hall", "kitchen", LinkKind::Door, door, false));
            out.push(j("room0", "kitchen", LinkKind::Door, door, false));
            for i in 1..n {
                out.push(j(&format!("room{i}"), "hall", LinkKind::Door, door, false));
            }
            out.push(j("hall", "yard", LinkKind::Door, door, true));
            out.push(j("yard", "street", LinkKind::Door, Some(DoorKind::Gate), true));
        }
        HousingClass::RoomInHouse => {
            out.push(j("room0", "hall", LinkKind::Door, door, true));
            out.push(j("hall", "kitchen", LinkKind::Door, door, false));
            out.push(j("hall", "yard", LinkKind::Door, door, true));
            out.push(j("yard", "street", LinkKind::Door, Some(DoorKind::Gate), true));
        }
    }
    for i in 0..n {
        out.push(j(&format!("room{i}"), "street", LinkKind::Window, Some(DoorKind::Window), true));
    }
    out
}

/// Is the link a dwelling entrance (the lockable door into the flat, room or dorm room)? Flat/RoomInFlat
/// hall-stairs and Dorm room0-hall per s09 3.4; House/RoomInHouse hall-yard is a \[NEW\] extension used
/// only for the scene door (see is_sealed_entrance for the sound norm).
pub fn is_entrance(class: HousingClass, a: &str, b: &str) -> bool {
    let pair = |x: &str, y: &str| (a == x && b == y) || (a == y && b == x);
    match class {
        HousingClass::Flat | HousingClass::RoomInFlat => pair("hall", "stairs"),
        HousingClass::Dorm => pair("room0", "hall"),
        HousingClass::House | HousingClass::RoomInHouse => pair("hall", "yard"),
    }
}

/// Entrances that take the modern dwelling-door sound norm: exactly the s09 3.4 list (hall-stairs of
/// Flat/RoomInFlat, room0-hall of Dorm).
pub fn is_sealed_entrance(class: HousingClass, a: &str, b: &str) -> bool {
    !matches!(class, HousingClass::House | HousingClass::RoomInHouse) && is_entrance(class, a, b)
}

/// Storey index of a flat: (flat - 1) // flats_per_floor.
pub fn floor_of(flat: Option<u32>, flats_per_floor: Option<u32>) -> Option<u32> {
    let f = flat?;
    let per = flats_per_floor.filter(|p| *p > 0)?;
    Some(f.saturating_sub(1) / per)
}

impl SiteMap {
    /// Lay out one dwelling (s09 3.1.5) and link it to 'street'. Returns the entry (hall, else room0).
    pub(super) fn dwelling(&mut self, addr: &Address, class: HousingClass, holders: &[ActorId], build: &Build, own: bool, street: PlaceId, cfg: &SpaceConfig) -> PlaceId {
        let base = addr.base_key();
        let bld = addr.building_key();
        let n = build.living_rooms.max(1);
        let rooms = rooms_for(class, n);
        let mut ids: BTreeMap<String, PlaceId> = BTreeMap::new();
        let mut areas: BTreeMap<String, Option<f64>> = BTreeMap::new();
        let stairs_key = format!("{bld}.stairs");
        let stairs_existed = self.has(&stairs_key);
        for (rk, spec) in &rooms {
            let area = build.area(spec.area);
            let key = if spec.key == "stairs" { stairs_key.clone() } else { format!("{base}.{rk}") };
            let id = self.add_place(&key, spec.kind, area, cfg);
            if spec.key != "stairs" {
                let p = self.place_mut(id);
                if let Some(p) = p {
                    p.address = Some(*addr);
                    if own {
                        p.tags = vec![tag(tags::HOME)];
                        if spec.own {
                            p.tags.push(tag(tags::OWN));
                        }
                    }
                }
            } else if let Some(p) = self.place_mut(id) {
                p.address = Some(addr.building());
            }
            ids.insert(rk.clone(), id);
            areas.insert(rk.clone(), area);
        }
        ids.insert("street".into(), street);
        let entry_key = if ids.contains_key("hall") { "hall" } else { "room0" };
        let entry = ids.get(entry_key).copied().unwrap_or(street);
        // DECISIONS 61: the entry of a dwelling in a building belongs to the building through its stairs.
        if let Some(stairs) = ids.get("stairs").copied() {
            if let Some(p) = self.place_mut(entry) {
                p.parent = Some(stairs);
            }
        }
        for (rk, id) in &ids {
            if rk != entry_key && rk != "street" && rk != "stairs" {
                if let Some(p) = self.place_mut(*id) {
                    p.parent = Some(entry);
                }
            }
        }
        let floor = floor_of(addr.flat, self.flats_per_floor);
        for (a, b, kind, dk, lockable) in joins_for(class, n) {
            if a == "stairs" && b == "street" && stairs_existed {
                continue; // same building: the entrance already exists (s09 3.1.10 add_dwelling)
            }
            let (Some(&ia), Some(&ib)) = (ids.get(&a), ids.get(&b)) else { continue };
            let length = if kind == LinkKind::Window || (a == "stairs" && b == "street") || (a == "street" && b == "stairs") {
                Some(0.0)
            } else if (a == "yard" && b == "street") || (a == "street" && b == "yard") {
                half_side(areas.get("yard").copied().flatten())
            } else if a == "stairs" || b == "stairs" {
                floor.map(|f| f64::from(f) * build.floor_m)
            } else {
                match (half_side(areas.get(&a).copied().flatten()), half_side(areas.get(&b).copied().flatten())) {
                    (Some(x), Some(y)) => Some(x + y),
                    _ => None,
                }
            };
            let door = dk.map(|dk| {
                let base_for = if a == "stairs" && b == "street" { bld.as_str() } else { base.as_str() };
                let key = format!("door.{base_for}.{a}.{b}");
                self.add_door(&key, dk, lockable, holders, build.glazed)
            });
            if let Some(d) = door {
                if kind != LinkKind::Window && is_entrance(class, &a, &b) {
                    self.entrances.insert(d);
                    if is_sealed_entrance(class, &a, &b) {
                        self.sealed_entrances.insert(d);
                    }
                }
            }
            self.add_link(ia, ib, kind, length, door);
        }
        entry
    }
}

/// Work place area, m2: max(area_per_person(tech) workers, 7); unknown tech -> 7 m2 per person.
pub fn work_area_m2(tech: Option<TechTier>, workers: u32) -> f64 {
    let per = tech.map_or(we_environ::dwelling::ROOM_MIN_M2, area_per_person_m2);
    (per * f64::from(workers)).max(we_environ::dwelling::ROOM_MIN_M2)
}

/// Build the place graph of a settlement (s09 3.1). 'tiles' is the laid-out 41 x 41 scene grid (rows south
/// to north), None for an off-grid settlement.
pub fn build_places(seed: WorldSeed, hh: &Household, st: &SettlementInfo, tiles: Option<&[Vec<Tile>]>, jobs: &[Job], build: &Build, cfg: &SpaceConfig) -> SiteMap {
    let kind = settlement_kind(st.people);
    let has_water = tiles.is_some_and(|t| t.iter().flatten().any(|x| x.is_water())) || !st.is_land;
    let modes = st.tech.map_or_else(|| vec![TransportMode::Walk], |t| modes_at(t, Some(kind), has_water));
    let mut m = SiteMap {
        graph: PlaceGraph { seed, settlement: st.site, places: vec![], links: vec![], doors: vec![], home: None, work: None },
        keys: BTreeMap::new(),
        work_of: BTreeMap::new(),
        people: st.people,
        planet: st.planet,
        tech: st.tech,
        flats_per_floor: cfg.residents.flats_per_floor,
        modes: modes.clone(),
        entrances: BTreeSet::new(),
        sealed_entrances: BTreeSet::new(),
    };
    let k = m.keyer();

    // 3.1.3 which public places exist
    let focus_key = hh.workplace.as_ref().map(|w| w.key.clone());
    let mut workers: BTreeMap<String, (PlaceKind, u32)> = BTreeMap::new();
    for j in jobs {
        let e = workers.entry(j.workplace.key.clone()).or_insert((j.workplace.kind, 0));
        e.1 += 1;
    }
    let mut names: Vec<String> = workers.keys().filter(|n| Some(*n) != focus_key.as_ref()).cloned().collect();
    names.sort_by_key(|n| (k.pick().u64(("place-order", n.as_str())), n.clone()));
    let mut want: Vec<Want> = Vec::new();
    if let Some(w) = &hh.workplace {
        let n = workers.get(&w.key).map_or(0, |x| x.1) + 1;
        want.push(Want { key: format!("work.{}", w.key), kind: w.kind, workers: n, focus_work: true, workplace: Some(w.key.clone()) });
    }
    for n in &names {
        let (kd, c) = workers.get(n).copied().unwrap_or((PlaceKind::Work, 1));
        want.push(Want { key: format!("pub.{n}"), kind: kd, workers: c, focus_work: false, workplace: Some(n.clone()) });
    }
    if !matches!(kind, SettlementKind::Wild | SettlementKind::Hamlet) && !want.iter().any(|w| w.kind == PlaceKind::Shop) {
        want.push(Want { key: "pub.shop".into(), kind: PlaceKind::Shop, workers: 1, focus_work: false, workplace: None });
    }
    if modes.contains(&TransportMode::Bus) || modes.contains(&TransportMode::Train) {
        want.push(Want { key: "pub.station".into(), kind: PlaceKind::Station, workers: 1, focus_work: false, workplace: None });
    }
    if has_water && (modes.contains(&TransportMode::Boat) || modes.contains(&TransportMode::Ferry)) {
        want.push(Want { key: "pub.pier".into(), kind: PlaceKind::Pier, workers: 1, focus_work: false, workplace: None });
    }

    // 3.1.4 buildings and fronts
    let mut comps: Vec<(CellXy, usize)> = Vec::new();
    if let Some(t) = tiles {
        for c in components(t, Tile::House) {
            if let Some(f) = front(t, &c) {
                comps.push((f, c.len()));
            }
        }
        comps.sort_by_key(|(f, _)| (f.0.abs_diff(CENTRE.0) + f.1.abs_diff(CENTRE.1), k.pick().u64(("bld", f.0 as u64, f.1 as u64)), f.1, f.0));
    }
    let slot_front = |i: usize| comps.get(i).map(|c| c.0);
    let slot_area = |i: usize| comps.get(i).map(|c| c.1 as f64 * CELL_M * CELL_M);
    let mut fronts: Vec<(PlaceId, Option<CellXy>)> = Vec::new();

    let home_street = m.add_place("street.home", PlaceKind::Street, Some(CELL_M * CELL_M), cfg);
    if let (Some(f), Some(p)) = (slot_front(0), m.place_mut(home_street)) {
        p.cell = Some((f.0 as i32, f.1 as i32));
    }
    fronts.push((home_street, slot_front(0)));
    let entry = m.dwelling(&hh.address, hh.housing, &hh.holders, build, true, home_street, cfg);
    m.graph.home = Some(entry);

    // 3.1.6 public / work places
    let mut by_workplace: BTreeMap<String, PlaceId> = BTreeMap::new();
    for (i, w) in want.iter().enumerate() {
        let slot = i + 1;
        let label = w.key.replace('.', "_");
        let street = m.add_place(&format!("street.{label}"), PlaceKind::Street, Some(CELL_M * CELL_M), cfg);
        if let (Some(f), Some(p)) = (slot_front(slot), m.place_mut(street)) {
            p.cell = Some((f.0 as i32, f.1 as i32));
        }
        fronts.push((street, slot_front(slot)));
        let area = slot_area(slot).unwrap_or_else(|| work_area_m2(st.tech, w.workers));
        let pid = m.add_place(&w.key, w.kind, Some(area), cfg);
        if w.key == "pub.station" && !modes.contains(&TransportMode::Train) {
            // s09 3.1.3: the id stays pub.station; only the name becomes "stop" with bus and no train.
            // A tag carries the "stop" naming: clients render it, and the key stays.
            if let Some(p) = m.place_mut(pid) {
                p.tags.push(tag(tags::STOP));
            }
        }
        if w.focus_work {
            if let Some(p) = m.place_mut(pid) {
                p.tags = vec![tag(tags::WORK)];
            }
            m.graph.work = Some(pid);
        }
        if let Some(wk) = &w.workplace {
            by_workplace.insert(wk.clone(), pid);
        }
        if matches!(w.kind, PlaceKind::Market | PlaceKind::Station | PlaceKind::Pier) {
            m.add_link(street, pid, LinkKind::Street, Some(0.0), None);
        } else {
            // [NEW] key holders of a work door: the known workers of that place.
            let mut holders: Vec<ActorId> = jobs.iter().filter(|j| Some(&j.workplace.key) == w.workplace.as_ref()).filter_map(|j| j.person.map(ActorId::Person)).collect();
            if w.focus_work {
                holders.extend(hh.members.iter().map(|p| ActorId::Person(*p)));
            }
            holders.sort();
            holders.dedup();
            let d = m.add_door(&format!("door.{}", w.key), DoorKind::Door, true, &holders, build.glazed);
            m.add_link(street, pid, LinkKind::Door, Some(0.0), Some(d));
        }
    }
    for j in jobs {
        if let (Some(p), Some(pid)) = (j.person, by_workplace.get(&j.workplace.key)) {
            m.work_of.insert(p, *pid);
        }
    }
    if let Some(w) = m.graph.work {
        for p in &hh.members {
            m.work_of.insert(*p, w);
        }
    }

    // 3.1.7 field and water
    let land = we_environ::consts::Medium::Land;
    if let Some(t) = tiles {
        if matches!(kind, SettlementKind::Hamlet | SettlementKind::Village) {
            if let Some(c) = nearest(t, &[Tile::Open]) {
                let f = m.add_place("field.0", PlaceKind::Field, Some(region_m2(t, Tile::Open, c)), cfg);
                if let Some(p) = m.place_mut(f) {
                    p.cell = Some((c.0 as i32, c.1 as i32));
                }
                let len = slot_front(0).and_then(|s| cell_path(t, s, c, land)).map(|p| cell_metres(&p));
                m.add_link(home_street, f, LinkKind::Street, len, None);
            }
        }
        if let Some(c) = nearest(t, &[Tile::Sea, Tile::Lake, Tile::River]) {
            let w = m.add_place("water.0", PlaceKind::Water, Some(CELL_M * CELL_M), cfg);
            if let Some(p) = m.place_mut(w) {
                p.cell = Some((c.0 as i32, c.1 as i32));
            }
            let (from, from_cell) = match m.get("pub.pier") {
                Some(pier) => {
                    let idx = want.iter().position(|x| x.key == "pub.pier").map_or(0, |i| i + 1);
                    (pier, slot_front(idx))
                }
                None => (home_street, slot_front(0)),
            };
            let len = from_cell.and_then(|s| cell_path(t, s, c, land)).map(|p| cell_metres(&p));
            m.add_link(from, w, LinkKind::Water, len, None);
        }
    } else if has_water {
        if let Some(pier) = m.get("pub.pier") {
            let w = m.add_place("water.0", PlaceKind::Water, Some(CELL_M * CELL_M), cfg);
            m.add_link(pier, w, LinkKind::Water, None, None);
        }
    }

    // 3.1.8 street mesh
    let trip = mean_city_trip_m(st.people);
    for i in 0..fronts.len() {
        for j in (i + 1)..fronts.len() {
            let (a, ca) = fronts[i];
            let (b, cb) = fronts[j];
            let len = match (tiles, ca, cb) {
                (Some(t), Some(x), Some(y)) => cell_path(t, x, y, land).map(|p| cell_metres(&p)).unwrap_or(trip),
                _ => trip,
            };
            m.add_link(a, b, LinkKind::Street, Some(len), None);
        }
    }
    m
}

/// Add another dwelling (s09 3.1.10 add_dwelling). Idempotent: a dwelling whose rooms exist is returned as
/// is. In a building whose stairs exist the stairs (and their street door) are shared; a new building gets a
/// street place "street.<bld>" linked to street.home with an unknown length. Stairs that open onto no street
/// are a broken graph: the error 'NoStreet', and nothing is added.
pub fn add_dwelling(m: &mut SiteMap, addr: &Address, class: HousingClass, holders: &[ActorId], build: &Build, cfg: &SpaceConfig) -> SpaceResult<PlaceId> {
    let base = addr.base_key();
    for rk in ["hall", "room0"] {
        if let Some(id) = m.get(&format!("{base}.{rk}")) {
            return Ok(id);
        }
    }
    let bld = addr.building_key();
    let stairs = format!("{bld}.stairs");
    let street = if let Some(sid) = m.get(&stairs) {
        // reuse the street the stairs open onto
        let front = m.graph.links.iter().filter_map(|l| l.other(sid)).find(|o| m.place(*o).is_some_and(|p| p.kind == PlaceKind::Street));
        front.ok_or(SpaceError::NoStreet(stairs))?
    } else {
        let key = format!("street.{}", bld.replace('.', "_"));
        let existed = m.has(&key);
        let s = m.add_place(&key, PlaceKind::Street, Some(CELL_M * CELL_M), cfg);
        if !existed {
            if let Some(h) = m.get("street.home") {
                m.add_link(s, h, LinkKind::Street, None, None);
            }
        }
        s
    };
    Ok(m.dwelling(addr, class, holders, build, false, street, cfg))
}

/// Canopy of a forest biome: (k, LAI, stems >= 0.4 m per ha, understory free path m), all [unverified].
pub fn forest_canopy(biome: &str) -> Option<(f64, f64, f64, f64)> {
    Some(match biome {
        "taiga" => (0.45, 3.5, 60.0, 50.0),
        "temperate_forest" => (0.55, 5.0, 80.0, 30.0),
        "temperate_rainforest" => (0.55, 6.0, 100.0, 15.0),
        "tropical_seasonal_forest" => (0.55, 4.5, 50.0, 20.0),
        "tropical_rainforest" => (0.6, 6.0, 70.0, 10.0),
        _ => return None,
    })
}

/// Share of open-sky light under a canopy of cover c: (1 - c) + c exp(-k LAI) (Monsi & Saeki 1953).
pub fn sky_light(cover: f64, k: f64, lai: f64) -> f64 {
    let c = cover.clamp(0.0, 1.0);
    (1.0 - c) + c * math::exp(-k * lai)
}

/// Mean free line of sight among stems, m: 1 / (n D + 1 / L_under), n = stems/ha / 1e4.
pub fn sight_path_m(stems_ha: f64, understory_m: f64) -> f64 {
    1.0 / (stems_ha / 1e4 * STEM_D_M + 1.0 / understory_m)
}

/// Append the wild places around a site (s09 3.1.9): a forest for forest biomes plus a field. Nothing for
/// ocean, sea ice, lake, ice sheet. Linked from 'front' by Road links of GRID CELL_M / 2 = 205 m.
pub fn add_wild_places(m: &mut SiteMap, biome: &BiomeKey, cover: f64, front: PlaceId, cfg: &SpaceConfig) -> Vec<PlaceId> {
    let b = biome.as_str();
    if b.is_empty() || matches!(b, "ocean" | "sea_ice" | "lake" | "ice_sheet") {
        return vec![];
    }
    let area = (GRID as f64 * CELL_M) * (GRID as f64 * CELL_M);
    let road = GRID as f64 * CELL_M / 2.0;
    let ha = area / 1e4;
    let mut out = Vec::new();
    let field_cover = if let Some((k, lai, stems, under)) = forest_canopy(b) {
        let f = m.add_place("wild.forest", PlaceKind::Forest, Some(area), cfg);
        if let Some(p) = m.place_mut(f) {
            p.tags = vec![tag(tags::WILD)];
            p.cover = Some(cover.clamp(0.0, 1.0));
            p.hide_spots = Some((ha * stems).floor() as u32);
            p.sky_light = Some(sky_light(cover, k, lai));
            p.biome = Some(biome.clone());
            p.sight_path_m = Some(sight_path_m(stems, under));
        }
        m.add_link(front, f, LinkKind::Road, Some(road), None);
        out.push(f);
        OPEN_COVER
    } else {
        cover.clamp(0.0, 1.0)
    };
    let existed = m.has("field.0");
    let f = m.add_place("field.0", PlaceKind::Field, Some(area), cfg);
    if !existed {
        if let Some(p) = m.place_mut(f) {
            p.tags = vec![tag(tags::WILD)];
            p.cover = Some(field_cover);
            p.hide_spots = Some((AREA_KM2 * 100.0 * FIELD_STEMS_HA * field_cover).floor() as u32);
            p.sky_light = Some(1.0);
            p.biome = Some(biome.clone());
        }
        m.add_link(front, f, LinkKind::Road, Some(road), None);
    }
    out.push(f);
    out
}
