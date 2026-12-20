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
        Ok(if self.overlap {
            let bit = self.bits * index;
            (bit / 64, bit % 64)
        } else {
            let per_word = 64 / self.bits;
            (index / per_word, index % per_word * self.bits)
        })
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
