#[cfg(windows)]
#[path = "csv_dialog.rs"]
mod csv_dialog;
use crate::desktop::tr;
use crate::input_paths::InputPaths;
use anyhow::{Context, Result};
use gpui::RenderImage;
use mca_selector::{
    fixture,
    operations::{self, Changes, Edit, LinkScope},
    overlay::Overlay,
    query::Progress,
    selection::{Combine, Region, Selection},
    tiles::{self, Tiles},
    world::{DimensionList, PasteIndex, World},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScriptTarget {
    Filter,
    Change,
    Overlay,
}

impl ScriptTarget {
    // Filter and change fields include a command prefix. Only remove the
    // single separator the loader adds, retaining the author's indentation.
    pub fn body(self, field: &str) -> Option<&str> {
        let source = match self {
            Self::Filter | Self::Change => {
                let body = field.trim_start().strip_prefix("Script:")?;
                body.strip_prefix(' ').unwrap_or(body)
            }
            Self::Overlay => field,
        };
        (!source.trim().is_empty()).then_some(source)
    }

    pub fn save(self, source: &str, progress: &operations::WriteProgress) -> Result<Update> {
        let name = match self {
            Self::Filter => "filter.rhai",
            Self::Change => "change.rhai",
            Self::Overlay => "overlay.rhai",
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title(tr("Save script as…"))
            .set_file_name(name)
            .add_filter("Rhai / Groovy / TXT", &["rhai", "groovy", "txt"])
            .save_file()
        else {
            return Ok(Update::Cancelled);
        };
        mca_selector::script::save_file_tracked(&path, source, progress)?;
        let history = crate::recent::scripts::record(self, &path);
        Ok(Update::SavedScript(self, source.to_owned(), path, history))
    }
}

pub fn load_script(target: ScriptTarget, path: Option<PathBuf>, before: String) -> Result<Update> {
    let Some(path) = path.or_else(|| {
        rfd::FileDialog::new()
            .set_title(tr("Open a local script"))
            .add_filter("Rhai / Groovy / TXT", &["rhai", "groovy", "txt"])
            .pick_file()
    }) else {
        return Ok(Update::Cancelled);
    };
    let content = open_script(target, &path)?;
    let history = crate::recent::scripts::record(target, &path);
    Ok(Update::Script(target, content, path, before, history))
}

pub struct ScriptDraft {
    pub field: String,
    pub syntax: Result<()>,
}

fn open_script(target: ScriptTarget, path: &Path) -> Result<ScriptDraft> {
    // Reject malformed files, but let the author resume a syntactically
    // incomplete draft. Run and Apply always parse the live editor again.
    let source = mca_selector::script::read_file(path)?;
    let field = match target {
        ScriptTarget::Filter | ScriptTarget::Change => format!("Script: {source}"),
        ScriptTarget::Overlay => source,
    };
    let syntax = match target {
        ScriptTarget::Filter => mca_selector::query::Query::parse(&field).map(drop),
        ScriptTarget::Change => Changes::parse(&field, false).map(drop),
        ScriptTarget::Overlay => Overlay::preset(mca_selector::overlay::Metric::Script)
            .with_data(&field)
            .map(drop),
    };
    Ok(ScriptDraft { field, syntax })
}

pub enum Update {
    Statistics(
        mca_selector::overlay::Overlay,
        mca_selector::overlay::Statistics,
    ),
    TrustedSum(
        Arc<Selection>,
        String,
        // Only a Groovy sum needs a settings snapshot. Keep it out of
        // the inline payload carried by every background tile message.
        Box<mca_selector::groovy::ScriptView>,
        mca_selector::overlay::Statistics,
    ),
    GroovyMap(Arc<World>, mca_selector::overlay::MapSession),
    Script(ScriptTarget, ScriptDraft, PathBuf, String, Result<()>),
    SavedScript(ScriptTarget, String, PathBuf, Result<()>),
    ScriptList(ScriptTarget, Vec<PathBuf>),
    Dimensions(DimensionList),
    PngSize(Arc<Selection>, tiles::PngBounds),
    Opened(
        Arc<World>,
        Result<Vec<crate::recent::Recent>>,
        Option<PathBuf>,
        Result<Option<Box<crate::desktop::DimensionView>>>,
    ),
    DimensionView(bool),
    WorldDefaults(Arc<mca_selector::groovy::WorldDefaults>),
    History(Vec<crate::recent::Recent>),
    Reloaded(Arc<World>, Option<Result<Vec<crate::recent::Recent>>>),
    Selection(Arc<Selection>, Selection),
    LoadedSelection(Arc<Selection>, Selection),
    SavedSelection(Arc<Selection>, PathBuf),
    FilteredOutput(Command, Selection),
    Copied(Clipboard),
    Published(crate::clipboard::Publication),
    Placement(Clipboard),
    Inspected(mca_selector::tags::Document),
    SavedTags(PathBuf),
    Cleared(usize),
    Limits(crate::threads::Limits),
    SavesFolder(Option<PathBuf>),
    Timing(Option<crate::trace::Trace>),
    Done(String),
    Cancelled,
}
pub enum Message {
    PreviewReady,
    Placement(Result<mca_selector::relocate::ImportCounts>),
    Fields(Result<mca_selector::changes::fields::Current>),
    Job(Result<Update>),
    Tiles {
        generation: u64,
        requested: Vec<Region>,
        rendered: Vec<(Region, Result<Image>)>,
    },
    Markers(u64, Region, mca_selector::structures::MarkerPreview),
}

fn standalone_region(path: &Path) -> Result<bool> {
    Ok(path.file_name().is_some_and(|n| n == "region")
        && !path.join("region").is_dir()
        && !World::has_terrain_parent(path)?)
}

fn loose_candidate(err: &anyhow::Error) -> bool {
    matches!(
        err.downcast_ref::<mca_selector::world::WorldPathError>(),
        Some(mca_selector::world::WorldPathError::NoRegions(_))
    )
}

pub(crate) fn open_terrain(path: &Path, progress: &Progress) -> Result<Update> {
    finish_open(World::open_terrain(path, progress)?, None, progress)
}

fn desktop_world(
    path: &Path,
    dimension: Option<&str>,
    inputs: &InputPaths,
    progress: &Progress,
) -> Result<World> {
    if dimension.is_none() && !inputs.paths().any() && standalone_region(path)? {
        return World::open_terrain(path, progress);
    }
    match World::open_layers_tracked(path, dimension, inputs.paths(), progress) {
        Err(e) if dimension.is_none() && !inputs.paths().any() && loose_candidate(&e) => {
            World::open_terrain(path, progress)
        }
        result => result,
    }
}

pub fn open_layers(
    path: &Path,
    dimension: Option<&str>,
    inputs: &InputPaths,
    selection: Option<PathBuf>,
    progress: &Progress,
) -> Result<Update> {
    let world = desktop_world(path, dimension, inputs, progress)?;
    finish_open(world, selection, progress)
}

pub fn open_recent(entry: &crate::recent::Recent, progress: &Progress) -> Result<Update> {
    finish_open(entry.open(progress)?, None, progress)
}

/// A directory can disappear while the picker is open. Resolve the exact
/// displayed folder again before reading headers or recording a recent world.
pub fn open_picked(base: &Path, folder: &Path, progress: &Progress) -> Result<Update> {
    let list = DimensionList::discover(base, progress)?;
    let id = list
        .entries()
        .iter()
        .find(|(_, path)| path == folder)
        .map(|(id, _)| id.clone())
        .context("The world paths changed. Reopen this world.")?;
    finish_open(list.open(Some(&id), progress)?, None, progress)
}

fn finish_open(world: World, selection: Option<PathBuf>, progress: &Progress) -> Result<Update> {
    anyhow::ensure!(progress.commit(), "World load cancelled");
    let world = Arc::new(world);
    let recent = crate::recent::record(&world);
    Ok(opened(world, recent, selection))
}

pub(crate) fn opened(
    world: Arc<World>,
    recent: Result<Vec<crate::recent::Recent>>,
    selection: Option<PathBuf>,
) -> Update {
    let view = crate::desktop::DimensionView::load(&world.layers.region);
    Update::Opened(world, recent, selection, view)
}

pub fn open(path: PathBuf, progress: &Progress) -> Result<Update> {
    if standalone_region(&path)? {
        return open_terrain(&path, progress);
    }
    let list = match DimensionList::discover(&path, progress) {
        Err(e) if loose_candidate(&e) => return open_terrain(&path, progress),
        other => other?,
    };
    // A drop of individual .mca files explicitly targets their region folder.
    let explicit_region = path.file_name().is_some_and(|n| n == "region")
        && path.canonicalize()? == list.base().join("region");
    if list.entries().len() > 1 && !explicit_region {
        return Ok(Update::Dimensions(list));
    }
    finish_open(list.open(None, progress)?, None, progress)
}

/// Re-index off the UI thread. Do not fall back to another dimension if
/// the requested one has disappeared or moved since the last successful open.
fn reload(previous: &World, progress: &Progress) -> Result<Update> {
    let world = World::reopen_layers(
        &previous.base,
        previous.stored_dimension(),
        Some(&previous.root),
        InputPaths::current(previous).paths(),
        progress,
    )?;
    anyhow::ensure!(
        world.layers == previous.layers,
        "The world paths changed. Reopen this world."
    );
    Ok(Update::Reloaded(Arc::new(world), None))
}

/// Each job keeps the writer limit in effect when its save dialog opened.
pub struct OutputJob {
    pub writers: usize,
    pub progress: Arc<operations::WriteProgress>,
}

impl OutputJob {
    pub(crate) fn save_copy(
        &self,
        world: &World,
        selection: &Selection,
        edit: Edit,
        path: &Path,
    ) -> Result<()> {
        operations::apply_tracked(world, selection, edit, path, self.writers, &self.progress)
    }

    pub(crate) fn save_import(
        &self,
        world: &World,
        tools: &Tools,
        selection: &Selection,
        sections: Option<&mca_selector::sections::Sections>,
        path: &Path,
    ) -> Result<()> {
        let source = tools.clipboard.as_ref().context("Missing source")?;
        operations::ClipboardPaste {
            source: &source.source,
            offset: tools.offset.context("Missing offset")?,
            overwrite: tools.overwrite,
            structure_links: tools.structure_links,
            destination: tools.limit.then_some(selection),
            sections,
        }
        .save(world, &source.chunks, path, self.writers, &self.progress)
    }
}

pub fn save_document(
    world: Arc<World>,
    document: mca_selector::tags::Document,
    job: &OutputJob,
) -> Result<Update> {
    anyhow::ensure!(document.dirty(), "No tag changes to save");
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr("Save as a new world outside the original"))
        .set_file_name(tr("Edited chunk"))
        .save_file()
    else {
        return Ok(Update::Cancelled);
    };
    let mut selection = Selection::default();
    selection.set(document.x, document.z, true);
    job.save_copy(&world, &selection, Edit::Tags(&document), &path)?;
    Ok(Update::SavedTags(path))
}

pub fn demo() -> Result<Update> {
    let path = tiles::cache_path()?.with_file_name("Windward Isles");
    if !path.try_exists()? {
        let stage = tempfile::tempdir_in(path.parent().unwrap())?;
        let temp = stage.path().join("demo");
        fixture::generate(&temp, 4, true)?;
        std::fs::rename(temp, &path)?;
    }
    open(path, &Progress::default())
}

#[derive(Clone, Copy)]
pub enum Command {
    Open,
    Demo,
    Reload,
    Save,
    Export,
    ExportMatches,
    TrimMatches,
    Delete,
    DeleteLinked,
    Image(tiles::PngScale),
    Source,
    Paste,
    Compact,
    Warm,
    Swap,
    SwapLinked,
    Change(ChangeScope),
}

/// The target belongs to this save action. It must never persist in Tools
/// or replace the user's current selection or its undo history.
#[derive(Clone, Copy)]
pub enum ChangeScope {
    Selected,
    Dimension,
}

impl ChangeScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Selected => "Selection only",
            Self::Dimension => "Whole dimension",
        }
    }

    pub(crate) fn target(self, selection: Arc<Selection>) -> Arc<Selection> {
        match self {
            Self::Selected => selection,
            // Include entity and POI records even where terrain is absent,
            // just like CLI change mode without a selection or query.
            Self::Dimension => Arc::new(Selection {
                inverted: true,
                ..Default::default()
            }),
        }
    }
}

impl Command {
    pub fn move_route(self, world: Option<&World>, selection: &Selection) -> Option<String> {
        if !matches!(self, Self::Swap | Self::SwapLinked) {
            return None;
        }
        let [(x, z), (tx, tz)] = mca_selector::relocate::move_pair(world?, selection)?;
        Some(format!("({x}, {z}) → ({tx}, {tz})"))
    }

    pub const fn progress_label(self) -> &'static str {
        match self {
            Self::Reload => "Reloading world…",
            Self::Demo => "Preparing generated terrain…",
            Self::Open => "Opening world…",
            Self::Save => "Saving selection…",
            Self::Image(_) => "Writing image…",
            Self::TrimMatches => "Creating copy without matches…",
            Self::Delete | Self::DeleteLinked => "Creating copy without selection…",
            Self::ExportMatches => "Copying matching chunks…",
            Self::Export => "Copying selected chunks…",
            Self::Source => "Reading import source…",
            Self::Paste => "Importing to a new copy…",
            Self::Swap | Self::SwapLinked => "Swapping chunks in a new copy…",
            Self::Compact => "Repacking the world…",
            Self::Warm => "Caching terrain…",
            Self::Change(_) => "Applying changes to a new copy…",
        }
    }

    pub fn writes(self) -> bool {
        !matches!(self, Self::Open | Self::Reload | Self::Source)
    }
}

#[derive(Clone)]
pub struct Clipboard {
    source: PasteIndex,
    pub chunks: Arc<Selection>,
    pub count: u64,
    pub center: (i32, i32),
    pub(crate) offset_limits: [std::ops::RangeInclusive<i32>; 2],
}
impl Clipboard {
    pub fn copy(world: Arc<World>, selected: &Selection) -> Result<Self> {
        let chunks = world.selected(selected);
        Self::from_chunks(PasteIndex::indexed(world), chunks)
    }

    pub fn source_base(&self) -> &Path {
        self.source.base()
    }

    pub fn source_world(&self, progress: &operations::WriteProgress) -> Result<Arc<World>> {
        self.source.complete(progress)
    }

    pub(crate) fn from_chunks(source: PasteIndex, chunks: Selection) -> Result<Self> {
        let mut count = 0;
        let (mut x0, mut z0, mut x1, mut z1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for (&r, m) in &chunks.regions {
            count += u64::from(m.len());
            let mut include = |i| {
                let (x, z) = r.chunk(i);
                x0 = x0.min(x);
                z0 = z0.min(z);
                x1 = x1.max(x);
                z1 = z1.max(z);
            };
            if let Some((first, last)) = m.bounds() {
                include(first);
                include(last);
            }
        }
        anyhow::ensure!(count > 0, "Select chunks on the map first");
        // Bound the entire clipboard, even when a destination mask hides the
        // outermost chunks. Editing an offset must not scan the selection again.
        let limits = |min, max| {
            let world = World::HORIZONTAL_CHUNKS;
            world.start.saturating_sub(min)..=(world.end - 1).saturating_sub(max)
        };
        Ok(Self {
            offset_limits: [limits(x0, x1), limits(z0, z1)],
            source,
            chunks: Arc::new(chunks),
            count,
            center: ((x0 + x1).div_euclid(2), (z0 + z1).div_euclid(2)),
        })
    }
}

#[derive(Clone)]
pub struct Tools {
    pub saves_folder: Option<Arc<Path>>,
    pub clipboard: Option<Clipboard>,
    pub offset: Option<(i32, i32)>,
    pub overwrite: bool,
    pub structure_links: Option<LinkScope>,
    pub copy_links: LinkScope,
    pub limit: bool,
    pub vertical: i32,
    pub sections: String,
    pub fields: String,
    pub force: bool,
}
impl Tools {
    pub fn reset_import(&mut self) {
        self.limit = false;
        self.overwrite = false;
        self.structure_links = None;
        self.vertical = 0;
        self.sections = ":".into();
    }
}
impl Default for Tools {
    fn default() -> Self {
        Self {
            saves_folder: None,
            clipboard: None,
            offset: None,
            overwrite: false,
            structure_links: None,
            copy_links: LinkScope::Nearby,
            limit: false,
            vertical: 0,
            sections: ":".into(),
            fields: "InhabitedTime=1200".into(),
            force: false,
        }
    }
}

fn start_directory(custom: Option<&Path>, app_data: Option<PathBuf>) -> Option<PathBuf> {
    custom
        .filter(|dir| dir.is_absolute() && dir.is_dir())
        .map(Path::to_owned)
        .or_else(|| {
            app_data
                .map(|root| root.join(".minecraft").join("saves"))
                .filter(|dir| dir.is_absolute() && dir.is_dir())
        })
}

/// Probe availability only on the dialog worker, so a disconnected drive
/// cannot stall startup or map interaction. Never create a missing directory.
pub fn world_dialog(custom: Option<&Path>) -> rfd::FileDialog {
    let dialog = rfd::FileDialog::new();
    let app_data = std::env::var_os("APPDATA").map(PathBuf::from);
    match start_directory(custom, app_data) {
        Some(dir) => dialog.set_directory(dir),
        None => dialog,
    }
}

pub fn load_selection(
    mode: Combine,
    selection: Arc<Selection>,
    progress: &mca_selector::query::Progress,
) -> Result<Update> {
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr("Load CSV"))
        .add_filter("MCA Selector CSV", &["csv"])
        .pick_file()
    else {
        return Ok(Update::Cancelled);
    };
    read_selection(&path, mode, selection, progress)
}

pub fn read_selection(
    path: &Path,
    mode: Combine,
    selection: Arc<Selection>,
    progress: &mca_selector::query::Progress,
) -> Result<Update> {
    let loaded = Selection::load_tracked(path, progress).with_context(|| {
        format!(
            "{} {}",
            tr("Load CSV"),
            path.file_name().unwrap_or_default().to_string_lossy()
        )
    })?;
    // A mode left over from a filter only applies to an existing selection.
    // Check coordinates, since selected positions can all be outside the world.
    if selection.is_empty() || mode == Combine::Replace {
        return Ok(Update::LoadedSelection(selection, loaded));
    }
    let merged = selection.combine_while(loaded, mode, || !progress.cancelled())?;
    Ok(Update::Selection(selection, merged))
}

pub fn index(
    action: Command,
    world: Option<Arc<World>>,
    saves_folder: Option<&Path>,
    progress: &Progress,
) -> Result<Update> {
    if matches!(action, Command::Open) {
        return world_dialog(saves_folder)
            .set_title(tr("Open a Java world or region directory"))
            .pick_folder()
            .map_or(Ok(Update::Cancelled), |path| open(path, progress));
    }
    let w = world.context("Open a Java world or region directory")?;
    if matches!(action, Command::Reload) {
        return reload(&w, progress);
    }
    if matches!(action, Command::Source) {
        let Some(path) = world_dialog(saves_folder)
            .set_title(tr("Choose a source world or dimension"))
            .pick_folder()
        else {
            return Ok(Update::Cancelled);
        };
        let world = Arc::new(desktop_world(
            &path,
            None,
            &InputPaths::default(),
            progress,
        )?);
        return Ok(Update::Copied(Clipboard::copy(
            world,
            &Selection {
                inverted: true,
                ..Default::default()
            },
        )?));
    }
    unreachable!("only read commands index a world")
}

pub(crate) fn change_destination(world: &World, scope: ChangeScope) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title(format!(
            "{}   ·   {}   ·   {}",
            tr("Save edited copy"),
            tr(scope.label()),
            world.dimensions[world.dimension].0
        ))
        .set_file_name(tr("Edited world"))
        .save_file()
}

pub fn run(
    action: Command,
    world: Option<Arc<World>>,
    selection: Arc<Selection>,
    display: tiles::Display,
    tools: Tools,
    overlay: Option<Overlay>,
    job: &OutputJob,
) -> Result<Update> {
    if matches!(action, Command::Demo) {
        return demo();
    }
    let progress = job.progress.as_ref();
    let dialog = rfd::FileDialog::new();
    let w = world.context("Open a Java world or region directory")?;
    let selection = match action {
        Command::Change(scope) => scope.target(selection),
        _ => selection,
    };
    let count = w.count_selected(&selection);
    if matches!(action, Command::Warm) {
        let all = Selection {
            inverted: true,
            ..Default::default()
        };
        let rendered = Tiles::warm_tracked(
            &w,
            &tiles::cache_path()?,
            display,
            if count == 0 { &all } else { &selection },
            progress,
        )?;
        return Ok(Update::Done(format!(
            "{}   ·   {rendered}",
            tr("Regions rendered")
        )));
    }
    let route = action.move_route(Some(&w), &selection);
    if matches!(action, Command::Swap | Command::SwapLinked) {
        anyhow::ensure!(
            count == 2 || route.is_some(),
            "Select two existing chunks or one chunk and one empty position"
        );
    } else if matches!(action, Command::Paste) {
        anyhow::ensure!(
            tools.clipboard.is_some() && tools.offset.is_some(),
            "Place copied chunks on the map first"
        );
    } else if matches!(action, Command::Save) {
        // Imported CSV masks can include locations outside the current world.
        anyhow::ensure!(
            selection.inverted || !selection.regions.is_empty(),
            "Select chunks on the map first"
        );
    } else if !matches!(
        action,
        Command::Compact | Command::Change(ChangeScope::Dimension)
    ) {
        // Export and trim apply the raw mask to each layer separately.
        // Keep filters, image output and field edits scoped to terrain.
        anyhow::ensure!(
            count > 0
                || matches!(
                    action,
                    Command::Export | Command::Delete | Command::DeleteLinked
                ) && w.has_selected_sidecars(&selection, progress)?,
            "Select chunks on the map first"
        );
    }
    let copy_title = |label| {
        if count == 0 {
            format!("{}   ·   {}", tr("Entity and POI records only"), tr(label))
        } else {
            tr(label).to_owned()
        }
    };
    let changes = if let Command::Change(scope) = action {
        Some(
            mca_selector::changes::fields::parse_for_editor(&tools.fields, tools.force)?
                .with_script_selection(matches!(scope, ChangeScope::Selected)),
        )
    } else {
        None
    };
    let sections = if matches!(action, Command::Paste) {
        let slice = mca_selector::sections::Sections::parse(&tools.sections, tools.vertical)?;
        (!slice.all() || tools.vertical != 0).then_some(slice)
    } else {
        None
    };
    let path = match action {
        #[cfg(windows)]
        Command::Save => csv_dialog::choose()?,
        #[cfg(not(windows))]
        Command::Save => dialog
            .set_title(tr("Save CSV"))
            .add_filter("MCA Selector CSV", &["csv"])
            .set_file_name("selection.csv")
            .save_file(),
        Command::Image(_) => dialog
            .set_title(tr("Save PNG"))
            .add_filter("PNG", &["png"])
            .set_file_name("map.png")
            .save_file(),
        Command::ExportMatches | Command::TrimMatches => {
            let (title, name) = if matches!(action, Command::ExportMatches) {
                (
                    tr("Export matching chunks to a new folder ({count})"),
                    tr("Matching chunks"),
                )
            } else {
                (
                    tr("Save a new world without matching chunks ({count})"),
                    tr("Trimmed world"),
                )
            };
            dialog
                .set_title(title.replace("{count}", &count.to_string()))
                .set_file_name(name)
                .save_file()
        }
        Command::Export => dialog
            .set_title(copy_title(
                "Choose a new directory name for selected chunks",
            ))
            .set_file_name(tr("Selected chunks"))
            .save_file(),
        Command::Change(scope) => change_destination(&w, scope),
        Command::Paste | Command::Swap | Command::SwapLinked | Command::Compact => dialog
            .set_title(match &route {
                Some(path) => format!(
                    "{}   ·   {path}   ·   {}",
                    tr("Move chunk"),
                    tr("Save as a new world outside the original")
                ),
                None => tr("Save as a new world outside the original").to_owned(),
            })
            .set_file_name(match action {
                Command::Paste => tr("Imported world"),
                Command::Swap | Command::SwapLinked if route.is_some() => tr("Edited world"),
                Command::Swap | Command::SwapLinked => tr("Swapped world"),
                _ => tr("Compacted world"),
            })
            .save_file(),
        Command::Delete | Command::DeleteLinked => dialog
            .set_title(copy_title(
                "Choose a new directory for the world without selected chunks",
            ))
            .set_file_name(tr("Trimmed world"))
            .save_file(),
        _ => unreachable!(),
    };
    let Some(path) = path else {
        return Ok(Update::Cancelled);
    };
    match action {
        Command::Save => {
            #[cfg(windows)]
            if !selection.save_csv_with_confirmation(&path, progress, csv_dialog::confirm)? {
                return Ok(Update::Cancelled);
            }
            #[cfg(not(windows))]
            selection.save_csv(&path, progress)?;
            return Ok(Update::SavedSelection(selection, path));
        }
        Command::Image(scale) => tiles::PngExport {
            scale,
            display,
            overlay: overlay.as_ref(),
        }
        .save(&w, &selection, &path, &tiles::cache_path()?, progress)?,
        Command::Export | Command::ExportMatches => {
            job.save_copy(&w, &selection, Edit::Export, &path)?
        }
        Command::Paste => job.save_import(&w, &tools, &selection, sections.as_ref(), &path)?,
        Command::Change(_) => job.save_copy(
            &w,
            &selection,
            Edit::Change(&changes.context("Missing fields")?),
            &path,
        )?,
        Command::Swap => job.save_copy(&w, &selection, Edit::Swap, &path)?,
        Command::SwapLinked => {
            job.save_copy(&w, &selection, Edit::SwapLinked(tools.copy_links), &path)?
        }
        Command::Compact => {
            let all = Selection {
                inverted: true,
                ..Default::default()
            };
            job.save_copy(
                &w,
                if count == 0 { &all } else { &selection },
                Edit::Compact,
                &path,
            )?;
        }
        Command::DeleteLinked => {
            job.save_copy(&w, &selection, Edit::DeleteLinked(tools.copy_links), &path)?
        }
        Command::Delete | Command::TrimMatches => {
            job.save_copy(&w, &selection, Edit::Delete, &path)?
        }
        _ => unreachable!(),
    }
    Ok(Update::Done(crate::desktop::saved_message(&path)))
}

pub struct Image {
    pub stamp: Option<Arc<str>>,
    pub stride: usize,
    pub unreadable: Option<Box<tiles::Unreadable>>,
    pub image: Arc<RenderImage>,
    pub values: Option<Box<[i64; 1024]>>,
}

#[path = "tile_workers.rs"]
mod tile_workers;
pub use tile_workers::{TilePool, TileWorkers};

fn render(
    cache: &Tiles,
    r: Region,
    overlay: Option<Overlay>,
    stride: usize,
    session: &tiles::PreviewSession,
) -> Result<Image> {
    let size = (tiles::WIDTH / stride) as u32;
    let (
        tiles::Rendered {
            stamp,
            pixels: mut rgba,
            values,
        },
        unreadable,
    ) = cache.preview_tracked(r, overlay, stride, session)?;
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2)
    }
    let bitmap = image::RgbaImage::from_raw(size, size, rgba).context("invalid map pixels")?;
    Ok(Image {
        stamp,
        stride,
        unreadable,
        image: Arc::new(RenderImage::new([image::Frame::new(bitmap)])),
        values,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standalone_scripts_round_trip_without_running_or_overwriting() -> Result<()> {
        use ScriptTarget::{Change, Filter, Overlay};
        use mca_selector::script::{read_file, save_file};
        let folder = tempfile::tempdir()?;
        for (i, (target, body)) in [
            (
                Filter,
                "  // 雪\r\nregion.getLong(\"InhabitedTime\") < 1200\r\n",
            ),
            (
                Change,
                "\t// 🌲\r\nregion.putLong(\"InhabitedTime\", 17);\r\n",
            ),
            (Overlay, "  // visits\nregion.getLong(\"InhabitedTime\")\n"),
        ]
        .into_iter()
        .enumerate()
        {
            let file = folder.path().join(format!("試験 {i}.rhai"));
            save_file(&file, body)?;
            let content = open_script(target, &file)?;
            content.syntax?;
            let source = target.body(&content.field).unwrap();
            assert_eq!(source, body);
            assert!(save_file(&file, "different").is_err());
            assert_eq!(read_file(&file)?, body);
            let dest = folder.path().join(format!("edited {i}.rhai"));
            save_file(&dest, source)?;
            assert_eq!(std::fs::read(dest)?, body.as_bytes());
        }
        assert_eq!(Filter.body("InhabitedTime < 1200"), None);
        assert_eq!(Change.body("Script:   "), None);
        assert_eq!(Overlay.body("Script: "), Some("Script: "));
        let draft = folder.path().join("draft.rhai");
        for invalid in ["", "\0", "  ", &"雪".repeat(22000)] {
            assert!(save_file(&draft, invalid).is_err());
            assert!(!draft.exists());
        }
        save_file(&draft, "let a = ")?;
        assert_eq!(read_file(&draft)?, "let a = ");
        for target in [Filter, Change, Overlay] {
            let loaded = open_script(target, &draft)?;
            assert!(loaded.syntax.is_err());
            assert_eq!(target.body(&loaded.field), Some("let a = "));
        }
        std::fs::write(&draft, [0xff, 0xfe])?;
        assert!(open_script(Filter, &draft).is_err());
        assert_eq!(std::fs::read_dir(folder.path())?.count(), 7);
        Ok(())
    }

    #[test]
    fn input_picker_prefers_custom_saves_and_falls_back_without_creating_paths() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().to_owned();
        let vanilla = root.join(".minecraft/saves");
        let custom = root.join("Mod packs").join("存档");
        let choose = || start_directory(Some(&custom), Some(root.clone()));
        assert_eq!(choose(), None);
        assert!(!vanilla.exists() && !custom.exists());
        std::fs::create_dir_all(&vanilla)?;
        assert_eq!(choose(), Some(vanilla.clone()));
        std::fs::create_dir_all(&custom)?;
        assert_eq!(choose(), Some(custom.clone()));
        assert_eq!(
            start_directory(None, Some(root.clone())),
            Some(vanilla.clone())
        );
        assert_eq!(start_directory(Some(&custom), None), Some(custom.clone()));
        std::fs::rename(&custom, root.join("moved"))?;
        std::fs::write(&custom, b"not a directory")?;
        assert_eq!(choose(), Some(vanilla));
        assert_eq!(start_directory(Some(Path::new(".")), None), None);
        Ok(())
    }

    #[test]
    fn dimension_change_reaches_sidecars_without_modifying_the_map_or_other_dimensions()
    -> Result<()> {
        use fastnbt::nbt;
        use mca_selector::region::{Writer, encode};
        use std::fs;

        let temp = tempfile::tempdir()?;
        let base = temp.path().join("source");
        fixture::generate(&base, 1, false)?;
        let nether = base.join("DIM-1");
        let layers = [("region", [0, 1]), ("entities", [0, 35]), ("poi", [0, 65])];
        let pos = Region(0, 0);
        let mut originals = Vec::new();
        for (layer, slots) in layers {
            let dir = nether.join(layer);
            fs::create_dir_all(&dir)?;
            let path = dir.join(pos.name());
            let mut file = Writer::create(&path)?;
            for i in slots {
                let (x, z) = pos.chunk(i);
                let bytes = match layer {
                    "region" => fixture::chunk(x, z, false)?,
                    "entities" => encode(&fastnbt::to_bytes(
                        &nbt!({"DataVersion":3465, "Position":[I;x,z], "Entities":[]}),
                    )?)?,
                    _ => encode(&fastnbt::to_bytes(
                        &nbt!({"DataVersion":3465, "Sections":{}}),
                    )?)?,
                };
                file.push(i, 321, &bytes)?;
            }
            file.finish()?;
            originals.push((path.clone(), fs::read(&path)?));
        }
        let overworld = Path::new("region/r.0.0.mca");
        let original = fs::read(base.join(overworld))?;
        let world = World::open_dimension(&base, Some("the_nether"))?;
        let mut map = Selection::default();
        map.set(0, 0, true);
        let selected = Arc::new(map.clone());
        let edits = Changes::parse("Timestamp=987", false)?;
        for (name, scope, all) in [
            ("whole", ChangeScope::Dimension, true),
            ("selection", ChangeScope::Selected, false),
        ] {
            let target = scope.target(selected.clone());
            let path = temp.path().join(name);
            let job = OutputJob {
                writers: 2,
                progress: Arc::default(),
            };
            job.save_copy(&world, &target, Edit::Change(&edits), &path)?;
            for (layer, slots) in layers {
                let dir = path.join("DIM-1").join(layer);
                let mut expected = fs::read(nether.join(layer).join(pos.name()))?;
                for i in slots {
                    if all || i == 0 {
                        let offset = 4096 + i * 4;
                        expected[offset..offset + 4].copy_from_slice(&987u32.to_be_bytes());
                    }
                }
                assert!(
                    expected == fs::read(dir.join(pos.name()))?,
                    "{name} {layer}"
                );
            }
            assert_eq!(original, fs::read(path.join(overworld))?);
            assert_eq!(*selected, map);
            for (path, bytes) in &originals {
                assert_eq!(fs::read(path)?, *bytes);
            }
        }
        assert_eq!(original, fs::read(base.join(overworld))?);
        Ok(())
    }

    #[test]
    fn staged_desktop_save_respects_its_writer_limit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("source");
        let out = dir.path().join("copy");
        fixture::generate(&source, 2, false)?;
        let world = World::open(&source)?;
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        selection.set(-1, -1, true);
        let job = |writers| OutputJob {
            writers,
            progress: Arc::default(),
        };
        let err = job(0)
            .save_copy(&world, &selection, Edit::Export, &out)
            .unwrap_err();
        assert!(err.to_string().contains("write thread count"));
        assert!(!out.exists());
        job(1).save_copy(&world, &selection, Edit::Export, &out)?;
        assert_eq!(World::open(&out)?.count, 2);
        assert_eq!(World::open(&source)?.count, world.count);
        Ok(())
    }
    #[test]
    fn bare_region_folder_does_not_copy_the_enclosing_directory() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let parent = tmp.path().join("Downloads");
        let dir = parent.join("region");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("r.0.0.mca"), [0; 8192])?;
        std::fs::write(parent.join("private.txt"), b"unrelated")?;
        let open = || desktop_world(&dir, None, &InputPaths::default(), &Progress::default());
        let world = open()?;
        assert!(world.is_terrain_only());
        let out = tmp.path().join("out");
        operations::apply(&world, &Selection::default(), Edit::Compact, &out)?;
        assert!(!out.join("private.txt").exists());
        std::fs::write(parent.join("level.dat"), b"stand-in")?;
        let standard = open()?;
        assert_eq!(standard.base, parent.canonicalize()?);
        assert!(!standard.is_terrain_only());
        Ok(())
    }

    #[test]
    fn loose_terrain_reloads_and_clipboards_stay_in_the_same_folder() -> Result<()> {
        use mca_selector::region::Writer;
        let tmp = tempfile::tempdir()?;
        let parent = tmp.path().join("save");
        fixture::generate(&parent, 1, false)?;
        let loose = parent.join("backup");
        std::fs::create_dir(&loose)?;
        for x in 0..2 {
            let mut file = Writer::create(&loose.join(Region(x, 0).name()))?;
            file.push(0, 123, &fixture::chunk(x * 32, 0, false)?)?;
            file.finish()?;
        }
        let inputs = InputPaths::default();
        let world = desktop_world(&loose, None, &inputs, &Progress::default())?;
        assert_eq!(world.base, loose.canonicalize()?);
        assert_eq!(world.count, 2);
        assert!(world.is_terrain_only());
        let mut recent = crate::recent::Recent::from_world(&world);
        let mut selected = Selection::default();
        selected.set(0, 0, true);
        let stamp = world.revision.selection_stamp(&selected);
        let paste = |recent: &crate::recent::Recent| {
            PasteIndex::open(
                &recent.path,
                &recent.dimension,
                recent.folder.as_deref(),
                recent.inputs.paths(),
                &selected,
                Some(&stamp),
                &Progress::default(),
            )
        };
        let Update::Reloaded(next, None) = reload(&world, &Progress::default())? else {
            panic!("unexpected reload")
        };
        assert_eq!(next.layers, world.layers);
        assert_eq!(recent.open(&Progress::default())?.layers, world.layers);
        let partial = paste(&recent)?;
        assert_eq!(
            partial
                .complete(&operations::WriteProgress::default())?
                .layers,
            world.layers
        );
        recent.inputs.region = None;
        assert!(recent.open(&Progress::default()).is_err() && paste(&recent).is_err());
        recent.inputs = InputPaths::current(&world);
        // Placing a normal world under the old path must not redirect an open
        // map, saved history entry or pending paste to the new terrain.
        fixture::generate(&loose.join("DIM-1"), 1, false)?;
        assert!(reload(&world, &Progress::default()).is_err());
        assert!(recent.open(&Progress::default()).is_err() && paste(&recent).is_err());
        assert!(
            partial
                .complete(&operations::WriteProgress::default())
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn reload_keeps_the_indexed_folder_when_a_second_layout_appears() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().join("save");
        let modern = base.join("dimensions/minecraft/the_nether");
        std::fs::create_dir_all(modern.parent().unwrap())?;
        fixture::generate(&modern, 1, false)?;
        let world = World::open(&base)?;
        fixture::generate(&base.join("DIM-1"), 1, false)?;
        let Update::Reloaded(next, None) = reload(&world, &Progress::default())? else {
            panic!()
        };
        assert_eq!(next.root, world.root);
        assert_eq!(next.layers, world.layers);
        std::fs::rename(&modern, base.join("offline"))?;
        assert!(reload(&next, &Progress::default()).is_err());
        Ok(())
    }

    #[test]
    fn reload_tracks_region_and_dimension_changes_without_replacing_a_good_index_on_error()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().join("save");
        let nether = base.join("DIM-1");
        fixture::generate(&base, 1, false)?;
        fixture::generate(&nether, 1, false)?;
        let old = World::open_dimension(&base, Some("the_nether"))?;
        let region = nether.join("region/r.0.0.mca");
        let held = nether.join("held.mca");
        std::fs::rename(&region, &held)?;
        let Update::Reloaded(empty, None) = reload(&old, &Progress::default())? else {
            panic!()
        };
        assert_eq!(empty.count, 0);
        assert_eq!(empty.root, old.root);
        assert_eq!(old.count, 1024);
        std::fs::rename(&held, &region)?;
        let Update::Reloaded(restored, None) = reload(&empty, &Progress::default())? else {
            panic!()
        };
        assert_eq!(restored.regions, old.regions);
        std::fs::write(&region, b"broken")?;
        assert!(reload(&restored, &Progress::default()).is_err());
        assert_eq!(restored.count, 1024);
        std::fs::rename(&nether, base.join("retired"))?;
        assert!(reload(&restored, &Progress::default()).is_err());
        Ok(())
    }

    #[test]
    fn clipboard_bounds_inverted_selection_to_generated_terrain() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("test");
        fixture::generate(&root, 1, false)?;
        let w = Arc::new(World::open(&root)?);
        assert!(Clipboard::copy(w.clone(), &Selection::default()).is_err());
        let mut s = Selection {
            inverted: true,
            ..Default::default()
        };
        s.set(0, 0, false);
        s.set(200, 200, false);
        let clip = Clipboard::copy(w, &s)?;
        assert_eq!(clip.count, 1023);
        assert_eq!(clip.center, (15, 15));
        assert!(!clip.chunks.inverted);
        assert!(!clip.chunks.contains(0, 0));
        assert!(clip.chunks.contains(31, 31));
        Ok(())
    }
}
