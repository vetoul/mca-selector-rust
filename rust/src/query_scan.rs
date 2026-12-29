//! Run a query against a complete world or a CSV-only inventory.
//! A partial index stays private to the scan until every region succeeds.
use super::{Mask, Progress, Query, Reader, Region, Selection, World, coordinates::Checks};
use crate::{
    region::ScanFile,
    world::{Layers, Revision, WorldFiles},
};
use anyhow::Result;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) enum ScanInput<'a> {
    Indexed(&'a World),
    Preview(&'a World, &'a super::preview::Preview),
    Csv(&'a WorldFiles, &'a mut BTreeMap<Region, Mask>),
}

/// The CSV scanner can inspect layers before a full index exists. Only
/// Border depends on other regions and always uses the indexed variant.
#[derive(Clone, Copy)]
pub(super) struct ScanWorld<'a> {
    pub(super) layers: &'a Layers,
    pub(super) revision: &'a Revision,
    regions: Option<&'a BTreeMap<Region, Mask>>,
}

impl ScanWorld<'_> {
    pub(super) fn neighbors(&self) -> &BTreeMap<Region, Mask> {
        self.regions.expect("Border requires indexed terrain")
    }
}

impl<'a> ScanInput<'a> {
    pub(super) fn view(&self) -> ScanWorld<'a> {
        match self {
            ScanInput::Indexed(index) | ScanInput::Preview(index, _) => ScanWorld {
                layers: &index.layers,
                revision: &index.revision,
                regions: Some(&index.regions),
            },
            ScanInput::Csv(files, _) => ScanWorld {
                layers: &files.layers,
                revision: &files.revision,
                regions: None,
            },
        }
    }

    pub(super) fn select(
        self,
        extra: BTreeSet<Region>,
        limit: Option<&Selection>,
        sequential: bool,
        coordinates: Option<&Checks>,
        progress: Option<&Progress>,
        scan: impl Fn(Region, Mask, Option<ScanFile>) -> Result<Mask> + Sync,
    ) -> Result<Selection> {
        let check = || Query::check_cancelled(progress);
        let run = |pos, mask, opened| -> Result<_> {
            let hits = scan(pos, mask, opened)?;
            if let Some(state) = progress {
                state.finish_region();
            }
            Ok((pos, hits))
        };
        let mut hits = match self {
            ScanInput::Preview(index, preview) => preview.scan(
                &index.regions,
                limit,
                || !progress.is_some_and(Progress::cancelled),
                |pos, mask| run(pos, mask, None),
            )?,
            ScanInput::Indexed(index) => index
                .regions
                .par_iter()
                .map(|(&pos, &mask)| run(pos, mask, None))
                .collect::<Result<Vec<_>>>()?,
            ScanInput::Csv(files, regions) => {
                // A cache miss can validate the header and scan the payloads
                // on the same handle. Produce a complete index for radius
                // expansion and the final revision check, even with a limit.
                *regions = files
                    .revision
                    .regions("region")
                    .map(|pos| (pos, Mask::default()))
                    .collect();
                regions
                    .par_iter_mut()
                    .map(|(&pos, mask)| {
                        check()?;
                        if let Some(known) = coordinates.and_then(|cache| cache.occupancy(pos)) {
                            *mask = known;
                            return run(pos, known, None);
                        }
                        // Excluded regions still need a valid header, but no
                        // timestamps, ordering table or payload read-ahead.
                        let within = limit.map_or(Mask::FULL, |l| l.mask(pos));
                        if within.is_empty() {
                            *mask = Reader::occupancy(&files.layers.region, pos)?;
                            return run(pos, *mask, None);
                        }
                        let sequential = sequential && within == Mask::FULL;
                        let file = ScanFile::open(&files.layers.region, pos, sequential)?;
                        *mask = file.mask();
                        run(pos, *mask, Some(file))
                    })
                    .collect::<Result<Vec<_>>>()?
            }
        };
        if !extra.is_empty() {
            hits.extend(
                extra
                    .into_par_iter()
                    .map(|pos| run(pos, Mask::default(), None))
                    .collect::<Result<Vec<_>>>()?,
            );
        }
        check()?;
        Ok(Selection {
            regions: hits
                .into_iter()
                .filter(|(_, m)| !m.is_empty())
                .map(|(r, m)| (r, m.into()))
                .collect(),
            inverted: false,
        })
    }
}
