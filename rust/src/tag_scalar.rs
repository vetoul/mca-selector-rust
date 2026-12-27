//! Type-preserving input for the desktop editor. SNBT replacements continue
//! to use Mutation::Set and can explicitly change a compound field's type.
use super::*;
use crate::nbt_wire::{same_tags, scalar_payload};
use fastnbt::Tag;

#[derive(Debug, Clone, Copy)]
pub enum ScalarError {
    Integer(i64, i64),
    Decimal(&'static str),
    StringLength,
}

impl std::fmt::Display for ScalarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Integer(min, max) => write!(f, "expected an integer in {min}..={max}"),
            Self::Decimal(kind) => write!(f, "expected a {kind} value"),
            Self::StringLength => f.write_str("NBT string exceeds 65535 modified UTF-8 bytes"),
        }
    }
}

impl std::error::Error for ScalarError {}

pub(super) fn parse_like(current: &Value, text: &str) -> Result<Value> {
    let raw = text.trim();
    let decimal = || ScalarError::Decimal(kind(current));
    let digits = |suffix: [char; 2]| raw.strip_suffix(suffix).unwrap_or(raw);
    Ok(match current {
        Value::String(_) => {
            // Java strings count a NUL as two bytes and non-BMP characters as six.
            let limit = u16::MAX as usize;
            ensure!(
                text.len() <= limit && cesu8::to_java_cesu8(text).len() <= limit,
                ScalarError::StringLength
            );
            Value::String(text.to_owned())
        }
        Value::Byte(_) => Value::Byte(
            digits(['b', 'B'])
                .parse()
                .context(ScalarError::Integer(i8::MIN.into(), i8::MAX.into()))?,
        ),
        Value::Short(_) => Value::Short(
            digits(['s', 'S'])
                .parse()
                .context(ScalarError::Integer(i16::MIN.into(), i16::MAX.into()))?,
        ),
        Value::Int(_) => Value::Int(
            raw.parse()
                .context(ScalarError::Integer(i32::MIN.into(), i32::MAX.into()))?,
        ),
        Value::Long(_) => Value::Long(
            digits(['l', 'L'])
                .parse()
                .context(ScalarError::Integer(i64::MIN, i64::MAX))?,
        ),
        Value::Float(old) => {
            let number = digits(['f', 'F']);
            let value = number.parse::<f32>().with_context(decimal)?;
            ensure!(value.is_finite() || special(number), decimal());
            Value::Float(if value.is_nan() && old.is_nan() {
                *old
            } else {
                value
            })
        }
        Value::Double(old) => {
            let number = digits(['d', 'D']);
            let value = number.parse::<f64>().with_context(decimal)?;
            ensure!(value.is_finite() || special(number), decimal());
            Value::Double(if value.is_nan() && old.is_nan() {
                *old
            } else {
                value
            })
        }
        _ => bail!("select a scalar value"),
    })
}

fn special(number: &str) -> bool {
    matches!(
        number.strip_prefix(['+', '-']).unwrap_or(number),
        "Infinity" | "NaN"
    )
}

impl Document {
    /// Replace a scalar in a compound or list. With Some(name), add a sibling
    /// of the selected type instead. The name is ignored for a list append.
    pub fn change_scalar(
        &mut self,
        layer: &str,
        path: &[String],
        text: &str,
        insert_as: Option<&str>,
    ) -> Result<()> {
        let (_, parent) = path.split_last().context("select a tag")?;
        // Validate before copying what may be a very large layer. Array elements
        // are synthesized by child() and must go through the dedicated array API.
        let Cow::Borrowed(current) = self.get(layer, path)? else {
            bail!("use an array edit for an array element");
        };
        let value = parse_like(current, text)?;
        if let Some(name) = insert_as {
            return self.modify(layer, |root| {
                insert_child(container_mut(root, parent)?, parent, name, || Ok(value))
            });
        }

        let layer = self.layer_mut(layer)?;
        let bytes = patch_scalar(layer.bytes(), path, &value)?;
        let mut decoded = fastnbt::from_bytes::<Value>(&bytes)?;
        ensure!(
            same_tags(container_mut(&mut decoded, path)?, &value),
            "edited scalar did not round-trip"
        );
        layer.bytes = bytes;
        layer.value = Arc::new(decoded);
        Ok(())
    }
}

/// The path and the tag type stay fixed. Only a string can grow or shrink.
/// Keep the name, list headers, key order and every sibling byte untouched.
fn patch_scalar(input: &[u8], path: &[String], value: &Value) -> Result<Arc<[u8]>> {
    let replace = |tag, payload: &[u8]| -> Result<Arc<[u8]>> {
        let span = scalar_payload(input, path, tag)?;
        if span.len() == payload.len() {
            let mut bytes = Arc::<[u8]>::from(input);
            Arc::get_mut(&mut bytes).unwrap()[span].copy_from_slice(payload);
            return Ok(bytes);
        }
        ensure!(tag == Tag::String, "numeric width changed");
        let len = input.len() - span.len() + payload.len();
        ensure!(len <= crate::region::LIMIT, "edited NBT exceeds 32 MiB");
        // Bulk slice copies avoid walking the rest of a large record a byte
        // at a time when a string grows. Allocate the shared buffer directly.
        let mut bytes = Arc::<[u8]>::from_iter(std::iter::repeat_n(0, len));
        let dest = Arc::get_mut(&mut bytes).unwrap();
        let end = span.start + payload.len();
        dest[..span.start].copy_from_slice(&input[..span.start]);
        dest[span.start..end].copy_from_slice(payload);
        dest[end..].copy_from_slice(&input[span.end..]);
        Ok(bytes)
    };
    match value {
        Value::Byte(v) => replace(Tag::Byte, &v.to_be_bytes()),
        Value::Short(v) => replace(Tag::Short, &v.to_be_bytes()),
        Value::Int(v) => replace(Tag::Int, &v.to_be_bytes()),
        Value::Long(v) => replace(Tag::Long, &v.to_be_bytes()),
        Value::Float(v) => replace(Tag::Float, &v.to_be_bytes()),
        Value::Double(v) => replace(Tag::Double, &v.to_be_bytes()),
        Value::String(v) => {
            let data = cesu8::to_java_cesu8(v);
            let len = u16::try_from(data.len()).context(ScalarError::StringLength)?;
            let mut payload = Vec::with_capacity(data.len() + 2);
            payload.extend(len.to_be_bytes());
            payload.extend_from_slice(&data);
            replace(Tag::String, &payload)
        }
        _ => bail!("select a scalar value"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_input_keeps_width_and_rejects_overflow() -> Result<()> {
        use Value::*;
        for (old, text, expected) in [
            (Byte(0), "+001", Byte(1)),
            (Byte(0), "-128", Byte(i8::MIN)),
            (Byte(0), "127", Byte(i8::MAX)),
            (Short(0), "2", Short(2)),
            (Short(0), "-32768", Short(i16::MIN)),
            (Short(0), "32767", Short(i16::MAX)),
            (Int(0), "+000123", Int(123)),
            (Int(0), "-2147483648", Int(i32::MIN)),
            (Int(0), "2147483647", Int(i32::MAX)),
            (Long(0), "2", Long(2)),
            (Long(0), "-9223372036854775808", Long(i64::MIN)),
            (Long(0), "9223372036854775807", Long(i64::MAX)),
            (Byte(0), "1B", Byte(1)),
            (Short(0), "2s", Short(2)),
            (Long(0), "-12L", Long(-12)),
            (Float(0.), "1.5F", Float(1.5)),
            (Double(0.), "+9.5e-1d", Double(0.95)),
        ] {
            assert_eq!(parse_like(&old, text)?, expected);
        }
        for (old, min, max, wrong) in [
            (Byte(0), "-129", "128", "1s"),
            (Short(0), "-32769", "32768", "1L"),
            (Int(0), "-2147483649", "2147483648", "1b"),
            (Long(0), "-9223372036854775809", "9223372036854775808", "1d"),
        ] {
            for bad in [min, max, wrong, "1.5", "1e3", "true", "", "3 4"] {
                assert!(parse_like(&old, bad).is_err(), "{old:?} {bad}");
            }
        }
        Ok(())
    }

    #[test]
    fn floating_point_edits_keep_signed_zero_and_nan_bits() -> Result<()> {
        for raw in [
            "+1",
            "-0.0",
            "-.25",
            "1e-3",
            "-.32E+2",
            "NaN",
            "Infinity",
            "-Infinity",
            "3.5E-36",
        ] {
            let Value::Float(f) = parse_like(&Value::Float(0.), raw)? else {
                panic!()
            };
            let Value::Double(d) = parse_like(&Value::Double(0.), raw)? else {
                panic!()
            };
            assert_eq!(f.to_bits(), raw.parse::<f32>()?.to_bits());
            assert_eq!(d.to_bits(), raw.parse::<f64>()?.to_bits());
        }
        for bad in ["", "1z", "[1,2]", "1 2", "1e999", "-1e999", "1b"] {
            assert!(parse_like(&Value::Float(0.), bad).is_err());
            assert!(parse_like(&Value::Double(0.), bad).is_err());
        }
        let old = Value::Float(f32::from_bits(0xffc0_1234));
        let Value::Float(f) = parse_like(&old, "NaN")? else {
            panic!()
        };
        assert_eq!(f.to_bits(), 0xffc0_1234);
        let old = Value::Double(f64::from_bits(0x7ff8_0000_0000_1234));
        let Value::Double(d) = parse_like(&old, "NaN")? else {
            panic!()
        };
        assert_eq!(d.to_bits(), 0x7ff8_0000_0000_1234);
        Ok(())
    }

    #[test]
    fn strings_are_literal_and_limited_by_wire_length() -> Result<()> {
        let original = Value::String("test".into());
        for raw in [
            "",
            "true",
            "123",
            "1b",
            "  x  ",
            "\"literal\"",
            "[1,2]",
            "{x:3}",
            "地图",
            "a\\b",
            "it's",
            "\0🌍",
        ] {
            assert_eq!(parse_like(&original, raw)?, Value::String(raw.to_owned()));
        }
        for (text, width) in [("a", 1), ("\0", 2), ("地", 3), ("🌍", 6)] {
            let mut max = text.repeat(65535 / width);
            max.push_str(&"a".repeat(65535 % width));
            assert!(parse_like(&original, &max).is_ok());
            max.push('a');
            assert!(matches!(
                parse_like(&original, &max).unwrap_err().downcast_ref(),
                Some(ScalarError::StringLength)
            ));
        }
        Ok(())
    }
}
