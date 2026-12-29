//! Tests of the values of the facts a typed outcome tells.

use super::*;
use crate::contract::*;

#[test]
fn known_value_names_entities_by_their_id_text_and_refuses_what_is_no_number() {
    use we_contracts::control::has_id_text;
    let (a, i) = (Ent::Actor(p(2)), Ent::Item(ItemId(3)));
    let v = known_value(&vals(vec![("by", Val::Ent(a.clone())), ("things", Val::Ents(vec![i.clone(), a.clone()]))])).expect("simple data");
    assert_eq!(v.get(), &serde_json::json!({"by": a.fact_word(), "things": [i.fact_word(), a.fact_word()]}));
    assert!(has_id_text(&a.fact_word()) && has_id_text(&i.fact_word()));
    assert_eq!(known_value(&Vals::new()).expect("no fields").get(), &serde_json::json!(true));
    // A non-finite number is no knowledge: the row has no contract form, not a bare "true" or a null.
    let bad = SocEffect::Known { who: p(1), key: "reckon:sheep".into(), vals: vals(vec![("n", Val::Num(f64::NAN))]) };
    assert_eq!(lower_one(&bad), None);
}
