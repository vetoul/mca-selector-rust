//! Apply one value to any number of disjoint array rows. Only the final
//! layer is encoded, so a partial edit never enters the document history.
use super::{Document, ListEdit, Packing, container_mut, parse};
use anyhow::{Result, bail, ensure};
use fastnbt::Value;
use std::ops::Range;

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
        self.modify(layer, |root| {
            let array = container_mut(root, path)?;
            match fill {
                ArrayFill::Packed(layout, value) => {
                    let Value::LongArray(words) = array else {
                        bail!("Bit fields require a long array");
                    };
                    ensure!(end <= layout.count(words), "Index out of range");
                    for range in ranges {
                        layout.fill(words, range.clone(), value)?;
                    }
                }
                ArrayFill::Raw(text) => match (array, parse(text)?) {
                    (Value::ByteArray(a), Value::Byte(n)) => fill_ranges(a, ranges, n)?,
                    (Value::IntArray(a), Value::Int(n)) => fill_ranges(a, ranges, n)?,
                    (Value::LongArray(a), Value::Long(n)) => fill_ranges(a, ranges, n)?,
                    (Value::ByteArray(_), _) => bail!("expected a byte such as 1b"),
                    (Value::IntArray(_), _) => bail!("expected an integer"),
                    (Value::LongArray(_), _) => bail!("expected a long such as 1L"),
                    _ => bail!("Expected a numeric array"),
                },
            }
            Ok(ListEdit::Unchanged)
        })
    }
}

fn fill_ranges<T: Copy>(items: &mut [T], ranges: &[Range<usize>], value: T) -> Result<()> {
    ensure!(
        ranges.last().is_some_and(|r| r.end <= items.len()),
        "Index out of range"
    );
    for range in ranges {
        items[range.clone()].fill(value);
    }
    Ok(())
}
