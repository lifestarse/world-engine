//! Property tests: key round trips and sound-change invariants on random input.
#![allow(clippy::unwrap_used)]

use proptest::prelude::*;
use we_names::change::{evolve, SoundChange, SoundChangeKind, SPLIT_POOL};
use we_names::{FeatureRule, NameKey, Phoneme};

fn phoneme() -> impl Strategy<Value = Phoneme> {
    (0usize..25).prop_map(|i| Phoneme::ALL[i])
}

fn change() -> impl Strategy<Value = SoundChange> {
    (0usize..SPLIT_POOL.len(), phoneme(), phoneme()).prop_map(|(k, a, b)| {
        let kind = SPLIT_POOL[k];
        match kind {
            // keep parameter pairs class-preserving like the presets
            SoundChangeKind::Spirant
            | SoundChangeKind::Liquid
            | SoundChangeKind::Fortition
            | SoundChangeKind::VShift
                if a.is_vowel() == b.is_vowel()
                    && (kind == SoundChangeKind::VShift) == a.is_vowel() =>
            {
                SoundChange::pair(kind, a, b)
            }
            _ => SoundChange::plain(kind),
        }
    })
}

proptest! {
    #[test]
    fn raw_keys_round_trip(s in "[a-z:#0-9.]{0,16}") {
        let k = NameKey::parse(&s);
        prop_assert_eq!(NameKey::parse(&k.canonical()), k.clone());
        let j = serde_json::to_string(&k).unwrap();
        prop_assert_eq!(serde_json::from_str::<NameKey>(&j).unwrap(), k);
    }

    #[test]
    fn changes_keep_shape(word in proptest::collection::vec(phoneme(), 1..12), chain in proptest::collection::vec(change(), 0..8)) {
        let out = evolve(&chain, &word);
        prop_assert_eq!(out.len(), word.len());
        for (a, b) in word.iter().zip(out.iter()) {
            prop_assert_eq!(a.is_vowel(), b.is_vowel());
        }
        if word.last().unwrap().is_vowel() {
            prop_assert_eq!(word.last(), out.last());
        }
    }
}

fn rule_text() -> impl Strategy<Value = String> {
    let seg = prop_oneof![
        Just("X".to_string()),
        Just("V".to_string()),
        Just("C".to_string()),
        Just("[stop]".to_string()),
        Just("C[obstruent,-voice]".to_string()),
        Just("[front]".to_string()),
        Just("i".to_string()),
        Just("n".to_string()),
    ];
    let eff = prop_oneof![
        Just("0".to_string()),
        Just("[+voice]".to_string()),
        Just("[fricative]".to_string()),
        Just("[back,+round]".to_string()),
        Just("harmony(back,round)".to_string()),
        Just("a".to_string()),
        Just("sh".to_string()),
    ];
    let ctx = prop_oneof![
        Just(String::new()),
        Just("#".to_string()),
        Just("V".to_string()),
        Just("C".to_string()),
        Just("[bilabial]".to_string())
    ];
    (seg, eff, ctx.clone(), ctx, any::<bool>()).prop_map(|(t, e, l, r, f)| {
        format!("{t} > {e} / {l} _ {r}{}", if f { " !final" } else { "" })
    })
}

proptest! {
    #[test]
    fn feature_rules_round_trip_and_never_empty(text in rule_text(), word in proptest::collection::vec(phoneme(), 1..12)) {
        if let Ok(r) = FeatureRule::parse(&text) {
            prop_assert_eq!(FeatureRule::parse(&r.notation()), Ok(r));
            let out = r.apply(&word);
            prop_assert!(!out.is_empty());
            prop_assert!(out.len() <= word.len());
            if r.keeps_shape() {
                prop_assert_eq!(out.len(), word.len());
                for (a, b) in word.iter().zip(out.iter()) {
                    prop_assert_eq!(a.is_vowel(), b.is_vowel());
                }
                if word.last().unwrap().is_vowel() {
                    prop_assert_eq!(word.last(), out.last());
                }
            }
            // Same input, same output.
            prop_assert_eq!(r.apply(&word), out);
        }
    }
}
