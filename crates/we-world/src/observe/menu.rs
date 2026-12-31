//! Filters, ranks, caps and pads the draft rows of a menu and stores the finished menu in the session. Also the stores of
//! food a person stands before, and the rows of the menu that name food out of them or out of his hand.

use super::*;
use we_contracts::acts::{ActFrame, RoleFill};
use we_contracts::body::VisibleSign;
use we_contracts::control::{AmountUnit, Frame, Quantity, StoreOf};
use we_contracts::effect::{FoodAt, Party};
use we_contracts::items::ItemAt;
use we_contracts::keys::ClassId;
use we_contracts::larder::{Larder, Lot};
use we_contracts::lump::Lump;
use we_contracts::makeup;
use we_contracts::scales::{FrameSource, PlaceKind, Role};
use we_mind::person::verbs::{is_open, OpenKind};
use we_sim::oracles::{MatterOracle, RoomAir};

/// \[NEW\] How many of the acts his surroundings offer are asked for a menu.
const ACTS_ASKED: usize = 8;
const GIVE: &str = "things_exchange.give";
const SET_FIRE: &str = "el.set_fire";
/// Offered classes that stand in the menu as verbs of the world.
const OWN_ROWS: [&str; 4] = ["ingest", "food.cook", "sleep", "rest"];
/// The mark of what has been through the fire.
const COOKED: &str = "cooked";
/// How long a stretch tells how much gas comes out of food in a store.
const SNIFF_OVER: Span = Span(600_000);
/// The gas of rot that comes out of one piece of a lot in this air, kg/s. None = nobody knows.
pub(crate) fn sniff(laws: &dyn MatterOracle, lot: &Lot, air: &RoomAir) -> Option<f64> {
    let fate = laws.keep_exactly(lot, &[(*air, SNIFF_OVER)]).ok()?;
    let kg = fate.gained.get(ROT_GAS).map_or(0.0, |g| g.kg());
    Some(kg.max(0.0) / SNIFF_OVER.as_seconds_f64() / lot.pieces.max(1.0))
}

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

/// \[NEW\] How far in front a row of the daily life stands: first what answers a strong need, then sleep and work, then what
/// answers a mild one, then all else. The cap of the menu cuts from behind, so whoever is sleepy or hungry finds the way
/// out of it in the menu.
fn daily_weight(verb: &str, needs: &BTreeMap<NeedKey, Band4>) -> u8 {
    let need = match verb {
        "eat" | "cook" | "buy" => Some(NeedKey::Hunger),
        "drink" => Some(NeedKey::Thirst),
        "sleep" => Some(NeedKey::Sleep),
        "rest" => Some(NeedKey::Fatigue),
        _ => None,
    };
    match need.and_then(|n| needs.get(&n)) {
        Some(Band4::Strong | Band4::Severe) => 0,
        _ if matches!(verb, "sleep" | "work" | "buy") => 1,
        Some(Band4::Mild) => 2,
        _ => 5,
    }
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
    /// that of the market while it sells and he finds the wares by eye or by hand.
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
        if (lit || senses.touch > 0.0) && g.place(here).is_some_and(|x| x.kind == PlaceKind::Market)
        {
            let lt = self.st.clock_of(pid).local(now);
            let light = we_sim::lacks::light_at(&self.st, pid);
            if is_open(OpenKind::Shop, lt.minute, lt.day_minutes, None, light) {
                open.push(StoreOf::Market);
            }
        }
        let prices = we_sim::prices::site_prices(&self.st, &self.or, site, now);
        let mut out = Vec::new();
        for whose in open {
            let Some((at, larder)) = self.store_of(pid, whose) else {
                continue;
            };
            // A larder is sorted by spec.
            let mut specs: Vec<&SpecKey> = larder.0.iter().map(|lot| &lot.spec).collect();
            specs.dedup();
            let rows: Vec<(&SpecKey, u32, _)> = (specs.into_iter())
                .filter_map(|spec| {
                    let grams = larder.grams(spec);
                    let no = makeup::spec_no(spec.as_str()).filter(|_| grams > 0)?;
                    Some((spec, grams, no))
                })
                .collect();
            let asked: Vec<&SpecKey> = rows.iter().map(|r| r.0).collect();
            let lots = self.lots_seen(at, &asked, false);
            let there: Vec<_> = lots.iter().flatten().cloned().collect();
            let mut stenches = self.stenches_kg_s(&there, site).into_iter();
            for ((spec, grams, no), lot) in rows.into_iter().zip(lots) {
                let signs = lot.as_ref().map_or_else(Vec::new, |lot| {
                    signs_at_hand(self.lump_signs(pid, spec.as_str(), &lot.lump), lit)
                });
                let kg_s = lot.and_then(|_| stenches.next()).flatten();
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

    /// The gas of rot that comes out of one piece of each food in a store now, kg/s: he sniffs at one. None = nobody knows.
    fn stenches_kg_s(&self, lots: &[Lot], site: SiteId) -> Vec<Option<f64>> {
        let air = we_sim::sky::room_air(&self.st, &self.or, site, None, self.st.now);
        let matter = self.or.matter.as_ref();
        self.lots_smelt(lots, site, &|lot| sniff(matter?.as_ref(), lot, &air?))
    }

    /// The row of a verb of the world done to somebody or something, when its judge lets it.
    pub(super) fn verb_draft(
        &self,
        pid: PersonId,
        verb: &str,
        (shown, target): (EntityRef, TargetRef),
        target_kind: TargetKind,
    ) -> Option<Draft> {
        let ask = crate::dispatch::VerbAsk::of(verb, Some(target.clone()));
        let minutes = self.judge_world_verb(pid, &ask).ok()?;
        Some(Draft {
            verb: verb.to_string(),
            class: move_class(false, None, Some(verb)),
            target: Some(shown),
            target_kind,
            cost: crate::stage::cost_class(f64::from(minutes)),
            urgent: false,
            kind: MenuKind::World {
                verb: verb.to_string(),
                target: Some(target),
            },
        })
    }

    /// \[NEW\] What he can do with each thing on him and before him: take it up, lay it down, put it on, stow it, draw it.
    pub(super) fn item_drafts(
        &self,
        s: &Session,
        pid: PersonId,
        held: &[HeldView],
        things: &[ItemId],
    ) -> Vec<Draft> {
        let (me, now) = (ActorId::Person(pid), self.st.now);
        let mine = held.iter().filter_map(|h| match s.resolve(h.thing.0) {
            Some(HKey::Item(i)) => Some(i),
            _ => None,
        });
        let mut out = Vec::new();
        for item in mine.chain(things.iter().copied()) {
            let Some(h) = s.handle_of(&HKey::Item(item)) else {
                continue;
            };
            let shown = EntityRef::Thing(Handle(h));
            for verb in we_sim::ports::thing_verbs(&self.st, &self.or, me, item, now) {
                let to = (shown, TargetRef::Item(item));
                out.extend(self.verb_draft(pid, verb, to, TargetKind::Item));
            }
        }
        out
    }

    /// \[NEW\] The free acts what he sees offers him (`we_acts::offer`), and to give what he holds to who stands near: only
    /// those the judge of the act itself lets begin.
    pub(super) fn act_drafts(
        &self,
        s: &Session,
        pid: PersonId,
        people: &[(PersonId, EntityRef)],
        held: &[HeldView],
        things: &[ItemId],
    ) -> Vec<Draft> {
        let near: Vec<PersonId> = people.iter().map(|(p, _)| *p).collect();
        let Some(look) = self.look_about(pid, &near, things, None) else {
            return Vec::new();
        };
        let house = self.here_now(pid).filter(|p| {
            let site = self.st.people.get(pid).map(|x| x.core.site);
            site.is_some_and(|s| {
                we_sim::hazards::can_burn_house(&self.st, &self.or, s, *p, self.st.now).is_ok()
            })
        });
        let shown = |t: &TargetRef| match t {
            TargetRef::Actor(ActorId::Person(p)) => {
                let who = people.iter().find(|(o, _)| o == p)?;
                Some((who.1, TargetKind::Person))
            }
            TargetRef::Item(i) => {
                let h = s.handle_of(&HKey::Item(*i))?;
                Some((EntityRef::Thing(Handle(h)), TargetKind::Item))
            }
            // The place itself is asked for only as the house that can burn.
            TargetRef::Place(p) if Some(*p) == house => {
                let h = s.handle_of(&HKey::Place(*p))?;
                Some((EntityRef::Place(Handle(h)), TargetKind::House))
            }
            _ => None,
        };
        let utility = &we_acts::PlainUtility;
        let offered = we_acts::offer(&self.acts.catalog, &look.facts, ACTS_ASKED, utility);
        let new = offered
            .iter()
            .filter(|r| !OWN_ROWS.contains(&r.class.as_str()));
        let mut asked: Vec<ActFrame> = new.map(|row| row.frame()).collect();
        for h in held {
            let Some(HKey::Item(i)) = s.resolve(h.thing.0) else {
                continue;
            };
            for p in &near {
                asked.extend(ClassId::new(GIVE).ok().map(|cls| ActFrame {
                    cls,
                    lemma: None,
                    roles: BTreeMap::from([
                        (Role::Patient, RoleFill::Entity(TargetRef::Item(i))),
                        (
                            Role::Recipient,
                            RoleFill::Entity(TargetRef::Actor(ActorId::Person(*p))),
                        ),
                    ]),
                    unbound: Vec::new(),
                    source: FrameSource::Menu,
                }));
            }
        }
        if let (Some(p), Ok(cls)) = (house, ClassId::new(SET_FIRE)) {
            asked.push(ActFrame {
                cls,
                lemma: None,
                roles: BTreeMap::from([(Role::Patient, RoleFill::Entity(TargetRef::Place(p)))]),
                unbound: Vec::new(),
                source: FrameSource::Menu,
            });
        }
        let mut out: Vec<Draft> = Vec::new();
        for af in asked {
            let mut roles = BTreeMap::new();
            let mut target = None;
            for (role, fill) in &af.roles {
                let RoleFill::Entity(t) = fill else { continue };
                let Some((who, kind)) = shown(t) else {
                    continue;
                };
                roles.insert(*role, who);
                if target.is_none() || *role == Role::Recipient {
                    target = Some((who, kind));
                }
            }
            if roles.len() != af.roles.len() {
                continue;
            }
            // Of rows for the same verb and target the first is kept, and of one verb no more than a menu has room for
            // (`finish_menu`): what would be cut is not judged. Who stands in a crowd could give his bread to everybody.
            let same = out.iter().filter(|d| d.verb == af.cls.as_str());
            let known = target.map(|t| t.0);
            if same.clone().any(|d| d.target == known)
                || same.filter(|d| !is_grave(d)).count() >= self.lesser_rows()
            {
                continue;
            }
            let Ok(seconds) = self.judge_free(pid, &look, &af) else {
                continue;
            };
            let verb = af.cls.as_str().to_string();
            out.push(Draft {
                class: move_class(false, None, Some(&verb)),
                verb,
                target: target.map(|t| t.0),
                target_kind: target.map_or(TargetKind::None, |t| t.1),
                cost: crate::stage::cost_class(seconds / 60.0),
                urgent: false,
                kind: MenuKind::Free {
                    frame: Frame {
                        class: af.cls,
                        roles,
                        amount: None,
                        topic: None,
                        due_days: None,
                    },
                },
            });
        }
        out
    }

    /// \[NEW\] In a scene nobody dresses by himself: a row for each piece of clothing he has on him, to put it on or to take
    /// it off, when the judge of the act lets him. The words are those of the menu outside a scene. The warmest comes first:
    /// that one to put on and that one to take off stand with the daily acts, the others give way when the menu is full.
    pub(super) fn dress_drafts(
        &self,
        s: &mut Session,
        pid: PersonId,
        run: &crate::scene::SceneRun,
    ) -> Vec<Draft> {
        let mut clothes: Vec<(f64, ItemId, bool)> = self
            .st
            .items
            .on(ActorId::Person(pid))
            .into_iter()
            .filter_map(|it| {
                let g = we_sim::clothes::garment(it.spec.as_str()).filter(|g| !g.bed)?;
                let worn =
                    matches!(&it.at, ItemAt::Person { slot, .. } if *slot == PersonSlot::Worn);
                Some((g.clo, it.id, worn))
            })
            .collect();
        clothes.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        if clothes.is_empty() {
            return Vec::new();
        }
        let ids: Vec<ItemId> = clothes.iter().map(|(_, id, _)| *id).collect();
        let Some(look) = self.look_about(pid, &[], &ids, Some(run)) else {
            return Vec::new();
        };
        let mut out: Vec<Draft> = Vec::new();
        for (_, id, worn) in clothes {
            let (verb, cls) = if worn {
                ("take_off", "undress")
            } else {
                ("put_on", "dress")
            };
            let Ok(cls) = ClassId::new(cls) else { continue };
            let af = ActFrame {
                cls: cls.clone(),
                lemma: None,
                roles: BTreeMap::from([(Role::Patient, RoleFill::Entity(TargetRef::Item(id)))]),
                unbound: Vec::new(),
                source: FrameSource::Menu,
            };
            let Ok(seconds) = self.judge_free(pid, &look, &af) else {
                continue;
            };
            let thing = EntityRef::Thing(Handle(s.handle(HKey::Item(id))));
            let class = if out.iter().any(|d| d.verb == verb) {
                move_class(false, None, Some(verb))
            } else {
                MoveClass::Daily
            };
            out.push(Draft {
                verb: verb.to_string(),
                class,
                target: Some(thing),
                target_kind: TargetKind::Item,
                cost: crate::stage::cost_class(seconds / 60.0),
                urgent: false,
                kind: MenuKind::Free {
                    frame: Frame {
                        class: cls,
                        roles: BTreeMap::from([(Role::Patient, thing)]),
                        amount: None,
                        topic: None,
                        due_days: None,
                    },
                },
            });
        }
        out
    }

    /// \[NEW\] A row for a piece of each ware the shop of his settlement has and he can pay, the dearest last. They are done
    /// as free acts that name the ware (`buy_thing`).
    pub(super) fn shop_drafts(&self, pid: PersonId) -> Vec<Draft> {
        use crate::dispatch::VerbAsk;
        use we_mind::person::trades;
        let Some(site) = self.st.people.get(pid).map(|p| p.core.site) else {
            return Vec::new();
        };
        let Some(prices) = we_sim::prices::site_prices(&self.st, &self.or, site, self.st.now)
        else {
            return Vec::new();
        };
        let cash = we_sim::household::pooled_econ(&self.st, pid).map_or(0, |e| e.wallet.cash.0);
        let mut rows: Vec<(i64, &str)> = trades::wares()
            .keys()
            .map(|spec| spec.as_str())
            .filter(|spec| we_sim::wares::on_sale(&self.st, site, spec) > 0)
            .filter_map(|spec| Some((trades::ware_price(spec, 1, prices).ok()?.0, spec)))
            .filter(|(due, _)| *due <= cash)
            .collect();
        rows.sort_unstable();
        // The shop is open for all of them or for none.
        let Some((_, first)) = rows.first() else {
            return Vec::new();
        };
        let ask = VerbAsk {
            verb: "buy",
            args: Some(serde_json::json!({ "good": first, "count": 1 })),
            ..VerbAsk::default()
        };
        let Ok(minutes) = self.judge_world_verb(pid, &ask) else {
            return Vec::new();
        };
        rows.into_iter()
            .filter_map(|(_, spec)| {
                Some(Draft {
                    verb: format!("buy.{spec}"),
                    class: move_class(false, None, Some("buy")),
                    target: None,
                    target_kind: TargetKind::None,
                    cost: crate::stage::cost_class(f64::from(minutes)),
                    urgent: false,
                    kind: MenuKind::Free {
                        frame: Frame {
                            class: ClassId::new("things_exchange.buy").ok()?,
                            roles: BTreeMap::new(),
                            amount: Some(Quantity {
                                n: 1,
                                unit: AmountUnit::Count,
                                good: Some(we_contracts::keys::GoodId::new(spec).ok()?),
                            }),
                            topic: None,
                            due_days: None,
                        },
                    },
                })
            })
            .collect()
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
                || we_sim::marks::held_fast(&self.st, pid, self.st.now).is_some()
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
        let mut raw = false;
        let (class, fits): (&str, fn(&str, bool) -> bool) = match verb {
            "eat" => {
                // Who never cooks eats the grain as it is.
                raw = we_sim::action::eats_raw(&self.st, &self.or, pid);
                let room = we_sim::effects::meal_room_kcal(&self.st, &self.or, pid, self.st.now);
                // Below this the act itself says that he is sated.
                if room.is_some_and(|kcal| !(kcal >= 1.0)) {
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
                    return Vec::new();
                }
                ("food.cook", to_cook)
            }
            _ => return Vec::new(),
        };
        let cooked = |l: &Lump| raw || l.has(COOKED);
        let cls = ClassId::new(class).ok();
        // For what is in his hand the judge of the act itself is asked, as for every act his surroundings offer; for a
        // store `we_sim::action::menu` has asked the judge of the verb.
        let lets = |i: ItemId| {
            let look = self.look_about(pid, &[], &[i], None)?;
            let af = ActFrame {
                cls: cls.clone()?,
                lemma: None,
                roles: BTreeMap::from([(Role::Patient, RoleFill::Entity(TargetRef::Item(i)))]),
                unbound: Vec::new(),
                source: FrameSource::Menu,
            };
            self.judge_free(pid, &look, &af).ok()
        };
        let in_hand = held.iter().filter_map(|h| {
            let Some(HKey::Item(i)) = s.resolve(h.thing.0) else {
                return None;
            };
            let done = self.st.items.get(i)?.lump.as_ref().is_some_and(cooked);
            let fit = fits(h.what.as_str(), done) && lets(i).is_some();
            fit.then(|| (foulness(&h.signs, h.smell), h.thing))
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

    /// How many rows that are not grave a menu holds at most, beside its last one, "wait".
    fn lesser_rows(&self) -> usize {
        self.cfg.scene.can_max.max(self.cfg.scene.can_min).max(2) - 1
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
        needs: &BTreeMap<NeedKey, Band4>,
        mut drafts: Vec<Draft>,
    ) -> Vec<MenuItem> {
        if kind == SceneKind::Daily {
            for d in drafts.iter_mut() {
                if d.target.is_none() && matches!(d.verb.as_str(), "sleep" | "work") {
                    d.class = MoveClass::Daily;
                }
            }
        }
        let place = |d: &Draft| {
            let aside = foe.is_some()
                && d.verb == "strike"
                && matches!(d.kind, MenuKind::Fight { target: Some(t), .. } if Some(t) != foe);
            let last = match d.class {
                _ if aside => u8::MAX,
                MoveClass::Daily if kind == SceneKind::Daily => daily_weight(&d.verb, needs),
                _ => weight(d),
            };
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
        // What his life hangs on stands in the menu whatever its length, and the lesser rows share the room it leaves. Of those
        // he could speak to only the first counts so (`build_observation` puts whom he fought first).
        let mut spoken = false;
        let (grave, mut drafts): (Vec<Draft>, Vec<Draft>) = drafts.into_iter().partition(|d| {
            let first_talk = matches!(d.verb.as_str(), "talk" | "meet") && !spoken;
            spoken |= first_talk;
            is_grave(d) || first_talk
        });
        // One of them, the way out, stands beside whatever is grave.
        let cap = self.lesser_rows().saturating_sub(grave.len()).max(1);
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
            kept.truncate(cap);
            rest.truncate(cap - kept.len());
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
