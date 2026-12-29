//! Bulk palette reads and writes for section edits. Packing also serves
//! biome grids and heightmaps, which can have fewer than 4,096 entries.
use super::States;
use anyhow::{Context, Result, ensure};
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

// Two four-bit palette indices per byte. Look up the set of indices in
// each word so only words introducing a new state need a position scan.
const BYTE_STATES: [u16; 256] = {
    let mut states = [0; 256];
    let mut i = 0;
    while i < 256 {
        states[i] = (1 << (i & 15)) | (1 << (i >> 4));
        i += 1;
    }
    states
};

// Four-bit sections have the same layout in every Anvil version. Return
// new words only when a used index moves. Even when all valid states have
// been seen, the last word may contain an out-of-range index.
pub(super) fn remap_four(
    words: &[u64; 256],
    remap: &mut [Option<u16>],
    affected: &mut [u64; 64],
    mut resolve: impl FnMut(usize) -> Result<(u16, bool)>,
) -> Result<Option<LongArray>> {
    let mut seen = 0u16;
    let mut changed = [0u8; 16];
    let mut moved = false;
    for &word in words {
        let used = word
            .to_le_bytes()
            .into_iter()
            .fold(0, |set, byte| set | BYTE_STATES[usize::from(byte)]);
        if used & !seen == 0 {
            continue;
        }
        // First-use order determines the output palette and the mapping
        // of preserved NBT list types. Visit low nibbles first.
        for i in 0..16 {
            let old = ((word >> (4 * i)) & 15) as usize;
            let slot = remap.get_mut(old).context("invalid packed block index")?;
            if slot.is_none() {
                let (id, clean) = resolve(old)?;
                debug_assert!(id < 16);
                *slot = Some(id);
                moved |= usize::from(id) != old;
                changed[old] = u8::from(clean);
            }
        }
        seen |= used;
    }

    let cleanup: [u8; 256] = std::array::from_fn(|b| changed[b & 15] | (changed[b >> 4] << 1));
    for (bits, group) in affected.iter_mut().zip(words.as_chunks::<4>().0) {
        *bits = 0;
        for (i, word) in group.iter().enumerate() {
            for (j, byte) in word.to_le_bytes().into_iter().enumerate() {
                *bits |= u64::from(cleanup[usize::from(byte)]) << (16 * i + 2 * j);
            }
        }
    }
    if !moved {
        return Ok(None);
    }
    let mut ids = [0u8; 16];
    for (dst, src) in ids.iter_mut().zip(remap) {
        *dst = src.unwrap_or_default() as u8;
    }
    let pairs: [u8; 256] = std::array::from_fn(|b| ids[b & 15] | (ids[b >> 4] << 4));
    let data = words
        .iter()
        .map(|word| i64::from_le_bytes(word.to_le_bytes().map(|byte| pairs[usize::from(byte)])));
    Ok(Some(LongArray::new(data.collect())))
}

// Every palette entry has one output index and one cleanup decision. Cache
// them together while visiting positions in storage order. The insertion
// order and absence of unused entries must match the general editor.
pub(super) fn remap_plain(
    indices: &mut [u16; 4096],
    remap: &mut [Option<u16>],
    affected: &mut [u64; 64],
    mut resolve: impl FnMut(usize) -> Result<(u16, bool)>,
) -> Result<()> {
    for (word, group) in affected.iter_mut().zip(indices.as_chunks_mut::<64>().0) {
        let mut bits = 0;
        for (bit, slot) in group.iter_mut().enumerate() {
            let old = usize::from(*slot);
            let code = match remap[old] {
                Some(code) => code,
                None => {
                    let (id, changed) = resolve(old)?;
                    // At most 4,096 output states. Use the low bit for the
                    // cleanup mask until we hand the map to the NBT writer.
                    debug_assert!(id < 4096);
                    let code = (id << 1) | u16::from(changed);
                    remap[old] = Some(code);
                    code
                }
            };
            *slot = code >> 1;
            bits |= u64::from(code & 1) << bit;
        }
        *word = bits;
    }
    for id in remap.iter_mut().flatten() {
        *id >>= 1;
    }
    Ok(())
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
    fn four_bit_edits_match_unpacked_order_masks_and_indices() -> Result<()> {
        for size in 1..=16 {
            // Exercise every byte, reordered palettes, unused entries and
            // a new state first encountered at the very last position.
            for used in 1..=size {
                let mut original = std::array::from_fn::<_, 4096, _>(|i| {
                    let n = if i % 2 == 0 { i / 2 } else { i / 32 };
                    (used - 1 - n % used) as u16
                });
                if used < size {
                    original[4095] = (size - 1) as u16;
                }
                let words = pack(&original, 4, false);
                let raw = bytemuck::cast_slice(&words[..]).try_into().unwrap();
                for collapse in [false, true] {
                    let mut visits = Vec::new();
                    let mut map = vec![None; size];
                    let mut masks = [u64::MAX; 64];
                    let rule = |id: usize| {
                        let to = if collapse { id / 3 } else { id };
                        Ok((to as u16, id % 3 == 1))
                    };
                    let packed = remap_four(raw, &mut map, &mut masks, |old| {
                        visits.push(old);
                        rule(old)
                    })?;
                    let mut expected = original;
                    let mut expected_map = vec![None; size];
                    let mut expected_masks = [0; 64];
                    let mut expected_visits = Vec::new();
                    remap_plain(
                        &mut expected,
                        &mut expected_map,
                        &mut expected_masks,
                        |old| {
                            expected_visits.push(old);
                            rule(old)
                        },
                    )?;
                    assert_eq!(visits, expected_visits);
                    assert_eq!(map, expected_map);
                    assert_eq!(masks, expected_masks);
                    assert_eq!(packed.is_none(), original == expected);
                    assert_eq!(
                        packed.unwrap_or_else(|| words.clone()),
                        pack(&expected, 4, true)
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn four_bit_edits_check_late_indices_before_resolving_them() {
        for len in 1..16 {
            for position in [0, 1, 63, 64, 4094, 4095] {
                let mut slots = std::array::from_fn::<_, 4096, _>(|i| (i % len) as u16);
                slots[position] = len as u16;
                let words = pack(&slots, 4, true);
                let err = remap_four(
                    bytemuck::cast_slice(&words[..]).try_into().unwrap(),
                    &mut vec![None; len],
                    &mut [0; 64],
                    |old| {
                        assert!(old < len);
                        Ok((0, true))
                    },
                )
                .unwrap_err();
                assert_eq!(err.to_string(), "invalid packed block index");
            }
        }
    }

    #[test]
    fn plain_remap_visits_each_used_state_once_and_tracks_original_positions() -> Result<()> {
        for len in [2usize, 3, 16, 17, 255, 256, 4095, 4096] {
            let original = std::array::from_fn::<_, 4096, _>(|i| ((i * 7919 + 97) % len) as u16);
            let mut slots = original;
            let mut map = vec![None; len + 1];
            let mut mask = [0; 64];
            let mut visits = Vec::new();
            remap_plain(&mut slots, &mut map, &mut mask, |old| {
                visits.push(old);
                // Include collapsed states and the largest legal index.
                let next = if len == 4096 { 4095 - old } else { old / 2 };
                Ok((next as u16, !old.is_multiple_of(3)))
            })?;
            let mut seen = vec![false; len];
            let mut expected = Vec::new();
            for (i, &source) in original.iter().enumerate() {
                let old = usize::from(source);
                if !std::mem::replace(&mut seen[old], true) {
                    expected.push(old);
                }
                assert_eq!(
                    slots[i],
                    if len == 4096 {
                        4095 - source
                    } else {
                        source / 2
                    }
                );
                assert_eq!(map[old], Some(slots[i]));
                assert_eq!(
                    (mask[i / 64] >> (i % 64)) & 1,
                    u64::from(!source.is_multiple_of(3))
                );
            }
            assert_eq!(visits, expected);
            assert_eq!(map[len], None);
        }
        Ok(())
    }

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
