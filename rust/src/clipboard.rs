//! Native cross-window copy. Windows receives selection CSV plus an opaque
//! reference. Paths never come from clipboard text or external metadata.
use crate::input_paths::InputPaths;
use crate::jobs::{Clipboard, Update};
use anyhow::{Context, Result, ensure};
use mca_selector::{
    query::Progress,
    selection::{Mask, Region, Selection},
    tiles,
    world::World,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{path::Path, sync::Arc, time::Duration};

const PREFIX: &str = "mca-selector/chunks/v1/";
const SPLIT_PREFIX: &str = "mca-selector/chunks/v2/";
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
    crate::java_clipboard::put(&clip.chunks, &clip.world.layers)?;
    Ok(Update::Done(crate::desktop::copied_message(
        clip.count,
        "Source path included for Java 2.9",
    )))
}

#[cfg(windows)]
pub fn paste_java(saves_folder: Option<&Path>, progress: &Progress) -> Result<Update> {
    let selection = crate::java_clipboard::load()?;
    let Some(path) = crate::jobs::world_dialog(saves_folder)
        .set_title(crate::desktop::tr(
            "Choose the source world or dimension for the Java selection",
        ))
        .pick_folder()
    else {
        return Ok(Update::Cancelled);
    };
    let world = World::open_layers_tracked(&path, None, Default::default(), progress)?;
    let clip = Clipboard::copy(Arc::new(world), &selection)?;
    Ok(Update::Placement(clip))
}

fn database() -> Result<Connection> {
    let path = tiles::cache_path()?.with_file_name("clipboard.sqlite");
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(3))?;
    Ok(db)
}

fn has_column(db: &Connection, name: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('clipboard') WHERE name=?1)",
        [name],
        |row| row.get(0),
    )?)
}

fn save(db: &Connection, clip: &Clipboard) -> Result<(String, String)> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS clipboard(
            id INTEGER PRIMARY KEY CHECK(id=1), ticket TEXT NOT NULL,
            world TEXT NOT NULL, dimension TEXT NOT NULL, masks BLOB NOT NULL,
            inputs TEXT NOT NULL DEFAULT '', revision BLOB, folder TEXT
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
        bound += if **mask == Mask::FULL {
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
    let inputs = InputPaths::current(&clip.world).stored()?;
    // Earlier builds only understand the default three directories. Keep
    // their metadata format for those worlds alone.
    let prefix = if inputs.is_empty() {
        PREFIX
    } else {
        SPLIT_PREFIX
    };
    let revision = clip.world.revision.selection_stamp(&clip.chunks);
    let tx = db.unchecked_transaction()?;
    if !has_column(&tx, "inputs")? {
        tx.execute_batch("ALTER TABLE clipboard ADD COLUMN inputs TEXT NOT NULL DEFAULT '';")?;
    }
    if !has_column(&tx, "revision")? {
        tx.execute_batch("ALTER TABLE clipboard ADD COLUMN revision BLOB")?;
    }
    if !has_column(&tx, "folder")? {
        tx.execute_batch("ALTER TABLE clipboard ADD COLUMN folder TEXT")?;
    }
    let ticket: String = tx.query_row(
        "INSERT OR REPLACE INTO clipboard(id,ticket,world,dimension,masks,inputs,revision,folder)
        VALUES(1,lower(hex(randomblob(16))),?1,?2,?3,?4,?5,?6) RETURNING ticket",
        params![
            path,
            clip.world.stored_dimension(),
            masks,
            inputs,
            revision.as_slice(),
            clip.world.root.to_str().context("invalid dimension path")?
        ],
        |row| row.get(0),
    )?;
    tx.commit()?;
    Ok((text, format!("{prefix}{ticket}")))
}

pub fn ticket(metadata: &str) -> Option<String> {
    let token = metadata
        .strip_prefix(PREFIX)
        .or_else(|| metadata.strip_prefix(SPLIT_PREFIX))?;
    (token.len() == 32 && token.bytes().all(|v| v.is_ascii_hexdigit())).then(|| token.to_owned())
}

pub fn restore(token: String, progress: &Progress) -> Result<Update> {
    Ok(Update::Placement(load(&database()?, &token, progress)?))
}

fn load(db: &Connection, token: &str, progress: &Progress) -> Result<Clipboard> {
    // A read never migrates the clipboard left by an older build.
    let inputs = if has_column(db, "inputs")? {
        "inputs"
    } else {
        "''"
    };
    let revision = if has_column(db, "revision")? {
        "revision"
    } else {
        "NULL"
    };
    let folder = if has_column(db, "folder")? {
        "folder"
    } else {
        "NULL"
    };
    let query = format!(
        "SELECT world,dimension,masks,{inputs},{revision},{folder}
         FROM clipboard WHERE id=1 AND ticket=?1"
    );
    let (path, dimension, masks, inputs, revision, folder) = db
        .query_row(&query, [token], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Vec<u8>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<Vec<u8>>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })
        .optional()?
        .context("Clipboard entry expired. Copy the chunks again.")?;
    let mut chunks = Selection::default();
    let (rows, remainder) = masks.as_chunks::<MASK_BYTES>();
    ensure!(remainder.is_empty(), "incomplete clipboard data");
    for row in rows {
        ensure!(!progress.cancelled(), "World load cancelled");
        let r = Region::new(
            i32::from_le_bytes(row[0..4].try_into()?),
            i32::from_le_bytes(row[4..8].try_into()?),
        )?;
        let mut mask = Mask::default();
        for (word, bytes) in mask.0.iter_mut().zip(row[8..].as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*bytes);
        }
        ensure!(
            !mask.is_empty() && chunks.regions.insert(r, mask.into()).is_none(),
            "invalid clipboard mask"
        );
    }
    let world = Arc::new(World::reopen_layers(
        Path::new(&path),
        &dimension,
        folder.as_deref().map(Path::new),
        InputPaths::parse(&inputs)?.paths(),
        progress,
    )?);
    if let Some(expected) = revision {
        ensure!(
            expected == world.revision.selection_stamp(&chunks),
            "Source files changed. Reload the source world and copy the chunks again."
        );
    }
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
    fn clipboard_does_not_follow_a_reassigned_dimension_id() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let base = dir.path().join("migrating");
        let modern = base.join("dimensions/minecraft/the_nether");
        let legacy = base.join("DIM-1");
        std::fs::create_dir_all(modern.parent().unwrap())?;
        fixture::generate(&modern, 1, false)?;
        let original = Arc::new(World::open_dimension(&base, Some("the_nether"))?);
        let db = Connection::open_in_memory()?;
        let mut selected = Selection::default();
        selected.set(0, 0, true);
        let clip = Clipboard::copy(original.clone(), &selected)?;
        let token = ticket(&save(&db, &clip)?.1).unwrap();
        fixture::generate(&legacy, 1, false)?;
        let progress = Progress::default();
        let loaded = load(&db, &token, &progress)?;
        assert_eq!(loaded.world.root, original.root);
        // Even without a revision, reject an old, now ambiguous record.
        db.execute(
            "UPDATE clipboard SET revision=NULL,folder=NULL,dimension='minecraft:the_nether'",
            [],
        )?;
        assert!(load(&db, &token, &progress).is_err());
        let older = Arc::new(World::open_dimension(&base, Some("the_nether"))?);
        let clip = Clipboard::copy(older.clone(), &selected)?;
        let token = ticket(&save(&db, &clip)?.1).unwrap();
        assert_eq!(load(&db, &token, &progress)?.world.root, older.root);
        std::fs::rename(&legacy, base.join("offline"))?;
        assert!(load(&db, &token, &progress).is_err());
        Ok(())
    }

    #[test]
    fn custom_clipboard_uses_exact_sources_and_refuses_missing_overrides() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let base = dir.path().join("save");
        let other = dir.path().join("other");
        let mobs = dir.path().join("private mobs");
        fixture::generate(&base, 1, false)?;
        fixture::generate(&other, 2, false)?;
        std::fs::create_dir(&mobs)?;
        let inputs = InputPaths {
            region: Some(other.join("region")),
            entities: Some(mobs.clone()),
            poi: None,
        };
        let world = Arc::new(World::open_layers(&base, None, inputs.paths())?);
        let mut selected = Selection::default();
        selected.set(-1, -1, true);
        let clip = Clipboard::copy(world.clone(), &selected)?;
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE clipboard(id INTEGER PRIMARY KEY CHECK(id=1), ticket TEXT NOT NULL,world TEXT NOT NULL,dimension TEXT NOT NULL, masks BLOB NOT NULL)")?;
        let (text, metadata) = save(&db, &clip)?;
        assert!(metadata.starts_with(SPLIT_PREFIX));
        assert!(!metadata.contains("private") && !text.contains("private"));
        let token = ticket(&metadata).unwrap();
        let restored = load(&db, &token, &Progress::default())?;
        assert_eq!(restored.world.layers, world.layers);
        assert_eq!(restored.chunks, clip.chunks);
        std::fs::remove_dir(mobs)?;
        assert!(load(&db, &token, &Progress::default()).is_err());
        Ok(())
    }

    #[test]
    fn restoring_a_copy_checks_sidecars_and_selected_external_payloads() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("source");
        fixture::generate(&path, 1, false)?;
        for layer in ["entities", "poi"] {
            std::fs::create_dir(path.join(layer))?;
        }
        let db = Connection::open_in_memory()?;
        let mut selection = Selection::default();
        selection.set(1, 0, true);
        let publish = || -> Result<_> {
            let clip = Clipboard::copy(Arc::new(World::open(&path)?), &selection)?;
            Ok(ticket(&save(&db, &clip)?.1).unwrap())
        };
        let progress = Progress::default();
        for layer in ["entities", "poi", "region"] {
            let folder = path.join(layer);
            if layer != "region" {
                let token = publish()?;
                std::fs::write(folder.join("r.0.0.mca"), [0; 8192])?;
                assert!(load(&db, &token, &progress).is_err(), "{layer}");
            }
            let token = publish()?;
            std::fs::write(folder.join("c.2.0.mcc"), [0])?;
            assert_eq!(load(&db, &token, &progress)?.count, 1);
            let selected = folder.join("c.1.0.mcc");
            std::fs::write(&selected, [1])?;
            assert!(load(&db, &token, &progress).is_err(), "{layer}");
            let token = publish()?;
            assert_eq!(load(&db, &token, &progress)?.count, 1);
            std::fs::remove_file(selected)?;
            assert!(load(&db, &token, &progress).is_err(), "{layer}");
        }
        Ok(())
    }

    #[test]
    fn existing_clipboards_remain_readable_across_schema_upgrades() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("world");
        fixture::generate(&path, 1, false)?;
        let db = Connection::open_in_memory()?;
        let mut selected = Selection::default();
        selected.set(1, 0, true);
        let clip = Clipboard::copy(Arc::new(World::open(&path)?), &selected)?;
        let token = ticket(&save(&db, &clip)?.1).unwrap();
        let progress = Progress::default();
        for sql in [
            "ALTER TABLE clipboard DROP COLUMN folder",
            "UPDATE clipboard SET revision=NULL",
            "ALTER TABLE clipboard DROP COLUMN revision",
            "ALTER TABLE clipboard DROP COLUMN inputs",
        ] {
            db.execute_batch(sql)?;
            assert_eq!(load(&db, &token, &progress)?.chunks, clip.chunks);
        }
        let latest = ticket(&save(&db, &clip)?.1).unwrap();
        assert_eq!(load(&db, &latest, &progress)?.chunks, clip.chunks);
        db.execute_batch("UPDATE clipboard SET revision=x'ff'")?;
        assert!(load(&db, &latest, &progress).is_err());
        Ok(())
    }

    #[test]
    fn same_slots_with_new_terrain_require_a_fresh_copy() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("source");
        let replacement = tmp.path().join("other");
        fixture::generate(&path, 2, false)?;
        fixture::generate(&replacement, 2, true)?;
        let db = Connection::open_in_memory()?;
        let mut selected = Selection::default();
        selected.set(0, 0, true);
        let clip = Clipboard::copy(Arc::new(World::open(&path)?), &selected)?;
        let (_, metadata) = save(&db, &clip)?;
        let token = ticket(&metadata).unwrap();
        let progress = Progress::default();
        // A change in an entirely different region is irrelevant.
        for file in ["region/r.-1.0.mca", "region/r.0.0.mca"] {
            assert_eq!(load(&db, &token, &progress)?.count, 1);
            std::fs::copy(replacement.join(file), path.join(file))?;
        }
        let current = Arc::new(World::open(&path)?);
        assert_eq!(current.selected(&selected), selected);
        let failure = load(&db, &token, &progress)
            .err()
            .expect("accepted changed terrain");
        assert_eq!(
            failure.to_string(),
            "Source files changed. Reload the source world and copy the chunks again."
        );
        let fresh = Clipboard::copy(current, &selected)?;
        let (_, next) = save(&db, &fresh)?;
        assert_eq!(load(&db, &ticket(&next).unwrap(), &progress)?.count, 1);
        Ok(())
    }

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
        let cancelled = Progress::default();
        cancelled.cancel();
        assert!(load(&other, &token, &cancelled).is_err());
        let progress = Progress::default();
        let decoded = load(&other, &token, &progress)?;
        assert_eq!((progress.completed(), progress.total_regions()), (4, 4));
        assert_eq!(decoded.chunks, clip.chunks);
        assert_eq!(decoded.world.base, clip.world.base);
        assert_eq!(decoded.count, 1025);
        let (_, next) = save(&other, &clip)?;
        assert_ne!(meta, next);
        assert!(load(&other, &token, &Progress::default()).is_err());
        std::fs::remove_file(path.join("region/r.0.-1.mca"))?;
        assert!(load(&other, &ticket(&next).unwrap(), &Progress::default()).is_err());
        Ok(())
    }
}
