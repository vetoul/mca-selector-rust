//! Keep a small number of SQLite connections warm while panning. Each worker
//! has exclusive use of its connection until rendering its batch is done.
use super::{Image, render};
use anyhow::{Result, anyhow};
use mca_selector::{
    overlay::Overlay,
    selection::Region,
    tiles::{self, Display, PreviewRows, PreviewSession, Tiles},
    world::World,
};
use std::sync::{Arc, Mutex};

// Each connection requests a 2 MiB SQLite page cache. More distant
// views can run additional workers without permanently holding those caches.
const IDLE_LIMIT: usize = 4;

/// Hold readers between full-resolution visits. Each view has an
/// independent cancellation token, even when it borrows the same readers.
#[derive(Clone, Default)]
pub struct TilePool(Arc<Mutex<Idle>>);

pub struct TileWorkers {
    pub session: PreviewSession,
    idle: Arc<Mutex<Idle>>,
}

#[derive(Default)]
struct Idle {
    initialized: bool,
    available: Vec<Worker>,
}

struct Worker {
    world: Arc<World>,
    display: Display,
    tiles: Tiles,
}

impl TileWorkers {
    pub fn new(rows: Arc<PreviewRows>, pool: TilePool) -> Self {
        Self {
            session: PreviewSession {
                rows,
                ..Default::default()
            },
            idle: pool.0,
        }
    }

    #[cfg(test)]
    pub fn shares_readers(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.idle, &other.idle)
    }

    fn acquire(
        &self,
        world: &Arc<World>,
        display: Display,
        path: impl FnOnce() -> Result<std::path::PathBuf>,
    ) -> Result<Worker> {
        let mut idle = self.idle.lock().unwrap_or_else(|err| err.into_inner());
        // While the first opener establishes WAL, the user may already
        // have changed resolution. Leave any free readers for the new view.
        anyhow::ensure!(!self.session.progress.cancelled(), "Preview cancelled");
        if let Some(index) = idle
            .available
            .iter()
            .rposition(|worker| Arc::ptr_eq(&worker.world, world) && worker.display == display)
        {
            return Ok(idle.available.swap_remove(index));
        }
        // On an empty profile, establish WAL before sibling connections
        // attempt to upgrade the journal lock. Never hold this lock to render.
        let open = || -> Result<Worker> {
            Ok(Worker {
                tiles: Tiles::for_rendering(world, &path()?, display)?,
                world: world.clone(),
                display,
            })
        };
        if !idle.initialized {
            let worker = open()?;
            idle.initialized = worker.tiles.has_cache();
            return Ok(worker);
        }
        drop(idle);
        open()
    }

    fn release(&self, worker: Worker) {
        // Retry database initialization on the next batch after contention.
        if !worker.tiles.has_cache() {
            return;
        }
        let mut idle = self.idle.lock().unwrap_or_else(|err| err.into_inner());
        if idle.available.len() < IDLE_LIMIT {
            idle.available.push(worker);
        }
    }

    pub fn render_batch(
        &self,
        world: &Arc<World>,
        regions: &[Region],
        overlay: Option<Overlay>,
        display: Display,
        stride: usize,
        wanted: impl Fn(Region) -> bool,
    ) -> Vec<(Region, Result<Image>)> {
        let mut cache = None;
        let mut rendered = Vec::with_capacity(regions.len());
        for &region in regions {
            if self.session.progress.cancelled() {
                break;
            }
            if !wanted(region) {
                continue;
            }
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let worker = match &cache {
                    Some(worker) => worker,
                    None => cache.insert(self.acquire(world, display, tiles::cache_path)?),
                };
                render(
                    &worker.tiles,
                    region,
                    overlay.clone(),
                    stride,
                    &self.session,
                )
            }))
            .unwrap_or_else(|_| Err(anyhow!("Renderer failed")));
            // Keep successful adjacent tiles but never retain a failed connection.
            if result.is_err() {
                cache = None;
            }
            if self.session.progress.cancelled() {
                break;
            }
            rendered.push((region, result));
        }
        if let Some(worker) = cache
            && !self.session.progress.cancelled()
        {
            self.release(worker);
        }
        rendered
    }
}

impl Drop for Idle {
    fn drop(&mut self) {
        // The final connection can checkpoint the WAL. The last view handle
        // often belongs to GPUI, so leave that disk work on a worker.
        if !self.available.is_empty() && rayon::current_thread_index().is_none() {
            let workers = std::mem::take(&mut self.available);
            rayon::spawn(move || drop(workers));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connections_are_exclusive_bounded_and_tied_to_the_world_and_display() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("test world");
        mca_selector::fixture::generate(&root, 1, true)?;
        let db = tmp.path().join("cache.sqlite");
        let first = Arc::new(World::open(&root)?);
        let reload = Arc::new(World::open(&root)?);
        let display = Display::default();
        let changed = Display {
            shading: false,
            ..display
        };
        let pool = TileWorkers::new(Default::default(), Default::default());
        let open = || Ok(db.clone());
        let miss = || Err(anyhow!("cache miss"));
        assert!(pool.acquire(&first, display, miss).is_err());
        let mut workers = Vec::new();
        for _ in 0..IDLE_LIMIT + 2 {
            workers.push(pool.acquire(&first, display, open)?);
            assert!(pool.acquire(&first, display, miss).is_err());
        }
        for worker in workers {
            pool.release(worker);
        }
        assert!(pool.acquire(&reload, display, miss).is_err());
        assert!(pool.acquire(&first, changed, miss).is_err());
        // A new detail view must not even look up the cache directory again.
        let next = TileWorkers::new(pool.session.rows.clone(), TilePool(pool.idle.clone()));
        pool.session.progress.cancel();
        assert!(!next.session.progress.cancelled());
        assert!(
            pool.acquire(&first, display, || panic!("cancelled view reopened SQLite"))
                .is_err()
        );
        let mut leases = Vec::new();
        for _ in 0..IDLE_LIMIT {
            leases.push(next.acquire(&first, display, miss)?);
        }
        assert!(next.acquire(&first, display, miss).is_err());
        let region = Region(0, 0);
        let expected = leases[0].tiles.tile(region)?;
        assert_eq!(expected, leases[1].tiles.tile(region)?);
        let mut other = next.acquire(&first, changed, open)?;
        assert_ne!(expected, other.tiles.tile(region)?);
        // A separate connection can clear both variants even while the
        // previous readers and their prepared statements remain alive.
        let bounds = [0; 4];
        assert_eq!(other.tiles.clear_visible(bounds)?, 2);
        assert_eq!(other.tiles.clear_visible(bounds)?, 0);
        assert_eq!(leases[0].tiles.tile(region)?, expected);
        assert_eq!(other.tiles.clear_visible(bounds)?, 1);
        Ok(())
    }

    #[test]
    fn first_view_under_a_writer_renders_without_pooling_a_disabled_cache() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("world");
        mca_selector::fixture::generate(&root, 1, true)?;
        let db = tmp.path().join("cache.sqlite");
        let world = Arc::new(World::open(&root)?);
        let display = Display::default();
        let pool = TileWorkers::new(Default::default(), Default::default());
        let open = || Ok(db.clone());
        let writer = rusqlite::Connection::open(&db)?;
        writer.execute_batch("PRAGMA journal_mode=WAL; BEGIN IMMEDIATE")?;
        let mut first = pool.acquire(&world, display, open)?;
        assert!(!first.tiles.has_cache());
        let region = Region(0, 0);
        let (image, damage) = first.tiles.preview_at(region, None, 1)?;
        assert!(damage.is_none());
        assert!(first.tiles.clear_visible([0; 4]).is_err());
        pool.release(first);
        assert!(pool.idle.lock().unwrap().available.is_empty());
        assert!(!writer.table_exists(None, "tiles")?);
        writer.execute_batch("ROLLBACK")?;

        let mut retry = pool.acquire(&world, display, open)?;
        assert!(retry.tiles.has_cache());
        assert_eq!(retry.tiles.tile(region)?, image.pixels);
        assert_eq!(retry.tiles.clear_visible([0; 4])?, 1);
        pool.release(retry);
        assert_eq!(pool.idle.lock().unwrap().available.len(), 1);
        Ok(())
    }

    #[test]
    fn cancelled_or_stale_batches_do_not_open_the_cache() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("test world");
        mca_selector::fixture::generate(&root, 1, false)?;
        let world = Arc::new(World::open(&root)?);
        let pool = TileWorkers::new(Default::default(), Default::default());
        let render = |wanted| {
            pool.render_batch(&world, &[Region(0, 0)], None, Display::default(), 1, |_| {
                wanted
            })
        };
        assert!(render(false).is_empty());
        pool.session.progress.cancel();
        assert!(render(true).is_empty());
        assert!(!pool.idle.lock().unwrap().initialized);
        Ok(())
    }
}
