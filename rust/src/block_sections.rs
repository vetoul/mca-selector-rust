//! Shared projection for block totals and average-height overlays. Block
//! names and numeric arrays normally borrow from the decompressed chunk.
use crate::{blocks::States, nbt_wire::ByteArrayRef, palette_name::Name};
use anyhow::{Result, bail};
use fastnbt::LongArray;
use serde::Deserialize;

#[derive(Deserialize)]
struct Chunk<'a> {
    #[serde(borrow, rename = "Level")]
    level: Option<Level<'a>>,
    #[serde(borrow, alias = "Sections")]
    sections: Option<Vec<Section<'a>>>,
}
#[derive(Deserialize)]
struct Level<'a> {
    #[serde(borrow, rename = "Sections")]
    classic: Option<Vec<Section<'a>>>,
    #[serde(borrow)]
    sections: Option<Vec<Section<'a>>>,
}

#[derive(Deserialize)]
pub(crate) struct Section<'a> {
    #[serde(rename = "Y")]
    pub(crate) y: Option<i32>,
    #[serde(borrow)]
    block_states: Option<Storage<'a>>,
    #[serde(borrow, rename = "Palette")]
    palette: Option<Vec<Name<'a>>>,
    #[serde(rename = "BlockStates")]
    words: Option<LongArray>,
    #[serde(borrow, rename = "Blocks")]
    pub(crate) blocks: Option<ByteArrayRef<'a>>,
    #[serde(borrow, rename = "Data")]
    pub(crate) data: Option<ByteArrayRef<'a>>,
    #[serde(borrow, rename = "Add")]
    pub(crate) add: Option<ByteArrayRef<'a>>,
}

#[derive(Deserialize)]
struct Storage<'a> {
    #[serde(borrow)]
    palette: Vec<Name<'a>>,
    data: Option<LongArray>,
}

pub(crate) struct Terrain<'a> {
    pub(crate) sections: Vec<Section<'a>>,
    // The legacy height reader only recognizes numeric blocks in Sections,
    // never in the lowercase modern list.
    pub(crate) classic_level: bool,
}

pub(crate) fn read(bytes: &[u8]) -> Result<Terrain<'_>> {
    let root: Chunk = fastnbt::from_bytes(bytes)?;
    let (sections, classic_level) = match root.level {
        Some(Level {
            classic: Some(_),
            sections: Some(_),
        }) => bail!("multiple terrain section lists"),
        Some(Level {
            classic: Some(list),
            ..
        }) => (Some(list), true),
        Some(level) => (level.sections, false),
        None => (root.sections, false),
    };
    Ok(Terrain {
        sections: sections.unwrap_or_default(),
        classic_level,
    })
}

impl<'a> Section<'a> {
    pub(crate) fn has_palette(&self) -> bool {
        self.block_states.is_some() || self.palette.is_some() || self.words.is_some()
    }

    pub(crate) fn states(&self) -> Result<Option<States<'_, Name<'a>>>> {
        let (palette, words) = match (&self.block_states, &self.palette, &self.words) {
            (Some(s), ..) => (&s.palette, s.data.as_deref()),
            (None, Some(palette), data) => (palette, data.as_deref()),
            (None, None, None) => return Ok(None),
            _ => bail!("missing block palette"),
        };
        States::from_arrays(palette, words).map(Some)
    }
}
