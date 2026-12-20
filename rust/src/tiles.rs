use crate::{
    selection::{Region, Selection},
    world::World,
};
use anyhow::{Context, Result, ensure};
use conic_worldmap::{RenderOptions, RenderRequest, WorldMap};
use image::RgbaImage;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const WIDTH: usize = 512;
const BYTES: usize = WIDTH * WIDTH * 4;

pub fn cache_path() -> Result<PathBuf> {
    let path = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("MCA Selector");
    fs::create_dir_all(&path)?;
    Ok(path.join("tiles.sqlite"))
}

/// A connection belongs to a worker. Only the persistent SQLite cache is shared.
pub struct Tiles {
    db: Connection,
    root: PathBuf,
    key: String,
    options: RenderOptions,
}

fn fingerprint(path: &Path) -> Result<String> {
    let m = path.metadata()?;
    Ok(format!(
        "{}:{}",
        m.len(),
        m.modified()?.duration_since(UNIX_EPOCH)?.as_nanos()
    ))
}

impl Tiles {
    pub fn open(root: &Path, db: &Path, shading: bool) -> Result<Self> {
        let db = Connection::open(db)?;
        db.busy_timeout(Duration::from_secs(4))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            PRAGMA cache_size=-2048;
            CREATE TABLE IF NOT EXISTS tiles(
                world TEXT, x INTEGER, z INTEGER, stamp TEXT NOT NULL,
                saved INTEGER NOT NULL, data BLOB NOT NULL,
                PRIMARY KEY(world,x,z)
            ) WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS oldest_tile ON tiles(saved);",
        )?;
        let key = format!(
            "v1:{}:{}:{}",
            root.canonicalize()?.display(),
            fingerprint(&root.join("level.dat"))?,
            shading
        );
        Ok(Self {
            db,
            root: root.to_owned(),
            key,
            options: RenderOptions {
                shading,
                ..Default::default()
            },
        })
    }
    pub fn tile(&self, r: Region) -> Result<Vec<u8>> {
        let path = self.root.join("region").join(r.name());
        let stamp = fingerprint(&path)?;
        let row: Option<Vec<u8>> = self
            .db
            .query_row(
                "SELECT data FROM tiles WHERE world=?1 AND x=?2 AND z=?3 AND stamp=?4",
                params![self.key, r.0, r.1, stamp],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(data) = row
            && let Ok(pixels) = lz4_flex::block::decompress(&data, BYTES)
            && pixels.len() == BYTES
        {
            return Ok(pixels);
        }
        let pixels = render(&self.root, r, &self.options)?;
        ensure!(
            stamp == fingerprint(&path)?,
            "region changed while rendering"
        );
        let packed = lz4_flex::block::compress(&pixels);
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64;
        self.db.execute(
            "INSERT OR REPLACE INTO tiles(world,x,z,stamp,saved,data) VALUES(?,?,?,?,?,?)",
            params![self.key, r.0, r.1, stamp, now, packed],
        )?;
        // Limit stored tile count independently of the visible texture budget.
        if self
            .db
            .query_row("SELECT count(*) FROM tiles", [], |row| row.get::<_, i64>(0))?
            > 2048
        {
            self.db.execute("DELETE FROM tiles WHERE (world,x,z) IN (SELECT world,x,z FROM tiles ORDER BY saved LIMIT 128)",[])?;
        }
        Ok(pixels)
    }
}

fn render(root: &Path, r: Region, options: &RenderOptions) -> Result<Vec<u8>> {
    let world = WorldMap::open(root)?;
    let request = RenderRequest::new(r.0 * 512 + 256, r.1 * 512 + 256, 512, 512);
    Ok(world.render(&request, options)?.pixels)
}

pub fn export_image(
    world: &World,
    selection: &Selection,
    output: &Path,
    db: &Path,
    shading: bool,
) -> Result<()> {
    ensure!(!output.try_exists()?, "output already exists");
    let chosen = world.selected(selection);
    let mut lo = (i32::MAX, i32::MAX);
    let mut hi = (i32::MIN, i32::MIN);
    for (&r, m) in &chosen.regions {
        for i in m.indices() {
            let (x, z) = r.chunk(i);
            lo = (lo.0.min(x), lo.1.min(z));
            hi = (hi.0.max(x), hi.1.max(z));
        }
    }
    ensure!(hi.0 >= lo.0, "no terrain chunks selected");
    let w = (hi.0 - lo.0 + 1) as u64 * 16;
    let h = (hi.1 - lo.1 + 1) as u64 * 16;
    ensure!(
        w * h <= 64 * 1024 * 1024,
        "PNG exceeds 64 megapixels. Export a smaller area."
    );
    let mut output_image = RgbaImage::new(w as u32, h as u32);
    let pixels: &mut [u8] = output_image.as_mut();
    let tiles = Tiles::open(&world.root, db, shading)?;
    for (&r, m) in &chosen.regions {
        let tile = tiles.tile(r)?;
        for i in m.indices() {
            let (x, z) = r.chunk(i);
            for row in 0..16 {
                let src = (((i / 32) * 16 + row) * WIDTH + (i % 32) * 16) * 4;
                let dst =
                    (((z - lo.1) as usize * 16 + row) * w as usize + (x - lo.0) as usize * 16) * 4;
                pixels[dst..dst + 64].copy_from_slice(&tile[src..src + 64]);
            }
        }
    }
    let mut tmp = tempfile::NamedTempFile::new_in(output.parent().context("invalid image path")?)?;
    output_image.write_to(&mut tmp, image::ImageFormat::Png)?;
    tmp.persist_noclobber(output)?;
    Ok(())
}
