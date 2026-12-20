//! Cooperative cancellation for staged copies. Only the worker publishing
//! the finished output can move a running operation past the cancellation point.
use anyhow::{Result, ensure};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Waiting,
    Preparing,
    Writing {
        layer: &'static str,
        done: usize,
        total: usize,
    },
    Cancelling,
    Publishing,
    Finished,
}

impl Phase {
    pub fn cancellable(self) -> bool {
        matches!(self, Self::Preparing | Self::Writing { .. })
    }
}

#[derive(Default)]
pub struct WriteProgress {
    phase: Mutex<Phase>,
    stop: AtomicBool,
    done: AtomicUsize,
    #[cfg(test)]
    cancel_after_first: bool,
}

impl WriteProgress {
    pub fn phase(&self) -> Phase {
        let phase = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        match *phase {
            Phase::Writing { layer, total, .. } => Phase::Writing {
                layer,
                total,
                done: self.done.load(Ordering::Relaxed),
            },
            p => p,
        }
    }

    /// A successful request guarantees this operation will never publish
    /// its temporary directory. The worker may still have files to close.
    pub fn cancel(&self) -> bool {
        let mut phase = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        if !phase.cancellable() {
            return false;
        }
        *phase = Phase::Cancelling;
        self.stop.store(true, Ordering::Release);
        true
    }

    pub fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    pub(crate) fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "Save cancelled");
        Ok(())
    }

    pub(super) fn begin(&self) -> Result<Active<'_>> {
        let mut phase = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(*phase == Phase::Waiting, "Write progress already used");
        *phase = Phase::Preparing;
        Ok(Active(self))
    }

    pub(super) fn layer(&self, layer: &'static str, total: usize) -> Result<()> {
        let mut phase = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        self.check()?;
        self.done.store(0, Ordering::Relaxed);
        *phase = Phase::Writing {
            layer,
            done: 0,
            total,
        };
        Ok(())
    }

    pub(super) fn prepared(&self) {
        self.done.fetch_add(1, Ordering::Relaxed);
        #[cfg(test)]
        if self.cancel_after_first {
            self.cancel();
        }
    }

    /// The lock serializes this transition with cancel. Never check the
    /// flag and publish in separate steps without holding the lock.
    pub(super) fn publishing(&self) -> Result<()> {
        let mut phase = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        self.check()?;
        *phase = Phase::Publishing;
        Ok(())
    }
}

pub(super) struct Active<'a>(&'a WriteProgress);

impl Drop for Active<'_> {
    fn drop(&mut self) {
        *self.0.phase.lock().unwrap_or_else(|e| e.into_inner()) = Phase::Finished;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn abort_after_a_real_region_is_prepared_removes_the_entire_stage() -> Result<()> {
        use crate::{
            fixture,
            operations::{Changes, Edit, apply_tracked},
            sections::Sections,
            selection::Selection,
            world::World,
        };
        use std::fs;
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source");
        fixture::generate(&src, 2, false)?;
        let w = World::open(&src)?;
        let before = fs::read(src.join("region/r.0.0.mca"))?;
        let mut sel = Selection::default();
        for r in w.regions.keys() {
            let (x, z) = r.chunk(0);
            sel.set(x, z, true);
        }
        let fields = Changes::parse("InhabitedTime=2345", false)?;
        let script = Changes::parse(r#"Script: region.putLong("LastUpdate", 9)"#, false)?;
        let sections = Sections::parse("3", 0)?;
        let dst = tmp.path().join("copy");
        for edit in [
            Edit::Change(&fields),
            Edit::Change(&script),
            Edit::Delete,
            Edit::Compact,
            Edit::Export,
            Edit::Paste {
                source: &w,
                overwrite: true,
                offset: (1, 0),
                destination: None,
                sections: Some(&sections),
            },
        ] {
            let progress = WriteProgress {
                cancel_after_first: true,
                ..Default::default()
            };
            let result = apply_tracked(&w, &sel, edit, &dst, 2, &progress);
            assert!(progress.cancelled(), "{result:?}");
            assert!(result.is_err());
            assert!(!dst.exists());
            assert_eq!(
                fs::read_dir(tmp.path())?.count(),
                1,
                "temporary stage remained"
            );
            assert_eq!(fs::read(src.join("region/r.0.0.mca"))?, before);
        }
        let progress = WriteProgress::default();
        apply_tracked(&w, &sel, Edit::Export, &dst, 2, &progress)?;
        assert_eq!(World::open(&dst)?.count, 4);
        assert_eq!(progress.phase(), Phase::Finished);
        assert!(!progress.cancel());
        Ok(())
    }

    #[test]
    fn cancellation_and_publication_are_mutually_exclusive() -> Result<()> {
        for cancel in [true, false] {
            let p = WriteProgress::default();
            assert!(!p.cancel());
            let active = p.begin()?;
            p.layer("region", 4)?;
            p.prepared();
            assert_eq!(
                p.phase(),
                Phase::Writing {
                    layer: "region",
                    done: 1,
                    total: 4
                }
            );
            if cancel {
                assert!(p.cancel());
                assert!(p.publishing().is_err());
                assert!(p.layer("entities", 3).is_err());
            } else {
                p.publishing()?;
                assert!(!p.cancel());
            }
            drop(active);
            assert_eq!(p.phase(), Phase::Finished);
            assert_eq!(p.cancelled(), cancel);
            assert!(!p.cancel());
            assert!(p.begin().is_err());
        }
        Ok(())
    }
}
