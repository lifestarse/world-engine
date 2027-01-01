//! The one list of places where something enters or leaves the modelled world without a holder on the other side.
//! A flow that is not in it fails the tests: either it gets a holder, or a line with a reason here.

/// A known source or sink.
#[derive(Copy, Clone, Debug)]
pub struct Known {
    /// `cash: world > person`, `good <name>: person > world`, `thing <spec>: appears`, and `tool <name>: ...` for a good
    /// of the catalogue of things in the balance of a skip; a `*` stands for any name.
    pub flow: &'static str,
    pub reason: &'static str,
}

/// Rows of which a world whose time is cut otherwise tells others on purpose, each with the reason (`apart::first_apart`).
pub const CUT: &[(&str, &str)] = &[
    (
        "world.event advanced",
        "one for each run that was asked for",
    ),
    ("world.event long_skip", "one for each skip"),
    (
        "world.event site_lod",
        "a skip takes each settlement out of focus at its start and back at its end",
    ),
    (
        "sim.event lod_changed",
        "the same of everybody who lives there",
    ),
];

/// A fault that waits, and no intention: these rows carry another instant when time is cut otherwise. Who sets out near the end
/// of a piece begins his act after it, and `daily::clock_advance::stamp` (we-sim) cuts the instant of the row down to that end.
/// What the rows say and their order are the same. This list goes when the rows are told at the instant somebody sets out.
pub const STAMPED: &[(&str, &str)] = &[
    ("sim.event action", "told at the beginning of the act"),
    ("sim.event arrived", "told after the act he came for"),
    ("sim.event mind", "told after the act it is of"),
];

/// The same of a world that was saved and opened.
pub const SAVED: &[(&str, &str)] = &[("world.event resumed", "one for each time it was opened")];

pub const KNOWN: &[Known] = &[
    Known {
        flow: "cash: world > person",
        reason: "what a newcomer brings along, and pensions of payers outside the simulated people; only their net is kept (Accounts::world_cash). Wages come out of the till of the settlement, which holds what was paid into it",
    },
    Known {
        flow: "cash: person > world",
        reason: "losses and dues to nobody who is modelled; shops, landlords and builders are paid into the till of the settlement",
    },
    Known {
        flow: "food *: world > person",
        reason: "bought off the stall of the settlement or paid in kind; the stall is no person, its food came out of Sink::Grown and is in the book of matter",
    },
    Known {
        flow: "food *: person > world",
        reason: "eaten, thrown away or brought to the stall; the book of matter has every grain of it",
    },
    Known {
        flow: "good pouch: person > world",
        reason: "left by the dead without kin in a land without a country, like the tools below; a pouch is no thing of the catalogue",
    },
    Known {
        flow: "good herb_pouch: person > world",
        reason: "as the pouch: the estate of who died without kin in a land without a country",
    },
    Known {
        flow: "tool *: person > world",
        reason: "over a skip: who dies without kin in a land without a country leaves his tools to nobody; only the net of a tool is seen",
    },
    Known {
        flow: "tool *: world > person",
        reason: "over a skip: newcomers bring the tools of their trade along; only the net of a tool is seen",
    },
    Known {
        flow: "ware *: out of the store",
        reason: "bought at the store of the settlement, where a ware is weight and no thing yet (we_sim::wares); what is over the till sells and what lacks it buys, so nothing comes for free",
    },
    Known {
        flow: "ware *: is used up",
        reason: "burnt on the hearth, tied round a wound or worn out; the book of matter has what became of it",
    },
    Known {
        flow: "thing fur_coat: appears",
        reason: "the clothes of who comes into the world: the nameless of the settlement made them and it leaves their store (we_sim::trade::outfit); in a land with nobody around, as in the bare worlds of the tests, no such store is kept",
    },
    Known {
        flow: "thing hose: appears",
        reason: "as the fur coat: clothes of who comes into the world where nobody lives around",
    },
    Known {
        flow: "thing mittens: appears",
        reason: "as the fur coat: clothes of who comes into the world where nobody lives around",
    },
    Known {
        flow: "thing tunic: appears",
        reason: "as the fur coat: clothes of who comes into the world where nobody lives around",
    },
    Known {
        flow: "wood: world > hearth",
        reason: "a home burns its own pile; the brushwood that is missing for a fire comes out of the woods of the site (we_sim::woods), which this flow does not see",
    },
];

fn fits(pattern: &str, flow: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == flow,
        Some((head, tail)) => {
            flow.len() >= head.len() + tail.len() && flow.starts_with(head) && flow.ends_with(tail)
        }
    }
}

/// The flows that no line of the list covers.
pub fn unknown<'a>(seen: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    seen.into_iter()
        .filter(|f| !KNOWN.iter().any(|k| fits(k.flow, f)))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_has_its_reason_and_stands_once() {
        for (i, k) in KNOWN.iter().enumerate() {
            assert!(k.reason.len() > 20, "{} has no reason", k.flow);
            assert!(
                !KNOWN[..i].iter().any(|o| o.flow == k.flow),
                "{} twice",
                k.flow
            );
        }
    }

    #[test]
    fn what_is_not_in_the_list_is_told() {
        let new = "cash: moon > person".to_string();
        assert_eq!(unknown([&new]), std::slice::from_ref(&new));
        assert!(fits("good *: person > world", "good soap: person > world"));
        assert!(!fits("good *: person > world", "good soap: world > person"));
    }
}
