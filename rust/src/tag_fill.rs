//! Fixed-width edits can replace the array payload without rewriting any
//! sibling tags. Decode the patched record before committing it to history.
use super::{Document, Packing, container_mut, parse};
use crate::nbt_wire::array_payload;
use anyhow::{Result, bail, ensure};
use fastnbt::{Tag, Value};
use std::{
    ops::{DerefMut, Range},
    sync::Arc,
};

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
        let current = self.get(layer, path)?;
        let edited = match fill {
            ArrayFill::Packed(layout, value) => {
                let Value::LongArray(words) = current.as_ref() else {
                    bail!("Bit fields require a long array");
                };
                ensure!(end <= layout.count(words), "Index out of range");
                ensure!(
                    value <= layout.max_value(),
                    "Value must be in the range 0 to {}",
                    layout.max_value()
                );
                let mut words = words.clone();
                for range in ranges {
                    layout.fill(&mut words, range.clone(), value)?;
                }
                Value::LongArray(words)
            }
            ArrayFill::Raw(text) => match (current.as_ref(), parse(text)?) {
                (Value::ByteArray(a), Value::Byte(n)) => Value::ByteArray(filled(a, ranges, n)?),
                (Value::IntArray(a), Value::Int(n)) => Value::IntArray(filled(a, ranges, n)?),
                (Value::LongArray(a), Value::Long(n)) => Value::LongArray(filled(a, ranges, n)?),
                (Value::ByteArray(_), _) => bail!("expected a byte such as 1b"),
                (Value::IntArray(_), _) => bail!("expected an integer"),
                (Value::LongArray(_), _) => bail!("expected a long such as 1L"),
                _ => bail!("Expected a numeric array"),
            },
        };
        self.commit_array(layer, path, edited)
    }

    /// Array fills and row moves leave the length and element width unchanged.
    /// Patch only the matching payload and check it before replacing either view.
    pub(super) fn commit_array(
        &mut self,
        layer: &str,
        path: &[String],
        edited: Value,
    ) -> Result<()> {
        let layer = self.layer_mut(layer)?;
        let input = layer.bytes();
        let bytes = match &edited {
            Value::ByteArray(a) => patch(input, path, Tag::ByteArray, a, i8::to_be_bytes)?,
            Value::IntArray(a) => patch(input, path, Tag::IntArray, a, i32::to_be_bytes)?,
            Value::LongArray(a) => patch(input, path, Tag::LongArray, a, i64::to_be_bytes)?,
            _ => bail!("Expected a numeric array"),
        };
        let mut value = fastnbt::from_bytes::<Value>(&bytes)?;
        ensure!(
            container_mut(&mut value, path)? == &edited,
            "edited array did not round-trip"
        );
        layer.edited = Some(bytes);
        layer.value = Arc::new(value);
        Ok(())
    }
}

fn filled<T: Copy, A: Clone + DerefMut<Target = [T]>>(
    items: &A,
    ranges: &[Range<usize>],
    value: T,
) -> Result<A> {
    ensure!(
        ranges.last().is_some_and(|r| r.end <= items.len()),
        "Index out of range"
    );
    let mut edited = items.clone();
    for range in ranges {
        edited[range.clone()].fill(value);
    }
    Ok(edited)
}

fn patch<T: Copy, const N: usize>(
    input: &[u8],
    path: &[String],
    tag: Tag,
    values: &[T],
    be: impl Fn(T) -> [u8; N],
) -> Result<Arc<[u8]>> {
    let span = array_payload(input, path, tag, values.len())?;
    ensure!(
        span.len() == std::mem::size_of_val(values) && N == std::mem::size_of::<T>(),
        "array width mismatch"
    );
    let mut bytes = Arc::<[u8]>::from(input);
    let payload = &mut Arc::get_mut(&mut bytes).unwrap()[span];
    for (dst, &value) in payload.as_chunks_mut::<N>().0.iter_mut().zip(values) {
        *dst = be(value);
    }
    Ok(bytes)
}
