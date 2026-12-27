use super::*;

pub(in super::super) fn push_row(
    rows: &mut Vec<ActionOption>,
    cls: &str,
    fr: &FoodFrame,
    facts: &FoodFacts,
    heat: bool,
) {
    let Ok(v) = judge(fr, facts) else { return };
    if v.class != cls {
        return;
    }
    let rank = match cls {
        "eat" => 10.0 - facts.actor.hunger.min(9.0),
        "drink" | "give_drink" => 10.0 - facts.actor.thirst.min(9.0),
        "boil" | "fry" | "roast" | "bake" if heat => 30.0,
        "sniff" | "taste" | "pour" | "cover" | "chill" | "store" | "thaw" => 70.0,
        _ => 50.0,
    };
    let row = ActionOption {
        family: FOOD.into(),
        class: cls.into(),
        bindings: v.frame.roles.clone(),
        rank,
    };
    if !rows
        .iter()
        .any(|r| r.class == row.class && r.bindings == row.bindings)
    {
        rows.push(row);
    }
}
