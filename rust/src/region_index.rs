//! Index occupied slots without allocating a complete timestamp and sector table.
use super::{Mask, Reader, Region, SECTOR};
use anyhow::{Context, Result, ensure};
use std::{fs::File, io::Read, path::Path};

// One bit per sector covers region files up to 64 MiB in 2 KiB of
// scratch space. Large allocations and incomplete sectors delegate to
// the full validator, which also checks the trailing record length.
fn occupancy_mask(locations: &[u8], size: u64) -> Option<Mask> {
    let mut used = [0u64; 256];
    let mut mask = Mask::default();
    let sectors = size / SECTOR as u64;
    for (i, bytes) in locations.as_chunks::<4>().0.iter().enumerate() {
        let loc = u32::from_be_bytes(*bytes);
        if loc == 0 {
            continue;
        }
        let start = loc >> 8;
        let count = loc & 255;
        if start < 2 || count == 0 || u64::from(start + count) > sectors {
            return None;
        }
        for sector in start..start + count {
            let word = used.get_mut((sector / 64) as usize)?;
            let bit = 1u64 << (sector % 64);
            if *word & bit != 0 {
                return None;
            }
            *word |= bit;
        }
        mask.set(i, true);
    }
    Some(mask)
}

impl Reader {
    /// The map index needs locations only. The timestamp sector must
    /// exist, but only full readers and staged-file checks need its bytes.
    pub(crate) fn occupancy(dir: &Path, pos: Region) -> Result<Mask> {
        let path = dir.join(pos.name());
        Self::read_occupancy(&path).with_context(|| format!("reading {}", path.display()))
    }

    fn read_occupancy(path: &Path) -> Result<Mask> {
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        ensure!(size >= (2 * SECTOR) as u64, "truncated region header");
        let mut header = [0; SECTOR * 2];
        file.read_exact(&mut header[..SECTOR])?;
        // Keep the same location bytes on fallback. Timestamps do not
        // affect validity or the occupied slots.
        if let Some(mask) = occupancy_mask(&header[..SECTOR], size) {
            return Ok(mask);
        }
        Ok(Self::parse_header(&mut file, size, &header)?.mask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    #[test]
    #[ignore = "Read only the region headers of a named benchmark fixture"]
    fn time_occupancy() -> Result<()> {
        use rayon::prelude::*;
        use std::time::Instant;
        let dir = PathBuf::from(
            std::env::var_os("MCA_BENCHMARK_ROOT")
                .context("Set MCA_BENCHMARK_ROOT to a generated fixture")?,
        )
        .join("region");
        let mut paths = std::fs::read_dir(dir)?
            .map(|entry| Ok(entry?.path()))
            .collect::<Result<Vec<_>>>()?;
        paths.retain(|p| {
            p.file_name()
                .and_then(|v| v.to_str())
                .and_then(Region::parse)
                .is_some()
        });
        paths.sort();
        ensure!(!paths.is_empty());
        let expected = paths
            .iter()
            .map(|p| Reader::read_header(p, false).map(|(_, h)| h.mask))
            .collect::<Result<Vec<_>>>()?;
        let mut times = [Vec::new(), Vec::new()];
        for run in 0..=16 {
            for which in [run % 2, (run + 1) % 2] {
                let start = Instant::now();
                let actual = paths
                    .par_iter()
                    .map(|path| {
                        if which == 0 {
                            Reader::read_header(path, false).map(|(_, h)| h.mask)
                        } else {
                            Reader::read_occupancy(path)
                        }
                    })
                    .collect::<Result<Vec<_>>>()?;
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                ensure!(actual == expected);
                if run > 0 {
                    times[which].push(ms);
                }
            }
        }
        let median = times.map(|mut values| {
            values.sort_by(f64::total_cmp);
            (values[7] + values[8]) / 2.
        });
        println!(
            "HEADER {} regions {} threads full {:.2} mask {:.2} delta {:+.2}%",
            paths.len(),
            rayon::current_num_threads(),
            median[0],
            median[1],
            (median[1] / median[0] - 1.) * 100.
        );
        Ok(())
    }

    #[test]
    fn shuffled_index_checks_every_sector_and_falls_back_outside_bitmap() {
        fn locations(ranges: &[(u32, u8)]) -> [u8; SECTOR] {
            let mut locations = [0; SECTOR];
            for (i, &(sector, count)) in ranges.iter().enumerate() {
                let offset = i * 4;
                let loc = (sector << 8) | u32::from(count);
                locations[offset..offset + 4].copy_from_slice(&loc.to_be_bytes());
            }
            locations
        }
        let size = 20000 * SECTOR as u64;
        let first = 255;
        for count in 1..=255u8 {
            let end = first + u32::from(count);
            for b in [first - 1, first, first + 1, end - 1, end, end + 1] {
                let header = locations(&[(b, 1), (first, count)]);
                let hit = occupancy_mask(&header, size);
                assert_eq!(
                    hit.is_some(),
                    !(first..end).contains(&b),
                    "start {b} count {count}"
                );
                if let Some(mask) = hit {
                    assert_eq!(mask.len(), 2);
                    assert!(mask.contains(0) && mask.contains(1));
                }
            }
        }
        let last = locations(&[(16383, 1), (2, 1)]);
        let outside = locations(&[(16383, 2), (2, 1)]);
        assert!(occupancy_mask(&last, size).is_some());
        assert!(occupancy_mask(&outside, size).is_none());
        assert!(occupancy_mask(&last, 16384 * SECTOR as u64 - 1).is_none());
    }

    #[test]
    fn index_and_full_reader_agree_on_shuffled_ranges_and_short_final_records() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let pos = Region(0, 0);
        let path = tmp.path().join(pos.name());
        type Slot = (usize, u32, u8);
        let cases: &[(&[Slot], usize, bool)] = &[
            (&[], SECTOR * 2 - 1, false),
            (&[], SECTOR * 2, true),
            (&[(0, 2, 1), (1023, 5, 2)], SECTOR * 7, true),
            (&[(0, 5, 2), (1023, 2, 1)], SECTOR * 7, true),
            (&[(1, 2, 3), (6, 4, 1)], SECTOR * 5, false),
            (&[(1, 5, 1), (2, 2, 2), (3, 3, 2)], SECTOR * 6, false),
            (&[(0, 1, 1)], SECTOR * 3, false),
            (&[(0, 2, 0)], SECTOR * 3, false),
            (&[(0, 2, 2)], SECTOR * 3, false),
            (&[(0, 0xff_ffff, 255)], SECTOR * 3, false),
            (&[(0, 2, 1)], SECTOR * 2 + 4, false),
            (&[(0, 2, 1)], SECTOR * 2 + 6, false),
            (&[(0, 2, 1)], SECTOR * 2 + 7, true),
            (&[(0, 3, 1), (64, 2, 1)], SECTOR * 3 + 7, true),
        ];
        for &(entries, len, valid) in cases {
            let mut data = vec![0; len];
            for &(slot, start, count) in entries {
                let loc = (start << 8) | u32::from(count);
                data[4 * slot..4 * slot + 4].copy_from_slice(&loc.to_be_bytes());
            }
            for start in (2 * SECTOR..len).step_by(SECTOR) {
                data[start..start + 4].copy_from_slice(&3u32.to_be_bytes());
            }
            std::fs::write(&path, data)?;
            let full = Reader::open(tmp.path(), pos).map(|r| r.mask);
            assert_eq!(full.is_ok(), valid, "{entries:?}, {len}");
            assert_eq!(
                Reader::occupancy(tmp.path(), pos).ok(),
                full.ok(),
                "{entries:?}, {len}"
            );
        }
        Ok(())
    }
}
