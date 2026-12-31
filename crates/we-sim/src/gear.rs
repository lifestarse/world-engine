//! Gear bridge (w1 3.20). For a good with a row in `CATALOG` the item records (`WorldState.items`) are the truth and the
//! counter `econ.stock` follows them: what a person carries, also inside containers on him, is what he is counted to
//! have. Every other good (soap, water, coin, ...) is a counter alone. Food is matter and lies in `econ.larder`.
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use we_checks::actor::DamageKind;
use we_checks::combat::{ArmorLayer, Catalog, Weapon};
use we_contracts::effect::{Effect, Party};
use we_contracts::items::{Item, ItemAt, Made};
use we_contracts::keys::{GoodId, SpecKey};
use we_contracts::lump::Sink;
use we_contracts::scales::{ItemKind, ItemState, PersonSlot, PlaceSlot};
use we_core::geo::Xy;
use we_core::id::{ActorId, ItemId, PersonId, PlaceId};
use we_core::time::Instant;

/// Carry slot of a catalogue item.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    Worn,
    Hand,
    Sheath,
    Belt,
    Back,
    Bag,
}

/// Coarse size class used by the visibility rule.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Size {
    Small,
    Medium,
    Large,
    Huge,
}

/// One catalogue row. Masses in kg are reference values \[unverified\] unless cited upstream.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GearSpec {
    pub key: &'static str,
    pub slot: Slot,
    pub mass_kg: f64,
    pub size: Size,
    pub grips: u8,
    pub weapon: bool,
    pub armour: bool,
}

const fn g(
    key: &'static str,
    slot: Slot,
    mass_kg: f64,
    size: Size,
    grips: u8,
    weapon: bool,
    armour: bool,
) -> GearSpec {
    GearSpec {
        key,
        slot,
        mass_kg,
        size,
        grips,
        weapon,
        armour,
    }
}

/// Embedded gear catalogue (w1 3.20 alias targets). Mail 9.0 kg + helmet 2.0 kg as noted in w1 3.22.5. The fight row of a
/// weapon is `we_checks::combat::weapon_row(key)`, that of an armour its own key.
pub const CATALOG: &[GearSpec] = &[
    g("knife", Slot::Belt, 0.3, Size::Small, 1, true, false),
    g("bandage", Slot::Bag, 0.1, Size::Small, 0, false, false),
    g("tourniquet", Slot::Bag, 0.15, Size::Small, 0, false, false),
    g("club", Slot::Belt, 1.2, Size::Medium, 1, true, false),
    g("sword", Slot::Sheath, 1.3, Size::Medium, 1, true, false),
    g("spear", Slot::Back, 2.0, Size::Large, 1, true, false),
    g("axe", Slot::Belt, 1.5, Size::Medium, 1, true, false),
    g("mace", Slot::Belt, 1.8, Size::Medium, 1, true, false),
    g("bow", Slot::Back, 0.9, Size::Large, 2, true, false),
    // \[NEW\] A sheaf: 24 arrows of 60 g.
    g("arrows", Slot::Back, 1.44, Size::Medium, 0, false, false),
    g("willow_bark", Slot::Bag, 0.05, Size::Small, 0, false, false),
    g("crossbow", Slot::Back, 3.5, Size::Large, 2, true, false),
    g("pistol", Slot::Belt, 1.0, Size::Small, 1, true, false),
    g(
        "shield_round",
        Slot::Back,
        4.5,
        Size::Large,
        1,
        false,
        false,
    ),
    g("buckler", Slot::Belt, 1.5, Size::Medium, 1, false, false),
    g("oil_lamp", Slot::Bag, 0.4, Size::Small, 1, false, false),
    g("lantern", Slot::Belt, 0.9, Size::Small, 1, false, false),
    g("candle", Slot::Bag, 0.05, Size::Small, 1, false, false),
    g("torch", Slot::Belt, 0.8, Size::Medium, 1, false, false),
    g("flint_steel", Slot::Bag, 0.1, Size::Small, 1, false, false),
    g("rope", Slot::Back, 2.0, Size::Medium, 2, false, false),
    g("lifebuoy", Slot::Back, 2.5, Size::Large, 1, false, false),
    g("plank", Slot::Back, 6.0, Size::Huge, 2, false, false),
    g("leather", Slot::Worn, 4.0, Size::Large, 0, false, true),
    g("gambeson", Slot::Worn, 3.5, Size::Large, 0, false, true),
    g("mail", Slot::Worn, 9.0, Size::Large, 0, false, true),
    g("plate_2mm", Slot::Worn, 18.0, Size::Large, 0, false, true),
    g("helmet", Slot::Worn, 2.0, Size::Medium, 0, false, true),
    // \[NEW\] Clothes; what they give is in `clothes` \[unverified\].
    g("shirt", Slot::Worn, 0.3, Size::Medium, 0, false, false),
    g("hose", Slot::Worn, 0.4, Size::Medium, 0, false, false),
    g("tunic", Slot::Worn, 0.8, Size::Medium, 0, false, false),
    g("hide_shoes", Slot::Worn, 0.4, Size::Medium, 0, false, false),
    g("boots", Slot::Worn, 1.2, Size::Medium, 0, false, false),
    g("scarf", Slot::Worn, 0.2, Size::Small, 0, false, false),
    g("cloak", Slot::Worn, 1.5, Size::Large, 0, false, false),
    g("raincoat", Slot::Worn, 0.5, Size::Medium, 0, false, false),
    g("coat", Slot::Worn, 2.0, Size::Large, 0, false, false),
    g("fur_coat", Slot::Worn, 3.0, Size::Large, 0, false, false),
    g("gloves", Slot::Worn, 0.1, Size::Small, 0, false, false),
    g("mittens", Slot::Worn, 0.15, Size::Small, 0, false, false),
    // \[NEW\] The tools of the trades \[unverified\].
    g("sickle", Slot::Belt, 0.4, Size::Small, 1, false, false),
    g("staff", Slot::Hand, 1.2, Size::Large, 2, false, false),
    g("clay_knife", Slot::Bag, 0.1, Size::Small, 1, false, false),
    g("spindle", Slot::Bag, 0.1, Size::Small, 1, false, false),
    g("hammer", Slot::Belt, 1.0, Size::Medium, 1, false, false),
    g("net", Slot::Back, 4.0, Size::Large, 2, false, false),
    g("pole", Slot::Hand, 3.0, Size::Huge, 2, false, false),
    g("pick", Slot::Back, 2.5, Size::Large, 2, false, false),
    g("rake", Slot::Back, 1.5, Size::Large, 2, false, false),
    g("hoe", Slot::Back, 1.5, Size::Large, 2, false, false),
    g("adze", Slot::Belt, 1.2, Size::Medium, 1, false, false),
    g("scraper", Slot::Bag, 0.3, Size::Small, 1, false, false),
    g("shears", Slot::Bag, 0.6, Size::Small, 1, false, false),
    g("chisel", Slot::Bag, 0.3, Size::Small, 1, false, false),
    g("awl", Slot::Bag, 0.05, Size::Small, 1, false, false),
    g("needle", Slot::Bag, 0.002, Size::Small, 1, false, false),
    g("cleaver", Slot::Belt, 0.8, Size::Medium, 1, false, false),
    g("drawknife", Slot::Bag, 0.6, Size::Small, 1, false, false),
    g("spokeshave", Slot::Bag, 0.4, Size::Small, 1, false, false),
    g("whip", Slot::Belt, 0.4, Size::Medium, 1, false, false),
    g("ladle", Slot::Bag, 0.3, Size::Small, 1, false, false),
    g("peel", Slot::Hand, 1.5, Size::Large, 2, false, false),
    g("mash_paddle", Slot::Hand, 1.5, Size::Large, 2, false, false),
    g("sack_hook", Slot::Belt, 0.5, Size::Small, 1, false, false),
    g(
        "thatching_knife",
        Slot::Belt,
        0.6,
        Size::Medium,
        1,
        false,
        false,
    ),
    g("smoker", Slot::Bag, 0.8, Size::Medium, 1, false, false),
    g("wrench", Slot::Belt, 0.8, Size::Medium, 1, false, false),
    g("hook", Slot::Belt, 0.8, Size::Medium, 1, false, false),
    g("whetstone", Slot::Bag, 0.3, Size::Small, 1, false, false),
    g("scales", Slot::Bag, 1.0, Size::Medium, 1, false, false),
    g("caliper", Slot::Bag, 0.2, Size::Small, 1, false, false),
];

/// How a tool is struck with \[NEW\].
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Blow {
    /// Swung from the shoulder: how far it stands out beyond the foremost hand, and how far beyond that hand its mass
    /// acts (radius of gyration), m.
    Swing { beyond_m: f64, mass_at_m: f64 },
    /// Pushed in with the hand, as a knife is.
    Thrust,
}

/// What a tool is in a fight \[NEW\]: its shape alone. Its mass and the hands on it are those of its `CATALOG` row;
/// the speed and the weight of the blow follow from the arm that swings it (`tool_weapon`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ToolStrike {
    pub key: &'static str,
    pub blow: Blow,
    pub kind: DamageKind,
    /// The face, edge (length x thickness) or point that meets the body, cm2.
    pub contact_cm2: f64,
}

const fn swung(
    key: &'static str,
    beyond_m: f64,
    mass_at_m: f64,
    kind: DamageKind,
    contact_cm2: f64,
) -> ToolStrike {
    ToolStrike {
        key,
        blow: Blow::Swing {
            beyond_m,
            mass_at_m,
        },
        kind,
        contact_cm2,
    }
}

const fn thrust(key: &'static str, contact_cm2: f64) -> ToolStrike {
    ToolStrike {
        key,
        blow: Blow::Thrust,
        kind: DamageKind::Pierce,
        contact_cm2,
    }
}

/// \[NEW\] The tools a man can strike and parry with; one that is not here is no better than the fist. Shapes of
/// the tools as they are made \[unverified\]; a working edge is 2 mm thick.
pub const TOOL_STRIKES: &[ToolStrike] = &[
    swung("hoe", 1.0, 0.85, DamageKind::Cut, 3.0),
    swung("pick", 0.6, 0.55, DamageKind::Pierce, 1.0),
    swung("rake", 1.1, 0.9, DamageKind::Blunt, 6.0),
    swung("staff", 1.1, 0.6, DamageKind::Blunt, 10.0),
    swung("pole", 2.0, 1.1, DamageKind::Blunt, 12.0),
    swung("peel", 1.0, 0.75, DamageKind::Blunt, 10.0),
    swung("mash_paddle", 1.0, 0.7, DamageKind::Blunt, 10.0),
    swung("hammer", 0.25, 0.22, DamageKind::Blunt, 7.0),
    swung("wrench", 0.2, 0.15, DamageKind::Blunt, 6.0),
    swung("ladle", 0.25, 0.18, DamageKind::Blunt, 8.0),
    swung("adze", 0.4, 0.35, DamageKind::Cut, 1.6),
    swung("sickle", 0.35, 0.2, DamageKind::Cut, 1.0),
    swung("cleaver", 0.2, 0.12, DamageKind::Cut, 2.0),
    swung("thatching_knife", 0.35, 0.2, DamageKind::Cut, 2.0),
    swung("hook", 0.3, 0.2, DamageKind::Pierce, 1.0),
    swung("sack_hook", 0.1, 0.07, DamageKind::Pierce, 0.5),
    thrust("shears", 0.6),
    thrust("chisel", 0.5),
    thrust("clay_knife", 0.5),
    thrust("awl", 0.1),
];

/// The fight shape of a tool (after aliasing); None = nothing to strike with.
pub fn tool_strike(name: &str) -> Option<&'static ToolStrike> {
    let k = alias(name);
    TOOL_STRIKES.iter().find(|t| t.key == k)
}

/// \[NEW\] The fight row of a tool, out of its shape, its mass and the bare arm of `base`. A swing: the arms turn about
/// the shoulder and do on a tool the work they do on a bare blow (the `fist` row), each hand on the haft its own; that
/// work turns the arms and the tool together, so a heavy or long tool comes slower and hits with more behind it. A
/// thrust: the work of the `knife` row on a hand that holds this tool instead of a knife.
fn tool_weapon(t: &ToolStrike, base: &Catalog) -> Option<Weapon> {
    let row = spec(t.key)?;
    let (fist, knife) = (base.weapon("fist").ok()?, base.weapon("knife").ok()?);
    let arm = fist.reach_m?;
    let work = |w: &Weapon| 0.5 * w.mass_kg * w.speed_m_s * w.speed_m_s;
    let (mass_kg, work_j, reach_m) = match t.blow {
        Blow::Swing {
            beyond_m,
            mass_at_m,
        } => {
            let hands = f64::from(row.grips.max(1));
            let tip = arm + beyond_m;
            let at = arm + mass_at_m;
            let inertia = hands * fist.mass_kg * arm * arm + row.mass_kg * at * at;
            (inertia / (tip * tip), hands * work(fist), tip)
        }
        Blow::Thrust => (
            knife.mass_kg - spec("knife")?.mass_kg + row.mass_kg,
            work(knife),
            knife.reach_m?,
        ),
    };
    let mut w = knife.clone();
    w.name = t.key.to_string();
    w.kind = t.kind;
    w.mass_kg = mass_kg;
    w.speed_m_s = (2.0 * work_j / mass_kg).sqrt();
    w.contact_cm2 = t.contact_cm2;
    w.reach_m = Some(reach_m);
    Some(w)
}

/// \[NEW\] What a fight knows of weapons and armour: the standard catalogue and the tools of `TOOL_STRIKES`. A row the
/// standard catalogue has of its own stays.
pub fn fight_catalog() -> &'static Catalog {
    static ALL: OnceLock<Catalog> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut all = Catalog::standard();
        for t in TOOL_STRIKES {
            if let Some(w) = tool_weapon(t, &all) {
                all.weapons.entry(w.name.clone()).or_insert(w);
            }
        }
        all
    })
}

/// Reference masses of non-gear things (w1 3.20 `items.MASS_KG`) \[unverified\]. A thing without a
/// reference mass is never created: its mass is not invented.
pub const MASS_KG: &[(&str, f64)] = &[
    ("soap", 0.1),
    ("water", 1.0),
    ("coin", 0.005),
    ("note", 0.005),
    ("letter", 0.01),
    ("document", 0.02),
    ("book", 0.6),
    ("key", 0.02),
    // \[NEW\] Belongings.
    ("notebook", 0.2),
    ("thermometer", 0.03),
    ("apron", 0.3),
    ("pen", 0.02),
    ("ledger", 1.0),
    ("laptop", 2.0),
    ("stylus", 0.02),
    ("herb_pouch", 0.2),
    ("prayer_beads", 0.05),
    ("pouch", 0.1),
    ("pocket_watch", 0.1),
    ("phone", 0.2),
    ("comb", 0.03),
    ("mirror", 0.2),
    ("ring", 0.005),
    ("cup", 0.2),
    ("blanket", 1.5),
    ("needle_case", 0.03),
    ("amulet", 0.03),
    ("belt", 0.2),
    ("purse", 0.1),
    ("flute", 0.1),
    ("dice", 0.01),
    ("transit_pass", 0.01),
    ("fan", 0.05),
];

/// Counter name -> catalogue key (w1 3.20 alias table).
pub fn alias(name: &str) -> &str {
    match name {
        "documents" => "document",
        "keys" => "key",
        "notes" => "note",
        "letters" => "letter",
        "books" => "book",
        "shield" => "shield_round",
        "lamp" => "oil_lamp",
        "flint" => "flint_steel",
        "plate" => "plate_2mm",
        "bandage_cloth" => "bandage",
        "leather_armour" | "leather_armor" => "leather",
        "fire_striker" => "flint_steel",
        "boar_spear" => "spear",
        other => other,
    }
}

/// Catalogue row of a key (after aliasing).
pub fn spec(name: &str) -> Option<&'static GearSpec> {
    let k = alias(name);
    CATALOG.iter().find(|s| s.key == k)
}

/// Reference mass of any thing, gear or not.
pub fn mass_kg(name: &str) -> Option<f64> {
    let k = alias(name);
    spec(k)
        .map(|s| s.mass_kg)
        .or_else(|| MASS_KG.iter().find(|(n, _)| *n == k).map(|(_, m)| *m))
}

/// The goods of every person against the catalogue (w1 3.20 `sync`).
pub fn sync(st: &mut WorldState) -> Vec<SimEvent> {
    let ids: Vec<PersonId> = st.people.keys().collect();
    let mut out = Vec::new();
    for pid in ids {
        out.extend(sync_person(st, pid));
    }
    out
}

/// `sync` of one person \[NEW\]: a good without a reference mass is reported once and stays a bare counter; the items of
/// the catalogue goods are there.
pub fn sync_person(st: &mut WorldState, pid: PersonId) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(p) = st.people.get(pid) else {
        return out;
    };
    let missing: BTreeSet<String> = p
        .econ
        .stock
        .0
        .iter()
        .filter(|(good, n)| **n > 0 && mass_kg(good.as_str()).is_none())
        .map(|(good, _)| alias(good.as_str()).to_string())
        .collect();
    for k in missing {
        out.extend(st.gap("sim.gear.no_reference_mass", k));
    }
    materialize_items(st, pid);
    out
}

/// Item kind of a catalogue row \[NEW\] (w1 3.20 -> we-contracts ItemKind).
pub fn item_kind(s: &GearSpec) -> ItemKind {
    use ItemKind as K;
    if s.weapon {
        K::Weapon
    } else if s.armour {
        K::Armor
    } else if s.slot == Slot::Worn {
        K::Clothing
    } else if s.key.starts_with("shield") || s.key == "buckler" {
        K::Shield
    } else {
        match s.key {
            "oil_lamp" | "lantern" | "candle" | "torch" => K::Light,
            "rope" => K::Rope,
            "lifebuoy" | "plank" => K::Float,
            _ => K::Tool,
        }
    }
}

/// Contract slot and size of a catalogue row.
pub fn item_slot(
    s: &GearSpec,
) -> (
    we_contracts::scales::PersonSlot,
    we_contracts::scales::ItemSize,
) {
    use we_contracts::scales::{ItemSize as Z, PersonSlot as P};
    let slot = match s.slot {
        Slot::Worn => P::Worn,
        Slot::Hand => P::Hand,
        Slot::Sheath => P::Sheath,
        Slot::Belt => P::Belt,
        Slot::Back => P::Back,
        Slot::Bag => P::Bag,
    };
    let size = match s.size {
        Size::Small => Z::Small,
        Size::Medium => Z::Medium,
        Size::Large => Z::Large,
        Size::Huge => Z::Huge,
    };
    (slot, size)
}

/// \[NEW\] (w1 3.20, requests 14) Makes the items of a person what his counters say: for every catalogue key he carries
/// exactly that many (missing ones are created in their carry slot, his own; extras go, newest first). Whoever wrote
/// `econ.stock` of a catalogue good directly calls it at once; in the normal course it finds nothing to do. Things
/// without a catalogue row stay counters. Returns (created, removed).
pub fn materialize_items(st: &mut WorldState, pid: PersonId) -> (u32, u32) {
    let Some(p) = st.people.get(pid) else {
        return (0, 0);
    };
    let mut want: BTreeMap<&'static str, usize> = BTreeMap::new();
    for (good, n) in &p.econ.stock.0 {
        if let Some(s) = spec(good.as_str()).filter(|_| *n > 0) {
            *want.entry(s.key).or_default() += *n as usize;
        }
    }
    let mut have: BTreeMap<&'static str, Vec<ItemId>> = BTreeMap::new();
    for it in st.items.carried(ActorId::Person(pid)) {
        if let Some(s) = spec(it.spec.as_str()) {
            have.entry(s.key).or_default().push(it.id);
        }
    }
    let (mut made, mut gone) = (0u32, 0u32);
    let keys: BTreeSet<&'static str> = want.keys().chain(have.keys()).copied().collect();
    for k in keys {
        let n = want.get(k).copied().unwrap_or(0);
        let mut ids = have.remove(k).unwrap_or_default();
        ids.sort();
        while ids.len() > n {
            if let Some(id) = ids.pop() {
                drop_record(st, id);
                gone += 1;
            }
        }
        for _ in ids.len()..n {
            if create_on(st, pid, k).is_some() {
                made += 1;
            }
        }
    }
    (made, gone)
}

/// The things of a kind he has just come by were made by these: the newest of them that nobody signed.
pub(crate) fn sign(st: &mut WorldState, pid: PersonId, good: &str, made: Vec<Option<Made>>) {
    let new: Vec<ItemId> = {
        let mine = st.items.carried(ActorId::Person(pid)).into_iter();
        let same = mine.filter(|i| alias(i.spec.as_str()) == alias(good));
        same.filter(|i| i.made.as_ref().is_none_or(|m| m.by.is_none()))
            .map(|i| i.id)
            .collect()
    };
    for (id, made) in new.into_iter().rev().zip(made) {
        if let Some(it) = st.items.get_mut(id).filter(|_| made.is_some()) {
            it.made = made;
        }
    }
}

/// Whether a thing strikes with an edge or a point of metal.
fn edged(key: &str) -> bool {
    let row = fight_catalog()
        .weapons
        .get(we_checks::combat::weapon_row(key));
    row.is_some_and(|w| w.kind != DamageKind::Blunt && !w.is_ranged())
}

/// What a nameless smith of the land made a blade of: its metal, or stone where nobody works one. None = of iron, as the
/// tables say, or nobody knows.
fn nameless(st: &WorldState, pid: PersonId, key: &str) -> Option<Made> {
    let site = st.people.get(pid)?.core.site;
    let held = st.sites.get(site)?.crafts.as_ref()?;
    let stone = crate::trade::of_stone(st, site) == Some(true);
    let mat = held.land_metal.as_deref().filter(|_| !stone);
    let mat = mat.unwrap_or("flint");
    (mat != "iron" && edged(key)).then(|| Made {
        mat: mat.to_string(),
        work: 1.0,
        by: None,
    })
}

/// A new item of a catalogue key in its carry slot on a person, his own. His counter is not touched.
fn create_on(st: &mut WorldState, pid: PersonId, key: &str) -> Option<ItemId> {
    let made = nameless(st, pid, key);
    let (s, sk) = (spec(key)?, SpecKey::new(alias(key).to_string()).ok()?);
    let me = ActorId::Person(pid);
    let (slot, size) = item_slot(s);
    let id = st.items.create(
        &mut st.ids,
        item_kind(s),
        sk,
        s.mass_kg,
        size,
        ItemAt::Person { slot, holder: me },
        Some(me),
    );
    if let Some(it) = st.items.get_mut(id) {
        it.grips = s.grips;
        it.made = made;
    }
    let now = st.now;
    crate::effects::fill(st, id, now);
    Some(id)
}

/// Takes an item out whose counter is the lower number already: like `WorldState::remove_item`, without the recount.
fn drop_record(st: &mut WorldState, id: ItemId) {
    let place = st.place_of_item(id);
    let gone = st.take_record(id);
    st.book_gone(gone.as_ref(), Sink::Used, place);
}

/// Catalogue keys of a thing and of everything inside it, at any depth.
pub fn keys_in(st: &WorldState, item: ItemId) -> BTreeSet<&'static str> {
    let mut out = BTreeSet::new();
    let (mut open, mut seen) = (vec![item], BTreeSet::new());
    while let Some(id) = open.pop() {
        if !seen.insert(id) {
            continue;
        }
        out.extend(
            st.items
                .get(id)
                .and_then(|i| spec(i.spec.as_str()))
                .map(|s| s.key),
        );
        open.extend(st.items.inside(id).iter().map(|i| i.id));
    }
    out
}

/// Sets the counters of a person for these catalogue keys to the items he carries. It sets the count, it does not add:
/// it can run twice, and nothing is counted twice. The other side of the change is the world, so the total of every
/// good stays what it was.
pub fn recount(st: &mut WorldState, pid: PersonId, keys: &BTreeSet<&'static str>) {
    let mut have: BTreeMap<&'static str, u32> = keys.iter().map(|k| (*k, 0)).collect();
    for it in st.items.carried(ActorId::Person(pid)) {
        if let Some(n) = spec(it.spec.as_str()).and_then(|s| have.get_mut(s.key)) {
            *n += 1;
        }
    }
    let Some(p) = st.people.get_mut(pid) else {
        return;
    };
    let stock = &mut p.econ.stock.0;
    for (key, n) in have {
        // Every name he counts it under: the first keeps the count, the others go to 0.
        let mut names: Vec<GoodId> = stock
            .keys()
            .filter(|g| alias(g.as_str()) == key)
            .cloned()
            .collect();
        if names.is_empty() {
            let Ok(good) = GoodId::new(key) else { continue };
            names.push(good);
        }
        for (i, good) in names.into_iter().enumerate() {
            let to = if i == 0 { n } else { 0 };
            let was = stock.get(&good).copied().unwrap_or(0);
            if to == 0 {
                stock.remove(&good);
            } else {
                stock.insert(good.clone(), to);
            }
            if was != to {
                *st.accounts.world_goods.entry(good).or_default() -= i64::from(to) - i64::from(was);
            }
        }
    }
}

/// Where a thing that is handed over comes to be carried: the slot of its catalogue row, but what is worn goes on the
/// back, for nobody puts it on by taking it; in the bag without a row.
pub fn carry_slot(it: &Item) -> PersonSlot {
    match spec(it.spec.as_str()).map(|s| item_slot(s).0) {
        Some(PersonSlot::Worn) => PersonSlot::Back,
        Some(slot) => slot,
        None => PersonSlot::Bag,
    }
}

/// \[NEW\] Where a thing goes out of the hand: the slot its catalogue row carries it in, a taken off armour on the back;
/// a thing without a row by its kind, into the bag at last. None = it is carried in the hands alone (a staff, a pole):
/// it can be laid down, not put away.
pub fn stow_slot(name: &str, kind: ItemKind) -> Option<PersonSlot> {
    match spec(name).map(|s| item_slot(s).0) {
        Some(PersonSlot::Hand) => None,
        Some(PersonSlot::Worn) => Some(PersonSlot::Back),
        Some(slot) => Some(slot),
        None => Some(match kind {
            ItemKind::Weapon => PersonSlot::Sheath,
            ItemKind::Shield => PersonSlot::Back,
            _ => PersonSlot::Bag,
        }),
    }
}

/// \[NEW\] Too long or too wide for a bag (a hoe, a spear).
pub fn too_big_for_bag(name: &str) -> bool {
    spec(name).is_some_and(|s| matches!(s.size, Size::Large | Size::Huge))
}

fn slot_rank(slot: PersonSlot) -> u8 {
    match slot {
        PersonSlot::Bag => 0,
        PersonSlot::Back => 1,
        PersonSlot::Belt => 2,
        PersonSlot::Sheath => 3,
        PersonSlot::Hand => 4,
        PersonSlot::Worn => 5,
    }
}

/// Things of one catalogue key directly on a person, the handiest to give away first: whole before broken, from the bag
/// before the hand.
fn direct(st: &WorldState, pid: PersonId, key: &str) -> Vec<ItemId> {
    let mut rows: Vec<(bool, u8, ItemId)> = st
        .items
        .on(ActorId::Person(pid))
        .into_iter()
        .filter(|i| spec(i.spec.as_str()).is_some_and(|s| s.key == key))
        .filter_map(|i| match &i.at {
            ItemAt::Person { slot, .. } => {
                Some((i.state == ItemState::Broken, slot_rank(*slot), i.id))
            }
            _ => None,
        })
        .collect();
    rows.sort();
    rows.into_iter().map(|(_, _, id)| id).collect()
}

/// `n` items of a catalogue good that a person has directly on him; None when he has fewer or the good has no row.
pub fn pick(st: &WorldState, pid: PersonId, name: &str, n: usize) -> Option<Vec<ItemId>> {
    let mut ids = direct(st, pid, spec(name)?.key);
    if ids.len() < n {
        return None;
    }
    ids.truncate(n);
    Some(ids)
}

/// The items follow a counted move of goods (`Effect::Thing`) that the mind batch has already booked in the counters.
/// From person to person the things themselves go over, with their owner and their state; to anybody else they are used
/// up; from anybody else they are made on the person. Returns the moves, so that open scenes hear of them.
pub fn carry_things(st: &mut WorldState, effects: &[Effect]) -> Vec<SimEvent> {
    let mut out = Vec::new();
    for ef in effects {
        let Effect::Thing {
            from,
            to,
            good,
            count,
        } = ef
        else {
            continue;
        };
        let (Some(row), Ok(n)) = (spec(good.as_str()), usize::try_from(*count)) else {
            continue;
        };
        let mut picked: Vec<ItemId> = Vec::new();
        if let Party::Person(a) = from {
            picked = direct(st, *a, row.key);
            // Then what he has in a bag.
            let deep: Vec<ItemId> = st
                .items
                .carried(ActorId::Person(*a))
                .into_iter()
                .filter(|i| {
                    spec(i.spec.as_str()).is_some_and(|s| s.key == row.key)
                        && !picked.contains(&i.id)
                })
                .map(|i| i.id)
                .collect();
            picked.extend(deep);
            picked.truncate(n);
        }
        let Party::Person(b) = to else {
            for id in picked {
                drop_record(st, id);
            }
            continue;
        };
        let holder = ActorId::Person(*b);
        for id in &picked {
            // What is inside goes along, and is counted with him who has it now.
            let mut inner: BTreeSet<&'static str> = st
                .items
                .inside(*id)
                .iter()
                .map(|i| i.id)
                .collect::<Vec<_>>()
                .into_iter()
                .flat_map(|i| keys_in(st, i))
                .collect();
            inner.remove(row.key);
            let Some(it) = st.items.get_mut(*id) else {
                continue;
            };
            let at = ItemAt::Person {
                slot: carry_slot(it),
                holder,
            };
            it.at = at.clone();
            if let Party::Person(a) = from {
                if it.owner == Some(ActorId::Person(*a)) {
                    it.owner = Some(holder);
                }
                recount(st, *a, &inner);
            }
            recount(st, *b, &inner);
            out.push(SimEvent::Applied {
                owner: "space".to_string(),
                effect: Box::new(Effect::ItemMoved { item: *id, to: at }),
            });
        }
        if st.people.contains(*b) {
            for _ in picked.len()..n {
                create_on(st, *b, row.key);
            }
        }
    }
    out
}

/// Mass of the counted goods without a catalogue row, kg, and of the food of who has no home to keep it in. A good without
/// a reference mass adds nothing here; `sync_person` reports it.
pub fn uncounted_kg(st: &WorldState, pid: PersonId) -> f64 {
    let Some(p) = st.people.get(pid) else {
        return 0.0;
    };
    let goods: f64 = p
        .econ
        .stock
        .0
        .iter()
        .filter(|(g, _)| spec(g.as_str()).is_none())
        .filter_map(|(g, n)| Some(mass_kg(g.as_str())? * f64::from(*n)))
        .sum();
    let food = if p.ext.home.is_none() && p.econ.home.is_none() {
        p.econ.larder.kg()
    } else {
        0.0
    };
    goods + food
}

/// Carried mass of a person, kg: his things, wet ones with their water, and his counted goods.
pub fn gear_kg(st: &WorldState, pid: PersonId) -> f64 {
    st.items.carried_kg(ActorId::Person(pid)) + uncounted_kg(st, pid)
}

/// Free hands (w1 3.20) among those that work, \[right, left\]: less the grips of what he has in hand, except `without`. A
/// thing for two hands is not held when one of them is lost.
pub fn hands_free(st: &WorldState, pid: PersonId, works: [bool; 2], without: Option<ItemId>) -> u8 {
    let me = ActorId::Person(pid);
    let hands = works.iter().filter(|w| **w).count() as u8;
    let busy = st
        .items
        .on(me)
        .into_iter()
        .filter(|i| i.at.in_hand_of(me) && Some(i.id) != without)
        .map(|i| i.grips.max(1))
        .filter(|grips| *grips < 2 || hands == 2)
        .fold(0u8, u8::saturating_add);
    hands.saturating_sub(busy)
}

/// \[NEW\] What he puts out of his hands to have `short` more of them free, and where to: a thing goes back where it is
/// carried, and what is carried in the hands alone (a staff) or does not go into a bag is laid down at `place`, where he
/// stands. `keep`: what stays in the hand.
pub fn out_of_hands(
    st: &WorldState,
    pid: PersonId,
    short: u8,
    place: Option<PlaceId>,
    keep: impl Fn(&Item) -> bool,
) -> Vec<(ItemId, ItemAt)> {
    let me = ActorId::Person(pid);
    let mut left = short;
    let mut out = Vec::new();
    for it in st.items.on(me) {
        if left == 0 {
            break;
        }
        if !it.at.in_hand_of(me) || st.attached.contains(&it.id) || keep(it) {
            continue;
        }
        let spec = it.spec.as_str();
        let slot = stow_slot(spec, it.kind);
        let to = match slot.filter(|s| *s != PersonSlot::Bag || !too_big_for_bag(spec)) {
            Some(slot) => ItemAt::Person { holder: me, slot },
            None => match place {
                Some(holder) => ItemAt::Place {
                    slot: PlaceSlot::Place,
                    holder,
                    pos: None,
                },
                None => continue,
            },
        };
        left = left.saturating_sub(it.grips.max(1));
        out.push((it.id, to));
    }
    out
}

/// The armour a person wears, as the layers a blow meets \[NEW\]: what is on his body and whole.
pub fn worn_armour(st: &WorldState, pid: PersonId) -> Vec<ArmorLayer> {
    let layers = Catalog::standard().armor;
    st.items
        .on(ActorId::Person(pid))
        .into_iter()
        .filter(|i| {
            i.state != ItemState::Broken
                && matches!(
                    &i.at,
                    ItemAt::Person {
                        slot: PersonSlot::Worn,
                        ..
                    }
                )
        })
        .filter_map(|i| layers.get(alias(i.spec.as_str())).cloned())
        .collect()
}

/// \[NEW\] Lays a thing down at a place; the counter of who had it follows. None for an unknown thing.
pub fn lay_down(
    st: &mut WorldState,
    item: ItemId,
    place: PlaceId,
    pos: Option<Xy>,
) -> Option<SimEvent> {
    let (keys, was) = (keys_in(st, item), st.items.holder_of(item));
    let to = ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: place,
        pos,
    };
    st.items.get_mut(item)?.at = to.clone();
    if let Some(ActorId::Person(pid)) = was {
        recount(st, pid, &keys);
    }
    Some(SimEvent::Applied {
        owner: "space".to_string(),
        effect: Box::new(Effect::ItemMoved { item, to }),
    })
}

/// \[NEW\] What a person held in a hand that has just been lost falls to the ground at his place. `before` is
/// `Body::hands_work` from before the harm: the change decides, not the state, so a second call drops nothing. In a scene
/// the scene does it, with its own hands.
pub fn let_go_of_lost(
    st: &mut WorldState,
    or: &WorldOracles,
    pid: PersonId,
    before: [bool; 2],
    at: Instant,
) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let Some(p) = st
        .people
        .get(pid)
        .filter(|p| p.core.alive && p.scene_held.is_none())
    else {
        return out;
    };
    let Some(now) = p.body.as_ref().map(|b| b.hands_work()) else {
        return out;
    };
    let lost = [before[0] && !now[0], before[1] && !now[1]];
    if lost == [false, false] {
        return out;
    }
    // The gap of an unlisted species is told by the acts.
    let hands = match crate::action::native_profile(st, or, pid) {
        Ok(Some(sp)) => crate::action::hands_of(sp),
        _ => we_body::locomotion::HANDS,
    };
    let slots: Vec<usize> = (0..2usize)
        .take(usize::from(hands))
        .filter(|i| before[*i])
        .collect();
    let me = ActorId::Person(pid);
    let grips: Vec<ItemId> = st
        .items
        .on(me)
        .into_iter()
        .filter(|i| i.at.in_hand_of(me))
        .flat_map(|i| std::iter::repeat_n(i.id, usize::from(i.grips.max(1))))
        .collect();
    let falls: BTreeSet<ItemId> = slots
        .into_iter()
        .zip(grips)
        .filter(|(hand, _)| lost[*hand])
        .map(|(_, id)| id)
        .collect();
    if falls.is_empty() {
        return out;
    }
    let Some(place) = crate::agents::where_at(st, pid, at) else {
        // On a journey: the world keeps no place for what falls on a road.
        out.extend(st.gap("sim.gear.no_place_to_fall", format!("{pid:?}")));
        return out;
    };
    for id in falls {
        out.extend(lay_down(st, id, place, None));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::apply_effects;
    use crate::tests::{oracles, world};
    use we_core::units::Money;

    fn good(k: &str) -> GoodId {
        GoodId::new(k).expect("good")
    }
    fn stock(st: &WorldState, p: PersonId) -> BTreeMap<String, u32> {
        st.person(p)
            .expect("p")
            .econ
            .stock
            .0
            .iter()
            .map(|(g, n)| (g.as_str().to_string(), *n))
            .collect()
    }
    /// Gives a person these goods and nothing else, with their items.
    fn give(st: &mut WorldState, p: PersonId, goods: &[(&str, u32)]) {
        st.people.get_mut(p).expect("p").econ.stock.0 =
            goods.iter().map(|(k, n)| (good(k), *n)).collect();
        materialize_items(st, p);
    }
    fn the(st: &WorldState, p: PersonId, key: &str) -> ItemId {
        st.items
            .on(ActorId::Person(p))
            .into_iter()
            .find(|i| i.spec.as_str() == key)
            .map(|i| i.id)
            .expect("he has it")
    }
    fn to_slot(st: &mut WorldState, id: ItemId, slot: PersonSlot) {
        let it = st.items.get_mut(id).expect("item");
        it.at = ItemAt::Person {
            slot,
            holder: it.at.holder_actor().expect("held"),
        };
    }
    fn total(st: &WorldState, key: &str) -> i64 {
        let people: i64 = st
            .people
            .iter()
            .map(|(_, p)| i64::from(p.econ.stock.count(&good(key))))
            .sum();
        people
            + st.accounts
                .world_goods
                .get(&good(key))
                .copied()
                .unwrap_or(0)
    }

    #[test]
    fn aliases_and_masses() {
        assert_eq!(alias("shield"), "shield_round");
        assert_eq!(spec("plate").map(|s| s.key), Some("plate_2mm"));
        assert_eq!(
            (alias("fire_striker"), alias("boar_spear")),
            ("flint_steel", "spear")
        );
        assert!(mass_kg("unobtainium").is_none());
        assert!(
            (mass_kg("mail").unwrap_or(0.0) + mass_kg("helmet").unwrap_or(0.0) - 11.0).abs() < 1e-9
        );
        assert_eq!(
            (mass_kg("blanket"), mass_kg("needle"), mass_kg("cloak")),
            (Some(1.5), Some(0.002), Some(1.5))
        );
        assert!(
            mass_kg("groceries").is_none(),
            "food has the weight of its lots"
        );
        // One row for a key, in one of the two tables, and every weapon and armour has its row in the fight tables.
        let keys: Vec<&str> = CATALOG
            .iter()
            .map(|s| s.key)
            .chain(MASS_KG.iter().map(|(k, _)| *k))
            .collect();
        assert_eq!(keys.iter().collect::<BTreeSet<_>>().len(), keys.len());
        let fight = Catalog::standard();
        for s in CATALOG {
            assert!(s.mass_kg > 0.0 && alias(s.key) == s.key, "{}", s.key);
            assert!(
                !s.weapon || fight.weapon(we_checks::combat::weapon_row(s.key)).is_ok(),
                "{}",
                s.key
            );
            assert!(!s.armour || fight.armor_layer(s.key).is_ok(), "{}", s.key);
        }
    }

    #[test]
    fn one_thing_has_one_count_under_all_its_names() {
        let or = oracles(false);
        let (mut st, ids) = world(61, &or);
        let me = ids[2];
        give(&mut st, me, &[("shield", 1)]);
        assert_eq!(materialize_items(&mut st, me), (0, 0));
        let id = create_on(&mut st, me, "shield_round").expect("a second one");
        let keys = keys_in(&st, id);
        recount(&mut st, me, &keys);
        assert_eq!(stock(&st, me), BTreeMap::from([("shield".to_string(), 2)]));
        let keys = keys_in(&st, id);
        recount(&mut st, me, &keys);
        assert_eq!(materialize_items(&mut st, me), (0, 0));
        // The counter is the lower number: the newest goes.
        give(&mut st, me, &[("shield", 1)]);
        assert!(st.items.get(id).is_none() && the(&st, me, "shield_round") < id);
    }

    #[test]
    fn laying_down_and_picking_up_makes_nothing_and_loses_nothing() {
        let or = oracles(false);
        let (mut st, ids) = world(61, &or);
        let me = ids[2];
        give(&mut st, me, &[("axe", 1)]);
        let (before, axe, place) = (total(&st, "axe"), the(&st, me, "axe"), PlaceId(700));
        let ev = lay_down(&mut st, axe, place, None);
        assert!(matches!(ev, Some(SimEvent::Applied { .. })));
        assert_eq!(
            (
                st.items.place_of(axe),
                stock(&st, me).get("axe"),
                total(&st, "axe")
            ),
            (Some(place), None, before)
        );
        assert!(
            sync(&mut st)
                .iter()
                .all(|e| !matches!(e, SimEvent::Applied { .. }))
                && st.items.carried(ActorId::Person(me)).is_empty()
        );
        let now = st.now;
        let up = Effect::ItemMoved {
            item: axe,
            to: ItemAt::Person {
                slot: PersonSlot::Hand,
                holder: ActorId::Person(me),
            },
        };
        apply_effects(&mut st, &or, &[up], None, now).expect("picked up");
        assert_eq!(
            (stock(&st, me).get("axe"), total(&st, "axe")),
            (Some(&1), before)
        );
        assert_eq!(lay_down(&mut st, ItemId(u64::MAX), place, None), None);
    }

    #[test]
    fn hands_and_load_are_those_of_the_things() {
        let or = oracles(false);
        let (mut st, ids) = world(61, &or);
        let me = ids[2];
        let both = [true, true];
        give(&mut st, me, &[("spear", 1), ("shield", 1), ("blanket", 2)]);
        assert_eq!(hands_free(&st, me, both, None), 2, "both hang on his back");
        // He has no home to keep his food in, so he has it on him.
        let p = st.people.get(me).expect("me");
        assert!(p.ext.home.is_none() && p.econ.home.is_none());
        let food = p.econ.larder.kg();
        assert!(
            (gear_kg(&st, me) - (6.5 + 3.0 + food)).abs() < 1e-9
                && (uncounted_kg(&st, me) - 3.0 - food).abs() < 1e-9
        );
        give(&mut st, me, &[("bow", 1)]);
        let bow = the(&st, me, "bow");
        to_slot(&mut st, bow, PersonSlot::Hand);
        assert_eq!(
            (
                hands_free(&st, me, both, None),
                hands_free(&st, me, both, Some(bow))
            ),
            (0, 2)
        );
        assert_eq!(
            hands_free(&st, me, [true, false], None),
            1,
            "nobody holds a bow with one hand"
        );
        give(&mut st, me, &[("sword", 1)]);
        let sword = the(&st, me, "sword");
        to_slot(&mut st, sword, PersonSlot::Hand);
        assert_eq!(
            (
                hands_free(&st, me, both, None),
                hands_free(&st, me, both, Some(sword))
            ),
            (1, 2)
        );
        assert_eq!(
            (
                hands_free(&st, me, [false, true], None),
                hands_free(&st, me, [false, false], None)
            ),
            (0, 0)
        );
        // Armour taken off fills a hand and guards nobody.
        give(&mut st, me, &[("mail", 1), ("helmet", 1)]);
        assert_eq!(worn_armour(&st, me).len(), 2);
        let mail = the(&st, me, "mail");
        to_slot(&mut st, mail, PersonSlot::Hand);
        assert_eq!(
            (worn_armour(&st, me).len(), hands_free(&st, me, both, None)),
            (1, 1)
        );
        let helmet = the(&st, me, "helmet");
        st.items.get_mut(helmet).expect("helmet").state = ItemState::Broken;
        assert!(worn_armour(&st, me).is_empty());
    }

    #[test]
    fn a_counted_gift_hands_over_the_thing_itself() {
        let or = oracles(false);
        let (mut st, ids) = world(61, &or);
        let (a, b) = (ids[2], ids[3]);
        give(&mut st, a, &[("sword", 1)]);
        give(&mut st, b, &[]);
        let sword = the(&st, a, "sword");
        st.items.get_mut(sword).expect("sword").state = ItemState::Broken;
        let now = st.now;
        let thing = |from: Party, to: Party, count: i32| Effect::Thing {
            from,
            to,
            good: good("sword"),
            count,
        };
        let ev = apply_effects(
            &mut st,
            &or,
            &[thing(Party::Person(a), Party::Person(b), 1)],
            None,
            now,
        )
        .expect("given");
        assert!(ev.iter().any(|e| matches!(e, SimEvent::Applied { effect, .. } if matches!(effect.as_ref(), Effect::ItemMoved { item, .. } if *item == sword))));
        let it = st.items.get(sword).expect("the same sword");
        assert_eq!(
            (it.at.holder_actor(), it.owner, it.state),
            (
                Some(ActorId::Person(b)),
                Some(ActorId::Person(b)),
                ItemState::Broken
            )
        );
        assert!(st.items.carried(ActorId::Person(a)).is_empty());
        assert_eq!(
            (materialize_items(&mut st, a), materialize_items(&mut st, b)),
            ((0, 0), (0, 0))
        );
        // Sold to the world it is gone; bought there it is a new one.
        apply_effects(
            &mut st,
            &or,
            &[thing(Party::Person(b), Party::World, 1)],
            None,
            now,
        )
        .expect("sold");
        assert!(st.items.get(sword).is_none());
        apply_effects(
            &mut st,
            &or,
            &[thing(Party::World, Party::Person(b), 2)],
            None,
            now,
        )
        .expect("bought");
        assert_eq!(
            (
                st.items.carried(ActorId::Person(b)).len(),
                materialize_items(&mut st, b)
            ),
            (2, (0, 0))
        );
    }

    #[test]
    fn the_handiest_is_picked_first() {
        let or = oracles(false);
        let (mut st, ids) = world(61, &or);
        let me = ids[2];
        give(&mut st, me, &[("knife", 3)]);
        let knives = direct(&st, me, "knife");
        to_slot(&mut st, knives[0], PersonSlot::Hand);
        st.items.get_mut(knives[1]).expect("knife").state = ItemState::Broken;
        assert_eq!(
            pick(&st, me, "knife", 3),
            Some(vec![knives[2], knives[0], knives[1]])
        );
        assert_eq!(pick(&st, me, "knife", 1), Some(vec![knives[2]]));
        assert_eq!(
            (pick(&st, me, "knife", 4), pick(&st, me, "groceries", 1)),
            (None, None)
        );
        give(&mut st, me, &[("mail", 1)]);
        assert_eq!(
            st.items.get(the(&st, me, "mail")).map(carry_slot),
            Some(PersonSlot::Back),
            "nobody puts it on by taking it"
        );
    }

    /// The hand that is lost lets go; the other one, and a second call, drop nothing.
    #[test]
    fn a_lost_hand_lets_go() {
        let or = oracles(false);
        let (mut st, ids) = world(61, &or);
        let me = ids[2];
        let (who, here, now) = (ActorId::Person(me), PlaceId(700), st.now);
        st.whereabouts.relocate(who, here, None, now);
        give(&mut st, me, &[("sword", 1), ("buckler", 1)]);
        for key in ["sword", "buckler"] {
            let id = the(&st, me, key);
            to_slot(&mut st, id, PersonSlot::Hand);
        }
        let held = direct(&st, me, "sword")[0].min(direct(&st, me, "buckler")[0]);
        assert!(
            let_go_of_lost(&mut st, &or, me, [true, true], now).is_empty(),
            "both hands work"
        );
        let arm = we_body::types::Wound::new(
            we_core::id::WoundId(1),
            we_core::scale::BodyPart::RightArm,
            we_contracts::scales::WoundKind::Cut,
            5,
            0.0,
            now,
        );
        st.people
            .get_mut(me)
            .and_then(|p| p.body.as_mut())
            .expect("a body")
            .add_wound(arm, &mut Vec::new());
        let works = st
            .person(me)
            .expect("me")
            .body
            .as_ref()
            .map(|b| b.hands_work());
        assert_eq!(works, Some([false, true]));
        // The things lie over the hands in the order of their ids, right first.
        assert_eq!(let_go_of_lost(&mut st, &or, me, [true, true], now).len(), 1);
        assert_eq!(st.items.place_of(held), Some(here));
        assert_eq!(st.items.on(who).len(), 1);
        assert_eq!(stock(&st, me).values().sum::<u32>(), 1, "the count follows");
        assert!(let_go_of_lost(&mut st, &or, me, [false, true], now).is_empty());
    }
}
