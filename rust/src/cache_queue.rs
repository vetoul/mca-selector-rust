//! Bounded workers for PNG exports and SQLite cache warming.
//!
//! Sorted region names often put entire towns in one contiguous range and
//! empty outskirts in another. Claim one region at a time so a slow decode
//! never leaves the other workers waiting for the rest of its range.
use crate::selection::Region;
use anyhow::Result;
use rayon::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Workers claim one index at a time. Only the counter is shared between
/// them, so each SQLite connection stays on the thread using it.
pub(crate) struct RegionQueue {
    next: AtomicUsize,
    len: usize,
}

impl RegionQueue {
    pub(crate) fn new(len: usize) -> Self {
        Self {
            next: AtomicUsize::new(0),
            len,
        }
    }

    pub(crate) fn drain(&self, mut render: impl FnMut(usize) -> Result<()>) -> Result<()> {
        // The indices only address immutable inputs. After an error let
        // in-flight regions finish, but stop handing out further indices.
        loop {
            let index = self.next.fetch_add(1, Relaxed);
            if index >= self.len {
                return Ok(());
            }
            render(index).inspect_err(|_| self.next.store(self.len, Relaxed))?;
        }
    }
}

pub(crate) fn for_each_region<T>(
    regions: &[Region],
    open: impl Fn() -> Result<T> + Sync,
    render: impl Fn(&mut T, Region) -> Result<()> + Sync,
) -> Result<()> {
    let queue = RegionQueue::new(regions.len());
    let workers = regions.len().min(rayon::current_num_threads()).min(4);
    (0..workers).into_par_iter().try_for_each(|_| {
        let mut local = None;
        queue.drain(|i| {
            let cache = match &mut local {
                Some(cache) => cache,
                None => local.insert(open()?),
            };
            render(cache, regions[i])
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        sync::{Mutex, mpsc},
        time::Duration,
    };

    #[test]
    fn another_worker_can_finish_the_queue_while_the_first_region_is_busy() -> Result<()> {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build()?;
        let regions: Vec<_> = (0..64).map(|i| Region(i, -1)).collect();
        let seen: Vec<_> = regions.iter().map(|_| AtomicUsize::new(0)).collect();
        let opened = AtomicUsize::new(0);
        let (done, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        pool.install(|| {
            for_each_region(
                &regions,
                || {
                    opened.fetch_add(1, Relaxed);
                    Ok(Cell::new(0))
                },
                |local, pos| {
                    seen[pos.0 as usize].fetch_add(1, Relaxed);
                    local.set(local.get() + 1);
                    match pos.0 {
                        0 => assert_eq!(
                            wait.lock().unwrap().recv_timeout(Duration::from_secs(10))?,
                            63
                        ),
                        63 => done.send(local.get())?,
                        _ => {}
                    }
                    Ok(())
                },
            )
        })?;
        assert_eq!(opened.load(Relaxed), 2);
        assert!(seen.iter().all(|n| n.load(Relaxed) == 1));
        Ok(())
    }

    #[test]
    fn failed_delivery_stops_the_next_worker_before_it_renders() {
        let queue = RegionQueue::new(8);
        let mut attempted = Vec::new();
        let result = queue.drain(|index| {
            attempted.push(index);
            anyhow::ensure!(index < 2, "encoder stopped");
            Ok(())
        });
        assert_eq!(result.unwrap_err().to_string(), "encoder stopped");
        queue
            .drain(|_| panic!("claimed work after an error"))
            .unwrap();
        assert_eq!(attempted, [0, 1, 2]);
    }

    #[test]
    fn empty_and_failed_jobs_do_not_open_unnecessary_connections() -> Result<()> {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build()?;
        let opened = AtomicUsize::new(0);
        let calls = AtomicUsize::new(0);
        let run = |regions: &[Region]| {
            pool.install(|| {
                for_each_region(
                    regions,
                    || {
                        opened.fetch_add(1, Relaxed);
                        Ok(())
                    },
                    |_, _| {
                        calls.fetch_add(1, Relaxed);
                        anyhow::bail!("read failure")
                    },
                )
            })
        };
        run(&[])?;
        assert_eq!(opened.load(Relaxed), 0);
        let err = run(&[Region(0, 0), Region(1, 0)]).unwrap_err();
        assert_eq!(err.to_string(), "read failure");
        assert_eq!(opened.load(Relaxed), 1);
        assert_eq!(calls.load(Relaxed), 1);
        Ok(())
    }
}
