//! A clipboard preview needs the copied slots, not a second whole map.
//! Keep a partial header index private until every remaining region is checked.
use super::{Mask, Overrides, Progress, Reader, Region, Selection, World, WorldFiles, check_open};
use crate::operations::WriteProgress;
use anyhow::{Result, ensure};
use rayon::prelude::*;
use std::{collections::BTreeMap, path::Path, sync::Arc};

#[derive(Clone)]
pub struct PasteIndex(Source);

#[derive(Clone)]
enum Source {
    Indexed(Arc<World>),
    Partial(Arc<Partial>),
}

struct Partial {
    files: WorldFiles,
    headers: BTreeMap<Region, Mask>,
}

impl PasteIndex {
    pub fn indexed(world: Arc<World>) -> Self {
        Self(Source::Indexed(world))
    }

    pub fn base(&self) -> &Path {
        match &self.0 {
            Source::Indexed(world) => &world.base,
            Source::Partial(index) => &index.files.base,
        }
    }

    /// Resolve the original dimension and redirected layers exactly as on
    /// reopen. The revision still covers every layer and external chunk.
    pub fn open(
        base: &Path,
        key: &str,
        folder: Option<&Path>,
        paths: Overrides<'_>,
        selected: &Selection,
        revision: Option<&[u8]>,
        progress: &Progress,
    ) -> Result<Self> {
        let check = || check_open(progress);
        check()?;
        ensure!(
            !selected.inverted && !selected.regions.is_empty(),
            "invalid clipboard selection"
        );
        let (list, name) =
            World::saved_dimension(base, key, folder, paths.region.is_some(), progress)?;
        let files = list.resolve(Some(&name), paths, &check)?;
        if let Some(expected) = revision {
            ensure!(
                expected == files.revision.selection_stamp(selected),
                "Source files changed. Reload the source world and copy the chunks again."
            );
        }
        check()?;
        progress.begin_regions(selected.regions.len());
        // A selection touching every region needs the entire index now.
        // Build it once and keep it available for the eventual import.
        if selected.regions.len() == files.revision.terrain().len() {
            let world = files.index(check, || progress.finish_region())?;
            ensure!(
                selected.regions.iter().all(|(r, mask)| {
                    !mask.is_empty()
                        && world
                            .regions
                            .get(r)
                            .is_some_and(|present| present.intersect(**mask) == **mask)
                }),
                "source no longer contains the copied chunks"
            );
            return Ok(Self::indexed(Arc::new(world)));
        }
        let headers = selected
            .regions
            .par_iter()
            .map(|(&r, mask)| {
                check()?;
                ensure!(
                    files.revision.has_region("region", r),
                    "source no longer contains the copied chunks"
                );
                let present = Reader::occupancy(&files.layers.region, r)?;
                ensure!(
                    !mask.is_empty() && present.intersect(**mask) == **mask,
                    "source no longer contains the copied chunks"
                );
                progress.finish_region();
                Ok((r, present))
            })
            .collect::<Result<_>>()?;
        check()?;
        Ok(Self(Source::Partial(Arc::new(Partial { files, headers }))))
    }

    /// The save worker completes the index and retains the original revision
    /// for the checks before writing and immediately before publication.
    pub fn complete(&self, progress: &WriteProgress) -> Result<Arc<World>> {
        progress.check()?;
        let index = match &self.0 {
            Source::Indexed(world) => return Ok(world.clone()),
            Source::Partial(index) => index,
        };
        progress.layer("clipboard", index.files.revision.terrain().len())?;
        let world = index.files.clone().index_with(
            || progress.check(),
            || progress.prepared(),
            |region| index.headers.get(&region).copied(),
        )?;
        world.check_revision(progress)?;
        Ok(Arc::new(world))
    }
}
