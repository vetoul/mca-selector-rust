use crate::{
    jobs::{self, Command, Message, ScriptTarget, Update},
    viewport::{self, Camera, Grid, Rect, Scene, Stroke, Tile},
};
// Keep Rust's unit-test attribute unambiguous when GPUI exports its own.
#[cfg(test)]
use core::prelude::v1::test;
use gpui::{prelude::*, *};
use mca_selector::tiles::{Display, VerticalView};
use mca_selector::{
    selection::{Combine, Region, Selection},
    world::World,
};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

#[path = "coordinates.rs"]
mod coordinates;
#[path = "filter_panel.rs"]
mod filter_panel;
#[path = "history_panel.rs"]
mod history_panel;
#[path = "inputs.rs"]
mod inputs;
#[path = "map_controls.rs"]
mod map_controls;
#[path = "markers.rs"]
mod markers;
#[path = "preferences.rs"]
mod preferences;
#[path = "preview.rs"]
mod preview;
#[path = "preview_timing.rs"]
mod preview_timing;
#[path = "screenshot.rs"]
mod screenshot;
#[path = "statistics.rs"]
mod statistics;
#[path = "tag_editor.rs"]
mod tag_editor;
#[path = "tools_panel.rs"]
mod tools_panel;
#[path = "ui_language.rs"]
mod ui_language;
use inputs::{Editing, Field};
use map_controls::{Control, Settings};
use tag_editor::{Editor, Tool};
use ui_language::{panel_width, tr};

const BASE: u32 = 0x10171f;
const PANEL: u32 = 0x18212b;
const EDGE: u32 = 0x2d3945;
const FG: u32 = 0xe7eef6;
const MUTED: u32 = 0x9eafbe;
const ACCENT: u32 = 0x63e2c3;
use preview::{MAX_DETAIL, MAX_TERRAIN};

pub fn launch(
    path: Option<PathBuf>,
    dimension: Option<String>,
    language: Option<usize>,
    trace: Option<crate::trace::Trace>,
) {
    gpui_platform::application().run(move |cx| {
        cx.set_app_identity("vetoul.MCASelector", "MCA Selector");
        let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(880.), px(680.))),
            titlebar: Some(TitlebarOptions {
                title: Some("MCA Selector".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let task = cx.open_window(options, move |window, cx| {
            cx.new(|cx| Studio::new(path, dimension, language, trace, window, cx))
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
}

#[derive(Clone, Copy)]
enum Action {
    History,
    OpenRecent(usize),
    ClearHistory,
    Job(Command),
    Script(ScriptTarget),
    Sum,
    CopySum,
    Screenshot,
    Filter,
    CancelFilter,
    Grow,
    IncludeStructures,
    Within,
    Combine(Combine),
    FilterOptions,
    Pan,
    Brush,
    Box,
    Grid,
    ChunkGrid,
    RegionGrid,
    ClearCache,
    Heat(bool),
    Map(Control),
    View(VerticalView),
    Height(i32),
    Undo,
    Redo,
    InvertRegions,
    Clear,
    Invert,
    Fit,
    Zoom(f64),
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
    Overwrite,
    LimitPaste,
    Force,
    Move(i32, i32),
}

#[derive(Clone, Copy, PartialEq)]
enum PointerMode {
    Select,
    Brush,
    Pan,
}

enum CacheClear {
    Idle,
    Waiting(Arc<World>, Arc<Selection>),
    Clearing,
}

struct Studio {
    focus: FocusHandle,
    tools: jobs::Tools,
    inspector: Option<Editor>,
    tags: tag_editor::Inputs,
    tools_open: bool,
    history_open: bool,
    recent: Vec<crate::recent::Recent>,
    languages_open: bool,
    grab: Option<(i32, i32)>,
    world: Option<Arc<World>>,
    mask_cache: Rc<std::cell::RefCell<viewport::MaskCache>>,
    timing: Option<preview_timing::Timing>,
    visible: viewport::Visible,
    camera: Camera,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    selected: Arc<Selection>,
    count: u64,
    undo: VecDeque<Arc<Selection>>,
    redo: Vec<Arc<Selection>>,
    stroke: Option<Stroke>,
    grid: Grid,
    map: Settings,
    display: Display,
    height: i32,
    pointer: PointerMode,
    drag: Option<Rect>,
    last: Option<(f64, f64)>,
    hover: Option<(i32, i32)>,
    filter: filter_panel::Filter,
    statistics: Option<(
        mca_selector::overlay::Overlay,
        mca_selector::overlay::Statistics,
    )>,
    summing: bool,
    filtering: Option<Arc<mca_selector::query::Progress>>,
    editing: Option<Editing>,
    status: String,
    error: bool,
    tx: async_channel::Sender<Message>,
    inbox: VecDeque<Message>,
    progress_timer: bool,
    busy: bool,
    cache_clear: CacheClear,
    epoch: u64,
    pending: HashSet<(u64, Region)>,
    batches: usize,
    ready_tiles: usize,
    scanning: HashSet<(u64, Region)>,
    images: HashMap<Region, jobs::Image>,
    failed: HashSet<Region>,
}

impl Studio {
    fn new(
        path: Option<PathBuf>,
        dimension: Option<String>,
        language: Option<usize>,
        trace: Option<crate::trace::Trace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Only the UI schedules work. The number of outstanding messages is
        // bounded by tile batches, two marker jobs and one foreground command.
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
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut studio = Self {
            focus,
            tools: Default::default(),
            inspector: None,
            tags: Default::default(),
            tools_open: false,
            recent: crate::recent::list().unwrap_or_default(),
            mask_cache: Default::default(),
            timing: trace.map(preview_timing::Timing::new),
            visible: Default::default(),
            history_open: false,
            languages_open: false,
            grab: None,
            tx,
            inbox: VecDeque::new(),
            progress_timer: false,
            world: None,
            camera: Camera::default(),
            bounds: Default::default(),
            selected: Arc::default(),
            count: 0,
            undo: Default::default(),
            redo: Default::default(),
            stroke: None,
            grid: Grid::both(true),
            map: Default::default(),
            display: Display::default(),
            height: 56,
            pointer: PointerMode::Select,
            drag: None,
            last: None,
            hover: None,
            filter: Default::default(),
            statistics: None,
            summing: false,
            filtering: None,
            editing: None,
            status: "Choose a Java Edition save to begin".into(),
            error: false,
            busy: false,
            cache_clear: CacheClear::Idle,
            epoch: 0,
            pending: Default::default(),
            batches: 0,
            ready_tiles: 0,
            scanning: Default::default(),
            images: Default::default(),
            failed: Default::default(),
        };
        if let Err(err) = preferences::Defaults::load(&mut studio) {
            studio.error = true;
            studio.status = format!("Using factory defaults   ·   {err}");
        }
        if let Some(i) = language {
            ui_language::set(i);
        }
        if let Some(p) = path {
            studio.start("Opening world", move || {
                jobs::open_dimension(&p, dimension.as_deref())
            });
        }
        studio
    }

    fn start(&mut self, label: &str, f: impl FnOnce() -> anyhow::Result<Update> + Send + 'static) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = label.to_owned();
        self.error = false;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Background task failed")));
            let _ = tx.try_send(Message::Job(result));
        });
    }
    fn reset_tiles(&mut self) {
        self.epoch += 1;
        // GPUI 0.3 tracks RenderImage via Weak and reclaims unused atlas
        // entries together at frame end. Explicit per-image drops repeatedly
        // scan all resident tiles, stalling jumps from large overviews.
        self.images.clear();
        // Older requests occupy their worker slots until they return.
        self.failed.clear();
    }
    fn apply(&mut self, selection: Arc<Selection>) {
        if let Some(scan) = &self.filtering {
            scan.cancel();
        }
        self.count = self
            .world
            .as_ref()
            .map_or(0, |w| w.count_selected(&selection));
        if self.count == 0 {
            self.tools.limit = false;
        }
        self.statistics = None;
        self.selected = selection;
    }
    fn change(&mut self, s: Selection) {
        if *self.selected == s {
            return;
        }
        self.redo.clear();
        self.undo.push_back(self.selected.clone());
        if self.undo.len() > 20 {
            self.undo.pop_front();
        }
        self.apply(Arc::new(s));
    }
    fn begin_placement(&mut self) {
        if let Some(clip) = self.tools.clipboard.as_ref() {
            self.pointer = PointerMode::Select;
            self.map.open = false;
            self.tools_open = true;
            self.error = false;
            self.tools.offset = Some((
                self.camera.x.floor() as i32 - clip.center.0,
                self.camera.z.floor() as i32 - clip.center.1,
            ));
            self.status = "Drag to position   ·   Ctrl+V to save   ·   Esc to cancel".into();
        } else {
            self.status = "Copy chunks first with Ctrl+C".into();
            self.error = true;
        }
    }
    fn poll(&mut self, cx: &mut Context<Self>) {
        while let Some(msg) = self.inbox.pop_front() {
            match msg {
                Message::Job(result) => {
                    self.busy = false;
                    self.cache_clear = CacheClear::Idle;
                    self.error = false;
                    let summing = std::mem::take(&mut self.summing);
                    if self.filtering.take().is_some_and(|p| p.cancelled()) {
                        self.status = if summing {
                            "Sum cancelled"
                        } else {
                            "Filter cancelled"
                        }
                        .into();
                        continue;
                    }
                    match result {
                        Ok(Update::Statistics(overlay, stats)) => {
                            if self.map.current().as_ref() == Some(&overlay) {
                                self.status = "Ready".into();
                                self.statistics = Some((overlay, stats));
                            } else {
                                self.status = "Overlay changed".into();
                            }
                        }
                        Ok(Update::Reloaded(world)) => {
                            self.reset_tiles();
                            self.status = format!(
                                "{}   ·   {} {}",
                                tr("Reload"),
                                formatted(world.count),
                                tr("chunks")
                            );
                            if let Some(t) = &mut self.timing {
                                t.indexed(&world);
                            }
                            self.world = Some(world);
                            self.apply(self.selected.clone());
                            self.hover = None;
                        }
                        Ok(Update::History(items)) => {
                            self.recent = items;
                            self.history_open = false;
                            self.status = "Ready".into();
                        }
                        Ok(Update::Opened(world, history)) => {
                            self.reset_tiles();
                            self.filter.within = false;
                            self.filter.mode = Combine::Replace;
                            self.camera.fit(&world);
                            self.history_open = false;
                            match history {
                                Ok(items) => {
                                    self.recent = items;
                                    self.status = "World ready".into();
                                }
                                Err(e) => {
                                    self.error = true;
                                    self.status = format!(
                                        "World ready   ·   Could not update recent worlds   ·   {e}"
                                    );
                                }
                            }
                            if let Some(t) = &mut self.timing {
                                t.indexed(&world);
                            }
                            self.world = Some(world);
                            self.apply(Arc::default());
                            self.undo.clear();
                            self.redo.clear();
                            self.stroke = None;
                            self.tools.offset = None;
                            self.tools.reset_import();
                            self.tools_open = false;
                            self.editing = None;
                            self.grab = None;
                            self.hover = None;
                            self.drag = None;
                            self.last = None;
                        }
                        Ok(Update::Published(publication)) => {
                            let count = formatted(publication.clip.count);
                            self.tools.clipboard = Some(publication.clip);
                            self.tools.reset_import();
                            self.tools.offset = None;
                            match publication.item {
                                Ok((text, metadata)) => {
                                    cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(
                                        text, metadata,
                                    ));
                                    self.status =
                                        format!("Copied {count} chunks   ·   Ctrl+V to place");
                                }
                                Err(e) => {
                                    self.status = format!(
                                        "Copied {count} chunks in this window only   ·   {e}"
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
                            self.editing = None;
                            self.tools.clipboard = Some(clip);
                            self.tools.offset = Some((0, 0));
                            self.tools.reset_import();
                            self.map.open = false;
                            self.tools_open = true;
                            self.pointer = PointerMode::Select;
                            self.status = "Source ready at original coordinates".into();
                        }
                        Ok(Update::Inspected(doc)) => {
                            self.tags = Default::default();
                            self.editing = None;
                            self.inspector = Some(Editor::new(doc));
                            self.status = "Select a tag to inspect or edit it".into();
                        }
                        Ok(Update::SavedTags(path)) => {
                            self.inspector = None;
                            self.editing = None;
                            self.status = format!("Saved {}", path.display());
                        }
                        Ok(Update::Selection(original, s)) => {
                            if !Arc::ptr_eq(&original, &self.selected) {
                                self.status =
                                    "Selection changed while loading. Kept the current selection."
                                        .into();
                                continue;
                            }
                            self.change(s);
                            self.status = "Selection updated".into();
                        }
                        Ok(Update::Cleared(count)) => {
                            self.reset_tiles();
                            self.status = format!(
                                "Cleared {count} cached tile{}",
                                if count == 1 { "" } else { "s" }
                            );
                        }
                        Ok(Update::Script(target, content, name)) => {
                            self.editing = None;
                            let run = match target {
                                ScriptTarget::Filter => {
                                    self.filter.query = content;
                                    "Run filter"
                                }
                                ScriptTarget::Change => {
                                    self.tools.fields = content;
                                    "Save edited copy"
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
                                    "Apply overlay"
                                }
                            };
                            self.status = format!("Loaded {name}  ·  Choose {run} to run it");
                        }
                        Ok(Update::Done(msg)) => self.status = msg,
                        Ok(Update::Cancelled) => self.status = "Ready".into(),
                        Err(e) => {
                            self.error = true;
                            self.status = format!("{e:#}");
                        }
                    }
                }
                Message::Markers(epoch, r, result) => {
                    self.scanning.remove(&(epoch, r));
                    if self.epoch == epoch
                        && let Some(image) = self.images.get_mut(&r)
                    {
                        image.markers = Some(result.unwrap_or_else(|e| {
                            self.error = true;
                            self.status = format!("Structures {}, {}   /   {e:#}", r.0, r.1);
                            Default::default()
                        }));
                    }
                }
                Message::Tiles(epoch, group) => {
                    self.batches -= 1;
                    for (r, result) in group {
                        self.pending.remove(&(epoch, r));
                        if self.epoch != epoch {
                            continue;
                        }
                        match result {
                            Ok(image) => {
                                if let Some(old) = self.images.insert(r, image)
                                    && let Some(new) = self.images.get_mut(&r)
                                {
                                    new.markers = old.markers;
                                }
                            }
                            Err(e) => {
                                self.failed.insert(r);
                                self.error = true;
                                self.status = format!("Tile {}, {}   /   {e:#}", r.0, r.1);
                            }
                        }
                    }
                }
            }
        }
        // Drain in-flight renders before deleting persistent tiles so an old
        // render cannot immediately write an invalidated entry back to SQLite.
        if self.pending.is_empty()
            && let CacheClear::Waiting(world, selection) = &self.cache_clear
        {
            let (world, selection) = (world.clone(), selection.clone());
            self.cache_clear = CacheClear::Clearing;
            self.busy = false;
            self.start("Clearing cached tiles…", move || {
                use mca_selector::tiles::{Tiles, cache_path};
                let mut cache = Tiles::open(&world.root, &cache_path()?, Display::default())?;
                Ok(Update::Cleared(cache.clear(&selection)?))
            });
        }
    }

    fn scene(&mut self) -> Scene {
        let tiles = self.preview_tiles();
        Scene {
            mask_cache: self.mask_cache.clone(),
            camera: self.camera,
            tiles,
            points: Vec::new(),
            preview: self.drag,
            paste: self
                .tools
                .offset
                .zip(self.tools.clipboard.as_ref())
                .map(|(p, c)| (c.chunks.clone(), p)),
            grid: self.grid,
            hover: self.hover,
        }
    }

    fn act(&mut self, action: Action, win: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.focus.focus(win, cx);
        if !matches!(action, Action::Languages | Action::SetLanguage(_)) {
            self.languages_open = false;
        }
        if !matches!(
            action,
            Action::History | Action::OpenRecent(_) | Action::ClearHistory
        ) {
            self.history_open = false;
        }
        if let Some(t) = &mut self.timing {
            match action {
                Action::Map(Control::ResetZoom) => t.transition("reset_zoom"),
                Action::Fit => t.transition("fit"),
                Action::Heat(_) => t.transition("overlay"),
                _ => {}
            }
        }
        match action {
            Action::History => self.history_open = !self.history_open,
            Action::OpenRecent(index) => {
                if let Some(entry) = self.recent.get(index).cloned() {
                    self.start("Opening world…", move || {
                        jobs::open_dimension(&entry.path, Some(&entry.dimension))
                    });
                }
            }
            Action::ClearHistory => self.start("Clearing history…", || {
                Ok(Update::History(crate::recent::clear()?))
            }),
            Action::Languages => self.languages_open = !self.languages_open,
            Action::SetLanguage(i) => {
                if !self.busy {
                    self.languages_open = false;
                    ui_language::set(i);
                    let lang = &crate::language::LANGUAGES[i];
                    self.start("Saving language…", move || {
                        preferences::Defaults::save_language(lang.code)?;
                        Ok(Update::Done("Ready".into()))
                    });
                }
            }
            Action::Script(target) => {
                self.start("Loading script…", move || jobs::load_script(target))
            }
            Action::Screenshot => self.screenshot(win),
            Action::Sum => self.sum_selection(),
            Action::CopySum => {
                if let Some((overlay, stats)) = &self.statistics
                    && self.map.current().as_ref() == Some(overlay)
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(stats.sum.to_string()));
                    self.status = "Copied total".into();
                }
            }

            Action::Filter => self.run_filter(false),
            Action::Grow => self.run_filter(true),
            Action::IncludeStructures => self.include_structures(),
            Action::CancelFilter => {
                if let Some(scan) = &self.filtering {
                    scan.cancel();
                }
            }
            Action::Combine(mode) => self.filter.mode = mode,
            Action::Within => self.filter.within = !self.filter.within,
            Action::FilterOptions => self.filter.options = !self.filter.options,
            Action::Job(cmd) => {
                let label = match cmd {
                    Command::Reload => "Reloading world…",
                    Command::Dimension => "Switching dimension…",
                    Command::Demo => "Preparing generated terrain…",
                    Command::Open => "Opening world…",
                    Command::Load(_) => "Loading selection…",
                    Command::Save => "Saving selection…",
                    Command::Image => "Writing image…",
                    Command::Delete => "Creating trimmed copy…",
                    Command::Export => "Copying selected chunks…",
                    Command::Source => "Reading import source…",
                    Command::Paste => "Importing to a new copy…",
                    Command::Swap => "Swapping chunks in a new copy…",
                    Command::Compact => "Repacking the world…",
                    Command::Warm => "Caching terrain…",
                    Command::Change => "Applying changes to a new copy…",
                };
                let (world, selection) = (self.world.clone(), self.selected.clone());
                let display = self.display;
                let tools = self.tools.clone();
                let overlay = self.map.current();
                self.start(label, move || {
                    jobs::run(cmd, world, selection, display, tools, overlay)
                });
            }
            Action::Map(control) => self.control(control),
            Action::Tools => {
                self.map.open = false;
                self.tools_open = !self.tools_open;
                self.tools.offset = None;
                self.grab = None;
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
                    self.start("Reading the Java selection…", crate::clipboard::paste_java);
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
                    self.start("Loading copied chunks…", move || {
                        crate::clipboard::restore(token)
                    });
                } else {
                    self.begin_placement();
                }
            }
            Action::Original => {
                self.tools.offset = Some((0, 0));
                self.tools.vertical = 0;
            }
            Action::CancelPaste => {
                self.tools.offset = None;
                self.grab = None;
                self.status = "Placement cancelled".into();
            }
            Action::LimitPaste => self.tools.limit = !self.tools.limit,
            Action::Overwrite => self.tools.overwrite = !self.tools.overwrite,
            Action::Force => self.tools.force = !self.tools.force,
            Action::Move(dx, dz) => {
                if let Some((x, z)) = &mut self.tools.offset {
                    *x = x.saturating_add(dx);
                    *z = z.saturating_add(dz);
                }
            }
            Action::Edit(field) => self.edit(field),
            Action::Tag(tool) => self.tag_action(tool),
            Action::Vertical(step) => {
                self.tools.vertical = (self.tools.vertical + step).clamp(-255, 255)
            }
            Action::Fit => {
                if let Some(w) = &self.world {
                    self.camera.fit(w);
                    self.hover = None;
                }
            }
            Action::Zoom(f) => {
                self.camera
                    .zoom((self.camera.width / 2., self.camera.height / 2.), f);
                self.hover = None;
            }
            Action::Undo => {
                if let Some(prev) = self.undo.pop_back() {
                    self.redo.push(self.selected.clone());
                    self.apply(prev);
                }
            }
            Action::Redo => {
                if let Some(next) = self.redo.pop() {
                    self.undo.push_back(self.selected.clone());
                    self.apply(next);
                }
            }
            Action::InvertRegions => {
                if let Some(world) = &self.world {
                    let mut sel = Selection::default();
                    for (&r, &present) in &world.regions {
                        let current = self.selected.mask(r);
                        if !current.intersect(present).is_empty() {
                            sel.set_mask(r, present.intersect(current.inverted()));
                        }
                    }
                    self.change(sel);
                }
            }
            Action::Clear => self.change(Selection::default()),
            Action::Invert => {
                let mut sel = (*self.selected).clone();
                sel.inverted = !sel.inverted;
                self.change(sel);
            }
            Action::Grid => self.grid = Grid::both(!self.grid.visible()),
            Action::ChunkGrid => self.grid.chunks = !self.grid.chunks,
            Action::RegionGrid => self.grid.regions = !self.grid.regions,
            Action::ClearCache => {
                if !self.busy
                    && let Some(w) = &self.world
                {
                    let selected = if self.count > 0 {
                        self.selected.clone()
                    } else {
                        Arc::new(Selection {
                            inverted: true,
                            ..Default::default()
                        })
                    };
                    self.cache_clear = CacheClear::Waiting(w.clone(), selected);
                    self.busy = true;
                    self.status = "Waiting for active renders…".into();
                }
            }
            Action::Heat(on) if self.map.active != on => {
                self.map.active = on;
                self.reset_tiles();
            }
            Action::Heat(_) => {}
            Action::View(view) => {
                if self.display.view != view {
                    self.display.view = view;
                    self.reset_tiles();
                }
            }
            Action::Height(step) => {
                self.height = (self.height + step).clamp(-2048, 2047);
                self.display.view = match self.display.view {
                    VerticalView::Layer(_) => VerticalView::Layer(self.height),
                    VerticalView::Caves(_) => VerticalView::Caves(self.height),
                    _ => VerticalView::Below(self.height),
                };
                self.reset_tiles();
            }
            Action::Box => self.pointer = PointerMode::Select,
            Action::Brush => self.pointer = PointerMode::Brush,
            Action::Pan => self.pointer = PointerMode::Pan,
        }
        cx.notify();
    }
    fn down(&mut self, e: &MouseDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(win, cx);
        self.editing = None;
        let p = viewport::local(e.position, self.bounds.get());
        if self.world.is_none() {
            return;
        }
        if self.pointer == PointerMode::Pan || e.button == MouseButton::Middle {
            self.last = Some(p);
        } else {
            let (x, z) = self.camera.at(p);
            let cell = (x.floor() as i32, z.floor() as i32);
            if let Some((dx, dz)) = self.tools.offset {
                if e.button == MouseButton::Left {
                    self.grab = Some((cell.0 - dx, cell.1 - dz));
                }
                return;
            }
            if e.modifiers.shift || self.pointer == PointerMode::Brush {
                if let Some(world) = &self.world {
                    self.stroke = Some(Stroke::new(
                        cell,
                        self.camera.scale < 4.,
                        e.button == MouseButton::Left,
                        world,
                    ));
                }
                self.drag = None;
                cx.notify();
                return;
            }
            self.stroke = None;
            self.drag = Some(Rect {
                start: cell,
                end: cell,
                add: e.button == MouseButton::Left,
                whole: self.camera.scale < 4.,
            });
        }
        cx.notify();
    }
    fn motion(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.world.is_none() {
            return;
        }
        let p = viewport::local(e.position, self.bounds.get());
        let (x, z) = self.camera.at(p);
        let cell = (x.floor() as i32, z.floor() as i32);
        if e.pressed_button.is_none() {
            self.stroke = None;
            self.grab = None;
            self.last = None;
            self.drag = None;
        }
        if let Some((a, b)) = self.last {
            self.camera.x -= (p.0 - a) / self.camera.scale;
            self.camera.z -= (p.1 - b) / self.camera.scale;
            self.last = Some(p);
        } else if let Some((x, z)) = self.grab
            && self.tools.offset.is_some()
        {
            self.tools.offset = Some((cell.0 - x, cell.1 - z));
        } else if let (Some(stroke), Some(world)) = (&mut self.stroke, &self.world) {
            stroke.extend(cell, world);
        } else if let Some(d) = &mut self.drag {
            d.end = cell;
        } else if self.hover == Some(cell) {
            return;
        }
        self.hover = Some(self.camera.chunk_at(p));
        cx.notify();
    }
    fn up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.last = None;
        self.grab = None;
        if let Some(stroke) = self.stroke.take()
            && let Some(sel) = stroke.finish(&self.selected)
        {
            self.change(sel);
        }
        if let Some(rect) = self.drag.take()
            && let Some(w) = &self.world
        {
            let mut sel = (*self.selected).clone();
            rect.apply(&mut sel, w);
            self.change(sel);
        }
        cx.notify();
    }
    fn key(&mut self, e: &KeyDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if self.editing.is_some() {
            self.type_key(k, win, cx);
        } else if self.inspector.is_some() {
            match k.key.as_str() {
                "escape" => self.act(Action::Tag(Tool::Close), win, cx),
                "pageup" => self.act(Action::Tag(Tool::Page(-1)), win, cx),
                "pagedown" => self.act(Action::Tag(Tool::Page(1)), win, cx),
                "z" if k.modifiers.control => self.act(Action::Tag(Tool::Undo), win, cx),
                "s" if k.modifiers.control => self.act(Action::Tag(Tool::Save), win, cx),
                _ => {}
            }
        } else {
            let action = match k.key.as_str() {
                "f5" if self.world.is_some() => Some(Action::Job(Command::Reload)),
                "escape" if self.history_open => Some(Action::History),
                "escape" if self.languages_open => Some(Action::Languages),
                "escape" if self.filtering.is_some() => Some(Action::CancelFilter),
                "escape" => {
                    self.stroke = None;
                    self.drag = None;
                    self.last = None;
                    self.tools.offset.map(|_| Action::CancelPaste)
                }
                "p" if k.modifiers.control => Some(Action::Screenshot),
                "c" if k.modifiers.control => Some(Action::Copy),
                "v" if k.modifiers.control => Some(Action::ClipboardPaste),
                "up" if self.tools.offset.is_some() => Some(Action::Move(0, -1)),
                "down" if self.tools.offset.is_some() => Some(Action::Move(0, 1)),
                "left" if self.tools.offset.is_some() => Some(Action::Move(-1, 0)),
                "right" if self.tools.offset.is_some() => Some(Action::Move(1, 0)),
                "e" if k.modifiers.control => Some(Action::Tag(Tool::Open)),
                "g" if k.modifiers.control && self.world.is_some() => {
                    Some(Action::Map(Control::Focus))
                }
                "e" if self.world.is_some() => Some(Action::Map(Control::Panel)),
                "m" if !k.modifiers.control => Some(Action::Map(Control::Markers)),
                "k" if !k.modifiers.control => Some(Action::Map(Control::Coordinates)),
                "t" if k.modifiers.control => Some(Action::ChunkGrid),
                "r" if k.modifiers.control => Some(Action::RegionGrid),
                "g" => Some(Action::Grid),
                "n" if !k.modifiers.control => Some(Action::Map(Control::Cycle)),
                "0" if k.modifiers.control => Some(Action::Map(Control::ResetZoom)),
                "up" | "w" if !k.modifiers.control => {
                    Some(Action::Map(Control::Move(0, -1, k.modifiers.shift)))
                }
                "down" | "s" if !k.modifiers.control => {
                    Some(Action::Map(Control::Move(0, 1, k.modifiers.shift)))
                }
                "left" | "a" if !k.modifiers.control => {
                    Some(Action::Map(Control::Move(-1, 0, k.modifiers.shift)))
                }
                "right" | "d" if !k.modifiers.control => {
                    Some(Action::Map(Control::Move(1, 0, k.modifiers.shift)))
                }
                "pageup" => Some(Action::Height(1)),
                "pagedown" => Some(Action::Height(-1)),
                "b" if !k.modifiers.control => Some(if self.pointer == PointerMode::Brush {
                    Action::Box
                } else {
                    Action::Brush
                }),
                "h" => Some(Action::Heat(!self.map.active)),
                "f" => Some(Action::Fit),
                "z" if k.modifiers.control && k.modifiers.shift => Some(Action::Redo),
                "y" if k.modifiers.control => Some(Action::Redo),
                "z" if k.modifiers.control => Some(Action::Undo),
                "o" if k.modifiers.control && k.modifiers.shift && !self.recent.is_empty() => {
                    Some(Action::History)
                }
                "o" if k.modifiers.control => Some(Action::Job(Command::Open)),
                "a" if k.modifiers.control => {
                    self.change(Selection {
                        inverted: true,
                        ..Default::default()
                    });
                    None
                }
                "i" if k.modifiers.shift => Some(Action::InvertRegions),
                "i" => Some(Action::Invert),
                "c" => Some(Action::Clear),
                "+" | "=" => Some(Action::Zoom(1.4)),
                "-" => Some(Action::Zoom(1. / 1.4)),
                _ => None,
            };
            if let Some(action) = action {
                self.act(action, win, cx);
            }
        }
        cx.notify();
    }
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
) -> impl IntoElement + use<> {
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
        .child(tr(name))
}
fn formatted(n: u64) -> String {
    let text = n.to_string();
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i > 0 && (text.len() - i).is_multiple_of(3) {
            out.push(
                match crate::language::LANGUAGES[ui_language::current()].code {
                    "de_DE" | "nl_NL" | "it_IT" | "pt_BR" | "tr_TR" | "es_ES" => '.',
                    "en_GB" | "ja_JP" | "ko_KR" | "zh_CN" | "zh_TW" => ',',
                    _ => '\u{202f}',
                },
            );
        }
        out.push(c);
    }
    out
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
        let sz = window.viewport_size();
        self.camera.width = (f32::from(sz.width) - panel_width()).max(1.) as f64;
        self.camera.height = (f32::from(sz.height) - 96.).max(1.) as f64;
        self.poll(cx);
        if let Some(editor) = &self.inspector {
            return self.tag_panel(editor, cx);
        }
        let mut scene = self.scene();
        let legend = self.marker_layer(&mut scene);
        let overview = scene.tiles.len() > MAX_TERRAIN;
        let loaded = self.world.is_some();
        if loaded && let Some(t) = &mut self.timing {
            t.frame(
                window,
                scene.tiles.len(),
                self.ready_tiles,
                self.failed.len(),
                self.pending.len(),
            );
        }
        // Scans update an atomic counter between completion messages.
        // Redraw their status at most ten times per second when otherwise idle.
        if self.filtering.is_some() && !self.progress_timer {
            self.progress_timer = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let _ = this.update(cx, |studio, cx| {
                    studio.progress_timer = false;
                    if studio.filtering.is_some() {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let world_name = self
            .world
            .as_ref()
            .and_then(|w| w.base.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| tr("No world open").into());
        let (regions, total) = self
            .world
            .as_ref()
            .map(|w| (w.regions.len(), w.count))
            .unwrap_or_default();
        let coverage = if total == 0 {
            0.
        } else {
            self.count as f32 / total as f32
        };
        let info = self
            .hover
            .map(|(x, z)| {
                let (r, i) = Region::at(x, z);
                let overlay = self.map.current().filter(|_| {
                    !overview
                        && self
                            .world
                            .as_ref()
                            .and_then(|w| w.regions.get(&r))
                            .is_some_and(|m| m.contains(i))
                });
                let prefix = overlay
                    .and_then(|o| {
                        self.images
                            .get(&r)?
                            .values
                            .as_ref()
                            .map(|v| format!("{}  {}      ", o.metric.name(), v[i]))
                    })
                    .unwrap_or_default();
                let names = if overview {
                    String::new()
                } else {
                    self.hovered_markers(r, i)
                };
                format!(
                    "{names}{prefix}{}  {x}, {z}       {}  {}, {}",
                    tr("Chunk"),
                    tr("Region"),
                    r.0,
                    r.1
                )
            })
            .unwrap_or_else(|| tr("Scroll to zoom   ·   Shift-drag to paint").into());
        let status = if let Some(scan) = &self.filtering {
            if scan.cancelled() {
                "Cancelling…".into()
            } else if scan.completed() == 0 {
                self.status.clone()
            } else if self.summing {
                format!("Summing   ·   {} / {regions} regions", scan.completed())
            } else if scan.completed() == regions {
                "Finishing selection…".into()
            } else {
                format!("Filtering   ·   {} / {regions} regions", scan.completed())
            }
        } else if !overview && !self.pending.is_empty() && !self.error && !self.busy {
            let ready = self.ready_tiles;
            format!(
                "Rendering terrain   ·   {ready} / {} regions",
                scene.tiles.len()
            )
        } else if self.status == "Ready"
            && let Some((overlay, stats)) = &self.statistics
            && self.map.current().as_ref() == Some(overlay)
        {
            format!("{}   ·   {}", tr("Sum selection"), stats.sum)
        } else if overview && !self.busy && !self.error && self.status == "World ready" {
            "Region coverage   /   Zoom in for terrain".into()
        } else {
            self.status.clone()
        };
        let b = self.bounds.clone();
        let mut map = div()
            .id("map-viewport")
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
            .bg(rgb(0x0d141c))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::down))
            .on_mouse_move(cx.listener(Self::motion))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                let p = viewport::local(e.position, this.bounds.get());
                let delta = f32::from(e.delta.pixel_delta(px(24.)).y) as f64;
                this.camera.zoom(p, (delta * 0.006).clamp(-1., 1.).exp());
                this.hover = Some(this.camera.chunk_at(p));
                cx.notify();
            }))
            .child(
                canvas(
                    move |bounds, _, _| b.set(bounds),
                    move |bounds, _, win, _| scene.paint(bounds, win),
                )
                .size_full(),
            );
        if loaded {
            map = map
                .children(self.map.coordinates.render(self.camera))
                .children(legend.labels);
        } else {
            map = map.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_4()
                    .child(mark())
                    .child(
                        div()
                            .text_size(px(30.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("Explore a Minecraft world")),
                    )
                    .child(div().text_color(rgb(MUTED)).child(tr(
                        "Choose a Java Edition save or try the generated island map.",
                    )))
                    .child(
                        row()
                            .child(button(
                                cx,
                                "Choose folder",
                                Action::Job(Command::Open),
                                true,
                            ))
                            .child(button(
                                cx,
                                "Try sample world",
                                Action::Job(Command::Demo),
                                false,
                            )),
                    ),
            );
        }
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
                    self.history_open,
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
                self.languages_open,
            ))
            .child(div().flex_1())
            .when(loaded, |top| {
                top.child(button(
                    cx,
                    "Select",
                    Action::Box,
                    self.pointer == PointerMode::Select,
                ))
                .child(button(
                    cx,
                    "Brush",
                    Action::Brush,
                    self.pointer == PointerMode::Brush,
                ))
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
                        .w(px(46.))
                        .text_center()
                        .child(format!("{:.0}%", self.camera.scale * 100. / 16.)),
                )
                .child(button(cx, "+", Action::Zoom(1.4), false))
                .child(button(cx, "Fit", Action::Fit, false))
            });
        let divider = || div().h(px(1.)).bg(rgb(EDGE)).my_1();
        let side = if self.languages_open {
            self.languages(cx).into_any_element()
        } else if !self.recent.is_empty() && (self.history_open || !loaded) {
            self.history_panel(cx).into_any_element()
        } else if !loaded {
            div().into_any_element()
        } else if self.map.open && loaded {
            self.map_panel(legend.counts, cx).into_any_element()
        } else if self.tools_open && loaded {
            self.tool_panel(cx).into_any_element()
        } else {
            div()
                .id("sidebar")
                .overflow_y_scroll()
                .h_full()
                .w(px(panel_width()))
                .flex_none()
                .bg(rgb(PANEL))
                .border_r_1()
                .border_color(rgb(EDGE))
                .p_4()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(row().child(label("WORLD")).child(div().flex_1()).when(
                    self.world.as_ref().is_some_and(|w| w.dimensions.len() > 1),
                    |d| {
                        d.child(button(
                            cx,
                            "Switch dimension",
                            Action::Job(Command::Dimension),
                            false,
                        ))
                    },
                ))
                .when_some(self.world.as_ref(), |d, w| {
                    d.child(
                        div()
                            .truncate()
                            .text_color(rgb(ACCENT))
                            .text_size(px(12.))
                            .flex_none()
                            .child(w.dimensions[w.dimension].0.clone()),
                    )
                })
                .child(
                    div()
                        .truncate()
                        .text_size(px(19.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex_none()
                        .child(world_name),
                )
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .text_size(px(13.))
                        .child(format!(
                            "{} {}   ·   {} {}",
                            formatted(regions as u64),
                            tr(if regions == 1 { "region" } else { "regions" }),
                            formatted(total),
                            tr(if total == 1 { "chunk" } else { "chunks" })
                        )),
                )
                .child(divider())
                .child(
                    row().child(label("SELECTION")).child(div().flex_1()).child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(ACCENT))
                            .child(format!("{:.1}%", coverage * 100.)),
                    ),
                )
                .child(
                    row()
                        .child(
                            div()
                                .text_size(px(28.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(formatted(self.count)),
                        )
                        .child(div().text_color(rgb(MUTED)).child(tr(if self.count == 1 {
                            "chunk"
                        } else {
                            "chunks"
                        }))),
                )
                .child(
                    div()
                        .w_full()
                        .flex_none()
                        .h(px(5.))
                        .rounded_full()
                        .bg(rgb(EDGE))
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(rgb(ACCENT))
                                .w(relative(coverage)),
                        ),
                )
                .child(
                    row()
                        .gap(px(4.))
                        .flex_wrap()
                        .child(button(cx, "Invert", Action::Invert, false))
                        .child(button(cx, "Clear", Action::Clear, false))
                        .child(button(cx, "Undo", Action::Undo, false))
                        .child(button(cx, "Redo", Action::Redo, false)),
                )
                .child(label("APPLY FILTER OR CSV"))
                .child(
                    row().gap(px(5.)).flex_wrap().children(
                        [
                            ("Replace", Combine::Replace),
                            ("Add", Combine::Add),
                            ("Subtract", Combine::Subtract),
                        ]
                        .map(|(name, mode)| {
                            button(cx, name, Action::Combine(mode), self.filter.mode == mode)
                        }),
                    ),
                )
                .child(
                    row()
                        .child(button(
                            cx,
                            "Load CSV",
                            Action::Job(Command::Load(self.filter.mode)),
                            false,
                        ))
                        .child(button(cx, "Save CSV", Action::Job(Command::Save), false)),
                )
                .child(divider())
                .child(self.filter_controls(cx))
                .child(divider())
                .child(label("MAP LAYER"))
                .child(
                    row()
                        .child(button(cx, "Terrain", Action::Heat(false), !self.map.active))
                        .child(button(
                            cx,
                            if self.map.overlay.metric
                                == mca_selector::overlay::Metric::InhabitedTime
                            {
                                "Activity"
                            } else {
                                self.map.overlay.metric.name()
                            },
                            Action::Heat(true),
                            self.map.active,
                        )),
                )
                .child(
                    row()
                        .child(button(
                            cx,
                            "Top",
                            Action::View(VerticalView::Surface),
                            matches!(self.display.view, VerticalView::Surface),
                        ))
                        .child(button(
                            cx,
                            "Layer",
                            Action::View(VerticalView::Layer(self.height)),
                            matches!(self.display.view, VerticalView::Layer(_)),
                        ))
                        .child(button(
                            cx,
                            "Caves",
                            Action::View(VerticalView::Caves(self.height)),
                            matches!(self.display.view, VerticalView::Caves(_)),
                        )),
                )
                .child(
                    row()
                        .child(button(cx, "−16", Action::Height(-16), false))
                        .child(button(cx, "−1", Action::Height(-1), false))
                        .child(
                            div()
                                .flex_1()
                                .text_center()
                                .child(format!("Y {}", self.height)),
                        )
                        .child(button(cx, "+1", Action::Height(1), false))
                        .child(button(cx, "+16", Action::Height(16), false)),
                )
                .when(self.map.active, |d| {
                    d.child(
                        row()
                            .text_size(px(12.))
                            .child(
                                div()
                                    .text_color(rgb(0x84bcff))
                                    .child(self.map.overlay.low.to_string()),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_color(rgb(0xffbe65))
                                    .child(self.map.overlay.high.to_string()),
                            ),
                    )
                })
                .child(div().flex_1())
                .child(
                    row()
                        .child(button(
                            cx,
                            "Export chunks",
                            Action::Job(Command::Export),
                            false,
                        ))
                        .child(button(cx, "Save PNG", Action::Job(Command::Image), false)),
                )
                .child(button(
                    cx,
                    "Save copy without selection",
                    Action::Job(Command::Delete),
                    false,
                ))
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
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .when(self.error, |d| d.text_color(rgb(0xffaaaa)))
                    .child(tr(&status).to_owned()),
            )
            .when(self.filtering.is_some(), |bar| {
                bar.child(button(cx, "Cancel  ·  Esc", Action::CancelFilter, false))
            })
            .when(loaded, |d| {
                d.child(div().child(info))
                    .child(div().ml_4().text_color(rgb(ACCENT)).child(tr(
                        if self.camera.scale < 4. {
                            "Region mode"
                        } else {
                            "Chunk mode"
                        },
                    )))
            });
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
            .on_mouse_up(MouseButton::Left, cx.listener(Self::up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::up))
            .child(top)
            .child(row().flex_1().gap_0().min_h_0().child(side).child(map))
            .child(bottom)
            .into_any_element()
    }
}
