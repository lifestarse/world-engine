use super::patch::{apply, PatchError, PatchOp};
use super::*;
use serde_json::json;

#[test]
fn hash_vectors() {
    // RFC 7693 style check: BLAKE2b-128 of "abc" (also the s02 3.2 digest vector).
    assert_eq!(hash128(b"abc").hex(), "cf4ab791c62b8d2b2109c90275287816");
    let h = Hash128::from_hex("cf4ab791c62b8d2b2109c90275287816").unwrap();
    assert_eq!(h, hash128(b"abc"));
    // Python hashlib.blake2b(digest_size=8).hexdigest()
    assert_eq!(format!("{:016x}", blake2b64(b"abc")), "d8bb14d833d59559");
    assert_eq!(format!("{:016x}", blake2b64(b"")), "e4a6a0577479b2b4");
    assert!(Hash128::from_hex("xyz").is_none());
    assert_eq!(
        serde_json::to_string(&h).unwrap(),
        "\"cf4ab791c62b8d2b2109c90275287816\""
    );
    assert_ne!(hash128_chain(Hash128::ZERO, b"x"), hash128(b"x"));
    let mut both = vec![0u8; 16];
    both.extend_from_slice(b"x");
    assert_eq!(hash128_chain(Hash128::ZERO, b"x"), hash128(&both));
}

#[test]
fn canonical_ordering_and_numbers() {
    #[derive(Serialize)]
    struct S {
        z: u8,
        a: f64,
        m: Option<u8>,
        big: Wide,
    }
    let s = to_canon_string(&S {
        z: 1,
        a: 1.0,
        m: None,
        big: Wide(-(1i128 << 100)),
    })
    .unwrap();
    assert_eq!(
        s,
        "{\"a\":1.0,\"big\":\"-1267650600228229401496703205376\",\"m\":null,\"z\":1}"
    );
    assert_eq!(to_canon_string(&-0.0f64).unwrap(), "0.0");
    assert_eq!(to_canon_string(&0.1f64).unwrap(), "0.1");
    assert_eq!(to_canon_string(&1e300f64).unwrap(), "1e+300");
    assert_eq!(to_canon_string(&f64::NAN), Err(CanonError::NonFinite));
    assert_eq!(
        to_canon_string(&vec![f64::INFINITY]),
        Err(CanonError::NonFinite)
    );
    let v = json!({"b": [1, {"y": 2, "x": "é\n"}], "a": true});
    assert_eq!(
        to_canon_string(&v).unwrap(),
        "{\"a\":true,\"b\":[1,{\"x\":\"é\\n\",\"y\":2}]}"
    );
    let m: BTreeMap<String, u8> = [
        ("é".to_string(), 1),
        ("z".to_string(), 2),
        ("A".to_string(), 3),
    ]
    .into();
    assert_eq!(to_canon_string(&m).unwrap(), "{\"A\":3,\"z\":2,\"é\":1}");
}

#[test]
fn round_trip() {
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    enum E {
        Unit,
        New(u8),
        Tup(u8, u8),
        Str { x: f64 },
    }
    let xs = vec![E::Unit, E::New(3), E::Tup(1, 2), E::Str { x: 2.5 }];
    let b = to_canon_bytes(&xs).unwrap();
    assert_eq!(
        String::from_utf8(b.clone()).unwrap(),
        "[\"Unit\",{\"New\":3},{\"Tup\":[1,2]},{\"Str\":{\"x\":2.5}}]"
    );
    let back: Vec<E> = from_json_bytes(&b).unwrap();
    assert_eq!(back, xs);
    assert_eq!(xs.fingerprint(), back.fingerprint());
    for x in [
        0.1,
        1.0 / 3.0,
        1e-310,
        123_456_789.123_456_78,
        f64::MAX,
        f64::MIN_POSITIVE,
    ] {
        let s = to_canon_string(&x).unwrap();
        let y: f64 = serde_json::from_str(&s).unwrap();
        assert_eq!(x.to_bits(), y.to_bits(), "{s}");
    }
}

#[test]
fn i128_helpers() {
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct P {
        #[serde(with = "i128_str")]
        x: i128,
        #[serde(with = "u128_str")]
        y: u128,
    }
    let p = P {
        x: -(1 << 90),
        y: 1 << 100,
    };
    let s = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<P>(&s).unwrap(), p);
    assert_eq!(
        serde_json::from_str::<P>("{\"x\":5,\"y\":6}").unwrap(),
        P { x: 5, y: 6 }
    );
    assert_eq!(to_canon_string(&p).unwrap(), s.replace(' ', ""));
}

#[test]
fn wide_integers_round_trip_and_bare_ones_are_refused() {
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Big {
        pos: Wide,
        opt: Option<Wide>,
        none: Option<Wide>,
        list: Vec<Wide>,
        arr: [UWide; 2],
        #[serde(with = "i128_str")]
        raw: i128,
    }
    let b = Big {
        pos: Wide(i128::MIN),
        opt: Some(Wide(5)),
        none: None,
        list: vec![Wide(-(1 << 100)), Wide(0), Wide(i128::MAX)],
        arr: [UWide(u128::MAX), UWide(7)],
        raw: 1 << 90,
    };
    let bytes = to_canon_bytes(&b).unwrap();
    let back: Big = from_json_bytes(&bytes).unwrap();
    assert_eq!(back, b);
    // through a serde_json::Value too (the event body path)
    let v = to_value(&b).unwrap();
    assert_eq!(serde_json::from_value::<Big>(v).unwrap(), b);
    // small values may also be written as plain JSON integers by hand
    assert_eq!(serde_json::from_str::<Wide>("5").unwrap(), Wide(5));
    // bare 128-bit integers are refused loudly, never written in a form that cannot be read back
    #[derive(Serialize)]
    struct Bare {
        pos: i128,
    }
    assert_eq!(to_canon_bytes(&Bare { pos: 5 }), Err(CanonError::Wide128));
    assert_eq!(to_canon_bytes(&Some(5u128)), Err(CanonError::Wide128));
    assert_eq!(to_canon_bytes(&vec![5i128]), Err(CanonError::Wide128));
    assert!(Bare { pos: 1 }.try_fingerprint().is_err());
    // 128-bit integer map keys stay fine (keys are strings anyway)
    let m: BTreeMap<i128, u8> = [(-(1i128 << 100), 1u8)].into();
    let back: BTreeMap<i128, u8> = from_json_bytes(&to_canon_bytes(&m).unwrap()).unwrap();
    assert_eq!(back, m);
}

#[test]
fn struct_map_keys_need_the_marker() {
    #[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
    struct Plain {
        a: u8,
    }
    let m: BTreeMap<Plain, u8> = [(Plain { a: 1 }, 2)].into();
    assert!(
        to_canon_bytes(&m).is_err(),
        "unmarked struct keys are refused at write time"
    );
    assert!(m.try_fingerprint().is_err());
}

#[test]
fn simple_data() {
    assert!(is_simple(&json!({"a": [1, 2.5, null, "x", {"b": false}]})));
}

#[test]
fn patch_ops() {
    let mut doc = json!({"hp": 5, "list": [1, 2], "a/b": {"~": 1}});
    let ok = apply(
        &mut doc,
        &[
            PatchOp::Replace {
                path: "/hp".into(),
                value: json!(1),
            },
            PatchOp::Add {
                path: "/list/-".into(),
                value: json!(3),
            },
            PatchOp::Add {
                path: "/list/0".into(),
                value: json!(0),
            },
            PatchOp::Remove {
                path: "/a~1b/~0".into(),
            },
            PatchOp::Test {
                path: "/hp".into(),
                value: json!(1.0),
            },
        ],
    )
    .unwrap();
    assert!(ok);
    assert_eq!(doc, json!({"hp": 1, "list": [0, 1, 2, 3], "a/b": {}}));
    // no-op patch reports unchanged
    assert!(!apply(
        &mut doc,
        &[PatchOp::Test {
            path: "/hp".into(),
            value: json!(1)
        }]
    )
    .unwrap());
    assert!(!apply(
        &mut doc,
        &[PatchOp::Replace {
            path: "/hp".into(),
            value: json!(1)
        }]
    )
    .unwrap());
}

#[test]
fn patch_atomicity_and_errors() {
    let orig = json!({"hp": 5});
    let mut doc = orig.clone();
    let e = apply(
        &mut doc,
        &[
            PatchOp::Replace {
                path: "/hp".into(),
                value: json!(1),
            },
            PatchOp::Test {
                path: "/hp".into(),
                value: json!(99),
            },
        ],
    );
    assert_eq!(e, Err(PatchError::TestFailed("/hp".into())));
    assert_eq!(doc, orig);
    let e = apply(
        &mut doc,
        &[
            PatchOp::Add {
                path: "/new".into(),
                value: json!(1),
            },
            PatchOp::Add {
                path: "/hp/x".into(),
                value: json!(1),
            },
        ],
    );
    assert_eq!(e, Err(PatchError::NotContainer("/hp/x".into())));
    assert_eq!(doc, orig);
    assert_eq!(
        apply(
            &mut doc,
            &[PatchOp::Replace {
                path: "".into(),
                value: json!({})
            }]
        ),
        Err(PatchError::RootReplace)
    );
    assert_eq!(
        apply(
            &mut doc,
            &[PatchOp::Remove {
                path: "/nope".into()
            }]
        ),
        Err(PatchError::Missing("/nope".into()))
    );
    assert_eq!(
        apply(
            &mut doc,
            &[PatchOp::Replace {
                path: "/nope".into(),
                value: json!(1)
            }]
        ),
        Err(PatchError::Missing("/nope".into()))
    );
    assert_eq!(
        apply(
            &mut doc,
            &[PatchOp::Add {
                path: "hp".into(),
                value: json!(1)
            }]
        ),
        Err(PatchError::BadPath("hp".into()))
    );
    assert_eq!(
        apply(&mut doc, &[]),
        Err(PatchError::BadPath(String::new()))
    );
    let mut arr = json!({"l": [1]});
    assert!(apply(
        &mut arr,
        &[PatchOp::Add {
            path: "/l/01".into(),
            value: json!(1)
        }]
    )
    .is_err());
    assert!(apply(
        &mut arr,
        &[PatchOp::Add {
            path: "/l/2".into(),
            value: json!(1)
        }]
    )
    .is_err());
    assert!(apply(
        &mut arr,
        &[PatchOp::Remove {
            path: "/l/-".into()
        }]
    )
    .is_err());
}

#[test]
fn patch_wire_format_is_strict() {
    let ok: PatchOp = serde_json::from_str("{\"op\":\"add\",\"path\":\"/a\",\"value\":1}").unwrap();
    assert_eq!(
        ok,
        PatchOp::Add {
            path: "/a".into(),
            value: json!(1)
        }
    );
    assert!(
        serde_json::from_str::<PatchOp>("{\"op\":\"move\",\"from\":\"/a\",\"path\":\"/b\"}")
            .is_err()
    );
    assert!(
        serde_json::from_str::<PatchOp>("{\"op\":\"copy\",\"from\":\"/a\",\"path\":\"/b\"}")
            .is_err()
    );
    assert!(
        serde_json::from_str::<PatchOp>("{\"op\":\"remove\",\"path\":\"/a\",\"value\":1}").is_err()
    );
    assert!(serde_json::from_str::<PatchOp>("{\"op\":\"add\",\"path\":\"/a\"}").is_err());
    assert_eq!(
        to_canon_string(&ok).unwrap(),
        "{\"op\":\"add\",\"path\":\"/a\",\"value\":1}"
    );
}
