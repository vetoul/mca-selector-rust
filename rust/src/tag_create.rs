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
    /// For new fields the value has no imported list declarations. Pasted
    /// subtrees use the graft path instead so their metadata survives.
    pub(super) fn add_field(
        &mut self,
        layer: &str,
        parent: &[String],
        name: &str,
        build: impl FnOnce() -> Result<Value>,
    ) -> Result<usize> {
        ensure!(parent.len() < 96, TagInputError::TooDeep);
        ensure!(
            name.len() <= u16::MAX as usize
                && cesu8::to_java_cesu8(name).len() <= u16::MAX as usize,
            ScalarError::StringLength
        );
        let count = match self.get(layer, parent)?.as_ref() {
            Value::Compound(fields) => {
                ensure!(
                    !name.is_empty() && !fields.contains_key(name),
                    TagInputError::Name
                );
                fields.len()
            }
            _ => bail!("select a compound"),
        };
        // Defer allocating a potentially large array until the name is valid.
        let value = build()?;
        let layer = self.layer_mut(layer)?;
        let bytes = nbt_wire::append_field(layer.bytes(), parent, name, &value)?;
        let mut decoded = fastnbt::from_bytes::<Value>(&bytes)?;
        super::validate(&decoded, 0)?;
        let Value::Compound(fields) = super::container_mut(&mut decoded, parent)? else {
            bail!("compound changed type");
        };
        ensure!(
            fields.len() == count + 1
                && fields
                    .get(name)
                    .is_some_and(|v| nbt_wire::same_tags(v, &value)),
            "new field did not round-trip"
        );
        let row = fields.keys().filter(|key| key.as_str() < name).count();
        layer.bytes = bytes;
        layer.value = std::sync::Arc::new(decoded);
        Ok(row)
    }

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
        if target.suggested_name.is_some() {
            ensure!(after.is_none(), "named tags are sorted by key");
            return self.add_field(layer, parent, tag.name, || target.value(tag));
        }
        let name = tag.name;
        let value = target.value(tag)?;
        self.insert_item(layer, parent, after, name, value, None)
    }
}
