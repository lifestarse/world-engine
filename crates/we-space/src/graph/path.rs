use super::*;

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
pub fn add_wild_places(
    m: &mut SiteMap,
    biome: &BiomeKey,
    cover: f64,
    front: PlaceId,
    cfg: &SpaceConfig,
) -> Vec<PlaceId> {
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

impl Default for PathOpts {
    fn default() -> Self {
        PathOpts {
            windows: false,
            street_unknown_m: mean_city_trip_m(0),
            other_unknown_m: CELL_M,
        }
    }
}

impl PathOpts {
    pub fn weight(&self, l: &Link) -> f64 {
        match l.length_m {
            Some(x) => x,
            None if matches!(l.kind, LinkKind::Street | LinkKind::Road) => self.street_unknown_m,
            None => self.other_unknown_m,
        }
    }
}

/// Adjacency: neighbour -> (weight, link index), parallel links keep the strictly shorter.
pub fn adjacency(
    g: &PlaceGraph,
    o: &PathOpts,
) -> BTreeMap<PlaceId, BTreeMap<PlaceId, (f64, usize)>> {
    let mut adj: BTreeMap<PlaceId, BTreeMap<PlaceId, (f64, usize)>> = BTreeMap::new();
    for p in &g.places {
        adj.entry(p.id).or_default();
    }
    for (i, l) in g.links.iter().enumerate() {
        if l.kind == LinkKind::Window && !o.windows {
            continue;
        }
        let w = o.weight(l);
        for (x, y) in [(l.a, l.b), (l.b, l.a)] {
            let e = adj.entry(x).or_default();
            match e.get(&y) {
                Some((old, _)) if !(w < *old) => {}
                _ => {
                    e.insert(y, (w, i));
                }
            }
        }
    }
    adj
}

/// Sorted neighbours of a place (all link kinds).
pub fn neighbors(g: &PlaceGraph, id: PlaceId) -> Vec<PlaceId> {
    let s: BTreeSet<PlaceId> = g.links.iter().filter_map(|l| l.other(id)).collect();
    s.into_iter().collect()
}

/// The shortest link between two places (unknown length counted 0 for this comparison), windows included.
pub fn link_between(g: &PlaceGraph, a: PlaceId, b: PlaceId) -> Option<&Link> {
    g.links
        .iter()
        .filter(|l| (l.a == a && l.b == b) || (l.a == b && l.b == a))
        .min_by(|x, y| {
            x.length_m
                .unwrap_or(0.0)
                .total_cmp(&y.length_m.unwrap_or(0.0))
        })
}

impl PartialEq for W {
    fn eq(&self, o: &Self) -> bool {
        self.0.total_cmp(&o.0) == core::cmp::Ordering::Equal
    }
}

impl Eq for W {}

impl PartialOrd for W {
    fn partial_cmp(&self, o: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for W {
    fn cmp(&self, o: &Self) -> core::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}

/// Shortest path as link indices. Tie-break (s09 3.5, defined): total weight, then hop count, then the
/// lexicographic sequence of place ids. a == b -> []; no path -> None.
///
/// Dijkstra over a binary heap keyed by (weight via total_cmp, hops) with lazy deletion. Each node keeps
/// only a predecessor (place index, link index); the place sequence is rebuilt from the predecessor chain
/// only when weight and hops tie, so the s09 3.5 order is exactly the one of a full-label search.
pub fn path(g: &PlaceGraph, a: PlaceId, b: PlaceId, o: &PathOpts) -> Option<Vec<usize>> {
    use core::cmp::{Ordering, Reverse};
    use std::collections::BinaryHeap;

    if a == b {
        return Some(vec![]);
    }
    let adj = adjacency(g, o);
    let ids: Vec<PlaceId> = adj.keys().copied().collect();
    let ix = |p: PlaceId| ids.binary_search(&p).ok();
    let (ai, bi) = (ix(a)?, ix(b)?);
    // Neighbours by index, in neighbour-id order: (place index, weight, link index).
    let nbrs: Vec<Vec<(usize, f64, usize)>> = adj
        .values()
        .map(|m| {
            m.iter()
                .filter_map(|(q, (w, li))| Some((ix(*q)?, *w, *li)))
                .collect()
        })
        .collect();

    #[derive(Copy, Clone)]
    struct Lab {
        w: f64,
        hops: usize,
        /// (predecessor place index, link index); None for the origin.
        pred: Option<(usize, usize)>,
        ver: u32,
    }
    let n = ids.len();
    let mut lab: Vec<Option<Lab>> = vec![None; n];
    let mut done = vec![false; n];
    // Place-id sequence origin..=x from the predecessor chain.
    let seq_of = |lab: &[Option<Lab>], x: usize| -> Vec<PlaceId> {
        let mut v = vec![ids[x]];
        let mut c = x;
        while let Some((p, _)) = lab[c].and_then(|l| l.pred) {
            v.push(ids[p]);
            c = p;
        }
        v.reverse();
        v
    };
    // Heap entry: Reverse((weight, hops)), place index, label version.
    type Entry = (Reverse<(W, usize)>, Reverse<usize>, u32);
    let mut heap: BinaryHeap<Entry> = BinaryHeap::new();
    lab[ai] = Some(Lab {
        w: 0.0,
        hops: 0,
        pred: None,
        ver: 0,
    });
    heap.push((Reverse((W(0.0), 0)), Reverse(ai), 0));
    let live = |lab: &[Option<Lab>], done: &[bool], x: usize, ver: u32| {
        !done[x] && lab[x].is_some_and(|l| l.ver == ver)
    };
    loop {
        // The least live (weight, hops) group; within it the least place sequence.
        let mut group: Vec<(usize, u32)> = Vec::new();
        let mut key: Option<(W, usize)> = None;
        while let Some(&(Reverse(k), Reverse(x), ver)) = heap.peek() {
            if !live(&lab, &done, x, ver) {
                heap.pop();
                continue;
            }
            match key {
                None => key = Some(k),
                Some(k0) if k0 == k => {}
                Some(_) => break,
            }
            heap.pop();
            group.push((x, ver));
        }
        let mut pick = 0;
        if group.len() > 1 {
            let mut best_seq = seq_of(&lab, group[0].0);
            for (i, (x, _)) in group.iter().enumerate().skip(1) {
                let s = seq_of(&lab, *x);
                if s < best_seq {
                    best_seq = s;
                    pick = i;
                }
            }
        }
        let k = key?;
        for (i, (x, ver)) in group.iter().enumerate() {
            if i != pick {
                heap.push((Reverse(k), Reverse(*x), *ver));
            }
        }
        let p = group[pick].0;
        let cur = lab[p]?;
        if p == bi {
            let mut links = Vec::with_capacity(cur.hops);
            let mut c = p;
            while let Some((q, li)) = lab[c].and_then(|l| l.pred) {
                links.push(li);
                c = q;
            }
            links.reverse();
            return Some(links);
        }
        done[p] = true;
        for &(q, w, li) in &nbrs[p] {
            if done[q] {
                continue;
            }
            let cw = cur.w + w;
            let ch = cur.hops + 1;
            let better = match lab[q] {
                None => true,
                Some(old) => match cw.total_cmp(&old.w) {
                    Ordering::Less => true,
                    Ordering::Greater => false,
                    Ordering::Equal => match ch.cmp(&old.hops) {
                        Ordering::Less => true,
                        Ordering::Greater => false,
                        // Same length: both sequences end in q, so compare the predecessors' sequences.
                        Ordering::Equal => old
                            .pred
                            .is_some_and(|(op, _)| seq_of(&lab, p) < seq_of(&lab, op)),
                    },
                },
            };
            if better {
                let ver = lab[q].map_or(0, |l| l.ver.wrapping_add(1));
                lab[q] = Some(Lab {
                    w: cw,
                    hops: ch,
                    pred: Some((p, li)),
                    ver,
                });
                heap.push((Reverse((W(cw), ch)), Reverse(q), ver));
            }
        }
    }
}

/// \[NEW\] The accepted place with the shortest way from `from` (which counts itself, at 0 m); of places
/// equally far the lowest id. Weights as in `path`. None = `from` is no place of the graph, or no
/// accepted place can be reached.
pub fn nearest_where(
    g: &PlaceGraph,
    from: PlaceId,
    o: &PathOpts,
    accept: impl Fn(&Place) -> bool,
) -> Option<PlaceId> {
    use core::cmp::Reverse;
    use std::collections::BinaryHeap;

    g.place(from).ok()?;
    let accepted: BTreeSet<PlaceId> = g
        .places
        .iter()
        .filter(|p| accept(p))
        .map(|p| p.id)
        .collect();
    let adj = adjacency(g, o);
    let mut dist: BTreeMap<PlaceId, W> = BTreeMap::from([(from, W(0.0))]);
    let mut done: BTreeSet<PlaceId> = BTreeSet::new();
    let mut heap: BinaryHeap<Reverse<(W, PlaceId)>> = BinaryHeap::from([Reverse((W(0.0), from))]);
    let mut best: Option<(W, PlaceId)> = None;
    while let Some(Reverse((w, p))) = heap.pop() {
        // Places as far as the best one are still looked at: a link of 0 m can lead to a lower id.
        if best.is_some_and(|(b, _)| w > b) {
            break;
        }
        if !done.insert(p) {
            continue; // an older, longer entry of a settled place
        }
        if accepted.contains(&p) && best.is_none_or(|(_, b)| p < b) {
            best = Some((w, p));
        }
        for (q, (len, _)) in adj.get(&p).into_iter().flatten() {
            let d = W(w.0 + len);
            if !done.contains(q) && dist.get(q).is_none_or(|old| d < *old) {
                dist.insert(*q, d);
                heap.push(Reverse((d, *q)));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// The full-label reference search path() replaced (kept to prove the order is unchanged).
#[cfg(test)]
pub(crate) fn path_reference(
    g: &PlaceGraph,
    a: PlaceId,
    b: PlaceId,
    o: &PathOpts,
) -> Option<Vec<usize>> {
    if a == b {
        return Some(vec![]);
    }
    let adj = adjacency(g, o);
    if !adj.contains_key(&a) || !adj.contains_key(&b) {
        return None;
    }
    type Label = (f64, usize, Vec<PlaceId>, Vec<usize>);
    let better = |x: &Label, y: &Label| -> bool {
        match x.0.total_cmp(&y.0) {
            core::cmp::Ordering::Less => true,
            core::cmp::Ordering::Greater => false,
            core::cmp::Ordering::Equal => (x.1, &x.2) < (y.1, &y.2),
        }
    };
    let mut best: BTreeMap<PlaceId, Label> = BTreeMap::new();
    best.insert(a, (0.0, 0, vec![a], vec![]));
    let mut done: BTreeSet<PlaceId> = BTreeSet::new();
    loop {
        let mut cur: Option<(PlaceId, Label)> = None;
        for (p, l) in &best {
            if done.contains(p) {
                continue;
            }
            if cur.as_ref().is_none_or(|(_, c)| better(l, c)) {
                cur = Some((*p, l.clone()));
            }
        }
        let (p, lab) = cur?;
        if p == b {
            return Some(lab.3);
        }
        done.insert(p);
        if let Some(ns) = adj.get(&p) {
            for (q, (w, li)) in ns {
                if done.contains(q) {
                    continue;
                }
                let mut seq = lab.2.clone();
                seq.push(*q);
                let mut links = lab.3.clone();
                links.push(*li);
                let cand: Label = (lab.0 + w, lab.1 + 1, seq, links);
                if best.get(q).is_none_or(|old| better(&cand, old)) {
                    best.insert(*q, cand);
                }
            }
        }
    }
}

/// Places of a kind, sorted by id.
pub fn places_of_kind(g: &PlaceGraph, k: PlaceKind) -> Vec<PlaceId> {
    let mut v: Vec<PlaceId> = g
        .places
        .iter()
        .filter(|p| p.kind == k)
        .map(|p| p.id)
        .collect();
    v.sort();
    v
}

/// Set a door's state (Python with_door). False if the door is unknown or the state is not allowed
/// (locking an unlockable door).
pub fn set_door_state(g: &mut PlaceGraph, d: DoorId, s: DoorState) -> bool {
    match g.doors.iter_mut().find(|x| x.id == d) {
        Some(door) if s != DoorState::Locked || door.lockable => {
            door.state = s;
            true
        }
        _ => false,
    }
}

/// Place of an address: a full address -> its hall or room0; a building -> its stairs, hall, yard or room0.
pub fn place_of_address(m: &SiteMap, addr: &Address) -> Option<PlaceId> {
    let base = addr.base_key();
    if addr.flat.is_some() {
        return ["hall", "room0"]
            .iter()
            .find_map(|r| m.get(&format!("{base}.{r}")));
    }
    ["stairs", "hall", "yard", "room0"]
        .iter()
        .find_map(|r| m.get(&format!("{base}.{r}")))
}

/// Whether the place's door on a link can be passed (an opening or an open door).
pub fn can_pass(g: &PlaceGraph, l: &Link) -> bool {
    match l.door_id {
        None => true,
        Some(d) => g
            .doors
            .iter()
            .find(|x| x.id == d)
            .is_none_or(Door::passable),
    }
}
