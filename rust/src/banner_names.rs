//! Read only placed banners in the chunk's own block entity list. Names may
//! be legacy strings, JSON text components or native NBT components.
use super::Walk;
use crate::structures::Banner;
use anyhow::{Result, ensure};
use fastnbt::Tag;
use serde_json::Value;

const MAX_COMPONENT: usize = 8192;

pub(crate) fn banners(bytes: &[u8], chunk: (i32, i32), limit: usize) -> Result<Vec<Banner>> {
    let (mut input, _) = Walk::new(bytes)?;
    let mut version = 0;
    let mut tiles = None;
    block_entities(&mut input, true, &mut version, &mut tiles)?;
    let Some(list) = tiles else {
        return Ok(Vec::new());
    };
    input.bytes = list;
    if input.tag()? != Tag::Compound {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for _ in 0..input.len()? {
        if let Some(banner) = read_banner(&mut input, version, chunk)? {
            ensure!(found.len() < limit, "too many named banners in one region");
            found.push(banner);
        }
    }
    found.sort_unstable_by_key(|b| (b.x, b.z, b.y));
    Ok(found)
}

// DataVersion can follow the list. Save a slice instead of deserializing
// every inventory, section, entity and structure into a tree.
fn block_entities<'a>(
    input: &mut Walk<'a>,
    root: bool,
    version: &mut i32,
    tiles: &mut Option<&'a [u8]>,
) -> Result<()> {
    loop {
        let tag = input.tag()?;
        if tag == Tag::End {
            return Ok(());
        }
        match (input.string()?, tag) {
            (b"DataVersion", Tag::Int) if root => *version = i32::from_be_bytes(input.take()?),
            (b"Level", Tag::Compound) if root => block_entities(input, false, version, tiles)?,
            (b"TileEntities" | b"block_entities", Tag::List) => {
                *tiles = Some(input.bytes);
                input.skip_value(tag)?;
            }
            _ => input.skip_value(tag)?,
        }
    }
}

fn read_banner(input: &mut Walk<'_>, version: i32, chunk: (i32, i32)) -> Result<Option<Banner>> {
    let (mut x, mut y, mut z) = (None, None, None);
    let mut banner = false;
    let mut name = None;
    loop {
        let tag = input.tag()?;
        if tag == Tag::End {
            break;
        }
        match (input.string()?, tag) {
            (b"id", Tag::String) => {
                banner = matches!(
                    input.string()?,
                    b"Banner" | b"minecraft:banner" | b"banner" | b":banner"
                );
            }
            (b"x", Tag::Int) => x = Some(i32::from_be_bytes(input.take()?)),
            (b"y", Tag::Int) => y = Some(i32::from_be_bytes(input.take()?)),
            (b"z", Tag::Int) => z = Some(i32::from_be_bytes(input.take()?)),
            (b"CustomName" | b"custom_name", Tag::String | Tag::Compound | Tag::List) => {
                let start = input.bytes;
                input.skip_value(tag)?;
                let len = start.len() - input.bytes.len();
                if len <= MAX_COMPONENT {
                    name = Some((tag, &start[..len]));
                }
            }
            _ => input.skip_value(tag)?,
        }
    }
    let (true, Some(x), Some(y), Some(z), Some((tag, payload))) = (banner, x, y, z, name) else {
        return Ok(None);
    };
    if (x >> 4, z >> 4) != chunk {
        return Ok(None);
    }
    Ok(label(tag, payload, version).map(|name| Banner { x, y, z, name }))
}

fn label(tag: Tag, payload: &[u8], version: i32) -> Option<String> {
    let mut text = String::new();
    if tag == Tag::String {
        let name = cesu8::from_java_cesu8(payload.get(2..)?).ok()?;
        if (version == 0 || (1451..4325).contains(&version))
            && matches!(
                name.trim_start().as_bytes().first(),
                Some(b'"' | b'{' | b'[')
            )
            && let Ok(component) = serde_json::from_str(&name)
        {
            plain(&component, &mut text);
        } else {
            text.push_str(&name);
        }
    } else {
        // The bounded payload was already checked by Walk. Give the
        // component a single field root so lists and compounds both work.
        let mut wrapped = Vec::with_capacity(payload.len() + 7);
        wrapped.extend([Tag::Compound as u8, 0, 0, tag as u8, 0, 0]);
        wrapped.extend_from_slice(payload);
        wrapped.push(0);
        let component: Value = fastnbt::from_bytes(&wrapped).ok()?;
        plain(&component[""], &mut text);
    }
    // Keep labels single-line. Never interpret click actions, commands or
    // URLs, and don't let formatting codes change the rest of the status bar.
    let mut chars = text.chars();
    let mut out = String::new();
    let mut count = 0;
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else if !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            out.push(if c.is_control() || c.is_whitespace() {
                ' '
            } else {
                c
            });
            count += 1;
            if count == 80 {
                break;
            }
        }
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn plain(value: &Value, out: &mut String) {
    match value {
        Value::String(text) => out.push_str(text),
        Value::Array(items) => items.iter().for_each(|item| plain(item, out)),
        Value::Object(obj) => {
            if let Some(text) = obj
                .get("text")
                .or_else(|| obj.get("fallback"))
                .and_then(Value::as_str)
            {
                out.push_str(text);
            }
            if let Some(extra) = obj.get("extra") {
                plain(extra, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    fn read(name: &str, limit: usize) -> Result<Vec<Banner>> {
        let data = nbt!({"DataVersion":4325,"block_entities":[
            {"x":2,"y":7,"z":4,"CustomName":name,"id":"minecraft:banner"}
        ]});
        banners(&fastnbt::to_bytes(&data)?, (0, 0), limit)
    }

    #[test]
    fn limits_use_whole_characters_and_ignore_oversized_components() -> Result<()> {
        assert_eq!(read(&"🏡".repeat(95), 1)?[0].name, "🏡".repeat(80));
        assert!(read(&"x".repeat(MAX_COMPONENT), 1)?.is_empty());
        assert!(read("Unnamed", 0).is_err());
        assert_eq!(read("§6North\u{202e} gate\t1", 1)?[0].name, "North gate 1");
        Ok(())
    }

    #[test]
    fn names_do_not_follow_unrelated_compounds_or_run_actions() -> Result<()> {
        let data = nbt!({"DataVersion":4325,"block_entities":[
            {"id":"minecraft:banner","x":1,"y":5,"z":1,
             "CustomName":{"selector":"@a","click_event":{"command":"hidden"}}},
            {"id":"minecraft:banner","x":0,"y":4,"z":2,
             "custom_name":["North"," gate"]},
            {"id":"minecraft:banner","x":3,"y":7,"z":4,
             "CustomName":{"translate":"key","fallback":"Café","extra":[{"text":" 1"}]}}
        ]});
        let bytes = fastnbt::to_bytes(&data)?;
        let names = banners(&bytes, (0, 0), 2)?;
        assert_eq!(names.len(), 2);
        assert_eq!(names[0].name, "North gate");
        assert_eq!(names[1].name, "Café 1");
        assert!(banners(&bytes[..bytes.len() - 1], (0, 0), 2).is_err());
        Ok(())
    }
}
