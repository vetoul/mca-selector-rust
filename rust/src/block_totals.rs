//! Count and validate all 4,096 palette indices, even for filters that
//! match every entry or none. States::from_arrays has checked the layout.
use super::States;
use anyhow::{Result, ensure};

impl<T> States<'_, T> {
    pub(crate) fn count(&self, hits: &[bool]) -> Result<i64> {
        ensure!(hits.len() == self.palette.len(), "palette length changed");
        match self.words.len() {
            0 => Ok(if hits[0] { 4096 } else { 0 }),
            256 => {
                if hits.iter().all(|&v| v == hits[0]) {
                    check_nibbles(self.words, hits.len())?;
                    return Ok(if hits[0] { 4096 } else { 0 });
                }
                if let Some(target) = hits.iter().position(|&hit| hit)
                    && !hits[target + 1..].contains(&true)
                {
                    check_nibbles(self.words, hits.len())?;
                    return Ok(count_nibbles(self.words, target));
                }
                aligned::<16>(self.words, hits)
            }
            342 => aligned::<32>(self.words, hits),
            410 => aligned::<64>(self.words, hits),
            456 => aligned::<128>(self.words, hits),
            512 => aligned::<256>(self.words, hits),
            // Compact cross-word packing and wider palettes use the same
            // checked conic-worldmap decoder as the block editor.
            _ => {
                let mut total = 0;
                for i in 0..4096 {
                    total += i64::from(hits[self.index(i)?]);
                }
                Ok(total)
            }
        }
    }
}

// Each word carries 16 four-bit indices. After XOR with the repeated
// target, a match is exactly a zero nibble. The sum of the low three
// bits and seven sets bit three for any nonzero low bits, without carry
// into the next nibble. OR also catches indices differing in bit three.
fn count_nibbles(words: &[u64], target: usize) -> i64 {
    const LO: u64 = 0x7777_7777_7777_7777;
    const ONES: u64 = 0x0101_0101_0101_0101;
    let repeated = target as u64 * 0x1111_1111_1111_1111;
    let mut total = 0;
    // Each byte counts at most two hits per word. Limit it to 128 so
    // the eight counters never overflow into each other.
    for group in words.chunks(64) {
        let mut counts = 0u64;
        for &word in group {
            let diff = word ^ repeated;
            let matches = !(((diff & LO) + LO) | diff);
            counts += ((matches >> 3) & ONES) + ((matches >> 7) & ONES);
        }
        total += counts.to_ne_bytes().into_iter().map(i64::from).sum::<i64>();
    }
    total
}

fn check_nibbles(words: &[u64], len: usize) -> Result<()> {
    if len == 16 {
        return Ok(());
    }
    // Compare eight byte lanes together. Adding (16 - len) sets bit 4
    // precisely for an out-of-range index. Each sum is at most 30, so
    // no carry can cross lanes. Do this for both halves of every byte.
    const LOW: u64 = 0x0f0f_0f0f_0f0f_0f0f;
    let bias = u64::from_ne_bytes([16 - len as u8; 8]);
    let outside = words.iter().fold(0, |flags, &word| {
        flags | ((word & LOW) + bias) | (((word >> 4) & LOW) + bias)
    });
    ensure!(
        outside & 0x1010_1010_1010_1010 == 0,
        "invalid packed block index"
    );
    Ok(())
}

/// N is the number of encodable indices, including any unused codes.
/// A single unused code raises the sum above the maximum possible count.
fn aligned<const N: usize>(words: &[u64], hits: &[bool]) -> Result<i64> {
    let bits = N.ilog2() as usize;
    let per = 64 / bits;
    let mut table = [4097u32; N];
    for (slot, &hit) in table.iter_mut().zip(hits) {
        *slot = u32::from(hit);
    }
    let mut total = 0;
    let (full, tail) = words.split_at(4096 / per);
    for &word in full {
        for i in 0..per {
            total += table[((word >> (i * bits)) as usize) & (N - 1)];
        }
    }
    if let [last] = tail {
        for i in 0..4096 % per {
            total += table[((last >> (i * bits)) as usize) & (N - 1)];
        }
    }
    ensure!(total <= 4096, "invalid packed block index");
    Ok(total.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::pack;

    #[test]
    fn totals_reject_out_of_range_ids_including_constant_queries() -> Result<()> {
        for bits in 4..=12 {
            let len = (1 << bits) - 1;
            let palette = vec![(); len];
            for padded in [false, true] {
                let mut ids: [u16; 4096] = std::array::from_fn(|i| ((i * 37 + 17) % len) as u16);
                let all = vec![true; len];
                let none = vec![false; len];
                let mixed: Vec<_> = (0..len).map(|i| i % 5 == 1).collect();
                let mut words = pack(&ids, bits, padded);
                if padded && 64 % bits != 0 {
                    // Unused bits, including complete slots at the end, are not indices.
                    let per = 64 / bits;
                    for (i, word) in words.iter_mut().enumerate() {
                        let used = (4096 - i * per).min(per) * bits;
                        *word |= -1i64 << used;
                    }
                }
                let view = States::from_arrays(&palette, Some(&words))?;
                assert_eq!(view.count(&all)?, 4096);
                assert_eq!(view.count(&none)?, 0);
                let expected = ids.iter().filter(|&&v| mixed[usize::from(v)]).count();
                assert_eq!(view.count(&mixed)?, expected as i64);
                for i in [1, 2, 7, 8, 11, 12, 15, 16, 17, 2048, 4095] {
                    let valid = ids[i];
                    ids[i] = len as u16;
                    let invalid = pack(&ids, bits, padded);
                    let bad = States::from_arrays(&palette, Some(&invalid))?;
                    for hits in [&all, &none, &mixed] {
                        assert!(
                            bad.count(hits).is_err(),
                            "bits={bits}, padded={padded}, id={i}"
                        );
                    }
                    ids[i] = valid;
                }
            }
        }
        Ok(())
    }

    #[test]
    fn single_palette_match_counts_both_lanes_and_checks_unused_codes() -> Result<()> {
        for size in 2..=16 {
            let palette = vec![(); size];
            for target in 0..size {
                let mut hits = vec![false; size];
                hits[target] = true;
                let mut ids = [target as u16; 4096];
                let packed = pack(&ids, 4, true);
                let view = States::from_arrays(&palette, Some(&packed))?;
                assert_eq!(view.count(&hits)?, 4096);

                for (i, id) in ids.iter_mut().enumerate() {
                    *id = ((i * 17 + i / 16 + i / 1024) % size) as u16;
                }
                let expected = ids.iter().filter(|&&v| usize::from(v) == target).count();
                let packed = pack(&ids, 4, false);
                let view = States::from_arrays(&palette, Some(&packed))?;
                assert_eq!(view.count(&hits)?, expected as i64, "{size} {target}");

                if size < 16 {
                    for slot in [1, 15, 16, 1023, 1024, 2047, 3072, 4095] {
                        let valid = ids[slot];
                        ids[slot] = size as u16;
                        let bad = pack(&ids, 4, false);
                        let view = States::from_arrays(&palette, Some(&bad))?;
                        assert!(view.count(&hits).is_err(), "{size} {target} {slot}");
                        ids[slot] = valid;
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn nibble_validation_checks_each_position_at_every_palette_size() -> Result<()> {
        for size in 1..=16 {
            let palette = vec![(); size];
            let valid = i64::from_ne_bytes([(size as u8 - 1) * 17; 8]);
            let mut words = [valid; 256];
            let hits = vec![true; size];
            let view = States::from_arrays(&palette, Some(&words))?;
            assert_eq!(view.count(&hits)?, 4096);
            if size == 16 {
                continue;
            }
            for slot in 0..16 {
                let shift = 4 * slot;
                words[253] = (valid & !(15 << shift)) | ((size as i64) << shift);
                let invalid = States::from_arrays(&palette, Some(&words))?;
                assert!(invalid.count(&hits).is_err(), "size={size}, slot={slot}");
            }
        }
        Ok(())
    }
}
