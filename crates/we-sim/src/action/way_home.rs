use super::*;

/// \[NEW\] The place an NPC goes to at `at` for what is done at home (sleep, meals, washing, rest),
/// wherever it stands: its roof (`roof_of`). It is the way back of who ran out of a lost or burning
/// home, once the fire is out or the place graph names the new dwelling. None = it is there already, has no
/// roof that stands (it stays where it is), never had a home place, or is not free to go.
pub(crate) fn way_home(st: &WorldState, pid: PersonId, at: Instant) -> Option<PlaceId> {
    let p = st
        .people
        .get(pid)
        .filter(|p| goes_about(p) && !crate::law::in_custody(st, pid))?;
    let here = st.whereabouts.place_of(ActorId::Person(pid))?;
    p.ext.home?;
    roof_of(st, pid, at).filter(|h| *h != here)
}
