//! The nodes of the tree as crafts (`data/crafts.json`): what each asks of those who keep it, and which trades of a
//! settlement live by it. The law is that of `we_mind::mind::lore`.

use super::chronicle::canon_mask::M;
use super::chronicle::Living;
use super::tree::{KnowMask, Node, BASE};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;
use we_core::math;
use we_mind::mind::lore::{better, Craft};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    steps: u8,
    step_h: f64,
    asked_h: f64,
    thing_half_y: f64,
    #[serde(default)]
    trades: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    #[serde(rename = "about")]
    _about: String,
    crafts: BTreeMap<String, Row>,
}

struct Crafts {
    of: Vec<Craft>,
    /// The nodes a trade lives by.
    trades: BTreeMap<String, KnowMask>,
}

static CRAFTS: LazyLock<Crafts> = LazyLock::new(|| {
    let t: Table = serde_json::from_str(include_str!("../../data/crafts.json"))
        .unwrap_or_else(|e| unreachable!("the shipped table of crafts is valid: {e}"));
    assert_eq!(t.crafts.len(), Node::ALL.len(), "a row for every node");
    let mut trades: BTreeMap<String, KnowMask> = BTreeMap::new();
    let of = Node::ALL
        .iter()
        .map(|n| {
            let r = &t.crafts[n.name()];
            for trade in &r.trades {
                *trades.entry(trade.clone()).or_default() |= n.bit();
            }
            Craft {
                steps: r.steps,
                step_h: r.step_h,
                asked_h: r.asked_h,
                thing_half_y: r.thing_half_y,
            }
        })
        .collect();
    Crafts { of, trades }
});

/// What a node asks of the heads that keep it.
pub fn craft(n: Node) -> &'static Craft {
    &CRAFTS.of[n.index()]
}

/// The nodes a trade lives by; none = anybody can do it, or it belongs to the machines.
pub fn of_trade(trade: &str) -> KnowMask {
    CRAFTS.trades.get(trade).copied().unwrap_or(0)
}

/// Hours beside a master in which a trade is learned: those of the plainest of its crafts.
pub fn trade_h(trade: &str) -> f64 {
    let nodes = of_trade(trade);
    let hours = Node::ALL.into_iter().filter(|n| nodes & n.bit() != 0);
    hours
        .map(|n| craft(n).whole_h())
        .fold(f64::INFINITY, f64::min)
}

/// Hours a year that one inhabitant asks of all these crafts.
pub fn asked_h(mask: KnowMask) -> f64 {
    let known = Node::ALL.iter().filter(|n| mask & n.bit() != 0);
    known.map(|n| craft(*n).asked_h).sum()
}

/// What a settlement can do with those it meets without a journey.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Held {
    pub crafts: M,
    /// Better ways found at the work, by trade, of the best of its crafts; only trades that have any.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub better: BTreeMap<String, u8>,
    /// The hardest metal the land around works; blades come from there. None = none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub land_metal: Option<String>,
    /// The calendar year of which this is told.
    #[serde(default)]
    pub year: i64,
}

/// \[NEW\] What the land around a settlement knows in a year, and the people there who can keep it.
#[derive(Clone, Debug, PartialEq)]
pub struct Lore {
    pub year: i64,
    pub known: KnowMask,
    /// Better ways by node.
    pub finer: Vec<u8>,
    pub living: Living,
    /// Those whom one meets there without a journey.
    pub people: f64,
    /// What the generations before left there; it counts for who sees the settlement for the first time.
    pub left: KnowMask,
}

impl Lore {
    fn held(&self, crafts: KnowMask) -> Held {
        Held {
            year: self.year,
            ..Held::of(crafts, self.known, &self.finer)
        }
    }

    /// The settlement as the generations before left it.
    pub fn start(&self) -> Held {
        self.held(self.left)
    }

    /// What becomes of the crafts it held (`was`) by this year. A craft lives as long as one of its people has it in his hands
    /// (`can` = does somebody known by name do the trade); of the others the last master dies without an heir as often as the
    /// law says, and what the land knows comes back over the roads as often. `draw` = a number of 0..1 for each node.
    pub fn after(
        &self,
        was: &Held,
        can: impl Fn(&str) -> bool,
        draw: impl Fn(Node) -> f64,
    ) -> Held {
        let years = self.year.saturating_sub(was.year) as f64;
        if !(years > 0.0) {
            return was.clone();
        }
        let (mut had, mut kept) = (was.crafts.0, 0);
        for (_, nodes) in CRAFTS.trades.iter().filter(|t| can(t.0)) {
            if had & nodes == 0 {
                // Who comes with a trade that nobody has here brings the plainest of its crafts that the land knows: nobody
                // has learned from nobody.
                let of = Node::ALL
                    .into_iter()
                    .filter(|n| nodes & self.known & n.bit() != 0);
                let plain = of.min_by(|a, b| craft(*a).whole_h().total_cmp(&craft(*b).whole_h()));
                had |= plain.map_or(0, Node::bit);
            }
            kept |= had & nodes;
        }
        let all = self.known | had;
        let asked = asked_h(all);
        let mut wanted: Vec<Node> = Node::ALL
            .into_iter()
            .filter(|n| all & !BASE & n.bit() != 0)
            .collect();
        wanted.sort_by(|a, b| craft(*b).asked_h.total_cmp(&craft(*a).asked_h));
        let (mut out, mut busy) = (all & BASE, 0.0);
        for n in wanted {
            let c = craft(n).finer(self.finer.get(n.index()).copied().unwrap_or(0));
            let hands = c.hands(self.people, asked, &self.living.folk);
            let t = self.living.turns(&c, self.people, asked, busy + hands);
            let comes = if self.known & n.bit() != 0 {
                t.comes_y
            } else {
                0.0
            };
            // Of circles that had it, and of those that had not, so many have it after the years.
            let both = comes + t.lost_y;
            let rest = math::exp(-both * years);
            let part = comes / both.max(1e-300);
            let part = if had & n.bit() != 0 {
                part + (1.0 - part) * rest
            } else {
                part * (1.0 - rest)
            };
            if kept & n.bit() != 0 || draw(n) < part {
                out |= n.bit();
                busy += hands;
            }
        }
        self.held(out)
    }
}

/// The hardest metal among these crafts.
fn metal_of(crafts: KnowMask) -> Option<&'static str> {
    let known = [
        (Node::Iron, "iron"),
        (Node::Bronze, "bronze"),
        (Node::Copper, "copper"),
    ];
    let of = known.into_iter().find(|(n, _)| crafts & n.bit() != 0);
    of.map(|(_, metal)| metal)
}

impl Held {
    /// `known` = the crafts of the whole land, `finer` = their better ways by node.
    pub fn of(crafts: KnowMask, known: KnowMask, finer: &[u8]) -> Held {
        let ways = |nodes: KnowMask| {
            let of = Node::ALL.iter().filter(|n| nodes & crafts & n.bit() != 0);
            of.filter_map(|n| finer.get(n.index())).max().copied()
        };
        let trades = CRAFTS.trades.iter();
        let better =
            trades.filter_map(|(t, nodes)| Some((t.clone(), ways(*nodes).filter(|w| *w > 0)?)));
        Held {
            crafts: M(crafts),
            better: better.collect(),
            land_metal: metal_of(known).map(String::from),
            year: 0,
        }
    }

    /// The metal its own smiths work; None = they know none.
    pub fn metal(&self) -> Option<&'static str> {
        metal_of(self.crafts.0)
    }

    /// What the better ways make of the work of a trade, 1 = none.
    pub fn work(&self, trade: &str) -> f64 {
        better(self.better.get(trade).copied().unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_craft_is_lost_with_its_last_master_and_comes_back_over_the_roads() {
        let mind = crate::civ::Body::MAN.mind;
        let known = BASE | Node::Firing.bit() | Node::Copper.bit() | Node::Farming.bit();
        let lore = |people: f64, year: i64| Lore {
            year,
            known,
            finer: Vec::new(),
            living: Living::of(mind, 18.0, 1.0, 0.0, 1.0, (0.0, 0.0)),
            people,
            left: known,
        };
        let row = we_core::rng::Stream::root(we_core::id::WorldSeed(3));
        let count = |people: f64, start: KnowMask, can: bool| {
            let lives = |k: u64| {
                let mut held = Held {
                    crafts: M(start),
                    ..lore(people, 0).start()
                };
                for y in 1..=300 {
                    let draw = |n: Node| row.unit((k, y, n.index() as u64));
                    held = lore(people, y).after(&held, |t| can && t == "smith", draw);
                }
                held.crafts.0 & Node::Copper.bit() != 0
            };
            (0..100).filter(|k| lives(*k)).count()
        };
        let stands = |people: f64| {
            let l = lore(people, 0);
            let asked = asked_h(known);
            l.living.spread(craft(Node::Copper), people, asked, 3.0).0
        };
        // From nothing and from everything it comes to the same: the part of such circles that has it.
        for people in [150.0, 2000.0] {
            let (a, b) = (count(people, BASE, false), count(people, known, false));
            let want = 100.0 * stands(people);
            assert!(
                (a as f64 - want).abs() < 25.0 && (b as f64 - want).abs() < 25.0,
                "{people}: {a} {b} {want}"
            );
        }
        // A smith among them keeps it and brings it.
        assert_eq!(count(40.0, BASE, true), 100);
        // The same year asked twice changes nothing.
        let held = lore(40.0, 5).start();
        assert_eq!(lore(40.0, 5).after(&held, |_| false, |_| 1.0), held);
    }

    #[test]
    fn every_node_is_a_craft_and_every_trade_is_known() {
        for n in Node::ALL {
            let c = craft(n);
            assert!(c.steps > 0 && c.step_h > 0.0 && c.asked_h > 0.0 && c.thing_half_y > 0.0);
        }
        assert_ne!(of_trade("smith") & Node::Iron.bit(), 0);
        // A village that knows copper in a land of bronze: its own knives are of copper, those it buys of bronze.
        let copper = Node::Copper.bit() | Node::Firing.bit();
        let held = Held::of(copper, copper | Node::Bronze.bit(), &[3; 81]);
        assert_eq!(
            (held.metal(), held.land_metal.as_deref()),
            (Some("copper"), Some("bronze"))
        );
        assert!(held.work("potter") > 1.0 && held.work("smith") == 1.0);
        assert_eq!(of_trade("programmer"), 0);
        assert!(trade_h("smith") > trade_h("farmer"));
        let pack = crate::household::HouseholdPack::builtin();
        for t in CRAFTS.trades.keys() {
            assert!(pack.jobs.iter().any(|j| j.occupation == *t), "{t}");
        }
    }
}
