//! Shared progress for world copies, CSV, PNG and terrain-cache jobs.
//! Publication and cancellation must never both succeed.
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
    pub(crate) groovy: crate::groovy::Interrupt,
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
    /// its temporary file or directory. In-flight workers still have files
    /// to close. Cache entries are independent and may remain available.
    pub fn cancel(&self) -> bool {
        let mut phase = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        if !phase.cancellable() {
            return false;
        }
        *phase = Phase::Cancelling;
        self.stop.store(true, Ordering::Release);
        drop(phase);
        self.groovy.cancel();
        true
    }

    pub fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    pub(crate) fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "Save cancelled");
        Ok(())
    }

    /// The temporary file stays in the destination directory. An error,
    /// including cancellation after the very last row, drops it unpublished.
    pub(crate) fn save_file(
        &self,
        output: &std::path::Path,
        write: impl FnOnce(&mut std::fs::File) -> Result<()>,
    ) -> Result<()> {
        let _active = self.begin()?;
        ensure!(!output.try_exists()?, "output already exists");
        let parent = output.parent().unwrap_or_else(|| std::path::Path::new("."));
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        write(temp.as_file_mut())?;
        self.publishing()?;
        temp.persist_noclobber(output)?;
        Ok(())
    }

    pub(super) fn begin(&self) -> Result<Active<'_>> {
        let mut phase = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(*phase == Phase::Waiting, "Write progress already used");
        *phase = Phase::Preparing;
        Ok(Active {
            progress: self,
            waiting_for_dialog: false,
        })
    }

    /// Allow cancellation during a potentially large header scan. Return
    /// to Waiting only after a successful scan, before showing the picker.
    pub(crate) fn before_dialog<T>(&self, scan: impl FnOnce() -> Result<T>) -> Result<T> {
        let mut active = self.begin()?;
        let value = scan()?;
        active.waiting_for_dialog = true;
        drop(active);
        // A cancellation racing the last header wins if it acquired the
        // phase lock first. Once Waiting, only the picker can cancel.
        self.check()?;
        Ok(value)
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
        self.advance(1);
    }

    pub(crate) fn advance(&self, amount: usize) {
        self.done.fetch_add(amount, Ordering::Relaxed);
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

/// Preserve the old file at a private backup path until the caller has
/// checked it against the revision approved in the desktop editor.
#[cfg(windows)]
pub(crate) fn replace(
    path: &std::path::Path,
    replacement: &std::path::Path,
    backup: &std::path::Path,
) -> std::io::Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;
    fn wide(path: &std::path::Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }
    let (dest, source, previous) = (wide(path), wide(replacement), wide(backup));
    // SAFETY: All paths were opened or created by std::fs (no embedded NULs).
    // The three terminated buffers outlive this synchronous call.
    if unsafe {
        ReplaceFileW(
            dest.as_ptr(),
            source.as_ptr(),
            previous.as_ptr(),
            0,
            ptr::null(),
            ptr::null(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub(super) struct Active<'a> {
    progress: &'a WriteProgress,
    waiting_for_dialog: bool,
}

impl Drop for Active<'_> {
    fn drop(&mut self) {
        let mut phase = self
            .progress
            .phase
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *phase = if self.waiting_for_dialog && *phase == Phase::Preparing {
            Phase::Waiting
        } else {
            Phase::Finished
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelling_at_the_last_header_prevents_the_save_dialog_and_write() -> Result<()> {
        let progress = WriteProgress::default();
        let result = progress.before_dialog(|| {
            assert_eq!(progress.phase(), Phase::Preparing);
            assert!(progress.cancel());
            Ok(true)
        });
        assert!(result.is_err());
        assert_eq!(progress.phase(), Phase::Finished);
        assert!(progress.begin().is_err());

        let progress = WriteProgress::default();
        assert!(progress.before_dialog(|| Ok(true))?);
        assert_eq!(progress.phase(), Phase::Waiting);
        assert!(!progress.cancel());
        let _save = progress.begin()?;
        assert!(progress.cancel());
        Ok(())
    }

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
                structure_links: None,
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

    fn stop_after_first() -> WriteProgress {
        WriteProgress {
            cancel_after_first: true,
            ..Default::default()
        }
    }

    #[test]
    fn cancelling_clipboard_index_stops_before_staging() -> Result<()> {
        use crate::{
            fixture,
            operations::ClipboardPaste,
            query::Progress,
            selection::Selection,
            world::{PasteIndex, World},
        };

        let temp = tempfile::tempdir()?;
        let src = temp.path().join("source");
        let dst = temp.path().join("copy");
        fixture::generate(&src, 2, false)?;
        let world = World::open(&src)?;
        let mut chunks = Selection::default();
        chunks.set(0, 0, true);
        let index = PasteIndex::open(
            &world.base,
            world.stored_dimension(),
            Some(&world.root),
            Default::default(),
            &chunks,
            Some(&world.revision.selection_stamp(&chunks)),
            &Progress::default(),
        )?;
        let progress = stop_after_first();
        let paste = ClipboardPaste {
            source: &index,
            overwrite: false,
            structure_links: None,
            offset: (32, 0),
            destination: None,
            sections: None,
        };
        let error = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()?
            .install(|| paste.save(&world, &chunks, &dst, 1, &progress))
            .unwrap_err();
        assert_eq!(error.to_string(), "Save cancelled");
        assert_eq!(progress.done.load(Ordering::Relaxed), 1);
        assert!(progress.cancelled() && progress.phase() == Phase::Finished);
        assert_eq!(std::fs::read_dir(temp.path())?.count(), 1);
        assert!(!dst.exists());
        Ok(())
    }

    #[test]
    fn cancel_during_a_single_large_auxiliary_file() -> Result<()> {
        use crate::{
            fixture,
            operations::{Edit, apply_tracked},
            selection::Selection,
            world::World,
        };
        use std::fs;
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("world");
        fixture::generate(&source, 1, false)?;
        let external = source.join("other 大区");
        fs::create_dir(&external)?;
        let path = external.join("a large backup.dat");
        fs::File::create(&path)?.set_len(17 * 1024 * 1024 + 3)?;
        let world = World::open(&source)?;
        let dst = tmp.path().join("copy");
        let progress = stop_after_first();
        let result = apply_tracked(
            &world,
            &Selection::default(),
            Edit::Compact,
            &dst,
            1,
            &progress,
        );
        assert!(progress.cancelled(), "{result:?}");
        assert!(result.is_err());
        let done = progress.done.load(Ordering::Relaxed);
        assert!(
            done > 0 && done < 18,
            "copied {done} MiB before cancellation"
        );
        assert_eq!(fs::read_dir(tmp.path())?.count(), 1);
        assert_eq!(path.metadata()?.len(), 17 * 1024 * 1024 + 3);
        apply_tracked(
            &world,
            &Selection::default(),
            Edit::Compact,
            &dst,
            1,
            &WriteProgress::default(),
        )?;
        let copied = dst.join(path.strip_prefix(&source)?);
        assert_eq!(copied.metadata()?.len(), path.metadata()?.len());
        assert_eq!(copied.metadata()?.modified()?, path.metadata()?.modified()?);
        Ok(())
    }

    #[test]
    fn interrupted_image_and_csv_leave_no_partial_output() -> Result<()> {
        use crate::{fixture, selection::Selection, tiles, world::World};
        let dir = tempfile::tempdir()?;
        let paths = tempfile::tempdir()?;
        let src = dir.path().join("world");
        fixture::generate(&src, 2, false)?;
        let world = World::open(&src)?;
        let all = Selection {
            inverted: true,
            ..Default::default()
        };
        let selection = world.selected(&all);
        let db = dir.path().join("terrain.db");
        let png = paths.path().join("map.png");
        let csv = paths.path().join("chunks.csv");
        let p = stop_after_first();
        assert!(
            tiles::export_tracked(&world, &all, &png, &db, Default::default(), None, &p).is_err()
        );
        assert!(p.cancelled());
        let p = stop_after_first();
        assert!(selection.save_csv(&csv, &p).is_err());
        assert!(p.cancelled());
        assert_eq!(std::fs::read_dir(paths.path())?.count(), 0);

        tiles::export_image(&world, &all, &png, &db, Default::default())?;
        selection.save_csv(&csv, &Default::default())?;
        let mut expected = Vec::new();
        selection.write(&mut expected)?;
        assert!(all.save_csv(&csv, &Default::default()).is_err());
        #[cfg(windows)]
        {
            let before = std::fs::read(&csv)?;
            let p = stop_after_first();
            let mut edited = selection.clone();
            edited.inverted = !edited.inverted;
            assert!(
                edited
                    .save_csv_with_confirmation(&csv, &p, |_| Ok(true))
                    .is_err()
            );
            assert!(p.cancelled());
            assert_eq!(std::fs::read(&csv)?, before);
            assert_eq!(std::fs::read_dir(paths.path())?.count(), 2);
        }
        assert_eq!(std::fs::read(csv)?, expected);
        assert_eq!(&std::fs::read(png)?[..8], b"\x89PNG\r\n\x1a\n");
        Ok(())
    }

    #[test]
    fn cancelled_cache_build_can_resume_from_the_finished_tiles() -> Result<()> {
        use crate::{fixture, selection::Selection, tiles::Tiles, world::World};
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("world");
        fixture::generate(&src, 2, false)?;
        let world = World::open(&src)?;
        let all = Selection {
            inverted: true,
            ..Default::default()
        };
        let db = dir.path().join("cache.db");
        let progress = stop_after_first();
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build()?;
        let result =
            pool.install(|| Tiles::warm_tracked(&world, &db, Default::default(), &all, &progress));
        assert!(progress.cancelled());
        assert!(result.is_err());
        let rows = || -> Result<i64> {
            Ok(rusqlite::Connection::open(&db)?.query_row(
                "SELECT COUNT(*) FROM tiles",
                [],
                |r| r.get(0),
            )?)
        };
        assert_eq!(rows()?, 1);
        assert_eq!(Tiles::warm(&world, &db, Default::default(), &all)?, 4);
        assert_eq!(rows()?, 4);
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
