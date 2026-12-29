//! Compare index construction and repeated filtering independently of world I/O.
use super::{Column, Mask, Op, Region, Row};
use std::{hint::black_box, mem::size_of_val, time::Instant};

#[test]
#[ignore = "In-memory filter index benchmark"]
fn measure_mixed_regions() {
    // Keep the fixture size fixed as palettes and numeric ranges change.
    const REGIONS: usize = 4096;
    let dense = Mask::FULL;
    let holes = Mask([0xc73f_08aa_c873_df75; 16]);
    for (case, occupied, low, high, period) in [
        ("status", dense, 2, 26, 2),
        ("versions", dense, 1343, 4189, 2),
        ("activity", dense, 0, 180_000, 2),
        ("holes", holes, -1, 42, 2),
        ("sparse", dense, 0, 900, 64),
        ("varied", dense, 0, 11999, 1),
    ] {
        let value = |region: usize, slot: usize| {
            let n = (region * 193 + slot * 317) as i64;
            if period == 1 {
                n % (high + 1)
            } else if (n ^ (n >> 5)) % period == 0 {
                high
            } else {
                low
            }
        };
        let mut expected = Vec::with_capacity(REGIONS);
        let mut inputs = Vec::with_capacity(REGIONS);
        for region in 0..REGIONS {
            let row: Box<Row> = Box::new(std::array::from_fn(|slot| value(region, slot)));
            let mut above = Mask::default();
            for slot in occupied.indices() {
                above.set(slot, row[slot] > (high + low) / 2);
            }
            expected.push(above);
            inputs.push(row);
        }
        let mut columns = Vec::with_capacity(REGIONS);
        let start = Instant::now();
        for (i, row) in inputs.into_iter().enumerate() {
            columns.push((Region(i as i32, 0), Column::pack(occupied, row)));
        }
        let pack_us = start.elapsed().as_micros();
        let bytes = size_of_val(columns.as_slice())
            + columns.iter().map(|(_, c)| c.heap_bytes()).sum::<usize>();
        let mut times = Vec::new();
        let mut output = vec![Mask::default(); REGIONS];
        for pass in 0..13 {
            let active = if pass % 2 == 0 {
                occupied
            } else {
                occupied.intersect(Mask([0xa3cc_1982_75be_9114; 16]))
            };
            let op = if pass % 3 == 0 { Op::Le } else { Op::Gt };
            let start = Instant::now();
            for ((_, column), out) in black_box(&columns).iter().zip(&mut output) {
                *out = column.select(occupied, active, op, (high + low) / 2);
            }
            let elapsed = start.elapsed().as_micros();
            if pass >= 2 {
                times.push(elapsed);
            }
            for (&got, &above) in output.iter().zip(&expected) {
                let wanted = if pass % 3 == 0 {
                    above.inverted()
                } else {
                    above
                };
                assert_eq!(got, active.intersect(wanted), "{case}, pass {pass}");
            }
        }
        times.sort_unstable();
        eprintln!(
            "{case} regions={REGIONS} slots={} bytes={bytes} pack_us={pack_us} match_us={}",
            occupied.len(),
            times[times.len() / 2]
        );
    }
}
