//! Copy-on-write operations on a closed, offline world. The original is never opened for writing.
pub use crate::changes::Changes;
use crate::{
    region::{LAYERS, Reader, SECTOR, Timestamps, Writer},
    relocate::{Transfer, transfer_record},
    sections::Sections,
    selection::{Mask, Region, Selection},
    world::{Overrides, PasteIndex, World, WorldPathError},
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry},
    fs::{self, File},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::sync_channel,
    },
    thread,
};

#[path = "layer_writer.rs"]
mod layer_writer;
#[path = "structure_delete.rs"]
mod structure_delete;
#[path = "structure_import.rs"]
mod structure_import;
#[path = "structure_swap.rs"]
mod structure_swap;
pub use crate::write_progress::{Phase, WriteProgress};

/// Reach of an explicitly requested structure-link edit. The dimension
/// option scans generated terrain only, never other dimensions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkScope {
    #[default]
    Nearby,
    Dimension,
}

impl LinkScope {
    pub fn include_distant(on: bool) -> Self {
        if on { Self::Dimension } else { Self::Nearby }
    }

    fn includes(self, at: (i32, i32), start: (i32, i32)) -> bool {
        let radius = structure_delete::RADIUS as u32;
        self == Self::Dimension
            || (at.0.abs_diff(start.0) <= radius && at.1.abs_diff(start.1) <= radius)
    }
}

pub enum Edit<'a> {
    Export,
    Delete,
    /// Also remove references to terrain records deleted in this copy.
    DeleteLinked(LinkScope),
    Compact,
    Import {
        source: &'a World,
        overwrite: bool,
    },
    Paste {
        source: &'a World,
        overwrite: bool,
        /// Reconcile references across the boundary of the pasted terrain.
        structure_links: Option<LinkScope>,
        offset: (i32, i32),
        destination: Option<&'a Selection>,
        sections: Option<&'a Sections>,
    },
    Swap,
    /// Move recorded structure footprints, including links in neighboring terrain.
    SwapLinked(LinkScope),
    Change(&'a Changes),
    Tags(&'a crate::tags::Document),
}

/// Preserve files that the Anvil writer does not own. External payloads are handled
/// by rewrite only if the original header actually points to the .mcc file.
fn copy_auxiliary(src: &Path, dst: &Path, world: &World, progress: &WriteProgress) -> Result<()> {
    // A loose terrain directory can contain arbitrary unrelated files.
    // The region writers already copy referenced external chunk payloads.
    if world.is_terrain_only() {
        return Ok(());
    }
    let active_layer = LAYERS
        .into_iter()
        .find(|layer| src == world.layers.dir(layer));
    let mut external = BTreeMap::<Region, Mask>::new();
    for item in fs::read_dir(src)? {
        progress.check()?;
        let item = item?;
        let name = item.file_name();
        let ty = item.file_type()?;
        let path = item.path();
        ensure!(
            !path.is_symlink() && (ty.is_file() || ty.is_dir()),
            "link or special file in source: {}",
            path.display()
        );
        if (src == world.base && name == "session.lock")
            || LAYERS.iter().any(|layer| path == world.layers.dir(layer))
            || (src == world.root && LAYERS.iter().any(|&layer| name == layer))
        {
            continue;
        }
        if let Some(layer) = active_layer
            && ty.is_file()
            && let Some(file) = name.to_str()
        {
            if Region::parse(file).is_some() {
                continue;
            }
            if let Some((x, z)) = crate::world::external_coords(file) {
                let (r, i) = Region::at(x, z);
                if world.revision.has_region(layer, r) {
                    external.entry(r).or_default().set(i, true);
                    continue;
                }
            }
        }
        let target = dst.join(name);
        if ty.is_dir() {
            fs::create_dir(&target)?;
            copy_auxiliary(&path, &target, world, progress)?;
        } else {
            copy_unmanaged(&path, &target, progress)?;
        }
    }
    // A directory may hold up to 1,024 external files per region. Open each
    // region once. An inline or absent slot does not own a namesake .mcc.
    for (region, slots) in external {
        progress.check()?;
        let mut reader = Reader::open(src, region)?;
        for i in slots.indices() {
            progress.check()?;
            if reader.mask.contains(i) && reader.compression(i)? & 128 != 0 {
                continue;
            }
            let path = reader.external(i);
            let target = dst.join(path.file_name().context("Invalid external path")?);
            copy_unmanaged(&path, &target, progress)?;
        }
    }
    Ok(())
}

fn copy_unmanaged(path: &Path, target: &Path, progress: &WriteProgress) -> Result<()> {
    ensure!(
        !target.try_exists()?,
        "output conflicts with an existing auxiliary file {}",
        path.display()
    );
    crate::copy_file::auxiliary(path, target, progress)
}

pub(crate) fn maybe_open(world: &World, layer: &str, r: Region) -> Result<Option<Reader>> {
    let dir = world.layers.dir(layer);
    let reader = if world.revision.has_region(layer, r) {
        Some(Reader::open(dir, r)?)
    } else {
        None
    };
    if layer == "region" {
        ensure!(
            reader.as_ref().map(|file| &file.mask) == world.regions.get(&r),
            WorldPathError::Changed(dir.join(r.name()))
        );
    }
    Ok(reader)
}
fn mask(reader: &Option<Reader>) -> Mask {
    reader.as_ref().map_or(Mask::default(), |r| r.mask)
}

/// Spill large records and retain existing external compression markers.
fn store_external(
    reader: &Reader,
    slot: usize,
    dst: &Path,
    destination: (i32, i32),
    buf: &mut Vec<u8>,
    new_record: bool,
    progress: &WriteProgress,
) -> Result<()> {
    if new_record {
        spill_encoded(dst, destination, buf)?;
    } else if buf[4] & 128 != 0 {
        let target = dst.join(format!("c.{}.{}.mcc", destination.0, destination.1));
        crate::copy_file::external(&reader.external(slot), &target, progress)?;
    }
    Ok(())
}

fn spill_encoded(dst: &Path, (x, z): (i32, i32), buf: &mut Vec<u8>) -> Result<()> {
    if buf[4] & 128 != 0 || buf.len() > 255 * SECTOR {
        fs::write(dst.join(format!("c.{x}.{z}.mcc")), &buf[5..])?;
        *buf = vec![0, 0, 0, 1, buf[4] | 128];
    }
    Ok(())
}

struct Inputs<'a> {
    world: &'a World,
    selection: &'a Selection,
    edit: &'a Edit<'a>,
    transfer: Option<&'a Transfer<'a>>,
    links: Option<&'a structure_swap::Plan>,
    progress: &'a WriteProgress,
}

fn rewrite(input: &Inputs, r: Region, layer: &str, dst: &Path) -> Result<Option<File>> {
    let Inputs {
        world,
        selection,
        edit,
        transfer,
        links,
        progress,
    } = *input;
    let links = links.filter(|_| layer == "region");
    let selected = selection.mask(r);
    if matches!(edit, Edit::Export) && selected.is_empty() {
        return Ok(None);
    }
    let mut base = maybe_open(world, layer, r)?;
    let tag = match edit {
        Edit::Tags(doc) => doc.layer_edit(layer).filter(|change| change.region == r),
        _ => None,
    };
    let mut import = if layer == "region"
        && let Edit::Paste {
            structure_links: Some(scope),
            ..
        } = edit
    {
        Some(structure_import::Links::new(
            transfer.context("missing import plan")?,
            r,
            mask(&base),
            *scope,
        ))
    } else {
        None
    };
    let prune = if layer == "region"
        && let Edit::DeleteLinked(scope) = edit
    {
        let kept = mask(&base).intersect(selected.inverted());
        let affected = scope.affected(&world.regions, selection, r, kept);
        Some((*scope, affected))
    } else {
        None
    };
    let untouched = match edit {
        Edit::Export => false,
        Edit::Compact => selected.is_empty(),
        Edit::Change(changes) => {
            mask(&base).intersect(selected).is_empty() || !changes.applies_to(layer)
        }
        Edit::Delete | Edit::DeleteLinked(_) => {
            prune.is_none_or(|(_, m)| m.is_empty()) && mask(&base).intersect(selected).is_empty()
        }
        Edit::Import { .. } | Edit::Paste { .. } | Edit::Swap | Edit::SwapLinked(_) => {
            transfer
                .context("Missing transfer plan")?
                .targets
                .mask(r)
                .is_empty()
                && !links.is_some_and(|plan| plan.touches(r))
                && import.as_ref().is_none_or(|p| p.affected.is_empty())
        }
        Edit::Tags(_) => tag.is_none(),
    };
    if untouched {
        return base.map(|file| file.copy_intact(dst, progress)).transpose();
    }
    if let Edit::Change(changes) = edit
        && let Some(stamp) = changes.timestamp
        && !changes.needs_nbt(layer)
    {
        let file = base.context("missing layer for timestamp edit")?;
        return file
            .copy_preserving_layout(dst, progress, Timestamps::Set(&selected, stamp))
            .map(Some);
    }
    let mut incoming: HashMap<Region, Option<Reader>> = HashMap::new();
    let mut slots = Box::new([None; 1024]);
    let mut keep = mask(&base);
    let mut add = Mask::default();
    let mut cut = Mask::default();
    let sections = match edit {
        Edit::Paste { sections, .. } => *sections,
        _ => None,
    };
    let identities = transfer
        .map(|plan| plan.identity_edits(layer, r))
        .unwrap_or_default();
    let partial = sections.is_some_and(|s| !s.all());
    match edit {
        Edit::Export => keep = keep.intersect(selected),
        Edit::Delete | Edit::DeleteLinked(_) => keep = keep.intersect(selected.inverted()),
        _ => {
            if let Some(plan) = transfer {
                let targets = plan.targets.mask(r);
                // Check before dropping any records, including the same-location
                // fast path where the incoming layer may be entirely absent.
                // Partial pastes check the actual shifted range during cut/merge.
                if !partial
                    && layer != "region"
                    && let Some(i) = keep.intersect(targets).indices().next()
                {
                    plan.require_overwrite(layer, r.chunk(i))?;
                }
                keep = keep.intersect(targets.inverted());
                if keep.is_empty()
                    && import.is_none()
                    && plan.same_location()
                    && sections.is_none()
                    && identities.is_empty()
                {
                    let Some(file) = maybe_open(plan.source, layer, r)? else {
                        ensure!(layer != "region", "source region disappeared during import");
                        return Ok(None);
                    };
                    // An entire occupied layer can move in physical order even
                    // when its header is sparse. Never include unselected chunks
                    // or the data from a deleted slot.
                    if !file.mask.is_empty() && file.mask == targets && file.fully_allocated()? {
                        return file
                            .copy_preserving_layout(dst, progress, Timestamps::ClearUnused)
                            .map(Some);
                    }
                    incoming.insert(r, Some(file));
                }
                for i in targets.indices() {
                    let src = plan.origin(r.chunk(i));
                    let (from, j) = Region::at(src.0, src.1);
                    let reader = match incoming.entry(from) {
                        Entry::Occupied(e) => e.into_mut(),
                        Entry::Vacant(e) => e.insert(maybe_open(plan.source, layer, from)?),
                    };
                    let present = reader.as_ref().is_some_and(|file| file.mask.contains(j));
                    if plan.moved_chunk().is_some_and(|[_, to]| src == to) {
                        // The vacated slot gets no record. Terrain alone cannot
                        // establish that the other two layers are also empty.
                        ensure!(
                            !present,
                            "Cannot move into {src:?}. It already has {layer} data"
                        );
                        continue;
                    }
                    if present {
                        add.set(i, true);
                        slots[i] = Some((from, j));
                    } else {
                        ensure!(layer != "region", "source chunk disappeared during import");
                        if partial && mask(&base).contains(i) {
                            keep.set(i, true);
                            cut.set(i, true);
                        }
                    }
                }
            }
        }
    }
    // Include newly occupied slots in the same output-mask check as imports.
    // Check deletions even when the removed slot was the last one in its file.
    if let Some(change) = &tag {
        let i = change.slot;
        ensure!(
            keep.contains(i) == change.before.is_some(),
            "chunk changed since it was opened"
        );
        if let Some(original) = change.before {
            if change.after.is_none() {
                let mut current = Vec::new();
                base.as_mut().context("edited chunk disappeared")?.decode(
                    i,
                    &mut Vec::new(),
                    &mut current,
                )?;
                ensure!(current == original, "chunk changed since it was opened");
                keep.set(i, false);
            }
        } else {
            add.set(i, true);
        }
    }
    if keep.is_empty() && add.is_empty() {
        return Ok(None);
    }
    let mut writer = Writer::create(&dst.join(r.name()))?;
    let (mut buf, mut nbt) = (Vec::new(), Vec::new());
    if let Some(change) = &tag
        && change.before.is_none()
    {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        writer.encode(&mut buf, change.after.context("missing new NBT record")?, 2)?;
        spill_encoded(dst, r.chunk(change.slot), &mut buf)?;
        writer.push(change.slot, stamp.try_into()?, &buf)?;
    }
    let mut old_record = Vec::new();
    // These edits only rewrite slots from a single source, so the header
    // can retain the logical coordinates while we read sequentially.
    let order = match (&base, edit) {
        (Some(file), Edit::Change(_) | Edit::Tags(_) | Edit::Delete | Edit::DeleteLinked(_)) => {
            rayon::iter::Either::Left(file.scan_order(keep))
        }
        _ => rayon::iter::Either::Right(0..1024),
    };
    for i in order {
        progress.check()?;
        let import = import.as_mut().filter(|p| p.affected.contains(i));
        let existing = if slots[i].is_some()
            && (partial || import.is_some())
            && let Some(dst) = base.as_mut().filter(|b| b.mask.contains(i))
        {
            dst.decode(i, &mut buf, &mut old_record)?;
            Some(old_record.as_slice())
        } else {
            None
        };
        let (reader, j) = if let Some((from, slot)) = slots[i] {
            (
                incoming
                    .get_mut(&from)
                    .and_then(Option::as_mut)
                    .context("missing import region")?,
                slot,
            )
        } else if keep.contains(i) {
            (base.as_mut().context("missing base region")?, i)
        } else {
            continue;
        };
        let origin = reader.pos.chunk(j);
        let destination = r.chunk(i);
        // Sidecars can be absent from the source, so use the transfer's
        // origin even when cutting an existing destination record in place.
        let sections = if let (Some(requested), Some(plan)) = (sections, transfer)
            && (slots[i].is_some() || cut.contains(i))
            && let Some(slices) = &plan.structures
        {
            Some(slices.for_source(plan.origin(destination), requested))
        } else {
            sections
        };
        let change = match edit {
            Edit::Change(c) if selected.contains(i) => Some(*c),
            _ => None,
        };
        let stamp = change
            .and_then(|c| c.timestamp)
            .unwrap_or(reader.slots[j].timestamp);
        let relocate = origin != destination
            || (slots[i].is_some()
                && (sections.is_some() || transfer.is_some_and(Transfer::cross_dimension)));
        let update_ids = slots[i].is_some() && identities.contains(i);
        let mut new_record = false;
        if let Some(change) = &tag
            && change.slot == i
            && let (Some(original), Some(replacement)) = (change.before, change.after)
        {
            let codec = reader.decode(j, &mut buf, &mut nbt)?;
            ensure!(
                nbt.as_slice() == original,
                "chunk changed since it was opened"
            );
            writer.encode(&mut buf, replacement, codec)?;
            new_record = true;
        } else if cut.contains(i) {
            let codec = reader.decode(j, &mut buf, &mut nbt)?;
            let mut value = fastnbt::from_bytes(&nbt)?;
            let mut records = crate::nbt_wire::Records::default();
            if sections
                .context("missing vertical range")?
                .cut(&mut value, layer, &mut records)?
            {
                transfer
                    .context("missing import plan")?
                    .require_overwrite(layer, destination)?;
                writer.encode(&mut buf, &records.encode(&value, &nbt)?, codec)?;
                new_record = true;
            }
        } else if relocate
            || update_ids
            || import.is_some()
            || links.is_some_and(|p| p.contains(destination))
        {
            let codec = reader.decode(j, &mut buf, &mut nbt)?;
            if relocate {
                transfer_record(
                    &mut nbt,
                    layer,
                    origin,
                    destination,
                    sections,
                    existing.filter(|_| partial),
                    transfer,
                )?;
                new_record = true;
            } else if update_ids {
                new_record = transfer
                    .context("missing entity identity plan")?
                    .remap_identities(&mut nbt)?;
            }
            if let Some(plan) = links {
                new_record |= plan.apply(destination, &mut nbt)?;
            }
            if let Some(plan) = import {
                new_record |= if slots[i].is_some() {
                    plan.target(destination, &mut nbt, existing)
                } else {
                    plan.neighbor(destination, &mut nbt)
                }
                .with_context(|| format!("Checking imported structure links in {destination:?}"))?;
            }
            if new_record {
                writer.encode(&mut buf, &nbt, codec)?;
            }
        } else if let Some((scope, _)) = prune.filter(|(_, m)| m.contains(i)) {
            let codec = reader.decode(j, &mut buf, &mut nbt)?;
            if structure_delete::prune(scope, &world.regions, selection, destination, &mut nbt)
                .with_context(|| format!("Checking structure links in {destination:?}"))?
            {
                writer.encode(&mut buf, &nbt, codec)?;
                new_record = true;
            }
        } else if let Some(changes) = change.filter(|c| c.needs_nbt(layer)) {
            let location = || format!("Editing chunk {}, {}", destination.0, destination.1);
            let old = reader
                .decode(j, &mut buf, &mut nbt)
                .with_context(location)?;
            let edited = changes
                .apply_to_buffer(&mut nbt, layer, destination, None)
                .with_context(location)?;
            let codec = changes.codec.unwrap_or(old);
            if edited || codec != old {
                writer
                    .encode(&mut buf, &nbt, codec)
                    .with_context(location)?;
                new_record = true;
            }
        } else {
            reader.raw(j, &mut buf)?;
        }
        store_external(reader, j, dst, destination, &mut buf, new_record, progress)?;
        writer.push(i, stamp, &buf)?;
    }
    let mut file = writer.seal()?;
    let check = Reader::verify_staged(&mut file)?;
    ensure!(
        check.len() == keep.len() + add.len()
            && check.intersect(keep) == keep
            && check.intersect(add) == add,
        "region output failed verification"
    );
    Ok(Some(file))
}

#[derive(Clone, Copy)]
enum RegionOrder {
    Parallel,
    Sequential,
}

/// Keep a bounded number of finished files in flight. A slow disk applies
/// backpressure to the Rayon pool without blocking every decoder at each I/O.
/// All handles close and all sync errors propagate before the stage is published.
fn write_regions<Files: IntoIterator<Item = File>>(
    regions: &BTreeSet<Region>,
    workers: usize,
    progress: &WriteProgress,
    order: RegionOrder,
    prepare: impl Fn(Region) -> Result<Files> + Sync,
) -> Result<()> {
    let prepare = |r| -> Result<Files> {
        progress.check()?;
        let files = prepare(r)?;
        progress.prepared();
        Ok(files)
    };
    if regions.len() <= 1 {
        for &r in regions {
            for file in prepare(r)? {
                file.sync_all()?;
            }
        }
        return Ok(());
    }
    let workers = workers.min(regions.len());
    let flush_failed = AtomicBool::new(false);
    thread::scope(|scope| {
        let (send, receive) = sync_channel::<(Region, File)>(2 * workers);
        let receive = Arc::new(Mutex::new(receive));
        let mut threads = Vec::new();
        for _ in 0..workers {
            let queue = receive.clone();
            let failed = &flush_failed;
            threads.push(
                thread::Builder::new().spawn_scoped(scope, move || -> Result<()> {
                    loop {
                        let item = queue
                            .lock()
                            .map_err(|_| anyhow::anyhow!("Writer queue poisoned"))?
                            .recv();
                        let Ok((r, file)) = item else { return Ok(()) };
                        if progress.cancelled() {
                            continue;
                        }
                        if let Err(error) = file.sync_all() {
                            failed.store(true, Ordering::Release);
                            return Err(error).with_context(|| format!("Flushing {}", r.name()));
                        }
                    }
                })?,
            );
        }
        drop(receive);
        let enqueue = |&r: &Region| -> Result<()> {
            // The worker join below returns the original I/O error. Avoid
            // starting more callbacks once a failed flush is known.
            ensure!(!flush_failed.load(Ordering::Acquire), "File sync failed");
            for file in prepare(r)? {
                send.send((r, file)).context("File sync workers stopped")?;
            }
            Ok(())
        };
        let prepared = match order {
            RegionOrder::Sequential => regions.iter().try_for_each(enqueue),
            RegionOrder::Parallel => regions.par_iter().try_for_each(enqueue),
        };
        drop(send);
        for handle in threads {
            handle
                .join()
                .map_err(|_| anyhow::anyhow!("File sync worker failed"))??;
        }
        prepared
    })
}

#[cfg(all(windows, test))]
#[test]
fn ordered_writes_stop_on_a_failed_flush_and_report_its_region() -> Result<()> {
    use std::sync::atomic::AtomicUsize;

    let temp = tempfile::tempdir()?;
    let path = temp.path().join("read-only-handle");
    fs::write(&path, b"unchanged")?;
    let regions = (0..32).map(|x| Region(x, -1)).collect();
    let calls = AtomicUsize::new(0);
    let error = write_regions(
        &regions,
        1,
        &WriteProgress::default(),
        RegionOrder::Sequential,
        |r| {
            assert_eq!(r.0 as usize, calls.fetch_add(1, Ordering::Relaxed));
            // Windows requires write access for FlushFileBuffers.
            Ok([File::open(&path)?])
        },
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("Flushing r.0.-1.mca"),
        "{error:#}"
    );
    // One failed file, two queued handles and at most one blocked sender.
    assert!((1..=4).contains(&calls.into_inner()));
    assert_eq!(fs::read(path)?, b"unchanged");
    Ok(())
}

pub fn apply(world: &World, selection: &Selection, edit: Edit, output: &Path) -> Result<()> {
    apply_with_writers(world, selection, edit, output, 4)
}

pub fn apply_with_writers(
    world: &World,
    selection: &Selection,
    edit: Edit,
    output: &Path,
    writers: usize,
) -> Result<()> {
    apply_tracked(
        world,
        selection,
        edit,
        output,
        writers,
        &WriteProgress::default(),
    )
}

/// Prepare a new copy with cooperative cancellation up to the final rename.
pub fn apply_tracked(
    world: &World,
    selection: &Selection,
    edit: Edit,
    output: &Path,
    writers: usize,
    progress: &WriteProgress,
) -> Result<()> {
    let _active = progress.begin()?;
    apply_active(
        world,
        selection,
        edit,
        output,
        writers,
        Overrides::default(),
        progress,
    )
}

/// Complete any deferred clipboard reads under the same cancellation
/// guard as the copy. The file chooser has closed by this point.
pub struct ClipboardPaste<'a> {
    pub source: &'a PasteIndex,
    pub overwrite: bool,
    pub structure_links: Option<LinkScope>,
    pub offset: (i32, i32),
    pub destination: Option<&'a Selection>,
    pub sections: Option<&'a Sections>,
}

impl ClipboardPaste<'_> {
    pub fn save(
        self,
        world: &World,
        selection: &Selection,
        output: &Path,
        writers: usize,
        progress: &WriteProgress,
    ) -> Result<()> {
        let _active = progress.begin()?;
        let source = self.source.complete(progress)?;
        let edit = Edit::Paste {
            source: &source,
            overwrite: self.overwrite,
            structure_links: self.structure_links,
            offset: self.offset,
            destination: self.destination,
            sections: self.sections,
        };
        apply_active(
            world,
            selection,
            edit,
            output,
            writers,
            Overrides::default(),
            progress,
        )
    }
}

/// Export a selection, optionally targeting separate, new layer paths.
pub fn export_layers(
    world: &World,
    selection: &Selection,
    output: &Path,
    writers: usize,
    paths: Overrides,
) -> Result<()> {
    let progress = WriteProgress::default();
    let _active = progress.begin()?;
    apply_active(
        world,
        selection,
        Edit::Export,
        output,
        writers,
        paths,
        &progress,
    )
}

fn apply_active(
    world: &World,
    selection: &Selection,
    edit: Edit,
    output: &Path,
    writers: usize,
    paths: Overrides,
    progress: &WriteProgress,
) -> Result<()> {
    ensure!(
        (1..=128).contains(&writers),
        "write thread count out of range"
    );
    ensure!(
        !output.try_exists()?,
        WorldPathError::DestinationExists(output.to_owned())
    );
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    ensure!(
        !world.contains(&parent),
        WorldPathError::InsideWorld(output.to_owned())
    );
    // An empty selection of generated terrain cannot invalidate a link.
    // Avoid parsing unrelated chunks for a no-op dimension scan.
    let edit = match edit {
        Edit::DeleteLinked(LinkScope::Dimension)
            if !world.selection_masks(selection).any(|(_, m)| !m.is_empty()) =>
        {
            Edit::Delete
        }
        other => other,
    };
    let check_inputs = || -> Result<()> {
        world.check_revision(progress)?;
        if let Edit::Import { source, .. } | Edit::Paste { source, .. } = &edit
            && !std::ptr::eq(world, *source)
        {
            source
                .check_revision(progress)
                .context("Checking import source")?;
        }
        Ok(())
    };
    check_inputs()?;
    if let Edit::Tags(document) = &edit {
        document.validate_source(world)?;
    }
    let transfer = match &edit {
        Edit::Swap | Edit::SwapLinked(_) => Some(Transfer::swap(world, selection)?),
        Edit::Import { source, overwrite }
        | Edit::Paste {
            source, overwrite, ..
        } => {
            ensure!(
                !source.contains(&parent),
                WorldPathError::InsideImport(output.to_owned())
            );
            let (offset, destination, sections) = match &edit {
                Edit::Paste {
                    offset,
                    destination,
                    sections,
                    ..
                } => (*offset, *destination, *sections),
                _ => ((0, 0), None, None),
            };
            let mut plan =
                Transfer::import_tracked(world, source, selection, offset, *overwrite, progress)?;
            if let Some(clip) = destination {
                plan.restrict(clip);
            }
            if let Some(slice) = sections.filter(|s| !s.all()) {
                plan.structures = Some(crate::structure_slice::Plan::prepare(
                    &plan, world, slice, progress,
                )?);
            }
            plan.prepare_entity_copies(world, sections, progress)?;
            Some(plan)
        }
        _ => None,
    };
    let links = if let Edit::SwapLinked(scope) = &edit {
        Some(structure_swap::Plan::prepare(
            transfer.as_ref().context("missing swap")?,
            *scope,
            progress,
        )?)
    } else {
        None
    };
    progress.check()?;
    let stage = crate::output::Output::new(world, output, &parent, paths)?;
    let data = if matches!(edit, Edit::Export) {
        None
    } else {
        copy_auxiliary(&world.base, stage.root.path(), world, progress)?;
        Some(
            stage
                .root
                .path()
                .join(world.root.strip_prefix(&world.base)?),
        )
    };
    if let Edit::Change(changes) = &edit
        && changes.joins_layers()
    {
        layer_writer::apply(
            world,
            selection,
            changes,
            data.as_deref().context("Missing staged world")?,
            writers,
            progress,
        )?;
        check_inputs()?;
        progress.publishing()?;
        return stage.finish();
    }
    let input = Inputs {
        world,
        selection,
        edit: &edit,
        transfer: transfer.as_ref(),
        links: links.as_ref(),
        progress,
    };
    for (i, layer) in LAYERS.into_iter().enumerate() {
        progress.check()?;
        let dst = match &data {
            None => stage.layer(i).to_owned(),
            Some(path) => path.join(layer),
        };
        let mut regions = BTreeSet::new();
        let dir = world.layers.dir(layer);
        regions.extend(world.revision.regions(layer));
        if let Edit::Tags(doc) = &edit
            && let Some(change) = doc.layer_edit(layer)
        {
            regions.insert(change.region);
        }
        if let Some(plan) = &transfer
            && plan.source.layers.dir(layer).is_dir()
        {
            regions.extend(plan.targets.regions.keys().copied());
        }
        let preserve = !matches!(edit, Edit::Export) && dir.is_dir();
        if !preserve && regions.is_empty() && layer != "region" && paths.get(layer).is_none() {
            continue;
        }
        if paths.any() {
            fs::create_dir_all(dst.parent().context("missing staged layer parent")?)?;
        }
        fs::create_dir(&dst)?;
        progress.layer(layer, regions.len())?;
        write_regions(&regions, writers, progress, RegionOrder::Parallel, |r| {
            rewrite(&input, r, layer, &dst).with_context(|| format!("{layer}/{}", r.name()))
        })?;
        if preserve {
            copy_auxiliary(dir, &dst, world, progress)?;
        }
    }
    check_inputs()?;
    progress.publishing()?;
    stage.finish()
}
