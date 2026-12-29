//! What a scene did to things and the world must know at its end.

use crate::error::LinkResult;
use crate::ids::LinkId;
use crate::registry::Link;
use crate::scene::Scene;
use we_contracts::effect::Effect;
use we_contracts::scales::ItemState;

/// The items link.
pub struct ItemsLink;

impl Link for ItemsLink {
    fn id(&self) -> LinkId {
        LinkId::ItemsActs
    }
    fn scene_end(
        &self,
        s: &mut Scene,
        w: &mut crate::registry::LinkWorld<'_>,
        _l: Option<&we_contracts::scene::SceneLog>,
    ) -> LinkResult<()> {
        // What is left of a sheaf that was shot from (`fight::moment`).
        for it in s.items.values().filter(|x| x.spec == "arrows") {
            if let Some(x) = w.state.items.get_mut(it.id) {
                x.mass_kg = it.mass_kg.min(x.mass_kg);
            }
        }
        for i in std::mem::take(&mut s.consumed) {
            s.effects.push(Effect::ItemState {
                item: i,
                from: None,
                to: ItemState::Broken,
            });
        }
        Ok(())
    }
}
