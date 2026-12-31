use anyhow::Result;
use fastnbt::{Value, nbt};
use mca_selector::{
    query::Query,
    region::{Writer, encode},
    selection::Region,
    structures,
    world::World,
};

#[test]
fn named_banners_read_legacy_json_and_native_names_without_changing_starts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    std::fs::create_dir(&dir)?;
    let r = Region(-1, -1);
    let path = dir.join(r.name());
    let mut file = Writer::create(&path)?;
    let legacy = nbt!({"DataVersion": 1343, "Level": {"TileEntities": [
        {"id":"Banner","x":-512,"y":69,"z":-511,"CustomName":"§aHome\nbase"}
    ]}});
    let json = nbt!({"DataVersion":3465, "block_entities":[
        {"id":"minecraft:banner","x":-495,"y":76,"z":-512,
            "CustomName":r#"{"text":"西","extra":[{"text":" gate 🗺"}],"clickEvent":{"value":"hidden"}}"#},
        {"id":"minecraft:banner","x":-496,"y":45,"z":-510,"CustomName":r#""Village""#},
        {"id":"minecraft:banner","x":-500,"y":46,"z":-510,"CustomName":"foreign slot"},
        {"id":"minecraft:banner","x":-496,"y":47,"z":-510},
        {"id":"minecraft:banner","x":-496,"y":48,"z":-510,"CustomName":" \n "},
        {"id":"mod:banner","x":-496,"y":49,"z":-510,"CustomName":"not vanilla"}
    ],"structures":{"starts":{"minecraft:fortress":{"id":"fortress"}}}});
    let native = nbt!({"DataVersion":4325, "block_entities":[
        {"id":"minecraft:banner","x":-470,"y":-20,"z":-501,"CustomName":{"text":"Vault","extra":[{"text":" 7"}]}},
        {"id":"minecraft:banner","x":-469,"y":73,"z":-501,"CustomName":"\"quoted\""},
        {"id":"minecraft:chest","x":-468,"y":73,"z":-501,"CustomName":"chest","Items":[
            {"id":"minecraft:banner","x":-468,"y":73,"z":-501,"CustomName":"item"}
        ]}
    ]});
    for (i, tag) in [legacy, json, native].into_iter().enumerate() {
        file.push(i, 17, &encode(&fastnbt::to_bytes(&tag)?)?)?;
    }
    file.finish()?;
    let original = std::fs::read(&path)?;
    let both = structures::read_markers(&dir, r, true, true)?;
    assert_eq!(
        both.starts.as_ref().unwrap(),
        &structures::read(tmp.path(), r)?
    );
    let banners = both.banners.unwrap();
    assert_eq!(banners.len(), 3);
    assert_eq!(banners[&0][0].name, "Home base");
    assert_eq!(banners[&1].len(), 2);
    assert_eq!(banners[&1][0].name, "Village");
    assert_eq!(banners[&1][1].name, "西 gate 🗺");
    assert_eq!(banners[&2].len(), 2);
    let vault = &banners[&2][0];
    assert_eq!(
        (vault.name.as_str(), vault.x, vault.y, vault.z),
        ("Vault 7", -470, -20, -501)
    );
    assert_eq!(banners[&2][1].name, "\"quoted\"");
    let only = structures::read_markers(&dir, r, false, true)?;
    assert!(only.starts.is_none());
    assert_eq!(only.banners.unwrap(), banners);
    assert!(
        structures::read_markers(&dir, r, true, false)?
            .banners
            .is_none()
    );
    assert_eq!(std::fs::read(&path)?, original);
    Ok(())
}

#[test]
fn marker_preview_keeps_healthy_chunks_and_independent_layers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    std::fs::create_dir(&dir)?;
    let region = Region(-1, 0);
    let path = dir.join(region.name());
    let mut file = Writer::create(&path)?;
    let mixed = nbt!({"structures":{"starts":42},"block_entities":[
        {"id":"minecraft:banner","x":-511,"y":5,"z":4,"CustomName":"Port"}
    ]});
    file.push(0, 1, &encode(&fastnbt::to_bytes(&mixed)?)?)?;
    // A missing external payload must not prevent reading the next slot.
    file.push(1, 1, &[0, 0, 0, 1, 130])?;
    let good = nbt!({"structures":{"starts":{"minecraft:fortress":{"id":"fortress"}}},
        "block_entities":[{"id":"minecraft:banner","x":-479,"y":5,"z":4,"CustomName":"Gate"}]});
    file.push(2, 1, &encode(&fastnbt::to_bytes(&good)?)?)?;
    file.finish()?;
    let original = std::fs::read(&path)?;

    assert!(structures::read(tmp.path(), region).is_err());
    assert!(structures::read_markers(&dir, region, false, true).is_err());
    let preview = structures::MarkerPreview::read(&dir, region, true, true);
    let warning = format!("{:#}", preview.warning.unwrap());
    assert!(
        warning.contains("chunk -32, 0") && warning.contains("structure starts"),
        "{warning}"
    );
    let layers = preview.layers;
    let starts = layers.starts.unwrap();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[&2], ["fortress"]);
    let banners = layers.banners.unwrap();
    assert_eq!(banners.len(), 2);
    assert_eq!(banners[&0][0].name, "Port");
    assert_eq!(banners[&2][0].name, "Gate");

    let only = structures::MarkerPreview::read(&dir, region, false, true);
    assert!(only.layers.starts.is_none());
    assert_eq!(only.layers.banners.unwrap(), banners);
    assert!(only.warning.unwrap().to_string().contains("chunk -31, 0"));
    assert_eq!(std::fs::read(&path)?, original);
    Ok(())
}

#[test]
fn marker_preview_keeps_starts_when_the_banner_budget_is_full() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let region = Region(0, 0);
    let mut file = Writer::create(&tmp.path().join(region.name()))?;
    let names = (0..2048)
        .map(|i| {
            let (x, y, z) = (i % 16, i / 256, (i / 16) % 16);
            nbt!({"id":"minecraft:banner","x":x,"y":y,"z":z,"CustomName":"Base"})
        })
        .collect::<Vec<_>>();
    file.push(
        0,
        1,
        &encode(&fastnbt::to_bytes(&nbt!({"block_entities":names}))?)?,
    )?;
    let extra = nbt!({"structures":{"starts":{"minecraft:igloo":{"id":"igloo"}}},
        "block_entities":[{"id":"minecraft:banner","x":20,"y":5,"z":4,"CustomName":"Extra"}]});
    file.push(1, 1, &encode(&fastnbt::to_bytes(&extra)?)?)?;
    file.finish()?;

    let preview = structures::MarkerPreview::read(tmp.path(), region, true, true);
    let warning = format!("{:#}", preview.warning.unwrap());
    assert!(
        warning.contains("chunk 1, 0") && warning.contains("too many named banners"),
        "{warning}"
    );
    let banners = preview.layers.banners.unwrap();
    assert_eq!(banners.len(), 1);
    assert_eq!(banners[&0].len(), 2048);
    assert_eq!(preview.layers.starts.unwrap()[&1], ["igloo"]);
    assert!(structures::read_markers(tmp.path(), region, true, true).is_err());
    Ok(())
}

#[test]
fn reference_footprints_and_start_points_are_distinct_across_versions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    std::fs::create_dir(&dir)?;
    let region = Region(-1, 0);
    let original = nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,"structures":{
        "starts":{"minecraft:village_desert":{"id":"minecraft:village","Children":[{"BB":[I;1,2,3,4,5,6]}]},
              "minecraft:mineshaft":{"id":"INVALID"},"example:rose":{"id":"example:rose"}},
        "References":{"minecraft:village_desert":[L;4294967295i64],"minecraft:mineshaft":fastnbt::LongArray::new(vec![])}}});
    let neighbor = nbt!({"DataVersion":3465,"structures":{
        "References":{"minecraft:village_desert":[L;4294967295i64],"example:rose":[L;0i64]}}});
    let legacy = nbt!({"DataVersion":2230,"Level":{"Structures":{
        "Starts":{"some_old_key":{"id":"Mineshaft","ChunkX":-3},"Temple":{"id":"INVALID"}},
        "References":{"Mineshaft":[L;4294967293i64]}}}});
    let absent = nbt!({"DataVersion":1343,"Level":{}});
    let mut file = Writer::create(&dir.join(region.name()))?;
    for (i, tag) in [absent, legacy, neighbor, original].into_iter().enumerate() {
        let bytes = fastnbt::to_bytes::<Value>(&tag)?;
        file.push(28 + i, 1234, &encode(&bytes)?)?;
    }
    file.finish()?;
    let markers = structures::read(tmp.path(), region)?;
    assert_eq!(markers.len(), 2);
    assert_eq!(markers[&29], ["mineshaft"]);
    assert_eq!(markers[&31], ["example:rose", "village_desert"]);
    let world = World::open(tmp.path())?;
    for (expr, expected) in [
        ("Structures contains minecraft:village_desert", vec![-2, -1]),
        ("StructureStarts contains village_desert", vec![-1]),
        ("Structures contains mineshaft", vec![-3]),
        (
            r#"Structures !intersects "Mineshaft,example:rose""#,
            vec![-4, -1],
        ),
        (
            r#"StructureStarts !intersects "Mineshaft,example:rose""#,
            vec![-4, -2],
        ),
        (
            "Structures intersects \"Mineshaft,example:rose\"",
            vec![-3, -2],
        ),
        (
            "StructureStarts contains mineshaft AND Structures contains Mineshaft",
            vec![-3],
        ),
        (
            "Structures contains example:rose OR StructureStarts contains example:rose",
            vec![-2, -1],
        ),
        (
            "DataVersion < 3000 AND Structures !contains mineshaft",
            vec![-4],
        ),
        ("xPos = -1 OR Structures contains mineshaft", vec![-3, -1]),
    ] {
        let selected = Query::parse(expr)?.run(&world, None)?;
        let actual: Vec<_> = (-4..0).filter(|x| selected.contains(*x, 0)).collect();
        assert_eq!(actual, expected, "{expr}");
    }
    let negative = Query::parse("Structures !contains mineshaft")?;
    let disjoint = Query::parse(r#"Structures !intersects "mineshaft,example:rose""#)?;
    assert_eq!(disjoint.select(&world, None)?.mask(region).len(), 1022);
    let restricted = negative.select(&world, None)?;
    assert_eq!(
        disjoint.select(&world, Some(&restricted))?,
        Query::parse(r#"!(Structures intersects "mineshaft,example:rose")"#)?
            .select(&world, Some(&restricted))?
    );
    assert_eq!(negative.run(&world, None)?.mask(region).len(), 3);
    assert_eq!(negative.select(&world, None)?.mask(region).len(), 1023);
    let positive = Query::parse("Structures contains mineshaft")?.select(&world, None)?;
    assert_eq!(
        negative.select(&world, Some(&positive))?.mask(region).len(),
        0
    );
    let circle = Query::parse("Circle contains \"-16;16;2\" AND Structures !contains mineshaft")?;
    assert!(circle.select(&world, None)?.contains(-16, 16));
    assert!(!circle.run(&world, None)?.contains(-16, 16));
    Ok(())
}

#[test]
fn repair_only_repoints_out_of_range_references_on_selected_records() -> Result<()> {
    use fastnbt::LongArray;
    use mca_selector::{
        operations::{Changes, Edit, apply},
        region::Reader,
    };
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    let dir = src.join("region");
    std::fs::create_dir_all(&dir)?;
    let r = Region(-1, -1);
    let packed = |x: i32, z: i32| ((z as i64) << 32) | (x as u32 as i64);
    let slot = |x| Region::at(x, -1).1;
    let mut file = Writer::create(&dir.join(r.name()))?;
    let make = |x: i32, fix: bool| {
        let here = packed(x, -1);
        let mut ids = vec![
            packed(x - 8, -9),
            packed(x + 8, 7),
            here,
            packed(x + 9, -1),
            packed(x, -10),
            packed(i32::MAX, i32::MIN),
        ];
        if fix {
            ids[3..].fill(here);
        }
        let refs = nbt!({"Mineshaft": LongArray::new(ids), "empty":LongArray::new(vec![]), "mod:opaque":45i16});
        if x == -2 {
            nbt!({"DataVersion":2230,"Level":{"xPos":x,"zPos":-1,"Structures":{"References":refs}}})
        } else {
            nbt!({"DataVersion":3465,"xPos":x,"zPos":-1,"structures":{"References":refs,
                 "starts":{"keep":{"id":"Mineshaft","ChunkX":99,"ChunkZ":-90}}}})
        }
    };
    for x in -3..0 {
        file.push(slot(x), 345, &encode(&fastnbt::to_bytes(&make(x, false))?)?)?;
    }
    file.finish()?;
    let world = World::open(&src)?;
    let sel = Query::parse("xPos >= -2")?.run(&world, None)?;
    let change = Changes::parse("FixStructureReferences=true", false)?;
    let out = tmp.path().join("out");
    apply(&world, &sel, Edit::Change(&change), &out)?;
    for (dir, changed) in [(&src, false), (&out, true)] {
        let mut reader = Reader::open(&dir.join("region"), r)?;
        for x in -3..0 {
            let i = slot(x);
            let mut data = vec![];
            reader.decode(i, &mut vec![], &mut data)?;
            assert_eq!(
                fastnbt::from_bytes::<Value>(&data)?,
                make(x, changed && x != -3)
            );
            assert_eq!(reader.slots[i].timestamp, 345);
        }
    }
    Ok(())
}

#[test]
fn structure_exclusion_is_a_reviewable_selection_before_trimming() -> Result<()> {
    use std::{fs, process::Command};
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("input");
    let dir = src.join("region");
    fs::create_dir_all(&dir)?;
    let path = dir.join("r.0.0.mca");
    let mut writer = Writer::create(&path)?;
    for i in 0..5 {
        let mut tag = nbt!({"DataVersion":3465,"xPos":i as i32, "zPos":0});
        if i == 0 || i == 3 {
            let x = i as i32 * 16;
            tag = nbt!({"DataVersion":3465,"xPos":i as i32, "zPos":0, "structures":{"starts":{
                "ruin":{"id":"ruin","BB":fastnbt::IntArray::new(vec![x,1,0,x+31,2,15])}
            }}});
        }
        writer.push(i, 77, &encode(&fastnbt::to_bytes(&tag)?)?)?;
    }
    writer.finish()?;
    let original = fs::read(&path)?;
    let cli = |mode: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mca-selector"));
        cmd.args(["-m", mode, "-w"]).arg(&src);
        cmd
    };
    let option = "--exclude-partial-structures";
    let csv = tmp.path().join("review.csv");
    let selection = cli("select")
        .args(["-q", "xPos > 0", option, "-o"])
        .arg(&csv)
        .output()?;
    assert!(
        selection.status.success(),
        "{}",
        String::from_utf8_lossy(&selection.stderr)
    );
    // Exclude the partial ruin at 0,1. Keep the isolated slot and entire second ruin.
    assert_eq!(
        fs::read_to_string(&csv)?.lines().collect::<Vec<_>>(),
        ["0;0;2;0", "0;0;3;0", "0;0;4;0"]
    );
    for (mode, extra) in [
        ("delete", &[][..]),
        ("export", &[]),
        ("change", &["--fields", "Timestamp=0"]),
        ("select", &["--include-structures"]),
        ("select", &["--include-structure-pieces"]),
    ] {
        let refused = tmp.path().join("refused");
        let result = cli(mode)
            .args(extra)
            .args([option, "-s"])
            .arg(&csv)
            .arg("-o")
            .arg(&refused)
            .output()?;
        assert!(!result.status.success() && !refused.exists(), "{mode}");
        assert!(String::from_utf8_lossy(&result.stderr).contains(option));
    }
    let out = tmp.path().join("trimmed");
    let trimmed = cli("delete")
        .arg("-s")
        .arg(&csv)
        .arg("-o")
        .arg(&out)
        .output()?;
    assert!(
        trimmed.status.success(),
        "{}",
        String::from_utf8_lossy(&trimmed.stderr)
    );
    let world = World::open(&out)?;
    let m = world.regions[&Region(0, 0)];
    assert!(m.len() == 2 && m.contains(0) && m.contains(1));
    assert_eq!(original, fs::read(path)?);
    Ok(())
}

#[test]
fn ambiguous_structure_paths_stop_exclusions_before_a_copy_is_written() -> Result<()> {
    use std::{fs, process::Command};
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("world");
    fs::create_dir_all(src.join("region"))?;
    let file = src.join("region/r.0.0.mca");
    let mut writer = Writer::create(&file)?;
    // A last-wins read would erase a live link. Both the filter and the
    // connected-selection scan must report the conflict.
    let mut bytes = fastnbt::to_bytes(&nbt!({"DataVersion":3465,"xPos":0,"zPos":0,
        "structures":{"References":{"mineshaft":[L;1i64],"duplicate":fastnbt::LongArray::new(vec![])}}}))?;
    let at = bytes.windows(9).position(|w| w == b"duplicate").unwrap();
    bytes[at..at + 9].copy_from_slice(b"mineshaft");
    writer.push(0, 42, &encode(&bytes)?)?;
    writer.push(
        1,
        42,
        &encode(&fastnbt::to_bytes(
            &nbt!({"DataVersion":3465,"xPos":1,"zPos":0,
        "structures":{"starts":{"mineshaft":{"id":"mineshaft"}}}}),
        )?)?,
    )?;
    writer.finish()?;
    let original = fs::read(&file)?;
    for (mode, args) in [
        ("delete", &["-q", "Structures !contains mineshaft"][..]),
        ("select", &["-q", "xPos = 0", "--include-structures"]),
        ("select", &["-q", "xPos = 0", "--include-structure-pieces"]),
        (
            "select",
            &["-q", "xPos = 0", "--exclude-partial-structures"],
        ),
    ] {
        let out = tmp.path().join("output");
        let result = Command::new(env!("CARGO_BIN_EXE_mca-selector"))
            .args(["-m", mode, "-w"])
            .arg(&src)
            .args(args)
            .arg("-o")
            .arg(&out)
            .output()?;
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && !out.exists(),
            "{args:?} {error}"
        );
        assert!(
            error.contains("duplicate structure reference key"),
            "{args:?} {error}"
        );
        assert_eq!(original, fs::read(&file)?);
    }
    Ok(())
}
