use anyhow::Result;
use fastnbt::{Value, nbt};
use mca_selector::{
    operations::{Changes, Edit, apply},
    overlay::{Metric, Overlay},
    query::{Query, get},
    region::{Reader, Writer, encode},
    selection::{Region, Selection},
    world::World,
};
use std::{fs, path::Path};

fn create(path: &Path) -> Result<World> {
    for (layer, tag) in [
        (
            "region",
            nbt!({"DataVersion":3465,"xPos":0,"zPos":0,"InhabitedTime":245i64,
            "sections":[{"Y":3i8,"biomes":{"palette":["minecraft:stone","minecraft:plains"]}}],
            "Heightmaps":{"MOTION_BLOCKING":[L;1024i64,1i64]},"old":42}),
        ),
        (
            "entities",
            nbt!({"DataVersion":3465,"Entities":[{"id":"minecraft:pig"}]}),
        ),
        (
            "poi",
            nbt!({"DataVersion":3465,"Sections":{"2":{"Valid":1i8}}}),
        ),
    ] {
        let dir = path.join(layer);
        fs::create_dir_all(&dir)?;
        let mut w = Writer::create(&dir.join("r.0.0.mca"))?;
        w.push(0, 812, &encode(&fastnbt::to_bytes(&tag)?)?)?;
        w.finish()?;
    }
    World::open(path)
}
fn load(path: &Path, layer: &str) -> Result<Value> {
    let mut reader = Reader::open(&path.join(layer), Region(0, 0))?;
    let mut data = vec![];
    reader.decode(0, &mut vec![], &mut data)?;
    Ok(fastnbt::from_bytes(&data)?)
}
fn filter(w: &World, script: &str) -> Result<bool> {
    let q = format!("Custom = \"{}\"", script.replace('"', "\\\""));
    Ok(Query::parse(&q)?.run(w, None)?.contains(0, 0))
}
#[test]
fn script_filters_visit_empty_slots_without_expanding_edits() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let world = create(tmp.path())?;
    let mut limit = Selection::default();
    limit.set(0, 0, true);
    limit.set(27, 19, true);
    let mut hole = Selection::default();
    hole.set(27, 19, true);
    let mut occupied = Selection::default();
    occupied.set(0, 0, true);

    for filter in [
        r#"Biome !contains plains AND Custom = "return true""#,
        r#"Custom = "return region == null""#,
        r#"Custom != "return region != null""#,
        r#"Custom = "return x == 27 && z == 19""#,
        r#"Custom != "return region.getInt(\"old\") == 42""#,
        "Script: data.region() == null",
        "Script: data.location().getX() == 27 && data.location().getZ() == 19",
        "Script: data.location().chunkToBlock().add(8).equals(Point2i(440, 312))",
        "Script: data.location().toPoint3i(-17).chunkToBlock().blockToSection() == Point3i(27, -2, 19)",
        "Script: x == 27 && z == 19",
    ] {
        let q = Query::parse(filter)?;
        assert_eq!(q.select(&world, Some(&limit))?, hole, "{filter}");
        assert_eq!(
            q.run(&world, Some(&limit))?,
            Selection::default(),
            "{filter}"
        );
    }
    for filter in [
        r#"Custom = "return region.getInt(\"old\") == 42""#,
        r#"Script: region.getInt("old") == 42"#,
    ] {
        let q = Query::parse(filter)?;
        assert_eq!(q.select(&world, Some(&limit))?, occupied, "{filter}");
    }
    for filter in [r#"Custom = "return true""#, "Script: true"] {
        let all = Query::parse(filter)?;
        assert_eq!(all.select(&world, Some(&limit))?, limit);
        assert_eq!(all.run(&world, None)?, occupied);
        let stopped = mca_selector::query::Progress::default();
        stopped.cancel();
        assert!(
            all.select_with_cache(&world, Some(&hole), &stopped)
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn script_filters_can_read_sidecars_without_terrain() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    create(tmp.path())?;
    for (layer, tag, positions) in [
        (
            "entities",
            nbt!({"Entities":[{"id":"minecraft:pig"}]}),
            [0, 33],
        ),
        ("poi", nbt!({"marker":34}), [1, 33]),
    ] {
        let mut file = Writer::create(&tmp.path().join(layer).join("r.-1.-1.mca"))?;
        for slot in positions {
            file.push(slot, 1, &encode(&fastnbt::to_bytes(&tag)?)?)?;
        }
        file.finish()?;
    }
    let world = World::open(tmp.path())?;
    let mut within = Selection::default();
    for x in [-32, -31] {
        for z in [-32, -31] {
            within.set(x, z, true);
        }
    }
    for (filter, pos) in [
        (
            r#"Custom = "return entities != null && poi == null""#,
            (-32, -32),
        ),
        (
            r#"Custom = "return entities == null && poi.getInt(\"marker\") == 34""#,
            (-31, -32),
        ),
        (r#"Custom = "return x == -32 && z == -31""#, (-32, -31)),
        ("Script: entities != null && poi == null", (-32, -32)),
        (
            r#"Script: entities == null && poi.getInt("marker") == 34"#,
            (-31, -32),
        ),
        ("Script: data.location().asChunkIndex() == 32", (-32, -31)),
        (
            "Script: region == null && entities != null && poi != null",
            (-31, -31),
        ),
        (
            r#"#Entities = 1 AND Custom = "return poi != null && entities.getList(\"Entities\").size() == 1""#,
            (-31, -31),
        ),
        (
            r#"Compression = ZLIB AND Custom = "return region == null && entities != null && poi != null""#,
            (-31, -31),
        ),
    ] {
        let q = Query::parse(filter)?;
        let mut expected = Selection::default();
        expected.set(pos.0, pos.1, true);
        assert_eq!(q.select(&world, Some(&within))?, expected, "{filter}");
        assert_eq!(q.run(&world, Some(&within))?, Selection::default());
    }
    let positions = Query::parse(
        r#"Script:
        boolean matchesRegion(int x, int z) { return x == -1 && z == -1; }
        boolean filter(ChunkData data) {
            return data.location().asLong() == -4294967297 &&
                data.location().asChunkIndex() == 1022 &&
                data.location().asRelativeChunk().getX() == 30 &&
                data.location().asRelativeChunk().getZ() == 31 &&
                data.location().chunkToRegion().getX() == -1 &&
                data.location().chunkToRegion().regionToChunk().getZ() == -32 &&
                data.location().chunkToBlock().getX() == -32 &&
                data.location().chunkToBlock().blockToChunk().getZ() == -1 &&
                data.location().chunkToBlock().blockToRegion().regionToBlock().getX() == -512;
        }"#,
    )?;
    let mut expected = Selection::default();
    expected.set(-2, -1, true);
    assert_eq!(positions.select(&world, None)?, expected);
    expected.inverted = true;
    assert_eq!(
        positions.select(&world, Some(&expected))?,
        Selection::default()
    );
    Ok(())
}

#[test]
fn failed_sidecar_reads_cannot_turn_into_negative_script_matches() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    create(tmp.path())?;
    let mut file = Writer::create(&tmp.path().join("poi/r.-1.0.mca"))?;
    file.push(31, 1, &encode(b"broken poi record")?)?;
    file.finish()?;
    let world = World::open(tmp.path())?;
    let mut scope = Selection::default();
    scope.set(-1, 0, true);
    let guard = Query::parse(r#"Biome contains plains AND Custom = "return poi == null""#)?;
    assert_eq!(guard.select(&world, Some(&scope))?, Selection::default());
    let q = Query::parse(r#"Custom != "return poi == null""#)?;
    let error = q.select(&world, Some(&scope)).unwrap_err();
    assert!(format!("{error:#}").contains("chunk -1,0"), "{error:#}");
    let guarded = "Script: boolean matchesRegion(int x, int z) { return x == 0; }
        boolean filter(ChunkData data) { return data.poi() == null; }";
    let skipped = Query::parse(guarded)?.select(&world, Some(&scope))?;
    assert_eq!(skipped, Selection::default());
    let allowed = Query::parse(&guarded.replace("x == 0", "x == -1"))?;
    let error = allowed.select(&world, Some(&scope)).unwrap_err();
    assert!(format!("{error:#}").contains("chunk -1,0"), "{error:#}");
    Ok(())
}

#[test]
fn explicit_float_and_double_writes_keep_the_requested_zero_sign() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut source = create(&temp.path().join("input"))?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    for (round, literal, negative) in [(0, "0.0", false), (1, "-0.0", true), (2, "0.0", false)] {
        let out = temp.path().join(format!("edit-{round}"));
        let changes = Changes::parse(
            &format!(
                r#"Script: region.putFloat("f", {literal}); region.putDouble("d", {literal})"#
            ),
            false,
        )?;
        apply(&source, &all, Edit::Change(&changes), &out)?;
        let value = load(&out, "region")?;
        assert!(
            matches!(get(&value, "f"), Some(Value::Float(x)) if *x == 0.0 && x.is_sign_negative() == negative)
        );
        assert!(
            matches!(get(&value, "d"), Some(Value::Double(x)) if *x == 0.0 && x.is_sign_negative() == negative)
        );
        source = World::open(&out)?;
    }
    Ok(())
}

#[test]
fn getters_and_custom_overlay_cover_three_layers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"))?;
    for text in [
        r#"return region.getInt("DataVersion") == 3465"#,
        r#"region.getLong("InhabitedTime") + x + z == 245"#,
        r#"return region.getList("sections").get(0).getCompound("biomes").getList("palette").size() == 2;"#,
        r#"entities.getList("Entities").getCompound(0).getString("id") == "minecraft:pig""#,
        r#"poi.getCompound("Sections").getCompound("2").getBoolean("Valid")"#,
        r#"region.getCompound("Heightmaps").getLongArray("MOTION_BLOCKING").getLong(1) == 1"#,
        r#"boolean filter(ChunkData data) { return data.region()?.getData()?.getInt("DataVersion") > 1234; }"#,
        r#"let total=0; for i in 0..4 {total+=i;} total==6"#,
    ] {
        assert!(filter(&w, text)?, "{text}");
    }
    assert!(!filter(&w, r#"region.containsKey("Level")"#)?);
    let custom=Overlay::preset(Metric::Script).with_data(r#"int get(ChunkData data) {return data.entities().getData().getList("Entities").size() + poi.size() + region.getLong("InhabitedTime");}"#)?;
    assert_eq!(custom.read(&w.root, Region(0, 0))?[0], 248);
    Ok(())
}

// Read the list directly to force the general decoder for comparison.
const FULL_READ: &str = r#"let check = region.getList("sections").size(); "#;

#[test]
fn direct_scalar_scripts_agree_with_full_tree_reads() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"))?;
    for expression in [
        r#"data.region().getData().getLong("InhabitedTime") == 245"#,
        r#"region.getByte("DataVersion") == -119 && entities.getInt("DataVersion") == poi.getInt("DataVersion")"#,
        r#"region.getLongOrDefault("sections", 7) == region.getIntOrDefault("missing", 7)"#,
        r#"region.getInt("old") + x + z < 42"#,
        r#"region.getInt("old") > 0 || region.getLong("bad") < 5"#,
    ] {
        let full = format!("{FULL_READ}{expression}");
        assert_eq!(filter(&w, expression)?, filter(&w, &full)?, "{expression}");
    }
    for key in ["missing", "sections", "Heightmaps"] {
        let expr = format!(r#"region.getLong("{key}") == 0"#);
        for script in [&expr, &format!("{FULL_READ}{expr}")] {
            let error = format!("{:#}", filter(&w, script).unwrap_err());
            assert!(
                error.contains(&format!("Missing or incompatible scalar tag {key}")),
                "{error}"
            );
        }
    }
    let expr = r#"region.getLong("InhabitedTime") + entities.getInt("DataVersion") - poi.getInt("DataVersion")"#;
    for script in [expr, &format!("{FULL_READ}{expr}")] {
        let overlay = Overlay::preset(Metric::Script).with_data(script)?;
        assert_eq!(overlay.read(&w.root, Region(0, 0))?[0], 245);
    }
    // A second predicate must still see the original nested tags.
    let query = Query::parse(
        r#"Custom = "region.getInt(\"old\") == 42" AND Custom = "region.getList(\"sections\").size() == 1""#,
    )?;
    assert!(query.run(&w, None)?.contains(0, 0));
    Ok(())
}

#[test]
fn nested_getters_match_full_reads_across_layers_and_missing_keys() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let world = create(tmp.path())?;
    for expr in [
        r#"def root = data.region().getData(); def level = root.getCompoundTag("Level");
            return level == null && root.getLong("InhabitedTime") == 245;"#,
        r#"let h = region.getCompoundTag("Heightmaps"); h != null && h.getLongOrDefault("MOTION_BLOCKING", -1) == -1"#,
        r#"let r = region.getCompoundOrDefault("Level", region); r.getInt("old") == 42"#,
        r#"region.getCompoundTag("sections") == null && region.getCompoundTag("old") == null"#,
        r#"var p = poi.getCompound("Sections"); p.getCompound("2").getBoolean("Valid") && entities.getCompoundTag("Entities") == null"#,
    ] {
        let full = format!("{FULL_READ}{expr}");
        assert!(filter(&world, &full)?, "{full}");
        assert!(filter(&world, expr)?, "{expr}");
    }
    for key in ["Level", "sections", "old"] {
        for prefix in ["", FULL_READ] {
            let expr = format!(r#"{prefix}region.getCompound("{key}").getInt("x") == 0"#);
            let error = format!("{:#}", filter(&world, &expr).unwrap_err());
            assert!(
                error.contains(&format!("Missing or incompatible container tag {key}")),
                "{error}"
            );
        }
    }
    for prefix in ["", FULL_READ] {
        let expr = format!(
            r#"{prefix}poi.getCompound("Sections").getCompound("2").getInt("Valid") + region.getInt("old")"#
        );
        let overlay = Overlay::preset(Metric::Script).with_data(&expr)?;
        assert_eq!(overlay.read(&world.root, Region(0, 0))?[0], 43);
    }
    Ok(())
}

#[test]
fn compound_key_filters_and_overlays_keep_types_counts_and_sidecars() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let world = create(tmp.path())?;
    for expr in [
        r#"region.size() == 7 && !region.isEmpty() && region.containsKey("sections")"#,
        r#"region.contains("Heightmaps", Tag.Type.COMPOUND) && region.contains("sections", 9)"#,
        r#"region.containsNumber("old") && !region.containsNumber("sections") && !region.containsKey("missing")"#,
        r#"def v = region.getLongTag("InhabitedTime"); v.getType() == Tag.Type.LONG && v.asInt() == 245"#,
        r#"let h = region.getCompound("Heightmaps"); h.size() == 1 && h.contains("MOTION_BLOCKING", Tag.Type.LONG_ARRAY)"#,
        r#"entities.contains("Entities", Tag.Type.LIST) && poi.getCompound("Sections").containsKey("2")"#,
        r#"region.containsKey("sections") && region.getList("sections").getCompound(0).getByte("Y") == 3"#,
        r#"region.getCompound("Heightmaps").getLongArray("MOTION_BLOCKING")[1] == 1"#,
    ] {
        assert!(filter(&world, expr)?, "{expr}");
        let full = format!("{FULL_READ}{expr}");
        assert!(filter(&world, &full)?, "{full}");
    }
    let overlay = Overlay::preset(Metric::Script).with_data(
        r#"let h = region.getCompound("Heightmaps");
           if h.contains("MOTION_BLOCKING", Tag.Type.LONG_ARRAY) {
               region.size() + h.size() + entities.size() + poi.size()
           } else { 0 }"#,
    )?;
    assert_eq!(overlay.read(&world.root, Region(0, 0))?[0], 12);
    Ok(())
}

#[test]
fn coordinate_scripts_keep_sidecars_and_occupied_chunk_errors() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(tmp.path())?;
    let mixed = Query::parse(
        r#"Custom = "data.location().getX() == 0" AND Custom = "region.getList(\"sections\").size() == 1""#,
    )?;
    assert!(mixed.run(&w, None)?.contains(0, 0));
    assert!(filter(
        &w,
        r#"entities.getList("Entities").getCompound(0).getString("id") == "minecraft:pig""#
    )?);
    let overlay = Overlay::preset(Metric::Script)
        .with_data(r#"entities.getList("Entities").size() + poi.getCompound("Sections").size()"#)?;
    assert_eq!(overlay.read(&w.root, Region(0, 0))?[0], 2);
    let invalid = Overlay::preset(Metric::Script).with_data("1 / data.location().getX()")?;
    assert!(invalid.read(&w.root, Region(0, 0)).is_err());
    Ok(())
}

#[test]
fn coordinate_scripts_reject_corrupt_nested_terrain() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir(&dir)?;
    let path = dir.join("r.0.0.mca");
    let mut raw = fastnbt::to_bytes(&nbt!({"sections":[{"nested":"BAD"}]}))?;
    let idx = raw.windows(3).position(|v| v == b"BAD").unwrap();
    raw[idx] = 0xff;
    let mut writer = Writer::create(&path)?;
    writer.push(0, 812, &encode(&raw)?)?;
    writer.finish()?;
    let original = fs::read(&path)?;
    let w = World::open(tmp.path())?;
    for expr in [
        "data.location().getX() == 0",
        r#"region.containsKey("sections")"#,
        r#"region.contains("sections", Tag.Type.LIST)"#,
        "region.size() == 1",
    ] {
        let query = Query::parse(&format!("Script: {expr}"))?;
        assert!(query.run(&w, None).is_err(), "{expr}");
    }
    let overlay = Overlay::preset(Metric::Script).with_data("data.location().getX()")?;
    assert!(overlay.read(&w.root, Region(0, 0)).is_err());
    assert_eq!(fs::read(&path)?, original);
    Ok(())
}

#[test]
fn script_selection_is_explicit_even_when_it_covers_every_chunk() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let source = create(&tmp.path().join("source"))?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    for text in ["Script: data.selected()", r#"Custom = "data.selected()""#] {
        let query = Query::parse(text)?;
        assert_eq!(query.select(&source, None)?, Selection::default());
        let selected = query.select(&source, Some(&all))?;
        assert!(selected.contains(0, 0) && selected.contains(8, 7));
        assert!(!selected.contains(32, 0));
    }
    for (i, fields) in [
        r#"Script: region.putBoolean("restricted", data.selected())"#,
        r#"Custom="region.putBoolean(\"restricted\", data.selected())""#,
    ]
    .into_iter()
    .enumerate()
    {
        for selected in [false, true] {
            let out = tmp.path().join(format!("output-{i}-{selected}"));
            let changes = Changes::parse(fields, false)?.with_script_selection(selected);
            apply(&source, &all, Edit::Change(&changes), &out)?;
            let tag = load(&out, "region")?;
            assert_eq!(
                get(&tag, "restricted"),
                Some(&Value::Byte(i8::from(selected)))
            );
        }
    }
    assert_eq!(get(&load(&source.root, "region")?, "restricted"), None);
    Ok(())
}

#[test]
fn script_changes_are_typed_isolated_and_verified() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"))?;
    let out = tmp.path().join("out");
    let mut selection = Selection::default();
    selection.set(0, 0, true);
    let change = Changes::parse(
        r#"Custom="region.putLong(\"InhabitedTime\", 19); region.putInt(\"count\", region.getLong(\"InhabitedTime\") + 2); region.remove(\"old\");",CustomEntities="entities.getList(\"Entities\").get(0).putString(\"id\", \"minecraft:cow\")",CustomPOI="poi.getCompound(\"Sections\").getCompound(\"2\").putBoolean(\"Valid\", false)""#,
        false,
    )?;
    apply(&w, &selection, Edit::Change(&change), &out)?;
    let value = load(&out, "region")?;
    assert_eq!(get(&value, "InhabitedTime"), Some(&Value::Long(19)));
    assert_eq!(get(&value, "count"), Some(&Value::Int(21)));
    assert_eq!(get(&value, "old"), None);
    let after = World::open(&out)?;
    assert!(filter(
        &after,
        r#"entities.getList("Entities").getCompound(0).getString("id") == "minecraft:cow""#
    )?);
    assert!(!filter(
        &after,
        r#"poi.getCompound("Sections").getCompound("2").getBoolean("Valid")"#
    )?);
    assert_eq!(get(&load(&w.root, "region")?, "old"), Some(&Value::Int(42)));
    Ok(())
}

#[test]
fn native_point_operations_match_signed_java_coordinates() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let world = create(tmp.path())?;
    let q = Query::parse(
        r#"Script:
        import net.querz.mcaselector.util.point.Point2i;
        import net.querz.mcaselector.io.mca.ChunkData;
        boolean matchesRegion(int x, int z) {
            return new Point2i(x, z).equals(new Point2i());
        }
        boolean filter(ChunkData data) {
            Point2i a = data.location().sub(9, 17);
            def b = new Point2i(2, -3);
            return a.div(b) == new Point2i(-4, 5)
                && a.mod(4, -3) == new Point2i(-1, -2)
                && a.shiftRight(33).equals(new Point2i(-5, -9))
                && a.shiftLeft(-31) == a.mul(2)
                && a.and(31) == a.asRelativeChunk()
                && a.abs().x == 9 && a.clone().z == -17
                && a.add(b).sub(b) == a && a != b
                && a.hashCode() == 665 && a.toString() == "<-9, -17>"
                && data.location() == new Point2i();
        }"#,
    )?;
    assert!(q.run(&world, None)?.contains(0, 0));
    for expression in [
        "Point2i(2147483647, -2147483648).add(1, -1) == Point2i(-2147483648, 2147483647)",
        "Point2i(-2147483648, 9).div(-1) == Point2i(-2147483648, -9)",
        "Point2i(-2147483648, -5).abs().x == -2147483648",
        "Point2i(-2147483648, -5).mod(-1) == Point2i()",
    ] {
        assert!(filter(&world, expression)?, "{expression}");
    }
    Ok(())
}

#[test]
fn native_point_section_conversions_keep_chunk_height_and_floor_negative_blocks() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(tmp.path())?;
    let q = Query::parse(
        r#"Script:
        import net.querz.mcaselector.util.point.Point3i;
        import net.querz.mcaselector.io.mca.ChunkData;
        boolean filter(ChunkData data) {
            Point3i p = data.location().toPoint3i(-17).sub(33, 0, 1);
            def section = p.blockToSection();
            return section == new Point3i(-3, -2, -1)
                && section.sectionToBlock() == new Point3i(-48, -32, -16)
                && p.blockToRegion() == new Point3i(-1, -17, -1)
                && p.blockToChunk().getY() == -17
                && p.chunkToRegion().regionToChunk() == new Point3i(-64, -17, -32)
                && p.regionToBlock().blockToRegion() == p
                && p.chunkToBlock().blockToChunk().equals(p)
                && p.toPoint2i().toPoint3i().y == 0
                && p.toPoint2i().toPoint3i(p.y) == p
                && p != new Point3i() && p.clone().toString() == "<-33, -17, -1>"
                && p.hashCode() == -2450;
        }"#,
    )?;
    assert!(q.run(&w, None)?.contains(0, 0));
    Ok(())
}

#[test]
fn native_point_arithmetic_preserves_integer_and_float_overloads() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let world = create(tmp.path())?;
    for expression in [
        "Point3i(-7, 11, 0).mul(3).add(2).sub(2).div(3) == Point3i(-7, 11, 0)",
        "Point3i(-5, 6, -7).mod(Point3i(2, 5, -3)) == Point3i(-1, 1, -1)",
        "Point3i(1, -2, 3).mul(3, 4, 5).abs().and(7) == Point3i(3, 0, 7)",
        "Point3i(1, -2, 3).shiftLeft(-31).shiftRight(33) == Point3i(1, -2, 3)",
        "Point3i(2147483647, -2147483648, 1).add(1, -1, 0) == Point3i(-2147483648, 2147483647, 1)",
        "Point2i(-9, 17).div(2.5) == Point2i(-3, 6)",
        "Point2i(-9, 17).mod(3.5f, 4) == Point2i(-2, 1)",
        "Point3i(-9, 17, 4).div(2.5f, -2, 3.5) == Point3i(-3, -8, 1)",
        "Point3i(-9, 17, 4).mod(2.5) == Point3i(-1, 2, 1)",
        "Point3i(16777217, -17, 3).div(1, 2, 1) == Point3i(16777217, -8, 3)",
        "Point3i(16777217, -17, 3).div(1, 2f, 1) == Point3i(16777216, -8, 3)",
        // Rounding the first coordinate to float reaches 2^31. Java narrows
        // that result to MAX_VALUE even though its divisor is the integer 1.
        "Point3i(2147483632, -17, 3).div(1, 2.5f, -3) == Point3i(2147483647, -6, -1)",
        "Point3i(1, -1, 0).div(0.0) == Point3i(2147483647, -2147483648, 0)",
        "Point3i(1, -1, 0).mod(0.0) == Point3i()",
        "Point2i(15, -15).div(25e-1F) == Point2i(6, -6)",
        "Point2i(0x1f, -31).div(1F) == Point2i(31, -31)",
        r#"let test2f = "2f"; test2f.len() == 2 /* 1e300F */"#,
    ] {
        assert!(filter(&world, expression)?, "{expression}");
    }
    Ok(())
}

#[test]
fn point_errors_abort_staged_edits_without_touching_the_source() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let w = create(&src)?;
    let path = src.join("region/r.0.0.mca");
    let original = fs::read(&path)?;
    let out = tmp.path().join("copy");
    let mut selected = Selection::default();
    selected.set(0, 0, true);
    for (expr, message) in [
        ("data.location().div(2, 0)", "division by zero"),
        ("data.location().mod(Point2i(0, 1))", "remainder by zero"),
        ("Point2i(2147483648, 0)", "outside signed 32-bit range"),
        (
            "data.location().toPoint3i().div(1, 0, 2)",
            "division by zero",
        ),
        ("Point3i(1, 2, 3).mod(1, 2, 0)", "remainder by zero"),
        (
            "data.location().toPoint3i(2147483648)",
            "outside signed 32-bit range",
        ),
        (
            "Point3i(1, 2, 3).div(2.5, true, 3)",
            "numeric point divisor",
        ),
    ] {
        let changes = Changes::parse(
            &format!(r#"Script: region.remove("old"); region.putInt("answer", {expr}.getX());"#),
            false,
        )?;
        let err = apply(&w, &selected, Edit::Change(&changes), &out).unwrap_err();
        assert!(format!("{err:#}").contains(message), "{err:#}");
        assert!(!out.exists());
        assert_eq!(fs::read(&path)?, original);
    }
    Ok(())
}

#[test]
fn invalid_and_excessive_scripts_abort_cleanly() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"))?;
    for text in [
        r#"region.putInt("xPos",2); true"#,
        "loop {}",
        "42",
        "unknown(1)",
        r#"import "file" as thing;"#,
    ] {
        assert!(filter(&w, text).is_err(), "{text}");
    }
    let out = tmp.path().join("failed");
    let selection = Selection {
        inverted: true,
        ..Default::default()
    };
    let change = Changes::parse(
        r#"Custom="region.putInt(\"new\",1); region.putByte(\"out\",256);""#,
        false,
    )?;
    assert!(apply(&w, &selection, Edit::Change(&change), &out).is_err());
    assert!(!out.exists());
    assert_eq!(get(&load(&w.root, "region")?, "new"), None);
    Ok(())
}

#[test]
fn script_files_preserve_precision_and_reject_invalid_inputs() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"))?;
    let path = tmp.path().join("pick.groovy");
    let read = || mca_selector::script::read_file(&path);
    for bytes in [vec![], vec![0xff], vec![0], vec![b'a'; 65537]] {
        fs::write(&path, bytes)?;
        assert!(read().is_err());
    }
    let template = r#"
        import net.querz.mcaselector.io.mca.ChunkData;
        import net.querz.nbt.*;
        void before() {}
        boolean filter(ChunkData data) {
            return data.region().getData().getInt("DataVersion")==3465;
        }
        void after() { }
    "#;
    fs::write(&path, format!("\u{feff}{template}"))?;
    let text = format!("Script: {}", read()?);
    assert!(Query::parse(&text)?.select(&w, None)?.contains(0, 0));
    let newline_imports = text.replace(";\n", "\r\n");
    assert!(
        Query::parse(&newline_imports)?
            .select(&w, None)?
            .contains(0, 0)
    );
    assert!(Query::parse(&newline_imports.replace("net.querz.nbt.*", "java.io.File")).is_err());
    assert!(Query::parse(&text.replace("before() {}", "before() {doSomething();}")).is_err());
    assert!(Query::parse(&text.replace("after() { }", "after() {doSomething();}")).is_err());
    assert_eq!(Metric::Script.read(&w.root, Region(0, 0))?[0], 1);
    let selected = Selection {
        inverted: true,
        ..Default::default()
    };
    let output = tmp.path().join("new");
    for command in [
        r#"Script: region.putInt("xPos",5)"#,
        r#"Script: region.remove("zPos")"#,
        r#"CustomEntities="entities.remove(\"Position\")""#,
    ] {
        let c = Changes::parse(command, false)?;
        assert!(apply(&w, &selected, Edit::Change(&c), &output).is_err());
        assert!(!output.exists());
    }
    let c = Changes::parse(r#"Script: region.putDouble("fraction", 1.125)"#, false)?;
    apply(&w, &selected, Edit::Change(&c), &output)?;
    assert!(filter(
        &World::open(&output)?,
        r#"region.get("fraction").getValue()==1.125"#
    )?);
    Ok(())
}

#[test]
fn region_predicate_skips_decoding_and_preserves_excluded_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    create(&src)?;
    // A real region header and compressed payload, but no decodable NBT.
    // Reading the skipped chunk would fail the entire operation.
    let name = "region/r.-2.3.mca";
    let mut writer = Writer::create(&src.join(name))?;
    writer.push(11, 9, &encode(b"not NBT")?)?;
    writer.finish()?;
    let w = World::open(&src)?;
    let predicate = r#"
        void before() { /* optional */ }
        boolean matchesRegion(int x, int z) {
            if x == -2 && z == 3 { return false; }
            return true;
        }
        void after() { }
    "#;
    let filter = r#"Script:
        // Braces and declarations inside strings and comments are data.
        boolean filter(ChunkData data) {
            let text = "void after() { // }";
            /* } */ return data.region().getData().getLong("InhabitedTime") == 245;
        }
    "#;
    assert!(Query::parse(filter)?.select(&w, None).is_err());
    let mask = Query::parse(&format!("{filter}{predicate}"))?.select(&w, None)?;
    assert!(mask.contains(0, 0));
    assert_eq!(w.count_selected(&mask), 1);

    let change = Changes::parse(
        &format!(
            r#"Script: {predicate}
        void apply(ChunkData data) {{
            data.region().getData().putLong("InhabitedTime", 8);
        }}"#
        ),
        false,
    )?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let out = tmp.path().join("out");
    apply(&w, &all, Edit::Change(&change), &out)?;
    assert_eq!(
        get(&load(&out, "region")?, "InhabitedTime"),
        Some(&Value::Long(8))
    );
    assert_eq!(
        get(&load(&src, "region")?, "InhabitedTime"),
        Some(&Value::Long(245))
    );
    for relative in [name, "entities/r.0.0.mca", "poi/r.0.0.mca"] {
        assert_eq!(fs::read(src.join(relative))?, fs::read(out.join(relative))?);
    }
    Ok(())
}

#[test]
fn invalid_region_callbacks_fail_without_publishing_a_copy() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("source"))?;
    let hook = "boolean matchesRegion(int x, int z) { return true; }";
    let start = "boolean filter(ChunkData data) { return true; }";
    for tail in [
        format!("{hook}{hook}"),
        "void after() { run(); }".to_owned(),
        "void before() {} void before() {}".to_owned(),
        "boolean matchesRegion(int x, int z) { /* empty */ }".to_owned(),
        "boolean matchesRegion(int x, int z) { return true;".to_owned(),
        "void apply(ChunkData data) { true }".to_owned(),
        "other();".to_owned(),
    ] {
        assert!(
            Query::parse(&format!("Script: {start} {tail}")).is_err(),
            "{tail}"
        );
    }
    assert!(Query::parse(&format!(r#"Custom = "{start}{hook}" OR xPos = 0"#)).is_err());
    assert!(Changes::parse(&format!("Script: {start}"), false).is_err());
    for body in ["return 1;", "loop {}", "return region.size() > 0;"] {
        let invalid = format!("boolean matchesRegion(int x, int z) {{ {body} }}");
        let query = Query::parse(&format!("Script: {start} {invalid}"))?;
        assert!(query.select(&w, None).is_err());
        let change = Changes::parse(
            &format!(r#"Script: void apply(ChunkData data) {{ region.remove("old"); }} {invalid}"#),
            false,
        )?;
        let out = tmp.path().join("out");
        let all = Selection {
            inverted: true,
            ..Default::default()
        };
        assert!(apply(&w, &all, Edit::Change(&change), &out).is_err());
        assert!(!out.exists());
    }
    Ok(())
}

#[test]
fn inline_change_reads_prior_fields_and_precedes_later_fields() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"))?;
    let mut selected = Selection::default();
    selected.set(0, 0, true);
    let out = tmp.path().join("mixed");
    let fields = r#"Timestamp=523,InhabitedTime=79,CustomEntities="entities.putInt(\"step\", 8)",Custom="region.putLong(\"InhabitedTime\", region.getLong(\"InhabitedTime\") + entities.getInt(\"step\"));entities.putLong(\"ticks\",region.getLong(\"InhabitedTime\"));poi.putLong(\"ticks\",entities.getLong(\"ticks\") + 1)",CustomPOI="poi.putLong(\"saved\",poi.getLong(\"ticks\") + 2)",InhabitedTime=102,Compression=GZIP"#;
    let changes = Changes::parse(fields, false)?;
    apply(&w, &selected, Edit::Change(&changes), &out)?;
    for (name, key, value) in [
        ("region", "InhabitedTime", 102),
        ("entities", "ticks", 87),
        ("poi", "ticks", 88),
        ("poi", "saved", 90),
    ] {
        assert_eq!(get(&load(&out, name)?, key), Some(&Value::Long(value)));
        let mut reader = Reader::open(&out.join(name), Region(0, 0))?;
        assert_eq!(reader.slots[0].timestamp, 523);
        assert_eq!(reader.raw(0, &mut Vec::new())?, 1);
    }
    assert_eq!(
        get(&load(&w.root, "region")?, "InhabitedTime"),
        Some(&Value::Long(245))
    );
    assert_eq!(get(&load(&w.root, "entities")?, "step"), None);

    for invalid in [
        "Custom=1,Custom=2",
        "CustomEntities=1,Custom=2,CustomEntities=3",
        "ReplaceBlocks=stone=air,Custom=1,ReplaceBlocks=air=glass",
        "DataVersion=3465,Custom=1,ForceBlend=true",
        "ForceBlend=true,Custom=1,DataVersion=3465",
    ] {
        assert!(Changes::parse(invalid, false).is_err(), "{invalid}");
    }
    assert!(Changes::parse("ForceBlend=true,Custom=1", false)?.forces_blending());
    Ok(())
}

#[test]
fn blend_warning_matches_the_version_seen_by_inline_scripts_and_saved_to_disk() -> Result<()> {
    use mca_selector::changes::fields::{Row, blend_notice};
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("input");
    fs::create_dir_all(src.join("region"))?;
    let path = src.join("region/r.0.0.mca");
    let mut writer = Writer::create(&path)?;
    let root = nbt!({"DataVersion":4317,"xPos":0,"zPos":0,"sections":[],"keep":123i64});
    writer.push(0, 812, &encode(&fastnbt::to_bytes(&root)?)?)?;
    writer.finish()?;
    let original = fs::read(&path)?;
    let world = World::open(&src)?;
    let mut selected = Selection::default();
    selected.set(0, 0, true);
    let script = r#"Custom="region.putInt(\"seen\",region.getInt(\"DataVersion\"))""#;
    for (before, after, seen, saved) in [
        ("1", "0", 4189, 4189),
        ("0", "1", 4317, 4189),
        ("1,ForceBlend=0", "0", 4317, 4317),
    ] {
        let command = format!("ForceBlend={before},{script},ForceBlend={after}");
        let changes = Changes::parse(&command, false)?;
        let out = tmp.path().join(format!("copy-{seen}-{saved}"));
        apply(&world, &selected, Edit::Change(&changes), &out)?;
        let written = load(&out, "region")?;
        assert_eq!(
            written,
            nbt!({"DataVersion":saved,"xPos":0,"zPos":0,"sections":[],"keep":123i64,"seen":seen})
        );
        assert_eq!(blend_notice(&command), saved != 4317);
        assert_eq!(Row::blend_notice(&Row::parse(&command)?), saved != 4317);
        assert_eq!(fs::read(&path)?, original);
    }
    Ok(())
}

#[test]
fn inline_failure_discards_prior_edits_and_all_three_staged_layers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"))?;
    let mut selected = Selection::default();
    selected.set(0, 0, true);
    for bad in [
        r#"Custom="region.remove(\"old\");entities.putInt(\"foo\",1);poi.putByte(\"bad\",256)""#,
        r#"Custom="poi.putInt(\"foo\",1);entities.remove(\"Position\")""#,
        r#"Custom="entities.putInt(\"foo\",1);poi.putInt(\"foo\",2)",CustomPOI="poi.putByte(\"bad\",256)""#,
    ] {
        let change = Changes::parse(&format!("InhabitedTime=19,{bad}"), false)?;
        let out = tmp.path().join("output");
        let result = apply(&w, &selected, Edit::Change(&change), &out);
        let error = format!("{:#}", result.unwrap_err());
        assert!(error.contains("chunk 0, 0"), "{error}");
        assert!(!out.exists());
        assert_eq!(fs::read_dir(tmp.path())?.count(), 1);
        assert_eq!(get(&load(&w.root, "region")?, "old"), Some(&Value::Int(42)));
        assert_eq!(get(&load(&w.root, "entities")?, "foo"), None);
        assert_eq!(get(&load(&w.root, "poi")?, "foo"), None);
    }
    Ok(())
}

#[test]
fn layer_names_in_strings_and_comments_do_not_open_unrelated_chunks() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    create(&src)?;
    // Valid headers with unreadable NBT. Neither sidecar is a script input.
    for layer in ["entities", "poi"] {
        let file = src.join(layer).join("r.0.0.mca");
        fs::remove_file(&file)?;
        let mut w = Writer::create(&file)?;
        w.push(0, 123, &encode(b"not NBT")?)?;
        w.finish()?;
    }
    let world = World::open(&src)?;
    let mut selected = Selection::default();
    selected.set(0, 0, true);
    let expr = r#"region.getIntOrDefault("block_entities",7) /* poi */"#;
    assert!(filter(&world, &format!("{expr} == 7"))?);
    let overlay = Overlay::preset(Metric::Script).with_data(expr)?;
    assert_eq!(overlay.read(&world.root, Region(0, 0))?[0], 7);

    let body = r#"/* entities and poi */ let points=7; region.putInt("block_entities",points)"#;
    for (label, fields) in [
        (
            "inline",
            format!(r#"Custom="{}""#, body.replace('"', "\\\"")),
        ),
        ("standalone", format!("Script: {body}")),
    ] {
        let change = Changes::parse(&fields, false)?;
        let out = tmp.path().join(label);
        apply(&world, &selected, Edit::Change(&change), &out)?;
        assert_eq!(
            get(&load(&out, "region")?, "block_entities"),
            Some(&Value::Int(7))
        );
        for file in ["entities/r.0.0.mca", "poi/r.0.0.mca"] {
            assert_eq!(fs::read(src.join(file))?, fs::read(out.join(file))?);
        }
    }
    // A real reference must fail on invalid NBT. Never substitute a null layer.
    for field in [
        r#"Custom="entities.remove(\"bad\")""#,
        "Script: data.poi().getData().size()",
    ] {
        let change = Changes::parse(field, false)?;
        let out = tmp.path().join("invalid");
        assert!(apply(&world, &selected, Edit::Change(&change), &out).is_err());
        assert!(!out.exists());
    }
    Ok(())
}

#[test]
fn standalone_edit_sees_previous_writes_across_all_three_layers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"))?;
    let out = tmp.path().join("edited");
    let mut selected = Selection::default();
    selected.set(0, 0, true);
    let change = Changes::parse(
        r#"Script:
        void apply(ChunkData data) {
            data.region().getData().putLong("InhabitedTime", region.getLong("InhabitedTime") + entities.getList("Entities").size());
            entities.putLong("ticks", data.region().getData().getLong("InhabitedTime"));
            data.poi().getData().putLong("ticks", entities.getLong("ticks") + 1);
        }"#,
        false,
    )?;
    apply(&w, &selected, Edit::Change(&change), &out)?;
    for (layer, key, expected) in [
        ("region", "InhabitedTime", 246),
        ("entities", "ticks", 246),
        ("poi", "ticks", 247),
    ] {
        assert_eq!(get(&load(&out, layer)?, key), Some(&Value::Long(expected)));
        assert_eq!(
            Reader::open(&out.join(layer), Region(0, 0))?.slots[0].timestamp,
            812
        );
    }
    assert_eq!(
        get(&load(&w.root, "region")?, "InhabitedTime"),
        Some(&Value::Long(245))
    );
    assert_eq!(get(&load(&w.root, "entities")?, "ticks"), None);
    Ok(())
}

#[test]
fn standalone_edits_reject_invalid_sidecar_changes_and_rollback() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"))?;
    let out = tmp.path().join("failed");
    let mut selected = Selection::default();
    selected.set(0, 0, true);
    for bad in [
        r#"entities.remove("Position")"#,
        r#"poi.putByte("out",256)"#,
    ] {
        let text = format!(r#"Script: region.remove("old"); entities.putInt("ticks", 72); {bad}"#);
        let change = Changes::parse(&text, false)?;
        assert!(apply(&w, &selected, Edit::Change(&change), &out).is_err());
        assert!(!out.exists());
        assert_eq!(get(&load(&w.root, "region")?, "old"), Some(&Value::Int(42)));
        assert_eq!(get(&load(&w.root, "entities")?, "ticks"), None);
    }
    Ok(())
}

#[test]
fn sparse_sidecars_keep_external_codecs_and_records_outside_terrain() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    let files = [
        ("region", &[14, 7, 1, 5][..], 4),
        ("entities", &[2, 5, 14][..], 0x82),
        ("poi", &[5, 3, 7][..], 0x81),
    ];
    let r = Region(-1, 1);
    for (name, slots, codec) in files {
        let dir = src.join(name);
        fs::create_dir_all(&dir)?;
        let mut writer = Writer::create(&dir.join(r.name()))?;
        for &i in slots {
            let (x, z) = r.chunk(i);
            let tag = nbt!({"DataVersion":3465, "xPos":x, "zPos":z, "slot":i as i32});
            let bytes = mca_selector::region::encode_as(&fastnbt::to_bytes(&tag)?, codec)?;
            if codec & 128 == 0 {
                writer.push(i, 500 + i as u32, &bytes)?;
            } else {
                fs::write(dir.join(format!("c.{x}.{z}.mcc")), &bytes[5..])?;
                writer.push(i, 500 + i as u32, &[0, 0, 0, 1, codec])?;
            }
        }
        writer.finish()?;
    }
    let body = r#"
        data.region()?.getData()?.putInt("written", x);
        data.entities()?.getData()?.putInt("written", x);
        data.poi()?.getData()?.putInt("written", x);
    "#;
    let mut scope = Selection::default();
    for i in [1, 2, 3, 5, 7] {
        let (x, z) = r.chunk(i);
        scope.set(x, z, true);
    }
    for (label, fields) in [
        ("standalone", format!("Script: {body}")),
        (
            "inline",
            format!(r#"Custom="{}""#, body.replace('"', "\\\"")),
        ),
    ] {
        let change = Changes::parse(&fields, false)?;
        let out = tmp.path().join(label);
        apply(&World::open(&src)?, &scope, Edit::Change(&change), &out)?;
        for (name, slots, codec) in files {
            let mut reader = Reader::open(&out.join(name), r)?;
            assert_eq!(reader.mask.len() as usize, slots.len());
            for &i in slots {
                let mut decoded = Vec::new();
                let stored = reader.decode(i, &mut Vec::new(), &mut decoded)?;
                assert_eq!(codec, stored);
                assert_eq!(reader.slots[i].timestamp, 500 + i as u32);
                let value: Value = fastnbt::from_bytes(&decoded)?;
                let (x, z) = r.chunk(i);
                assert_eq!(get(&value, "slot"), Some(&Value::Int(i as i32)));
                assert_eq!(
                    get(&value, "written").and_then(Value::as_i64),
                    scope.contains(x, z).then_some(i64::from(x))
                );
                if codec & 128 != 0 && !scope.contains(x, z) {
                    let path = format!("{name}/c.{x}.{z}.mcc");
                    assert_eq!(fs::read(src.join(&path))?, fs::read(out.join(&path))?);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn typed_accessors_check_tag_identity_and_convert_numeric_values() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"))?;
    for text in [
        r#"var p = region.getListTag("sections").getCompound(0).getCompound("biomes").getList("palette"); return p.contains(new StringTag("minecraft:plains"))"#,
        r#"def n = region.getLongTag("InhabitedTime"); return n.asByte() == -11 && n.asLong() == 245 && n.getType().id == 4"#,
        r#"region.contains("old", Tag.Type.INT) && region.contains("old", 3) && region.containsNumber("old") && region.getIntTag("InhabitedTime") == null"#,
        r#"region.getNumberTag("old").getType().isNumber && region.getNumberTag("sections") == null && region.getIntOrDefault("sections", 33) == 33"#,
        r#"region.getLongOrDefault("old", 7) == 42 && region.getBooleanOrDefault("absent", true) && !region.getBooleanOrDefault("xPos", true)"#,
        r#"region.getStringOrDefault("old", "default") == "default" && region.getFloatOrDefault("old", 0.0) == 42.0"#,
        r#"region.getList("sections").get(0).getByteTag("Y").asInt() == 3 && region.getByte("DataVersion") == -119"#,
        r#"region.containsValue(IntTag.valueOf(42)) && !region.containsValue(LongTag.valueOf(42))"#,
        r#"region.getCompoundTag("Heightmaps").getLongArrayTag("MOTION_BLOCKING").getIntOrDefault(0,0) == 1024"#,
        r#"region.getOrDefault("missing", StringTag.valueOf("ok")).getValue() == "ok""#,
        r#"let s="var some = null; new StringTag"; s=="var some = null; new StringTag" && !region.containsKey("new StringTag")"#,
    ] {
        assert!(filter(&w, text)?, "{text}");
    }
    Ok(())
}

#[test]
fn typed_mutations_snapshot_values_and_abort_on_invalid_tags() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"))?;
    let out = tmp.path().join("out");
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let original = fs::read(w.root.join("region/r.0.0.mca"))?;
    for bad in [
        r#"region.put("xPos", IntTag.valueOf(99));"#,
        r#"region.put("invalid", region.get("sections"));"#,
        r#"region.put("n", new ByteTag(128));"#,
        r#"region.putInt("n", region.getInt("missing"));"#,
        r#"region.putString("text", region.getString("DataVersion"));"#,
    ] {
        let cmd = Changes::parse(
            &format!(r#"Script: region.putInt("step", 1); {bad}"#),
            false,
        )?;
        assert!(apply(&w, &all, Edit::Change(&cmd), &out).is_err(), "{bad}");
        assert!(!out.exists());
    }
    let cmd = Changes::parse(
        r#"Script:
        def num = region.getIntTag("old");
        if region.containsValue(num) {
            region.put("snapshot", num);
            region.put("old", LongTag.valueOf(10));
            region.put("name", new StringTag("var n = null"));
        }
    "#,
        false,
    )?;
    apply(&w, &all, Edit::Change(&cmd), &out)?;
    let data = load(&out, "region")?;
    assert_eq!(get(&data, "snapshot"), Some(&Value::Int(42)));
    assert_eq!(get(&data, "old"), Some(&Value::Long(10)));
    assert_eq!(
        get(&data, "name"),
        Some(&Value::String("var n = null".into()))
    );
    assert_eq!(original, fs::read(w.root.join("region/r.0.0.mca"))?);
    Ok(())
}

fn array_world(path: &Path) -> Result<World> {
    let mut terrain = nbt!({
        "DataVersion":3465,"xPos":0,"zPos":0,
        "bytes":[B; -128i8,0i8,127i8],
        "ints":[I; 12,-53,2147483647],
        "names":["oak","birch"], "box":{"counter":20},
        "rows":[{"id":4}],"lists":[["tree"]],
        "masks":[[L; -3i64,45i64]],
    });
    let Value::Compound(tags) = &mut terrain else {
        unreachable!()
    };
    let mut longs = vec![0; 32768];
    longs[0] = i64::MIN;
    longs[32767] = i64::MAX;
    tags.insert(
        "longs".into(),
        Value::LongArray(fastnbt::LongArray::new(longs)),
    );
    for (layer, tag) in [
        ("region", terrain),
        (
            "entities",
            nbt!({"DataVersion":3465,"Position":[I;0,0],"Entities":[]}),
        ),
        ("poi", nbt!({"DataVersion":3465,"Sections":{}})),
    ] {
        let dir = path.join(layer);
        fs::create_dir_all(&dir)?;
        let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
        writer.push(0, 812, &encode(&fastnbt::to_bytes(&tag)?)?)?;
        writer.finish()?;
    }
    World::open(path)
}

#[test]
fn container_accessors_distinguish_nullable_required_and_defaulted_reads() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let world = array_world(&tmp.path().join("src"))?;
    for text in [
        r#"region.getCompoundTag("absent") == null && region.getListTag("box") == null && region.getLongArrayTag("ints") == null"#,
        r#"region.getCompoundOrDefault("names", region.getCompound("box")).getInt("counter") == 20"#,
        r#"region.getListOrDefault("rows", null).getCompoundOrDefault(0, null).getInt("id") == 4"#,
        r#"region.getList("names").getListOrDefault(-1,null) == null && region.getList("lists").getList(0).getString(0) == "tree""#,
        r#"region.getByteArrayOrDefault("longs",region.getByteArray("bytes"))[0] == -128 && region.getByteArray("bytes")[2] == 127"#,
        r#"region.getIntArrayTag("ints").getValue()[1] == -53 && region.getIntArrayOrDefault("ints",null).length == 3"#,
        r#"region.getList("masks").getLongArray(0)[1] == 45 && region.getList("masks").getLongArrayOrDefault(1,null) == null"#,
        r#"let a = region.getLongArray("longs"); a.length == 32768 && a[0] < 0 && a[32767] == 9223372036854775807"#,
    ] {
        assert!(filter(&world, text)?, "{text}");
    }
    for text in [
        r#"region.getList("missing") == null"#,
        r#"region.getCompound("rows") != null"#,
        r#"region.getIntArray("longs") != null"#,
        r#"region.getLongArray("bytes") != null"#,
        r#"region.getByteArray("ints") != null"#,
        r#"region.getList("names").getCompound(0) == null"#,
        r#"region.getList("masks").getLongArray(-1) != null"#,
        r#"region.getLongArray("longs")[32768] == 0"#,
        r#"region.getByteArray("bytes")[-1] == 0"#,
        r#"let a = region.getIntArray("ints"); a[0] = 99; true"#,
    ] {
        assert!(filter(&world, text).is_err(), "{text}");
    }
    let overlay = Overlay::preset(Metric::Script)
        .with_data(r#"region.getByteArray("bytes")[2] + region.getIntArray("ints")[1]"#)?;
    assert_eq!(overlay.read(&world.root, Region(0, 0))?[0], 74);
    let write = Overlay::preset(Metric::Script)
        .with_data(r#"let a = region.getByteArray("bytes"); a[2] = 1; 1"#)?;
    assert!(write.read(&world.root, Region(0, 0)).is_err());
    Ok(())
}

#[test]
fn array_edits_preserve_width_live_handles_and_noop_bytes() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let world = array_world(&tmp.path().join("src"))?;
    let out = tmp.path().join("out");
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let cmd = Changes::parse(
        r#"Script:
        let b = region.getByteArray("bytes");
        let n = region.getIntArrayTag("ints").getValue();
        let l = region.getLongArray("longs");
        region.putByteArray("before",b);
        b[1] = -43;
        n[0] = 2147483647;
        l[32760] = 9223372036854775807;
        poi.putByteArray("cross",b);
        entities.putIntArray("copy",n);
        poi.putLongArray("large",l);
        region.putByteArray("empty",[]);
        region.putIntArray("new",[-2147483648,0,2147483647]);
        region.putLongArray("more",[-11,2147483648]);
        region.putInt("after",region.getByteArray("bytes")[1]);
    "#,
        false,
    )?;
    apply(&world, &all, Edit::Change(&cmd), &out)?;
    let data = load(&out, "region")?;
    let before = load(&world.root, "region")?;
    let poi = load(&out, "poi")?;
    let entities = load(&out, "entities")?;
    assert_eq!(get(&data, "before"), get(&before, "bytes"));
    assert_eq!(get(&data, "bytes"), Some(&nbt!([B; -128i8,-43i8,127i8])));
    assert_eq!(get(&data, "after"), Some(&Value::Int(-43)));
    assert_eq!(
        get(&data, "ints"),
        Some(&nbt!([I; 2147483647,-53,2147483647]))
    );
    assert_eq!(
        get(&data, "empty"),
        Some(&Value::ByteArray(fastnbt::ByteArray::new(vec![])))
    );
    assert_eq!(
        get(&data, "new"),
        Some(&nbt!([I; -2147483648,0,2147483647]))
    );
    assert_eq!(get(&data, "more"), Some(&nbt!([L; -11i64,2147483648i64])));
    assert_eq!(get(&poi, "cross"), get(&data, "bytes"));
    assert_eq!(get(&entities, "copy"), get(&data, "ints"));
    assert_eq!(get(&entities, "Position"), Some(&nbt!([I;0,0])));
    let Some(Value::LongArray(a)) = get(&data, "longs") else {
        panic!()
    };
    assert_eq!(
        (a.len(), a[0], a[32760], a[32767]),
        (32768, i64::MIN, i64::MAX, i64::MAX)
    );
    assert_eq!(get(&poi, "large"), Some(&Value::LongArray(a.clone())));
    let unchanged = tmp.path().join("noop");
    let cmd = Changes::parse(
        r#"Script: let n=region.getIntArray("ints"); n[0]=12; region.putIntArray("ints",n);"#,
        false,
    )?;
    apply(&world, &all, Edit::Change(&cmd), &unchanged)?;
    assert_eq!(
        fs::read(world.root.join("region/r.0.0.mca"))?,
        fs::read(unchanged.join("region/r.0.0.mca"))?
    );
    Ok(())
}

#[test]
fn invalid_array_writes_roll_back_across_layers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let world = array_world(&tmp.path().join("src"))?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let out = tmp.path().join("rejected");
    let files = ["region", "entities", "poi"].map(|p| world.root.join(p).join("r.0.0.mca"));
    let before = files.each_ref().map(|p| fs::read(p).unwrap());
    for (bad, reason) in [
        (
            r#"let a=entities.getIntArray("Position"); a[0]=19;"#,
            "relocate",
        ),
        (r#"entities.putIntArray("Position",[2,3]);"#, "relocate"),
        (
            r#"let a=region.getByteArray("bytes"); a[2]=-129;"#,
            "element out of range",
        ),
        (
            r#"let a=region.getLongArray("longs"); a[32768]=42;"#,
            "index out of range",
        ),
        (
            r#"region.putByteArray("bad",[0,128]);"#,
            "element out of range",
        ),
        (
            r#"region.putIntArray("bad",[2147483648]);"#,
            "element out of range",
        ),
        (r#"region.putLongArray("bad",[false]);"#, "integer"),
        (
            r#"poi.putIntArray("bad",region.getLongArray("longs"));"#,
            "Expected IntArray",
        ),
        (
            r#"let a=region.getLongArray("longs"); for i in 0..2 { region.putLongArray("a",a); poi.putLongArray("b",a); }"#,
            "1 MiB",
        ),
    ] {
        let cmd = Changes::parse(
            &format!(r#"Script: region.putInt("step",1); poi.putInt("test",5); {bad}"#),
            false,
        )?;
        let err = apply(&world, &all, Edit::Change(&cmd), &out).unwrap_err();
        assert!(format!("{err:#}").contains(reason), "{bad}: {err:#}");
        assert!(!out.exists());
    }
    assert_eq!(files.each_ref().map(|p| fs::read(p).unwrap()), before);
    Ok(())
}
