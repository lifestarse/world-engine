//! Judging a frame: delegation, roles, species and preconditions, with the verdict methods and the reach and key lookups.

use super::*;

/// Judge a frame.
pub fn judge(f: &XFrame, x: &XFacts) -> XVerdict {
    let c = class(f.cls);
    let me = x.actor;
    // Delegates first.
    let pperson = f.patient.iter().find_map(|e| {
        if let XEnt::Person(a) = e {
            Some(*a)
        } else {
            None
        }
    });
    let pdoor = f.patient.iter().find_map(|e| {
        if let XEnt::Door(d) = e {
            Some(*d)
        } else {
            None
        }
    });
    if f.cls == XCls::Tie {
        if let Some(p) = pperson {
            return XVerdict {
                delegate: Some(Delegate::new(
                    Subsystem::Link,
                    "bind_prisoner",
                    Some(Ent::Actor(p)),
                    TargetKind::Person,
                )),
                ..XVerdict::yes()
            };
        }
    }
    if f.cls == XCls::Break {
        if let Some(d) = pdoor {
            return XVerdict {
                delegate: Some(Delegate::new(
                    Subsystem::Body,
                    "kick_door",
                    Some(Ent::Door(d)),
                    TargetKind::Door,
                )),
                ..XVerdict::yes()
            };
        }
    }
    if f.cls == XCls::Buy && matches!(f.source, None | Some(XEnt::Place(_))) && !x.present_sellers {
        return XVerdict {
            delegate: Some(Delegate::new(
                Subsystem::Shop,
                "buy",
                x.place.map(Ent::Place),
                TargetKind::Place,
            )),
            ..XVerdict::yes()
        };
    }
    if f.cls == XCls::Pay
        && f.recipient.is_empty()
        && x.rent_place
        && !x.debts.iter().any(|d| d.debtor == me && d.good.is_none())
    {
        return XVerdict {
            delegate: Some(Delegate::new(
                Subsystem::Person,
                "pay_rent",
                x.place.map(Ent::Place),
                TargetKind::Place,
            )),
            ..XVerdict::yes()
        };
    }
    // Roles.
    if c.need_patient && f.patient.is_empty() {
        return XVerdict::no(XReason::NoPatient);
    }
    for e in &f.patient {
        if let Some(r) = unresolved(f.cls, e, x) {
            return XVerdict::no(r);
        }
        if !patient_kind_ok(f.cls, e) {
            return XVerdict::no(XReason::WrongPatient);
        }
    }
    // What is asked for in return in a barter.
    if f.material.as_ref().is_some_and(XEnt::counted_food) {
        return XVerdict::no(XReason::WrongPatient);
    }
    if let Some(r) = destination_refusal(f, x) {
        return XVerdict::no(r);
    }
    // Species gate.
    if !x.awake {
        return XVerdict::no(XReason::Asleep);
    }
    let grasp = c
        .pre
        .iter()
        .any(|p| matches!(p, XPre::Grasp | XPre::Hands2 | XPre::Fine));
    if grasp && x.species.hands == 0 && !x.species.mouth {
        return XVerdict::no(XReason::NoGrasp);
    }
    if c.pre.contains(&XPre::Hands2) && x.species.hands < 2 {
        return XVerdict::no(XReason::NoHands);
    }
    if c.pre.contains(&XPre::Fine) && (x.species.hands == 0 || !x.species.fine) {
        return XVerdict::no(XReason::NoFine);
    }
    if c.pre.contains(&XPre::Speech) && !x.species.speech {
        return XVerdict::no(XReason::NoSpeech);
    }
    if c.pre.contains(&XPre::Trade) && !x.species.trade {
        return XVerdict::no(XReason::NoTrade);
    }
    let mut v = XVerdict::yes();
    for p in c.pre {
        if let Some(r) = pre(*p, f, x, &mut v) {
            return XVerdict::no(r);
        }
    }
    v.check = check_of(f, x, &mut v.manner);
    v.offences = offences_of(f, x, &v);
    v
}

pub(super) fn amount(f: &XFrame) -> u32 {
    f.amount.unwrap_or(1).max(1)
}

pub(super) fn pre(p: XPre, f: &XFrame, x: &XFacts, v: &mut XVerdict) -> Option<XReason> {
    use XPre as P;
    use XReason as R;
    let me = x.actor;
    let items: Vec<(ItemId, &XItem)> = f
        .items()
        .into_iter()
        .filter_map(|i| x.items.get(&i).map(|it| (i, it)))
        .collect();
    let door = f.patient.iter().find_map(|e| {
        if let XEnt::Door(d) = e {
            x.doors.get(d).map(|dd| (*d, dd))
        } else {
            None
        }
    });
    let container = items.iter().find(|(_, it)| it.is_container()).copied();
    let other = the_other(f);
    let mouth_only = x.species.hands == 0 && x.species.mouth;
    match p {
        P::Grasp | P::Hands2 | P::Fine | P::Speech | P::Trade => None,
        P::Seen => items.iter().any(|(i, _)| !x.knows(*i)).then_some(R::Unseen),
        P::Reach => {
            if door.is_some() {
                return None;
            }
            items
                .iter()
                .any(|(_, it)| !reach(x, it))
                .then_some(R::OutOfReach)
        }
        P::ReachOrHand => items
            .iter()
            .any(|(i, it)| !reach(x, it) && !x.carried(*i))
            .then_some(R::OutOfReach),
        P::Holdable => {
            for (_, it) in &items {
                if mouth_only && size_rank(it.size) > 2 {
                    return Some(R::TooBigForMouth);
                }
                if !x.can_hold(me, it) && !(it.slot == Slot::Hand && it.holder == Ent::Actor(me)) {
                    return Some(R::CannotHold);
                }
            }
            None
        }
        P::NotInOthersHands => items
            .iter()
            .any(|(_, it)| {
                matches!(it.slot, Slot::Hand | Slot::Worn)
                    && matches!(it.holder, Ent::Actor(a) if a != me && x.present.contains(&a))
            })
            .then_some(R::InOthersHands),
        P::ContainerOpen => {
            for (_, it) in &items {
                if let Ent::Item(c) = it.holder {
                    if x.is_locked(c) {
                        return Some(R::Locked);
                    }
                }
            }
            if let Some(XEnt::Item(d)) = &f.destination {
                if x.is_locked(*d) {
                    return Some(R::Locked);
                }
            }
            None
        }
        P::InHand => items
            .iter()
            .any(|(_, it)| !(it.slot == Slot::Hand && it.holder == Ent::Actor(me)))
            .then_some(R::NotInHand),
        P::ReachDest => match &f.destination {
            Some(XEnt::Item(d)) => x
                .items
                .get(d)
                .is_none_or(|it| !reach(x, it))
                .then_some(R::OutOfReach),
            Some(XEnt::OwnBag) => None,
            _ => Some(R::WrongDestination),
        },
        P::Fits => match &f.destination {
            Some(XEnt::OwnBag) => items
                .iter()
                .any(|(_, it)| size_rank(it.size) >= 3)
                .then_some(R::DoesNotFit),
            Some(XEnt::Item(d)) => {
                let Some(dc) = x.items.get(d) else {
                    return Some(R::NoSuch);
                };
                if !dc.is_container() {
                    return Some(R::NotContainer);
                }
                let holds = dc.container.map_or(ItemSize::Small, |s| s.holds);
                items
                    .iter()
                    .any(|(_, it)| size_rank(it.size) > size_rank(Some(holds)))
                    .then_some(R::DoesNotFit)
            }
            _ => Some(R::WrongDestination),
        },
        P::InContainer => {
            let src = match &f.source {
                Some(XEnt::Item(c)) => Some(Ent::Item(*c)),
                Some(XEnt::OwnBag) => None,
                _ => None,
            };
            let ok = items.iter().all(|(_, it)| match &src {
                Some(s) => it.holder == *s,
                None => it.slot == Slot::Bag || matches!(it.holder, Ent::Item(_)),
            });
            (!ok).then_some(R::NotInside)
        }
        P::Openable => match (door, container) {
            (Some(_), _) => None,
            (None, Some((_, it))) => {
                (!it.container.is_none_or(|s| s.openable)).then_some(R::NotOpenable)
            }
            _ => Some(R::NotOpenable),
        },
        P::NotLocked => match (door, container) {
            (Some((_, d)), _) => (d.state == DoorState::Locked).then_some(R::Locked),
            (None, Some((i, _))) => x.is_locked(i).then_some(R::Locked),
            _ => None,
        },
        P::IsOpen => match (door, container) {
            (Some((_, d)), _) => (d.state != DoorState::Open).then_some(R::AlreadyClosed),
            (None, Some((i, _))) => (!x.is_open(i)).then_some(R::AlreadyClosed),
            _ => None,
        },
        P::Lockable => match (door, container) {
            (Some((_, d)), _) => (!d.lockable).then_some(R::NoLock),
            (None, Some((_, it))) => {
                (!it.container.is_some_and(|s| s.lockable)).then_some(R::NoLock)
            }
            _ => Some(R::NoLock),
        },
        P::IsClosed => match (door, container) {
            (Some((_, d)), _) => match d.state {
                DoorState::Locked => Some(R::AlreadyLocked),
                DoorState::Open => Some(R::AlreadyOpen),
                DoorState::Closed => None,
            },
            (None, Some((i, _))) => {
                if x.is_locked(i) {
                    Some(R::AlreadyLocked)
                } else {
                    None
                }
            }
            _ => None,
        },
        P::KeyOrInside => {
            let (target, inside) = match (door, container) {
                (Some((d, dd)), _) => (Ent::Door(d), dd.inside),
                (None, Some((i, _))) => (Ent::Item(i), false),
                _ => return Some(R::NoKey),
            };
            if inside {
                return None;
            }
            match key_for(x, &target) {
                Some(k) => {
                    v.tool = k;
                    None
                }
                None => Some(R::NoKey),
            }
        }
        P::IsLocked => match (door, container) {
            (Some((_, d)), _) => (d.state != DoorState::Locked).then_some(R::NotLocked),
            (None, Some((i, _))) => (!x.is_locked(i)).then_some(R::NotLocked),
            _ => Some(R::NotLocked),
        },
        P::KeyOrPick => {
            let (target, inside) = match (door, container) {
                (Some((d, dd)), _) => (Ent::Door(d), dd.inside),
                (None, Some((i, _))) => (Ent::Item(i), false),
                _ => return Some(R::NoKey),
            };
            if inside {
                return None;
            }
            if let Some(k) = key_for(x, &target) {
                v.tool = k;
                return None;
            }
            let pick = match &f.instrument {
                Some(XEnt::Item(i)) => x
                    .items
                    .get(i)
                    .filter(|it| {
                        x.carried(*i) && matches!(it.kind, ItemKind::Tool | ItemKind::Weapon)
                    })
                    .map(|_| *i),
                _ => None,
            };
            match pick {
                Some(i) => {
                    v.tool = Some(i);
                    v.manner = Some(XManner::Pick);
                    None
                }
                None => Some(R::NoKey),
            }
        }
        P::HideSpot => {
            let bag = matches!(f.destination, Some(XEnt::OwnBag));
            items
                .iter()
                .any(|(_, it)| {
                    if bag {
                        size_rank(it.size) >= 3
                    } else {
                        size_rank(it.size) >= 4
                    }
                })
                .then_some(if bag { R::DoesNotFit } else { R::TooBigToHide })
        }
        P::LightOrTouch => {
            // [NEW] s13 11 bug 1: searching in total darkness gropes (touch) only within arm's reach:
            // refused when nothing is within reach and it is pitch dark.
            let dark = x.lux.is_some_and(|l| l < 0.1);
            let any_reach = !items.is_empty()
                || f.patient.iter().any(|e| matches!(e, XEnt::Person(_)))
                || x.items.values().any(|it| reach(x, it));
            (dark && !any_reach).then_some(R::Dark)
        }
        P::Rope => {
            let named = match &f.instrument {
                Some(XEnt::Item(i)) => x
                    .items
                    .get(i)
                    .filter(|it| it.tags.contains("rope") && (reach(x, it) || x.carried(*i)))
                    .map(|_| *i),
                _ => None,
            };
            let pats = f.items();
            let found = named.or_else(|| {
                x.items
                    .iter()
                    .find(|(i, it)| it.tags.contains("rope") && x.carried(**i) && !pats.contains(i))
                    .map(|(i, _)| *i)
            });
            match found {
                Some(r) => {
                    v.tool = Some(r);
                    None
                }
                None => Some(R::NoRope),
            }
        }
        P::IsTied => items
            .iter()
            .any(|(i, _)| !x.store.tied.contains_key(i))
            .then_some(R::NotTied),
        P::NotTied => items
            .iter()
            .any(|(i, _)| x.store.tied.contains_key(i))
            .then_some(R::Tied),
        P::NotBroken => items
            .iter()
            .any(|(_, it)| it.broken)
            .then_some(R::AlreadyBroken),
        P::LiftableOrScales => {
            let scales = matches!(&f.instrument, Some(XEnt::Item(i)) if x.items.get(i).is_some_and(|it| it.tags.contains("scales")));
            if scales {
                return None;
            }
            items
                .iter()
                .any(|(i, it)| !x.carried(*i) && !x.can_hold(me, it))
                .then_some(R::CannotLift)
        }
        P::Have => {
            if f.patient.contains(&XEnt::Cash) {
                return (x.cash_of(me) < amount(f)).then_some(R::NotEnough);
            }
            if let Some(g) = counted_name(f) {
                let need = if f.cls == XCls::Share { 1 } else { amount(f) };
                return (x.good_of(me, &g) < need).then_some(R::NotHave);
            }
            items
                .iter()
                .any(|(i, _)| !x.carried(*i))
                .then_some(R::NotHave)
        }
        P::Own => items.iter().any(|(_, it)| !x.mine(it)).then_some(R::NotOwn),
        P::RecipientHere | P::SourceHere => {
            let who: Vec<ActorId> = if p == P::SourceHere {
                match &f.source {
                    Some(XEnt::Person(a)) => vec![*a],
                    _ => f.recipient.clone(),
                }
            } else {
                f.recipient.clone()
            };
            if who.is_empty() {
                if matches!(f.cls, XCls::Pay | XCls::Return | XCls::Share) {
                    return None;
                }
                return Some(R::NoPerson);
            }
            for w in who {
                if w == me {
                    return Some(R::SelfTarget);
                }
                if !x.present.contains(&w) {
                    return Some(R::NotHere);
                }
                if x.asleep.contains(&w) {
                    return Some(R::CannotTake);
                }
            }
            None
        }
        P::RecipientCanTake => {
            for r in &f.recipient {
                if items.iter().any(|(_, it)| !x.can_hold(*r, it)) {
                    return Some(R::HandsFull);
                }
            }
            None
        }
        P::PriceKnown => match price_of(f, x) {
            Some(pr) => {
                v.price = Some(pr);
                None
            }
            None => Some(R::NoPrice),
        },
        P::CashEnough => {
            let need = if f.cls == XCls::Pay {
                f.amount
                    .unwrap_or_else(|| open_cash_debt(x, me, f.recipient.first().copied()))
            } else {
                v.price
                    .unwrap_or(0)
                    .saturating_mul(if counted_name(f).is_some() {
                        amount(f)
                    } else {
                        1
                    })
            };
            (x.cash_of(me) < need).then_some(R::NotEnough)
        }
        P::AmountKnown => (f.amount.is_none()
            && open_cash_debt(x, me, f.recipient.first().copied()) == 0)
            .then_some(R::HowMuch),
        P::SellerHas | P::OtherHas => {
            let Some(o) = other else {
                return Some(R::NoPerson);
            };
            let item = if p == P::OtherHas {
                f.material.clone()
            } else {
                f.patient.first().cloned()
            };
            let has = match item {
                Some(XEnt::Counted(g)) => x.good_of(o, g.as_str()) > 0,
                Some(XEnt::Item(i)) => x
                    .items
                    .get(&i)
                    .is_some_and(|it| x.holder_person(it) == Some(o)),
                Some(XEnt::Cash) => x.cash_of(o) > 0,
                _ => false,
            };
            (!has).then_some(if p == P::OtherHas {
                R::OtherHasNone
            } else {
                R::SellerHasNone
            })
        }
        P::SellerAgrees | P::BuyerAgrees => {
            let Some(o) = other else {
                return Some(R::NoPerson);
            };
            let party = x.parties.get(&o).cloned().unwrap_or_default();
            if party.agreed {
                return None;
            }
            if party.agent {
                v.proposal = true;
                return None;
            }
            let price = v.price.unwrap_or(0);
            // A price somebody named is held against a known one, never against itself.
            let known = good_key(f, x).and_then(|g| x.prices.get(&g).copied());
            if matches!(f.cls, XCls::Buy | XCls::Sell) && known.is_none() {
                return Some(R::NoPrice);
            }
            let fair = known.unwrap_or(price);
            let (_, floor, ask) = band(fair);
            match f.cls {
                XCls::Buy => (price < floor
                    || !consents(&party, f64::from(price), f64::from(floor)))
                .then_some(R::Refused),
                XCls::Sell => (price > ask || !consents(&party, f64::from(ask), f64::from(price)))
                    .then_some(R::Refused),
                _ => {
                    // Barter: value of what the other receives versus gives.
                    let val = |e: &Option<XEnt>| -> f64 {
                        match e {
                            Some(XEnt::Item(i)) => x
                                .items
                                .get(i)
                                .and_then(|it| x.prices.get(&it.spec))
                                .map_or(1.0, |p| f64::from(*p)),
                            Some(XEnt::Counted(g)) => {
                                x.prices.get(g.as_str()).map_or(1.0, |p| f64::from(*p))
                            }
                            Some(XEnt::Cash) => 1.0,
                            _ => 0.0,
                        }
                    };
                    let received = val(&f.patient.first().cloned());
                    let given = val(&f.material);
                    (!consents(&party, received, given)).then_some(R::Refused)
                }
            }
        }
        P::BuyerCash => {
            let Some(o) = other else {
                return Some(R::NoPerson);
            };
            (x.cash_of(o)
                < v.price
                    .unwrap_or(0)
                    .saturating_mul(if counted_name(f).is_some() {
                        amount(f)
                    } else {
                        1
                    }))
            .then_some(R::BuyerPoor)
        }
        P::Foreign => {
            if f.patient
                .iter()
                .any(|e| matches!(e, XEnt::Counted(_) | XEnt::Cash))
                && !matches!(f.source, Some(XEnt::Person(_)))
            {
                return Some(R::Whose);
            }
            items
                .iter()
                .any(|(i, it)| x.carried(*i) || it.owner == Some(me))
                .then_some(R::AlreadyYours)
        }
        P::Pocketable => {
            for (_, it) in &items {
                if let Some(holder) = x.holder_person(it).filter(|h| *h != me) {
                    if x.present.contains(&holder) {
                        if matches!(it.slot, Slot::Hand | Slot::Worn)
                            && it.holder == Ent::Actor(holder)
                        {
                            return Some(R::InOthersHands);
                        }
                        if size_rank(it.size) > 1 {
                            return Some(R::TooBig);
                        }
                        continue;
                    }
                }
                if !reach(x, it) {
                    return Some(R::OutOfReach);
                }
            }
            None
        }
        P::ForeignOrLost => items
            .iter()
            .any(|(_, it)| it.owner == Some(me))
            .then_some(R::AlreadyYours),
        P::Divisible => {
            let n = sharers(f, x).len() as u32;
            if n < 2 {
                return Some(R::NoPerson);
            }
            if !items.is_empty() {
                return Some(R::Indivisible);
            }
            let have = if f.patient.contains(&XEnt::Cash) {
                x.cash_of(me)
            } else {
                counted_name(f).map_or(0, |g| x.good_of(me, &g))
            };
            let total = f.amount.map_or(have, |a| a.min(have));
            (total < n * SHARE_MIN_EACH).then_some(R::NotHave)
        }
    }
}

pub(super) fn key_for(x: &XFacts, target: &Ent) -> Option<Option<ItemId>> {
    if let Ent::Door(d) = target {
        if x.keys.contains(d) {
            return Some(None);
        }
    }
    x.items
        .iter()
        .find(|(i, it)| x.carried(**i) && it.key_for.as_ref() == Some(target))
        .map(|(i, _)| Some(*i))
}

/// s13 6.3.1 roles gate: may this kind of entity be the patient of the class? (Tie of a person and
/// Break of a door are delegated before the gate.)
pub(super) fn patient_kind_ok(cls: XCls, e: &XEnt) -> bool {
    use XCls as C;
    if e.counted_food() {
        return false;
    }
    let item = matches!(e, XEnt::Item(_));
    match cls {
        C::Take
        | C::TakeOut
        | C::Weigh
        | C::Give
        | C::Gift
        | C::Lend
        | C::Return
        | C::Steal
        | C::Share => item || matches!(e, XEnt::Counted(_) | XEnt::Cash),
        // Cash is the price of a trade, never the thing traded.
        C::Discard | C::Barter | C::Buy | C::Sell | C::Haggle => {
            item || matches!(e, XEnt::Counted(_))
        }
        // The own bag counts as a container: the openable / lockable preconditions answer for it.
        C::Open | C::Close | C::Lock | C::Unlock => {
            item || matches!(e, XEnt::Door(_) | XEnt::OwnBag)
        }
        // Unpacking empties its patient: a container, and the own bag is one.
        C::Unpack => item || matches!(e, XEnt::OwnBag),
        C::Put | C::PutIn | C::Pack | C::Hide | C::Tie | C::Untie | C::Break | C::Appropriate => {
            item
        }
        // The patient is optional here and only narrows the act.
        C::Search | C::Find | C::Pay | C::Borrow => true,
    }
}

/// s13 6.3.1 roles gate: a role value must resolve to an entity the actor knows of (searching and
/// finding are for the unknown).
pub(super) fn unresolved(cls: XCls, e: &XEnt, x: &XFacts) -> Option<XReason> {
    match e {
        XEnt::Item(i) if !x.items.contains_key(i) => Some(XReason::NoSuch),
        XEnt::Item(i) if !x.knows(*i) && !matches!(cls, XCls::Search | XCls::Find) => {
            Some(XReason::Unseen)
        }
        XEnt::Door(d) if !x.doors.contains_key(d) => Some(XReason::NoSuch),
        _ => None,
    }
}

/// s13 6.3.1 roles gate of the destination: putting in and packing need a container item or the own
/// bag, and the frame names it (nothing named is not the own bag).
pub(super) fn destination_refusal(f: &XFrame, x: &XFacts) -> Option<XReason> {
    if !matches!(f.cls, XCls::PutIn | XCls::Pack) {
        return None;
    }
    let Some(d) = &f.destination else {
        return Some(XReason::NoDestination);
    };
    unresolved(f.cls, d, x).or_else(|| {
        (!matches!(d, XEnt::Item(_) | XEnt::OwnBag)).then_some(XReason::WrongDestination)
    })
}

pub(super) fn reach(x: &XFacts, it: &XItem) -> bool {
    if x.on_person(it, x.actor) {
        return true;
    }
    match &it.holder {
        Ent::Place(p) => Some(*p) == x.place && matches!(it.slot, Slot::Place | Slot::Transport),
        Ent::Actor(a) => x.present.contains(a),
        Ent::Item(c) => x.items.get(c).is_some_and(|ci| reach(x, ci)),
        _ => false,
    }
}

impl XVerdict {
    pub fn ok(&self) -> bool {
        self.refusal.is_none()
    }

    pub(super) fn no(r: XReason) -> XVerdict {
        let attempt =
            !r.key().starts_with("frame.") && r != XReason::Unseen && r != XReason::Unknown;
        XVerdict {
            refusal: Some(Refusal::new(r, attempt)),
            delegate: None,
            check: None,
            manner: None,
            offences: Vec::new(),
            tool: None,
            price: None,
            proposal: false,
        }
    }

    pub(super) fn yes() -> XVerdict {
        XVerdict {
            refusal: None,
            delegate: None,
            check: None,
            manner: None,
            offences: Vec::new(),
            tool: None,
            price: None,
            proposal: false,
        }
    }
}
