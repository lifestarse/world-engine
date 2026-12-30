//! Tests that saves of another format, names generator or data tables are refused, and of the stamps that tell them apart.

use super::*;

/// A treasury that has inherited or taken a fine holds money and goods, a store room goods: the world with them
/// has a fingerprint, is saved and opens again as the same world, and so does a save point of it.
#[test]
pub(super) fn a_world_with_a_full_treasury_is_saved_and_opened_again() {
    use we_contracts::effect::Party;
    use we_core::units::Money;
    use we_mind::person::money::{good, goods, Stock};
    let mut e = bare(5, 3);
    let empty = e.fingerprint().expect("fingerprint");
    let treasury = Party::Polity(we_core::id::PolityId(1));
    let store_room = Party::Place(we_core::id::PlaceId(4));
    e.st.accounts.cash.insert(treasury, Money(1234));
    let soap = Stock([(good(goods::SOAP), 3)].into());
    e.st.accounts.goods.insert(treasury, soap.clone());
    e.st.accounts.goods.insert(store_room, soap);
    let full = e.fingerprint().expect("fingerprint of a full treasury");
    assert_ne!(full, empty, "the treasury is part of the world");
    let kept = e.st.accounts.clone();

    let point = e.save_point().expect("save point");
    e.st.accounts.cash.insert(treasury, Money(1));
    e.rollback(point).expect("rollback");
    assert_eq!(e.st.accounts, kept);
    assert_eq!(e.fingerprint().expect("fingerprint"), full);

    e.close().expect("close");
    let closed = e.fingerprint().expect("fingerprint");
    let again = Engine::open(e.into_store(), None).expect("open");
    assert_eq!(again.st.accounts, kept);
    assert_eq!(again.fingerprint().expect("fingerprint"), closed);
}

/// The places of a format-15 graph have no key and a text for an address, and its open scenes know
/// percepts without a distance and a place (DECISIONS.md 61). A save without graphs of its own and without
/// scenes can parse, but its log ran under the old hazard rules (DECISIONS.md 63): the number refuses it.
#[test]
pub(super) fn a_snapshot_from_before_the_place_keys_is_a_version_mismatch() {
    let (store, bytes) = save_of_format(15);
    match Engine::open(store, None) {
        Err(LoadError::VersionMismatch { save, engine }) => {
            assert_eq!(save, "snapshot format 15");
            assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
        }
        other => panic!("expected a version mismatch, got {:?}", other.map(|_| ())),
    }
    assert_eq!(
        Snapshot::decode(&bytes).err(),
        Some(SnapshotError::Format(15))
    );
}

/// A person of format 16 does not say since when it decides for itself (`PlanExt.acts_from`, DECISIONS.md
/// 66). The number refuses the save; under this build's number the missing field makes the snapshot
/// unreadable, not a person who has decided since minute 0.
#[test]
pub(super) fn a_snapshot_from_before_the_own_decisions_is_a_version_mismatch() {
    fn strip(v: &mut serde_json::Value) -> usize {
        match v {
            serde_json::Value::Object(m) => {
                usize::from(m.remove("acts_from").is_some())
                    + m.values_mut().map(strip).sum::<usize>()
            }
            serde_json::Value::Array(a) => a.iter_mut().map(strip).sum(),
            _ => 0,
        }
    }
    let (store, bytes) = save_of_format(16);
    match Engine::open(store, None) {
        Err(LoadError::VersionMismatch { save, engine }) => {
            assert_eq!(save, "snapshot format 16");
            assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
        }
        other => panic!("expected a version mismatch, got {:?}", other.map(|_| ())),
    }
    let mut old: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    assert!(strip(&mut old) > 0, "every person has the field");
    let bytes = |v: &serde_json::Value| serde_json::to_vec(v).expect("bytes");
    assert_eq!(
        Snapshot::decode(&bytes(&old)).err(),
        Some(SnapshotError::Format(16))
    );
    old["format"] = serde_json::json!(SNAPSHOT_FORMAT);
    let err = Snapshot::decode(&bytes(&old)).err();
    assert!(
        matches!(&err, Some(SnapshotError::Decode(m)) if m.contains("acts_from")),
        "{err:?}"
    );
}

/// Format 9 has other refusal keys and other species ceilings behind its society (DECISIONS.md 41).
/// It can parse, so only the number refuses it, on both ways to open a save.
#[test]
pub(super) fn a_snapshot_from_before_the_species_profiles_is_a_version_mismatch() {
    let (store, bytes) = save_of_format(9);
    assert_eq!(
        Snapshot::decode(&bytes).err(),
        Some(SnapshotError::Format(9))
    );
    let refused = [
        Engine::open(store.clone(), None).err(),
        Engine::open_read_only(store, None).err(),
    ];
    for err in refused {
        match err {
            Some(LoadError::VersionMismatch { save, engine }) => {
                assert_eq!(save, "snapshot format 9");
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            other => panic!("expected a version mismatch, got {other:?}"),
        }
    }
}

/// A save of format 10 has no attack ledger, and its free strikes rolled other dice (DECISIONS.md 42).
/// It can parse, so only the number refuses it, on both ways to open a save.
#[test]
pub(super) fn a_snapshot_from_before_the_attack_ledger_is_a_version_mismatch() {
    let (store, bytes) = save_of_format(10);
    assert_eq!(
        Snapshot::decode(&bytes).err(),
        Some(SnapshotError::Format(10))
    );
    let refused = [
        Engine::open(store.clone(), None).err(),
        Engine::open_read_only(store, None).err(),
    ];
    for err in refused {
        match err {
            Some(LoadError::VersionMismatch { save, engine }) => {
                assert_eq!(save, "snapshot format 10");
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            other => panic!("expected a version mismatch, got {other:?}"),
        }
    }
}

/// Format 12 has today's layout, but its society was not derived from the planet columns and its
/// known people have no drawn occupation (DECISIONS.md 52). Every field decodes, so only the number
/// refuses it, on both ways to open a save.
#[test]
pub(super) fn a_snapshot_from_before_the_planet_columns_is_a_version_mismatch() {
    let (store, bytes) = save_of_format(12);
    canon::from_json_bytes::<Snapshot>(&bytes).expect("every field of this build decodes");
    assert_eq!(
        Snapshot::decode(&bytes).err(),
        Some(SnapshotError::Format(12))
    );
    let refused = [
        Engine::open(store.clone(), None).err(),
        Engine::open_read_only(store, None).err(),
    ];
    for err in refused {
        match err {
            Some(LoadError::VersionMismatch { save, engine }) => {
                assert_eq!(save, "snapshot format 12");
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            other => panic!("expected a version mismatch, got {other:?}"),
        }
    }
}

/// A save of format 13 or older holds the humidity of its open scenes in percent. The field still
/// decodes, so only the format number keeps it from being read as a share, on both ways to open a
/// save and as a save point to return to.
#[test]
pub(super) fn a_save_with_humidity_in_percent_is_refused() {
    let formats = (
        "snapshot format 13".to_string(),
        format!("snapshot format {SNAPSHOT_FORMAT}"),
    );
    let (store, bytes) = save_of_format(13);
    assert_eq!(
        Snapshot::decode(&bytes).err(),
        Some(SnapshotError::Format(13))
    );
    let refused = [
        Engine::open(store.clone(), None).err(),
        Engine::open_read_only(store, None).err(),
    ];
    for err in refused {
        match err {
            Some(LoadError::VersionMismatch { save, engine }) => {
                assert_eq!((save, engine), formats)
            }
            other => panic!("expected a version mismatch, got {other:?}"),
        }
    }
    let mut e = bare(8, 4);
    let kept = e
        .record
        .commit(Some(SnapshotWrite { bytes, keep: true }))
        .expect("the store takes any bytes")
        .seq;
    match e.rollback(kept) {
        Err(RollbackError::VersionMismatch { save, engine }) => assert_eq!((save, engine), formats),
        other => panic!("rollback to a format-13 save point: {other:?}"),
    }
}

/// A snapshot of another format may lack fields of this one: the format number is the reason
/// told, not the first missing field. In this build's own format a missing field is damage.
#[test]
pub(super) fn a_snapshot_of_another_format_that_does_not_decode_is_refused_by_its_format() {
    let bytes = bare(10, 4).snapshot_bytes().expect("serializes");
    let mut v: serde_json::Value = canon::from_json_bytes(&bytes).expect("json");
    v.as_object_mut()
        .expect("object")
        .remove("info")
        .expect("a required field");
    let same = serde_json::to_vec(&v).expect("bytes");
    assert!(matches!(
        Snapshot::decode(&same).err(),
        Some(SnapshotError::Decode(_))
    ));
    for format in [SNAPSHOT_FORMAT - 1, SNAPSHOT_FORMAT + 1] {
        v["format"] = format.into();
        let other = serde_json::to_vec(&v).expect("bytes");
        assert_eq!(
            Snapshot::decode(&other).err(),
            Some(SnapshotError::Format(format))
        );
    }
}

/// A save of format 3 or 6 (`busy` with the seconds left, act dice under other keys) is refused by
/// its format number on open and on rollback, whether or not its fields still decode.
#[test]
pub(super) fn a_snapshot_of_the_old_act_state_is_refused_by_its_format() {
    let mut e = bare(10, 4);
    let cast: Vec<ActorId> =
        e.st.people
            .iter()
            .filter(|(_, p)| p.core.alive && p.body.is_some())
            .map(|(id, _)| ActorId::Person(id))
            .take(2)
            .collect();
    let place =
        e.st.whereabouts
            .bound_for(cast[0])
            .expect("a placed person");
    for a in &cast {
        assert!(put(&mut e.st, *a, place));
    }
    e.open_scene(SceneSpec {
        key: SceneKey::new("t.format").expect("key"),
        kind: SceneKind::Daily,
        place,
        start: e.st.now,
        step: Span::seconds(60),
        cast: cast
            .iter()
            .map(|a| CastRole {
                actor: *a,
                tier: CastTier::Lead,
                side: None,
                group: None,
                at_m: None,
                face_deg: None,
            })
            .collect(),
        ends: Vec::new(),
        max_moments: 20,
        beats: Vec::new(),
    })
    .expect("scene");
    let current: serde_json::Value =
        canon::from_json_bytes(&e.snapshot_bytes().expect("snapshot")).expect("json");
    let with = |format: u32, busy: serde_json::Value| {
        let mut v = current.clone();
        v["format"] = format.into();
        v["scenes"][0]["busy"] = serde_json::json!([[cast[0], busy]]);
        serde_json::to_vec(&v).expect("bytes")
    };
    let (verb, timed) = (serde_json::json!("rest"), serde_json::json!(["rest", 90.0]));
    assert_eq!(
        Snapshot::decode(&with(SNAPSHOT_FORMAT, verb.clone())).err(),
        None
    );
    assert!(matches!(
        Snapshot::decode(&with(SNAPSHOT_FORMAT, timed.clone())).err(),
        Some(SnapshotError::Decode(_))
    ));
    let old = [
        (3, with(3, verb.clone())),
        (3, with(3, timed.clone())),
        (6, with(6, verb)),
        (6, with(6, timed)),
    ];
    for (format, bytes) in &old {
        assert_eq!(
            Snapshot::decode(bytes).err(),
            Some(SnapshotError::Format(*format))
        );
    }

    let fp = e.fingerprint().expect("fingerprint");
    for (format, bytes) in old {
        let sp = e
            .record
            .commit(Some(SnapshotWrite { bytes, keep: true }))
            .expect("the record takes any snapshot bytes")
            .seq;
        match e.rollback(sp) {
            Err(RollbackError::VersionMismatch { save, engine }) => {
                assert_eq!(save, format!("snapshot format {format}"));
                assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
            }
            other => panic!("expected a refused rollback, got {other:?}"),
        }
        assert_eq!(e.head(), sp, "a refused rollback writes no row");
        assert_eq!(
            e.fingerprint().expect("fingerprint"),
            fp,
            "nor changes the world"
        );
    }
    // The last of them is now the current snapshot of the store.
    match Engine::open(e.into_store(), None).map(|_| ()) {
        Err(LoadError::VersionMismatch { save, engine }) => {
            assert_eq!(save, "snapshot format 6");
            assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
        }
        other => panic!("expected a version mismatch, got {other:?}"),
    }
}

/// Format 4 has no trace keys and no `entity_states` or `attached`. A format-4 save without
/// traces decodes here field by field, so only the number can refuse it.
#[test]
pub(super) fn a_format_4_save_that_decodes_is_refused_by_its_number() {
    let mut e = bare(12, 2);
    e.close().expect("close writes a snapshot");
    let bytes = e.record.load_snapshot().expect("read").expect("a snapshot");
    let mut v: serde_json::Value = canon::from_json_bytes(&bytes).expect("json");
    v["format"] = 4.into();
    let state = v["state"].as_object_mut().expect("the state is an object");
    state.remove("entity_states");
    state.remove("attached");
    let bytes = canon::to_canon_bytes(&v).expect("bytes");
    canon::from_json_bytes::<Snapshot>(&bytes).expect("every field of this build decodes");
    e.record
        .commit(Some(SnapshotWrite { bytes, keep: false }))
        .expect("the record takes any snapshot bytes");
    match Engine::open(e.into_store(), None) {
        Err(crate::error::LoadError::VersionMismatch { save, engine }) => {
            assert_eq!(save, "snapshot format 4");
            assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
        }
        other => panic!("expected a version mismatch, got {:?}", other.map(|_| ())),
    }
}

/// A names generator that differs from the standard one (another reserved substring).
pub(super) fn other_names() -> Arc<we_names::NameService> {
    let settings = we_names::NamesSettings {
        reserved_substrings: vec!["zor".into()],
        ..we_names::NamesSettings::default()
    };
    Arc::new(we_names::NameService::new(settings).expect("names service"))
}

/// The hash `we verify` compares a save with is the one an open world stamps.
#[test]
pub(super) fn the_names_generator_of_the_build_is_that_of_a_world() {
    let e = bare(13, 2);
    assert_eq!(
        names_generator().expect("names generator hash"),
        e.or.names.generator_hash().expect("names generator hash")
    );
}

/// s05 8.10: the snapshot stores the names generator hash, and a save written by another
/// generator is refused on open, naming both hashes: the names it would give to people who
/// come later would not fit the display names stored in the save.
#[test]
pub(super) fn a_save_of_another_names_generator_is_refused() {
    let mut e = bare(8, 4);
    assert!(
        e.st.people.iter().any(|(_, p)| p.core.name.is_some()),
        "generated names are part of the state"
    );
    let engine = e.or.names.generator_hash().expect("names generator hash");
    e.or.names = other_names();
    let save = e.or.names.generator_hash().expect("names generator hash");
    assert_ne!(save, engine);
    e.close().expect("close writes a snapshot");
    match Engine::open(e.into_store(), None) {
        Err(LoadError::NamesGenerator { save: s, engine: g }) => {
            assert_eq!((s, g), (save, engine));
        }
        other => panic!(
            "expected a names generator mismatch, got {:?}",
            other.map(|_| ())
        ),
    }
}

/// A snapshot of an older format lacks fields of this one; it is refused by its format number,
/// not by the first missing field, and opening such a save is a version mismatch.
#[test]
pub(super) fn a_snapshot_of_an_older_format_is_refused_by_its_format() {
    let mut e = bare(10, 4);
    let mut v: serde_json::Value =
        canon::from_json_bytes(&e.snapshot_bytes().expect("snapshot")).expect("json");
    let o = v.as_object_mut().expect("object");
    o.insert("format".into(), (SNAPSHOT_FORMAT - 1).into());
    o.remove("names_generator").expect("the hash is stored");
    let old = serde_json::to_vec(&v).expect("bytes");
    let err = Snapshot::decode(&old).err().expect("refused");
    assert_eq!(err, SnapshotError::Format(SNAPSHOT_FORMAT - 1));
    assert_eq!(
        err.to_string(),
        format!(
            "snapshot format {} (engine {SNAPSHOT_FORMAT})",
            SNAPSHOT_FORMAT - 1
        )
    );
    e.record
        .commit(Some(SnapshotWrite {
            bytes: old,
            keep: false,
        }))
        .expect("the record takes any snapshot bytes");
    match Engine::open(e.into_store(), None) {
        Err(LoadError::VersionMismatch { save, engine }) => {
            assert_eq!(save, format!("snapshot format {}", SNAPSHOT_FORMAT - 1));
            assert_eq!(engine, format!("snapshot format {SNAPSHOT_FORMAT}"));
        }
        other => panic!("expected a version mismatch, got {:?}", other.map(|_| ())),
    }
}

/// A save written under other tables is of another build: one with the hand-written stamp of
/// older builds, and one whose prop table differs from this build's by a single row.
#[test]
pub(super) fn a_save_of_other_data_tables_is_refused() {
    let mut tables = EMBEDDED_DATA.to_vec();
    let props = tables
        .iter_mut()
        .find(|t| t.name == "we-acts/data/props.tsv")
        .expect("the prop table is embedded");
    let without: String = props
        .text
        .split_inclusive('\n')
        .filter(|l| !l.starts_with("state:attached\t"))
        .collect();
    assert!(without.len() < props.text.len(), "the row is in the table");
    props.text = Box::leak(without.into_boxed_str());
    for data in [canon::hash128(b"we-world.data.v1"), hash_tables(&tables)] {
        let mut record = Record::open(MemStore::new()).expect("empty record");
        record
            .stamp(Versions::current(data))
            .expect("an empty log takes the stamp");
        let mut spec: GenesisSpec = serde_json::from_str("{}").expect("default genesis spec");
        spec.persons = 2;
        // Genesis keeps the stamp a store already has.
        let mut e = Engine::genesis(
            WorldSeed(13),
            &spec,
            EngineConfig::bare(),
            record.into_store(),
        )
        .expect("bare genesis");
        e.close().expect("close writes a snapshot");
        let opened = Engine::open(e.into_store(), None).map(|_| ());
        assert!(
            matches!(opened, Err(crate::error::LoadError::VersionMismatch { .. })),
            "{opened:?}"
        );
    }
}

/// ARCHITECTURE.md 10.1: `Versions.data` is the hash of all embedded data. The files are read
/// from the source tree here, so a data file that is not in `EMBEDDED_DATA` fails the test.
#[test]
pub(super) fn the_data_stamp_covers_every_data_file() {
    fn walk(dir: &std::path::Path, name: &str, out: &mut BTreeMap<String, String>) {
        for entry in std::fs::read_dir(dir).expect("a readable directory") {
            let entry = entry.expect("a directory entry");
            let file = entry.file_name().into_string().expect("a UTF-8 name");
            let path = format!("{name}/{file}");
            if !entry.file_type().expect("a file type").is_dir() {
                let text = std::fs::read_to_string(entry.path()).expect("a text table");
                out.insert(path, text);
            } else if path != "we-acts-material/data/onet" && file != "fixtures" {
                walk(&entry.path(), &path, out);
            }
        }
    }
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crates directory");
    let mut on_disk = BTreeMap::new();
    for entry in std::fs::read_dir(crates).expect("the crates directory is readable") {
        let entry = entry.expect("a directory entry");
        let data = entry.path().join("data");
        if data.is_dir() {
            let krate = entry.file_name().into_string().expect("a UTF-8 name");
            walk(&data, &format!("{krate}/data"), &mut on_disk);
        }
    }
    let names: Vec<&str> = EMBEDDED_DATA.iter().map(|t| t.name).collect();
    let files: Vec<&str> = on_disk.keys().map(String::as_str).collect();
    assert_eq!(
        names, files,
        "EMBEDDED_DATA lists every data file, in name order"
    );
    for t in EMBEDDED_DATA {
        assert_eq!(on_disk[t.name], t.text, "{}", t.name);
    }
    assert_eq!(versions().data, hash_tables(EMBEDDED_DATA));
    for i in 0..EMBEDDED_DATA.len() {
        let mut edited = EMBEDDED_DATA.to_vec();
        edited[i].text = "";
        assert_ne!(versions().data, hash_tables(&edited), "{}", edited[i].name);
    }
}

/// A bump of meaning only leaves every field decodable: the format number alone refuses such a
/// snapshot, older or newer.
#[test]
pub(super) fn a_snapshot_of_another_format_is_refused_although_every_field_decodes() {
    let e = bare(11, 4);
    let mut v: serde_json::Value =
        canon::from_json_bytes(&e.snapshot_bytes().expect("snapshot")).expect("json");
    let same = serde_json::to_vec(&v).expect("bytes");
    assert_eq!(Snapshot::decode(&same).err(), None, "every field decodes");
    for format in [SNAPSHOT_FORMAT - 1, SNAPSHOT_FORMAT + 1] {
        v["format"] = format.into();
        let other = serde_json::to_vec(&v).expect("bytes");
        assert_eq!(
            Snapshot::decode(&other).err(),
            Some(SnapshotError::Format(format))
        );
    }
}

/// The same check guards rollback: a save point written under another generator is refused
/// before the world and the record are touched. The world moves on after the save point, so
/// a rollback that loaded it (or wrote its branch row) before refusing would show.
#[test]
pub(super) fn a_save_point_of_another_names_generator_is_not_restored() {
    let mut e = bare(9, 4);
    let save = e.or.names.generator_hash().expect("names generator hash");
    let sp = e.save_point().expect("save point");
    let kept = e.fingerprint().expect("fingerprint");
    e.advance(Span::hours(2)).expect("advance");
    // Compared under one generator: the fingerprint covers the generator hash too.
    assert_ne!(
        e.fingerprint().expect("fingerprint"),
        kept,
        "the world left the save point"
    );
    e.or.names = other_names();
    let engine = e.or.names.generator_hash().expect("names generator hash");
    assert_ne!(save, engine);
    // The current snapshot is now one of the running generator, not that of the save point.
    e.close().expect("close writes a snapshot");
    let fp = e.fingerprint().expect("fingerprint");
    let head = e.head();
    assert!(head > sp, "the record went on after the save point");
    let current = e
        .record()
        .load_snapshot()
        .expect("current snapshot")
        .expect("written");
    assert!(current != e.record().kept_snapshot(sp).expect("kept snapshot"));
    match e.rollback(sp) {
        Err(crate::error::RollbackError::NamesGenerator { save: s, engine: g }) => {
            assert_eq!((s, g), (save, engine));
        }
        other => panic!("expected a refused rollback, got {other:?}"),
    }
    assert_eq!(
        e.fingerprint().expect("fingerprint"),
        fp,
        "a refused rollback changes nothing"
    );
    assert_eq!(e.head(), head, "a refused rollback writes no row");
    let after = e
        .record()
        .load_snapshot()
        .expect("current snapshot")
        .expect("written");
    assert!(
        after == current,
        "a refused rollback keeps the current snapshot"
    );
}
