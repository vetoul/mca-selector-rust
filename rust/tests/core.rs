use anyhow::Result;
use mca_selector::{
    fixture,
    query::Query,
    region::Reader,
    selection::{Mask, Region, Selection},
    world::World,
};
use std::fs;

#[test]
fn csv_round_trip_and_negative_boundaries() -> Result<()> {
    let csv = b"inverted\r\n-1;-1;-1;-32\r\n1;2\r\n";
    let s = Selection::read(&csv[..])?;
    assert!(!s.contains(-1, -32));
    assert!(s.contains(-1, -33));
    assert!(!s.contains(63, 95));
    let mut buf = vec![];
    s.write(&mut buf)?;
    assert_eq!(s, Selection::read(&buf[..])?);
    assert!(Selection::read(&b"1;0;0;0"[..]).is_err());
    for z in -64..=64 {
        for x in -64..=64 {
            let (r, i) = Region::at(x, z);
            assert_eq!(r.chunk(i), (x, z));
        }
    }
    assert_eq!(
        Mask::FULL.indices().collect::<Vec<_>>(),
        (0..1024).collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn csv_late_revisits_merge_with_the_entire_ordered_prefix() -> Result<()> {
    use std::io::{BufReader, Write};
    let mut csv = Vec::new();
    let mut expected = Selection::default();
    for x in -2048..2048 {
        if x % 7 == 0 {
            writeln!(csv, "{x};-1")?;
            expected.set_mask(Region(x, -1), Mask::FULL);
        } else {
            writeln!(csv, "{x};-1;{};-32", x * 32)?;
            expected.set(x * 32, -32, true);
        }
    }
    assert_eq!(Selection::read(csv.as_slice())?, expected);
    for x in (-2048..2048).rev().step_by(3) {
        writeln!(csv, "{x};-1;{};-1", x * 32 + 31)?;
        expected.set(x * 32 + 31, -1, true);
    }
    // Duplicate rows, a late full mask, and a new key beyond the prefix.
    csv.extend_from_slice(b"0;-1;0;-1\n1;-1\n2048;-1\n1;-1;32;-32");
    expected.set_mask(Region(1, -1), Mask::FULL);
    expected.set_mask(Region(2048, -1), Mask::FULL);
    for capacity in [1, 31, 8192] {
        let loaded = Selection::read(BufReader::with_capacity(capacity, csv.as_slice()))?;
        assert_eq!(loaded, expected);
    }
    Ok(())
}

#[test]
fn csv_unordered_rows_revisit_regions_and_preserve_full_masks() -> Result<()> {
    use std::io::BufReader;
    let input = concat!(
        "\u{feff} inverted \r\n",
        " 0 ; +0 ; 31 ; 31 \r\n",
        "0;0;1;0\n\n",
        "-1;0;-1;0\n",
        "0;0;31;31\n",
        "1;2;35;89\n",
        "-1;0;-32;0\n",
        "1;2\n",
        "1;2;63;95\n",
        "4000000;-4000000;128000031;-128000000\n",
        "1;2;32;64\n",
        "0;0;0;0"
    );
    let expected = concat!(
        "inverted\n",
        "-1;0;-32;0\n-1;0;-1;0\n",
        "0;0;0;0\n0;0;1;0\n0;0;31;31\n",
        "1;2\n",
        "4000000;-4000000;128000031;-128000000\n"
    );
    for capacity in [1, 7, 8192] {
        let input = BufReader::with_capacity(capacity, input.as_bytes());
        let selection = Selection::read(input)?;
        assert_eq!(*selection.regions[&Region(1, 2)], Mask::FULL);
        let mut out = Vec::new();
        selection.write(&mut out)?;
        assert_eq!(out, expected.as_bytes());
    }
    Ok(())
}

#[test]
fn csv_bad_rows_report_physical_line_after_blanks_and_full_regions() {
    for (row, error) in [
        ("0", "expected two or four coordinates"),
        ("0;0;1", "expected two or four coordinates"),
        ("0;0;1;1;1", "expected two or four coordinates"),
        ("0;0;32;0", "chunk outside its region"),
        ("0;0;;0", "invalid coordinate"),
        ("0;0;0;2147483648", "invalid coordinate"),
        ("inverted", "invalid coordinate"),
    ] {
        let input = format!("inverted\r\n\r\n0;0\n{row}\n");
        let err = Selection::read(input.as_bytes()).unwrap_err();
        assert_eq!(err.to_string(), format!("{error} on CSV line 4"));
    }
    assert!(Selection::read(&b"0;0\n\xff"[..]).is_err());
    assert!(Selection::read(&b"-4000001;0"[..]).is_err());
}

#[test]
fn player_location_and_spawn_filter_only_uuid_files_in_matching_dimension() -> Result<()> {
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("world");
    fixture::generate(&dir, 1, false)?;
    let w = World::open(&dir)?;
    let players = dir.join("playerdata");
    fs::create_dir(&players)?;
    let write = |id: u32, data: fastnbt::Value| -> Result<()> {
        let path = players.join(format!("{id:08x}-0000-0000-0000-000000000000.dat"));
        let mut stream = GzEncoder::new(fs::File::create(path)?, Compression::fast());
        stream.write_all(&fastnbt::to_bytes(&data)?)?;
        stream.finish()?;
        Ok(())
    };
    write(
        1,
        fastnbt::nbt!({"Pos":[31.9,60.0,65.4],"Dimension":"minecraft:overworld",
        "SpawnX":64,"SpawnZ":128,"SpawnDimension":"minecraft:overworld"}),
    )?;
    write(
        2,
        fastnbt::nbt!({"Pos":[126.0,40.0,20.0],"Dimension":-1,
        "respawn":{"pos":[I;16,72,17],"dimension":"minecraft:overworld"}}),
    )?;
    write(
        3,
        fastnbt::nbt!({"Pos":[-0.5,63.0,3.5],"Dimension":"minecraft:overworld"}),
    )?;
    fs::write(players.join("unrelated.dat"), b"ignore this")?;
    let select = |name: &str, dim: &str| -> Result<Selection> {
        Query::parse(&format!("{name} contains \"{};{dim}\"", players.display()))?.run(&w, None)
    };
    let s = select("PlayerLocation", "minecraft:overworld")?;
    assert_eq!(w.count_selected(&s), 1);
    assert!(s.contains(1, 4));
    let s = select("PlayerSpawn", "minecraft:overworld")?;
    assert_eq!(w.count_selected(&s), 2);
    assert!(s.contains(4, 8) && s.contains(1, 1));
    assert!(select("PlayerLocation", "-1")?.contains(7, 1));
    assert!(select("PlayerSpawn", "-1")?.regions.is_empty());
    assert_eq!(
        w.count_selected(
            &Query::parse("Timestamp > 2020-01-01 AND Timestamp < \"2024-04-01 15:00:00\"")?
                .run(&w, None)?
        ),
        1024
    );
    assert!(Query::parse("Timestamp < 2023-02-29").is_err());
    // The column belongs to the open terrain, never to a previous player snapshot.
    use mca_selector::query::{FilterIndex, Progress};
    let world = std::sync::Arc::new(w);
    let index = FilterIndex::default();
    index.select(
        &Query::parse("Status = full")?,
        &world,
        None,
        &Progress::default(),
    )?;
    let check_players = |field: &str, expected| -> Result<()> {
        let query = Query::parse(&format!(
            r#"{field} contains "{};minecraft:overworld" AND Status = full"#,
            players.display()
        ))?;
        let progress = Progress::default();
        let result = index.select(&query, &world, None, &progress)?;
        assert!(progress.used_index());
        assert_eq!(result, query.run(&world, None)?);
        assert_eq!(world.count_selected(&result), expected);
        Ok(())
    };
    check_players("PlayerSpawn", 2)?;
    check_players("PlayerLocation", 1)?;
    // Move the same player from outside this region into generated terrain.
    write(
        3,
        fastnbt::nbt!({"Pos":[160.0,70.0,81.0],"Dimension":"minecraft:overworld"}),
    )?;
    check_players("PlayerLocation", 2)?;
    Ok(())
}

#[test]
fn one_chunk_radius_never_wraps_across_a_row_or_fills_a_diagonal() -> Result<()> {
    // Exercise both halves of every word and each region boundary.
    for slot in 0..1024 {
        let (x, z) = Region(-1, 2).chunk(slot);
        let mut seed = Selection::default();
        seed.set(x, z, true);
        let mut expected = seed.clone();
        for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            expected.set(x + dx, z + dz, true);
        }
        assert_eq!(seed.expand(1)?, expected, "slot {slot}");
    }
    Ok(())
}

#[test]
fn selection_expansion_matches_exact_disc_across_region_edges() -> Result<()> {
    let mut sel = Selection::default();
    for z in -39..38 {
        for x in -40..47 {
            if (x * 23 + z * 7) % 41 == 0 || z == 5 {
                sel.set(x, z, true);
            }
        }
    }
    for radius in [1, 2, 5, 17] {
        let mut reference = Selection::default();
        for (&r, m) in &sel.regions {
            for i in m.indices() {
                let (x, z) = r.chunk(i);
                for dz in -radius..=radius {
                    for dx in -radius..=radius {
                        if (dx * dx + dz * dz) * 100 <= (radius * 10 + 3) * (radius * 10 + 3) {
                            reference.set(x + dx, z + dz, true);
                        }
                    }
                }
            }
        }
        assert_eq!(sel.expand(radius)?, reference);
    }
    let mut large = Selection::default();
    large.set_mask(Region(-1, 0), Mask::FULL);
    let expanded = large.expand(128)?;
    assert!(expanded.contains(-160, 0));
    assert!(!expanded.contains(-161, 0));
    assert!(!expanded.contains(-160, -160));
    for a in [false, true] {
        for b in [false, true] {
            let mut first = sel.clone();
            let mut second = large.clone();
            first.inverted = a;
            second.inverted = b;
            let mut clipped = first.clone();
            clipped.clip(&second);
            for z in -52..60 {
                for x in -52..60 {
                    assert_eq!(
                        clipped.contains(x, z),
                        first.contains(x, z) && second.contains(x, z)
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn selection_expansion_wraps_across_empty_bands_and_negative_coordinates() -> Result<()> {
    // One row just touches the previous disc. The next reuses its buffer
    // slot. The remote points must not force a scan of the intervening space.
    for radius in [1i32, 8, 31, 32, 127, 128] {
        let points = [
            (-127_999_000, -127_999_000),
            (-95, -radius),
            (-32, -radius),
            (31, -radius),
            (-32, radius),
            (127, radius + 1),
            (127_999_000, radius + 1),
            (0, 127_999_000),
        ];
        let mut source = Selection::default();
        let mut expected = Selection::default();
        for (x, z) in points {
            source.set(x, z, true);
            for dz in -radius..=radius {
                for dx in -radius..=radius {
                    if (dx * dx + dz * dz) * 100 <= (radius * 10 + 3).pow(2) {
                        expected.set(x + dx, z + dz, true);
                    }
                }
            }
        }
        assert_eq!(source.expand(radius)?, expected, "radius {radius}");
    }
    Ok(())
}

#[test]
fn selection_expansion_preserves_bounds_and_discards_cancelled_work() -> Result<()> {
    use std::cell::Cell;
    let mut source = Selection::default();
    source.set_mask(Region(-1, -1), Mask::FULL);
    source.set_mask(Region(5, 1), Mask::FULL);
    let before = source.clone();
    let checks = Cell::new(0);
    let result = source.expand_while(128, || {
        checks.set(checks.get() + 1);
        checks.get() < 16
    });
    assert_eq!(result.unwrap_err().to_string(), "Expansion cancelled");
    assert_eq!(source, before);
    assert!(source.expand(-1).is_err());
    assert!(source.expand(129).is_err());

    let mut limit = Selection {
        inverted: true,
        ..Selection::default()
    };
    limit.set(0, 0, false);
    let clipped = source.expand_within(128, Some(&limit))?;
    assert!(clipped.contains(1, 0));
    assert!(!clipped.contains(0, 0));
    assert!(limit.expand(1).is_err());
    assert_eq!(limit.expand(0)?, limit);
    Ok(())
}

#[test]
fn bounded_growth_matches_clipping_at_every_radius() -> Result<()> {
    // At the rim of each disc two disjoint spans can share a target
    // region. Also force the output band to wrap over long empty gaps.
    let mut seed = Selection::default();
    for (x, z) in [
        (-128_000_000, -65),
        (-257, -64),
        (-96, -33),
        (-33, -32),
        (-31, -1),
        (0, 0),
        (23, 0),
        (64, 1),
        (128, 33),
        (127, 900),
        (127_999_999, 901),
    ] {
        seed.set(x, z, true);
    }
    let mut narrow = Selection::default();
    for r in [
        Region(-4_000_000, -3),
        Region(-7, -4),
        Region(-4, -2),
        Region(-2, 0),
        Region(-1, -1),
        Region(0, -4),
        Region(0, 0),
        Region(0, 4),
        Region(1, 0),
        Region(2, 1),
        Region(3, 30),
        Region(3_999_999, 28),
    ] {
        narrow.set_mask(r, Mask::FULL);
    }
    narrow.set(23, 0, false);
    let mut wide = narrow.clone();
    for x in -9..10 {
        for z in -5..6 {
            wide.set_mask(Region(x, z), Mask([0x8421_f333_1111_eeee; 16]));
        }
    }
    let empty = Selection::default();
    for radius in 0..=128 {
        let grown = seed.expand(radius)?;
        for scope in [&empty, &narrow, &wide] {
            let mut expected = grown.clone();
            expected.clip(scope);
            let actual = seed.expand_into_while(radius, Some(&scope.regions), || true)?;
            assert_eq!(actual, expected, "radius {radius}");
            if radius != 0 {
                assert_eq!(seed.clone().expand_within(radius, Some(scope))?, expected);
            }
        }
        let mut inverted = narrow.clone();
        inverted.inverted = true;
        if radius == 0 {
            assert_eq!(seed.clone().expand_within(0, Some(&inverted))?, seed);
            let mut expected = inverted.clone();
            expected.clip(&wide);
            assert_eq!(
                inverted.expand_into_while(0, Some(&wide.regions), || true)?,
                expected
            );
        } else {
            let mut expected = grown;
            expected.clip(&inverted);
            assert_eq!(
                seed.clone().expand_within(radius, Some(&inverted))?,
                expected
            );
        }
    }
    Ok(())
}

#[test]
fn a_corner_seed_covers_its_entire_region_only_from_radius_44() -> Result<()> {
    let mut seed = Selection::default();
    let mut scope = Selection::default();
    for r in [Region(-100, -2), Region(0, 0), Region(8, 2)] {
        let (x, z) = r.chunk(0);
        seed.set(x, z, true);
        scope.set_mask(r, Mask::FULL);
        scope.set(x + 1, z + 1, false);
    }
    let almost = seed.expand_into_while(43, Some(&scope.regions), || true)?;
    assert!(!almost.contains(31, 31));
    assert!(almost.contains(30, 31));
    let covered = seed.expand_into_while(44, Some(&scope.regions), || true)?;
    assert_eq!(covered, scope);

    // Equal counts alone do not imply that every target has a seed.
    seed.set(0, 0, false);
    seed.set(3200, 3200, true);
    scope.regions.remove(&Region(0, 0));
    let mut partly_uncovered = scope.clone();
    partly_uncovered.set_mask(Region(0, 0), Mask::FULL);
    assert_eq!(seed.expand_within(44, Some(&partly_uncovered))?, scope);
    Ok(())
}

#[test]
fn bounded_growth_cancels_during_destination_indexing() {
    use std::cell::Cell;
    let mut seed = Selection::default();
    for x in 0..1025 {
        seed.set(x * 320, 0, true);
    }
    let before = seed.clone();
    let checks = Cell::new(0);
    let mut scope = seed.clone();
    scope.set(-1, 0, true);
    let result = seed.expand_into_while(128, Some(&scope.regions), || {
        checks.set(checks.get() + 1);
        checks.get() < 5
    });
    assert_eq!(result.unwrap_err().to_string(), "Expansion cancelled");
    assert_eq!(seed, before);
}

#[test]
fn selection_expansion_checks_csv_limits_after_clipping() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("grown.csv");
    for (x, z, radius) in [
        (128_000_031, 0, 1),
        (-128_000_000, 0, 128),
        (0, 128_000_031, 2),
        (0, -128_000_000, 32),
    ] {
        let mut seed = Selection::default();
        seed.set(x, z, true);
        let grown = seed.expand(radius)?;
        let err = grown.save_csv(&path, &Default::default()).unwrap_err();
        assert!(err.to_string().contains("cannot save CSV region"));
        assert!(fs::read_dir(dir.path())?.next().is_none());

        let clipped = seed.clone().expand_within(radius, Some(&seed))?;
        let mut csv = Vec::new();
        clipped.write(&mut csv)?;
        assert_eq!(Selection::read(&csv[..])?, seed);
    }
    Ok(())
}

#[test]
fn generated_world_filters() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("world");
    fixture::generate(&dir, 1, false)?;
    let w = World::open(&dir)?;
    assert_eq!(w.count, 1024);
    for (expr, n) in [
        ("xPos=1 OR xPos=2 AND zPos>29", 34),
        ("Border > 0", 124),
        ("!(xPos=1 OR xPos=2) AND zPos>29", 60),
        ("Circle contains \"0;0;2\"", 8),
        ("Palette contains sand", 256),
        ("Biome contains plains AND Status=full", 1024),
        ("Compression=ZLIB AND Timestamp>=1700001020", 4),
        ("InhabitedTime < \"1 second\"", 3),
    ] {
        let s = Query::parse(expr)?.run(&w, None)?;
        assert_eq!(w.count_selected(&s), n, "{expr}");
    }
    for bad in [
        "",
        "!",
        "(xPos = 1",
        "xPos contains 3",
        "xPos < 1 junk",
        "Palette contains \"sand",
    ] {
        assert!(Query::parse(bad).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn rejects_overlapping_and_out_of_bounds_sectors() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let pos = Region(0, 0);
    let mut data = vec![0; 12288];
    for loc in [
        [0, 0, 1, 1],
        [0, 0, 2, 2],
        [0, 0, 3, 1],
        [0, 0, 2, 0],
        [0, 0, 2, 1],
    ] {
        data[0..4].copy_from_slice(&[0, 0, 2, 1]);
        data[4..8].copy_from_slice(&loc);
        fs::write(temp.path().join(pos.name()), &data)?;
        assert!(Reader::open(temp.path(), pos).is_err());
    }
    Ok(())
}

#[test]
fn mask_bounds_match_naive_extrema() {
    assert_eq!(Mask::default().bounds(), None);
    assert_eq!(Mask::FULL.bounds(), Some((0, 1023)));
    for i in 0..1024 {
        let mut mask = Mask::default();
        mask.set(i, true);
        assert_eq!(mask.bounds(), Some((i, i)));
        for j in [0, 31, 32, 63, 64, 992, 1023, 1023 - i] {
            mask.set(j, true);
            let min_x = mask.indices().map(|x| x % 32).min().unwrap();
            let max_x = mask.indices().map(|x| x % 32).max().unwrap();
            let min_z = mask.indices().map(|x| x / 32).min().unwrap();
            let max_z = mask.indices().map(|x| x / 32).max().unwrap();
            assert_eq!(
                mask.bounds(),
                Some((min_z * 32 + min_x, max_z * 32 + max_x))
            );
        }
    }
}

#[test]
fn metadata_scans_reset_missing_fields_and_preserve_preselected_slots() -> Result<()> {
    use fastnbt::nbt;
    use mca_selector::region::{Writer, encode};
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("region");
    fs::create_dir(&dir)?;
    let region = Region(-1, 0);
    let mut writer = Writer::create(&dir.join(region.name()))?;
    for (slot, data) in [
        (
            1023,
            nbt!({"DataVersion":3465,"InhabitedTime":501i64,"Status":"minecraft:full","xPos":19}),
        ),
        (2, nbt!({"DataVersion":3465})),
        (
            66,
            nbt!({"DataVersion":2730,"Level":{"Status":"full","InhabitedTime":9i64}}),
        ),
        (
            0,
            nbt!({"DataVersion":5116,"status":"minecraft:noise_biomes","Status":"full"}),
        ),
    ] {
        writer.push(slot, 42, &encode(&fastnbt::to_bytes(&data)?)?)?;
    }
    writer.finish()?;
    let world = World::open(temp.path())?;
    for (expr, expected) in [
        ("Status = full", &[66, 1023][..]),
        ("InhabitedTime = 0 AND xPos = -30", &[]),
        ("InhabitedTime = 0 AND Circle contains -30;0;0", &[2]),
        ("xPos = 19 OR Status = noise_biomes", &[0, 1023]),
        ("Circle contains -30;0;0 OR Status = full", &[2, 66, 1023]),
        ("Circle contains -30;2;0 AND InhabitedTime > 0", &[66]),
    ] {
        let direct = Query::parse(expr)?.run(&world, None)?;
        let general = Query::parse(&format!("Timestamp = 42 AND ({expr})"))?.run(&world, None)?;
        assert_eq!(direct, general, "{expr}");
        assert_eq!(
            direct.mask(region).indices().collect::<Vec<_>>(),
            expected,
            "{expr}"
        );
    }
    let csv = Query::parse("Circle contains -31;0;0 OR Status = full")?.select(&world, None)?;
    assert_eq!(
        csv.mask(region).indices().collect::<Vec<_>>(),
        [1, 66, 1023]
    );
    Ok(())
}

#[test]
fn mixed_queries_only_decode_when_the_boolean_result_requires_it() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("region");
    fs::create_dir(&dir)?;
    let mut writer = mca_selector::region::Writer::create(&dir.join("r.0.0.mca"))?;
    writer.push(0, 123, &fixture::chunk(0, 0, false)?)?;
    // A readable slot header, but no valid zlib payload. Coordinate and
    // timestamp expressions can still decide the result without inflating it.
    writer.push(1, 124, &[0, 0, 0, 2, 2, 0])?;
    writer.finish()?;
    let world = World::open(temp.path())?;
    for (expression, hits) in [
        ("Palette contains sand AND Timestamp=123", 1),
        ("Timestamp=124 OR Status=full", 2),
        ("NOT (Palette contains sand OR Timestamp=124)", 0),
        ("Palette contains sand AND Circle contains 0;0;0", 1),
        ("Circle contains 0;0;0 AND Status = full", 1),
        ("Circle contains 1;0;0 OR InhabitedTime = 0", 2),
        (
            "Circle !contains 0;0;0 OR (Palette contains sand AND DataVersion=3465)",
            2,
        ),
        (
            "!(Circle !contains 0;0;0 OR (Timestamp=123 AND Biome contains plains))",
            0,
        ),
        (
            "Timestamp=123 AND (Biome contains plains OR (Circle contains 1;0;0 AND Status=empty))",
            1,
        ),
    ] {
        let selection = Query::parse(expression)?.run(&world, None)?;
        assert_eq!(world.count_selected(&selection), hits, "{expression}");
    }
    for expression in [
        "Palette contains sand OR Timestamp=123",
        "Timestamp=124 AND Status=empty",
        "InhabitedTime<10",
    ] {
        assert!(
            Query::parse(expression)?.run(&world, None).is_err(),
            "{expression}"
        );
    }
    Ok(())
}

#[test]
fn selection_filters_accept_java_equality_and_previous_native_aliases() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("world");
    fixture::generate(&dir, 1, false)?;
    let world = World::open(&dir)?;
    let path = tmp.path().join("two chunks.csv");
    fs::write(&path, "0;0;1;2\n0;0;31;31\n")?;
    for (op, positive) in [
        ("=", true),
        ("!=", false),
        ("contains", true),
        ("!contains", false),
    ] {
        let clause = format!("Selection {op} \"{}\"", path.display());
        let normalized = mca_selector::query::syntax::Rule::parse(&clause)?.source()?;
        assert!(normalized.starts_with(if positive {
            "Selection = "
        } else {
            "Selection != "
        }));
        let hits = Query::parse(&clause)?.select(&world, None)?;
        assert_eq!(hits.contains(1, 2), positive);
        assert_eq!(hits.contains(31, 31), positive);
        assert_eq!(hits.contains(2, 1), !positive);
        assert_eq!(world.count_selected(&hits), if positive { 2 } else { 1022 });
    }
    Ok(())
}

#[test]
fn selection_counts_agree_for_sparse_dense_and_external_regions() {
    let mut w = World {
        base: Default::default(),
        root: Default::default(),
        layers: Default::default(),
        revision: Default::default(),
        dimensions: vec![],
        dimension: 0,
        regions: Default::default(),
        count: 0,
    };
    for extent in [0, 1, 8, 16, 63, 255] {
        w.regions = (0..extent)
            .map(|i| {
                (
                    Region(i / 5 - 7, i % 5 - 3),
                    Mask([0x5555_aaaa_8888_4777u64.rotate_right(i as u32); 16]),
                )
            })
            .collect();
        w.count = w.regions.values().map(|m| u64::from(m.len())).sum();
        for size in [0, 1, 2, 7, 8, 9, 32, 128, 256, 4096] {
            let mut selected = Selection::default();
            for i in -2..size - 2 {
                let r = Region(i / 5 - 7, i % 5 - 3);
                selected.set_mask(
                    r,
                    Mask([0xec01_a825_427c_4191u64.rotate_left(i as u32); 16]),
                );
            }
            for inverted in [false, true] {
                selected.inverted = inverted;
                let exact = w
                    .regions
                    .iter()
                    .map(|(&r, m)| u64::from(m.intersect(selected.mask(r)).len()))
                    .sum::<u64>();
                assert_eq!(
                    w.count_selected(&selected),
                    exact,
                    "world={extent}, csv={size}, inverted={inverted}"
                );
            }
        }
    }
}
