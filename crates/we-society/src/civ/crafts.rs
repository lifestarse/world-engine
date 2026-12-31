//! The nodes of the tree as crafts (`data/crafts.json`): what each asks of those who keep it, and which trades of a
//! settlement live by it. The law is that of `we_mind::mind::lore`.

use super::chronicle::canon_mask::M;
use super::tree::{KnowMask, Node};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;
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
    hours.map(|n| craft(n).whole_h()).fold(f64::INFINITY, f64::min)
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
}

/// The hardest metal among these crafts.
fn metal_of(crafts: KnowMask) -> Option<&'static str> {
    let known = [(Node::Iron, "iron"), (Node::Bronze, "bronze"), (Node::Copper, "copper")];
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
        let better = trades.filter_map(|(t, nodes)| Some((t.clone(), ways(*nodes).filter(|w| *w > 0)?)));
        Held {
            crafts: M(crafts),
            better: better.collect(),
            land_metal: metal_of(known).map(String::from),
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
    fn every_node_is_a_craft_and_every_trade_is_known() {
        for n in Node::ALL {
            let c = craft(n);
            assert!(c.steps > 0 && c.step_h > 0.0 && c.asked_h > 0.0 && c.thing_half_y > 0.0);
        }
        assert_ne!(of_trade("smith") & Node::Iron.bit(), 0);
        // A village that knows copper in a land of bronze: its own knives are of copper, those it buys of bronze.
        let copper = Node::Copper.bit() | Node::Firing.bit();
        let held = Held::of(copper, copper | Node::Bronze.bit(), &[3; 81]);
        assert_eq!((held.metal(), held.land_metal.as_deref()), (Some("copper"), Some("bronze")));
        assert!(held.work("potter") > 1.0 && held.work("smith") == 1.0);
        assert_eq!(of_trade("programmer"), 0);
        assert!(trade_h("smith") > trade_h("farmer"));
        let pack = crate::household::HouseholdPack::builtin();
        for t in CRAFTS.trades.keys() {
            assert!(pack.jobs.iter().any(|j| j.occupation == *t), "{t}");
        }
    }
}
