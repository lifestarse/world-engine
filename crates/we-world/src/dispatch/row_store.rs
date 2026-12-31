//! \[NEW\] Which store of the world a result row of the class tables ends in, and which classes promise something nobody
//! can carry out: the one table the residue is applied by and the judge refuses by.

use super::*;
use we_contracts::scales::{AidKind, TieScale};

/// The store a symbolic row of body care, trades or play ends in.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum RowStore {
    /// The one care of wounds (`we_sim::care`, `we_body::care`).
    Aid(AidKind),
    /// A cleaning or a dressing that made the wound worse.
    WoundWorse,
    /// A medicine into the body.
    Dose,
    Hygiene,
    /// A tie towards the actor, and by how much.
    Tie(TieScale, i8),
    Practice,
    Mood,
    /// A sleeper is shaken awake.
    Wake,
    /// The thing goes to the end of the way the row names.
    MoveThing,
    /// The thing goes into the hands of the other and is his.
    HandOver,
    /// Known without a roll of its own: the pipeline, the exchange or the rites do it.
    Elsewhere,
    /// Asking for work: an offer that waits for an answer.
    JobOffer,
}

/// The owner of a row by its words; None = nothing in the world keeps it.
pub(crate) fn row_store(what: &str, key: &str, delta: &str) -> Option<RowStore> {
    use RowStore::*;
    Some(match (what, key, delta) {
        ("mood", ..) => Mood,
        ("wound", _, "bandaged" | "closed_partly") => Aid(AidKind::Bandage),
        ("wound", _, "tourniquet") => Aid(AidKind::Tourniquet),
        ("wound", _, "pressed") => Aid(AidKind::Press),
        ("wound", _, "clean" | "clean_partly") => Aid(AidKind::Clean),
        ("wound", _, "closed") => Aid(AidKind::Debride),
        ("wound", _, "dirtied" | "torn_more" | "widened") => WoundWorse,
        ("state", "body.dose", _) => Dose,
        ("state", "body.clean", "restore" | "improve") => Hygiene,
        ("state", "body.asleep", "set:false") | ("state", "body.conscious", "rouse") => Wake,
        ("state", "thing.where", _) | ("at", "patient" | "material", _)
            // A row of the table names the role, a bound one the id of what it is.
            if !matches!(delta, "stack" | "seat" | "other_shore") =>
        {
            MoveThing
        }
        ("owner_hold", ..) => HandOver,
        // [unverified]
        ("tie", "actor", "warm") => Tie(TieScale::Close, 2),
        ("tie", "actor", "resent") => Tie(TieScale::Grudge, 4),
        ("tie", "actor", "respect_down") => Tie(TieScale::Respect, -3),
        ("skill", "athletics" | "trade", "practice") => Practice,
        ("known", "work_offer", _) => JobOffer,
        ("owner" | "rite", ..) => Elsewhere,
        _ => return None,
    })
}

/// Whether what a row changes is only the inside of the people of the act: their mood, a need, what they think of each
/// other, their practice.
fn inner(what: &str) -> bool {
    matches!(what, "mood" | "need" | "tie" | "skill")
}

/// Whether a class can keep what it promises: the rows of its success, or for a class that changes only the people in it
/// any of them, have a store.
fn kept(rows: &[(&str, &str, &str)]) -> bool {
    let owned = |r: &(&str, &str, &str)| row_store(r.0, r.1, r.2).is_some();
    if rows.iter().all(|r| inner(r.0)) {
        // The core and the social families keep moods, ties and practice themselves.
        return !rows.is_empty();
    }
    rows.iter().any(|r| !inner(r.0) && owned(r))
}

/// The rows a class of a table has for its best result.
fn best(fx: &BTreeMap<String, Vec<Vec<String>>>) -> Vec<(&str, &str, &str)> {
    let rows = ["full", "win"]
        .into_iter()
        .filter_map(|g| fx.get(g))
        .flatten();
    rows.filter_map(|r| match &r[..] {
        [_, what, key, rest @ ..] => Some((
            what.as_str(),
            key.as_str(),
            rest.first().map_or("", String::as_str),
        )),
        _ => None,
    })
    .collect()
}

/// The classes that promise a change of the world, of a body or of another person which nobody can carry out: they are not
/// offered, and who asks for one is refused before he begins. A class that is its own result, or that a verb of the world
/// does, says so in its table (`own_result`, `verb`).
pub(crate) fn shut_classes() -> BTreeSet<ClassId> {
    let mut out: BTreeSet<ClassId> = we_acts_social::names::no_owner()
        .iter()
        .filter_map(|c| ClassId::new(c.as_str()).ok())
        .collect();
    let mut shut = |name: &str, kept: bool| {
        if !kept {
            out.extend(ClassId::new(name).ok());
        }
    };
    for (name, c) in &we_acts_material::body_care::data().classes {
        let done = c.own_result || c.verb.is_some();
        shut(name, done || kept(&best(&c.fx)));
    }
    for (name, c) in &we_acts_material::trades::data().classes {
        // A step that is the act of another class has no runner of its own: it is asked for by its name.
        let chained = c.plan.iter().flatten().any(|s| s.starts_with('@'));
        let done = c.own_result || c.verb.is_some() || c.made.is_some();
        shut(name, done || !chained && kept(&best(&c.fx)));
    }
    for c in we_acts_social::paf::catalogue() {
        let rows: Vec<(&str, &str, &str)> =
            c.fx.iter()
                .filter(|(g, _)| matches!(g.key(), "full" | "win" | "full+custom"))
                .flat_map(|(_, rows)| rows)
                .map(|r| (r.what.key(), r.key.as_str(), r.delta.as_str()))
                // What he knows or vowed is kept by the records of the people who were there.
                .filter(|r| !matches!(r.0, "known" | "record"))
                .collect();
        let done = c.own_result || c.made.is_some() || c.delegate.is_some();
        shut(
            &format!("{}.{}", we_acts_social::paf::FAMILY, c.name),
            done || c.fx.is_empty() || rows.is_empty() || kept(&rows),
        );
    }
    out
}

/// The verb of the world that does a class of the tables, when its row names one.
pub(crate) fn verb_of_class(cls: &ClassId) -> Option<&'static str> {
    let name = cls.as_str();
    let care = we_acts_material::body_care::data().classes.get(name);
    let verb = care.map_or_else(
        || {
            let trades = &we_acts_material::trades::data().classes;
            trades.get(name).and_then(|c| c.verb.as_deref())
        },
        |c| c.verb.as_deref(),
    )?;
    we_sim::action::entry(verb).map(|e| e.verb)
}

/// Whether a class ends in an offer of work.
pub(crate) fn asks_for_work(cls: &ClassId) -> bool {
    let c = we_acts_material::trades::data().classes.get(cls.as_str());
    c.is_some_and(|c| {
        let rows = best(&c.fx);
        rows.iter()
            .any(|r| row_store(r.0, r.1, r.2) == Some(RowStore::JobOffer))
    })
}

/// Whether the thing of a class ends where the act names a place.
pub(crate) fn moves_thing(cls: &ClassId) -> bool {
    let care = we_acts_material::body_care::data()
        .classes
        .get(cls.as_str());
    let trade = we_acts_material::trades::data().classes.get(cls.as_str());
    let fx = care.map(|c| &c.fx).or(trade.map(|c| &c.fx));
    fx.is_some_and(|fx| {
        let rows = best(fx);
        rows.iter()
            .any(|r| row_store(r.0, r.1, r.2) == Some(RowStore::MoveThing))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_nobody_can_carry_out_is_shut_and_an_act_for_itself_is_not() {
        let shut = shut_classes();
        let is = |c: &str| shut.contains(&ClassId::new(c).unwrap());
        for c in [
            "body_care.splint",
            "body_care.cauterize",
            "body_care.shave_other",
            "tr.shave_client",
            "play_art_faith.carve_ornament",
            "violence.rob",
        ] {
            assert!(is(c), "{c} promises what nobody keeps");
        }
        for c in [
            "body_care.bandage",
            "body_care.sleep",
            "body_care.watch_over",
            "tr.shift",
            "tr.seek_work",
            "tr.stand_guard",
            // What it breaks out of the rock is a thing of the world.
            "tr.mine_ore",
            "play_art_faith.dance",
            "play_art_faith.dice",
        ] {
            assert!(!is(c), "{c} is kept or is its own result");
        }
    }
}
