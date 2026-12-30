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

pub const KNOWN: &[Known] = &[
    Known {
        flow: "cash: world > person",
        reason: "wages and pensions of employers and payers outside the simulated people; only their net is kept (Accounts::world_cash)",
    },
    Known {
        flow: "cash: person > world",
        reason: "shops, landlords and dues outside the simulated people; the coins go back to where the wages come from",
    },
    Known {
        flow: "good groceries: world > person",
        reason: "bought in a shop whose stock is not simulated, or paid in kind; the harvest of a site is a number of the site",
    },
    Known {
        flow: "good groceries: person > world",
        reason: "used up in the kitchen: a unit of groceries is cooked into three portions",
    },
    Known {
        flow: "good portion: world > person",
        reason: "comes out of the kitchen, three for each unit of groceries that went in",
    },
    Known {
        flow: "good portion: person > world",
        reason: "eaten: its energy is in the body from then on, and the counter ends there",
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
        flow: "wood: world > hearth",
        reason: "the daily firewood of a household is a number from its heat need, no forest and no pile gives it; no row tells of it, so only this line does",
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
