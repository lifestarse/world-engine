use super::*;

impl Slot {
    pub fn key(self) -> &'static str {
        match self {
            Slot::Hand => "hand",
            Slot::Belt => "belt",
            Slot::Sheath => "sheath",
            Slot::Bag => "bag",
            Slot::Worn => "worn",
            Slot::Back => "back",
            Slot::Place => "place",
            Slot::Transport => "transport",
            Slot::In => "in",
        }
    }
}

pub(in super::super) fn one() -> u8 {
    1
}

impl XItem {
    pub fn new(spec: &str, kind: ItemKind, slot: Slot, holder: Ent, mass_kg: f64) -> XItem {
        XItem {
            spec: spec.to_string(),
            kind,
            slot,
            holder,
            owner: None,
            size: Some(ItemSize::Small),
            mass_kg,
            grips: 1,
            hidden: false,
            broken: false,
            container: None,
            tags: BTreeSet::new(),
            key_for: None,
        }
    }

    #[must_use]
    pub fn tag(mut self, t: &str) -> XItem {
        self.tags.insert(t.to_string());
        self
    }

    #[must_use]
    pub fn owned(mut self, o: ActorId) -> XItem {
        self.owner = Some(o);
        self
    }

    #[must_use]
    pub fn sized(mut self, s: ItemSize) -> XItem {
        self.size = Some(s);
        self
    }

    #[must_use]
    pub fn as_container(mut self) -> XItem {
        self.container = Some(container_spec(&self.spec));
        self.kind = ItemKind::Container;
        self
    }

    pub(in super::super) fn is_container(&self) -> bool {
        self.container.is_some() || self.kind == ItemKind::Container
    }
}

impl Default for Party {
    fn default() -> Self {
        Party {
            agent: false,
            generosity: 0.0,
            trade_skill: 30,
            trust: 0,
        }
    }
}

pub(in super::super) fn yes() -> bool {
    true
}

pub(in super::super) fn onef() -> f64 {
    1.0
}

/// `XFacts::timing` of the body of `who`, answered by the body timing port.
pub fn timing(port: &dyn BodyTiming, who: ActorId) -> BTreeMap<String, f64> {
    [
        TimedAct::DoorOpen,
        TimedAct::DoorClose,
        TimedAct::KeyInLock,
        TimedAct::Bolt,
    ]
    .into_iter()
    .filter_map(|act| Some((timing_key(act).to_string(), port.action_seconds(who, act)?)))
    .collect()
}

impl XFacts {
    pub fn new(actor: ActorId) -> XFacts {
        XFacts {
            actor,
            species: XSpecies {
                hands: 2,
                mouth: true,
                fine: true,
                speech: true,
                trade: true,
            },
            awake: true,
            place: None,
            lux: Some(500.0),
            inside: true,
            wet: false,
            items: BTreeMap::new(),
            visible: BTreeSet::new(),
            known: BTreeSet::new(),
            present: Vec::new(),
            asleep: BTreeSet::new(),
            things: BTreeMap::new(),
            cash: BTreeMap::new(),
            doors: BTreeMap::new(),
            keys: BTreeSet::new(),
            store: XStore::default(),
            prices: BTreeMap::new(),
            debts: Vec::new(),
            minute: 0,
            manual: 1.0,
            hold: BTreeMap::new(),
            parties: BTreeMap::new(),
            rent_place: false,
            present_sellers: false,
            watchers: Vec::new(),
            trade_skill: 30,
            timing: BTreeMap::new(),
        }
    }

    /// Add an item, visible.
    pub fn with(mut self, id: ItemId, it: XItem) -> XFacts {
        self.visible.insert(id);
        self.items.insert(id, it);
        self
    }

    pub(in super::super) fn carried(&self, i: ItemId) -> bool {
        self.items
            .get(&i)
            .is_some_and(|it| self.on_person(it, self.actor))
    }

    /// The item is on a person (directly or in a container on them).
    pub(in super::super) fn on_person(&self, it: &XItem, who: ActorId) -> bool {
        match &it.holder {
            Ent::Actor(a) => *a == who,
            Ent::Item(c) => self
                .items
                .get(c)
                .is_some_and(|ci| ci.slot != Slot::Place && self.on_person(ci, who)),
            _ => false,
        }
    }

    pub(in super::super) fn holder_person(&self, it: &XItem) -> Option<ActorId> {
        match &it.holder {
            Ent::Actor(a) => Some(*a),
            Ent::Item(c) => self.items.get(c).and_then(|ci| self.holder_person(ci)),
            _ => None,
        }
    }

    pub(in super::super) fn is_open(&self, c: ItemId) -> bool {
        self.store.open.get(&c).copied().unwrap_or_else(|| {
            self.items
                .get(&c)
                .and_then(|i| i.container)
                .is_none_or(|s| s.starts_open)
        })
    }

    pub(in super::super) fn is_locked(&self, c: ItemId) -> bool {
        self.store.locked.get(&c).copied().unwrap_or(false)
    }

    pub(in super::super) fn knows(&self, i: ItemId) -> bool {
        self.visible.contains(&i)
            || self.known.contains(&i)
            || self.store.known.contains(&i)
            || self.carried(i)
    }

    pub(in super::super) fn mine(&self, it: &XItem) -> bool {
        it.owner.is_none_or(|o| o == self.actor)
    }

    pub(in super::super) fn cash_of(&self, a: ActorId) -> u32 {
        self.cash.get(&a).copied().unwrap_or(0)
    }

    pub(in super::super) fn good_of(&self, a: ActorId, g: &str) -> u32 {
        self.things
            .get(&a)
            .and_then(|m| m.get(g))
            .copied()
            .unwrap_or(0)
    }

    pub(in super::super) fn held_mass(&self, a: ActorId) -> (f64, u8) {
        self.items
            .values()
            .filter(|it| it.slot == Slot::Hand && it.holder == Ent::Actor(a))
            .fold((0.0, 0), |(m, g), it| (m + it.mass_kg, g + it.grips))
    }

    /// Can a person take this into the hands (body.can_hold)?
    pub(in super::super) fn can_hold(&self, a: ActorId, it: &XItem) -> bool {
        let cap = self.hold.get(&a).copied().unwrap_or(HoldCap {
            max_kg: 25.0,
            grips: if a == self.actor {
                self.species.hands.max(u8::from(self.species.mouth))
            } else {
                2
            },
        });
        let (m, g) = self.held_mass(a);
        m + it.mass_kg <= cap.max_kg && g + it.grips <= cap.grips
    }

    pub(in super::super) fn contents_of(&self, c: ItemId) -> Vec<ItemId> {
        let mut v: BTreeSet<ItemId> = self.store.contents.get(&c).cloned().unwrap_or_default();
        v.extend(
            self.items
                .iter()
                .filter(|(_, it)| it.holder == Ent::Item(c))
                .map(|(id, _)| *id),
        );
        v.into_iter().collect()
    }
}

impl XEnt {
    pub fn ent(&self, x: &XFacts) -> Ent {
        match self {
            XEnt::Item(i) => Ent::Item(*i),
            XEnt::Door(d) => Ent::Door(*d),
            XEnt::Person(a) => Ent::Actor(*a),
            XEnt::Counted(g) => Ent::Good(g.clone()),
            XEnt::Cash => Ent::Good(cash_good()),
            XEnt::OwnBag => Ent::Actor(x.actor),
            XEnt::Place(p) => Ent::Place(*p),
        }
    }
}

#[allow(clippy::expect_used)]
pub(in super::super) fn cash_good() -> GoodId {
    GoodId::new("cash").expect("valid key")
}

impl XFrame {
    pub fn new(cls: XCls, actor: ActorId) -> XFrame {
        XFrame {
            cls,
            actor,
            patient: Vec::new(),
            instrument: None,
            material: None,
            source: None,
            destination: None,
            recipient: Vec::new(),
            manner: None,
            amount: None,
        }
    }

    #[must_use]
    pub fn p(mut self, e: XEnt) -> XFrame {
        self.patient.push(e);
        self
    }

    #[must_use]
    pub fn to(mut self, a: ActorId) -> XFrame {
        self.recipient.push(a);
        self
    }

    #[must_use]
    pub fn dest(mut self, e: XEnt) -> XFrame {
        self.destination = Some(e);
        self
    }

    #[must_use]
    pub fn src(mut self, e: XEnt) -> XFrame {
        self.source = Some(e);
        self
    }

    #[must_use]
    pub fn amount(mut self, n: u32) -> XFrame {
        self.amount = Some(n);
        self
    }

    pub(in super::super) fn items(&self) -> Vec<ItemId> {
        self.patient
            .iter()
            .filter_map(|e| {
                if let XEnt::Item(i) = e {
                    Some(*i)
                } else {
                    None
                }
            })
            .collect()
    }
}

/// The class table (classes.json).
pub fn class(cls: XCls) -> XClass {
    use XCls as C;
    use XPre as P;
    let k = |pre: &'static [XPre], base_s: f64, met: Met, sense: &'static str| XClass {
        cls,
        pre,
        base_s,
        timing: None,
        met,
        per_item: false,
        need_patient: true,
        sense,
    };
    let mut c = match cls {
        C::Take => k(
            &[
                P::Grasp,
                P::Seen,
                P::Reach,
                P::Holdable,
                P::NotInOthersHands,
                P::ContainerOpen,
            ],
            1.0,
            Met::Hands,
            "sight",
        ),
        C::Put => k(&[P::InHand], 1.0, Met::Hands, "quiet"),
        C::PutIn => k(
            &[P::Grasp, P::InHand, P::ReachDest, P::ContainerOpen, P::Fits],
            2.0,
            Met::Hands,
            "quiet",
        ),
        C::TakeOut => k(
            &[
                P::Grasp,
                P::Reach,
                P::ContainerOpen,
                P::Holdable,
                P::InContainer,
            ],
            2.0,
            Met::Hands,
            "quiet",
        ),
        C::Open => k(
            &[P::Grasp, P::Reach, P::Openable, P::NotLocked],
            0.0,
            Met::Hands,
            "quiet",
        ),
        C::Close => k(
            &[P::Grasp, P::Reach, P::Openable, P::IsOpen],
            0.0,
            Met::Hands,
            "quiet",
        ),
        C::Lock => k(
            &[P::Fine, P::Reach, P::Lockable, P::IsClosed, P::KeyOrInside],
            0.0,
            Met::Hands,
            "quiet",
        ),
        C::Unlock => k(
            &[P::Fine, P::Reach, P::Lockable, P::IsLocked, P::KeyOrPick],
            0.0,
            Met::Hands,
            "quiet",
        ),
        C::Hide => k(
            &[P::Grasp, P::ReachOrHand, P::HideSpot],
            4.0,
            Met::Hands,
            "covert",
        ),
        C::Search => k(&[P::LightOrTouch], 60.0, Met::Hands, "quiet"),
        C::Tie => k(
            &[P::Hands2, P::Fine, P::Reach, P::Rope],
            20.0,
            Met::Hands,
            "",
        ),
        C::Untie => k(
            &[P::Hands2, P::Fine, P::Reach, P::IsTied],
            15.0,
            Met::Hands,
            "",
        ),
        C::Break => k(
            &[P::Grasp, P::Reach, P::NotBroken],
            5.0,
            Met::Lifting,
            "loud",
        ),
        C::Discard => k(&[P::InHand], 1.0, Met::Hands, "quiet"),
        C::Pack => k(
            &[P::Hands2, P::Reach, P::ContainerOpen, P::Fits],
            6.0,
            Met::Hands,
            "quiet",
        ),
        C::Unpack => k(
            &[P::Hands2, P::Reach, P::NotLocked, P::NotTied],
            4.0,
            Met::Hands,
            "quiet",
        ),
        C::Weigh => k(
            &[P::Grasp, P::Reach, P::LiftableOrScales],
            3.0,
            Met::Hands,
            "",
        ),
        C::Give => k(
            &[P::Grasp, P::Have, P::RecipientHere, P::RecipientCanTake],
            1.5,
            Met::Hands,
            "",
        ),
        C::Gift => k(
            &[
                P::Grasp,
                P::Have,
                P::Own,
                P::RecipientHere,
                P::RecipientCanTake,
            ],
            1.5,
            Met::Hands,
            "",
        ),
        C::Lend => k(
            &[
                P::Grasp,
                P::Have,
                P::Own,
                P::RecipientHere,
                P::RecipientCanTake,
            ],
            10.0,
            Met::Stand,
            "",
        ),
        C::Borrow => k(&[P::Speech, P::SourceHere], 30.0, Met::Stand, "speech"),
        C::Return => k(
            &[P::Grasp, P::Have, P::RecipientHere, P::RecipientCanTake],
            1.5,
            Met::Hands,
            "",
        ),
        C::Buy => k(
            &[
                P::Trade,
                P::SourceHere,
                P::PriceKnown,
                P::CashEnough,
                P::SellerHas,
                P::SellerAgrees,
            ],
            60.0,
            Met::Stand,
            "speech",
        ),
        C::Sell => k(
            &[
                P::Trade,
                P::Have,
                P::RecipientHere,
                P::PriceKnown,
                P::BuyerCash,
                P::BuyerAgrees,
            ],
            60.0,
            Met::Stand,
            "speech",
        ),
        C::Haggle => k(
            &[P::Speech, P::Trade, P::RecipientHere, P::PriceKnown],
            40.0,
            Met::Stand,
            "speech",
        ),
        C::Pay => k(
            &[
                P::Grasp,
                P::Trade,
                P::RecipientHere,
                P::CashEnough,
                P::AmountKnown,
            ],
            10.0,
            Met::Hands,
            "quiet",
        ),
        C::Steal => k(
            &[
                P::Grasp,
                P::Fine,
                P::Reach,
                P::Foreign,
                P::Pocketable,
                P::ContainerOpen,
            ],
            2.0,
            Met::Hands,
            "covert",
        ),
        C::Find => k(&[P::LightOrTouch], 30.0, Met::Hands, "quiet"),
        C::Appropriate => k(
            &[P::Grasp, P::ReachOrHand, P::ForeignOrLost],
            3.0,
            Met::Hands,
            "covert",
        ),
        C::Share => k(
            &[P::Grasp, P::Have, P::RecipientHere, P::Divisible],
            5.0,
            Met::Hands,
            "speech",
        ),
        C::Barter => k(
            &[
                P::Grasp,
                P::Trade,
                P::Have,
                P::RecipientHere,
                P::OtherHas,
                P::BuyerAgrees,
            ],
            60.0,
            Met::Stand,
            "speech",
        ),
    };
    c.timing = match cls {
        C::Open => Some(TimedAct::DoorOpen),
        C::Close => Some(TimedAct::DoorClose),
        C::Lock | C::Unlock => Some(TimedAct::KeyInLock),
        _ => None,
    };
    c.per_item = matches!(cls, C::Pack | C::Unpack | C::Haggle | C::Share);
    c.need_patient = !matches!(cls, C::Search | C::Find | C::Pay | C::Borrow);
    c
}

impl ReasonKey for XReason {
    fn key(&self) -> &'static str {
        XReason::key(*self)
    }
    fn coarse(&self) -> RefuseReason {
        use XReason as R;
        match self {
            R::Unknown | R::NoPerson | R::SelfTarget | R::Whose | R::Pending => {
                RefuseReason::Unclear
            }
            R::Unseen => RefuseReason::ThingNotSeen,
            R::NoSuch
            | R::NoPatient
            | R::NoDestination
            | R::NoRecipient
            | R::NotHere
            | R::SellerHasNone
            | R::OtherHasNone
            | R::NotHave => RefuseReason::ThingNone,
            R::Asleep => RefuseReason::BodyDown,
            R::NoGrasp | R::NoHands | R::NoFine | R::NoSpeech | R::NoTrade => {
                RefuseReason::SpeciesCannot
            }
            R::OutOfReach => RefuseReason::ThingNoReach,
            R::CannotHold | R::TooBigForMouth | R::CannotLift => RefuseReason::BodyWeak,
            R::NotInHand => RefuseReason::ThingNotHeld,
            R::NoKey | R::NoRope => RefuseReason::ThingNoTool,
            R::Dark => RefuseReason::PlaceDark,
            _ => RefuseReason::ThingUnfit,
        }
    }
}

impl XVerdict {
    pub fn ok(&self) -> bool {
        self.refusal.is_none()
    }

    pub(in super::super) fn no(r: XReason) -> XVerdict {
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

    pub(in super::super) fn yes() -> XVerdict {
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

pub(in super::super) fn reach(x: &XFacts, it: &XItem) -> bool {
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

pub(in super::super) fn counted_name(f: &XFrame) -> Option<String> {
    f.patient.iter().find_map(|e| {
        if let XEnt::Counted(g) = e {
            Some(g.to_string())
        } else {
            None
        }
    })
}

pub(in super::super) fn the_other(f: &XFrame) -> Option<ActorId> {
    f.recipient.first().copied().or(match &f.source {
        Some(XEnt::Person(a)) => Some(*a),
        _ => None,
    })
}

pub(in super::super) fn good_key(f: &XFrame, x: &XFacts) -> Option<String> {
    counted_name(f).or_else(|| {
        f.items()
            .first()
            .and_then(|i| x.items.get(i))
            .map(|it| it.spec.clone())
    })
}

/// price_of: explicit amount > agreed deal > settlement price > None.
pub fn price_of(f: &XFrame, x: &XFacts) -> Option<u32> {
    if let Some(a) = f.amount.filter(|_| f.cls != XCls::Pay) {
        if counted_name(f).is_none() || f.cls == XCls::Haggle {
            return Some(a);
        }
    }
    let good = good_key(f, x)?;
    let other = the_other(f)?;
    let (buyer, seller) = if f.cls == XCls::Sell {
        (other, f.actor)
    } else {
        (f.actor, other)
    };
    x.store
        .deals
        .get(&(buyer, seller, good.clone()))
        .copied()
        .or_else(|| x.prices.get(&good).copied())
}

/// Price band: (fair, floor, ask). floor = max(1, round(fair x 0.85)); ask = max(fair, round(fair x 1.5)).
pub fn band(fair: u32) -> (u32, u32, u32) {
    let f = f64::from(fair);
    let floor = (we_core::math::round_half_even(f * FLOOR_SHARE) as u32).max(1);
    // Invariant floor <= fair <= ask, also for a free good (fair 0 -> 0, 0, 0).
    let floor = floor.min(fair);
    let ask = (we_core::math::round_half_even(f * (1.0 + OPEN_MARKUP)) as u32)
        .max(fair)
        .max(floor);
    (fair, floor, ask)
}

/// person.exchange.price_at (full form): day factor from a d100, skill edge widens the markup.
pub fn price_at(
    price: u32,
    unit: f64,
    d100: u32,
    seller_skill: u8,
    buyer_skill: u8,
) -> (u32, u32, u32) {
    let day = 1.0 + DAILY_SPREAD * (f64::from(d100) - 50.5) / 49.5;
    let fair = f64::from(price) * day * unit;
    let edge = ((f64::from(seller_skill) - f64::from(buyer_skill)) / 100.0).clamp(-1.0, 1.0);
    let ask = fair * (1.0 + OPEN_MARKUP * (0.5 + 0.5 * edge));
    let floor = fair * FLOOR_SHARE;
    let r = |v: f64| (we_core::math::round_half_even(v) as u32).max(1);
    let fair_i = r(fair);
    (fair_i, r(floor).min(fair_i), r(ask).max(fair_i))
}

/// [NEW] Consent of a counter-party: accept iff value received >= value given x (1 - generosity).
pub fn consents(p: &Party, received: f64, given: f64) -> bool {
    received >= given * (1.0 - p.generosity.clamp(0.0, 1.0))
}

/// s13 6.3.1 roles gate: may this kind of entity be the patient of the class? (Tie of a person and
/// Break of a door are delegated before the gate.)
pub(in super::super) fn patient_kind_ok(cls: XCls, e: &XEnt) -> bool {
    use XCls as C;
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
pub(in super::super) fn unresolved(cls: XCls, e: &XEnt, x: &XFacts) -> Option<XReason> {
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
pub(in super::super) fn destination_refusal(f: &XFrame, x: &XFacts) -> Option<XReason> {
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
