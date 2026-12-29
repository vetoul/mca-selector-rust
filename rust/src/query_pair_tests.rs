use super::*;

#[test]
fn packed_pairs_keep_signed_values_and_ignore_absent_slots() {
    let occupied = Mask([0x9a55_aa06_35f3_1099; 16]);
    let missing = occupied.intersect(Mask([0x8811_4488_2200_1100; 16]));
    let some = Mask([0x4cd3_6336_0111_ffaa; 16]);
    for (occupied, missing) in [
        (Mask::FULL, Mask::default()),
        (occupied, Mask::default()),
        (occupied, missing),
    ] {
        let present = occupied.intersect(missing.inverted());
        for (low, high) in [
            (i64::MIN, i64::MAX),
            (i64::MIN, i64::MIN + 1),
            (i64::MAX - 255, i64::MAX),
            (-1, 0),
            (0, 1),
            (0, 180_000),
            (1343, 4189),
        ] {
            // Poison holes and missing fields with a third value.
            let mut values = Box::new([7; 1024]);
            for slot in present.indices() {
                values[slot] = if (slot ^ (slot >> 5)) & 1 == 0 {
                    low
                } else {
                    high
                };
            }
            let col = Column::pack_present(
                "dataversion",
                Region(-1, 2),
                occupied,
                missing,
                values.clone(),
            );
            let extra = if missing.is_empty() {
                0
            } else {
                size_of::<(Mask, Column)>()
            };
            assert_eq!(col.heap_bytes(), size_of::<Mask>() + extra);
            for scope in [Mask::FULL, some, some.inverted(), Mask::default()] {
                let active = scope.intersect(occupied);
                for op in [Op::Eq, Op::Ne, Op::Ge, Op::Gt, Op::Le, Op::Lt] {
                    for threshold in [low, high, 0, i64::MIN, i64::MAX] {
                        let mut expected = Mask::default();
                        for slot in active.intersect(present).indices() {
                            expected.set(slot, op.compare(values[slot], threshold));
                        }
                        assert_eq!(col.select(occupied, active, op, threshold), expected);
                    }
                }
            }
        }
    }
}

#[test]
fn two_value_rows_respect_smaller_layouts_and_late_exceptions() {
    for (high, width) in [(63, 2), (64, 4), (1 << 22, 8)] {
        for n in [128 / width - 1, 128 / width, 128 / width + 1] {
            let mut row = Box::new([0; 1024]);
            row[..n].fill(high);
            let packed = Column::pack(Mask::FULL, row);
            assert_eq!(packed.heap_bytes(), (n * width).min(128));
            assert_eq!(
                packed.select(Mask::FULL, Mask::FULL, Op::Eq, high).len() as usize,
                n
            );
        }
    }
    for (low, high, width) in [
        (-1, 2, 1),
        (-1, 255, 2),
        (-1, 65535, 4),
        (i64::MIN, i64::MAX, 8),
    ] {
        let mut active = Mask::default();
        let mut row = Box::new([low; 1024]);
        row[0] = high;
        for n in 1..=128 / width {
            active.set(n - 1, true);
            assert_eq!(
                Column::pack(active, row.clone()).heap_bytes(),
                if n == 1 { 0 } else { n * width }
            );
        }
        for occupied in [Mask::FULL, Mask([0xaaaa_aaaa_aaaa_aaab; 16])] {
            row[1023] = 0;
            let column = Column::pack(occupied, row.clone());
            let hits = column.select(occupied, occupied, Op::Eq, 0);
            assert_eq!(hits.len(), 1);
            assert!(hits.contains(1023));
        }
    }
}

#[test]
fn cached_stages_can_start_with_either_code_and_include_unknowns() {
    for (a, b) in [(0, 2), (2, 0), (1, 2), (2, 1)] {
        let codes = std::array::from_fn(|i| if i % 3 == 0 { a } else { b });
        let mut cached = Decoded {
            status: Some(Box::new(codes)),
            ..Default::default()
        };
        let col = Column::from_cache(&mut cached, "status", Region(0, 0), Mask::FULL).unwrap();
        assert!(matches!(&col, Column::Pair(_, _)));
        assert!(cached.status.is_none());
        let active = Mask([0xffab_3201; 16]);
        for want in [0, 1, 2, 3] {
            let mut expected = Mask::default();
            for slot in active.indices() {
                expected.set(slot, codes[slot] == want);
            }
            assert_eq!(
                col.matching(Mask::FULL, active, |x| x == i64::from(want)),
                expected
            );
        }
    }
}

// Model a world with two generations of terrain and two levels of player
// activity. Three dense columns would take over 56 MiB, exceeding LIMIT.
#[test]
fn mixed_world_columns_fit_together_without_eviction() -> Result<()> {
    const REGIONS: usize = 8192;
    let world = Weak::new();
    let index = FilterIndex::default();
    let query = Query::parse("InhabitedTime < 1200 AND DataVersion > 4000 AND Status = full")?;
    let fields = ["inhabitedtime", "dataversion", "status"];
    let bytes = REGIONS * size_of::<(Region, Column)>();
    let capture = Capture {
        aligned: AtomicBool::new(true),
        index: &index,
        owner: &world,
        fields: &fields,
        expr: &query.expr,
        data: Mutex::new(Some(
            fields
                .iter()
                .map(|_| Data {
                    rows: Vec::with_capacity(REGIONS),
                    bytes,
                })
                .collect(),
        )),
    };
    let full = i64::from(status_code("minecraft:full").unwrap());
    let empty = i64::from(status_code("minecraft:empty").unwrap());
    let row = |mask: usize, a: i64, b: i64| -> Box<Row> {
        Box::new(std::array::from_fn(|i| if i & mask == 0 { a } else { b }))
    };
    let ticks = row(1usize, 0, 180_000);
    let version = row(2usize, 3465, 4189);
    let stage = row(4usize, full, empty);
    for i in 0..REGIONS {
        let region = Region(i as i32, 0);
        let rows = Rows(vec![
            ("inhabitedtime", ticks.clone(), Mask::default()),
            ("dataversion", version.clone(), Mask::default()),
            ("status", stage.clone(), Mask::default()),
        ]);
        let selected = capture.add(region, Mask::FULL, rows, true);
        assert_eq!(selected, Mask([0x0404_0404_0404_0404; 16]));
    }
    let data = capture
        .data
        .into_inner()
        .unwrap()
        .expect("complete columns");
    let mut saved = index.columns();
    for (name, column) in fields.iter().zip(data) {
        assert_eq!(column.rows.len(), REGIONS);
        assert_eq!(column.bytes, bytes + REGIONS * size_of::<Mask>());
        saved.publish(&world, name, column);
    }
    assert!(saved.bytes <= LIMIT);
    assert!(saved.acquire(&fields).is_some());
    Ok(())
}
