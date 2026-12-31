//! Read structure tables once per chunk. A filter only needs to know
//! whether a reference array is empty. The selection graph also uses its
//! packed coordinates, and piece coverage needs the original start NBT.
use super::Walk;
use anyhow::{Context, Result, ensure};
use fastnbt::Tag;
use std::{borrow::Cow, collections::BTreeMap};

#[derive(Default)]
pub(crate) struct StructureTags<'a> {
    pub legacy: bool,
    pub references: BTreeMap<Cow<'a, str>, &'a [[u8; 8]]>,
    pub starts: BTreeMap<Cow<'a, str>, StructureStart<'a>>,
}

pub(crate) struct StructureStart<'a> {
    pub id: Option<Cow<'a, str>>,
    // A named compound entry is itself a complete NBT document.
    pub bytes: &'a [u8],
}

impl<'a> StructureTags<'a> {
    pub fn read(data: &'a [u8], references: bool, starts: bool) -> Result<Self> {
        let (mut input, _) = Walk::new(data)?;
        let mut result = Self::default();
        let mut found = false;
        result.find(&mut input, true, &mut found, references, starts)?;
        ensure!(input.bytes.is_empty(), "trailing data after terrain NBT");
        Ok(result)
    }

    fn find(
        &mut self,
        input: &mut Walk<'a>,
        root: bool,
        found: &mut bool,
        references: bool,
        starts: bool,
    ) -> Result<()> {
        while let Some(tag) = next_entry(input)? {
            match input.string()? {
                b"Level" if root => {
                    ensure!(
                        tag == Tag::Compound && !self.legacy,
                        "invalid or duplicate Level"
                    );
                    self.legacy = true;
                    self.find(input, false, found, references, starts)?;
                }
                b"structures" | b"Structures" => {
                    ensure!(
                        tag == Tag::Compound && !*found,
                        "invalid or ambiguous structure path"
                    );
                    *found = true;
                    self.tables(input, references, starts)?;
                }
                _ => input.skip_value(tag)?,
            }
        }
        Ok(())
    }

    fn tables(&mut self, input: &mut Walk<'a>, references: bool, starts: bool) -> Result<()> {
        let mut budget = crate::region::LIMIT;
        let (mut seen_refs, mut seen_starts) = (false, false);
        while let Some(tag) = next_entry(input)? {
            match input.string()? {
                b"References" | b"references" if references => {
                    ensure!(
                        tag == Tag::Compound && !seen_refs,
                        "invalid or duplicate structure references"
                    );
                    seen_refs = true;
                    while let Some(tag) = next_entry(input)? {
                        ensure!(
                            tag == Tag::LongArray,
                            "expected structure reference long array"
                        );
                        let key = read_key(input, &mut budget)?;
                        let len = input.len()?;
                        let bytes = input.bytes;
                        input.skip(len, 8)?;
                        let ids = bytes[..len * 8].as_chunks::<8>().0;
                        ensure!(
                            self.references.insert(key, ids).is_none(),
                            "duplicate structure reference key"
                        );
                    }
                }
                b"starts" | b"Starts" if starts => {
                    ensure!(
                        tag == Tag::Compound && !seen_starts,
                        "invalid or duplicate structure starts"
                    );
                    seen_starts = true;
                    loop {
                        let begin = input.bytes;
                        let Some(tag) = next_entry(input)? else { break };
                        ensure!(tag == Tag::Compound, "expected structure start compound");
                        let key = read_key(input, &mut budget)?;
                        let id = start_id(input)?;
                        let bytes = &begin[..begin.len() - input.bytes.len()];
                        ensure!(
                            self.starts
                                .insert(key, StructureStart { id, bytes })
                                .is_none(),
                            "duplicate structure start key"
                        );
                    }
                }
                _ => input.skip_value(tag)?,
            }
        }
        Ok(())
    }
}

// Account for table storage like ReferenceTable::read. Packed coordinates
// remain in the input and are never charged as a second copy.
fn read_key<'a>(input: &mut Walk<'a>, budget: &mut usize) -> Result<Cow<'a, str>> {
    let raw = input.string()?;
    *budget = budget
        .checked_sub(128 + raw.len())
        .context("structure tables exceed memory budget")?;
    Ok(cesu8::from_java_cesu8(raw)?)
}

fn next_entry(input: &mut Walk<'_>) -> Result<Option<Tag>> {
    let tag = input.tag()?;
    Ok((tag != Tag::End).then_some(tag))
}

fn start_id<'a>(input: &mut Walk<'a>) -> Result<Option<Cow<'a, str>>> {
    let mut id = None;
    while let Some(tag) = next_entry(input)? {
        if input.string()? == b"id" {
            ensure!(
                tag == Tag::String && id.is_none(),
                "invalid or duplicate structure start id"
            );
            id = Some(cesu8::from_java_cesu8(input.string()?)?);
        } else {
            input.skip_value(tag)?;
        }
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::{LongArray, Value, nbt, to_bytes};

    #[test]
    fn borrows_big_endian_arrays_and_complete_named_start_documents() -> Result<()> {
        let coords = vec![i64::MIN, -1, 0, 1, i64::MAX];
        let start = nbt!({"id":"Village", "Children":[{"id":"INVALID","BB":[I;1,2,3,4,5,6]}]});
        let bytes = to_bytes(&nbt!({"Level":{"Structures":{
            "Starts":{"old":start.clone(),"Temple":{"id":"INVALID"}},
            "References":{"Mineshaft":LongArray::new(coords.clone()),"Village":LongArray::new(vec![])}
        }}}))?;
        let tags = StructureTags::read(&bytes, true, true)?;
        let ids = tags.references["Mineshaft"];
        assert!(bytes.as_ptr_range().contains(&ids[0].as_ptr()));
        assert_eq!(
            ids.iter()
                .copied()
                .map(i64::from_be_bytes)
                .collect::<Vec<_>>(),
            coords
        );
        assert_eq!(tags.reference_names(), ["mineshaft".to_string()].into());
        let entry = &tags.starts["old"];
        assert!(matches!(entry.id, Some(Cow::Borrowed("Village"))));
        assert!(bytes.as_ptr_range().contains(&entry.bytes.as_ptr()));
        assert_eq!(fastnbt::from_bytes::<Value>(entry.bytes)?, start);
        assert_eq!(tags.start_names()?, ["village"]);
        for n in 0..bytes.len() {
            assert!(
                StructureTags::read(&bytes[..n], true, true).is_err(),
                "prefix {n}"
            );
        }
        Ok(())
    }

    #[test]
    fn read_only_requested_tables_and_preserve_mod_names() -> Result<()> {
        let starts = to_bytes(&nbt!({"structures":{
            "References":{"bad":1},
            "starts":{"mod:🏯":{"id":"other"},"mod:Tower":{"id":"other"},
                "mod:tower":{"id":"other"},"village_plains":{"id":"minecraft:village"},
                "village":{"id":"INVALID"}}
        }}))?;
        assert!(StructureTags::read(&starts, true, true).is_err());
        assert_eq!(
            StructureTags::read(&starts, false, true)?.start_names()?,
            ["mod:Tower", "mod:tower", "mod:🏯", "village_plains"]
        );
        let refs = to_bytes(&nbt!({"Structures":{
            "references":{"mod:🏯":[L;1i64]}, "Starts":{"bad":{"id":1}}
        }}))?;
        assert!(StructureTags::read(&refs, true, true).is_err());
        assert_eq!(
            StructureTags::read(&refs, true, false)?.reference_names(),
            ["mod:🏯".to_string()].into()
        );
        Ok(())
    }

    #[test]
    fn entry_budget_is_shared_between_both_tables() -> Result<()> {
        let mut budget = 2 * (128 + 3) - 1;
        let (mut input, _) = Walk::new(b"\x0a\0\0\0\x03one\0\x03two")?;
        assert_eq!(read_key(&mut input, &mut budget)?, "one");
        assert!(read_key(&mut input, &mut budget).is_err());
        Ok(())
    }

    #[test]
    fn refuse_ambiguous_tables_and_duplicate_keys_even_when_empty() -> Result<()> {
        for bad in [
            nbt!({"Level":{"Structures":{}},"structures":{}}),
            nbt!({"structures":{"references":{},"References":{}}}),
            nbt!({"structures":{"starts":{},"Starts":{}}}),
        ] {
            assert!(StructureTags::read(&to_bytes(&bad)?, true, true).is_err());
        }
        for mut bytes in [
            to_bytes(
                &nbt!({"structures":{"References":{"aaaa":[L;1i64],"bbbb":LongArray::new(vec![])}}}),
            )?,
            to_bytes(
                &nbt!({"structures":{"starts":{"aaaa":{"id":"INVALID"},"bbbb":{"id":"valid"}}}}),
            )?,
        ] {
            let offset = bytes.windows(4).position(|w| w == b"bbbb").unwrap();
            bytes[offset..offset + 4].copy_from_slice(b"aaaa");
            assert!(StructureTags::read(&bytes, true, true).is_err());
        }
        Ok(())
    }
}
