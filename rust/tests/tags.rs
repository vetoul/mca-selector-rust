use anyhow::Result;
use fastnbt::{Tag, nbt};
use mca_selector::{
    operations::{Edit, apply},
    packing::Packing,
    region::{LAYERS, Writer, encode_as},
    selection::Selection,
    tags::{Document, Mutation, NewTag, keys},
    world::World,
};
use std::{fs, path::Path};

fn create(root: &Path, seed: i32) -> Result<World> {
    for layer in LAYERS {
        let dir = root.join(layer);
        fs::create_dir_all(&dir)?;
        let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
        let value = nbt!({"xPos":0,"zPos":0,"InhabitedTime":200i64,"opaque":seed,"layer":layer,
            "nested":{"list":[1,2,3],"array":[L;0,5,-7],"bytes":[B;-128,127],"ints":[I;1,2]}});
        writer.push(0, 900, &encode_as(&fastnbt::to_bytes(&value)?, 4)?)?;
        writer.finish()?;
    }
    World::open(root)
}
fn path(s: &str) -> Vec<String> {
    s.split('/').map(str::to_owned).collect()
}
fn selection() -> Selection {
    let mut sel = Selection::default();
    sel.set(0, 0, true);
    sel
}

#[test]
fn plain_scalar_edits_keep_types_in_compounds_and_lists_after_reopen() -> Result<()> {
    use fastnbt::Value;
    let temp = tempfile::tempdir()?;
    let world = create(&temp.path().join("source"), 17)?;
    let sel = selection();
    let mut doc = Document::open(&world, &sel)?;
    let before = doc.clone();
    let cases = [
        ("a", "1b", "127", Value::Byte(127)),
        ("b", "1s", "-32768", Value::Short(i16::MIN)),
        ("c", "1", "+0012", Value::Int(12)),
        ("d", "1L", "3", Value::Long(3)),
        ("e", "1.0f", "1e-2", Value::Float(0.01)),
        ("f", "1.0d", "-.25", Value::Double(-0.25)),
        (
            "g",
            "\"test\"",
            " \0🌍 \"abc\" ",
            Value::String(" \0🌍 \"abc\" ".into()),
        ),
    ];
    for (key, initial, raw, _) in &cases {
        let snbt = format!("{{field:{initial},rows:[{initial},{initial}]}}");
        doc.change("region", &[], Mutation::Insert(key, &snbt))?;
        for child in ["field", "rows/1"] {
            let p = path(&format!("{key}/{child}"));
            doc.change_scalar("region", &p, raw, None)?;
            doc.change_scalar("region", &p, raw, Some("added"))?;
        }
    }
    doc.change_scalar("region", &path("InhabitedTime"), "2", None)?;
    doc.change_scalar("region", &path("e/field"), "-0.0", Some("zero"))?;
    doc.change_scalar("region", &path("f/field"), "NaN", Some("nan"))?;
    doc.change_scalar("region", &path("g/field"), "123", Some("numeric"))?;
    let out = temp.path().join("edited");
    apply(&world, &sel, Edit::Tags(&doc), &out)?;
    let saved = Document::open(&World::open(&out)?, &sel)?;
    for (key, _, _, expected) in cases {
        for child in ["field", "added", "rows/1", "rows/2"] {
            assert_eq!(
                saved
                    .get("region", &path(&format!("{key}/{child}")))?
                    .as_ref(),
                &expected
            );
        }
    }
    assert_eq!(
        *saved.get("region", &path("InhabitedTime"))?,
        Value::Long(2)
    );
    assert_eq!(
        *saved.get("region", &path("g/numeric"))?,
        Value::String("123".into())
    );
    assert!(
        matches!(*saved.get("region",&path("e/zero"))?,Value::Float(f) if f.to_bits()==(-0.0f32).to_bits())
    );
    assert!(matches!(*saved.get("region",&path("f/nan"))?,Value::Double(d) if d.is_nan()));
    let source = Document::open(&world, &sel)?;
    for layer in LAYERS {
        assert_eq!(source.get(layer, &[])?, before.get(layer, &[])?);
    }
    Ok(())
}

#[test]
fn invalid_typed_input_leaves_history_source_unchanged() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let world = create(&temp.path().join("source"), 17)?;
    let mut doc = Document::open(&world, &selection())?;
    for (key, text, insert) in [
        ("InhabitedTime", "9223372036854775808", None),
        ("nested/list/0", "4L", None),
        ("nested/list/2", "4.25", Some("")),
        ("layer", "123", Some("opaque")),
        ("nested/array/1", "12", None),
        ("nested/list", "1", None),
        ("nested", "12", Some("new")),
    ] {
        assert!(
            doc.change_scalar("region", &path(key), text, insert)
                .is_err()
        );
        assert!(!doc.dirty());
    }
    Ok(())
}

#[test]
fn tag_changes_are_typed_atomic_and_scoped_to_one_record() -> Result<()> {
    let t = tempfile::tempdir()?;
    let w = create(&t.path().join("src"), 17)?;
    let sel = selection();
    let mut doc = Document::open(&w, &sel)?;
    assert_eq!(doc.layers().count(), 3);
    assert_eq!(
        keys(&*doc.get("region", &path("nested"))?, 1, 2),
        ["bytes", "ints"]
    );
    let original = doc.clone();
    doc.change("region", &path("InhabitedTime"), Mutation::Set("999L"))?;
    doc.change("region", &path("nested/list/2"), Mutation::Shift(-1))?;
    doc.change("region", &path("nested/list"), Mutation::Insert("", "4"))?;
    doc.change("poi", &path("nested/bytes/0"), Mutation::Remove)?;
    doc.change("poi", &path("nested/ints/0"), Mutation::Set("-1"))?;
    doc.change("entities", &path("nested/array/1"), Mutation::Set("101L"))?;
    doc.change(
        "region",
        &path("nested"),
        Mutation::Insert("custom", r#"{level:5b,name:"hello"}"#),
    )?;
    doc.change("region", &path("nested/custom"), Mutation::Rename("extra"))?;
    assert_eq!(
        *original.get("region", &path("InhabitedTime"))?,
        nbt!(200i64)
    );
    assert!(!original.dirty());
    let out = t.path().join("out");
    apply(&w, &sel, Edit::Tags(&doc), &out)?;
    let result = Document::open(&World::open(&out)?, &sel)?;
    assert_eq!(*result.get("region", &path("InhabitedTime"))?, nbt!(999i64));
    assert_eq!(
        *result.get("region", &path("nested/list"))?,
        nbt!([1, 3, 2, 4])
    );
    assert_eq!(*result.get("poi", &path("nested/bytes"))?, nbt!([B; 127]));
    assert_eq!(*result.get("poi", &path("nested/ints"))?, nbt!([I;-1,2]));
    assert_eq!(
        *result.get("entities", &path("nested/array"))?,
        nbt!([L;0,101,-7])
    );
    assert_eq!(
        *result.get("region", &path("nested/array"))?,
        nbt!([L;0,5,-7])
    );
    assert_eq!(
        *result.get("region", &path("nested/extra"))?,
        nbt!({"level":5i8,"name":"hello"})
    );
    for layer in LAYERS {
        assert_eq!(
            original.get(layer, &[])?,
            Document::open(&w, &sel)?.get(layer, &[])?
        );
    }
    Ok(())
}

#[test]
fn invalid_tag_inputs_leave_the_last_valid_tree_intact() -> Result<()> {
    use mca_selector::tags::TagInputError::{self, *};
    let temp = tempfile::tempdir()?;
    let src = create(&temp.path().join("source"), 9)?;
    let mut doc = Document::open(&src, &selection())?;
    let original = doc.clone();
    let long = "a".repeat(1024 * 1024 + 1);
    for (key, edit, expected) in [
        ("opaque", Mutation::Set(&long), TooLarge),
        ("opaque", Mutation::Set("]"), Unbalanced),
        ("opaque", Mutation::Set("{unfinished:"), Incomplete),
        ("opaque", Mutation::Set("{broken}"), Syntax),
        ("nested/list", Mutation::Insert("", "1b"), MixedList),
        ("xPos", Mutation::Rename("zPos"), Name),
    ] {
        let err = doc.change("region", &path(key), edit).unwrap_err();
        assert_eq!(err.downcast_ref::<TagInputError>(), Some(&expected));
        assert!(!doc.dirty());
        assert_eq!(doc.get("region", &[])?, original.get("region", &[])?);
    }

    // Two valid pieces of SNBT can exceed the depth limit when combined.
    let nested = |n| format!("{}0{}", "{n:".repeat(n), "}".repeat(n));
    let mut leaf = path("opaque");
    doc.change("region", &leaf, Mutation::Set(&nested(48)))?;
    leaf.extend(vec!["n".to_owned(); 48]);
    let checkpoint = doc.clone();
    let err = doc
        .change("region", &leaf, Mutation::Set(&nested(48)))
        .unwrap_err();
    assert_eq!(err.downcast_ref::<TagInputError>(), Some(&TooDeep));
    assert_eq!(doc.get("region", &[])?, checkpoint.get("region", &[])?);
    doc.change("region", &leaf, Mutation::Set(&nested(47)))?;
    assert_ne!(doc.get("region", &[])?, checkpoint.get("region", &[])?);
    Ok(())
}

#[test]
fn crossing_fields_commit_together_and_reject_invalid_edits() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = create(&temp.path().join("source"), 9)?;
    let sel = selection();
    let mut doc = Document::open(&src, &sel)?;
    let five = Packing::new(5, true)?;
    let array = path("nested/array");
    assert!(doc.set_bits("region", &array, five, 12, 32).is_err());
    assert!(doc.set_bits("region", &array, five, 38, 0).is_err());
    assert!(
        doc.set_bits("region", &path("nested/ints"), five, 0, 1)
            .is_err()
    );
    assert!(!doc.dirty());
    doc.set_bits("region", &array, five, 12, 15)?;
    doc.set_bits("entities", &array, Packing::new(5, false)?, 12, 31)?;
    let out = temp.path().join("out");
    apply(&src, &sel, Edit::Tags(&doc), &out)?;
    let saved = Document::open(&World::open(&out)?, &sel)?;
    assert_eq!(
        *saved.get("region", &array)?,
        nbt!([L;-1152921504606846976,4,-7])
    );
    assert_eq!(*saved.get("entities", &array)?, nbt!([L;0,31,-7]));
    assert_eq!(*saved.get("poi", &array)?, nbt!([L;0,5,-7]));
    assert_eq!(
        *Document::open(&src, &sel)?.get("region", &array)?,
        nbt!([L;0,5,-7])
    );
    Ok(())
}

#[test]
fn row_moves_reorder_without_swapping_or_clobbering_named_tags() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = create(&temp.path().join("source"), 9)?;
    let sel = selection();
    let mut doc = Document::open(&src, &sel)?;
    let root_keys = keys(doc.get("region", &[])?.as_ref(), 0, 32);
    let find = |name| root_keys.iter().position(|k| k == name).unwrap();
    use mca_selector::tags::TagMoveError;
    let err = doc
        .move_row("region", &[], find("opaque"), Some(find("layer")))
        .unwrap_err();
    assert_eq!(err.downcast_ref(), Some(&TagMoveError::Destination));
    let err = doc
        .move_row("region", &path("nested/array"), 0, None)
        .unwrap_err();
    assert_eq!(err.downcast_ref(), Some(&TagMoveError::ArrayEntry));
    assert!(
        doc.move_row("region", &path("nested/array"), 0, Some(4))
            .is_err()
    );
    assert!(!doc.dirty());
    doc.move_row("region", &[], find("opaque"), Some(find("nested")))?;
    assert_eq!(*doc.get("region", &path("nested/opaque"))?, nbt!(9));
    assert!(doc.get("region", &path("opaque")).is_err());
    doc.change("region", &[], Mutation::Insert("opaque", "22"))?;
    let nested = path("nested");
    let index = keys(doc.get("region", &nested)?.as_ref(), 0, 32)
        .iter()
        .position(|k| k == "opaque")
        .unwrap();
    let err = doc.move_row("region", &nested, index, None).unwrap_err();
    assert_eq!(
        err.downcast_ref(),
        Some(&TagMoveError::Duplicate("opaque".into()))
    );
    assert_eq!(*doc.get("region", &path("opaque"))?, nbt!(22));
    assert_eq!(*doc.get("region", &path("nested/opaque"))?, nbt!(9));
    doc.change("region", &path("opaque"), Mutation::Remove)?;
    doc.move_row("region", &nested, index, None)?;
    doc.move_row("region", &path("nested/list"), 0, Some(2))?;
    doc.move_row("region", &path("nested/array"), 2, Some(0))?;
    let out = temp.path().join("result");
    apply(&src, &sel, Edit::Tags(&doc), &out)?;
    let saved = Document::open(&World::open(&out)?, &sel)?;
    assert_eq!(*saved.get("region", &path("opaque"))?, nbt!(9));
    assert_eq!(*saved.get("region", &path("nested/list"))?, nbt!([2, 3, 1]));
    assert_eq!(
        *saved.get("region", &path("nested/array"))?,
        nbt!([L;-7,0,5])
    );
    Ok(())
}

#[test]
fn invalid_mutations_and_stale_inputs_do_not_publish() -> Result<()> {
    let t = tempfile::tempdir()?;
    let w = create(&t.path().join("src"), 9)?;
    let sel = selection();
    let mut doc = Document::open(&w, &sel)?;
    let original = doc.clone();
    for (at, op) in [
        ("nested/list/1", Mutation::Set("1L")),
        ("nested/list", Mutation::Insert("", "\"string\"")),
        ("nested/list/2", Mutation::Shift(1)),
        ("nested/ints/0", Mutation::Set("1L")),
        ("nested/bytes/12", Mutation::Remove),
        ("nested", Mutation::Rename("layer")),
        ("layer", Mutation::Set("[1,2")),
        ("layer", Mutation::Set("[1,3L]")),
        ("layer", Mutation::Set("}")),
    ] {
        assert!(doc.change("region", &path(at), op).is_err(), "{at}");
        assert_eq!(doc.get("region", &[])?, original.get("region", &[])?);
    }
    assert!(!doc.dirty());
    doc.change("region", &path("opaque"), Mutation::Set("7"))?;
    let replace = create(&t.path().join("different"), 55)?;
    fs::copy(
        replace.root.join("region/r.0.0.mca"),
        w.root.join("region/r.0.0.mca"),
    )?;
    let out = t.path().join("stale");
    assert!(apply(&w, &sel, Edit::Tags(&doc), &out).is_err());
    assert!(!out.exists());
    Ok(())
}

/// fastnbt::Value does not expose the element type of empty lists. Compare
/// named, single-key compounds on the wire so a lost type cannot pass.
fn check_raw_edit(
    input: &[u8],
    expected: &[u8],
    change: impl FnOnce(&mut Document) -> Result<()>,
) -> Result<()> {
    use mca_selector::{region::Reader, selection::Region};
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let out = temp.path().join("copy");
    fs::create_dir_all(src.join("region"))?;
    let file = src.join("region/r.0.0.mca");
    let mut writer = Writer::create(&file)?;
    writer.push(0, 900, &encode_as(input, 2)?)?;
    writer.finish()?;
    let original = fs::read(&file)?;
    let world = World::open(&src)?;
    let mut doc = Document::open(&world, &selection())?;
    change(&mut doc)?;
    apply(&world, &selection(), Edit::Tags(&doc), &out)?;
    assert_eq!(fs::read(file)?, original);
    let mut data = Vec::new();
    Reader::open(&out.join("region"), Region(0, 0))?.decode(0, &mut Vec::new(), &mut data)?;
    assert_eq!(data, expected);
    Ok(())
}

#[test]
fn new_fields_preserve_root_order_list_types_and_adjacent_bits() -> Result<()> {
    // A named root with an ordered list of compounds, a typed empty list
    // and a non-canonical NaN payload. Append before the second End.
    let start =
        b"\x0a\0\x01R\x09\0\x01z\x0a\0\0\0\x02\x00\x09\0\x01q\x08\0\0\0\0\x05\0\x01f\x7f\xc0\0\x04";
    let end = b"\x00\x03\0\x01a\0\0\0\x11\x00";
    let original = [start.as_slice(), end.as_slice()].concat();
    let added = b"\x08\0\x08\xc0\x80\xed\xa0\xbc\xed\xbc\x8d\0\x02ok\x05\0\x01n\x80\0\0\0";
    let saved = [start.as_slice(), added.as_slice(), end.as_slice()].concat();
    check_raw_edit(&original, &saved, |doc| {
        let new_tag = NewTag {
            kind: Tag::String,
            name: "\0🌍",
            input: "ok",
        };
        let row = doc.create_tag("region", &path("z/1"), None, new_tag)?;
        assert_eq!(row, 0);
        doc.change_scalar("region", &path("z/1/f"), "-0.0", Some("n"))
    })
}

#[test]
fn scalar_replacement_keeps_the_exact_bytes_around_the_selected_value() -> Result<()> {
    // A named root, typed empty list, duplicate field names in different
    // compounds, signed zero and a NaN with payload bits.
    let record = |text: &[u8], number: i64| {
        let mut bytes = b"\x0a\0\x01R\x09\0\x01z\x03\0\0\0\0\x05\0\x01f\x7f\xc0\0\x04".to_vec();
        bytes.extend(b"\x09\0\x01a\x0a\0\0\0\x02");
        for (s, n) in [(&b"first"[..], 14), (text, number)] {
            bytes.extend(b"\x08\0\x01w");
            bytes.extend((s.len() as u16).to_be_bytes());
            bytes.extend(s);
            bytes.extend(b"\x04\0\x01x");
            bytes.extend(n.to_be_bytes());
            bytes.extend(b"\x06\0\x01q\x80\0\0\0\0\0\0\0\0");
        }
        bytes.push(0);
        bytes
    };
    let before = record(b"hi", 14);
    let longer = record(b"a\xc0\x80\xed\xa0\xbc\xed\xbc\x8d", 14);
    let changed = record(b"", -1);
    check_raw_edit(&before, &longer, |doc| {
        doc.change_scalar("region", &path("f"), "NaN", None)?;
        doc.change_scalar("region", &path("a/1/w"), "a\0🌍", None)
    })?;
    check_raw_edit(&longer, &changed, |doc| {
        doc.change_scalar("region", &path("a/1/w"), "", None)?;
        doc.change_scalar("region", &path("a/1/x"), "-1", None)
    })?;
    Ok(())
}

#[test]
fn named_field_edits_keep_unrelated_duplicate_keys_and_raw_payloads() -> Result<()> {
    // Two identically named sibling tags are not representable in a HashMap.
    // They must survive a change elsewhere. The selected field is unambiguous.
    let prefix = b"\x0a\0\x01R\x09\0\x01a\x0a\0\0\0\x01\x01\0\x01v\x01\x01\0\x01v\x02";
    let data = b"\x09\0\x01z\x03\0\0\0\0\x05\0\x01f\x7f\xc0\0\x34\0";
    let suffix = b"\x03\0\x01n\0\0\0\x0b\0\0";
    let before = [prefix.as_slice(), b"\x0a\0\x03old", data, suffix].concat();
    let renamed = [
        prefix.as_slice(),
        b"\x0a\0\x08\xc0\x80\xed\xa0\xbc\xed\xbc\x8d",
        data,
        suffix,
    ]
    .concat();
    let removed = [prefix.as_slice(), suffix].concat();
    check_raw_edit(&before, &renamed, |doc| {
        assert!(doc.copy_tag("region", &path("a/0")).is_err());
        let nested = doc.copy_tag("region", &path("a/0/old"))?;
        assert!(nested.is_compound());
        doc.change("region", &path("a/0/old"), Mutation::Rename("\0🌍"))
    })?;
    check_raw_edit(&renamed, &removed, |doc| {
        doc.change("region", &path("a/0/\0🌍"), Mutation::Remove)
    })?;
    let appended = [
        prefix.as_slice(),
        b"\x03\0\x01n\0\0\0\x0c\x04\0\x03new\0\0\0\0\0\0\0\x07\0\0",
    ]
    .concat();
    check_raw_edit(&removed, &appended, |doc| {
        doc.change("region", &path("a/0/n"), Mutation::Set("12"))?;
        doc.change("region", &path("a/0"), Mutation::Insert("new", "7L"))
    })
}

#[test]
fn ambiguous_field_edits_are_atomic() -> Result<()> {
    let input = b"\x0a\0\0\x03\0\x01x\0\0\0\x01\x03\0\x01x\0\0\0\x02\x01\0\x01y\x05\0";
    let mut expected = input.to_vec();
    expected[input.len() - 2] = 6;
    check_raw_edit(input, &expected, |doc| {
        let original = doc.clone();
        for op in [
            Mutation::Rename("unique"),
            Mutation::Remove,
            Mutation::Set("5"),
        ] {
            let err = doc.change("region", &path("x"), op).unwrap_err();
            assert!(err.to_string().contains("duplicate"), "{err}");
            assert!(!doc.dirty());
            assert_eq!(doc.get("region", &[])?, original.get("region", &[])?);
        }
        assert!(doc.copy_tag("region", &path("x")).is_err());
        let safe = doc.copy_tag("region", &path("y"))?;
        let snapshot = doc.copy_root("region")?;
        doc.remove_root("region")?;
        doc.paste_root("region", &snapshot)?;
        assert!(!doc.dirty());
        doc.create_root("poi")?;
        assert!(doc.paste_tag("poi", &[], None, &snapshot).is_err());
        doc.paste_tag("poi", &[], None, &safe)?;
        assert_eq!(*doc.get("poi", &path("y"))?, nbt!(5i8));
        doc.remove_root("poi")?;
        assert!(!doc.dirty());
        // A type change requires rebuilding the map, which cannot preserve
        // both x entries. A same-type edit only replaces y's payload.
        let err = doc
            .change("region", &path("y"), Mutation::Set("6L"))
            .unwrap_err();
        assert_eq!(
            err.downcast_ref(),
            Some(&mca_selector::tags::TagInputError::Lossy)
        );
        assert!(!doc.dirty());
        doc.change_scalar("region", &path("y"), "6", None)
    })
}

#[test]
fn renamed_typed_empty_list_keeps_its_declared_type() -> Result<()> {
    check_raw_edit(
        b"\x0a\0\x01R\x09\0\x01a\x03\0\0\0\0\0",
        b"\x0a\0\x01R\x09\0\x06\xed\xa0\xbd\xed\xb8\x80\x03\0\0\0\0\0",
        |doc| doc.change("region", &path("a"), Mutation::Rename("😀")),
    )
}

#[test]
fn list_patch_preserves_unrelated_duplicates_and_nested_types() -> Result<()> {
    // A named root with two equal keys outside the list. Items have different
    // lengths and contain typed empty lists and noncanonical NaN payloads.
    let a = b"\x08\0\x01s\0\x01a\x09\0\x01z\x03\0\0\0\0\0".as_slice();
    let b = b"\x09\0\x01z\x08\0\0\0\0\x05\0\x01f\x7f\xc0\0\x34\0".as_slice();
    let c = b"\0".as_slice();
    let d = b"\x09\0\x01z\x04\0\0\0\0\0".as_slice();
    let record = |items: &[&[u8]]| {
        let mut raw = b"\x0a\0\x01R\x01\0\x01v\x01\x01\0\x01v\x02\x09\0\x01a\x0a".to_vec();
        raw.extend((items.len() as u32).to_be_bytes());
        raw.extend(items.concat());
        raw.extend(b"\x03\0\x01n\0\0\0\x0b\0");
        raw
    };
    let original = record(&[a, b, c, d]);
    for (from, to, order) in [
        (0, 3, [b, c, d, a]),
        (3, 0, [d, a, b, c]),
        (1, 2, [a, c, b, d]),
    ] {
        check_raw_edit(&original, &record(&order), |doc| {
            doc.move_row("region", &path("a"), from, Some(to))
        })?;
    }
    for (index, by) in [(0, 3), (3, -3)] {
        check_raw_edit(&original, &record(&[d, b, c, a]), |doc| {
            doc.change("region", &path(&format!("a/{index}")), Mutation::Shift(by))
        })?;
    }
    check_raw_edit(&original, &record(&[a, c, d]), |doc| {
        doc.change("region", &path("a/1"), Mutation::Remove)
    })?;
    check_raw_edit(&original, &record(&[a, b, a, c, d]), |doc| {
        let tag = doc.copy_tag("region", &path("a/0"))?;
        assert_eq!(doc.paste_tag("region", &path("a"), Some(1), &tag)?, 2);
        Ok(())
    })?;
    check_raw_edit(&original, &record(&[a, b, c, d, c]), |doc| {
        doc.change("region", &path("a"), Mutation::Insert("", "{}"))
    })
}

#[test]
fn list_patch_checks_indices_types_and_ambiguous_paths_before_writing() -> Result<()> {
    let raw = |values: &[i32]| {
        let mut raw = b"\x0a\0\0\x09\0\x01x\x03\0\0\0\x01\0\0\0\x08\x09\0\x01x\x03\0\0\0\x01\0\0\0\x09\x09\0\x01a\x03".to_vec();
        raw.extend((values.len() as u32).to_be_bytes());
        for value in values {
            raw.extend(value.to_be_bytes());
        }
        raw.push(0);
        raw
    };
    check_raw_edit(&raw(&[]), &raw(&[9, 7, -1]), |doc| {
        let initial = doc.clone();
        assert!(
            doc.change("region", &path("x/0"), Mutation::Remove)
                .is_err()
        );
        assert!(
            doc.change("region", &path("x"), Mutation::Insert("", "7"))
                .is_err()
        );
        assert!(doc.move_row("region", &path("a"), 0, Some(1)).is_err());
        let err = doc
            .change("region", &path("a"), Mutation::Insert("", "7L"))
            .unwrap_err();
        assert_eq!(
            err.downcast_ref(),
            Some(&mca_selector::tags::TagInputError::MixedList)
        );
        assert!(!doc.dirty());
        doc.change("region", &path("a"), Mutation::Insert("", "9"))?;
        doc.change_scalar("region", &path("a/0"), "-1", Some(""))?;
        doc.create_tag(
            "region",
            &path("a"),
            Some(0),
            NewTag {
                kind: Tag::Int,
                name: "",
                input: "7",
            },
        )?;
        assert_eq!(
            *initial.get("region", &path("a"))?,
            fastnbt::Value::List(vec![])
        );
        assert!(!initial.dirty());
        assert!(
            doc.move_row("region", &path("a"), 1, Some(usize::MAX))
                .is_err()
        );
        assert!(
            doc.move_row("region", &path("a"), usize::MAX, Some(1))
                .is_err()
        );
        assert_eq!(*doc.get("region", &path("a"))?, nbt!([9, 7, -1]));
        Ok(())
    })
}

#[test]
fn empty_list_types_follow_drag_swap_and_delete() -> Result<()> {
    fn root(types: &[u8]) -> Vec<u8> {
        let mut wire = b"\x0a\0\x01R\x09\0\x01a\x0a".to_vec();
        wire.extend((types.len() as u32).to_be_bytes());
        for &ty in types {
            wire.extend([9, 0, 1, b'x', ty, 0, 0, 0, 0, 0]);
        }
        wire.push(0);
        wire
    }
    let src = root(&[3, 10, 1]);
    check_raw_edit(&src, &root(&[1, 3, 10]), |doc| {
        doc.move_row("region", &path("a"), 2, Some(0))
    })?;
    check_raw_edit(&src, &root(&[1, 10, 3]), |doc| {
        doc.change("region", &path("a/0"), Mutation::Shift(2))
    })?;
    check_raw_edit(&src, &root(&[10, 1]), |doc| {
        doc.change("region", &path("a/0"), Mutation::Remove)
    })
}

#[test]
fn removing_last_list_item_keeps_the_list_type() -> Result<()> {
    check_raw_edit(
        b"\x0a\0\x01R\x09\0\x01a\x03\0\0\0\x01\0\0\0\x08\0",
        b"\x0a\0\x01R\x09\0\x01a\x03\0\0\0\0\0",
        |doc| doc.change("region", &path("a/0"), Mutation::Remove),
    )
}

#[test]
fn list_entries_get_unique_names_and_can_move_back() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = create(&temp.path().join("source"), 9)?;
    let mut doc = Document::open(&src, &selection())?;
    let nested = path("nested");
    let list = path("nested/list");
    for (index, name) in ["Unknown", "Unknown1"].into_iter().enumerate() {
        let (target, row) = doc.move_into("region", &list, 0, None)?;
        assert_eq!(target, nested);
        assert_eq!(keys(doc.get("region", &target)?.as_ref(), row, 1), [name]);
        assert_eq!(
            *doc.get("region", &path(&format!("nested/{name}")))?,
            nbt!(index as i32 + 1)
        );
    }
    let names = keys(doc.get("region", &nested)?.as_ref(), 0, 32);
    let find = |name: &str| names.iter().position(|k| k == name).unwrap();
    let before = doc.edit_bytes();
    let err = doc
        .move_into("region", &nested, find("array"), Some(find("list")))
        .unwrap_err();
    assert_eq!(
        err.downcast_ref(),
        Some(&mca_selector::tags::TagInputError::MixedList)
    );
    assert_eq!(doc.edit_bytes(), before);
    assert_eq!(keys(doc.get("region", &nested)?.as_ref(), 0, 32), names);
    let target = doc.move_into("region", &nested, find("Unknown1"), Some(find("list")))?;
    assert_eq!(target, (list.clone(), 1));
    assert_eq!(*doc.get("region", &list)?, nbt!([3, 2]));
    assert_eq!(*doc.get("region", &path("nested/Unknown"))?, nbt!(1));
    assert!(doc.get("region", &path("nested/Unknown1")).is_err());
    Ok(())
}

#[test]
fn dropping_into_a_typed_empty_list_checks_and_preserves_its_type() -> Result<()> {
    let input = b"\x0a\0\x01R\x03\0\x01a\0\0\0\x04\x09\0\x01b\x03\0\0\0\0\0";
    let expected = b"\x0a\0\x01R\x09\0\x01b\x03\0\0\0\x01\0\0\0\x04\0";
    check_raw_edit(input, expected, |doc| {
        doc.move_row("region", &[], 0, Some(1))
    })
}

#[test]
fn nested_drops_shift_the_target_and_keep_each_lists_wire_type() -> Result<()> {
    // a contains an empty List<Int>, an empty List<List> and an empty List<Short>.
    let start = b"\x0a\0\x01R\x09\0\x01a\x09\0\0\0\x03\x03\0\0\0\0\x09\0\0\0\0\x02\0\0\0\0\0";
    let nested = b"\x0a\0\x01R\x09\0\x01a\x09\0\0\0\x02\x09\0\0\0\x01\x03\0\0\0\0\x02\0\0\0\0\0";
    let lifted = b"\x0a\0\x01R\x09\0\x01a\x09\0\0\0\x03\x09\0\0\0\0\x02\0\0\0\0\x03\0\0\0\0\0";
    check_raw_edit(start, nested, |doc| {
        let err = doc.move_into("region", &path("a"), 1, Some(0)).unwrap_err();
        assert_eq!(
            err.downcast_ref(),
            Some(&mca_selector::tags::TagInputError::MixedList)
        );
        assert!(!doc.dirty());
        let target = doc.move_into("region", &path("a"), 0, Some(1))?;
        assert_eq!(target, (path("a/0"), 0));
        Ok(())
    })?;
    check_raw_edit(nested, lifted, |doc| {
        doc.move_row("region", &path("a/0"), 0, None)
    })?;
    check_raw_edit(lifted, nested, |doc| {
        doc.move_into("region", &path("a"), 2, Some(0))?;
        Ok(())
    })
}

#[test]
fn numbered_drops_match_java_tree_and_survive_reopening() -> Result<()> {
    use fastnbt::Value;
    use std::collections::HashMap;

    // Each destination has a gap followed by an occupied name. Appending a
    // count or incrementing a trailing digit would choose the wrong key.
    let mut cases = Vec::new();
    let mut input = HashMap::new();
    let mut expected = HashMap::new();
    for name in ["opaque", "Key9", "世界", ""] {
        for occupied in [0, 1, 2, 9, 100] {
            let key = |i| {
                if i == 0 {
                    name.to_owned()
                } else {
                    format!("{name}{i}")
                }
            };
            for lift in [true, false] {
                let id = format!("case{}", cases.len());
                let moving = nbt!({"marker":2026,"bytes":[B;1,-5],"list":[1i64,2i64]});
                let mut existing = HashMap::from([(key(occupied + 1), Value::Int(700))]);
                for i in 0..occupied {
                    existing.insert(key(i), Value::Int(10 + i));
                }
                let pair = |src: HashMap<String, Value>, dst: HashMap<String, Value>| {
                    let (mut root, nested) = if lift { (dst, src) } else { (src, dst) };
                    root.insert("box".into(), Value::Compound(nested));
                    Value::Compound(root)
                };
                let source = HashMap::from([(name.to_owned(), moving.clone())]);
                input.insert(id.clone(), pair(source, existing.clone()));
                existing.insert(key(occupied), moving);
                expected.insert(id.clone(), pair(HashMap::new(), existing));
                cases.push((id, name, occupied, lift, key(occupied)));
            }
        }
    }
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let out = temp.path().join("copy");
    fs::create_dir_all(src.join("region"))?;
    let file = src.join("region/r.0.0.mca");
    let mut writer = Writer::create(&file)?;
    let bytes = fastnbt::to_bytes(&Value::Compound(input))?;
    writer.push(0, 900, &encode_as(&bytes, 4)?)?;
    writer.finish()?;
    let original = fs::read(&file)?;
    let world = World::open(&src)?;
    let sel = selection();
    let mut doc = Document::open(&world, &sel)?;
    for (id, name, occupied, lift, target) in cases {
        let root = vec![id.clone()];
        let nested = vec![id, "box".into()];
        let (src, dst) = if lift {
            (&nested, &root)
        } else {
            (&root, &nested)
        };
        let rows = keys(doc.get("region", src)?.as_ref(), 0, 2);
        let index = |key: &str| rows.iter().position(|k| k == key).unwrap();
        let to = (!lift).then(|| index("box"));
        let (actual, row) = doc.drop_into("region", src, index(name), to)?;
        assert_eq!(&actual, dst);
        let selected = keys(doc.get("region", dst)?.as_ref(), row, 1);
        assert_eq!(selected, [target]);
        let mode = if lift { "parent" } else { "sibling" };
        println!(
            "{mode} name={name} occupied={occupied} moved={}",
            selected[0]
        );
    }
    let expected = Value::Compound(expected);
    assert_eq!(*doc.get("region", &[])?, expected);
    apply(&world, &sel, Edit::Tags(&doc), &out)?;
    let saved = Document::open(&World::open(&out)?, &sel)?;
    assert_eq!(*saved.get("region", &[])?, expected);
    assert_eq!(fs::read(file)?, original);
    Ok(())
}

#[test]
fn numbered_drop_preserves_both_typed_empty_lists() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = create(&temp.path().join("src"), 1)?;
    let out = temp.path().join("out");
    let sel = selection();
    let mut doc = Document::open(&src, &sel)?;
    doc.change("region", &[], Mutation::Insert("box", "{a:[1],b:{a:[2L]}}"))?;
    for p in ["box/a/0", "box/b/a/0"] {
        doc.change("region", &path(p), Mutation::Remove)?;
    }
    assert_eq!(
        doc.drop_into("region", &path("box"), 0, Some(1))?,
        (path("box/b"), 1)
    );
    apply(&src, &sel, Edit::Tags(&doc), &out)?;
    let saved = Document::open(&World::open(&out)?, &sel)?;
    for (p, kind) in [("box/b/a", Tag::Long), ("box/b/a1", Tag::Int)] {
        assert_eq!(saved.tag_target("region", &path(p))?.required, Some(kind));
    }
    Ok(())
}

#[test]
fn empty_list_type_follows_compound_drop_and_lift() -> Result<()> {
    let start = b"\x0a\0\x01R\x09\0\x01a\x03\0\0\0\0\x0a\0\x01b\0\0";
    let nested = b"\x0a\0\x01R\x0a\0\x01b\x09\0\x01a\x03\0\0\0\0\0\0";
    check_raw_edit(start, nested, |doc| doc.move_row("region", &[], 0, Some(1)))?;
    check_raw_edit(nested, b"\x0a\0\x01R\x09\0\x01a\x03\0\0\0\0\0", |doc| {
        doc.move_row("region", &path("b"), 0, None)?;
        doc.change("region", &path("b"), Mutation::Remove)
    })
}

#[test]
fn empty_lists_nested_directly_in_a_list_follow_forward_drag() -> Result<()> {
    check_raw_edit(
        b"\x0a\0\x01R\x09\0\x01a\x09\0\0\0\x03\x03\0\0\0\0\x02\0\0\0\0\x06\0\0\0\0\0",
        b"\x0a\0\x01R\x09\0\x01a\x09\0\0\0\x03\x02\0\0\0\0\x06\0\0\0\0\x03\0\0\0\0\0",
        |doc| doc.move_row("region", &path("a"), 0, Some(2)),
    )
}

#[test]
fn paste_uses_an_independent_snapshot_and_never_overwrites() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = create(&temp.path().join("src"), 9)?;
    let sel = selection();
    let mut doc = Document::open(&src, &sel)?;
    let clip = doc.copy_tag("region", &path("nested"))?;
    assert!(!doc.dirty());
    doc.change("region", &path("nested/list/0"), Mutation::Set("72"))?;
    let first = doc.paste_tag("poi", &[], None, &clip)?;
    assert_eq!(keys(&*doc.get("poi", &[])?, first, 1), ["nested1"]);
    doc.change("poi", &path("nested1/list/1"), Mutation::Set("91"))?;
    doc.paste_tag("poi", &[], None, &clip)?;
    doc.change("poi", &path("nested1"), Mutation::Remove)?;
    doc.paste_tag("poi", &[], None, &clip)?;
    let scalar = doc.copy_tag("poi", &path("nested/list/1"))?;
    doc.paste_tag("entities", &[], None, &scalar)?;
    let out = temp.path().join("paste");
    apply(&src, &sel, Edit::Tags(&doc), &out)?;
    let saved = Document::open(&World::open(&out)?, &sel)?;
    for name in ["nested", "nested1", "nested2"] {
        assert_eq!(
            saved.get("poi", &path(name))?,
            saved.get("entities", &path("nested"))?
        );
    }
    assert_eq!(*saved.get("entities", &path("Unknown"))?, nbt!(2));
    assert_eq!(*saved.get("region", &path("nested/list/0"))?, nbt!(72));
    assert_eq!(
        *Document::open(&src, &sel)?.get("region", &path("nested/list/0"))?,
        nbt!(1)
    );
    Ok(())
}

#[test]
fn typed_clipboard_supports_arrays_and_rejects_invalid_targets() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = create(&temp.path().join("src"), 9)?;
    let mut doc = Document::open(&src, &selection())?;
    let int = doc.copy_tag("region", &path("nested/ints/1"))?;
    let byte = doc.copy_tag("region", &path("nested/bytes/0"))?;
    let long = doc.copy_tag("region", &path("InhabitedTime"))?;
    assert!(doc.copy_tag("region", &[]).is_err());
    assert!(
        doc.paste_tag("poi", &path("nested/list"), None, &byte)
            .is_err()
    );
    assert!(
        doc.paste_tag("region", &path("nested/array"), Some(0), &int)
            .is_err()
    );
    assert!(
        doc.paste_tag("region", &path("nested/ints"), Some(usize::MAX), &int)
            .is_err()
    );
    assert!(!doc.dirty());
    assert_eq!(
        doc.paste_tag("poi", &path("nested/list"), Some(1), &int)?,
        2
    );
    doc.paste_tag("region", &path("nested/ints"), None, &int)?;
    doc.paste_tag("region", &path("nested/bytes"), Some(0), &byte)?;
    doc.paste_tag("region", &path("nested/array"), Some(1), &long)?;
    assert_eq!(*doc.get("poi", &path("nested/list"))?, nbt!([1, 2, 2, 3]));
    assert_eq!(*doc.get("region", &path("nested/ints"))?, nbt!([I;1,2,2]));
    assert_eq!(
        *doc.get("region", &path("nested/bytes"))?,
        nbt!([B;-128,-128,127])
    );
    assert_eq!(
        *doc.get("region", &path("nested/array"))?,
        nbt!([L;0,5,200,-7])
    );
    Ok(())
}

#[test]
fn paste_tracks_typed_empty_lists_in_copied_and_shifted_subtrees() -> Result<()> {
    fn root(types: &[u8]) -> Vec<u8> {
        let mut wire = b"\x0a\0\x01R\x09\0\x01a\x0a".to_vec();
        wire.extend((types.len() as u32).to_be_bytes());
        for &ty in types {
            wire.extend([9, 0, 1, b'0', ty, 0, 0, 0, 0, 0]);
        }
        wire.push(0);
        wire
    }
    check_raw_edit(&root(&[1, 3, 10]), &root(&[1, 10, 3, 10]), |doc| {
        let clip = doc.copy_tag("region", &path("a/2"))?;
        doc.paste_tag("region", &path("a"), Some(0), &clip)?;
        Ok(())
    })?;
    check_raw_edit(&root(&[1, 3, 10]), &root(&[10, 3, 10]), |doc| {
        let clip = doc.copy_tag("region", &path("a/2/0"))?;
        doc.change("region", &path("a/0/0"), Mutation::Remove)?;
        doc.paste_tag("region", &path("a/0"), None, &clip)?;
        Ok(())
    })
}

#[test]
fn new_tags_round_trip_all_twelve_types_and_preserve_original() -> Result<()> {
    use fastnbt::{ByteArray, IntArray, LongArray, Value};
    let temp = tempfile::tempdir()?;
    let world = create(&temp.path().join("source"), 17)?;
    let sel = selection();
    let mut doc = Document::open(&world, &sel)?;
    let parent = path("nested");
    let cases = [
        (Tag::Byte, "0", Value::Byte(0)),
        (Tag::Short, "-1", Value::Short(-1)),
        (Tag::Int, "1", Value::Int(1)),
        (Tag::Long, "9223372036854775807", Value::Long(i64::MAX)),
        (Tag::Float, "0.25", Value::Float(0.25)),
        (Tag::Double, "-0.5", Value::Double(-0.5)),
        (
            Tag::String,
            "  \0🌍{x:1} ",
            Value::String("  \0🌍{x:1} ".into()),
        ),
        (Tag::List, "", Value::List(vec![])),
        (Tag::Compound, "", Value::Compound(Default::default())),
        (
            Tag::ByteArray,
            "0",
            Value::ByteArray(ByteArray::new(vec![])),
        ),
        (
            Tag::IntArray,
            "3",
            Value::IntArray(IntArray::new(vec![0; 3])),
        ),
        (
            Tag::LongArray,
            "257",
            Value::LongArray(LongArray::new(vec![0; 257])),
        ),
    ];
    for (i, &(kind, input, _)) in cases.iter().enumerate() {
        let name = doc.tag_target("region", &parent)?.suggested_name.unwrap();
        assert_eq!(
            name,
            if i == 0 {
                "Unknown".to_string()
            } else {
                format!("Unknown{i}")
            }
        );
        let row = doc.create_tag(
            "region",
            &parent,
            None,
            NewTag {
                kind,
                name: &name,
                input,
            },
        )?;
        assert_eq!(keys(doc.get("region", &parent)?.as_ref(), row, 1), [name]);
    }
    let out = temp.path().join("edited");
    apply(&world, &sel, Edit::Tags(&doc), &out)?;
    let saved = Document::open(&World::open(&out)?, &sel)?;
    for (i, (_, _, value)) in cases.into_iter().enumerate() {
        let name = if i == 0 {
            "Unknown".to_string()
        } else {
            format!("Unknown{i}")
        };
        assert_eq!(*saved.get("region", &["nested".into(), name])?, value);
    }
    let original = Document::open(&world, &sel)?;
    assert_eq!(original.get("region", &parent)?, saved.get("poi", &parent)?);
    assert!(original.get("region", &path("nested/Unknown")).is_err());
    Ok(())
}

#[test]
fn invalid_new_tags_never_mutate_or_allocate_unbounded_arrays() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let world = create(temp.path(), 1)?;
    let mut doc = Document::open(&world, &selection())?;
    let target = doc.tag_target("poi", &[])?;
    let bytes = target.array_limit(Tag::ByteArray, "x").unwrap();
    assert_eq!(target.array_limit(Tag::IntArray, "x"), Some(bytes / 4));
    assert_eq!(target.array_limit(Tag::LongArray, "x"), Some(bytes / 8));
    assert_eq!(target.array_limit(Tag::ByteArray, "🌍"), Some(bytes - 5));
    for (kind, name, input) in [
        (Tag::End, "Bad", ""),
        (Tag::Byte, "Bad", "128"),
        (Tag::String, "", "text"),
        (Tag::String, "xPos", "text"),
        (Tag::Compound, &"\0".repeat(32768), ""),
        (Tag::LongArray, "x", &(bytes / 8 + 1).to_string()),
        (Tag::IntArray, "x", &usize::MAX.to_string()),
        (Tag::ByteArray, "x", "-1"),
    ] {
        assert!(
            doc.create_tag("poi", &[], None, NewTag { kind, name, input })
                .is_err()
        );
        assert!(!doc.dirty());
    }
    Ok(())
}

#[test]
fn new_list_items_obey_typed_empty_headers_and_indexed_placement() -> Result<()> {
    check_raw_edit(
        b"\x0a\0\x01R\x09\0\x01a\x03\0\0\0\0\0",
        b"\x0a\0\x01R\x09\0\x01a\x03\0\0\0\x03\0\0\0\x01\0\0\0\x02\0\0\0\x03\0",
        |doc| {
            let target = doc.tag_target("region", &path("a"))?;
            assert_eq!(target.required, Some(Tag::Int));
            assert!(target.suggested_name.is_none());
            let mut add = |kind, input, after| {
                doc.create_tag(
                    "region",
                    &path("a"),
                    after,
                    NewTag {
                        kind,
                        name: "",
                        input,
                    },
                )
            };
            assert!(add(Tag::Byte, "1", None).is_err());
            assert_eq!(add(Tag::Int, "1", None)?, 0);
            assert_eq!(add(Tag::Int, "3", None)?, 1);
            assert!(add(Tag::Long, "2", Some(0)).is_err());
            assert_eq!(add(Tag::Int, "2", Some(0))?, 1);
            Ok(())
        },
    )
}

#[test]
fn first_entry_must_match_the_empty_list_declaration() -> Result<()> {
    check_raw_edit(
        b"\x0a\0\x01R\x09\0\x01a\x03\0\0\0\x01\0\0\0\x08\0",
        b"\x0a\0\x01R\x09\0\x01a\x03\0\0\0\x01\0\0\0\x08\0",
        |doc| {
            let number = doc.copy_tag("region", &path("a/0"))?;
            let list = doc.copy_tag("region", &path("a"))?;
            doc.change("region", &path("a/0"), Mutation::Remove)?;
            assert!(
                doc.change("region", &path("a"), Mutation::Insert("", "1b"))
                    .is_err()
            );
            assert!(doc.paste_tag("region", &path("a"), None, &list).is_err());
            doc.paste_tag("region", &path("a"), None, &number)?;
            Ok(())
        },
    )
}

#[test]
fn paged_keys_match_a_full_sort_including_unicode_and_extreme_bounds() {
    use fastnbt::Value;
    let mut names: Vec<_> = (0..233).map(|i| format!("名前-{i}")).collect();
    names.extend(["", "é", "z", "a.b", "a/b", "🔴", "a", "aa", "10", "2"].map(String::from));
    let value = Value::Compound(
        names
            .iter()
            .cloned()
            .map(|key| (key, Value::Byte(0)))
            .collect(),
    );
    names.sort_unstable();
    for start in (0..=names.len()).chain([usize::MAX]) {
        for limit in [0, 1, 2, 10, 61, usize::MAX] {
            let expected: Vec<_> = names.iter().skip(start).take(limit).cloned().collect();
            assert_eq!(keys(&value, start, limit), expected);
        }
    }
}

#[test]
#[ignore = "timing comparison on a large synthetic compound"]
fn benchmark_key_pages() {
    use fastnbt::Value;
    use std::time::Instant;
    let value = Value::Compound(
        (0..65_536)
            .map(|i| (format!("field_{i:05}"), Value::Int(i)))
            .collect(),
    );
    let Value::Compound(items) = &value else {
        unreachable!()
    };
    let mut times = [vec![], vec![]];
    for run in 0..=32 {
        let start = (run * 7919) % items.len();
        let mut results = [vec![], vec![]];
        for k in [run % 2, 1 - run % 2] {
            let now = Instant::now();
            results[k] = if k == 0 {
                let mut all = items.keys().collect::<Vec<_>>();
                all.sort_unstable();
                all.into_iter().skip(start).take(10).cloned().collect()
            } else {
                keys(&value, start, 10)
            };
            let elapsed = now.elapsed();
            if run > 0 {
                times[k].push(elapsed);
            }
        }
        assert_eq!(results[0], results[1]);
    }
    for (name, mut t) in ["full", "page"].into_iter().zip(times) {
        t.sort_unstable();
        println!("{name} median {:?}", (t[15] + t[16]) / 2);
    }
}

#[test]
fn disjoint_array_edits_preserve_types_and_commit_once_per_layer() -> Result<()> {
    use mca_selector::tags::ArrayFill::{Packed, Raw};
    let temp = tempfile::tempdir()?;
    let world = create(&temp.path().join("source"), 1)?;
    let mut doc = Document::open(&world, &selection())?;
    let original = doc.clone();
    let five = Packing::new(5, true)?;
    let words = path("nested/array");
    let all = 0..2;
    for ranges in [
        vec![],
        vec![0..1, 3..4],
        vec![1..2, 0..1],
        vec![0..2, 1..3],
        vec![0..1, 2..2],
    ] {
        assert!(
            doc.fill_array("region", &words, &ranges, Raw("4L"))
                .is_err()
        );
    }
    for bad in [Raw("1"), Packed(five, 32)] {
        assert!(
            doc.fill_array("region", &words, &[0..1, 2..3], bad)
                .is_err()
        );
    }
    assert!(
        doc.fill_array("region", &words, &[1..2, 37..39], Packed(five, 15))
            .is_err()
    );
    assert!(!doc.dirty());
    assert_eq!(doc.get("region", &[])?, original.get("region", &[])?);
    doc.fill_array("region", &words, &[0..1, 2..3], Raw("-44L"))?;
    doc.fill_array(
        "region",
        &path("nested/bytes"),
        std::slice::from_ref(&all),
        Raw("-7b"),
    )?;
    doc.fill_array(
        "poi",
        &path("nested/ints"),
        std::slice::from_ref(&all),
        Raw("-52"),
    )?;
    doc.fill_array("entities", &words, &[0..2, 12..14], Packed(five, 15))?;
    let out = temp.path().join("saved");
    apply(&world, &selection(), Edit::Tags(&doc), &out)?;
    let saved = Document::open(&World::open(&out)?, &selection())?;
    assert_eq!(*saved.get("region", &words)?, nbt!([L;-44,5,-44]));
    assert_eq!(
        *saved.get("region", &path("nested/bytes"))?,
        nbt!([B;-7,-7])
    );
    assert_eq!(*saved.get("poi", &path("nested/ints"))?, nbt!([I;-52,-52]));
    assert_eq!(
        *saved.get("entities", &words)?,
        nbt!([L;-1152921504606846481,30,-7])
    );
    for layer in LAYERS {
        assert_eq!(saved.get(layer, &[])?, doc.get(layer, &[])?);
        assert_eq!(
            Document::open(&world, &selection())?.get(layer, &[])?,
            original.get(layer, &[])?
        );
    }
    Ok(())
}

#[test]
#[ignore = "in-memory timing with a generated document and two saved verification copies"]
fn benchmark_packed_array_edits() -> Result<()> {
    use mca_selector::tags::ArrayFill;
    use std::time::Instant;
    let temp = tempfile::tempdir()?;
    let source = create(&temp.path().join("base"), 17)?;
    let selection = selection();
    let mut base = Document::open(&source, &selection)?;
    let data = format!("[L;{}]", vec!["-1L"; 256].join(","));
    let target = path("nested/array");
    base.change("region", &target, Mutation::Set(&data))?;
    let layout = Packing::new(5, true)?;
    let ranges = [7..519, 1517..2029];
    let mut times = [vec![], vec![]];
    for iteration in 0..=12 {
        let mut pair = [base.clone(), base.clone()];
        for i in [iteration % 2, 1 - iteration % 2] {
            let start = Instant::now();
            if i == 0 {
                for row in ranges.iter().cloned().flatten() {
                    pair[i].set_bits("region", &target, layout, row, 9)?;
                }
            } else {
                pair[i].fill_array("region", &target, &ranges, ArrayFill::Packed(layout, 9))?;
            }
            let elapsed = start.elapsed();
            if iteration != 0 {
                times[i].push(elapsed);
            }
        }
        assert_eq!(pair[0].get("region", &[])?, pair[1].get("region", &[])?);
        if iteration == 12 {
            for (i, doc) in pair.iter().enumerate() {
                let out = temp.path().join(format!("saved-{i}"));
                apply(&source, &selection, Edit::Tags(doc), &out)?;
                let saved = Document::open(&World::open(&out)?, &selection)?;
                assert_eq!(saved.get("region", &[])?, doc.get("region", &[])?);
                let array = saved.get("region", &target)?;
                let fastnbt::Value::LongArray(words) = array.as_ref() else {
                    panic!("expected a long array");
                };
                for row in 0..layout.count(words) {
                    let selected = ranges.iter().any(|range| range.contains(&row));
                    assert_eq!(layout.get(words, row)?, if selected { 9 } else { 31 });
                }
            }
        }
    }
    for (label, mut samples) in ["individual", "batch"].into_iter().zip(times) {
        samples.sort_unstable();
        println!(
            "{label} median {:?} (range {:?} to {:?})",
            (samples[5] + samples[6]) / 2,
            samples[0],
            samples[11]
        );
    }
    Ok(())
}

// Construct typed arrays directly. Serializing the 4 MiB byte buffer through
// nbt! creates millions of temporary Value::Byte entries during setup, which
// obscures the peak memory cost of the edits and saved-copy checks.
fn large_record(
    words: Vec<i64>,
    mut section: std::collections::HashMap<String, fastnbt::Value>,
) -> fastnbt::Value {
    use fastnbt::{ByteArray, LongArray, Value};
    section.insert("data".into(), Value::LongArray(LongArray::new(words)));
    Value::Compound(std::collections::HashMap::from([
        (
            "extra".into(),
            Value::ByteArray(ByteArray::new(vec![19; 4 << 20])),
        ),
        (
            "sections".into(),
            Value::List(vec![Value::Compound(section)]),
        ),
    ]))
}

#[test]
#[ignore = "measure list edits on a generated 5 MiB record"]
fn benchmark_list_patch() -> Result<()> {
    use fastnbt::Value;
    use std::time::Instant;
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    fs::create_dir_all(src.join("region"))?;
    let mut writer = Writer::create(&src.join("region/r.0.0.mca"))?;
    let rows: Vec<_> = (0..256)
        .map(|i| nbt!({"id":i,"label":format!("row {i}")}))
        .collect();
    let record = large_record(
        vec![0; 1 << 17],
        std::collections::HashMap::from([("rows".into(), Value::List(rows.clone()))]),
    );
    writer.push(0, 900, &encode_as(&fastnbt::to_bytes(&record)?, 2)?)?;
    writer.finish()?;
    let world = World::open(&src)?;
    let base = Document::open(&world, &selection())?;
    let list = path("sections/0/rows");
    let source = path("sections/0/rows/17");
    let tag = base.copy_tag("region", &source)?;
    let labels = ["drag", "swap", "remove", "paste"];
    let mut samples = labels.map(|_| Vec::new());
    for run in 0..=16 {
        for slot in 0..labels.len() {
            let i = (slot + run) % labels.len();
            let mut doc = base.clone();
            let start = Instant::now();
            match i {
                0 => doc.move_row("region", &list, 17, Some(241))?,
                1 => doc.change("region", &source, Mutation::Shift(224))?,
                2 => doc.change("region", &source, Mutation::Remove)?,
                _ => {
                    doc.paste_tag("region", &list, Some(240), &tag)?;
                }
            }
            let elapsed = start.elapsed();
            let mut expected = rows.clone();
            match i {
                0 => {
                    let item = expected.remove(17);
                    expected.insert(241, item);
                }
                1 => expected.swap(17, 241),
                2 => {
                    expected.remove(17);
                }
                _ => expected.insert(241, rows[17].clone()),
            }
            assert_eq!(*doc.get("region", &list)?, Value::List(expected));
            if run == 0 {
                let out = temp.path().join(labels[i]);
                apply(&world, &selection(), Edit::Tags(&doc), &out)?;
                let saved = Document::open(&World::open(&out)?, &selection())?;
                assert_eq!(saved.get("region", &[])?, doc.get("region", &[])?);
            } else {
                samples[i].push(elapsed);
            }
        }
    }
    for (label, mut times) in labels.into_iter().zip(samples) {
        times.sort_unstable();
        println!("{label} median {:?}", (times[7] + times[8]) / 2);
    }
    Ok(())
}

#[test]
#[ignore = "compare scalar edits and insertions in a generated 5 MiB record"]
fn benchmark_scalar_patch() -> Result<()> {
    use std::time::Instant;
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    fs::create_dir_all(src.join("region"))?;
    let mut writer = Writer::create(&src.join("region/r.0.0.mca"))?;
    let record = large_record(
        vec![0; 1 << 17],
        std::collections::HashMap::from([("n".into(), nbt!(1i64)), ("label".into(), nbt!("hi"))]),
    );
    writer.push(0, 900, &encode_as(&fastnbt::to_bytes(&record)?, 2)?)?;
    writer.finish()?;
    let world = World::open(&src)?;
    let base = Document::open(&world, &selection())?;
    let parent = path("sections/0");
    let field = path("sections/0/label");
    let mut names = [vec![], vec![]];
    for run in 0..=16 {
        for i in [run % 2, 1 - run % 2] {
            let mut doc = base.clone();
            let mutation = if i == 0 {
                Mutation::Rename("caption")
            } else {
                Mutation::Remove
            };
            let start = Instant::now();
            doc.change("region", &field, mutation)?;
            let elapsed = start.elapsed();
            if run > 0 {
                names[i].push(elapsed);
            }
            assert!(doc.get("region", &field).is_err());
            assert_eq!(*base.get("region", &field)?, nbt!("hi"));
            if i == 0 {
                assert_eq!(*doc.get("region", &path("sections/0/caption"))?, nbt!("hi"));
            }
            if run == 0 {
                let out = temp.path().join(format!("name-{i}"));
                apply(&world, &selection(), Edit::Tags(&doc), &out)?;
                let saved = Document::open(&World::open(&out)?, &selection())?;
                assert_eq!(saved.get("region", &[])?, doc.get("region", &[])?);
            }
        }
    }
    for (label, mut samples) in ["rename", "remove"].into_iter().zip(names) {
        samples.sort_unstable();
        println!("{label} median {:?}", (samples[7] + samples[8]) / 2);
    }
    for (key, raw, snbt, insert_type) in [
        ("n", "-42", "-42L", None),
        ("label", "new value", "\"new value\"", None),
        ("added", "-42", "-42L", Some(Tag::Long)),
    ] {
        let field = path(&format!("sections/0/{key}"));
        let mut times = [vec![], vec![]];
        for run in 0..=16 {
            let mut pair = [base.clone(), base.clone()];
            for i in [run % 2, 1 - run % 2] {
                let start = Instant::now();
                match (i, insert_type) {
                    (0, Some(_)) => {
                        pair[i].change("region", &parent, Mutation::Insert(key, snbt))?
                    }
                    (0, None) => pair[i].change("region", &field, Mutation::Set(snbt))?,
                    (_, Some(kind)) => {
                        pair[i].create_tag(
                            "region",
                            &parent,
                            None,
                            NewTag {
                                kind,
                                name: key,
                                input: raw,
                            },
                        )?;
                    }
                    (_, None) => pair[i].change_scalar("region", &field, raw, None)?,
                }
                let elapsed = start.elapsed();
                if run > 0 {
                    times[i].push(elapsed);
                }
            }
            assert_eq!(pair[0].get("region", &[])?, pair[1].get("region", &[])?);
            if run == 0 {
                let out = temp.path().join(key);
                apply(&world, &selection(), Edit::Tags(&pair[1]), &out)?;
                let saved = Document::open(&World::open(&out)?, &selection())?;
                assert_eq!(saved.get("region", &[])?, pair[0].get("region", &[])?);
            }
        }
        for (label, mut samples) in ["snbt", "typed"].into_iter().zip(times) {
            samples.sort_unstable();
            println!(
                "{key} {label} median {:?} (range {:?} to {:?})",
                (samples[7] + samples[8]) / 2,
                samples[0],
                samples[15]
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "compare Set and Fill for one word of a five MiB generated record"]
fn benchmark_large_array_patch() -> Result<()> {
    use mca_selector::tags::ArrayFill;
    use std::time::Instant;
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    fs::create_dir_all(src.join("region"))?;
    let mut writer = Writer::create(&src.join("region/r.0.0.mca"))?;
    let record = large_record(vec![0; 1 << 17], Default::default());
    writer.push(0, 900, &encode_as(&fastnbt::to_bytes(&record)?, 2)?)?;
    writer.finish()?;
    let world = World::open(&src)?;
    let base = Document::open(&world, &selection())?;
    let array = path("sections/0/data");
    let word = path("sections/0/data/65536");
    let rows = 65536..65537;
    let mut times = [vec![], vec![]];
    for run in 0..=16 {
        let mut pair = [base.clone(), base.clone()];
        for i in [run % 2, 1 - run % 2] {
            let start = Instant::now();
            if i == 0 {
                pair[i].change("region", &word, Mutation::Set("-42L"))?;
            } else {
                pair[i].fill_array(
                    "region",
                    &array,
                    std::slice::from_ref(&rows),
                    ArrayFill::Raw("-42L"),
                )?;
            }
            let elapsed = start.elapsed();
            if run > 0 {
                times[i].push(elapsed);
            }
        }
        assert_eq!(pair[0].get("region", &[])?, pair[1].get("region", &[])?);
        assert_eq!(base.get("region", &[])?.as_ref(), &record);
        if run == 16 {
            for (i, doc) in pair.iter().enumerate() {
                let output = temp.path().join(format!("copy-{i}"));
                apply(&world, &selection(), Edit::Tags(doc), &output)?;
                let saved = Document::open(&World::open(&output)?, &selection())?;
                assert_eq!(saved.get("region", &[])?, doc.get("region", &[])?);
                assert_eq!(saved.get("region", &word)?.as_ref(), &nbt!(-42i64));
            }
        }
    }
    for (label, mut samples) in ["set", "fill"].into_iter().zip(times) {
        samples.sort_unstable();
        println!(
            "{label} median {:?} (range {:?} to {:?})",
            (samples[7] + samples[8]) / 2,
            samples[0],
            samples[15]
        );
    }
    Ok(())
}

#[test]
#[ignore = "compare numeric array moves in a five MiB generated record"]
fn benchmark_array_moves() -> Result<()> {
    use fastnbt::LongArray;
    use std::time::Instant;
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    fs::create_dir_all(src.join("region"))?;
    let file = src.join("region/r.0.0.mca");
    let mut writer = Writer::create(&file)?;
    let words: Vec<i64> = (0..1 << 17).map(|n| (n % 251) - 111).collect();
    let record = large_record(words.clone(), Default::default());
    writer.push(0, 900, &encode_as(&fastnbt::to_bytes(&record)?, 2)?)?;
    writer.finish()?;
    let original = fs::read(&file)?;
    let world = World::open(&src)?;
    let base = Document::open(&world, &selection())?;
    let array = path("sections/0/data");
    let word = path("sections/0/data/65536");
    let mut times = [vec![], vec![]];
    let mut dragged = words.clone();
    let first = dragged.remove(17);
    dragged.insert(words.len() - 1, first);
    let mut shifted = words;
    shifted.swap(65536, 65537);
    let expected = [
        fastnbt::Value::LongArray(LongArray::new(dragged)),
        fastnbt::Value::LongArray(LongArray::new(shifted)),
    ];
    for trial in 0..=16 {
        for i in [trial % 2, 1 - trial % 2] {
            let mut doc = base.clone();
            let start = Instant::now();
            if i == 0 {
                doc.move_row("region", &array, 17, Some((1 << 17) - 1))?;
            } else {
                doc.change("region", &word, Mutation::Shift(1))?;
            }
            let elapsed = start.elapsed();
            if trial > 0 {
                times[i].push(elapsed);
            }
            assert_eq!(doc.get("region", &array)?.as_ref(), &expected[i]);
            assert_eq!(base.get("region", &[])?.as_ref(), &record);
            if trial == 16 {
                let output = temp.path().join(format!("copy-{i}"));
                apply(&world, &selection(), Edit::Tags(&doc), &output)?;
                let saved = Document::open(&World::open(&output)?, &selection())?;
                assert_eq!(saved.get("region", &[])?, doc.get("region", &[])?);
            }
        }
    }
    assert_eq!(fs::read(file)?, original);
    for (label, mut samples) in ["drag", "shift"].into_iter().zip(times) {
        samples.sort_unstable();
        println!(
            "{label} median_ns={} min_ns={} max_ns={}",
            ((samples[7] + samples[8]) / 2).as_nanos(),
            samples[0].as_nanos(),
            samples[15].as_nanos(),
        );
    }
    Ok(())
}

#[test]
fn sparse_packed_edits_match_independent_bits_after_saving() -> Result<()> {
    use mca_selector::tags::ArrayFill;
    // Independent of Packing's address and masks. Store one array per
    // width and layout, then check all payloads in one saved revision.
    let mut raw = b"\x0a\0\x01R\x09\0\x01a\x0c\0\0\0\x80".to_vec();
    let initial = [0x95d0_410f_1f85_b8d3u64; 13];
    let mut expected = raw.clone();
    let mut cases = Vec::new();
    for overlap in [false, true] {
        for width in 1..=64 {
            let count = if overlap {
                64 * initial.len() / width
            } else {
                (64 / width) * initial.len()
            };
            let ranges = [0..1, 2..5, count / 2..count / 2 + 1, count - 2..count];
            let number = 0xa52f_36c0_17d4_8b5du64 >> (64 - width);
            let mut changed = initial;
            let mut bit = 0;
            for field in 0..count {
                if !overlap && bit % 64 + width > 64 {
                    bit += 64 - bit % 64;
                }
                if ranges.iter().any(|r| r.contains(&field)) {
                    for offset in 0..width {
                        let target = bit + offset;
                        let mask = 1 << (target % 64);
                        let word = &mut changed[target / 64];
                        *word = (*word & !mask) | (((number >> offset) & 1) << (target % 64));
                    }
                }
                bit += width;
            }
            for (record, words) in [(&mut raw, initial), (&mut expected, changed)] {
                record.extend_from_slice(&(words.len() as i32).to_be_bytes());
                record.extend(words.into_iter().flat_map(u64::to_be_bytes));
            }
            cases.push((Packing::new(width, overlap)?, ranges, number));
        }
    }
    raw.push(0);
    expected.push(0);
    check_raw_edit(&raw, &expected, |doc| {
        let original = doc.clone();
        for (i, (layout, ranges, value)) in cases.into_iter().enumerate() {
            let path = ["a".into(), i.to_string()];
            doc.fill_array("region", &path, &ranges, ArrayFill::Packed(layout, value))?;
        }
        assert!(!original.dirty());
        assert_eq!(
            *original.get("region", &[])?,
            fastnbt::from_bytes::<fastnbt::Value>(&raw)?
        );
        assert_eq!(
            *doc.get("region", &[])?,
            fastnbt::from_bytes::<fastnbt::Value>(&expected)?
        );
        Ok(())
    })
}

#[test]
fn numeric_moves_preserve_every_byte_outside_the_target_array() -> Result<()> {
    for (tag, width) in [(7, 1), (11, 4), (12, 8)] {
        let values = [i64::MIN + 128, -1, 0x1234_5678_09ab_cd23, i64::MAX];
        let encode = |order: [usize; 4]| {
            // Named root, typed empty list, NaN payload, and two identically named
            // arrays in separate compounds. Only the second array should change.
            let mut bytes = b"\x0a\0\x01R\x09\0\x01z\x03\0\0\0\0\x05\0\x01f\x7f\xc0\0\x04".to_vec();
            bytes.extend(b"\x09\0\x01a\x0a\0\0\0\x02");
            for indices in [[0, 1, 2, 3], order] {
                bytes.push(tag);
                bytes.extend(b"\0\x01w\0\0\0\x04");
                for i in indices {
                    bytes.extend_from_slice(&values[i].to_be_bytes()[8 - width..]);
                }
                bytes.push(0);
            }
            bytes.push(0);
            bytes
        };
        let start = encode([0, 1, 2, 3]);
        let forward = encode([1, 2, 3, 0]);
        let array = path("a/1/w");
        check_raw_edit(&start, &forward, |doc| {
            assert!(doc.move_row("region", &array, 0, Some(4)).is_err());
            assert!(doc.move_row("region", &array, 4, Some(0)).is_err());
            assert!(
                doc.change("region", &path("a/1/w/0"), Mutation::Shift(-1))
                    .is_err()
            );
            assert!(!doc.dirty());
            doc.move_row("region", &array, 0, Some(3))
        })?;
        check_raw_edit(&forward, &encode([0, 3, 2, 1]), |doc| {
            doc.move_row("region", &array, 3, Some(0))?;
            // Non-adjacent Shift swaps two items, unlike a drag.
            doc.change("region", &path("a/1/w/3"), Mutation::Shift(-2))
        })?;
    }
    Ok(())
}

#[test]
fn resizing_arrays_preserves_unrelated_duplicates_and_neighboring_bytes() -> Result<()> {
    let record = |bytes: &[i8], ints: &[i32], longs: &[i64]| {
        // Nonempty root name, variable-depth fields, a repeated sibling
        // key, a typed empty list and the exact payload of a NaN.
        let mut raw =
            b"\x0a\0\x01R\x01\0\x01v\x01\x01\0\x01v\x02\x09\0\x01a\x0a\0\0\0\x01".to_vec();
        raw.extend(b"\x07\0\x01b");
        raw.extend((bytes.len() as u32).to_be_bytes());
        raw.extend(bytes.iter().map(|&b| b as u8));
        raw.extend(b"\x0b\0\x01i");
        raw.extend((ints.len() as u32).to_be_bytes());
        raw.extend(ints.iter().flat_map(|n| n.to_be_bytes()));
        raw.extend(b"\x0c\0\x01l");
        raw.extend((longs.len() as u32).to_be_bytes());
        raw.extend(longs.iter().flat_map(|n| n.to_be_bytes()));
        raw.extend(b"\x09\0\x01t\x08\0\0\0\0\0\x05\0\x01q\x7f\xc0\0\x51\0");
        raw
    };
    let empty = record(&[], &[], &[]);
    let start = record(&[1, 2], &[3, 4], &[5, 6]);
    let inserted = record(&[1, -128, 2], &[3, i32::MIN, 4], &[5, i64::MIN, 6]);
    check_raw_edit(&empty, &start, |doc| {
        for (key, first, second) in [("b", "1b", "2b"), ("i", "3", "4"), ("l", "5L", "6L")] {
            for value in [first, second] {
                doc.change(
                    "region",
                    &path(&format!("a/0/{key}")),
                    Mutation::Insert("", value),
                )?;
            }
        }
        Ok(())
    })?;
    check_raw_edit(&start, &inserted, |doc| {
        let original = doc.clone();
        for (key, kind, input) in [
            ("b", Tag::Byte, "-128"),
            ("i", Tag::Int, "-2147483648"),
            ("l", Tag::Long, "-9223372036854775808"),
        ] {
            let target = path(&format!("a/0/{key}"));
            let new = NewTag {
                kind,
                name: "",
                input,
            };
            assert_eq!(doc.create_tag("region", &target, Some(0), new)?, 1);
            assert_eq!(
                mca_selector::tags::length(original.get("region", &target)?.as_ref()),
                Some(2)
            );
        }
        assert!(!original.dirty());
        Ok(())
    })?;
    let pasted = record(&[1, 2, 2], &[3, 4, 4], &[5, 6, 6]);
    check_raw_edit(&start, &pasted, |doc| {
        for key in ["b", "i", "l"] {
            let clip = doc.copy_tag("region", &path(&format!("a/0/{key}/1")))?;
            doc.paste_tag("region", &path(&format!("a/0/{key}")), Some(0), &clip)?;
        }
        Ok(())
    })?;
    check_raw_edit(&inserted, &empty, |doc| {
        for key in ["b", "i", "l"] {
            for index in [1, 0, 0] {
                doc.change(
                    "region",
                    &path(&format!("a/0/{key}/{index}")),
                    Mutation::Remove,
                )?;
            }
        }
        Ok(())
    })
}

#[test]
fn resizing_arrays_never_guesses_between_identical_names() -> Result<()> {
    let raw =
        b"\x0a\0\0\x07\0\x01a\0\0\0\x01\x01\x07\0\x01a\0\0\0\x01\x02\x07\0\x01b\0\0\0\x01\x03\0";
    let mut expected = raw.to_vec();
    expected[raw.len() - 2] = 4;
    check_raw_edit(raw, &expected, |doc| {
        let clip = doc.copy_tag("region", &path("b/0"))?;
        assert!(
            doc.change("region", &path("a/0"), Mutation::Remove)
                .is_err()
        );
        assert!(
            doc.change("region", &path("a"), Mutation::Insert("", "3b"))
                .is_err()
        );
        assert!(doc.paste_tag("region", &path("a"), None, &clip).is_err());
        assert!(
            doc.paste_tag("region", &path("b"), Some(usize::MAX), &clip)
                .is_err()
        );
        assert!(doc.paste_tag("region", &path("b"), Some(1), &clip).is_err());
        assert!(
            doc.change("region", &path("b"), Mutation::Insert("", "1L"))
                .is_err()
        );
        assert!(!doc.dirty());
        doc.change("region", &path("b/0"), Mutation::Set("4b"))
    })
}

#[test]
fn array_edits_change_only_the_requested_payload_bytes() -> Result<()> {
    use mca_selector::tags::ArrayFill;
    // Named root, typed empty list, a NaN with a noncanonical payload, and two
    // list entries containing the same key. The second entry has two long words.
    let mut bytes = b"\x0a\0\x01R\x09\0\x01z\x03\0\0\0\0\x05\0\x01f\x7f\xc0\0\x04".to_vec();
    bytes.extend(b"\x09\0\x01a\x0a\0\0\0\x02");
    bytes.extend(b"\x0c\0\x01w\0\0\0\x01\x00\x00\x00\x00\x00\x00\x00\x00\0");
    bytes.extend(b"\x0c\0\x01w\0\0\0\x02");
    let at = bytes.len();
    bytes.extend([0; 16]);
    bytes.extend(b"\0\x07\0\x01b\0\0\0\x03\xff\x11\x22\0");
    let mut expected = bytes.clone();
    expected[at] = 0xf0;
    expected[at + 15] = 1;
    let end = expected.len();
    expected[end - 2] = 0x80;
    check_raw_edit(&bytes, &expected, |doc| {
        let five = Packing::new(5, true)?;
        doc.fill_array(
            "region",
            &path("a/1/w"),
            std::slice::from_ref(&(12..13)),
            ArrayFill::Packed(five, 31),
        )?;
        doc.fill_array(
            "region",
            &path("b"),
            std::slice::from_ref(&(2..3)),
            ArrayFill::Raw("-128b"),
        )
    })
}
