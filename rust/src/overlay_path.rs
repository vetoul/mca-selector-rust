//! Read a numeric path without allocating sibling lists or arrays. Visit
//! the entire record even after a match so corrupt siblings still fail.
use super::{CheckedStrings, LIMIT, Walk};
use crate::overlay_data::PathStep;
use anyhow::{Result, ensure};
use fastnbt::Tag;
use std::collections::HashSet;

pub(crate) fn overlay_number(bytes: &[u8], path: &[PathStep], size: bool) -> Result<i64> {
    ensure!(bytes.len() <= LIMIT, "NBT exceeds 32 MiB");
    ensure!(path.len() <= 64, "path exceeds 64 steps");
    let (mut input, _) = Walk::with_strings(bytes, CheckedStrings)?;
    let result = input.path_value(Tag::Compound, path, size)?;
    ensure!(input.bytes.is_empty(), "trailing NBT data");
    Ok(result)
}

impl Walk<'_, CheckedStrings> {
    fn path_value(&mut self, kind: Tag, path: &[PathStep], size: bool) -> Result<i64> {
        match (kind, path.split_first()) {
            (Tag::Compound, Some((PathStep::Field(key), rest))) => {
                let mut found = 0;
                loop {
                    let tag = self.tag()?;
                    if tag == Tag::End {
                        return Ok(found);
                    }
                    let name = self.string()?;
                    if cesu8::from_java_cesu8(name)? == key.as_str() {
                        // fastnbt keeps the last entry with this name.
                        found = self.path_value(tag, rest, size)?;
                    } else {
                        self.skip_value(tag)?;
                    }
                }
            }
            (Tag::Compound, None) if size => {
                // A compound's size counts unique names, including duplicate
                // keys encoded with different modified UTF-8 representations.
                let mut keys = HashSet::new();
                loop {
                    let tag = self.tag()?;
                    if tag == Tag::End {
                        return Ok(keys.len() as i64);
                    }
                    keys.insert(cesu8::from_java_cesu8(self.string()?)?);
                    self.skip_value(tag)?;
                }
            }
            (Tag::List | Tag::ByteArray | Tag::IntArray | Tag::LongArray, step) => {
                let item = match kind {
                    Tag::ByteArray => Tag::Byte,
                    Tag::IntArray => Tag::Int,
                    Tag::LongArray => Tag::Long,
                    _ => self.tag()?,
                };
                let len = self.len()?;
                if len == 0 {
                    return Ok(0);
                }
                if let Some((PathStep::Index(i), rest)) = step
                    && *i < len
                {
                    self.skip_values(item, *i)?;
                    let found = self.path_value(item, rest, size)?;
                    self.skip_values(item, len - *i - 1)?;
                    return Ok(found);
                }
                self.skip_values(item, len)?;
                Ok(if step.is_none() && size {
                    len as i64
                } else {
                    0
                })
            }
            (Tag::Byte | Tag::Short | Tag::Int | Tag::Long | Tag::Float | Tag::Double, None)
                if !size =>
            {
                let scalar = self.value(kind, 0, &mut |_, _, _| Ok(()))?;
                Ok(scalar.as_i64().unwrap_or(0))
            }
            _ => {
                self.skip_value(kind)?;
                Ok(0)
            }
        }
    }
}
