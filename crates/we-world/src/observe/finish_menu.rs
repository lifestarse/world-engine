use super::*;

impl<S: EventStore> Engine<S> {
    /// Ranks the drafts (w3 3.10): class order of the scene kind, stable inside a class; the cap
    /// keeps the best rows, always keeps one retreat row and (\[NEW\]) the first `ways` leave rows, and
    /// always ends with Wait.
    pub(in super::super) fn finish_menu(
        &self,
        s: &mut Session,
        kind: SceneKind,
        fight: bool,
        ways: usize,
        mut drafts: Vec<Draft>,
    ) -> Vec<MenuItem> {
        if fight {
            // Fight filter (w3 3.10): rows of classes Daily and Other go, except urgent rows,
            // fight rows and the safe verbs (wait, look around, listen, be silent).
            drafts.retain(|d| {
                d.urgent
                    || matches!(d.kind, MenuKind::Fight { .. })
                    || SAFE_VERBS.contains(&d.verb.as_str())
                    || matches!(
                        d.class,
                        MoveClass::Urgent
                            | MoveClass::Retreat
                            | MoveClass::Action
                            | MoveClass::Leave
                            | MoveClass::Speech
                    )
            });
        }
        // Dedupe by (verb, target) (w3 3.10), first row kept.
        let mut keys: Vec<(String, Option<EntityRef>)> = Vec::new();
        drafts.retain(|d| {
            let k = (d.verb.clone(), d.target);
            if keys.contains(&k) {
                false
            } else {
                keys.push(k);
                true
            }
        });
        drafts.sort_by_key(|d| move_rank(kind, d.class));
        let cap = self.cfg.scene.can_max.max(self.cfg.scene.can_min).max(2) - 1;
        if drafts.len() > cap {
            // A way out is never cut: one retreat row and the first leave rows survive the cap.
            let mut retreats = 1;
            let mut leaves = ways.min(cap.saturating_sub(1).max(1));
            let (mut kept, mut rest): (Vec<Draft>, Vec<Draft>) =
                drafts.into_iter().partition(|d| {
                    let left = match d.class {
                        MoveClass::Retreat => &mut retreats,
                        MoveClass::Leave => &mut leaves,
                        _ => return false,
                    };
                    let keep = *left > 0;
                    *left -= usize::from(keep);
                    keep
                });
            rest.truncate(cap.saturating_sub(kept.len()));
            kept.extend(rest);
            drafts = kept;
            drafts.sort_by_key(|d| move_rank(kind, d.class));
        }
        // Pad short menus (w3 3.10 `CAN_MIN`): LookAround, Listen, BeSilent before Wait.
        let min_rows = self.cfg.scene.can_min.saturating_sub(1);
        for v in SAFE_VERBS {
            if drafts.len() >= min_rows {
                break;
            }
            if drafts.iter().any(|d| d.verb == v && d.target.is_none()) {
                continue;
            }
            drafts.push(Draft {
                verb: v.to_string(),
                class: MoveClass::Other,
                target: None,
                target_kind: TargetKind::None,
                cost: CostClass::Moments,
                urgent: false,
                kind: MenuKind::World {
                    verb: v.to_string(),
                    target: None,
                },
            });
        }
        drafts.push(Draft {
            verb: "wait".into(),
            class: MoveClass::Other,
            target: None,
            target_kind: TargetKind::None,
            cost: CostClass::Moments,
            urgent: false,
            kind: MenuKind::Wait,
        });
        let mut menu = Vec::new();
        s.menu.clear();
        for (i, d) in drafts.into_iter().enumerate() {
            let Ok(verb) = VerbKey::new(&d.verb) else {
                continue;
            };
            let id = MoveId(i as u16);
            menu.push(MenuItem {
                id,
                verb,
                class: d.class,
                target: d.target,
                target_kind: d.target_kind,
                cost: d.cost,
                rank: i as u8,
                urgent: d.urgent,
            });
            s.menu.push(MenuEntry { id, kind: d.kind });
        }
        menu
    }

    /// Records that the person of a session decides in a light nobody knows (a gap, once per
    /// site). It belongs to the applied decision (`apply_intent`, `wait_inner`, `defer_inner`),
    /// which the live run and the replay both execute; looking is not an input of the log, so
    /// `build_observation` must not change the world.
    pub(crate) fn note_unknown_light(&mut self, c: ControllerId) {
        let person = self.sessions.get(&c).map(|s| s.person);
        let site = person
            .and_then(|p| self.st.people.get(p))
            .map(|p| p.core.site);
        if let Some(site) = site.filter(|x| self.lux_of(*x, self.st.now).is_none()) {
            self.gap(LUX_GAP, format!("{site:?}: light unknown, shown as dark"));
        }
    }
}
