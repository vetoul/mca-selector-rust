//! Bulk palette reads and writes for section edits. Packing also serves
//! biome grids and heightmaps, which can have fewer than 4,096 entries.
use super::States;
use anyhow::{Result, ensure};
use fastnbt::LongArray;

impl<T> States<'_, T> {
    // Decode into the remap buffer. A retained wider palette can have
    // fewer entries than its width suggests, so use the validated length.
    pub(super) fn unpack(&self, out: &mut [u16; 4096]) -> Result<()> {
        match self.words.len() {
            0 => out.fill(0),
            256 => unpack_words::<4>(self.words, out),
            342 => unpack_words::<5>(self.words, out),
            410 => unpack_words::<6>(self.words, out),
            456 => unpack_words::<7>(self.words, out),
            512 => unpack_words::<8>(self.words, out),
            586 => unpack_words::<9>(self.words, out),
            683 => unpack_words::<10>(self.words, out),
            // Keep compact cross-word fields and the ambiguous 820-word
            // layout on the shared conic-worldmap decoder.
            _ => {
                for (i, id) in out.iter_mut().enumerate() {
                    *id = self.index(i)? as u16;
                }
                return Ok(());
            }
        }
        ensure!(
            usize::from(out.iter().copied().fold(0, u16::max)) < self.palette.len(),
            "invalid packed block index"
        );
        Ok(())
    }
}

fn unpack_words<const BITS: usize>(words: &[u64], out: &mut [u16; 4096]) {
    for (&word, group) in words.iter().zip(out.chunks_mut(64 / BITS)) {
        for (i, id) in group.iter_mut().enumerate() {
            *id = (word >> (i * BITS)) as u16 & ((1 << BITS) - 1);
        }
    }
}

pub(crate) fn pack(values: &[u16], bits: usize, padded: bool) -> LongArray {
    if padded || 64usize.is_multiple_of(bits) {
        let words = values.chunks(64 / bits).map(|group| {
            group
                .iter()
                .rev()
                .fold(0i64, |word, &id| (word << bits) | i64::from(id))
        });
        return LongArray::new(words.collect());
    }
    let mut data = vec![0u64; (values.len() * bits).div_ceil(64)];
    for (i, &value) in values.iter().enumerate() {
        let pos = i * bits;
        let (w, b) = (pos / 64, pos % 64);
        data[w] |= u64::from(value) << b;
        if b + bits > 64 {
            data[w + 1] |= u64::from(value) >> (64 - b);
        }
    }
    LongArray::new(data.into_iter().map(|v| v as i64).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packing::Packing;

    #[test]
    fn packed_words_match_individual_writes_including_partial_tails() -> Result<()> {
        for bits in 1..=16 {
            let mask = u16::MAX >> (16 - bits);
            let ids: [u16; 4096] =
                std::array::from_fn(|i| (i as u16).wrapping_mul(7919).wrapping_add(97) & mask);
            for padded in [false, true] {
                let layout = Packing::new(bits, !padded)?;
                for n in [0usize, 1, 7, 12, 16, 63, 64, 256, 4095, 4096] {
                    let count = if padded {
                        n.div_ceil(64 / bits)
                    } else {
                        (n * bits).div_ceil(64)
                    };
                    let mut expected = vec![0; count];
                    for (i, &id) in ids[..n].iter().enumerate() {
                        layout.set(&mut expected, i, u64::from(id))?;
                    }
                    assert_eq!(
                        &pack(&ids[..n], bits, padded)[..],
                        expected,
                        "bits={bits}, padded={padded}, n={n}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn bulk_reads_match_conic_and_check_the_last_slot_after_a_palette_shrinks() -> Result<()> {
        let mut out = [u16::MAX; 4096];
        States::from_arrays(&[()], None)?.unpack(&mut out)?;
        assert_eq!(out, [0; 4096]);
        for bits in 4..=12 {
            for padded in [false, true] {
                // Padded 11- and 12-bit arrays share a length. The palette
                // must still distinguish them in the source decoder.
                let size = if padded && bits >= 11 {
                    (1 << bits) - 3
                } else {
                    11
                };
                let palette = vec![(); size];
                let mut ids: [u16; 4096] = std::array::from_fn(|i| ((i * 37 + 3) % size) as u16);
                let mut words = pack(&ids, bits, padded);
                if padded && 64 % bits != 0 {
                    let per = 64 / bits;
                    for (i, word) in words.iter_mut().enumerate() {
                        *word |= -1i64 << ((4096 - i * per).min(per) * bits);
                    }
                }
                let states = States::from_arrays(&palette, Some(&words))?;
                out.fill(u16::MAX);
                states.unpack(&mut out)?;
                assert_eq!(out, ids);
                for (i, &id) in out.iter().enumerate() {
                    assert_eq!(usize::from(id), states.index(i)?);
                }
                ids[4095] = size as u16;
                let invalid = pack(&ids, bits, padded);
                let bad = States::from_arrays(&palette, Some(&invalid))?;
                assert!(bad.index(4095).is_err());
                assert!(bad.unpack(&mut out).is_err());
            }
        }
        Ok(())
    }
}
