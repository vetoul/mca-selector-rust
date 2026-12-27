//! Typed insertion for the tree editor. Keep NBT type declarations separate
//! from user input, especially for empty lists and strings that resemble SNBT.
use super::{Document, ScalarError, TagInputError, clipboard, scalar, tag_type};
use crate::{nbt_wire, region::LIMIT};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::{ByteArray, IntArray, LongArray, Tag, Value};

pub struct NewTag<'a> {
    pub kind: Tag,
    pub name: &'a str,
    /// A scalar literal, verbatim string or the length of a zero-filled array.
    pub input: &'a str,
}

pub struct TagTarget {
    /// Compound fields need a name. Indexed items are anonymous.
    pub suggested_name: Option<String>,
    /// None for compounds and lists with no declared type.
    pub required: Option<Tag>,
    remaining: usize,
}

impl TagTarget {
    pub fn array_limit(&self, tag: Tag, name: &str) -> Option<usize> {
        let width = match tag {
            Tag::ByteArray => 1,
            Tag::IntArray => 4,
            Tag::LongArray => 8,
            _ => return None,
        };
        // Every array stores a signed 32-bit count. Only named entries
        // add a tag byte and a length-prefixed modified UTF-8 key.
        let header = if self.suggested_name.is_some() {
            7 + cesu8::to_java_cesu8(name).len()
        } else {
            4
        };
        Some(self.remaining.saturating_sub(header) / width)
    }

    fn value(&self, tag: NewTag<'_>) -> Result<Value> {
        ensure!(
            self.required.is_none_or(|t| t == tag.kind),
            TagInputError::MixedList
        );
        let number = |v| scalar::parse_like(&v, tag.input);
        let length = || {
            let max = self
                .array_limit(tag.kind, tag.name)
                .context("expected array type")?;
            tag.input
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|&n| n <= max)
                .with_context(|| ScalarError::Integer(0, max as i64))
        };
        Ok(match tag.kind {
            Tag::Byte => number(Value::Byte(0))?,
            Tag::Short => number(Value::Short(0))?,
            Tag::Int => number(Value::Int(0))?,
            Tag::Long => number(Value::Long(0))?,
            Tag::Float => number(Value::Float(0.0))?,
            Tag::Double => number(Value::Double(0.0))?,
            Tag::String => scalar::parse_like(&Value::String(String::new()), tag.input)?,
            Tag::ByteArray => Value::ByteArray(ByteArray::new(vec![0; length()?])),
            Tag::IntArray => Value::IntArray(IntArray::new(vec![0; length()?])),
            Tag::LongArray => Value::LongArray(LongArray::new(vec![0; length()?])),
            Tag::List => Value::List(Vec::new()),
            Tag::Compound => Value::Compound(Default::default()),
            Tag::End => bail!("End cannot be inserted as a tag"),
        })
    }
}

impl Document {
    /// Determine the available choices once when the picker opens. A typed
    /// empty list has no decoded item to inspect, so consult the wire header.
    pub fn tag_target(&self, layer: &str, parent: &[String]) -> Result<TagTarget> {
        let container = self.get(layer, parent)?;
        let bytes = self
            .layers
            .iter()
            .find(|l| l.name == layer)
            .context("layer absent")?
            .bytes();
        let mut suggested_name = None;
        let required = match container.as_ref() {
            Value::Compound(map) => {
                suggested_name = Some(clipboard::unique_name(map, "Unknown"));
                None
            }
            Value::List(items) => match items.first() {
                Some(v) => Some(tag_type(v)),
                None => nbt_wire::list_element_type(bytes, parent)?,
            },
            Value::ByteArray(_) => Some(Tag::Byte),
            Value::IntArray(_) => Some(Tag::Int),
            Value::LongArray(_) => Some(Tag::Long),
            _ => bail!("select a container"),
        };
        Ok(TagTarget {
            suggested_name,
            required,
            remaining: LIMIT.saturating_sub(bytes.len()),
        })
    }

    /// Validate against the current document even if the UI already checked
    /// the destination. The clipboard may generate suffixes, typed names must
    /// be accepted exactly or rejected without a change.
    pub fn create_tag(
        &mut self,
        layer: &str,
        parent: &[String],
        after: Option<usize>,
        tag: NewTag<'_>,
    ) -> Result<usize> {
        ensure!(parent.len() < 96, TagInputError::TooDeep);
        let target = self.tag_target(layer, parent)?;
        if let Value::Compound(map) = self.get(layer, parent)?.as_ref() {
            ensure!(
                !tag.name.is_empty() && !map.contains_key(tag.name),
                TagInputError::Name
            );
            ensure!(
                tag.name.len() <= u16::MAX as usize
                    && cesu8::to_java_cesu8(tag.name).len() <= u16::MAX as usize,
                ScalarError::StringLength
            );
        }
        let name = tag.name;
        let value = target.value(tag)?;
        self.insert_item(layer, parent, after, name, value, None)
    }
}
