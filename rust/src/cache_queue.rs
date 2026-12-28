//! Bounded workers for PNG exports and SQLite cache warming.
//!
//! Sorted region names often put entire towns in one contiguous range and
//! empty outskirts in another. Claim one region at a time so a slow decode
//! never leaves the other workers waiting for the rest of its range.
use crate::selection::Region;
use anyhow::Result;
use rayon::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

pub(crate) fn for_each_region<T>(
    regions: &[Region],
    open: impl Fn() -> Result<T> + Sync,
    render: impl Fn(&T, Region) -> Result<()> + Sync,
) -> Result<()> {
    // Relaxed ordering suffices for allocating unique indices. The region
    // list is immutable and the connection stays on the claiming thread.
    let next = AtomicUsize::new(0);
    let work = || -> Result<()> {
        let claim = || regions.get(next.fetch_add(1, Relaxed));
        let Some(first) = claim() else {
            return Ok(());
        };
        let local = open()?;
        for &region in std::iter::once(first).chain(std::iter::from_fn(claim)) {
            render(&local, region)?;
        }
        Ok(())
    };
    let workers = regions.len().min(rayon::current_num_threads()).min(4);
    (0..workers).into_par_iter().try_for_each(|_| {
        // Let in-flight regions finish before the caller drops the staging
        // directory. Stop handing out more work after the first error.
        work().inspect_err(|_| next.store(regions.len(), Relaxed))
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
