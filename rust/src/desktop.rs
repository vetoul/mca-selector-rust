use crate::{
    jobs::{self, ChangeScope, Command, Message, ScriptTarget, Update},
    viewport::{self, Camera, Grid, Rect, Scene, SelectionEdit, Stroke, Tile},
};
// Keep Rust's unit-test attribute unambiguous when GPUI exports its own.
#[cfg(test)]
use core::prelude::v1::test;
use gpui::{prelude::*, *};
use mca_selector::tiles::{Display, VerticalView};
use mca_selector::{
    operations::LinkScope,
    selection::{Combine, Region, Selection},
    structures::{Coverage, StructureRule},
    world::World,
};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

#[path = "color_picker.rs"]
mod color_picker;
#[cfg(all(windows, test))]
#[path = "compact_layout.rs"]
mod compact_layout;
#[path = "coordinates.rs"]
mod coordinates;
#[path = "dimension_picker.rs"]
mod dimension_picker;
#[path = "draft_text.rs"]
mod draft_text;
#[cfg(all(windows, test))]
#[path = "file_workflows.rs"]
mod file_workflows;
use draft_text::DraftText;
#[path = "error_details.rs"]
mod error_details;
#[path = "field_editor.rs"]
mod field_editor;
#[path = "field_preview.rs"]
mod field_preview;
#[path = "field_search.rs"]
mod field_search;
#[path = "filter_panel.rs"]
mod filter_panel;
#[path = "height_control.rs"]
mod height_control;
#[path = "help.rs"]
mod help;
#[path = "history_panel.rs"]
mod history_panel;
#[path = "inputs.rs"]
mod inputs;
#[path = "keyboard_pan.rs"]
mod keyboard_pan;
#[path = "map_controls.rs"]
mod map_controls;
#[path = "map_gestures.rs"]
mod map_gestures;
use map_gestures::MapHover;
#[path = "map_style.rs"]
mod map_style;
#[path = "markers.rs"]
mod markers;
#[path = "overlay_controls.rs"]
mod overlay_controls;
#[path = "overlay_gradient.rs"]
mod overlay_gradient;
#[path = "overlay_presets.rs"]
mod overlay_presets;
#[path = "overlay_scale.rs"]
mod overlay_scale;
#[path = "panel_scroll.rs"]
mod panel_scroll;
#[path = "paste_offset.rs"]
mod paste_offset;
#[path = "placement_preview.rs"]
mod placement_preview;
#[path = "script_files.rs"]
mod script_files;
#[path = "trusted_scripts.rs"]
mod trusted_scripts;
use panel_scroll::Panel as ScrollPanel;
#[path = "preferences.rs"]
mod preferences;
pub(crate) use preferences::DimensionView;
#[path = "processing.rs"]
mod processing;
use crate::threads::Limits;
#[path = "preview.rs"]
mod preview;
#[cfg(all(test, windows))]
#[path = "preview_jump.rs"]
mod preview_jump;
#[path = "preview_timing.rs"]
mod preview_timing;
#[path = "rule_builder.rs"]
mod rule_builder;
#[path = "save_status.rs"]
mod save_status;
#[path = "scan_status.rs"]
mod scan_status;
#[path = "status_picker.rs"]
mod status_picker;
use scan_status::{Scan, ScanKind};
#[path = "desktop_cache.rs"]
mod desktop_cache;
#[path = "screenshot.rs"]
mod screenshot;
#[path = "shortcuts.rs"]
mod shortcuts;
use desktop_cache::{CacheClear, Scope};
#[path = "settings_row.rs"]
mod settings_row;
use settings_row::setting;
#[path = "sidebar.rs"]
mod sidebar;
#[path = "statistics.rs"]
mod statistics;
#[path = "tag_editor.rs"]
mod tag_editor;
#[path = "tools_panel.rs"]
mod tools_panel;
#[path = "ui_language.rs"]
mod ui_language;
#[path = "ui_numbers.rs"]
mod ui_numbers;
use ui_numbers::formatted;
#[cfg(windows)]
#[path = "update_check.rs"]
mod update_check;
#[path = "welcome.rs"]
mod welcome;
#[path = "world_paths.rs"]
mod world_paths;
use inputs::{Editing, Field};
use map_controls::{Control, Settings};
use tag_editor::{Editor, Tool};
use ui_language::panel_width;
pub(crate) use ui_language::{copied_message, saved_message, tr};

const BASE: u32 = 0x10171f;
const PANEL: u32 = 0x18212b;
const EDGE: u32 = 0x2d3945;
const FG: u32 = 0xe7eef6;
const MUTED: u32 = 0x9eafbe;
const ACCENT: u32 = 0x63e2c3;
use preview::MAX_DETAIL;

struct Launch {
    startup: Option<Startup>,
    language: Option<usize>,
    limits: Limits,
    trace: Option<crate::trace::Trace>,
    preferences: anyhow::Result<preferences::Snapshot>,
    recent: Vec<crate::recent::Recent>,
}

#[path = "open_files.rs"]
mod open_files;
#[path = "png_options.rs"]
mod png_options;
pub use open_files::Startup;

pub fn launch(
    startup: Option<Startup>,
    language: Option<usize>,
    limits: Limits,
    trace: Option<crate::trace::Trace>,
) -> anyhow::Result<()> {
    // Finish reading the two local databases before creating the event loop.
    let mut preferences = preferences::Snapshot::load();
    let limits = preferences
        .as_mut()
        .ok()
        .map(preferences::Snapshot::startup_limits)
        .unwrap_or_default()
        .override_with(limits);
    limits.initialize()?;
    let launch = Launch {
        startup,
        language,
        limits,
        trace,
        preferences,
        recent: crate::recent::list().unwrap_or_default(),
    };
    gpui_platform::application().run(move |cx| {
        cx.set_app_identity("vetoul.MCASelector", "MCA Selector");
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("MCA Selector".into()),
                ..Default::default()
            }),
            ..preferences::placement::options(
                cx,
                launch
                    .preferences
                    .as_ref()
                    .ok()
                    .and_then(|s| s.window.as_deref()),
            )
        };
        let task = cx.open_window(options, move |window, cx| {
            cx.new(|cx| Studio::new(launch, window, cx))
        });
        cx.spawn(async move |cx| {
            if let Err(err) = task.await {
                eprintln!("Could not create the MCA Selector window: {err:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        cx.activate(true);
    });
    Ok(())
}

#[derive(Clone, Copy)]
enum Action {
    CloseColor(bool),
    Help,
    Settings,
    PngOptions,
    PngScale(mca_selector::tiles::PngScale),
    ClosePng,
    Dimensions,
    OpenDimension,
    CloseDimensions,
    History,
    OpenRecent(usize),
    ClearHistory,
    Job(Command),
    LoadSelection(Combine),
    Trusted(trusted_scripts::Run),
    CopyTrustedSum,
    NewScript(ScriptTarget),
    Script(ScriptTarget),
    SaveScript(ScriptTarget),
    SaveScriptAs(ScriptTarget),
    RecentScripts(ScriptTarget),
    OpenScript(ScriptTarget, usize),
    ClearScripts(ScriptTarget),
    Sum,
    CopySum,
    Screenshot,
    SavesFolder(bool),
    ToggleTiming,
    ShowLog,
    Rules(rule_builder::Edit),
    Fields(field_editor::Edit),
    Filter(filter_panel::Purpose),
    CancelJob,
    Structures(StructureRule),
    Within,
    Combine(Combine),
    FilterOptions,
    Pan,
    Brush,
    Box,
    Grid,
    ChunkGrid,
    RegionGrid,
    ClearCache(Scope),
    FocusPanel(Field),
    JavaKeys,
    All,
    Heat(bool),
    Map(Control),
    View(VerticalView),
    Height(i32),
    Undo,
    Redo,
    InvertRegions,
    EmptyChunks,
    Clear,
    Invert,
    Fit,
    Zoom(f64),
    Navigate(keyboard_pan::PanKey, bool),
    Edit(Field),
    Tag(Tool),
    Vertical(i32),
    Tools,
    Languages,
    SetLanguage(usize),
    Copy,
    #[cfg(windows)]
    CopyJava,
    #[cfg(windows)]
    PasteJava,
    ClipboardPaste,
    Paste,
    CancelPaste,
    Original,
    EditOffset,
    CloseOffset(bool),
    Overwrite,
    LimitPaste,
    ImportLinks,
    DistantImportLinks,
    DistantCopyLinks,
    Force,
    Move(i32, i32),
}

impl Action {
    fn replaces_world(self) -> bool {
        matches!(
            self,
            Self::OpenRecent(_)
                | Self::Job(Command::Open | Command::Demo)
                | Self::Map(Control::Path(world_paths::Layer::Terrain, _))
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
enum PointerMode {
    Select,
    Brush,
    Pan,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Sidebar {
    #[default]
    Main,
    Languages,
    Recent,
    Help,
    Settings,
}

impl Sidebar {
    fn after(self, action: Action) -> Self {
        match action {
            Action::Languages if self != Self::Languages => Self::Languages,
            Action::History if self != Self::Recent => Self::Recent,
            Action::Help if self != Self::Help => Self::Help,
            Action::Settings if self != Self::Settings => Self::Settings,
            Action::Edit(Field::ProcessThreads | Field::WriteThreads | Field::MaxLoadedFiles)
            | Action::Map(Control::SaveThreads)
            | Action::ShowLog
            | Action::ToggleTiming
            | Action::SavesFolder(_)
                if self == Self::Settings =>
            {
                self
            }
            Action::OpenRecent(_) | Action::ClearHistory if self == Self::Recent => self,
            Action::SetLanguage(_) if self == Self::Languages => self,
            _ => Self::Main,
        }
    }
}

struct Studio {
    focus: FocusHandle,
    scroll: [ScrollHandle; 5],
    scroll_drag: Option<panel_scroll::Drag>,
    jump_anchor: Option<ScrollAnchor>,
    reveal_groups: Rc<Cell<bool>>,
    tools: jobs::Tools,
    inspector: Option<Editor>,
    tags: tag_editor::Inputs,
    tools_open: bool,
    sidebar: Sidebar,
    #[cfg(windows)]
    updates: help::Updates,
    recent: Vec<crate::recent::Recent>,
    scripts: script_files::ScriptFiles,
    grab: Option<(i64, i64)>,
    world: Option<Arc<World>>,
    welcome_image: Option<Arc<RenderImage>>,
    mask_cache: Rc<std::cell::RefCell<viewport::MaskCache>>,
    timing: Option<preview_timing::Timing>,
    visible: viewport::Visible,
    coverage_cache: viewport::CoverageCache,
    camera: Camera,
    navigation: keyboard_pan::KeyboardPan,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    selected: Arc<Selection>,
    saved_selection: Option<Arc<Selection>>,
    opening_from: Option<std::sync::Weak<Selection>>,
    dimension_picker: Option<dimension_picker::Picker>,
    png: Option<png_options::Options>,
    count: u64,
    undo: VecDeque<SelectionEdit>,
    redo: Vec<SelectionEdit>,
    stroke: Option<Stroke>,
    grid: Grid,
    map: Settings,
    views: preferences::Views,
    world_defaults: Option<Arc<mca_selector::groovy::WorldDefaults>>,
    processing: processing::Panel,
    display: Display,
    height: i32,
    height_picker: height_control::Picker,
    gradient: overlay_gradient::Picker,
    color_picker: Option<Box<color_picker::Picker>>,
    #[cfg(all(test, windows))]
    swatches: Rc<[Cell<Bounds<Pixels>>; 4]>,
    pointer: PointerMode,
    include_empty: bool,
    drag: Option<Rect>,
    pan_drag: Option<map_gestures::PanDrag>,
    hover: Option<MapHover>,
    block_frame_pending: bool,
    filter: filter_panel::Filter,
    builder: Option<rule_builder::Builder>,
    field_search: [field_search::Search; field_search::Target::COUNT],
    changes: Option<field_editor::Draft>,
    field_preview: field_preview::Preview,
    placement: Option<placement_preview::Preview>,
    offset_draft: Option<Box<paste_offset::Draft>>,
    statistics: Option<(
        mca_selector::overlay::Overlay,
        mca_selector::overlay::Statistics,
    )>,
    scan: Option<Scan>,
    editing: Option<Editing>,
    status: String,
    error: bool,
    tx: async_channel::Sender<Message>,
    inbox: VecDeque<Message>,
    progress_timer: bool,
    writing: Option<Arc<mca_selector::operations::WriteProgress>>,
    busy: bool,
    cache_clear: CacheClear,
    epoch: u64,
    demand: preview::Demand,
    pending: HashSet<(u64, Region)>,
    batches: usize,
    ready_tiles: usize,
    scanning: HashMap<(u64, Region), ImageId>,
    markers: hashlink::LruCache<Region, markers::Loaded>,
    images: HashMap<Region, jobs::Image>,
    failed: HashSet<Region>,
}

impl Studio {
    fn new(launch: Launch, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut studio = Self::empty(launch.trace, window, cx);
        studio.processing = processing::Panel::new(launch.limits);
        studio.recent = launch.recent;
        let preferences = launch.preferences.and_then(|data| data.apply(&mut studio));
        if let Some(i) = launch.language {
            ui_language::set(i);
        }
        if let Err(err) = preferences {
            studio.error = true;
            studio.status = format!("{}\n{err:#}", tr("Could not load some settings."));
        }
        if let Some(startup) = launch.startup {
            studio.open_startup(startup);
        }
        studio
    }

    fn empty(
        trace: Option<crate::trace::Trace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Only the UI schedules work. The number of outstanding messages is
        // bounded by tile batches, two marker jobs, a field preview, a
        // placement count, one foreground command and its first preview.
        let (tx, rx) = async_channel::unbounded();
        cx.spawn(async move |this, cx| {
            while let Ok(message) = rx.recv().await {
                if this
                    .update(cx, |studio, cx| {
                        studio.inbox.push_back(message);
                        while let Ok(next) = rx.try_recv() {
                            studio.inbox.push_back(next);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self::guard_close(window, cx);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        keyboard_pan::watch_focus(&focus, window, cx);
        Self {
            focus,
            tools: Default::default(),
            inspector: None,
            tags: Default::default(),
            tools_open: false,
            recent: Default::default(),
            scripts: Default::default(),
            welcome_image: None,
            mask_cache: Default::default(),
            timing: trace.map(preview_timing::Timing::new),
            visible: Default::default(),
            coverage_cache: Default::default(),
            sidebar: Sidebar::Main,
            #[cfg(windows)]
            updates: Default::default(),
            grab: None,
            tx,
            inbox: VecDeque::new(),
            progress_timer: false,
            writing: None,
            world: None,
            camera: Camera::default(),
            navigation: Default::default(),
            bounds: Default::default(),
            selected: Arc::default(),
            saved_selection: None,
            opening_from: None,
            dimension_picker: None,
            png: None,
            count: 0,
            undo: Default::default(),
            redo: Default::default(),
            stroke: None,
            grid: Grid::both(true),
            scroll: Default::default(),
            scroll_drag: None,
            jump_anchor: None,
            reveal_groups: Default::default(),
            map: Default::default(),
            views: preferences::Views::default(),
            world_defaults: None,
            processing: processing::Panel::new(Limits::default()),
            display: Display::default(),
            height: map_controls::DEFAULT_HEIGHT,
            height_picker: Default::default(),
            gradient: Default::default(),
            color_picker: None,
            #[cfg(all(test, windows))]
            swatches: Default::default(),
            pointer: PointerMode::Select,
            include_empty: false,
            drag: None,
            pan_drag: None,
            hover: None,
            block_frame_pending: false,
            filter: Default::default(),
            builder: None,
            field_search: Default::default(),
            changes: None,
            field_preview: Default::default(),
            placement: None,
            offset_draft: None,
            statistics: None,
            scan: None,
            editing: None,
            status: "Choose a Java Edition save to begin".into(),
            error: false,
            busy: false,
            cache_clear: CacheClear::Idle,
            epoch: 0,
            demand: Default::default(),
            pending: Default::default(),
            batches: 0,
            ready_tiles: 0,
            scanning: Default::default(),
            markers: hashlink::LruCache::new(2 * MAX_DETAIL),
            images: Default::default(),
            failed: Default::default(),
        }
    }

    fn start(&mut self, label: &str, f: impl FnOnce() -> anyhow::Result<Update> + Send + 'static) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = label.to_owned();
        self.error = false;
        let tx = self.tx.clone();
        std::thread::spawn(ui_language::worker(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Background task failed")));
            let _ = tx.try_send(Message::Job(result));
        }));
    }
    fn reset_tiles(&mut self) {
        self.markers.clear();
        self.redraw_tiles();
    }

    // A change to the height, palette or overlay affects the texture only.
    // Recheck partial marker reads so a transient failure can recover.
    fn redraw_tiles(&mut self) {
        self.markers.retain(|_, loaded| loaded.stamp.is_some());
        self.epoch += 1;
        // GPUI 0.3 tracks RenderImage via Weak and reclaims unused atlas
        // entries together at frame end. Explicit per-image drops repeatedly
        // scan all resident tiles, stalling jumps from large overviews.
        self.images.clear();
        self.demand.cancel();
        self.failed.clear();
    }
    fn apply(&mut self, selection: Arc<Selection>) {
        self.swap_selection(&mut SelectionEdit::Replace(selection));
    }
    fn swap_selection(&mut self, edit: &mut SelectionEdit) {
        // Undo or an asynchronous selection replacement invalidates a pending cut.
        if self.removing_destinations() {
            self.cancel_map_gesture();
        }
        if self.png.take().is_some() {
            self.status = "Ready".into();
        }
        if let Some(scan) = &self.scan
            && !matches!(scan.kind, ScanKind::Index(_))
        {
            scan.progress.cancel();
        }
        edit.swap(&mut self.selected, &mut self.count, self.world.as_ref());
        self.statistics = None;
        self.scripts.total = None;
    }
    fn change(&mut self, s: Selection) {
        if *self.selected != s {
            self.record(SelectionEdit::Replace(Arc::new(s)));
        }
    }
    fn record(&mut self, mut edit: SelectionEdit) {
        self.redo.clear();
        self.swap_selection(&mut edit);
        self.undo.push_back(edit);
        if self.undo.len() > 20 {
            self.undo.pop_front();
        }
    }
    // Windows reports just one pressed button on movement, even when
    // several are held. Keep the owner until its own release arrives.
    fn map_button(&self) -> Option<MouseButton> {
        if let Some(drag) = &self.pan_drag {
            return Some(drag.button);
        }
        if self.grab.is_some() {
            return Some(MouseButton::Left);
        }
        let add = self
            .drag
            .map(|r| r.add)
            .or_else(|| self.stroke.as_ref().map(Stroke::adds_chunks))?;
        Some(if add {
            MouseButton::Left
        } else {
            MouseButton::Right
        })
    }

    fn dialog_open(&self) -> bool {
        self.color_picker.is_some() || self.offset_draft.is_some()
    }

    fn cancel_map_gesture(&mut self) {
        self.drag = None;
        self.stroke = None;
        self.grab = None;
        self.pan_drag = None;
    }
    fn end_placement(&mut self) {
        self.finish_offset(false);
        if self.tools.offset.take().is_some() {
            self.cancel_map_gesture();
        }
    }

    fn removing_destinations(&self) -> bool {
        self.tools.offset.is_some() && (self.drag.is_some() || self.stroke.is_some())
    }

    fn editable_positions(&self) -> bool {
        // A destination limit can include ungenerated chunks even when normal
        // map selection is restricted to existing terrain.
        self.include_empty || (self.tools.offset.is_some() && self.tools.limit)
    }

    fn place_at(&mut self, offset: (i32, i32)) {
        self.finish_offset(false);
        // A folder or clipboard scan can finish between mouse-down and
        // mouse-up. Never commit an unfinished selection into the import mask.
        self.cancel_map_gesture();
        self.navigation = Default::default();
        self.tools.structure_links = None;
        // Only default to an unrestricted paste when starting a new placement.
        // Clearing the mask mid-placement must keep the import clipped to zero.
        if self.selected.is_empty() {
            self.tools.limit = false;
        }
        self.pointer = PointerMode::Select;
        self.map.open = false;
        self.tools_open = true;
        self.editing = None;
        self.error = false;
        self.tools.offset = Some(offset);
        self.panel_scroll(ScrollPanel::Tools)
            .set_offset(point(px(0.), px(0.)));
    }
    fn begin_placement(&mut self) {
        if let Some(clip) = self.tools.clipboard.as_ref() {
            self.place_at((
                (self.camera.x.floor() as i32).saturating_sub(clip.center.0),
                (self.camera.z.floor() as i32).saturating_sub(clip.center.1),
            ));
            self.status = "Ctrl+V to save   ·   Esc to cancel".into();
        } else {
            self.status = "Copy chunks first with Ctrl+C".into();
            self.error = true;
        }
    }
    fn poll(&mut self, cx: &mut Context<Self>) {
        while let Some(msg) = self.inbox.pop_front() {
            match msg {
                // Receiving the message already scheduled a draw. The
                // scene reads only the current, uncancelled scan's masks.
                Message::PreviewReady => {}
                Message::Job(result) => {
                    let opening_from = self.opening_from.take();
                    self.busy = false;
                    let clear = std::mem::replace(&mut self.cache_clear, CacheClear::Idle);
                    self.error = false;
                    if self.writing.take().is_some_and(|p| p.cancelled()) {
                        self.status = "Save cancelled".into();
                        continue;
                    }
                    if let Some(scan) = self.scan.take()
                        && scan.progress.cancelled()
                    {
                        self.status = scan.kind.cancelled().into();
                        continue;
                    }
                    match result {
                        Ok(Update::GroovyMap(world, session)) => {
                            self.install_groovy_map(world, session)
                        }
                        Ok(Update::TrustedSum(selection, source, display, stats)) => {
                            self.accept_trusted_sum(selection, source, *display, stats);
                        }
                        Ok(Update::Statistics(overlay, stats)) => {
                            if self.map.current().as_ref() == Some(&overlay) {
                                self.status = "Ready".into();
                                self.statistics = Some((overlay, stats));
                            } else {
                                self.status = "Overlay changed".into();
                            }
                        }
                        Ok(Update::Reloaded(world, history)) => {
                            self.reset_tiles();
                            self.status = format!(
                                "{}   ·   {} {}",
                                tr("Reload"),
                                formatted(world.count),
                                ui_numbers::chunk_unit(world.count)
                            );
                            if let Some(history) = history {
                                self.accept_history(history);
                            }
                            self.accept_index(world);
                            self.apply(self.selected.clone());
                            self.hover = None;
                        }
                        Ok(Update::History(items)) => {
                            self.recent = items;
                            if self.sidebar == Sidebar::Recent {
                                self.sidebar = Sidebar::Main;
                            }
                            self.status = "Ready".into();
                        }
                        Ok(Update::Dimensions(list)) => {
                            self.release_panel_input();
                            self.png = None;
                            self.sidebar = Sidebar::Main;
                            self.status = "Select dimension".into();
                            self.dimension_picker =
                                Some(dimension_picker::Picker::new(list, opening_from));
                        }
                        Ok(Update::PngSize(selection, bounds)) => {
                            self.accept_png_size(&selection, bounds)
                        }
                        Ok(Update::Opened(world, history, csv, view)) => {
                            if opening_from
                                .is_some_and(|s| s.as_ptr() != Arc::as_ptr(&self.selected))
                                && self.unsaved_selection()
                            {
                                self.status =
                                    "Selection changed while loading. Kept the current selection."
                                        .into();
                                continue;
                            }
                            self.saved_selection = None;
                            self.include_empty = false;
                            self.reset_tiles();
                            self.builder = None;
                            self.changes = None;
                            self.filter.within = false;
                            self.filter.mode = Combine::Replace;
                            self.camera.fit(&world);
                            if matches!(self.sidebar, Sidebar::Recent | Sidebar::Settings) {
                                self.sidebar = Sidebar::Main;
                            }
                            self.status = "World ready".into();
                            self.accept_history(history);
                            self.enter_dimension(view);
                            self.accept_index(world);
                            self.apply(Arc::default());
                            self.undo.clear();
                            self.redo.clear();
                            self.cancel_map_gesture();
                            self.tools.offset = None;
                            self.tools.reset_import();
                            self.tools.copy_links = LinkScope::Nearby;
                            self.tools_open = false;
                            self.editing = None;
                            self.hover = None;
                            if let Some(path) = csv {
                                self.load_csv(path, Combine::Replace);
                            }
                        }
                        Ok(Update::Published(publication)) => {
                            let count = publication.clip.count;
                            self.tools.clipboard = Some(publication.clip);
                            self.tools.reset_import();
                            self.end_placement();
                            match publication.item {
                                Ok((text, metadata)) => {
                                    cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(
                                        text, metadata,
                                    ));
                                    self.status = copied_message(count, "Ctrl+V to place");
                                }
                                Err(e) => {
                                    self.status = format!(
                                        "{}   ·   {e}",
                                        copied_message(count, "Only in this window")
                                    );
                                    self.error = true;
                                }
                            }
                        }
                        Ok(Update::Placement(clip)) => {
                            self.tools.clipboard = Some(clip);
                            self.tools.reset_import();
                            self.begin_placement();
                        }
                        Ok(Update::Copied(clip)) => {
                            self.tools.clipboard = Some(clip);
                            self.tools.reset_import();
                            self.place_at((0, 0));
                            self.status = "Source ready at original coordinates".into();
                        }
                        Ok(Update::Inspected(doc)) => {
                            self.stop_groovy_map();
                            self.tags = Default::default();
                            self.editing = None;
                            self.inspector = Some(Editor::new(doc));
                            self.status = "Select a tag to inspect or edit it".into();
                        }
                        Ok(Update::SavedTags(path)) => {
                            self.inspector = None;
                            self.editing = None;
                            self.status = saved_message(&path);
                        }
                        // Commit to the file dialog only after honoring scan cancellation.
                        Ok(Update::FilteredOutput(command, matches)) => {
                            self.run_job(command, Arc::new(matches));
                        }
                        Ok(Update::SavedSelection(snapshot, path)) => {
                            // Edits made while the CSV was being written remain unsaved.
                            self.saved_selection = Some(snapshot);
                            self.status = saved_message(&path);
                        }
                        Ok(Update::LoadedSelection(original, s)) => {
                            self.accept_selection(original, s, true);
                        }
                        Ok(Update::Selection(original, s)) => {
                            self.accept_selection(original, s, false);
                        }
                        Ok(Update::Cleared(count)) => self.cache_cleared(clear, count),
                        Ok(Update::ScriptList(target, paths)) => {
                            self.scripts.reveal.set(true);
                            self.scripts.recent = Some((target, paths));
                            self.status = tr("Open recent").to_string();
                        }
                        Ok(Update::SavedScript(target, body, path, history)) => {
                            self.status = saved_message(&path);
                            self.finish_script(target, body, path, history);
                        }
                        Ok(Update::Script(target, draft, path, before, history)) => {
                            let content = draft.field;
                            if self.script_field(target) != before {
                                self.status =
                                    tr("Script changed while loading. Kept your edits.").into();
                                continue;
                            }
                            let body = target.body(&content).unwrap_or_default().to_owned();
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            self.editing = None;
                            match target {
                                ScriptTarget::Filter => {
                                    self.builder = None;
                                    self.filter.query = content;
                                }
                                ScriptTarget::Change => {
                                    self.changes = None;
                                    self.tools.fields = content;
                                }
                                ScriptTarget::Overlay => {
                                    if self.map.overlay.metric
                                        != mca_selector::overlay::Metric::Script
                                    {
                                        self.status =
                                            "Switch back to Script and load the file again".into();
                                        continue;
                                    }
                                    self.map.data = content;
                                }
                            }
                            self.status = match draft.syntax {
                                Ok(()) => ui_language::script_message(target, &name),
                                Err(error) => {
                                    self.error = true;
                                    format!("{name}   ·   {error:#}")
                                }
                            };
                            self.finish_script(target, body, path, history);
                        }
                        Ok(Update::Limits(saved)) => {
                            if self.processing.active.loaded_files() != saved.loaded_files() {
                                self.demand.release_sources();
                            }
                            self.processing.active = saved;
                            self.status = tr("Processing settings saved").into();
                        }
                        Ok(Update::Timing(log)) => {
                            self.set_timing(log);
                            self.status = "Ready".into();
                        }
                        Ok(Update::SavesFolder(dir)) => {
                            self.tools.saves_folder = dir.map(Into::into);
                            self.status = "Ready".into();
                        }
                        Ok(Update::WorldDefaults(defaults)) => {
                            self.world_defaults = Some(defaults);
                            self.status = "View defaults saved".into();
                        }
                        Ok(Update::DimensionView(saved)) => self.view_saved(saved),
                        Ok(Update::Done(msg)) => self.status = msg,
                        Ok(Update::Cancelled) => self.status = "Ready".into(),
                        Err(e) => {
                            self.error = true;
                            self.status = error_details::job_error(&e);
                        }
                    }
                }
                Message::Placement(result) => {
                    if let Some(p) = &mut self.placement {
                        p.result = Some(result);
                    }
                }
                Message::Fields(result) => self.field_preview.complete(result),
                Message::Markers(epoch, r, preview) => {
                    self.finish_markers(epoch, r, preview);
                }
                Message::Tiles {
                    generation,
                    requested,
                    rendered,
                } => {
                    self.batches -= 1;
                    // Skipped tiles release their reservations too. Until this
                    // acknowledgment, cache clearing waits for active writers.
                    for r in requested {
                        self.pending.remove(&(generation, r));
                    }
                    if !self.demand.finish(generation) {
                        continue;
                    }
                    for (r, result) in rendered {
                        match result {
                            Ok(image) => {
                                if let Some(errors) = &image.unreadable {
                                    self.error = true;
                                    self.status = format!(
                                        "{}  {}   /   {}",
                                        tr("Unreadable chunks"),
                                        errors.slots.len(),
                                        errors.first_error
                                    );
                                }
                                self.accept_image(r, image);
                            }
                            Err(e) => {
                                self.markers.remove(&r);
                                self.failed.insert(r);
                                self.error = true;
                                self.status =
                                    ui_language::region_error("Could not load map tile", r, &e);
                            }
                        }
                    }
                }
            }
        }
        self.poll_cache_clear();
    }

    fn accept_selection(&mut self, original: Arc<Selection>, next: Selection, from_csv: bool) {
        if !Arc::ptr_eq(&original, &self.selected) {
            self.status = "Selection changed while loading. Kept the current selection.".into();
            return;
        }
        let before = self.count;
        self.change(next);
        if from_csv {
            self.saved_selection = Some(self.selected.clone());
        }
        self.status = ui_language::selection_message(before, self.count);
    }
    fn accept_index(&mut self, world: Arc<World>) {
        self.navigation = Default::default();
        if self.dialog_open() {
            self.release_panel_input();
        }
        self.height_picker.preview = None;
        self.gradient.drag = None;
        self.stop_groovy_map();
        self.scripts.total = None;
        if let Some(t) = &mut self.timing {
            t.indexed(&world, self.processing.active.writers());
        }
        self.filter.index.clear();
        self.demand.clear_rows();
        self.welcome_image = None;
        self.world = Some(world);
    }

    fn accept_history(&mut self, history: anyhow::Result<Vec<crate::recent::Recent>>) {
        match history {
            Ok(items) => self.recent = items,
            Err(e) => {
                self.error = true;
                self.status = format!(
                    "{}   ·   {}   ·   {e}",
                    tr("World ready"),
                    tr("Could not update recent worlds")
                );
            }
        }
    }

    fn scene(&mut self) -> Scene {
        self.camera.constrain();
        let header_color = self
            .map
            .style
            .header_color(self.camera.scale, self.map.active);
        self.coverage_cache.set_include_empty(self.include_empty);
        let (tiles, coverage) = self.preview_tiles(header_color.is_some());
        let empty = if self.include_empty && self.world.is_some() && coverage.is_none() {
            self.visible
                .empty_highlights(&self.selected, self.stroke.as_ref())
        } else {
            Default::default()
        };
        Scene {
            empty,
            background: self.map.style.background,
            smooth: self.map.style.smooth,
            missing: (self.map.style.show_missing && self.world.is_some() && coverage.is_none())
                .then(|| self.visible.missing()),
            highlights: self.map.style.highlights(),
            header_color: header_color.filter(|_| coverage.is_none()),
            mask_cache: self.mask_cache.clone(),
            camera: self.camera,
            tiles,
            coverage,
            points: Vec::new(),
            preview: self.drag,
            paste: self.paste_preview(),
            grid: self.grid,
            hover: self.hover.map(|hit| hit.chunk),
        }
    }

    fn run_job(&mut self, cmd: Command, selection: Arc<Selection>) {
        if self.busy {
            return;
        }
        let world = self.world.clone();
        let label = if cmd.move_route(world.as_deref(), &selection).is_some() {
            "Moving a chunk in a new copy…"
        } else {
            cmd.progress_label()
        };
        if !cmd.writes() {
            let folder = self.tools.saves_folder.clone();
            return self.start_scan(ScanKind::Index(label), move |progress| {
                jobs::index(cmd, world, folder.as_deref(), progress)
            });
        }
        let display = self.display;
        let tools = self.tools.clone();
        let overlay = self.map.current();
        let output = self.prepare_output();
        self.start(label, move || {
            jobs::run(cmd, world, selection, display, tools, overlay, &output)
        });
    }
    // Chooser results can arrive after the user has focused another field.
    // Retire the previous panel's input before it disappears, including any
    // native text callbacks still in flight from the preceding frame.
    fn release_panel_input(&mut self) {
        self.editing = None;
        self.color_picker = None;
        self.offset_draft = None;
        self.jump_anchor = None;
        self.height_picker.preview = None;
        self.gradient.drag = None;
    }
    fn act(&mut self, action: Action, win: &mut Window, cx: &mut Context<Self>) {
        // A click queued in the last frame must not reach the map through
        // a newly opened picker, or focus a channel after the dialog closed.
        if matches!(
            action,
            Action::CloseColor(_) | Action::Edit(Field::Channel(_))
        ) != self.color_picker.is_some()
        {
            return;
        }
        if matches!(
            action,
            Action::CloseOffset(_) | Action::Edit(Field::Offset(_))
        ) != self.offset_draft.is_some()
            || matches!(action, Action::EditOffset)
                && (self.busy
                    || self.writing.is_some()
                    || self.tools.offset.is_none()
                    || self.tools.clipboard.is_none()
                    || self.world.is_none()
                    || !self.tools_open
                    || self.sidebar != Sidebar::Main
                    || self.png.is_some()
                    || self.dimension_picker.is_some())
        {
            return;
        }
        // Never open an output dialog using the old destination mask. Keep
        // navigation and zoom available until the right button is released.
        if self.removing_destinations() {
            match action {
                Action::Job(_) | Action::Copy | Action::Paste | Action::ClipboardPaste => return,
                #[cfg(windows)]
                Action::CopyJava | Action::PasteJava => return,
                Action::LimitPaste | Action::Undo | Action::Redo => self.cancel_map_gesture(),
                _ => {}
            }
        }
        if !matches!(action, Action::Navigate(..) | Action::Zoom(_)) {
            self.navigation = Default::default();
        }
        if action.replaces_world() {
            return self.guard_open(win, cx, move |s, win, cx| s.dispatch(action, win, cx));
        }
        self.dispatch(action, win, cx);
    }
    fn dispatch(&mut self, action: Action, win: &mut Window, cx: &mut Context<Self>) {
        if self.stale_field_action(action) || self.stale_overlay_action(action) {
            return;
        }
        // A button from the last painted frame may outlive the selection.
        if let Action::Job(Command::Image(scale)) = action
            && self
                .png
                .as_ref()
                .is_none_or(|options| options.scale != scale)
        {
            return;
        }
        if !matches!(action, Action::PngScale(_)) {
            self.png = None;
        }
        if !matches!(action, Action::OpenDimension) && self.dimension_picker.take().is_some() {
            self.status = "Ready".into();
        }
        if action.replaces_world() {
            self.opening_from = Some(Arc::downgrade(&self.selected));
        }
        // A failed parse keeps the same native caret, selection and text undo stack.
        if !matches!(
            action,
            Action::Rules(rule_builder::Edit::Update)
                | Action::Fields(field_editor::Edit::Update)
                | Action::CloseOffset(true)
        ) {
            self.editing = None;
        }
        self.height_picker.preview = None;
        self.gradient.drag = None;
        self.jump_anchor = None;
        self.focus.focus(win, cx);
        self.sidebar = self.sidebar.after(action);
        if let Some(t) = &mut self.timing {
            match action {
                Action::Map(Control::ResetZoom) => t.transition("reset_zoom"),
                Action::Fit => t.transition("fit"),
                Action::Heat(_) => t.transition("overlay"),
                _ => {}
            }
        }
        match action {
            Action::History
            | Action::Languages
            | Action::Help
            | Action::Settings
            | Action::CloseDimensions => {}
            Action::Dimensions => self.switch_dimension(),
            Action::PngOptions => self.prepare_png(),
            Action::PngScale(scale) => {
                if let Some(options) = &mut self.png {
                    options.select(scale);
                }
            }
            Action::ClosePng => self.status = "Ready".into(),
            Action::OpenDimension => self.open_focused_dimension(win, cx),
            Action::OpenRecent(index) => {
                if let Some(entry) = self.recent.get(index).cloned() {
                    self.start_scan(ScanKind::OPEN, move |progress| {
                        jobs::open_recent(&entry, progress)
                    });
                }
            }
            Action::ClearHistory => self.start("Clearing history…", || {
                Ok(Update::History(crate::recent::clear()?))
            }),
            Action::SetLanguage(i) => {
                if !self.busy {
                    self.sidebar = Sidebar::Main;
                    ui_language::set(i);
                    for target in [field_search::Target::Filter, field_search::Target::Change] {
                        self.refresh_fields(target);
                    }
                    let lang = &crate::language::LANGUAGES[i];
                    self.start("Saving language…", move || {
                        preferences::Defaults::save_language(lang.code)?;
                        Ok(Update::Done("Ready".into()))
                    });
                }
            }
            Action::SaveScript(target) => self.save_script(target, false, win, cx),
            Action::SaveScriptAs(target) => self.save_script(target, true, win, cx),
            Action::NewScript(target) => {
                self.request_script(target, script_files::Request::New, win, cx)
            }
            Action::Script(target) => {
                self.request_script(target, script_files::Request::Load(None), win, cx)
            }
            Action::RecentScripts(target) => {
                if self
                    .scripts
                    .recent
                    .take()
                    .is_none_or(|(old, _)| old != target)
                {
                    self.start("Open recent", move || {
                        Ok(Update::ScriptList(
                            target,
                            crate::recent::scripts::list(target)?,
                        ))
                    });
                }
            }
            Action::OpenScript(target, index) => {
                if let Some((kind, paths)) = &self.scripts.recent
                    && target == *kind
                    && let Some(path) = paths.get(index).cloned()
                {
                    self.request_script(target, script_files::Request::Load(Some(path)), win, cx);
                }
            }
            Action::ClearScripts(target) => {
                self.start("Clear", move || {
                    crate::recent::scripts::clear(target)?;
                    Ok(Update::ScriptList(target, Vec::new()))
                });
            }
            Action::Screenshot => self.screenshot(win),
            Action::SavesFolder(reset) => self.change_saves_folder(reset),
            Action::ToggleTiming => self.toggle_timing(),
            Action::ShowLog => self.show_log(cx),
            Action::Trusted(run) => self.pick_groovy(run, win, cx),
            Action::CopyTrustedSum => {
                if let Some(stats) = self.trusted_sum() {
                    cx.write_to_clipboard(ClipboardItem::new_string(stats.sum.to_string()));
                    self.status = "Copied total".into();
                }
            }
            Action::Sum => self.sum_selection(),
            Action::CopySum => {
                if let Some((overlay, stats)) = &self.statistics
                    && self.map.current().as_ref() == Some(overlay)
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(stats.sum.to_string()));
                    self.status = "Copied total".into();
                }
            }

            Action::Rules(rule_builder::Edit::Browse) => self.choose_rule_path(None, win, cx),
            Action::Rules(edit) => self.rules(edit),
            Action::Fields(edit) => self.fields(edit),
            Action::Filter(purpose) => self.run_filter(purpose),
            Action::Structures(rule) => self.adjust_structures(rule),
            Action::CancelJob => {
                if let Some(p) = &self.writing {
                    p.cancel();
                }
                if let Some(scan) = &self.scan {
                    scan.progress.cancel();
                }
            }
            Action::Combine(mode) => self.filter.mode = mode,
            Action::Within => self.filter.within = !self.filter.within,
            Action::FilterOptions => self.filter.options = !self.filter.options,
            Action::LoadSelection(mode) => {
                let selection = self.selected.clone();
                self.start_scan(ScanKind::Load, move |progress| {
                    jobs::load_selection(mode, selection, progress)
                });
            }
            Action::Job(Command::Paste) if !self.can_import() => {}
            Action::Job(cmd) => self.run_job(cmd, self.selected.clone()),
            Action::Map(control) => {
                self.control(control);
                if matches!(control, Control::ResetZoom) {
                    self.refresh_map_pointer(win);
                }
            }
            Action::Navigate(key, fast) => self.begin_pan(key, fast, win, cx),
            Action::Tools => {
                self.map.open = false;
                self.tools_open = !self.tools_open;
                self.end_placement();
            }
            Action::Copy => {
                if let Some(w) = self.world.clone() {
                    let selected = self.selected.clone();
                    self.start("Copying selected chunks…", move || {
                        crate::clipboard::publish(w, &selected)
                    });
                }
            }
            #[cfg(windows)]
            Action::CopyJava => {
                if let Some(w) = self.world.clone() {
                    let selected = self.selected.clone();
                    self.start("Copying for Java…", move || {
                        crate::clipboard::publish_java(w, &selected)
                    });
                }
            }
            #[cfg(windows)]
            Action::PasteJava => {
                if self.world.is_some() {
                    let folder = self.tools.saves_folder.clone();
                    self.start_scan(
                        ScanKind::Index("Reading the Java selection…"),
                        move |progress| crate::clipboard::paste_java(folder.as_deref(), progress),
                    );
                } else {
                    self.status = "Open a destination world before pasting".into();
                    self.error = true;
                }
            }
            Action::ClipboardPaste | Action::Paste => {
                if self.tools.offset.is_some() {
                    self.act(Action::Job(Command::Paste), win, cx);
                } else if self.world.is_none() {
                    self.status = "Open a destination world before pasting".into();
                    self.error = true;
                } else if matches!(action, Action::ClipboardPaste)
                    && let Some(token) = cx
                        .read_from_clipboard()
                        .and_then(|item| crate::clipboard::ticket(item.metadata()?))
                {
                    self.start_scan(
                        ScanKind::Index("Loading copied chunks…"),
                        move |progress| crate::clipboard::restore(token, progress),
                    );
                } else {
                    self.begin_placement();
                }
            }
            Action::EditOffset => self.open_offset(),
            Action::CloseOffset(apply) => self.finish_offset(apply),
            Action::Original => {
                if let Some(offset) = &mut self.tools.offset {
                    *offset = (0, 0);
                    self.tools.vertical = 0;
                    self.grab = None;
                }
            }
            Action::CancelPaste => {
                self.end_placement();
                self.tools.structure_links = None;
                self.status = "Placement cancelled".into();
            }
            Action::ImportLinks => {
                self.tools.structure_links = self
                    .tools
                    .structure_links
                    .is_none()
                    .then_some(LinkScope::Nearby);
            }
            Action::DistantImportLinks => {
                if let Some(scope) = &mut self.tools.structure_links {
                    *scope = LinkScope::include_distant(*scope == LinkScope::Nearby);
                }
            }
            Action::DistantCopyLinks => {
                self.tools.copy_links =
                    LinkScope::include_distant(self.tools.copy_links == LinkScope::Nearby);
            }
            Action::LimitPaste => self.tools.limit = !self.tools.limit,
            Action::Overwrite => self.tools.overwrite = !self.tools.overwrite,
            Action::Force => self.tools.force = !self.tools.force,
            Action::Move(dx, dz) => self.nudge_placement(dx, dz),
            Action::CloseColor(apply) => self.finish_color(apply),
            Action::Edit(field) => self.edit(field),
            Action::Tag(tool) => self.tag_action(tool),
            Action::Vertical(step) => {
                self.tools.vertical = (self.tools.vertical + step).clamp(-255, 255)
            }
            Action::Fit => {
                if let Some(w) = &self.world {
                    self.camera.fit(w);
                    self.refresh_map_pointer(win);
                }
            }
            Action::Zoom(f) => {
                self.camera
                    .zoom((self.camera.width / 2., self.camera.height / 2.), f);
                self.refresh_map_pointer(win);
            }
            Action::Undo => {
                if let Some(mut prev) = self.undo.pop_back() {
                    let before = self.count;
                    self.swap_selection(&mut prev);
                    self.status = ui_language::selection_message(before, self.count);
                    self.redo.push(prev);
                }
            }
            Action::Redo => {
                if let Some(mut next) = self.redo.pop() {
                    let before = self.count;
                    self.swap_selection(&mut next);
                    self.status = ui_language::selection_message(before, self.count);
                    self.undo.push_back(next);
                }
            }
            Action::InvertRegions => {
                if !self.selected.inverted && !self.selected.regions.is_empty() {
                    self.record(SelectionEdit::InvertRegions(Vec::new()));
                }
            }
            Action::Clear => self.change(Selection::default()),
            Action::EmptyChunks => {
                self.cancel_map_gesture();
                self.include_empty = !self.include_empty;
                if !self.busy && !self.error {
                    self.status = if self.include_empty {
                        "Only generated chunks are counted."
                    } else {
                        "Ready"
                    }
                    .into();
                }
            }
            Action::Invert => self.record(SelectionEdit::Invert),
            Action::Grid => self.grid = Grid::both(!self.grid.visible()),
            Action::ChunkGrid => self.grid.chunks = !self.grid.chunks,
            Action::RegionGrid => self.grid.regions = !self.grid.regions,
            Action::ClearCache(scope) => self.clear_cache(scope),
            Action::FocusPanel(field) => self.focus_panel(field, win, cx),
            Action::All => self.change(Selection {
                inverted: true,
                ..Default::default()
            }),
            Action::JavaKeys => self.map.java_keys = !self.map.java_keys,
            Action::Heat(true)
                if !self.map.active
                    && self.map.overlay.metric == mca_selector::overlay::Metric::Script =>
            {
                self.control(Control::Apply);
            }
            Action::Heat(false) if self.scripts.map_session.is_some() => {
                self.stop_groovy_map();
                self.status = trusted_scripts::STOPPED.into();
            }
            Action::Heat(on) if self.map.active != on => {
                self.map.active = on;
                self.redraw_tiles();
            }
            Action::Heat(_) => {}
            Action::View(view) => self.set_view(view),
            Action::Height(step) => self.set_height(step),
            Action::Box => self.pointer = PointerMode::Select,
            Action::Brush => {
                if self.tools.offset.is_none() {
                    self.pointer = PointerMode::Brush;
                }
            }
            Action::Pan => self.pointer = PointerMode::Pan,
        }
        self.check_groovy_map();
        cx.notify();
    }
    fn hit(&self, p: (f64, f64)) -> MapHover {
        let chunk = if !self.include_empty
            && self.tools.offset.is_none()
            && let Some(world) = &self.world
        {
            self.camera.pick(p, world, &self.coverage_cache)
        } else {
            self.camera.chunk_at(p)
        };
        MapHover::at(chunk, self.camera.at(p))
    }
    fn down(&mut self, e: &MouseDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open()
            || self.height_picker.preview.is_some()
            || self.gradient.drag.is_some()
            || self.scroll_drag.is_some()
        {
            return;
        }
        if let Some(owner) = self.map_button() {
            if owner != e.button {
                return;
            }
            // Capture was lost and the matching up event never arrived.
            self.cancel_map_gesture();
            cx.notify();
        }
        self.navigation = Default::default();
        self.focus.focus(win, cx);
        self.editing = None;
        let p = viewport::local(e.position, self.bounds.get());
        if self.world.is_none() {
            return;
        }
        if !self.start_pan_drag(e, p) {
            let hit = self.hit(p);
            self.hover = Some(hit);
            let cell = hit.chunk;
            if let Some((dx, dz)) = self.tools.offset
                && e.button == MouseButton::Left
            {
                self.grab = Some((
                    i64::from(cell.0) - i64::from(dx),
                    i64::from(cell.1) - i64::from(dz),
                ));
                cx.notify();
                return;
            }
            if e.modifiers.shift || self.pointer == PointerMode::Brush {
                if let Some(world) = &self.world {
                    let begin = if self.editable_positions() {
                        Stroke::positions
                    } else {
                        Stroke::new
                    };
                    self.stroke = Some(begin(
                        cell,
                        self.camera.region_mode(),
                        e.button == MouseButton::Left,
                        world,
                    ));
                }
                cx.notify();
                return;
            }
            self.drag = Some(Rect {
                start: cell,
                end: cell,
                add: e.button == MouseButton::Left,
                whole: self.camera.region_mode(),
            });
        }
        cx.notify();
    }
    fn motion(&mut self, e: &MouseMoveEvent, win: &mut Window, cx: &mut Context<Self>) {
        if self.world.is_none()
            || self.height_picker.preview.is_some()
            || self.gradient.drag.is_some()
        {
            return;
        }
        let p = viewport::local(e.position, self.bounds.get());
        let previous = self.hover;
        if e.pressed_button.is_none() && self.map_button().is_some() {
            self.cancel_map_gesture();
            self.hover = Some(self.hit(p));
        } else if !self.track_map_pointer(p) {
            return;
        } else if self.pan_drag.is_none()
            && let (Some(old), Some(hit)) = (previous, self.hover)
            && old.chunk == hit.chunk
            && old.block != hit.block
        {
            // Multiple blocks can pass under the pointer between display
            // frames. Only the final readout matters inside the same chunk.
            if !self.block_frame_pending {
                self.block_frame_pending = true;
                cx.on_next_frame(win, |s, _, cx| {
                    if std::mem::take(&mut s.block_frame_pending) {
                        cx.notify();
                    }
                });
            }
            return;
        }
        cx.notify();
    }
    fn extend_pointer(&mut self, cell: (i32, i32)) -> bool {
        if let Some((x, z)) = self.grab
            && self.tools.offset.is_some()
        {
            let delta = |cell: i32, anchor: i64| {
                (i64::from(cell) - anchor).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
            };
            let next = (delta(cell.0, x), delta(cell.1, z));
            if self.tools.offset == Some(next) {
                return false;
            }
            self.tools.offset = Some(next);
        } else if let (Some(stroke), Some(world)) = (&mut self.stroke, &self.world) {
            return stroke.extend(cell, world);
        } else if let Some(d) = &mut self.drag
            && d.end != cell
        {
            d.end = cell;
        } else {
            return false;
        }
        true
    }
    fn up(&mut self, e: &MouseUpEvent, win: &mut Window, cx: &mut Context<Self>) {
        if e.button == MouseButton::Left && self.gradient.drag.is_some() {
            self.finish_gradient(e.position.x);
            cx.notify();
            return;
        }
        if e.button == MouseButton::Left && self.height_picker.preview.take().is_some() {
            let y = self.height_picker.at(e.position.x);
            self.act(Action::Height(y - self.height), win, cx);
            return;
        }
        if e.button == MouseButton::Left && self.scroll_drag.take().is_some() {
            cx.notify();
        }
        if self.map_button() != Some(e.button) {
            return;
        }
        // Windows can deliver the last position only on button-up. The root
        // also receives releases over panels, where the last preview wins.
        self.finish_map_pointer(e.position);
        self.grab = None;
        let result = if let Some(stroke) = self.stroke.take() {
            if stroke.rejected() {
                Err(viewport::POSITIONS_TOO_LARGE)
            } else {
                Ok(stroke.finish(&self.selected))
            }
        } else if let Some(rect) = self.drag.take()
            && let Some(w) = &self.world
        {
            if self.editable_positions() {
                rect.finish_positions(&self.selected)
            } else {
                Ok(rect.finish(&self.selected, w))
            }
        } else {
            Ok(None)
        };
        match result {
            Ok(Some(edit)) => {
                if self.status == viewport::POSITIONS_TOO_LARGE {
                    self.error = false;
                    self.status = "Ready".into();
                }
                self.record(edit);
            }
            Err(reason) => {
                self.status = reason.into();
                self.error = true;
            }
            Ok(None) => {}
        }
        cx.notify();
    }
    fn key(&mut self, e: &KeyDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.key == "escape" || k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
            self.navigation = Default::default();
        }
        // A held letter can outlive Ctrl, or the panel that took the first
        // press. Never reinterpret it as a fresh command in the new context.
        if k.modifiers.platform || k.modifiers.alt {
            return;
        }
        if k.key == "q" && k.modifiers.control && !k.modifiers.shift {
            if !e.is_held {
                Self::quit(win, cx);
            }
            return;
        }
        if e.is_held && !self.accepts_repeat(k) {
            if self.editing.is_some() {
                cx.stop_propagation();
            }
            return;
        }
        if self.color_picker.is_some() {
            self.color_key(k, win, cx);
        } else if self.offset_draft.is_some() {
            self.offset_key(k, win, cx);
        } else if k.key == "escape"
            && (((self.builder.is_some() || self.inspector.is_some())
                && cx.active_drag_cursor_style() == Some(CursorStyle::OpenHand)
                && cx.stop_active_drag(win))
                || self.gradient.drag.take().is_some()
                || self.height_picker.preview.take().is_some())
        {
            cx.notify();
        } else if k.key == "escape"
            && (self.drag.is_some() || self.stroke.is_some() || self.pan_drag.is_some())
        {
            self.cancel_map_gesture();
        } else if self.png.is_some() || self.dimension_picker.is_some() {
            // Modified keys must neither confirm the chooser nor run a map
            // command behind it. The window-level quit command stays above.
            if !k.modifiers.control {
                if self.png.is_some() {
                    self.png_key(k, win, cx);
                } else {
                    self.dimension_key(k, win, cx);
                }
            }
        } else if k.key == "escape" && self.sidebar == Sidebar::Help && self.inspector.is_none() {
            self.act(Action::Help, win, cx);
        } else if k.key == "escape" && self.writing.is_some() {
            self.act(Action::CancelJob, win, cx);
        } else if self.editing.is_some() {
            self.type_key(k, win, cx);
        } else if let Some(editor) = &self.inspector {
            if let Some(action) = editor.key_action(k) {
                self.act(action, win, cx);
            }
        } else if let Some(action) = self.rule_key(k) {
            cx.stop_propagation();
            self.act(action, win, cx);
        } else {
            let action = match k.key.as_str() {
                "f1" if !k.modifiers.control => Some(Action::Help),
                "f5" if self.world.is_some() && !k.modifiers.control => {
                    Some(Action::Job(Command::Reload))
                }
                "escape" if self.scan.is_some() => Some(Action::CancelJob),
                "escape" if self.sidebar == Sidebar::Recent => Some(Action::History),
                "escape" if self.sidebar == Sidebar::Languages => Some(Action::Languages),
                "escape" if self.sidebar == Sidebar::Settings => Some(Action::Settings),
                "escape"
                    if self.tools_open && self.tools.offset.is_none() && self.changes.is_some() =>
                {
                    self.changes.as_ref().map(|d| Action::Fields(d.escape()))
                }
                "escape" if !self.map.open && !self.tools_open && self.builder.is_some() => {
                    self.builder.as_ref().map(|b| Action::Rules(b.escape()))
                }
                "escape" => {
                    self.cancel_map_gesture();
                    self.tools.offset.map(|_| Action::CancelPaste)
                }
                "," | "comma"
                    if self.world.is_none() && k.modifiers.control && !k.modifiers.shift =>
                {
                    Some(Action::Settings)
                }
                key if self.world.is_none() && key != "o" => None,
                key if k.modifiers.control => shortcuts::shortcut(
                    key,
                    k.modifiers.shift,
                    self.map.java_keys,
                    self.filter.mode,
                ),
                "up" if self.tools.offset.is_some() => Some(Action::Move(0, -1)),
                "down" if self.tools.offset.is_some() => Some(Action::Move(0, 1)),
                "left" if self.tools.offset.is_some() => Some(Action::Move(-1, 0)),
                "right" if self.tools.offset.is_some() => Some(Action::Move(1, 0)),
                "e" => {
                    let style = map_controls::Section::Style;
                    Some(Action::Map(
                        if self.map.open
                            && self.map.section == style
                            && self.sidebar == Sidebar::Main
                        {
                            Control::Panel
                        } else {
                            Control::Section(style)
                        },
                    ))
                }
                "m" => Some(Action::Map(Control::Markers)),
                "k" => Some(Action::Map(Control::Coordinates)),
                "g" => Some(Action::Grid),
                "n" if !self.map.presets.is_empty() => Some(Action::Map(Control::Group)),
                "n" => Some(Action::Map(Control::Cycle)),
                "o" if self.world.is_some() && self.map.active => Some(Action::Map(Control::Range)),
                "pageup" => Some(Action::Height(1)),
                "pagedown" => Some(Action::Height(-1)),
                "b" if self.tools.offset.is_none() => Some(if self.pointer == PointerMode::Brush {
                    Action::Box
                } else {
                    Action::Brush
                }),
                "h" => Some(Action::Heat(!self.map.active)),
                "f" => Some(Action::Fit),
                "i" if k.modifiers.shift => Some(Action::InvertRegions),
                "i" => Some(Action::Invert),
                "c" => Some(Action::Clear),
                // TileMap uses independent 5% steps. Keep Ctrl and the
                // toolbar available for larger jumps in either key layout.
                "+" | "=" if self.map.java_keys => Some(Action::Zoom(1.05)),
                "-" if self.map.java_keys => Some(Action::Zoom(0.95)),
                "+" | "=" => Some(Action::Zoom(1.4)),
                "-" => Some(Action::Zoom(1. / 1.4)),
                key if !e.is_held => keyboard_pan::PanKey::parse(key)
                    .map(|key| Action::Navigate(key, k.modifiers.shift)),
                _ => None,
            };
            if let Some(action) = action {
                self.act(action, win, cx);
            }
        }
        cx.notify();
    }
}

fn dialog_card(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(424.))
        .max_w_full()
        .flex()
        .flex_col()
        .gap_3()
        .p_5()
        .rounded_xl()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(EDGE))
        .shadow_lg()
}

fn dialog_layer(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .bg(rgba(0x030a148c))
        .flex()
        .items_center()
        .justify_center()
        .p_3()
}

fn row() -> Div {
    div().flex().flex_row().items_center().gap_2()
}
fn label(s: &'static str) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(MUTED))
        .child(tr(s))
}
fn button(
    cx: &mut Context<Studio>,
    name: &'static str,
    action: Action,
    active: bool,
) -> impl IntoElement + Styled + use<> {
    caption_button(cx, name, tr(name).into(), action, active)
}

fn caption_button(
    cx: &mut Context<Studio>,
    name: &'static str,
    caption: SharedString,
    action: Action,
    active: bool,
) -> impl IntoElement + Styled + use<> {
    div()
        .id(name)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .h(px(32.))
        .px(px(if ui_language::current() == 0 { 12. } else { 6. }))
        .rounded(px(6.))
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(if ui_language::current() == 0 {
            13.
        } else {
            12.5
        }))
        .whitespace_nowrap()
        .cursor_pointer()
        .bg(rgb(if active { ACCENT } else { 0x273443 }))
        .text_color(rgb(if active { 0x092a24 } else { FG }))
        .hover(move |s| s.bg(rgb(if active { 0x93f2da } else { 0x35475b })))
        .on_click(cx.listener(move |this, _, win, cx| this.act(action, win, cx)))
        .child(caption)
}

fn mark() -> Div {
    let block = |c| div().size(px(12.)).rounded(px(2.)).bg(rgb(c));
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(
            row()
                .gap(px(3.))
                .child(block(0x2d987d))
                .child(block(ACCENT)),
        )
        .child(
            row()
                .gap(px(3.))
                .child(block(0x438a85))
                .child(block(0xa2f7d0)),
        )
}
impl Render for Studio {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // An intervening redraw already includes the latest pointer position.
        self.block_frame_pending = false;
        let sz = window.viewport_size();
        self.camera.width = (f32::from(sz.width) - panel_width()).max(1.) as f64;
        self.camera.height = (f32::from(sz.height) - 96.).max(1.) as f64;
        self.poll(cx);
        self.pan_frame(window, cx);
        self.check_groovy_map();
        // Scans and writes update an atomic counter between completion messages.
        // Redraw their status at most ten times per second when otherwise idle.
        if (self.scan.is_some() || self.writing.is_some()) && !self.progress_timer {
            self.progress_timer = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let _ = this.update(cx, |studio, cx| {
                    studio.progress_timer = false;
                    if studio.scan.is_some() || studio.writing.is_some() {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if let Some(editor) = &mut self.inspector {
            editor.fit_table();
        }
        if let Some(editor) = &self.inspector {
            return self.tag_panel(editor, cx);
        }
        self.load_field_preview();
        self.refresh_placement();
        let mut scene = self.scene();
        let legend = self.marker_layer(&mut scene);
        let overview = scene.coverage.is_some() || scene.header_color.is_some();
        let loaded = self.world.is_some();
        if loaded && let Some(t) = &mut self.timing {
            t.frame(
                window,
                scene
                    .coverage
                    .as_ref()
                    .map_or(scene.tiles.len(), |c| c.regions),
                self.ready_tiles,
                self.failed.len(),
                self.pending.len(),
                if scene.coverage.is_some() {
                    "coverage"
                } else if scene.header_color.is_some() {
                    "headers"
                } else {
                    "terrain"
                },
            );
        }
        let (regions, total) = self
            .world
            .as_ref()
            .map(|w| (w.regions.len(), w.count))
            .unwrap_or_default();
        let overlay_sample = self.overlay_sample(overview);
        let info = self
            .hover
            .map(|hit| {
                let (x, z) = hit.chunk;
                let (r, i) = Region::at(x, z);
                if !overview
                    && self
                        .images
                        .get(&r)
                        .and_then(|image| image.unreadable.as_ref())
                        .is_some_and(|errors| errors.slots.contains(i))
                {
                    return format!(
                        "{}  {x}, {z}       {}  {}, {}",
                        tr("Unreadable chunk"),
                        tr("Region"),
                        r.0,
                        r.1
                    );
                }
                let prefix = overlay_sample
                    .map(|value| {
                        format!(
                            "{}  {value}      ",
                            ui_language::metric_label(self.map.overlay.metric)
                        )
                    })
                    .unwrap_or_default();
                let names = if overview {
                    String::new()
                } else {
                    self.hovered_markers(r, i, hit.block)
                };
                let block = hit.block.map_or_else(String::new, |(bx, bz)| {
                    format!("{}  {bx}, {bz}      ", tr("Block"))
                });
                format!(
                    "{names}{prefix}{block}{}  {x}, {z}      {}  {}, {}",
                    tr("Chunk"),
                    tr("Region"),
                    r.0,
                    r.1
                )
            })
            .unwrap_or_else(|| {
                if self.tools.offset.is_some() || self.pointer == PointerMode::Pan {
                    tr("Wheel to zoom").into()
                } else {
                    tr("Wheel to zoom   ·   Shift-drag to paint").into()
                }
            });
        let status = if let Some(status) = self.save_status() {
            status
        } else if let Some(scan) = &self.scan {
            if !scan.progress.cancelled() && scene.tiles.iter().any(|t| t.provisional) {
                scan_status::region_progress(
                    "Selection preview",
                    scan.progress.completed(),
                    regions,
                )
            } else {
                scan.status(regions)
            }
        } else if !overview
            && self.ready_tiles < scene.tiles.len()
            && !self.pending.is_empty()
            && !self.error
            && !self.busy
        {
            scan_status::region_progress("Rendering terrain", self.ready_tiles, scene.tiles.len())
        } else if self.status == "Ready"
            && let Some((overlay, stats)) = &self.statistics
            && self.map.current().as_ref() == Some(overlay)
        {
            format!("{}   ·   {}", tr("Sum selection"), stats.sum)
        } else if scene.header_color.is_some()
            && !self.busy
            && !self.error
            && self.status == "World ready"
        {
            tr("Occupied chunks   ·   Adjust low detail in View").into()
        } else if self.camera.scale < viewport::TERRAIN_SCALE
            && !self.busy
            && !self.error
            && self.status == "World ready"
        {
            "Region coverage   ·   Ctrl+click to zoom to terrain".into()
        } else if overview && !self.busy && !self.error && self.status == "World ready" {
            "Region coverage   /   Zoom in for terrain".into()
        } else {
            self.status.clone()
        };
        let b = self.bounds.clone();
        let map = if loaded {
            div()
                .id("map-viewport")
                // The pointer still identifies a chunk after keyboard input.
                // Clear it only when it actually leaves the map.
                .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
                .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                    if !inside && this.hover.take().is_some() {
                        cx.notify();
                    }
                }))
                .relative()
                .flex_1()
                .h_full()
                .min_w_0()
                .overflow_hidden()
                .bg(rgb(self.map.style.background.colors()[0]))
                .on_mouse_down(MouseButton::Left, cx.listener(Self::down))
                .on_mouse_down(MouseButton::Right, cx.listener(Self::down))
                .on_mouse_down(MouseButton::Middle, cx.listener(Self::down))
                .on_mouse_move(cx.listener(Self::motion))
                .on_scroll(cx.listener(Self::scroll_map))
                .on_pinch(cx.listener(Self::pinch_map))
                .child(
                    canvas(
                        move |bounds, _, _| b.set(bounds),
                        move |bounds, _, win, _| scene.paint(bounds, win),
                    )
                    .size_full(),
                )
                .children(self.map.visible_coordinates().render(self.camera))
                .children(legend.labels)
                .into_any_element()
        } else {
            self.welcome(cx).into_any_element()
        };
        let top = row()
            .flex_none()
            .h(px(62.))
            .px_5()
            .gap_2()
            .border_b_1()
            .border_color(rgb(EDGE))
            .bg(rgb(PANEL))
            .child(mark())
            .when(f32::from(sz.width) > 1050., |d| {
                d.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(18.))
                        .child("MCA Selector"),
                )
            })
            .child(button(cx, "Open world", Action::Job(Command::Open), true))
            .when(loaded && !self.recent.is_empty(), |d| {
                d.child(button(
                    cx,
                    if f32::from(sz.width) > 1260. {
                        "Open recent"
                    } else {
                        "▾"
                    },
                    Action::History,
                    self.sidebar == Sidebar::Recent,
                ))
            })
            .when(!loaded, |d| {
                d.child(button(
                    cx,
                    "Settings",
                    Action::Settings,
                    self.sidebar == Sidebar::Settings,
                ))
            })
            .when(loaded, |d| {
                d.child(button(cx, "Tools", Action::Tools, self.tools_open))
                    .child(button(
                        cx,
                        "View",
                        Action::Map(Control::Panel),
                        self.map.open,
                    ))
            })
            .child(button(
                cx,
                if f32::from(sz.width) > 1050. {
                    "Language"
                } else {
                    &crate::language::LANGUAGES[ui_language::current()].code[..2]
                },
                Action::Languages,
                self.sidebar == Sidebar::Languages,
            ))
            .child(div().flex_1())
            .when(loaded, |top| {
                top.child(button(
                    cx,
                    if self.tools.offset.is_some() {
                        "Move preview"
                    } else {
                        "Select"
                    },
                    Action::Box,
                    self.pointer == PointerMode::Select,
                ))
                .when(self.tools.offset.is_none(), |top| {
                    top.child(button(
                        cx,
                        "Brush",
                        Action::Brush,
                        self.pointer == PointerMode::Brush,
                    ))
                })
                .child(button(
                    cx,
                    "Pan",
                    Action::Pan,
                    self.pointer == PointerMode::Pan,
                ))
                .child(button(cx, "Grid", Action::Grid, self.grid.visible()))
                .child(button(cx, "−", Action::Zoom(1. / 1.4), false))
                .child(
                    div()
                        .text_size(px(13.))
                        .w(px(56.))
                        .whitespace_nowrap()
                        .text_center()
                        .child(self.camera.percentage()),
                )
                .child(button(cx, "+", Action::Zoom(1.4), false))
                .child(button(cx, "Fit", Action::Fit, false))
            });
        let side = if let Some(options) = &self.png {
            options.panel(cx).into_any_element()
        } else if let Some(picker) = &self.dimension_picker {
            picker.panel(cx).into_any_element()
        } else if self.sidebar == Sidebar::Help {
            self.help_panel(cx).into_any_element()
        } else if self.sidebar == Sidebar::Languages {
            self.languages(cx).into_any_element()
        } else if !loaded && self.sidebar == Sidebar::Settings {
            self.welcome_settings(cx).into_any_element()
        } else if !self.recent.is_empty() && (self.sidebar == Sidebar::Recent || !loaded) {
            self.history_panel(cx).into_any_element()
        } else if !loaded {
            div().into_any_element()
        } else if self.map.open && loaded {
            self.map_panel(legend.counts, overlay_sample, cx)
                .into_any_element()
        } else if self.tools_open && loaded {
            if let Some(draft) = &self.changes
                && self.tools.offset.is_none()
            {
                draft.panel(self, cx).into_any_element()
            } else {
                self.tool_panel(cx).into_any_element()
            }
        } else if let Some(editor) = &self.builder {
            editor.panel(self, cx).into_any_element()
        } else {
            self.sidebar(regions, total, sz.height < px(910.), overlay_sample, cx)
                .into_any_element()
        };
        let bottom = row()
            .h(px(34.))
            .flex_none()
            .px_4()
            .border_t_1()
            .border_color(rgb(EDGE))
            .bg(rgb(BASE))
            .text_size(px(12.))
            .text_color(rgb(MUTED))
            .child(div().size(px(7.)).rounded_full().bg(rgb(if self.error {
                0xfd8787
            } else {
                ACCENT
            })))
            .when(self.scripts.map_session.is_some(), |bar| {
                bar.child(
                    button(cx, trusted_scripts::STOP, Action::Heat(false), false)
                        .h(px(26.))
                        .text_color(rgb(0xf4c766)),
                )
            })
            .child(error_details::message(
                &status,
                self.error && !self.busy,
                cx,
            ))
            .when(
                self.scan.as_ref().is_some_and(|s| s.progress.cancellable())
                    || self.can_cancel_save(),
                |bar| bar.child(button(cx, "Cancel  ·  Esc", Action::CancelJob, false)),
            )
            .when(loaded && !self.error, |d| {
                let mode = div().ml_4().flex_none().whitespace_nowrap();
                let mode = if let Some(offset) = self.tools.offset {
                    mode.flex()
                        .items_center()
                        .gap_2()
                        .child(tr("Offset"))
                        .child(tools_panel::offset_readout(offset))
                } else {
                    let regions = self
                        .camera
                        .selection_region_mode(self.drag, self.stroke.as_ref());
                    mode.text_color(rgb(ACCENT)).child(tr(if regions {
                        "Region mode"
                    } else {
                        "Chunk mode"
                    }))
                };
                d.child(
                    div()
                        .when(self.hover.is_some(), |d| d.min_w_0().truncate())
                        .child(info),
                )
                .child(mode)
            })
            .child(self.help_button(cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BASE))
            .text_color(rgb(FG))
            .text_size(px(14.))
            .font_family("Segoe UI")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_key_up(cx.listener(Self::release_pan))
            .on_modifiers_changed(cx.listener(Self::pan_modifiers))
            .when(!self.busy && !self.dialog_open(), |root| {
                root.drag_over::<ExternalPaths>(|style, _, _, _| {
                    style.border_2().border_color(rgb(ACCENT))
                })
                .on_drop(cx.listener(Self::drop_files))
            })
            .when(self.gradient.drag.is_some(), |root| {
                root.on_mouse_move(cx.listener(Self::drag_gradient))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::up))
            })
            .when(self.height_picker.preview.is_some(), |root| {
                root.on_mouse_move(cx.listener(Self::drag_height))
            })
            .when(self.scroll_drag.is_some(), |root| {
                root.on_mouse_move(cx.listener(Self::move_scrollbar))
            })
            .on_mouse_up(MouseButton::Left, cx.listener(Self::up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::up))
            // After a key press GPUI suppresses hover until the mouse moves.
            // A stationary release then follows the outside path even on the map.
            .when_some(self.map_button(), |root, button| {
                root.on_mouse_up_out(button, cx.listener(Self::up))
            })
            .child(top)
            .child(row().flex_1().gap_0().min_h_0().child(side).child(map))
            .child(bottom)
            .when_some(self.offset_draft.as_deref(), |root, draft| {
                root.child(self.offset_dialog(draft, cx))
            })
            .when_some(self.color_picker.as_deref(), |root, picker| {
                root.child(self.color_dialog(picker, cx))
            })
            .into_any_element()
    }
}

// Exercise the same capture, paint and history paths as the desktop.
#[cfg(test)]
#[gpui::test]
fn pointer_edits_share_undo_with_inversion_and_clear(cx: &mut gpui::TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("copy");
    mca_selector::fixture::generate(&path, 1, false).unwrap();
    let w = Arc::new(World::open(&path).unwrap());
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut app = Studio::empty(None, window, cx);
        app.world = Some(w.clone());
        // Leave the only terrain tile pending. This exercises painting
        // before tiles arrive without waking GPUI's deterministic test
        // scheduler from a real Rayon thread.
        app.pending.insert((app.epoch, Region(0, 0)));
        app.camera.x = 16.5;
        app.camera.z = 16.5;
        app.camera.scale = 12.;
        app.map.java_keys = false;
        app
    });
    let state = |cx: &mut gpui::VisualTestContext| {
        view.read_with(cx, |app, _| {
            assert_eq!(app.count, w.count_selected(&app.selected));
            (app.count, app.undo.len(), app.redo.len())
        })
    };
    let at = |dx: f32, dz: f32| {
        view.read_with(cx, |app, _| {
            let origin = app.bounds.get().origin;
            gpui::point(
                origin.x + px(app.camera.width as f32 / 2. + dx * 12.),
                origin.y + px(app.camera.height as f32 / 2. + dz * 12.),
            )
        })
    };
    let (a, b) = (at(-3., -1.), at(3., 1.));
    let drag = |cx: &mut gpui::VisualTestContext, button| {
        cx.simulate_mouse_down(a, button, Default::default());
        cx.simulate_mouse_move(b, button, Default::default());
        cx.simulate_mouse_up(b, button, Default::default());
    };
    drag(cx, MouseButton::Left);
    assert_eq!(state(cx), (21, 1, 0));
    drag(cx, MouseButton::Left);
    assert_eq!(state(cx), (21, 1, 0));
    cx.simulate_keystrokes("b");
    drag(cx, MouseButton::Right);
    assert_eq!(state(cx), (14, 2, 0));
    cx.simulate_keystrokes("i c");
    assert_eq!(state(cx), (0, 4, 0));
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(state(cx), (1010, 3, 1));
    cx.simulate_keystrokes("ctrl-z ctrl-z");
    assert_eq!(state(cx), (21, 1, 3));
    cx.simulate_keystrokes("ctrl-y ctrl-shift-z");
    assert_eq!(state(cx), (1010, 3, 1));
    cx.simulate_keystrokes("ctrl-z ctrl-z ctrl-z");
    assert_eq!(state(cx), (0, 0, 4));
    drag(cx, MouseButton::Left);
    assert_eq!(state(cx), (7, 1, 0));
}

#[cfg(test)]
#[gpui::test]
fn empty_positions_pointer_edits_keep_live_count_and_history(cx: &mut gpui::TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("copy");
    mca_selector::fixture::generate(&path, 1, false).unwrap();
    let world = Arc::new(World::open(&path).unwrap());
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut app = Studio::empty(None, window, cx);
        app.world = Some(world.clone());
        app.pending.insert((app.epoch, Region(0, 0)));
        app.camera.x = 31.5;
        app.camera.z = 16.5;
        app.camera.scale = 12.;
        app.map.java_keys = false;
        app
    });
    let origin = view.read_with(cx, |app, _| {
        let p = app.bounds.get().origin;
        gpui::point(
            p.x + px(app.camera.width as f32 / 2.),
            p.y + px(app.camera.height as f32 / 2.),
        )
    });
    let at = |dx: i32| gpui::point(origin.x + px((dx * 12) as f32), origin.y);
    let drag = |cx: &mut gpui::VisualTestContext, start, button| {
        cx.simulate_mouse_down(at(start), button, Default::default());
        cx.simulate_mouse_move(at(3), button, Default::default());
        cx.simulate_mouse_up(at(3), button, Default::default());
    };
    let toggle = |cx: &mut gpui::VisualTestContext| {
        view.update_in(cx, |s, window, cx| s.act(Action::EmptyChunks, window, cx));
    };
    let check = |cx: &mut gpui::VisualTestContext, generated, absent| {
        view.read_with(cx, |s, _| {
            assert_eq!(s.count, u64::from(generated));
            assert_eq!(s.count, world.count_selected(&s.selected));
            assert_eq!(s.selected.contains(31, 16), generated);
            for x in 32..=34 {
                assert_eq!(s.selected.contains(x, 16), absent);
            }
            assert_eq!(s.pending.len(), 1);
            let mut csv = Vec::new();
            s.selected.write(&mut csv).unwrap();
            assert_eq!(Selection::read(&csv[..]).unwrap(), *s.selected);
        });
    };
    drag(cx, 0, MouseButton::Left);
    check(cx, true, false);
    cx.simulate_keystrokes("ctrl-z");
    toggle(cx);
    drag(cx, 0, MouseButton::Left);
    check(cx, true, true);
    cx.simulate_keystrokes("ctrl-z");
    check(cx, false, false);
    cx.simulate_keystrokes("ctrl-y b");
    drag(cx, 0, MouseButton::Right);
    check(cx, false, false);
    drag(cx, 1, MouseButton::Left);
    check(cx, false, true);
    cx.simulate_mouse_down(at(0), MouseButton::Left, Default::default());
    toggle(cx);
    cx.simulate_mouse_up(at(0), MouseButton::Left, Default::default());
    check(cx, false, true);
    cx.simulate_keystrokes("ctrl-z");
    check(cx, false, false);
}

#[cfg(test)]
#[gpui::test]
fn java_coordinate_shortcut_preserves_style_and_selection(cx: &mut gpui::TestAppContext) {
    use coordinates::Coordinates::{Dynamic, Edge, Grid, Off};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("copy");
    mca_selector::fixture::generate(&path, 1, false).unwrap();
    let world = Arc::new(World::open(&path).unwrap());
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut app = Studio::empty(None, window, cx);
        app.world = Some(world);
        app.pending.insert((app.epoch, Region(0, 0)));
        app.map.java_keys = true;
        app
    });
    let state = |cx: &mut gpui::VisualTestContext| {
        view.read_with(cx, |s, _| {
            (s.map.visible_coordinates(), s.map.coordinates, s.count)
        })
    };
    cx.simulate_keystrokes("ctrl-a ctrl-z");
    for style in [Dynamic, Edge, Grid] {
        assert_eq!(state(cx), (style, style, 1024));
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(state(cx), (Off, style, 1024));
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(state(cx), (style, style, 1024));
        cx.simulate_keystrokes("k");
    }
    assert_eq!(state(cx), (Off, Off, 1024));
    cx.simulate_keystrokes("k k ctrl-z k");
    assert_eq!(state(cx), (Dynamic, Dynamic, 1024));
    view.update(cx, |s, _| s.map.java_keys = false);
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(state(cx), (Dynamic, Dynamic, 0));
}
