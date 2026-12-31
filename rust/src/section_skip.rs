//! Skip section payloads for metadata and biome queries without allocating
//! block states. Caches borrow from one validated NBT list at a time.
use super::Walk;
use fastnbt::Tag;

// Section indices are packed longs. Use the same checked length and
// payload bounds as the general walker without dispatching a subtree.
pub(super) fn skip_indices(input: &mut Walk<'_>) -> Option<()> {
    let count = input.len().ok()?;
    input.bytes = input.bytes.get(count.checked_mul(8)?..)?;
    Some(())
}

/// Scalar filters do not inspect section contents, but they must validate
/// the full structure before accepting the chunk. Only reuse complete list payloads
/// at the same nesting depth within this particular list of sections.
pub(super) fn skip_sections(input: &mut Walk<'_>) -> anyhow::Result<()> {
    let start = input.bytes;
    if input.check_strings || skip_section_list(input).is_none() {
        // Use the normal walker for other list shapes and its exact diagnostics
        // for truncated payloads, bad lengths and excessive nesting.
        input.bytes = start;
        input.skip_value(Tag::List)?;
    }
    Ok(())
}

fn skip_section_list(input: &mut Walk<'_>) -> Option<()> {
    if input.tag().ok()? != Tag::Compound {
        return None;
    }
    let count = input.len().ok()?;
    let mut blocks = SkippedPalette::default();
    let mut biomes = SkippedPalette::default();
    // The outer list is at depth 0. Section fields start at depth 2,
    // and children inside their storage compounds at depth 3.
    for _ in 0..count {
        loop {
            let tag = input.tag().ok()?;
            if tag == Tag::End {
                break;
            }
            let key = input.string().ok()?;
            match (tag, key) {
                (Tag::List, b"Palette") => blocks.list(input, 2)?,
                (Tag::Compound, b"block_states") => blocks.states(input, 3)?,
                (Tag::Compound, b"biomes" | b"noise_biomes") => biomes.states(input, 3)?,
                _ => {
                    if let Some(rest) = super::after_leaf(tag, input.bytes) {
                        input.bytes = rest;
                    } else {
                        input.skip_values_at(tag, 1, 2).ok()?;
                    }
                }
            }
        }
    }
    Some(())
}

// Biome-only and scalar searches still validate the intervening block data.
// Reuse a checked list only at the same nesting depth. Packed indices and
// every other field, including those after the list, are read independently.
#[derive(Default)]
pub(super) struct SkippedPalette<'a> {
    last: Option<(&'a [u8], usize)>,
}

// A typical state has a string name and, optionally, a compound of
// string properties. Neither the field order nor the key names matter
// when skipping them. Stop before the entry if it needs the full walker.
#[inline]
fn after_state(mut bytes: &[u8]) -> Option<&[u8]> {
    const STRING: u8 = Tag::String as u8;
    const COMPOUND: u8 = Tag::Compound as u8;
    let mut nested = false;
    loop {
        match bytes {
            [STRING, rest @ ..] => {
                let value = super::after_leaf(Tag::String, rest)?;
                bytes = super::after_leaf(Tag::String, value)?;
            }
            [COMPOUND, rest @ ..] if !nested => {
                nested = true;
                bytes = super::after_leaf(Tag::String, rest)?;
            }
            [0, rest @ ..] if nested => {
                nested = false;
                bytes = rest;
            }
            [0, rest @ ..] => return Some(rest),
            _ => return None,
        }
    }
}

impl<'a> SkippedPalette<'a> {
    pub(super) fn list(&mut self, input: &mut Walk<'a>, depth: usize) -> Option<()> {
        let start = input.bytes;
        if let Some((encoded, prev_depth)) = self.last
            && depth == prev_depth
            && let Some(rest) = start.strip_prefix(encoded)
        {
            input.bytes = rest;
            return Some(());
        }
        let item = input.tag().ok()?;
        let mut remaining = input.len().ok()?;
        // The deepest supported field is a string inside a compound
        // inside a list element. Other shapes resume at the start of the
        // first unrecognized state with the ordinary depth checks.
        if item == Tag::Compound && !input.check_strings && depth + 3 <= super::MAX_DEPTH {
            while remaining != 0 {
                let Some(rest) = after_state(input.bytes) else {
                    break;
                };
                input.bytes = rest;
                remaining -= 1;
            }
        }
        if remaining != 0 {
            input.skip_values_at(item, remaining, depth + 1).ok()?;
        }
        self.last = Some((&start[..start.len() - input.bytes.len()], depth));
        Some(())
    }

    pub(super) fn states(&mut self, input: &mut Walk<'a>, child_depth: usize) -> Option<()> {
        // Match the complete tag type and key together. Storage can put
        // either field first and can contain extension tags in any order.
        loop {
            if let Some(rest) = input.bytes.strip_prefix(b"\x09\0\x07palette") {
                input.bytes = rest;
                self.list(input, child_depth)?;
            } else if let Some(rest) = input.bytes.strip_prefix(b"\x0c\0\x04data") {
                input.bytes = rest;
                skip_indices(input)?;
            } else {
                let tag = input.tag().ok()?;
                if tag == Tag::End {
                    return Some(());
                }
                input.string().ok()?;
                input.skip_values_at(tag, 1, child_depth).ok()?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_lists_resume_at_an_unusual_state_and_stop_at_the_following_tag() -> anyhow::Result<()>
    {
        // The first two states only contain strings and a property compound.
        // The integer in the third requires the regular NBT walker.
        let mut list = vec![10, 0, 0, 0, 3];
        let name = b"\x08\0\x04Name\0\x03air";
        list.extend(name);
        list.push(0);
        list.extend(name);
        list.extend(b"\x0a\0\x0aProperties\x08\0\x03key\0\x03val\0\0");
        list.extend(b"\x03\0\x02id\0\0\0\x01\0");
        let mut data = vec![10, 0, 0];
        data.extend(&list);
        data.extend(&list);
        data.push(42);
        for end in 3..data.len() {
            let (mut input, _) = Walk::new(&data[..end])?;
            let mut prev = SkippedPalette::default();
            assert_eq!(prev.list(&mut input, 1).is_some(), end >= 3 + list.len());
            if end >= 3 + list.len() {
                assert_eq!(prev.list(&mut input, 1).is_some(), end == data.len() - 1);
            }
        }
        let (mut input, _) = Walk::new(&data)?;
        let mut prev = SkippedPalette::default();
        assert!(prev.list(&mut input, 1).is_some());
        assert!(prev.list(&mut input, 1).is_some());
        assert_eq!(input.bytes, &[42]);
        Ok(())
    }

    #[test]
    fn skipped_palette_cannot_bypass_the_nesting_limit() -> anyhow::Result<()> {
        // A direct Palette starts at depth zero. The identical list under
        // block_states starts one level deeper and exceeds the limit.
        let mut encoded = vec![];
        for _ in 1..super::super::MAX_DEPTH {
            encoded.extend_from_slice(&[9, 0, 0, 0, 1]);
        }
        encoded.extend_from_slice(&[1, 0, 0, 0, 1, 42]);
        let mut data = vec![10, 0, 0];
        data.extend_from_slice(&encoded);
        data.extend_from_slice(&encoded);
        let (mut input, _) = Walk::new(&data)?;
        let mut prev = SkippedPalette::default();
        assert!(prev.list(&mut input, 0).is_some());
        assert_eq!(input.bytes, encoded);
        assert!(prev.list(&mut input, 1).is_none());
        Ok(())
    }
}
