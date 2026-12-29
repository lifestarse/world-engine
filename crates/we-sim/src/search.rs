//! \[NEW\] Looking for things at a place: the one search of the verb, of a free act and of a scene.
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use we_checks::{CheckCtx, DiceScope, DiceSource, RollKey};
use we_contracts::lump::Bed;
use we_core::id::{ActorId, ItemId, PlaceId};
use we_core::scale::SkillId;
use we_core::time::Instant;
use we_space::items::{stealth_vs_attention, SearchContest, SearchTarget};

/// What a search brought to light, by id: what was hidden there and what lies in the containers he went through.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub items: Vec<ItemId>,
}

/// `who` goes through a place in the light `lux`: hidden things by the contest of `we_space::items` (nobody knows how well
/// they were hidden, so a good look finds them), what lies in open or closed containers there without one. What was
/// found is hidden no more, and he knows what lies in the containers while he stays (`Marks::looked`). A thing in the
/// earth or under stones is not found by looking.
pub fn search_place(
    st: &mut WorldState,
    or: &WorldOracles,
    who: ActorId,
    place: PlaceId,
    lux: f64,
    at: Instant,
) -> Found {
    let sheet = who
        .person()
        .and_then(|p| crate::action::sheet_of(st, or, p, at).ok().flatten());
    let attention = sheet
        .and_then(|s| {
            or.judge
                .compute_target(&s, SkillId::ATTENTION, &CheckCtx::default())
                .ok()
        })
        .map_or(0, |p| i32::from(p.target));
    let dice = DiceSource::new(st.seed, DiceScope::Act);
    let contest = SearchContest {
        dice: &dice,
        key: RollKey::new(("search", who, place, at.minute().0)),
        attention,
        lux,
        stealth: &|_| None,
        advantage: 0,
    };
    // He comes to a thing when nothing on the way to it lies in the earth and he finds what is hidden of it: the thing
    // itself and every container round it.
    let comes_to = |id: ItemId| {
        let mut at = Some(id);
        for _ in 0..=st.items.len() {
            let Some(i) = at else { return true };
            let Some(it) = st.items.get(i) else {
                return false;
            };
            let open = it.lump.as_ref().is_none_or(|l| l.bed == Bed::Open);
            if !open || it.hidden && !stealth_vs_attention(&contest, i) {
                return false;
            }
            at = it.at.container();
        }
        false
    };
    let seen: std::collections::BTreeSet<ItemId> = st
        .items
        .iter()
        .filter(|it| it.hidden || it.at.container().is_some())
        .filter(|it| st.items.place_of(it.id) == Some(place) && comes_to(it.id))
        .map(|it| it.id)
        .collect();
    let (_, found) = st
        .items
        .search(who, SearchTarget::Place(place), &|id| seen.contains(&id));
    let items: Vec<ItemId> = found.into_iter().map(|f| f.item).collect();
    if !items.is_empty() {
        let row = st.marks.looked.entry(who).or_insert((place, Vec::new()));
        if row.0 != place {
            *row = (place, Vec::new());
        }
        row.1.extend(items.iter().copied());
        row.1.sort_unstable();
        row.1.dedup();
    }
    Found { items }
}

/// Things in the containers of `place` that `who` found there and that still lie there, by id.
pub fn known_inside(st: &WorldState, who: ActorId, place: PlaceId) -> Vec<ItemId> {
    match st.marks.looked.get(&who) {
        Some((there, items)) if *there == place => items
            .iter()
            .copied()
            .filter(|i| {
                st.items
                    .get(*i)
                    .is_some_and(|it| !it.hidden && it.at.container().is_some())
                    && st.items.place_of(*i) == Some(place)
            })
            .collect(),
        _ => Vec::new(),
    }
}
