//! A same-position copy can often change just the 16 bytes of each UUID.
//! Walk the complete record first. Leave legacy and nested references to
//! the full entity remapper without partially changing its input.
use super::Walk;
use anyhow::{Result, ensure};
use fastnbt::Tag;
use std::collections::HashMap;
use uuid::Uuid;

/// Direct actor references handled by both copy paths. The full remapper
/// also accepts strings and legacy compounds under these names.
pub(crate) const ACTOR_REFERENCES: [&str; 15] = [
    "UUID",
    "Owner",
    "OwnerUUID",
    "owner",
    "Thrower",
    "thrower",
    "AngryAt",
    "angry_at",
    "LoveCause",
    "love_cause",
    "HurtBy",
    "ConversionPlayer",
    "Target",
    "Leash",
    "leash",
];

struct Patches<'a> {
    ids: &'a HashMap<Uuid, Uuid>,
    size: usize,
    edits: Vec<(usize, Uuid)>,
}

/// None requests the full remapper. Some(false) keeps the compressed record.
pub(crate) fn patch_identities(data: &mut [u8], ids: &HashMap<Uuid, Uuid>) -> Result<Option<bool>> {
    let (mut input, name) = Walk::new(data)?;
    cesu8::from_java_cesu8(name)?;
    input.check_strings = true;
    let mut patches = Patches {
        ids,
        size: data.len(),
        edits: Vec::new(),
    };
    let (mut actors, mut blocks) = (false, false);
    loop {
        let tag = input.tag()?;
        if tag == Tag::End {
            break;
        }
        let (seen, actor) = match input.string()? {
            b"Level" => return Ok(None),
            b"Entities" | b"entities" => (&mut actors, true),
            b"TileEntities" | b"block_entities" => (&mut blocks, false),
            key if key.starts_with(b"__") || !key.is_ascii() => return Ok(None),
            _ => {
                input.skip_value(tag)?;
                continue;
            }
        };
        if *seen || tag != Tag::List {
            return Ok(None);
        }
        *seen = true;
        let item = input.tag()?;
        let count = input.len()?;
        if count > 0 && item != Tag::Compound {
            return Ok(None);
        }
        for _ in 0..count {
            if !patches.entry(&mut input, actor)? {
                return Ok(None);
            }
        }
    }
    ensure!(input.bytes.is_empty(), "unexpected data following NBT root");
    for &(start, id) in &patches.edits {
        data[start..start + 16].copy_from_slice(id.as_bytes());
    }
    Ok(Some(!patches.edits.is_empty()))
}

impl Patches<'_> {
    fn entry(&mut self, input: &mut Walk<'_>, actor: bool) -> Result<bool> {
        let mut id = None;
        let mut seen = 0u32;
        // The type identifier may follow a type-specific target.
        let mut target = None;
        loop {
            let tag = input.tag()?;
            if tag == Tag::End {
                break;
            }
            let key = input.string()?;
            match key {
                b"id" => {
                    if id.is_some() || tag != Tag::String {
                        return Ok(false);
                    }
                    let name = input.string()?;
                    id = Some(
                        name.strip_prefix(b"minecraft:")
                            .or_else(|| name.strip_prefix(b":"))
                            .unwrap_or(name),
                    );
                    continue;
                }
                b"listener" => return Ok(false),
                b"UUIDMost" | b"UUIDLeast" | b"Trusted" | b"trusted" | b"Riding"
                | b"Passengers" | b"Brain" | b"anger"
                    if actor =>
                {
                    return Ok(false);
                }
                b"target_uuid" | b"current_mobs" if !actor => return Ok(false),
                _ if key.starts_with(b"__") || !key.is_ascii() => return Ok(false),
                _ => {}
            }
            let specific = if actor {
                key == b"last_hurt_by_mob"
            } else {
                matches!(key, b"creaking" | b"Target")
            };
            if !specific {
                if !actor {
                    input.skip_value(tag)?;
                    continue;
                }
                let Some(index) = ACTOR_REFERENCES
                    .iter()
                    .position(|name| name.as_bytes() == key)
                else {
                    input.skip_value(tag)?;
                    continue;
                };
                let flag = 1u32 << index;
                if seen & flag != 0 {
                    return Ok(false);
                }
                seen |= flag;
            }
            if tag != Tag::IntArray || input.len()? != 4 {
                return Ok(false);
            }
            let start = self.size - input.bytes.len();
            let old = Uuid::from_bytes(input.take()?);
            if specific {
                if target.replace((key, start, old)).is_some() {
                    return Ok(false);
                }
            } else if !self.record(start, old) {
                return Ok(false);
            }
        }
        if let Some((key, start, old)) = target {
            let name = id.unwrap_or_default();
            let applies = match key {
                b"last_hurt_by_mob" => !name.contains(&b':'),
                b"creaking" => name == b"creaking_heart",
                b"Target" => name == b"conduit",
                _ => unreachable!(),
            };
            if applies {
                return Ok(self.record(start, old));
            }
        }
        Ok(true)
    }

    fn record(&mut self, start: usize, old: Uuid) -> bool {
        if let Some(&new) = self.ids.get(&old) {
            // Bound scratch space even for huge modded entity lists.
            if self.edits.len() >= 1024 {
                return false;
            }
            self.edits.push((start, new));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::{Value, nbt};

    fn replacements() -> HashMap<Uuid, Uuid> {
        HashMap::from([(Uuid::from_bytes([0xff; 16]), Uuid::from_bytes([0x33; 16]))])
    }

    // The ID follows the target. An unrelated typed empty list, raw NaN
    // payload, named root and nested copy of the target must survive intact.
    fn record() -> (Vec<u8>, usize) {
        let mut data = b"\x0a\0\x03map\x09\0\x0e".to_vec();
        data.extend(b"block_entities\x0a\0\0\0\x01\x0b\0\x06Target\0\0\0\x04");
        let pos = data.len();
        data.extend([0xff; 16]);
        data.extend(b"\x08\0\x02id\0\x07conduit\x0a\0\x03mod\x0b\0\x06Target\0\0\0\x04");
        data.extend([0xff; 16]);
        data.extend(b"\0\0\x05\0\x03nan\x7f\xc0\x01\x23\x09\0\x04list\x0a\0\0\0\0\0");
        (data, pos)
    }

    #[test]
    fn changes_only_the_qualified_payload() -> Result<()> {
        let (mut data, pos) = record();
        let mut expected = data.clone();
        expected[pos..pos + 16].fill(0x33);
        assert_eq!(patch_identities(&mut data, &replacements())?, Some(true));
        assert_eq!(data, expected);
        assert_eq!(patch_identities(&mut data, &replacements())?, Some(false));
        assert_eq!(data, expected);
        Ok(())
    }

    #[test]
    fn invalid_tail_never_leaves_a_partial_edit() {
        let (data, _) = record();
        let ids = replacements();
        for end in 0..data.len() {
            let mut short = data[..end].to_vec();
            assert!(patch_identities(&mut short, &ids).is_err(), "end {end}");
            assert_eq!(short, data[..end]);
        }
        for tail in [
            &b"\0\0"[..],
            b"\x08\0\x01x\0\x01\xff\0",
            b"\x0b\0\x01x\xff\xff\xff\xff\0",
        ] {
            let mut broken = data[..data.len() - 1].to_vec();
            broken.extend(tail);
            let before = broken.clone();
            assert!(patch_identities(&mut broken, &ids).is_err());
            assert_eq!(broken, before);
        }
    }

    #[test]
    fn duplicate_fields_and_unsupported_forms_leave_input_for_the_full_reader() -> Result<()> {
        let (data, pos) = record();
        let mut duplicate = data.clone();
        duplicate.splice(pos + 16..pos + 16, data[pos - 13..pos + 16].iter().copied());
        let mut docs = vec![duplicate];
        let first = nbt!({"UUID":[I;-1,-1,-1,-1]});
        for entry in [
            nbt!({"UUIDMost":-1i64,"UUIDLeast":-1i64}),
            nbt!({"UUID":"ffffffff-ffff-ffff-ffff-ffffffffffff"}),
            nbt!({"Owner":{"M":-1i64,"L":-1i64}}),
            nbt!({"UUID":[I;1,2,3]}),
            nbt!({"Passengers":[{}]}),
            nbt!({"Riding":{}}),
            nbt!({"Brain":{}}),
            nbt!({"anger":{}}),
            nbt!({"trusted":[]}),
            nbt!({"listener":{}}),
        ] {
            docs.push(fastnbt::to_bytes(
                &nbt!({"Entities":[first.clone(),entry]}),
            )?);
        }
        for doc in [
            nbt!({"Level":{"Entities":[first.clone()]}}),
            nbt!({"Entities":[first.clone()],"entities":[]}),
            nbt!({"TileEntities":[{"target_uuid":{}}]}),
            nbt!({"block_entities":[{"current_mobs":[]}]}),
            nbt!({"Entities":Value::List(vec![first;1025])}),
        ] {
            docs.push(fastnbt::to_bytes(&doc)?);
        }
        for original in docs {
            let mut data = original.clone();
            assert_eq!(patch_identities(&mut data, &replacements())?, None);
            assert_eq!(data, original);
        }
        Ok(())
    }
}
