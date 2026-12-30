//! Unsigned, least-significant-bit-first fields in NBT long arrays.
//! The two Minecraft layouts differ only in how they advance to the next word.
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packing {
    bits: usize,
    overlap: bool,
}

impl Packing {
    pub fn new(bits: usize, overlap: bool) -> Result<Self> {
        ensure!((1..=64).contains(&bits), "Enter a width between 1 and 64");
        Ok(Self { bits, overlap })
    }

    pub fn bits(self) -> usize {
        self.bits
    }
    pub fn overlap(self) -> bool {
        self.overlap
    }

    /// Count complete fields only. Leave any unused high bits untouched.
    pub fn count(self, words: &[i64]) -> usize {
        if self.overlap {
            words.len() * 64 / self.bits
        } else {
            words.len() * (64 / self.bits)
        }
    }

    pub fn max_value(self) -> u64 {
        u64::MAX >> (64 - self.bits)
    }

    fn address(self, words: &[i64], index: usize) -> Result<(usize, usize)> {
        ensure!(index < self.count(words), "Field index out of bounds");
        let bit = self.start_bit(index);
        Ok((bit / 64, bit % 64))
    }

    fn start_bit(self, index: usize) -> usize {
        if self.overlap {
            self.bits * index
        } else {
            let per_word = 64 / self.bits;
            index / per_word * 64 + index % per_word * self.bits
        }
    }

    /// Words touched by a nonempty range of already validated fields.
    /// The last field can straddle the end of its starting word.
    pub(crate) fn word_range(self, indices: std::ops::Range<usize>) -> std::ops::Range<usize> {
        let end = self.start_bit(indices.end - 1) + self.bits;
        self.start_bit(indices.start) / 64..end.div_ceil(64)
    }

    /// Absolute bit positions in the original array, starting at the low
    /// bit of word zero. Padding is never included in a field's range.
    pub fn bit_range(self, words: &[i64], index: usize) -> Result<std::ops::Range<usize>> {
        let (word, shift) = self.address(words, index)?;
        let start = word * 64 + shift;
        Ok(start..start + self.bits)
    }

    pub fn get(self, words: &[i64], index: usize) -> Result<u64> {
        let (word, shift) = self.address(words, index)?;
        let mut value = (words[word] as u64) >> shift;
        if shift + self.bits > 64 {
            value |= (words[word + 1] as u64) << (64 - shift);
        }
        Ok(value & self.max_value())
    }

    pub(crate) fn set(self, words: &mut [i64], index: usize, value: u64) -> Result<()> {
        let (word, shift) = self.address(words, index)?;
        let mask = self.max_value();
        ensure!(value <= mask, "Value must be in the range 0 to {mask}");
        words[word] = ((words[word] as u64 & !(mask << shift)) | (value << shift)) as i64;
        if shift + self.bits > 64 {
            let low = 64 - shift;
            words[word + 1] = ((words[word + 1] as u64 & !(mask >> low)) | (value >> low)) as i64;
        }
        Ok(())
    }

    /// Fill aligned groups a word at a time, keeping the other fields at
    /// the edges and all high padding bits intact. In overlapping mode
    /// exactly 64 consecutive fields occupy a whole number of words.
    pub(crate) fn fill(
        &self,
        words: &mut [i64],
        indices: std::ops::Range<usize>,
        value: u64,
    ) -> Result<()> {
        ensure!(
            indices.start < indices.end && indices.end <= self.count(words),
            "Field index out of bounds"
        );
        ensure!(
            value <= self.max_value(),
            "Value must be in the range 0 to {}",
            self.max_value()
        );
        let (fields, stride) = if self.overlap {
            (64, self.bits)
        } else {
            (64 / self.bits, 1)
        };
        let first = indices.start.div_ceil(fields);
        let last = indices.end / fields;
        if first >= last || indices.len() < 2 * fields {
            for i in indices {
                self.set(words, i, value)?;
            }
            return Ok(());
        }
        for i in (indices.start..first * fields).chain(last * fields..indices.end) {
            self.set(words, i, value)?;
        }
        let mut pattern = [0i64; 64];
        for i in 0..fields {
            self.set(&mut pattern[..stride], i, value)?;
        }
        let full = &mut words[first * stride..last * stride];
        if self.overlap {
            for group in full.chunks_exact_mut(stride) {
                group.copy_from_slice(&pattern[..stride]);
            }
        } else {
            let mask = (u64::MAX >> (64 - fields * self.bits)) as i64;
            for word in full {
                *word = (*word & !mask) | pattern[0];
            }
        }
        Ok(())
    }

    pub fn parse(self, text: &str) -> Result<u64> {
        let value = text
            .trim()
            .parse::<u64>()
            .context("Enter an unsigned decimal integer")?;
        ensure!(
            value <= self.max_value(),
            "Value must be in the range 0 to {}",
            self.max_value()
        );
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reported_ranges_match_every_bit_changed_by_a_field_write() -> Result<()> {
        let mut words = [0i64; 3];
        for overlap in [true, false] {
            for width in 1..=64 {
                let layout = Packing::new(width, overlap)?;
                let count = layout.count(&words);
                assert!(layout.bit_range(&words, count).is_err());
                for i in 0..count {
                    words.fill(0);
                    layout.set(&mut words, i, layout.max_value())?;
                    let span = layout.bit_range(&words, i)?;
                    assert_eq!(span.len(), width);
                    for k in 0..words.len() * 64 {
                        assert_eq!(
                            words[k / 64] & (1 << (k % 64)) != 0,
                            span.contains(&k),
                            "width={width}, overlap={overlap}, field={i}, bit={k}"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn spare_bits_at_the_end_never_shift_an_earlier_field() -> Result<()> {
        let layout = Packing::new(5, true)?;
        // Three words store 38 fields plus two spare bits. Rows 19 and
        // 37 start at absolute bits 95 and 185, even with that remainder.
        let mut words = [0, 0, i64::MIN];
        assert_eq!(layout.count(&words), 38);
        layout.set(&mut words, 19, 31)?;
        layout.set(&mut words, 37, 31)?;
        assert_eq!(words, [0, 31 << 31, i64::MIN | (31 << 57)]);
        assert_eq!(layout.get(&words, 19)?, 31);
        assert_eq!(layout.get(&words, 37)?, 31);
        Ok(())
    }

    #[test]
    fn ranges_preserve_padding_and_match_single_field_writes() -> Result<()> {
        let source: Vec<_> = (0..259)
            .map(|n: i64| n.wrapping_mul(-0x6172_fea1_a321_45c9))
            .collect();
        for bits in 1..=64 {
            for overlap in [true, false] {
                let layout = Packing::new(bits, overlap)?;
                let n = layout.count(&source);
                for (range, value) in [
                    (0..n, 0),
                    (13..n - 11, layout.max_value()),
                    (1..n / 2, layout.max_value() / 3),
                    (17..21, 1),
                ] {
                    let mut expected = source.clone();
                    for i in range.clone() {
                        layout.set(&mut expected, i, value)?;
                    }
                    let mut actual = source.clone();
                    layout.fill(&mut actual, range.clone(), value)?;
                    assert_eq!(actual, expected, "{layout:?} {range:?}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn every_width_agrees_with_individual_bits_and_preserves_other_fields() -> Result<()> {
        let base = [i64::MIN, -1, 0x123456789abcdef, 0, -123456789];
        for bits in 1..=64 {
            for overlap in [false, true] {
                let layout = Packing::new(bits, overlap)?;
                let mut offset = 0;
                let mut index = 0;
                while offset + bits <= base.len() * 64 {
                    if !overlap && offset % 64 + bits > 64 {
                        offset += 64 - offset % 64;
                        continue;
                    }
                    let mut expected = 0;
                    let mut inverted = base;
                    for n in 0..bits {
                        let pos = n + offset;
                        let bit = 1_i64 << (pos % 64);
                        expected |= u64::from(base[pos / 64] & bit != 0) << n;
                        inverted[pos / 64] ^= bit;
                    }
                    assert_eq!(layout.get(&base, index)?, expected);
                    let mut actual = base;
                    layout.set(&mut actual, index, expected ^ layout.max_value())?;
                    assert_eq!(actual, inverted, "{layout:?} field {index}");
                    offset += bits;
                    index += 1;
                }
                assert_eq!(layout.count(&base), index);
                assert!(layout.get(&base, index).is_err());
                assert!(layout.get(&[], 0).is_err());
                assert!(layout.get(&base, usize::MAX).is_err());
            }
        }
        Ok(())
    }
}
