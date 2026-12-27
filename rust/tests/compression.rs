use anyhow::Result;
use mca_selector::{
    fixture,
    operations::{Changes, Edit, apply},
    query::Query,
    region::{Reader, Writer, encode_as},
    selection::{Region, Selection},
    world::World,
};
use std::fs;

#[test]
fn codecs_and_external_records_are_preserved_on_edit() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    fixture::generate(&src, 1, false)?;
    let original = World::open(&src)?;
    let mut one = Selection::default();
    one.set(1, 0, true);
    for codec in [
        "ZLIB",
        "GZIP",
        "LZ4",
        "UNCOMPRESSED",
        "ZLIB_EXT",
        "GZIP_EXT",
        "LZ4_EXT",
        "UNCOMPRESSED_EXT",
    ] {
        let output = tmp.path().join(codec);
        let change = Changes::parse(
            &format!("Timestamp=12345,Compression={codec},Biome=desert,RemoveLightingInfo=true"),
            false,
        )?;
        apply(&original, &one, Edit::Change(&change), &output)?;
        let first = World::open(&output)?;
        let next = tmp.path().join(format!("{codec}-changed"));
        apply(
            &first,
            &one,
            Edit::Change(&Changes::parse("InhabitedTime=1 minute", false)?),
            &next,
        )?;
        let w = World::open(&next)?;
        let query = Query::parse(&format!(
            "Compression={codec} AND Biome contains desert AND InhabitedTime=1200 AND Timestamp=12345"
        ))?;
        assert_eq!(query.run(&w, Some(&one))?, one);
        assert_eq!(
            next.join("region/c.1.0.mcc").exists(),
            codec.ends_with("_EXT")
        );
    }
    Ok(())
}

#[test]
fn multiblock_lz4_and_corruption() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let bytes: Vec<u8> = (0..225000).map(|i| (i % 241) as u8).collect();
    let mut raw = encode_as(&bytes, 4)?;
    let mut region = Writer::create(&tmp.path().join("r.0.0.mca"))?;
    region.push(0, 0, &raw)?;
    raw[22] ^= 1;
    region.push(1, 0, &raw)?;
    region.finish()?;
    let mut reader = Reader::open(tmp.path(), Region(0, 0))?;
    let mut decoded = vec![];
    reader.decode(0, &mut raw, &mut decoded)?;
    assert!(decoded == bytes);
    assert!(reader.decode(1, &mut raw, &mut decoded).is_err());
    Ok(())
}

#[test]
fn unsupported_edits_are_rejected_without_publishing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    fs::create_dir_all(src.join("region"))?;
    let mut writer = Writer::create(&src.join("region/r.0.0.mca"))?;
    let legacy =
        fastnbt::nbt!({"DataVersion":1343,"Level":{"xPos":0,"zPos":0,"InhabitedTime":1i64}});
    writer.push(0, 0, &encode_as(&fastnbt::to_bytes(&legacy)?, 3)?)?;
    writer.finish()?;
    let world = World::open(&src)?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let out = tmp.path().join("edited");
    assert!(
        apply(
            &world,
            &all,
            Edit::Change(&Changes::parse("ForceBlend=true", false)?),
            &out
        )
        .is_err()
    );
    assert!(!out.exists());
    assert!(Changes::parse("Compression=7", false).is_err());
    Ok(())
}

#[test]
fn compare_all_present_layers_and_keep_direct_edits_scoped() -> Result<()> {
    use mca_selector::query::{FilterIndex, Progress};
    use std::sync::Arc;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("world");
    for (layer, region, entries) in [
        ("region", 0, &[(0, 2), (1, 2), (2, 1), (3, 1), (4, 2)][..]),
        ("entities", 0, &[(0, 2), (1, 1), (3, 1), (5, 1), (7, 2)]),
        ("poi", 0, &[(1, 1), (3, 2), (6, 1), (7, 1)]),
        ("entities", -1, &[(31, 1)]),
    ] {
        let dir = root.join(layer);
        fs::create_dir_all(&dir)?;
        let mut writer = Writer::create(&dir.join(Region(region, 0).name()))?;
        for &(slot, codec) in entries.iter().rev() {
            let x = region * 32 + slot as i32;
            let tag = match layer {
                "region" => fastnbt::nbt!({"xPos":x,"zPos":0,"InhabitedTime":41i64}),
                "entities" => fastnbt::nbt!({"Entities":[{"id":"minecraft:pig"}]}),
                _ => fastnbt::nbt!({"Sections":{}}),
            };
            writer.push(slot, 900, &encode_as(&fastnbt::to_bytes(&tag)?, codec)?)?;
        }
        writer.finish()?;
    }
    let w = Arc::new(World::open(&root)?);
    let selected = |xs: &[i32]| {
        let mut mask = Selection::default();
        for &x in xs {
            mask.set(x, 0, true);
        }
        mask
    };
    let cached = FilterIndex::default();
    for (i, (where_, xs)) in [
        ("= ZLIB", &[0, 4][..]),
        ("= GZIP", &[2]),
        ("!= ZLIB", &[1, 2, 3]),
        ("!= GZIP", &[0, 1, 3, 4]),
        ("< ZLIB", &[2, 3]),
    ]
    .into_iter()
    .enumerate()
    {
        let q = Query::parse(&format!("Compression {where_}"))?;
        let progress = Progress::default();
        assert_eq!(q.run(&w, None)?, selected(xs));
        assert_eq!(cached.select(&q, &w, None, &progress)?, selected(xs));
        assert_eq!(progress.used_index(), (1..4).contains(&i));
    }
    for (filter, xs, reused) in [
        (
            "Compression = GZIP OR Compression = ZLIB",
            &[0, 2, 4][..],
            true,
        ),
        ("!(Compression = GZIP OR Compression = ZLIB)", &[1, 3], true),
        ("Compression < ZLIB AND Compression != GZIP", &[3], false),
        (
            "Compression = ZLIB OR Compression < ZLIB",
            &[0, 2, 3, 4],
            false,
        ),
    ] {
        let q = Query::parse(filter)?;
        let progress = Progress::default();
        assert_eq!(q.run(&w, None)?, selected(xs), "{filter}");
        assert_eq!(
            cached.select(&q, &w, None, &progress)?,
            selected(xs),
            "{filter}"
        );
        assert_eq!(progress.used_index(), reused, "{filter}");
    }
    let gzip = Query::parse("Compression = GZIP")?;
    let csv = gzip.select(&w, None)?;
    assert_eq!(csv, selected(&[-1, 2, 5, 6]));
    assert_eq!(
        gzip.select(&w, Some(&selected(&[-1, 1, 5])))?,
        selected(&[-1, 5])
    );
    let others = Query::parse("Compression != GZIP")?.select(&w, None)?;
    for x in -32..32 {
        assert_ne!(csv.contains(x, 0), others.contains(x, 0));
    }
    for query in ["#Entities > 0", "Entities contains pig"] {
        let q = Query::parse(query)?;
        assert_eq!(q.select(&w, None)?, selected(&[-1, 0, 1, 3, 5, 7]));
        assert_eq!(q.run(&w, None)?, selected(&[0, 1, 3]));
    }
    let q = Query::parse("Compression=GZIP AND Entities contains pig")?;
    assert_eq!(q.select(&w, None)?, selected(&[-1, 5]));
    assert_eq!(q.run(&w, None)?, Selection::default());
    let output = tmp.path().join("copy");
    apply(&w, &gzip.run(&w, None)?, Edit::Delete, &output)?;
    assert_eq!(World::open(&output)?.count, 4);
    for file in ["entities/r.0.0.mca", "entities/r.-1.0.mca", "poi/r.0.0.mca"] {
        assert_eq!(fs::read(root.join(file))?, fs::read(output.join(file))?);
    }
    Ok(())
}

#[test]
fn filter_read_errors_name_the_actual_layer_and_external_record() -> Result<()> {
    use mca_selector::query::ChunkReadError;

    // The physical slot, not an xPos stored in broken NBT, identifies the file.
    let pos = Region(-3, 2);
    let slot = 65;
    let bad_nbt = [10, 0, 0, 3, 0, 4, b'x', b'P', b'o', b's'];
    let damaged = encode_as(&bad_nbt, 3)?;
    let stub = [0, 0, 0, 1, 130];
    let compressed = encode_as(&bad_nbt, 2)?;
    let bad_codec = [0, 0, 0, 1, 17];
    for (layer, raw, external, filter) in [
        ("region", damaged.as_slice(), None, "InhabitedTime < 1200"),
        ("region", &damaged, None, "Palette contains dirt"),
        ("region", &damaged, None, "Structures contains village"),
        ("region", &stub, None, "xPos < 0"),
        ("region", &stub, Some(&compressed[5..]), "xPos < 0"),
        ("region", &stub, Some(&b"bad zlib"[..]), "xPos < 0"),
        ("entities", &damaged, None, "#Entities > 0"),
        ("entities", &stub, None, "Compression = ZLIB"),
        ("poi", &bad_codec, None, "Compression = ZLIB"),
    ] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join(layer);
        fs::create_dir(&dir)?;
        if layer != "region" {
            let terrain = tmp.path().join("region");
            fs::create_dir(&terrain)?;
            let mut file = Writer::create(&terrain.join(pos.name()))?;
            file.push(slot, 0, &fixture::chunk(-95, 66, false)?)?;
            file.finish()?;
        }
        let path = dir.join(pos.name());
        let body = dir.join("c.-95.66.mcc");
        let mut file = Writer::create(&path)?;
        file.push(slot, 0, raw)?;
        file.finish()?;
        if let Some(bytes) = external {
            fs::write(&body, bytes)?;
        }
        let original = fs::read(&path)?;
        let world = World::open(tmp.path())?;
        let error = Query::parse(filter)?.select(&world, None).unwrap_err();
        let message = format!("{error:#}");
        assert_eq!(
            error.downcast_ref::<ChunkReadError>().unwrap().chunk,
            (-95, 66)
        );
        assert!(message.contains(&path.display().to_string()), "{message}");
        assert!(message.contains("slot 65"), "{message}");
        assert!(error.chain().count() > 1);
        if raw == stub {
            assert!(message.contains(&body.display().to_string()), "{message}");
        }
        assert_eq!(fs::read(&path)?, original);
        assert_eq!(fs::read(body).ok().as_deref(), external);
    }
    Ok(())
}

#[test]
fn only_open_payloads_that_can_still_affect_the_result() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir(&dir)?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    let valid = fastnbt::to_bytes(&fastnbt::nbt!({"InhabitedTime":10i64}))?;
    writer.push(1, 0, &[0, 0, 0, 2, 1, 0])?; // intact prefix, unreadable gzip
    writer.push(0, 0, &encode_as(&valid, 2)?)?;
    writer.finish()?;
    let w = World::open(tmp.path())?;
    let run = |q| Query::parse(q)?.run(&w, None);
    let mut expected = Selection::default();
    expected.set(0, 0, true);
    assert_eq!(run("InhabitedTime > 0 AND Compression = ZLIB")?, expected);
    assert_eq!(run("Compression != GZIP AND InhabitedTime > 0")?, expected);
    expected.set(1, 0, true);
    assert_eq!(run("InhabitedTime > 0 OR Compression = GZIP")?, expected);
    assert!(run("InhabitedTime > 0 AND Compression = GZIP").is_err());
    Ok(())
}

#[test]
fn skip_excluded_sidecar_payloads_at_coordinates_without_terrain() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::create_dir(root.join("region"))?;
    fs::create_dir(root.join("entities"))?;
    let mut terrain = Writer::create(&root.join("region/r.0.0.mca"))?;
    terrain.push(0, 0, &fixture::chunk(0, 0, false)?)?;
    terrain.finish()?;
    let mut file = Writer::create(&root.join("entities/r.0.0.mca"))?;
    file.push(1, 0, &[0, 0, 0, 2, 1, 0])?; // damaged GZIP stream
    let pigs = fastnbt::nbt!({"Entities":[{"id":"minecraft:pig"}]});
    file.push(2, 0, &encode_as(&fastnbt::to_bytes(&pigs)?, 2)?)?;
    file.finish()?;
    let world = World::open(root)?;
    let csv = |s| Query::parse(s)?.select(&world, None);
    let mut expected = Selection::default();
    expected.set(2, 0, true);
    for q in [
        "Entities contains pig AND Compression = ZLIB",
        "Compression != GZIP AND #Entities > 0",
        "#Entities > 0 AND Circle contains 2;0;0",
        "!(Compression = GZIP OR #Entities = 0)",
    ] {
        assert_eq!(csv(q)?, expected, "{q}");
    }
    expected.set(1, 0, true);
    assert_eq!(csv("#Entities > 0 OR Compression = GZIP")?, expected);
    assert_eq!(
        csv("Circle contains 1;0;0 OR Entities contains pig")?,
        expected
    );
    let error = csv("Compression = GZIP AND #Entities > 0").unwrap_err();
    let message = format!("{error:#}");
    assert!(message.contains("chunk 1,0"));
    let path = root.join("entities").join("r.0.0.mca");
    assert!(message.contains(&path.display().to_string()), "{message}");
    assert!(message.contains("decompression failed"));
    assert!(csv("Circle contains 1;0;0 AND Entities contains pig").is_err());
    Ok(())
}
