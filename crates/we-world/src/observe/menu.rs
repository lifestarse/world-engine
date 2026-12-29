//! Filters, ranks, caps and pads the draft rows of a menu and stores the finished menu in the session. Also the stores of
//! food a person stands before, and the rows of the menu that name food out of them or out of his hand.

use super::*;
use we_contracts::body::VisibleSign;
use we_contracts::control::{AmountUnit, Frame, Quantity, StoreOf};
use we_contracts::effect::{FoodAt, Party};
use we_contracts::keys::ClassId;
use we_contracts::larder::Larder;
use we_contracts::lump::Lump;
use we_contracts::makeup;
use we_contracts::scales::{PlaceKind, Role};
use we_mind::person::verbs::{is_open, OpenKind};

/// The mark of what has been through the fire.
const COOKED: &str = "cooked";
/// How long a stretch tells how much gas comes out of food in a store.
const SNIFF_OVER: Span = Span(600_000);
/// The price of a store is that of so much.
const PRICED_G: u32 = 1000;

/// How bad food looks and smells to who is about to eat it, 0 = not at all.
pub(crate) fn foulness(signs: &[VisibleSign], smell: Option<Band4>) -> u8 {
    let smells = match smell {
        None | Some(Band4::None) => 0,
        Some(Band4::Mild) => 1,
        Some(Band4::Strong) => 2,
        Some(Band4::Severe) => 3,
    };
    smells + 2 * u8::from(signs.contains(&VisibleSign::Rotting))
}

/// Whether a thing of this spec is eaten as it is.
fn eaten_now(spec: &str, cooked: bool) -> bool {
    let edible = |f: &we_acts_material::food::data::FoodDef| f.has("edible");
    let foods = &we_acts_material::food::data().foods;
    foods.get(spec).is_some_and(edible) && (cooked || makeup::of(spec).is_some_and(|r| r.ready))
}

/// Whether a thing of this spec waits for the fire.
fn to_cook(spec: &str, cooked: bool) -> bool {
    let foods = &we_acts_material::food::data().foods;
    let raw = !cooked && makeup::of(spec).is_some_and(|r| !r.ready);
    raw && foods
        .get(spec)
        .is_some_and(|f| f.has("cookable") && f.cook.is_some())
}

/// A row the menu never loses: the moves of the fight, arms into the hand, whatever is urgent, the care of wounds, the call
/// for help, letting go of whom he holds.
fn is_grave(d: &Draft) -> bool {
    d.urgent
        || matches!(d.kind, MenuKind::Fight { .. })
        || (d.verb == "draw" && d.class == MoveClass::Action)
        || matches!(
            d.verb.as_str(),
            "bandage"
                | "tourniquet"
                | "press_wound"
                | "press"
                | "tend"
                | "seek_care"
                | "call_for_help"
                | "release"
                | "bury"
        )
}

/// The order inside a class: free of a hold, the blow, arms, wounds, then all else.
fn weight(d: &Draft) -> u8 {
    match d.verb.as_str() {
        "escape" | "break_free" => 0,
        "strike" => 1,
        "draw" => 2,
        "bandage" | "tourniquet" | "press_wound" | "press" => 3,
        "seek_care" | "tend" | "call_for_help" => 4,
        _ => 5,
    }
}

impl<S: EventStore> Engine<S> {
    /// Who keeps the larder a person eats from.
    fn purse_of(&self, pid: PersonId) -> PersonId {
        we_sim::household::purse_head(&self.st, pid).unwrap_or(pid)
    }

    /// The store a person means by his own or by the market of his settlement.
    fn store_of(&self, pid: PersonId, whose: StoreOf) -> Option<(FoodAt, &Larder)> {
        match whose {
            StoreOf::Home => {
                let purse = self.purse_of(pid);
                let larder = &self.st.people.get(purse)?.econ.larder;
                Some((FoodAt::Of(Party::Person(purse)), larder))
            }
            StoreOf::Market => {
                let site = self.st.people.get(pid)?.core.site;
                let larder = &self.st.sites.get(site)?.market.larder;
                Some((FoodAt::Market(site), larder))
            }
        }
    }

    /// The food a person stands before: his own in the dwelling where it is kept, or anywhere when he has no home, and
    /// that of the market while it sells and there is light to see it.
    pub(super) fn stores_view(
        &self,
        s: &mut Session,
        pid: PersonId,
        here: PlaceId,
    ) -> Vec<StoreView> {
        let Some(senses) = self.waking_senses(pid) else {
            return Vec::new();
        };
        let Some(p) = self.st.people.get(pid) else {
            return Vec::new();
        };
        let (site, now) = (p.core.site, self.st.now);
        let Some(g) = self.graphs.get(&site) else {
            return Vec::new();
        };
        let lit = lit_at_hand(&senses, self.lux_at(site, Some(here)));
        let purse = self.purse_of(pid);
        let homeless = self
            .st
            .people
            .get(purse)
            .is_some_and(|h| h.ext.address.is_none() || h.ext.displaced.is_some());
        let mut open = Vec::new();
        if homeless || g.home_of.get(&purse) == Some(&here) {
            open.push(StoreOf::Home);
        }
        if lit && g.place(here).is_some_and(|x| x.kind == PlaceKind::Market) {
            let lt = self.st.clock_of(pid).local(now);
            let week = we_sim::time::week_calendar(self.st.seed);
            if is_open(
                OpenKind::Shop,
                lt.minute,
                lt.day_minutes,
                None,
                &week,
                lt.day,
            ) {
                open.push(StoreOf::Market);
            }
        }
        let prices = we_sim::prices::site_prices(&self.st, &self.or, site, now);
        let mut out = Vec::new();
        for whose in open {
            let Some((at, larder)) = self.store_of(pid, whose) else {
                continue;
            };
            let mut last: Option<&SpecKey> = None;
            // A larder is sorted by spec.
            for spec in larder.0.iter().map(|lot| &lot.spec) {
                if last == Some(spec) {
                    continue;
                }
                last = Some(spec);
                let grams = larder.grams(spec);
                let Some(no) = makeup::spec_no(spec.as_str()).filter(|_| grams > 0) else {
                    continue;
                };
                let lot = self.lot_seen(at, spec, false);
                let signs = lot.as_ref().map_or_else(Vec::new, |lot| {
                    signs_at_hand(self.lump_signs(pid, spec.as_str(), &lot.lump), lit)
                });
                let kg_s = lot.and_then(|lot| {
                    self.lot_smelt(&lot, site, || self.lot_stench_kg_s(&lot, site))
                });
                let smell =
                    kg_s.and_then(|x| rot_band(x / plume_m3_s(AT_NOSE_M, CALM_M_S), &senses));
                let price = match whose {
                    StoreOf::Home => None,
                    StoreOf::Market => prices
                        .and_then(|p| we_mind::person::money::food_price(spec, PRICED_G, p).ok()),
                };
                out.push(StoreView {
                    thing: Handle(s.handle(HKey::Lot { at, no })),
                    whose,
                    spec: spec.clone(),
                    grams,
                    price,
                    signs,
                    smell,
                });
            }
        }
        out
    }

    /// The gas of rot that comes out of one piece of the food in a store now, kg/s: he sniffs at one. None = nobody knows.
    fn lot_stench_kg_s(&self, lot: &we_contracts::larder::Lot, site: SiteId) -> Option<f64> {
        let air = we_sim::sky::room_air(&self.st, &self.or, site, self.st.now)?;
        let matter = self.or.matter.as_ref()?;
        let fate = matter.keep_exactly(lot, &[(air, SNIFF_OVER)]).ok()?;
        let kg = fate.gained.get(ROT_GAS).map_or(0.0, |g| g.kg());
        Some(kg.max(0.0) / SNIFF_OVER.as_seconds_f64() / lot.pieces.max(1.0))
    }

    /// The rows of a verb that name food by its handle: the best thing to eat, the best thing to put over the fire that
    /// burns here, or one row for a piece of each ware he can pay. They are done as free acts.
    pub(super) fn food_drafts(
        &self,
        s: &Session,
        pid: PersonId,
        here: PlaceId,
        verb: &str,
        cost: CostClass,
        stores: &[StoreView],
        held: &[HeldView],
    ) -> Vec<Draft> {
        let row = |class: &str, thing: Handle, grams: Option<u32>| {
            let target = EntityRef::Thing(thing);
            Some(Draft {
                verb: verb.to_string(),
                class: move_class(false, None, Some(verb)),
                target: Some(target),
                target_kind: TargetKind::Item,
                cost,
                urgent: false,
                kind: MenuKind::Free {
                    frame: Frame {
                        class: ClassId::new(class).ok()?,
                        roles: BTreeMap::from([(Role::Patient, target)]),
                        amount: grams.map(|n| Quantity {
                            n,
                            unit: AmountUnit::Gram,
                            good: None,
                        }),
                        topic: None,
                        due_days: None,
                    },
                },
            })
        };
        if verb == "buy" {
            if we_sim::law::in_custody(&self.st, pid)
                || we_sim::marks::held_fast(&self.st, pid).is_some()
            {
                return Vec::new();
            }
            let cash = we_sim::household::pooled_econ(&self.st, pid).map_or(0, |e| e.wallet.cash.0);
            // A short menu keeps the first ware: that is the piece that costs least.
            let mut rows: Vec<(i64, Draft)> = stores
                .iter()
                .filter_map(|w| {
                    let piece = makeup::of(w.spec.as_str())
                        .and_then(|r| r.unit_kg)
                        .map_or(PRICED_G, |kg| (kg * 1000.0).round().max(1.0) as u32);
                    let grams = piece.min(w.grams);
                    let per = i64::from(PRICED_G);
                    let due = (w.price?.0.saturating_mul(i64::from(grams)) + per - 1) / per;
                    row("things_exchange.buy", w.thing, Some(grams))
                        .filter(|_| due <= cash)
                        .map(|d| (due, d))
                })
                .collect();
            rows.sort_by_key(|(due, _)| *due);
            return rows.into_iter().map(|(_, d)| d).collect();
        }
        let (class, fits): (&str, fn(&str, bool) -> bool) = match verb {
            "eat" => {
                let room = we_sim::effects::meal_room_kcal(&self.st, &self.or, pid, self.st.now);
                if room.is_some_and(|kcal| !(kcal > 0.0)) {
                    return Vec::new();
                }
                ("food.eat", eaten_now)
            }
            "cook" => {
                // Without a fire here the verb of the world takes the hearth of his home.
                let hot = self.fire_seen(here).is_some_and(|f| {
                    f.signs
                        .iter()
                        .any(|v| matches!(v, VisibleSign::Burning | VisibleSign::Embers))
                });
                if !hot {
                    // The hearth of his home cooks what lies in store there: what he has in the hand he lays in first.
                    let home = FoodAt::Of(Party::Person(self.purse_of(pid)));
                    if self.store_out_of_reach(pid, home).is_some() {
                        return Vec::new();
                    }
                    let raw = held.iter().find(|h| {
                        let Some(HKey::Item(i)) = s.resolve(h.thing.0) else {
                            return false;
                        };
                        let lump = self.st.items.get(i).and_then(|it| it.lump.as_ref());
                        lump.is_some_and(|l| to_cook(h.what.as_str(), l.has(COOKED)))
                    });
                    let lay = raw.and_then(|h| row("food.store", h.thing, None));
                    return lay
                        .map(|d| Draft {
                            verb: "put_in".to_string(),
                            ..d
                        })
                        .into_iter()
                        .collect();
                }
                ("food.cook", to_cook)
            }
            _ => return Vec::new(),
        };
        let cooked = |l: &Lump| l.has(COOKED);
        let in_hand = held.iter().filter_map(|h| {
            let Some(HKey::Item(i)) = s.resolve(h.thing.0) else {
                return None;
            };
            let done = self.st.items.get(i)?.lump.as_ref().is_some_and(cooked);
            fits(h.what.as_str(), done).then(|| (foulness(&h.signs, h.smell), h.thing))
        });
        let own = stores.iter().filter(|w| w.whose == StoreOf::Home);
        let in_store = own.filter_map(|w| {
            let (_, larder) = self.store_of(pid, StoreOf::Home)?;
            // The one he gets when he takes it for this.
            let lot = larder.first(&w.spec, verb == "cook")?;
            fits(w.spec.as_str(), cooked(&lot.lump)).then(|| (foulness(&w.signs, w.smell), w.thing))
        });
        let best = in_hand.chain(in_store).min_by_key(|(foul, _)| *foul);
        best.and_then(|(_, thing)| row(class, thing, None))
            .into_iter()
            .collect()
    }

    /// Ranks the drafts (w3 3.10): class order of the scene kind, inside a class by `weight`; the cap
    /// never touches the rows of `is_grave`, of the others it keeps the best, always keeps one retreat row, (\[NEW\]) the first `ways` leave rows and, when there
    /// is room for it, the nearest journey, and
    /// always ends with Wait. `foe`: whom he fights; a blow at anybody else stands behind the other moves of its class.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_menu(
        &self,
        s: &mut Session,
        kind: SceneKind,
        fight: bool,
        ways: usize,
        foe: Option<ActorId>,
        mut drafts: Vec<Draft>,
    ) -> Vec<MenuItem> {
        let place = |d: &Draft| {
            let aside = foe.is_some()
                && d.verb == "strike"
                && matches!(d.kind, MenuKind::Fight { target: Some(t), .. } if Some(t) != foe);
            let last = if aside { u8::MAX } else { weight(d) };
            (move_rank(kind, d.class), last)
        };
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
        drafts.sort_by_key(place);
        // The cap is for the lesser rows: what his life hangs on stands in the menu whatever its length. Of those he could
        // speak to only the first counts so (`build_observation` puts whom he fought first).
        let mut spoken = false;
        let (grave, mut drafts): (Vec<Draft>, Vec<Draft>) = drafts.into_iter().partition(|d| {
            let first_talk = matches!(d.verb.as_str(), "talk" | "meet") && !spoken;
            spoken |= first_talk;
            is_grave(d) || first_talk
        });
        let cap = self.cfg.scene.can_max.max(self.cfg.scene.can_min).max(2) - 1;
        if drafts.len() > cap {
            // A way out is never cut: one retreat row and the first leave rows survive the cap.
            let mut retreats = 1;
            let mut leaves = ways.min(cap.saturating_sub(1).max(1));
            // The settlements cut from the menu keep their names and handles, and a free act reaches them.
            let mut far = usize::from(cap > ways + 2);
            let (mut kept, mut rest): (Vec<Draft>, Vec<Draft>) =
                drafts.into_iter().partition(|d| {
                    if matches!(d.kind, MenuKind::Travel { .. }) {
                        let keep = far > 0;
                        far -= usize::from(keep);
                        return keep;
                    }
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
        }
        drafts.extend(grave);
        drafts.sort_by_key(place);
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
                rank: u8::try_from(i).unwrap_or(u8::MAX),
                urgent: d.urgent,
            });
            s.menu.push(MenuEntry { id, kind: d.kind });
        }
        menu
    }
}
