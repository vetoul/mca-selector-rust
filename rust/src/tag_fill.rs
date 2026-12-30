//! Fixed-width edits leave all NBT headers unchanged. Patch affected words
//! in a private revision, then read back the entire array before committing.
use super::{Document, Packing, array_len, container_mut, parse, tag_type};
use crate::nbt_wire::array_payload;
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::{ops::Range, sync::Arc};

pub enum ArrayFill<'a> {
    Raw(&'a str),
    Packed(Packing, u64),
}

impl Document {
    /// Ranges are zero-based, ordered and end-exclusive. For packed arrays
    /// they address logical fields rather than the underlying signed words.
    pub fn fill_array(
        &mut self,
        layer: &str,
        path: &[String],
        ranges: &[Range<usize>],
        fill: ArrayFill<'_>,
    ) -> Result<()> {
        ensure!(!ranges.is_empty(), "Choose a row first");
        let mut end = 0;
        for range in ranges {
            ensure!(
                range.start >= end && !range.is_empty(),
                "Invalid array selection"
            );
            end = range.end;
        }
        let rows = ranges.iter().cloned();
        match fill {
            ArrayFill::Packed(layout, value) => {
                let spans = rows.map(|range| layout.word_range(range));
                self.patch_array(layer, path, spans, |array| {
                    let Value::LongArray(words) = array else {
                        bail!("Bit fields require a long array");
                    };
                    ensure!(end <= layout.count(words), "Index out of range");
                    for range in ranges {
                        layout.fill(words, range.clone(), value)?;
                    }
                    Ok(())
                })
            }
            ArrayFill::Raw(text) => {
                let number = parse(text)?;
                self.patch_array(layer, path, rows, |array| match (array, number) {
                    (Value::ByteArray(a), Value::Byte(n)) => fill_rows(a, ranges, n),
                    (Value::IntArray(a), Value::Int(n)) => fill_rows(a, ranges, n),
                    (Value::LongArray(a), Value::Long(n)) => fill_rows(a, ranges, n),
                    (Value::ByteArray(_), _) => bail!("expected a byte such as 1b"),
                    (Value::IntArray(_), _) => bail!("expected an integer"),
                    (Value::LongArray(_), _) => bail!("expected a long such as 1L"),
                    _ => bail!("Expected a numeric array"),
                })
            }
        }
    }

    pub(super) fn swap_array(
        &mut self,
        layer: &str,
        path: &[String],
        i: usize,
        j: usize,
    ) -> Result<()> {
        self.patch_array(layer, path, [i..i + 1, j..j + 1], |array| {
            match array {
                Value::ByteArray(a) => a.swap(i, j),
                Value::IntArray(a) => a.swap(i, j),
                Value::LongArray(a) => a.swap(i, j),
                _ => bail!("Expected a numeric array"),
            }
            Ok(())
        })
    }

    /// The layer already owns a decoded tree. Clone it once for the new
    /// revision instead of allocating a separate edited array and parsing
    /// unrelated sibling tags again. Neither view changes on failure.
    pub(super) fn patch_array(
        &mut self,
        layer: &str,
        path: &[String],
        spans: impl IntoIterator<Item = Range<usize>>,
        edit: impl FnOnce(&mut Value) -> Result<()>,
    ) -> Result<()> {
        let original = self.get(layer, path)?;
        let tag = tag_type(&original);
        let count = array_len(&original).context("Expected a numeric array")?;
        let layer = self.layer_mut(layer)?;
        // Walk the entire input before cloning. Reject ambiguous keys on
        // the path, changed types or counts, deep siblings and trailing data.
        let span = array_payload(layer.bytes(), path, tag, count)?;
        let mut value = layer.value.as_ref().clone();
        let array = container_mut(&mut value, path)?;
        edit(array)?;
        ensure!(
            tag_type(array) == tag && array_len(array) == Some(count),
            "array layout changed"
        );
        let mut bytes = layer.bytes().to_vec();
        let payload = &mut bytes[span];
        match array {
            Value::ByteArray(a) => patch(payload, a, spans, i8::to_be_bytes, i8::from_be_bytes)?,
            Value::IntArray(a) => patch(payload, a, spans, i32::to_be_bytes, i32::from_be_bytes)?,
            Value::LongArray(a) => patch(payload, a, spans, i64::to_be_bytes, i64::from_be_bytes)?,
            _ => bail!("Expected a numeric array"),
        }
        layer.bytes = super::history_bytes(bytes);
        layer.value = Arc::new(value);
        Ok(())
    }
}

fn fill_rows<T: Copy>(items: &mut [T], ranges: &[Range<usize>], value: T) -> Result<()> {
    ensure!(
        ranges.last().is_some_and(|r| r.end <= items.len()),
        "Index out of range"
    );
    for range in ranges {
        items[range.clone()].fill(value);
    }
    Ok(())
}

fn patch<T: Copy + Eq, const N: usize>(
    payload: &mut [u8],
    values: &[T],
    spans: impl IntoIterator<Item = Range<usize>>,
    encode: impl Fn(T) -> [u8; N],
    decode: impl Fn([u8; N]) -> T,
) -> Result<()> {
    ensure!(payload.len() == values.len() * N, "array width mismatch");
    let payload = payload.as_chunks_mut::<N>().0;
    for range in spans {
        ensure!(
            range.start <= range.end && range.end <= values.len(),
            "Index out of range"
        );
        for (dst, &value) in payload[range.clone()].iter_mut().zip(&values[range]) {
            *dst = encode(value);
        }
    }
    // Include unselected words: even an omitted crossing word or a mistaken
    // span must fail the edit rather than leave the two views inconsistent.
    ensure!(
        payload
            .iter()
            .zip(values)
            .all(|(&word, &value)| decode(word) == value),
        "edited array did not round-trip"
    );
    Ok(())
}

#[test]
fn readback_catches_an_omitted_word() {
    let mut bytes = [0u8; 16];
    let error = patch(
        &mut bytes,
        &[i64::MIN, 1],
        std::iter::once(0..1),
        i64::to_be_bytes,
        i64::from_be_bytes,
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "edited array did not round-trip");
}
