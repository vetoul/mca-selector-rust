//! Native cross-window copy. Windows receives selection CSV plus an opaque
//! reference. Paths never come from clipboard text or external metadata.
use crate::jobs::{Clipboard, Update};
use anyhow::{Context, Result, ensure};
use mca_selector::{
    selection::{Mask, Region, Selection},
    tiles,
    world::World,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{path::Path, sync::Arc, time::Duration};

const PREFIX: &str = "mca-selector/chunks/v1/";
const MASK_BYTES: usize = 8 + 16 * 8;
const TEXT_LIMIT: u64 = 1024 * 1024;

pub struct Publication {
    pub clip: Clipboard,
    pub item: Result<(String, String)>,
}

pub fn publish(world: Arc<World>, selection: &Selection) -> Result<Update> {
    let clip = Clipboard::copy(world, selection)?;
    let item = database().and_then(|db| save(&db, &clip));
    Ok(Update::Published(Publication { clip, item }))
}

#[cfg(windows)]
pub fn publish_java(world: Arc<World>, selection: &Selection) -> Result<Update> {
    let clip = Clipboard::copy(world, selection)?;
    crate::java_clipboard::put(&clip.chunks, &clip.world.root)?;
    Ok(Update::Done(format!(
        "Copied {} chunks and source path for Java 2.9",
        clip.count
    )))
}

#[cfg(windows)]
pub fn paste_java() -> Result<Update> {
    let selection = crate::java_clipboard::load()?;
    let Some(path) = rfd::FileDialog::new()
        .set_title("Choose the source world or dimension for the Java selection")
        .pick_folder()
    else {
        return Ok(Update::Cancelled);
    };
    let clip = Clipboard::copy(Arc::new(World::open(&path)?), &selection)?;
    Ok(Update::Placement(clip))
}

fn database() -> Result<Connection> {
    let path = tiles::cache_path()?.with_file_name("clipboard.sqlite");
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(3))?;
    Ok(db)
}

fn save(db: &Connection, clip: &Clipboard) -> Result<(String, String)> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS clipboard(
            id INTEGER PRIMARY KEY CHECK(id=1), ticket TEXT NOT NULL,
            world TEXT NOT NULL, dimension TEXT NOT NULL, masks BLOB NOT NULL
        );",
    )?;
    let mut masks = Vec::with_capacity(clip.chunks.regions.len() * MASK_BYTES);
    // A conservative upper bound prevents a huge sparse selection from
    // freezing the UI while Windows converts the text to UTF-16.
    let mut bound = 0u64;
    for (&r, mask) in &clip.chunks.regions {
        masks.extend_from_slice(&r.0.to_le_bytes());
        masks.extend_from_slice(&r.1.to_le_bytes());
        for word in &mask.0 {
            masks.extend_from_slice(&word.to_le_bytes())
        }
        bound += if *mask == Mask::FULL {
            24
        } else {
            48 * u64::from(mask.len())
        };
    }
    let text = if bound <= TEXT_LIMIT {
        let mut buf = Vec::new();
        clip.chunks.write(&mut buf)?;
        String::from_utf8(buf)?
    } else {
        format!("MCA Selector — {} chunks", clip.count)
    };
    let path = clip.world.base.to_str().context("invalid source path")?;
    let ticket: String = db.query_row(
        "INSERT OR REPLACE INTO clipboard(id,ticket,world,dimension,masks)
        VALUES(1,lower(hex(randomblob(16))),?1,?2,?3) RETURNING ticket",
        params![path, clip.world.dimensions[clip.world.dimension].0, masks],
        |row| row.get(0),
    )?;
    Ok((text, format!("{PREFIX}{ticket}")))
}

pub fn ticket(metadata: &str) -> Option<String> {
    let token = metadata.strip_prefix(PREFIX)?;
    (token.len() == 32 && token.bytes().all(|v| v.is_ascii_hexdigit())).then(|| token.to_owned())
}

pub fn restore(token: String) -> Result<Update> {
    Ok(Update::Placement(load(&database()?, &token)?))
}

fn load(db: &Connection, token: &str) -> Result<Clipboard> {
    let (path, dimension, masks): (String, String, Vec<u8>) = db
        .query_row(
            "SELECT world,dimension,masks FROM clipboard WHERE id=1 AND ticket=?1",
            [token],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
        .context("Clipboard entry expired. Copy the chunks again.")?;
    let mut chunks = Selection::default();
    let (rows, remainder) = masks.as_chunks::<MASK_BYTES>();
    ensure!(remainder.is_empty(), "incomplete clipboard data");
    for row in rows {
        let r = Region::new(
            i32::from_le_bytes(row[0..4].try_into()?),
            i32::from_le_bytes(row[4..8].try_into()?),
        )?;
        let mut mask = Mask::default();
        for (word, bytes) in mask.0.iter_mut().zip(row[8..].as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*bytes);
        }
        ensure!(
            !mask.is_empty() && chunks.regions.insert(r, mask).is_none(),
            "invalid clipboard mask"
        );
    }
    let world = Arc::new(World::open_dimension(Path::new(&path), Some(&dimension))?);
    let clip = Clipboard::copy(world, &chunks)?;
    ensure!(
        clip.chunks.as_ref() == &chunks,
        "source no longer contains the copied chunks"
    );
    Ok(clip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mca_selector::fixture;

    #[test]
    fn cross_window_clipboard_only_restores_latest_local_reference() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("private source name");
        let db = tmp.path().join("clip.sqlite");
        fixture::generate(&path, 2, false)?;
        let w = Arc::new(World::open(&path)?);
        let mut selection = Selection::default();
        selection.set_mask(Region(-1, 0), Mask::FULL);
        selection.set(9, -4, true);
        let clip = Clipboard::copy(w, &selection)?;
        let (text, meta) = save(&Connection::open(&db)?, &clip)?;
        assert_eq!(Selection::read(text.as_bytes())?, selection);
        assert!(!text.contains("private") && !meta.contains("private"));
        assert!(ticket("file:///world").is_none());
        assert!(ticket("mca-selector/chunks/v1/../../example").is_none());
        let token = ticket(&meta).unwrap();
        let other = Connection::open(&db)?;
        let decoded = load(&other, &token)?;
        assert_eq!(decoded.chunks, clip.chunks);
        assert_eq!(decoded.world.base, clip.world.base);
        assert_eq!(decoded.count, 1025);
        let (_, next) = save(&other, &clip)?;
        assert_ne!(meta, next);
        assert!(load(&other, &token).is_err());
        std::fs::remove_file(path.join("region/r.0.-1.mca"))?;
        assert!(load(&other, &ticket(&next).unwrap()).is_err());
        Ok(())
    }
}
