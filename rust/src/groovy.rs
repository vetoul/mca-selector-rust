//! Optional, explicitly trusted Groovy runtime for existing standalone scripts.
//! One child owns the script binding for an operation. It receives the
//! input directories, coordinates and framed NBT, never an output path.
use crate::{
    nbt_wire::{self, ScriptRecord},
    overlay::Scope,
    region::LIMIT,
    selection::{Mask, Region, Selection},
    tiles::{Display, VerticalView},
    world::{Layers, World},
};
use anyhow::{Context, Result, ensure};
use fastnbt::Value;
use std::{
    env,
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex, Weak},
};

const ACK: u32 = 0x4D434131;
// Only the per-layer response in a trusted apply callback can remove data.
// Zero still means absent input and -1 is the worker's error marker.
const REMOVE_RECORD: u32 = (-2i32) as u32;
const GATE: u8 = 1;
const CHUNK: u8 = 2;
const END: u8 = 3;
const SCAN: u8 = 4;
const APPLY_VACANT: u8 = 5;
const SCAN_BATCH: usize = 64;

/// Configuration visible to a trusted script at startup. Render cache keys
/// use Display alone, independently of these desktop-only preferences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptView {
    pub terrain: Display,
    pub desktop: Option<DesktopSettings>,
}

impl From<Display> for ScriptView {
    fn from(terrain: Display) -> Self {
        Self {
            terrain,
            desktop: None,
        }
    }
}

/// The CLI transmits only explicit job options. The desktop transmits the
/// approved view, which already includes the active thread limits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ScriptConfig {
    #[default]
    Defaults,
    Command {
        process: Option<usize>,
        write: Option<usize>,
        debug: bool,
        terrain: Option<Display>,
    },
    View(ScriptView),
}

impl From<Display> for ScriptConfig {
    fn from(display: Display) -> Self {
        Self::View(display.into())
    }
}

/// A snapshot of the active editor's file association. Never reopen the
/// file to run a script. The text in the approved request is authoritative.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptFile {
    pub path: Arc<Path>,
    pub saved: bool,
}

/// Inert editor text shared by explicit choice in the desktop trust prompt.
/// The file association is metadata only, including for a saved script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptDraft {
    pub file: Option<ScriptFile>,
    pub text: String,
}

/// Only the other editors belong here. The active script is sent separately.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenScripts {
    pub filter: Option<ScriptDraft>,
    pub change: Option<ScriptDraft>,
    pub overlay: Option<ScriptDraft>,
}

/// Paths approved for a single desktop operation. A snapshot keeps the
/// SQLite order keys so that Java's RecentFiles.lastEntry() is the newest.
/// The revision belongs to the editor and never crosses the process boundary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptHistory {
    pub revision: u64,
    pub filter: Vec<(i64, PathBuf)>,
    pub change: Vec<(i64, PathBuf)>,
    pub overlay: Vec<(i64, PathBuf)>,
}

/// Java stores the parent of the terrain directory and all dimension
/// folders known at open time. No history lookup should walk a saved world.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RecentWorld {
    pub folder: PathBuf,
    pub dimensions: Vec<PathBuf>,
}

impl RecentWorld {
    pub fn capture(world: &World) -> Self {
        Self {
            folder: world
                .layers
                .region
                .parent()
                .unwrap_or(&world.root)
                .to_owned(),
            dimensions: dimension_directories(&world.dimensions)
                .map(Path::to_owned)
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorldHistory {
    pub revision: u64,
    pub entries: Vec<(i64, RecentWorld)>,
}

/// The view settings Java persists in WorldConfig, separate from its paths
/// and transient cache. Active and saved views use the same field layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldStyle {
    pub smooth: bool,
    pub smooth_overlays: bool,
    pub show_missing: bool,
    pub icon_size: u8,
    pub icon_border: u8,
    pub header_level: u8,
    pub background: &'static str,
    pub detail_rgba: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldDefaults {
    pub terrain: Display,
    pub style: WorldStyle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopSettings {
    pub script_file: Option<ScriptFile>,
    pub shared: Option<Arc<OpenScripts>>,
    pub history: Option<Arc<ScriptHistory>>,
    pub worlds: Option<Arc<WorldHistory>>,
    pub presets: crate::overlay::Presets,
    pub debug: bool,
    pub style: WorldStyle,
    pub defaults: Option<Arc<WorldDefaults>>,
    pub chunk_grid: bool,
    pub region_grid: bool,
    pub show_coordinates: bool,
    /// Java style name, preserved even when the shortcut hides labels.
    pub coordinates: Option<&'static str>,
    pub hidden_groups: crate::structures::HiddenGroups,
    pub locale: &'static str,
    /// Explicit desktop picker override. None keeps the JAR's platform default.
    pub saves_folder: Option<Arc<Path>>,
    pub process_threads: u32,
    pub write_threads: u32,
    pub max_loaded_files: u32,
    /// RGBA, in the order chunks, regions, paste.
    pub colors: [u32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Callback {
    Filter,
    Change,
    Overlay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Compilation {
    Default,
    Quick,
    SparseEdit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hook {
    callback: Callback,
    config: ScriptConfig,
    compilation: Compilation,
}

impl Hook {
    const QUICK_REGIONS: usize = 16;
    const QUICK_SLOTS: u32 = Self::QUICK_REGIONS as u32 * 1024;

    fn job(
        callback: Callback,
        regions: usize,
        limit: Option<&Selection>,
        config: ScriptConfig,
    ) -> Self {
        // Up to 16,384 chunk callbacks, even if they span many regions.
        // Inverted selections can visit regions absent from the exception map.
        // Stop counting as soon as the budget is exceeded on a large world.
        let fast_start = regions <= Self::QUICK_REGIONS
            || limit.is_some_and(|selection| {
                !selection.inverted
                    && selection.regions.len() <= Self::QUICK_SLOTS as usize
                    && selection
                        .regions
                        .values()
                        .try_fold(Self::QUICK_SLOTS, |left, mask| left.checked_sub(mask.len()))
                        .is_some()
            });
        Self {
            callback,
            config,
            compilation: if fast_start {
                Compilation::Quick
            } else {
                Compilation::Default
            },
        }
    }

    fn filter(regions: usize, limit: Option<&Selection>, config: ScriptConfig) -> Self {
        Self::job(Callback::Filter, regions, limit, config)
    }

    pub(crate) fn change(
        regions: usize,
        record_limit: u64,
        selection: &Selection,
        config: ScriptConfig,
    ) -> Self {
        let mut hook = Self::job(Callback::Change, regions, Some(selection), config);
        // Even a mostly empty map calls apply at vacant positions. Keep
        // tiered optimization for that hot loop, but limit compiler work
        // when at most 1,048,576 callbacks handle very few real records.
        if hook.compilation == Compilation::Default
            && regions <= 1024
            && record_limit <= u64::from(Self::QUICK_SLOTS)
        {
            hook.compilation = Compilation::SparseEdit;
        }
        hook
    }

    pub(crate) fn overlay_job(regions: usize, selection: &Selection, config: ScriptConfig) -> Self {
        Self::job(Callback::Overlay, regions, Some(selection), config)
    }

    pub(crate) fn live_overlay(config: ScriptConfig) -> Self {
        Self {
            callback: Callback::Overlay,
            config,
            compilation: Compilation::Default,
        }
    }

    fn name(&self) -> &'static str {
        match self.callback {
            Callback::Filter => "filter",
            Callback::Change => "apply",
            Callback::Overlay => "get",
        }
    }

    fn configure(&self, cmd: &mut Command, custom_options: bool) {
        if custom_options {
            return;
        }
        // HotSpot can otherwise commit the full 512 MiB heap at launch on
        // large machines. Leave room to grow for retained state and large NBT.
        cmd.arg("-Xms64m");
        let option = match self.compilation {
            Compilation::Default => return,
            Compilation::Quick => "-XX:TieredStopAtLevel=1",
            Compilation::SparseEdit => "-XX:CICompilerCount=2",
        };
        cmd.args(["-XX:+IgnoreUnrecognizedVMOptions", option]);
    }
}

/// A private profile or a JavaFX module path doesn't change heap or compiler settings.
/// Recognize only simple assignments. Leave ambiguous quoting, argument
/// files and all other VM settings to the launcher. Never rewrite the input.
fn startup_compatible(options: &std::ffi::OsStr) -> bool {
    let Some(mut rest) = options.to_str() else {
        return false;
    };
    rest = rest.trim_ascii_start();
    while !rest.is_empty() {
        let Some((key, value)) = rest.split_once('=') else {
            return false;
        };
        if !matches!(
            key,
            "-Duser.home"
                | "-Duser.language"
                | "-Duser.country"
                | "-Duser.timezone"
                | "-Djava.io.tmpdir"
                | "-Dfile.encoding"
                | "-DlogDir"
                | "--module-path"
                | "--add-modules"
        ) {
            return false;
        }
        let tail = if let Some(quoted) = value.strip_prefix('"') {
            let Some((path, tail)) = quoted.split_once('"') else {
                return false;
            };
            if path.ends_with('\\') || !tail.is_empty() && !tail.starts_with(char::is_whitespace) {
                return false;
            }
            tail
        } else {
            let (word, tail) =
                value.split_at(value.find(char::is_whitespace).unwrap_or(value.len()));
            if word.contains(['"', '\'']) {
                return false;
            }
            tail
        };
        rest = tail.trim_ascii_start();
    }
    true
}

fn java() -> Result<PathBuf> {
    let name = if cfg!(windows) { "java.exe" } else { "java" };
    let home = env::var_os("JAVA_HOME").map(|home| PathBuf::from(home).join("bin"));
    let path = env::var_os("PATH").unwrap_or_default();
    home.into_iter()
        .chain(env::split_paths(&path))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|exe| exe.is_file())
        .context("Trusted Groovy needs Java in JAVA_HOME or PATH")
}

#[cfg(windows)]
#[path = "groovy_job.rs"]
mod job;

#[derive(Debug)]
struct Runtime {
    child: Mutex<Child>,
    #[cfg(windows)]
    job: job::Job,
}

impl Runtime {
    fn stop(&self) {
        #[cfg(windows)]
        self.job.stop();
        #[cfg(not(windows))]
        let _ = self.child.lock().unwrap_or_else(|e| e.into_inner()).kill();
    }
}

// A script may block inside its initializer, a hook, an individual chunk
// or JVM shutdown. Keep the process handle independent of the I/O lock so
// cancellation can close the pipes without waiting for a reply.
#[derive(Default)]
pub(crate) struct Interrupt(Mutex<InterruptState>);

#[derive(Default)]
enum InterruptState {
    #[default]
    Waiting,
    Running(Weak<Runtime>),
    Cancelled,
}

impl Interrupt {
    fn attach(&self, child: &Arc<Runtime>) -> Result<()> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(
            matches!(*state, InterruptState::Waiting),
            "Groovy job cancelled or already started"
        );
        *state = InterruptState::Running(Arc::downgrade(child));
        Ok(())
    }

    pub(crate) fn cancel(&self) {
        let state = std::mem::replace(
            &mut *self.0.lock().unwrap_or_else(|e| e.into_inner()),
            InterruptState::Cancelled,
        );
        if let InterruptState::Running(child) = state
            && let Some(child) = child.upgrade()
        {
            child.stop();
        }
    }
}

// Both launch modes run the same adapter. A normal build lets Groovy
// compile it in the JVM. Release builders can embed the Java 21 classes.
#[path = "bridge_files.rs"]
mod files;
use files::CLASS_FILES;
type Classes = [&'static [u8]; CLASS_FILES.len()];
#[cfg(precompiled_groovy)]
const BRIDGE: Option<Classes> = Some([
    include_bytes!(concat!(env!("OUT_DIR"), "/McaSelectorBridge.class")),
    include_bytes!(concat!(env!("OUT_DIR"), "/McaSelectorColors.class")),
    include_bytes!(concat!(env!("OUT_DIR"), "/McaSelectorPath.class")),
    include_bytes!(concat!(env!("OUT_DIR"), "/McaSelectorScriptLoader.class")),
    include_bytes!(concat!(env!("OUT_DIR"), "/McaSelectorWebColor.class")),
]);
#[cfg(not(precompiled_groovy))]
const BRIDGE: Option<Classes> = None;

fn adapter(cmd: &mut Command, jar: &Path, compiled: Option<Classes>) -> Option<tempfile::TempDir> {
    // The JVM loads classes by name. Use a fresh directory per operation
    // and keep it alive until the worker exits. Never stage user code or
    // world data here. A full or unsuitable temp volume can use source mode.
    if let Some(classes) = compiled
        && let Ok(dir) = tempfile::Builder::new().prefix("mca-bridge-").tempdir()
        && dir.path().is_absolute()
        && env::split_paths(dir.path()).eq([dir.path()])
        && let Ok(paths) = env::join_paths([dir.path(), jar])
        && CLASS_FILES
            .into_iter()
            .zip(classes)
            .all(|(name, bytes)| std::fs::write(dir.path().join(name), bytes).is_ok())
    {
        cmd.arg(paths).arg("McaSelectorBridge");
        return Some(dir);
    }
    cmd.arg(jar).args([
        "groovy.ui.GroovyMain",
        "-e",
        include_str!("bridge_loader.groovy"),
    ]);
    None
}

#[derive(Debug)]
struct Worker {
    adapter: Option<tempfile::TempDir>,
    process: Arc<Runtime>,
    has_gate: bool,
    tx: BufWriter<ChildStdin>,
    rx: BufReader<ChildStdout>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Covers errors, early cancellation and overlays (no after hook).
        self.process.stop();
        let mut process = self.process.child.lock().unwrap_or_else(|e| e.into_inner());
        let _ = process.kill();
        let _ = process.wait();
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Header {
    pub timestamp: u32,
    pub codec: u8,
}

/// Validate the frame before allocating a payload or changing the output mask.
/// Only the explicit marker on an existing record can request removal.
#[derive(Debug, PartialEq, Eq)]
enum RecordFrame {
    Absent,
    Remove,
    Payload(usize),
}

fn record_frame(size: u32, present: bool) -> Result<RecordFrame> {
    match (present, size) {
        (false, 0) => Ok(RecordFrame::Absent),
        (false, _) => anyhow::bail!("Groovy returned data for a missing record"),
        (true, REMOVE_RECORD) => Ok(RecordFrame::Remove),
        (true, 0) => anyhow::bail!("Groovy omitted an existing record"),
        (true, n) if n as usize <= LIMIT => Ok(RecordFrame::Payload(n as usize)),
        _ => anyhow::bail!("Script output exceeds 32 MiB"),
    }
}

pub(crate) enum RecordChange {
    Keep,
    Replace(Vec<u8>),
    Remove,
}

impl From<Option<Vec<u8>>> for RecordChange {
    fn from(value: Option<Vec<u8>>) -> Self {
        value.map_or(Self::Keep, Self::Replace)
    }
}

// Java 2.9 interns float and double zeros, so a negative zero comes back
// positive even when the script changes an unrelated tag. Keep the source
// sign for zero at the same path. Visit *all* matching children even when a
// sibling was added or changed. A no-op keeps the original compressed bytes.
fn reconcile(old: &Value, new: &mut Value, restored: &mut bool) -> bool {
    match (old, new) {
        (Value::Float(a), Value::Float(b)) => {
            if a.to_bits() == (-0.0f32).to_bits() && b.to_bits() == 0 {
                *b = *a;
                *restored = true;
            }
            a.to_bits() != b.to_bits()
        }
        (Value::Double(a), Value::Double(b)) => {
            if a.to_bits() == (-0.0f64).to_bits() && b.to_bits() == 0 {
                *b = *a;
                *restored = true;
            }
            a.to_bits() != b.to_bits()
        }
        (Value::List(a), Value::List(b)) => {
            let mut changed = a.len() != b.len();
            for (left, right) in a.iter().zip(b) {
                changed |= reconcile(left, right, restored);
            }
            changed
        }
        (Value::Compound(a), Value::Compound(b)) => {
            let mut changed = a.len() != b.len();
            for (key, right) in b {
                changed |= a
                    .get(key)
                    .is_none_or(|left| reconcile(left, right, restored));
            }
            changed
        }
        (a, b) => a != b,
    }
}

fn check_coordinates(layer: &str, old: &Value, new: &Value) -> Result<()> {
    use crate::query::get;
    let unchanged = match layer {
        "region" => ["xPos", "zPos"].into_iter().all(|key| {
            get(old, key) == get(new, key)
                && get(old, "Level").and_then(|v| get(v, key))
                    == get(new, "Level").and_then(|v| get(v, key))
        }),
        "entities" => get(old, "Position") == get(new, "Position"),
        _ => true,
    };
    ensure!(unchanged, "Use import or swap to relocate chunks");
    Ok(())
}

// Java's script initializers can read ConfigProvider.WORLD before get()
// is called. Send the view once, as data, before the script itself.
fn write_config<'a>(
    tx: &mut impl Write,
    config: &'a ScriptConfig,
) -> Result<Option<&'a DesktopSettings>> {
    match config {
        ScriptConfig::Defaults => {
            tx.write_all(&[0])?;
            Ok(None)
        }
        ScriptConfig::View(view) => {
            write_view(tx, view)?;
            Ok(view.desktop.as_ref())
        }
        ScriptConfig::Command {
            process,
            write,
            debug,
            terrain,
        } => {
            // Valid thread counts are 1..=128. Zero keeps the JAR default.
            let threads = |value: Option<usize>| -> Result<u8> {
                ensure!(
                    value.is_none_or(|n| (1..=128).contains(&n)),
                    "Invalid Groovy thread count"
                );
                Ok(value.unwrap_or(0) as u8)
            };
            tx.write_all(&[3, threads(*process)?, threads(*write)?, u8::from(*debug)])?;
            if let Some(display) = terrain {
                write_view(tx, &(*display).into())?;
            } else {
                tx.write_all(&[0])?;
            }
            Ok(None)
        }
    }
}

fn write_terrain(tx: &mut impl Write, display: Display) -> std::io::Result<()> {
    let (height, caves, layer) = match display.view {
        VerticalView::Surface => (319, false, false),
        VerticalView::Below(y) => (y, false, false),
        VerticalView::Caves(y) => (y, true, false),
        VerticalView::Layer(y) => (y, false, true),
    };
    tx.write_all(&height.to_be_bytes())?;
    tx.write_all(
        &[
            caves,
            layer,
            display.shading,
            display.water,
            display.altitude,
        ]
        .map(u8::from),
    )
}

fn write_style(tx: &mut impl Write, style: &WorldStyle) -> std::io::Result<()> {
    tx.write_all(&[
        u8::from(style.smooth),
        u8::from(style.smooth_overlays),
        u8::from(style.show_missing),
        style.icon_size,
        style.icon_border,
        style.header_level,
    ])?;
    tx.write_all(&(style.background.len() as u32).to_be_bytes())?;
    tx.write_all(style.background.as_bytes())?;
    tx.write_all(&style.detail_rgba.to_be_bytes())
}

fn write_view(tx: &mut impl Write, view: &ScriptView) -> std::io::Result<()> {
    tx.write_all(&[if view.desktop.is_some() { 2 } else { 1 }])?;
    write_terrain(tx, view.terrain)?;
    if let Some(map) = &view.desktop {
        write_style(tx, &map.style)?;
        tx.write_all(&[u8::from(map.defaults.is_some())])?;
        if let Some(saved) = &map.defaults {
            write_terrain(tx, saved.terrain)?;
            write_style(tx, &saved.style)?;
        }
        tx.write_all(&[
            u8::from(map.chunk_grid),
            u8::from(map.region_grid),
            u8::from(map.show_coordinates),
        ])?;
        for name in [map.locale, map.coordinates.unwrap_or_default()] {
            tx.write_all(&(name.len() as u32).to_be_bytes())?;
            tx.write_all(name.as_bytes())?;
        }
        tx.write_all(&map.process_threads.to_be_bytes())?;
        tx.write_all(&map.write_threads.to_be_bytes())?;
        tx.write_all(&map.max_loaded_files.to_be_bytes())?;
        tx.write_all(&[u8::from(map.debug)])?;
        for color in map.colors {
            tx.write_all(&color.to_be_bytes())?;
        }
        let groups = map.hidden_groups.entries();
        tx.write_all(&(groups.len() as u32).to_be_bytes())?;
        for (id, _, enabled) in groups {
            tx.write_all(&(id.len() as u32).to_be_bytes())?;
            tx.write_all(id.as_bytes())?;
            tx.write_all(&[u8::from(enabled)])?;
        }
    }
    Ok(())
}

// Java 2.9 lists the modern vanilla folders, datapacks, then legacy folders.
// Keep the editor's stable order within each group, without walking the disk.
fn dimension_directories(dimensions: &[(String, PathBuf)]) -> impl ExactSizeIterator<Item = &Path> {
    let mut entries: Vec<_> = dimensions.iter().collect();
    entries.sort_by_key(|(id, path)| match crate::world::dimension_id(id) {
        "minecraft:overworld" if path.ends_with("dimensions/minecraft/overworld") => 0,
        "minecraft:the_nether" if path.ends_with("dimensions/minecraft/the_nether") => 1,
        "minecraft:the_end" if path.ends_with("dimensions/minecraft/the_end") => 2,
        "minecraft:overworld" => 4,
        "minecraft:the_nether" => 5,
        "minecraft:the_end" => 6,
        _ if crate::world::legacy_number(id).is_some() => 7,
        _ => 3,
    });
    entries.into_iter().map(|(_, path)| path.as_path())
}

// Java 21 keeps the verbatim prefix on canonical Windows paths. File.equals
// then disagrees with ordinary paths from the file picker. Simplify only
// unambiguous drive paths, without opening a draft or probing a saved folder.
fn script_path(path: &Path) -> Result<&str> {
    #[cfg(windows)]
    let path = dunce::simplified(path);
    path.to_str().context("Groovy requires Unicode paths")
}

impl Worker {
    fn start(
        jar: &Path,
        source: &str,
        hook: Hook,
        layers: &Layers,
        dimensions: &[(String, PathBuf)],
        interrupt: Option<&Interrupt>,
    ) -> Result<Self> {
        let path = std::path::absolute(jar)?;
        ensure!(
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("jar")),
            "Expected a trusted MCA Selector jar"
        );
        ensure!(
            env::split_paths(&path).eq([path.clone()]),
            "Expected a single jar path"
        );
        ensure!(
            !source.trim().is_empty() && source.len() <= 65536,
            "Expected a script up to 64 KiB"
        );
        ensure!(layers.region.is_dir(), "Missing Groovy terrain directory");
        let mut cmd = Command::new(java()?);
        let custom_options = ["JAVA_TOOL_OPTIONS", "JDK_JAVA_OPTIONS", "_JAVA_OPTIONS"]
            .iter()
            .filter_map(env::var_os)
            .any(|options| !startup_compatible(&options));
        hook.configure(&mut cmd, custom_options);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        #[cfg(windows)]
        let job = job::Job::new().context("Create Java process job")?;
        cmd.args(["-Xmx512m", "-Djava.awt.headless=true", "-cp"]);
        let classes = adapter(&mut cmd, &path, BRIDGE);
        let mut process = cmd
            .arg(hook.name())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .context("Start trusted Groovy runtime")?;
        #[cfg(windows)]
        if let Err(error) = job.assign(&process) {
            let _ = process.kill();
            let _ = process.wait();
            return Err(error.context("Assign Java process to script job"));
        }
        let mut worker = Self {
            adapter: classes,
            has_gate: false,
            tx: BufWriter::new(process.stdin.take().expect("piped stdin")),
            rx: BufReader::new(process.stdout.take().expect("piped stdout")),
            process: Arc::new(Runtime {
                child: Mutex::new(process),
                #[cfg(windows)]
                job,
            }),
        };
        if let Some(interrupt) = interrupt {
            interrupt.attach(&worker.process)?;
        }
        // Windows limits the entire command line to 32,767 UTF-16 units.
        // A source launch only needs the small loader there. Send the fixed
        // adapter now, keeping all user data behind the process handshake.
        if worker.adapter.is_none() {
            worker.text(files::SOURCE)?;
            worker.tx.flush()?;
        }
        let pid = worker.word().context("Start Groovy bridge")?;
        #[cfg(windows)]
        worker.process.job.verify(pid)?;
        #[cfg(not(windows))]
        let _ = pid;
        // Indexing resolves layer overrides and dimension paths. Send those
        // inputs as data, never as Groovy source or JVM arguments.
        worker.path(&layers.region)?;
        for dir in [&layers.poi, &layers.entities] {
            if dir.try_exists()? && dir.is_dir() {
                worker.path(dir)?;
            } else {
                worker.text("")?;
            }
        }
        if let Some(settings) = write_config(&mut worker.tx, &hook.config)? {
            worker.presets(&settings.presets)?;
            worker.directories(dimension_directories(dimensions))?;
            if let Some(folder) = settings.saves_folder.as_deref() {
                worker.path(folder)?;
            } else {
                worker.text("")?;
            }
            worker.script_file(settings.script_file.as_ref())?;
            worker.drafts(settings.shared.as_deref(), hook.name())?;
            worker.script_history(settings.history.as_deref())?;
            worker.world_history(settings.worlds.as_deref())?;
        }
        worker.text(source)?;
        worker.ack().context("Groovy startup or before() failed")?;
        // before() may install matchesRegion dynamically. If it is absent
        // we can skip a synchronous exchange on every region.
        worker.has_gate = worker.region_flag()?;
        Ok(worker)
    }

    // Only persisted, validated numeric overlays reach this path. Never send
    // the editor's parked script. The CLI leaves ConfigProvider.OVERLAY alone.
    fn presets(&mut self, presets: &crate::overlay::Presets) -> Result<()> {
        self.tx.write_all(&[u8::try_from(presets.len())?])?;
        for preset in presets.iter() {
            self.text(preset.metric.name())?;
            self.tx.write_all(&[u8::from(preset.enabled)])?;
            self.tx.write_all(&preset.low.to_be_bytes())?;
            self.tx.write_all(&preset.high.to_be_bytes())?;
            let (low, high) = preset.hues().unwrap_or((2. / 3., 0.));
            self.tx.write_all(&low.to_be_bytes())?;
            self.tx.write_all(&high.to_be_bytes())?;
            self.text(&preset.data)?;
            if preset.metric == crate::overlay::Metric::Blocks {
                // Java's block registry silently drops unknown modded names.
                let ids = preset
                    .data
                    .split(',')
                    .map(crate::blocks::id)
                    .collect::<Result<Vec<_>>>()?;
                self.text(&ids.join(","))?;
            } else if preset.metric == crate::overlay::Metric::Path {
                let path = crate::overlay_data::NbtPath::parse(&preset.data)?;
                self.text(&serde_json::to_string(&path)?)?;
            }
        }
        Ok(())
    }

    fn script_file(&mut self, file: Option<&ScriptFile>) -> Result<()> {
        if let Some(file) = file {
            self.path(&file.path)?;
        } else {
            self.text("")?;
        }
        self.tx
            .write_all(&[u8::from(file.is_some_and(|f| f.saved))])?;
        Ok(())
    }

    fn directories<'a>(&mut self, paths: impl ExactSizeIterator<Item = &'a Path>) -> Result<()> {
        let count = i32::try_from(paths.len()).context("Too many Groovy dimensions")?;
        self.tx.write_all(&count.to_be_bytes())?;
        for path in paths {
            self.path(path)?;
        }
        Ok(())
    }

    fn world_history(&mut self, history: Option<&WorldHistory>) -> Result<()> {
        let worlds = history.map_or(&[][..], |snapshot| snapshot.entries.as_slice());
        self.tx.write_all(&[u8::try_from(worlds.len())?])?;
        for (key, world) in worlds {
            self.tx.write_all(&key.to_be_bytes())?;
            self.path(&world.folder)?;
            self.directories(world.dimensions.iter().map(PathBuf::as_path))?;
        }
        Ok(())
    }

    fn script_history(&mut self, history: Option<&ScriptHistory>) -> Result<()> {
        let Some(history) = history else {
            self.tx.write_all(&[0; 3])?;
            return Ok(());
        };
        for files in [&history.filter, &history.change, &history.overlay] {
            self.tx.write_all(&[u8::try_from(files.len())?])?;
            for (key, path) in files {
                self.tx.write_all(&key.to_be_bytes())?;
                self.path(path)?;
            }
        }
        Ok(())
    }

    fn drafts(&mut self, shared: Option<&OpenScripts>, active: &str) -> Result<()> {
        // Match the fixed filter/change/overlay order in readDrafts. No path
        // or source bytes are sent for the ordinary, single-editor approval.
        let Some(shared) = shared else {
            self.tx.write_all(&[0])?;
            return Ok(());
        };
        let entries = [
            ("filter", &shared.filter),
            ("apply", &shared.change),
            ("get", &shared.overlay),
        ];
        let mut mask = 0_u8;
        for (index, (name, draft)) in entries.iter().enumerate() {
            if let Some(draft) = draft {
                ensure!(*name != active, "Duplicate active Groovy editor");
                ensure!(
                    !draft.text.trim().is_empty() && draft.text.len() <= 65536,
                    "Expected a script up to 64 KiB"
                );
                mask |= 1 << index;
            }
        }
        self.tx.write_all(&[mask])?;
        for (_, draft) in entries {
            if let Some(draft) = draft {
                self.script_file(draft.file.as_ref())?;
                self.text(&draft.text)?;
            }
        }
        Ok(())
    }

    fn path(&mut self, path: &Path) -> Result<()> {
        self.text(script_path(path)?)
    }

    fn text(&mut self, value: &str) -> Result<()> {
        let length = i32::try_from(value.len()).context("Groovy input too large")?;
        self.tx.write_all(&length.to_be_bytes())?;
        self.tx.write_all(value.as_bytes())?;
        Ok(())
    }

    fn word(&mut self) -> Result<u32> {
        let mut bytes = [0; 4];
        self.rx
            .read_exact(&mut bytes)
            .context("Groovy returned an incomplete response")?;
        Ok(u32::from_be_bytes(bytes))
    }

    // Only response headers reserve the error marker. Negative overlay
    // values (including -1) and all 32 timestamp bits remain valid data.
    fn header(&mut self) -> Result<u32> {
        let value = self.word()?;
        if value != u32::MAX {
            return Ok(value);
        }
        let size = self.word()? as usize;
        ensure!(size <= 4096, "Invalid Groovy error length");
        let mut bytes = vec![0; size];
        self.rx.read_exact(&mut bytes)?;
        let detail = String::from_utf8_lossy(&bytes).replace(char::is_control, " ");
        anyhow::bail!("Groovy error: {detail}")
    }

    fn ack(&mut self) -> Result<()> {
        self.tx.flush()?;
        ensure!(self.header()? == ACK, "Invalid Groovy acknowledgement");
        Ok(())
    }

    fn begin(&mut self, op: u8, (x, z): (i32, i32)) -> Result<()> {
        self.tx.write_all(&[op])?;
        self.tx.write_all(&x.to_be_bytes())?;
        self.tx.write_all(&z.to_be_bytes())?;
        Ok(())
    }

    fn region_flag(&mut self) -> Result<bool> {
        match self.header()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => anyhow::bail!("Invalid Groovy region response"),
        }
    }

    fn gate(&mut self, Region(x, z): Region) -> Result<bool> {
        if !self.has_gate {
            return Ok(true);
        }
        self.begin(GATE, (x, z))?;
        self.tx.flush()?;
        self.region_flag()
    }

    fn send(&mut self, header: Header, bytes: &[u8]) -> Result<()> {
        ensure!(bytes.len() <= LIMIT, "Script input exceeds 32 MiB");
        self.tx.write_all(&(bytes.len() as u32).to_be_bytes())?;
        if !bytes.is_empty() {
            self.tx.write_all(&header.timestamp.to_be_bytes())?;
            self.tx.write_all(&[header.codec])?;
            self.tx.write_all(bytes)?;
        }
        Ok(())
    }

    fn change(
        &mut self,
        inputs: [Option<&[u8]>; 3],
        pos: (i32, i32),
        headers: &mut [Header; 3],
        selected: bool,
    ) -> Result<[RecordChange; 3]> {
        let mut records = [None, None, None];
        for (record, bytes) in records.iter_mut().zip(inputs) {
            *record = bytes.map(ScriptRecord::read).transpose()?;
        }
        self.begin(CHUNK, pos)?;
        self.tx.write_all(&[selected as u8])?;
        for (record, header) in records.iter().zip(headers.iter()) {
            self.send(*header, record.as_ref().map_or(&[], |r| &r.bytes))?;
        }
        self.tx.flush()?;
        let mut result = [const { RecordChange::Keep }; 3];
        for (((value, header), out), layer) in records
            .into_iter()
            .zip(headers)
            .zip(&mut result)
            .zip(crate::script::LAYERS)
        {
            let frame = record_frame(self.header()?, value.is_some())
                .with_context(|| format!("Invalid Groovy {layer} response"))?;
            let len = match frame {
                RecordFrame::Absent => continue,
                RecordFrame::Remove => {
                    *out = RecordChange::Remove;
                    continue;
                }
                RecordFrame::Payload(len) => len,
            };
            let old = value.context("missing input record")?;
            let mut codec = [0];
            header.timestamp = self.word()?;
            self.rx.read_exact(&mut codec)?;
            ensure!(
                matches!(codec[0] & 127, 1..=4),
                "Unsupported Groovy compression"
            );
            let mut bytes = vec![0; len];
            self.rx.read_exact(&mut bytes)?;
            header.codec = codec[0];
            if bytes == old.bytes {
                continue;
            }
            let mut new = nbt_wire::editable(&bytes)?;
            check_coordinates(layer, &old.value, &new)?;
            let mut restored = false;
            let changed = reconcile(&old.value, &mut new, &mut restored);
            *out = old.finish(bytes, changed, restored.then_some(&new))?.into();
        }
        Ok(result)
    }
}

/// Keep an entire region together while scanning. A failed protocol exchange
/// poisons the session so a subsequent worker cannot read a partial frame.
#[derive(Debug)]
pub(crate) struct Groovy(Mutex<Option<Worker>>);

impl PartialEq for Groovy {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Groovy {
    pub(crate) fn start(
        jar: &Path,
        source: &str,
        hook: Hook,
        layers: &Layers,
        dimensions: &[(String, PathBuf)],
        interrupt: Option<&Interrupt>,
    ) -> Result<Self> {
        let worker = Worker::start(jar, source, hook, layers, dimensions, interrupt)?;
        Ok(Self(Mutex::new(Some(worker))))
    }

    fn use_worker<T>(&self, f: impl FnOnce(&mut Worker) -> Result<T>) -> Result<T> {
        let mut slot = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Groovy worker interrupted"))?;
        let result = f(slot.as_mut().context("Groovy session has ended")?);
        if result.is_err() {
            *slot = None;
        }
        result
    }

    pub(crate) fn finish(&self) -> Result<()> {
        let mut worker = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Groovy worker interrupted"))?
            .take()
            .context("Groovy session has ended")?;
        worker.tx.write_all(&[END])?;
        worker.ack().context("Groovy after() failed")?;
        // A script can leave non-daemon threads running after the last
        // acknowledgement. Don't hold the cancellation lock across wait().
        loop {
            let status = worker
                .process
                .child
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .try_wait()?;
            if let Some(status) = status {
                ensure!(status.success(), "Groovy script failed on exit");
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    pub(crate) fn matches_region(&self, region: Region) -> Result<bool> {
        self.use_worker(|w| w.gate(region))
    }

    pub(crate) fn change_vacant(
        &self,
        region: Region,
        slots: &[u16],
        selected: bool,
    ) -> Result<()> {
        // No results array or NBT is buffered for vacancies. A complete
        // region is at most 8 KiB of coordinates plus the request header.
        debug_assert!((1..=1024).contains(&slots.len()));
        self.use_worker(|worker| {
            worker.tx.write_all(&[APPLY_VACANT])?;
            worker.tx.write_all(&(slots.len() as u16).to_be_bytes())?;
            worker.tx.write_all(&[selected as u8])?;
            for &slot in slots {
                let (x, z) = region.chunk(usize::from(slot));
                worker.tx.write_all(&x.to_be_bytes())?;
                worker.tx.write_all(&z.to_be_bytes())?;
            }
            worker.ack()
        })
        .with_context(|| format!("Groovy apply in {}", region.name()))
    }

    pub(crate) fn change(
        &self,
        inputs: [Option<&[u8]>; 3],
        pos: (i32, i32),
        headers: &mut [Header; 3],
        selected: bool,
    ) -> Result<[RecordChange; 3]> {
        self.use_worker(|w| w.change(inputs, pos, headers, selected))
            .with_context(|| format!("Groovy apply at chunk {},{}", pos.0, pos.1))
    }

    pub(crate) fn scan(
        &self,
        root: &Layers,
        pos: Region,
        scope: Scope<'_>,
        include_vacant: bool,
    ) -> Result<Box<[i64; 1024]>> {
        // SelectionSummer and standalone filters visit vacant slots. Map,
        // PNG and unrestricted numeric scans still sample generated terrain.
        let (terrain, mask) = if include_vacant {
            (
                scope.sidecar(&root.region, pos, true)?,
                scope.mask(Mask::FULL),
            )
        } else {
            let terrain = scope.reader(&root.region, pos)?;
            let mask = scope.mask(terrain.mask);
            (Some(terrain), mask)
        };
        let mut files = [
            terrain,
            scope.sidecar(&root.entities, pos, true)?,
            scope.sidecar(&root.poi, pos, true)?,
        ];
        let mut results = Box::new([0; 1024]);
        let (mut raw, mut nbt) = (Vec::new(), Vec::new());
        self.use_worker(|worker| {
            // Keep callbacks in slot order, even across sparse selections.
            // Only indices are batched. Each layer goes directly to the
            // buffered pipe and reuses the same decompression scratch space.
            let mut slots = [0usize; SCAN_BATCH];
            let mut indices = mask.indices();
            let mut remaining = mask.len() as usize;
            while remaining > 0 {
                let count = remaining.min(SCAN_BATCH);
                remaining -= count;
                let batch = &mut slots[..count];
                worker
                    .tx
                    .write_all(&[SCAN, count as u8, scope.chunks.is_some() as u8])?;
                for (slot, i) in batch.iter_mut().zip(indices.by_ref()) {
                    *slot = i;
                    scope.check()?;
                    let (x, z) = pos.chunk(i);
                    worker.tx.write_all(&x.to_be_bytes())?;
                    worker.tx.write_all(&z.to_be_bytes())?;
                    for (layer, reader) in crate::script::LAYERS.into_iter().zip(&mut files) {
                        if let Some(file) = reader.as_mut().filter(|f| f.mask.contains(i)) {
                            let timestamp = file.slots[i].timestamp;
                            let (codec, bytes) = file.decode_view(i, &mut raw, &mut nbt)?;
                            let bytes = ScriptRecord::scan(bytes).with_context(|| {
                                format!("Groovy scan of {layer} at chunk {x},{z}")
                            })?;
                            worker.send(Header { codec, timestamp }, &bytes)?;
                        } else {
                            worker.send(Header::default(), &[])?;
                        }
                    }
                }
                worker
                    .ack()
                    .with_context(|| format!("Groovy scan in {}", pos.name()))?;
                for &i in batch.iter() {
                    results[i] = i64::from(worker.word()? as i32);
                }
            }
            Ok(results)
        })
    }
}

/// Execute a standalone file explicitly passed in trusted mode. Query text,
/// world metadata and saved GUI settings cannot opt into this entry point.
pub fn filter(
    jar: &Path,
    source: &str,
    world: &World,
    limit: Option<&Selection>,
) -> Result<Selection> {
    filter_tracked(jar, source, world, limit, &Default::default())
}

/// Standalone trusted filter for a single cancellable operation.
pub fn filter_tracked(
    jar: &Path,
    source: &str,
    world: &World,
    limit: Option<&Selection>,
    progress: &crate::query::Progress,
) -> Result<Selection> {
    filter_script(
        Script {
            jar,
            source,
            config: ScriptConfig::Defaults,
        },
        world,
        limit,
        progress,
    )
}

/// One explicitly approved operation. A desktop request captures the
/// active view at approval time, before starting a background worker.
#[derive(Clone)]
pub struct Script<'a> {
    pub jar: &'a Path,
    pub source: &'a str,
    pub config: ScriptConfig,
}

pub fn filter_script(
    Script {
        jar,
        source,
        config,
    }: Script<'_>,
    world: &World,
    limit: Option<&Selection>,
    progress: &crate::query::Progress,
) -> Result<Selection> {
    let check = || {
        ensure!(!progress.cancelled(), "Groovy filter cancelled");
        Ok(())
    };
    check()?;
    world.check_revision_while(check)?;
    let positions = world.revision.selected_regions(limit);
    check()?;
    let program = Groovy::start(
        jar,
        source,
        Hook::filter(positions.len(), limit, config),
        &world.layers,
        &world.dimensions,
        Some(&progress.groovy),
    )?;
    let mut result = Selection::default();
    progress.begin_regions(positions.len());
    for pos in positions {
        check()?;
        let mask = limit.map(|s| s.mask(pos));
        if !program.matches_region(pos)? {
            progress.finish_region();
            continue;
        }
        let values = program.scan(
            &world.layers,
            pos,
            Scope {
                chunks: mask.as_ref(),
                progress: Some(progress),
                ..Default::default()
            },
            true,
        )?;
        let mut matched = Mask::default();
        for (i, &value) in values.iter().enumerate() {
            ensure!(
                matches!(value, 0 | 1),
                "Invalid boolean response from Groovy"
            );
            matched.set(i, value == 1);
        }
        if !matched.is_empty() {
            result.regions.insert(pos, matched.into());
        }
        progress.finish_region();
    }
    check()?;
    program.finish()?;
    world.check_revision_while(check)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::{IntArray, nbt};

    #[test]
    fn groovy_removals_require_an_explicit_marker_and_an_existing_record() -> Result<()> {
        assert_eq!(record_frame(0, false)?, RecordFrame::Absent);
        assert_eq!(record_frame(REMOVE_RECORD, true)?, RecordFrame::Remove);
        for size in [1, 4, LIMIT as u32] {
            assert_eq!(
                record_frame(size, true)?,
                RecordFrame::Payload(size as usize)
            );
            assert!(record_frame(size, false).is_err());
        }
        assert!(record_frame(0, true).is_err());
        assert!(record_frame(REMOVE_RECORD, false).is_err());
        for size in [LIMIT as u32 + 1, u32::MAX, REMOVE_RECORD - 1] {
            for present in [true, false] {
                assert!(record_frame(size, present).is_err());
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn script_paths_match_the_picker_without_rewriting_special_windows_paths() -> Result<()> {
        let picked = r"C:\Worlds\雪 山 $script.groovy";
        let resolved = Path::new(r"\\?\C:\Worlds\雪 山 $script.groovy");
        assert_eq!(script_path(resolved)?, picked);
        assert_eq!(script_path(Path::new(picked))?, picked);
        let long = format!(r"\\?\C:\{}region", r"nested\".repeat(40));
        for path in [
            r"\\?\C:\Worlds\CON.txt",
            r"\\?\C:\Worlds\trailing.",
            r"\\?\UNC\server\share\Worlds",
            r"\\server\share\Worlds",
            &long,
        ] {
            assert_eq!(script_path(Path::new(path))?, path);
        }
        Ok(())
    }

    #[test]
    fn preserve_zero_signs_after_edits_and_compare_nan_payloads() {
        let f = f32::from_bits(0x7fc12345);
        let d = f64::from_bits(0xfff80000000abcde);
        let original = nbt!({"list":[f, -0.0f32],"nested":{"values":[d,-0.0f64]}});
        let mut copy = nbt!({"list":[f, 0.0f32],"nested":{"values":[d,0.0f64]}});
        let mut restored = false;
        assert!(!reconcile(&original, &mut copy, &mut restored));
        assert!(restored);
        let mut changed = nbt!({"list":[f, 0.0f32, 2.0f32],
            "nested":{"values":[d,0.0f64]}, "extra":1});
        restored = false;
        assert!(reconcile(&original, &mut changed, &mut restored));
        assert!(restored);
        assert!(crate::nbt_wire::same_tags(&original, &copy));
        let expected = nbt!({"list":[f, -0.0f32, 2.0f32],
            "nested":{"values":[d,-0.0f64]}, "extra":1});
        assert!(crate::nbt_wire::same_tags(&expected, &changed));
        restored = false;
        assert!(reconcile(
            &Value::Float(f),
            &mut Value::Float(f32::NAN),
            &mut restored
        ));
        assert!(reconcile(
            &Value::Double(d),
            &mut Value::Double(f64::NAN),
            &mut restored
        ));
        let mut replaced = Value::Double(0.5);
        assert!(reconcile(
            &Value::Double(-0.0),
            &mut replaced,
            &mut restored
        ));
        assert!(!restored);
        assert_eq!(replaced, Value::Double(0.5));
    }

    #[test]
    fn desktop_dimensions_group_modern_custom_and_legacy_paths_without_rescanning() {
        let dimensions = [
            ("minecraft:overworld", "save"),
            ("example:ice", "save/dimensions/example/ice"),
            ("minecraft:the_end", "save/DIM1"),
            (
                "minecraft:the_nether",
                "save/dimensions/minecraft/the_nether",
            ),
            ("pack:deep/cave", "save/dimensions/pack/deep/cave"),
        ]
        .map(|(id, folder)| (id.to_owned(), PathBuf::from(folder)));
        let ordered: Vec<_> = dimension_directories(&dimensions).collect();
        assert_eq!(
            ordered,
            [3, 1, 4, 0, 2].map(|i: usize| dimensions[i].1.as_path())
        );
        assert_eq!(
            dimension_directories(&dimensions[..1]).next(),
            Some(Path::new("save"))
        );
    }

    #[test]
    fn optional_view_precedes_the_script_in_java_data_stream_order() {
        let mut omitted = Vec::new();
        write_config(&mut omitted, &ScriptConfig::Defaults).unwrap();
        assert_eq!(omitted, [0]);
        for (process, write, debug, expected) in [
            (None, Some(1), true, [3, 0, 1, 1, 0]),
            (Some(128), None, false, [3, 128, 0, 0, 0]),
        ] {
            let command = ScriptConfig::Command {
                process,
                write,
                debug,
                terrain: None,
            };
            let mut bytes = Vec::new();
            assert!(write_config(&mut bytes, &command).unwrap().is_none());
            assert_eq!(bytes, expected);
        }
        for (view, y, flags) in [
            (VerticalView::Surface, 319_i32, [0, 0]),
            (VerticalView::Below(58), 58, [0, 0]),
            (VerticalView::Layer(51), 51, [0, 1]),
            (VerticalView::Caves(-17), -17, [1, 0]),
        ] {
            let mut data = Vec::new();
            let display = Display {
                view,
                shading: false,
                water: true,
                altitude: false,
            };
            write_config(&mut data, &display.into()).unwrap();
            let command = ScriptConfig::Command {
                process: Some(3),
                write: Some(2),
                debug: true,
                terrain: Some(display),
            };
            let mut with_flags = Vec::new();
            write_config(&mut with_flags, &command).unwrap();
            assert_eq!(with_flags[..4], [3, 3, 2, 1]);
            assert_eq!(with_flags[4..], data);
            assert_eq!(data[0], 1);
            assert_eq!(data[1..5], y.to_be_bytes());
            assert_eq!(data[5..7], flags);
            assert_eq!(data[7..], [0, 1, 0]);
        }
    }

    #[test]
    fn adapter_directory_is_per_worker_and_contains_only_the_bridge() {
        let jar = Path::new("editor.jar");
        let mut cmd = Command::new("java");
        assert!(adapter(&mut cmd, jar, None).is_none());
        assert_eq!(
            cmd.get_args().skip(1).collect::<Vec<_>>(),
            [
                "groovy.ui.GroovyMain",
                "-e",
                include_str!("bridge_loader.groovy"),
            ]
        );
        let classes = BRIDGE.unwrap_or([b"worker", b"colors", b"path", b"loader", b"web"]);
        let mut one = Command::new("java");
        let mut two = Command::new("java");
        let first = adapter(&mut one, jar, Some(classes)).unwrap();
        let second = adapter(&mut two, jar, Some(classes)).unwrap();
        let path = first.path().to_owned();
        assert_ne!(path, second.path());
        assert!(env::split_paths(one.get_args().next().unwrap()).eq([path.as_path(), jar]));
        assert_eq!(one.get_args().nth(1).unwrap(), "McaSelectorBridge");
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), classes.len());
        for (name, bytes) in CLASS_FILES.into_iter().zip(classes) {
            assert_eq!(std::fs::read(path.join(name)).unwrap(), bytes);
        }
        drop(first);
        assert!(!path.exists());
        assert!(second.path().exists());
    }

    #[test]
    fn profile_and_module_paths_do_not_disable_fast_startup() {
        for options in [
            "",
            "  -Dfile.encoding=UTF-8  -Duser.language=de\t-Duser.country=DE ",
            r#"-Duser.home="C:\MCA Selector\世界" -DlogDir="D:\a=b\logs""#,
            r#"--module-path="C:\Program Files\fx.jar;D:\x.jar" --add-modules=javafx.graphics"#,
            "-Duser.timezone=Europe/Berlin -Djava.io.tmpdir=/tmp/mca",
        ] {
            assert!(startup_compatible(options.as_ref()), "{options}");
        }
    }

    #[test]
    fn vm_flags_unknown_options_and_ambiguous_quoting_keep_user_settings() {
        for options in [
            "-Xint",
            "-Xms128m",
            "-Duser.home=/tmp -XX:InitialHeapSize=96m",
            "-XX:InitialRAMPercentage=0.5",
            "-XX:TieredStopAtLevel=4 -Duser.home=x",
            r#"-DlogDir="a b" -XX:-TieredCompilation"#,
            "--module-path=fx.jar @more.args",
            "-Djava.compiler=NONE",
            "-Duser.home=x --enable-preview",
            "-Duser.home=/tmp -Xmx1g -DlogDir=/tmp",
            "-Duser.home=/tmp\n-javaagent:a.jar",
            r#"-DlogDir="logs"@args"#,
            r#"-Duser.home="unfinished"#,
            r#"-Duser.home="a\" -Xint ""#,
            "-Duser.home='a b'",
        ] {
            assert!(!startup_compatible(options.as_ref()), "{options}");
        }
    }

    #[test]
    fn only_bounded_one_shot_jobs_without_custom_vm_tuning_use_fast_startup() {
        let mut one_region = Selection::default();
        one_region.set(0, 0, true);
        let limited = Hook::filter(1000, Some(&one_region), Display::default().into());
        let small_change = Hook::change(1000, 1000, &one_region, ScriptConfig::Defaults);
        let small_sum = Hook::overlay_job(1000, &one_region, ScriptConfig::Defaults);
        one_region.inverted = true;
        let change = |n| Hook::change(n, n as u64 * 1024, &one_region, ScriptConfig::Defaults);
        let overlay = |n| Hook::overlay_job(n, &one_region, ScriptConfig::Defaults);
        for (hook, custom, expected) in [
            (limited.clone(), false, true),
            (limited, true, false),
            (
                Hook::filter(1000, Some(&one_region), Display::default().into()),
                false,
                false,
            ),
            (Hook::filter(16, None, ScriptConfig::Defaults), false, true),
            (Hook::filter(17, None, ScriptConfig::Defaults), false, false),
            (small_change, false, true),
            (small_sum, false, true),
            (change(16), false, true),
            (change(16), true, false),
            (change(17), false, false),
            (overlay(16), false, true),
            (overlay(16), true, false),
            (overlay(17), false, false),
            (Hook::live_overlay(Display::default().into()), false, false),
            (Hook::live_overlay(Display::default().into()), true, false),
        ] {
            let mut cmd = Command::new("java");
            hook.configure(&mut cmd, custom);
            assert_eq!(
                cmd.get_args().any(|arg| arg == "-XX:TieredStopAtLevel=1"),
                expected
            );
            if custom {
                assert_eq!(cmd.get_args().count(), 0);
            } else {
                assert_eq!(cmd.get_args().filter(|&arg| arg == "-Xms64m").count(), 1);
                assert_eq!(cmd.get_args().count(), if expected { 3 } else { 1 });
            }
        }
    }

    #[test]
    fn sparse_edits_limit_compiler_threads_without_disabling_tiered_compilation() {
        let mut selection = Selection {
            inverted: true,
            ..Default::default()
        };
        for (regions, records, expected) in [
            (16, 16_384, Compilation::Quick),
            (17, 0, Compilation::SparseEdit),
            (1024, 16_384, Compilation::SparseEdit),
            (1025, 1, Compilation::Default),
            (17, 16_385, Compilation::Default),
            (1024, u64::MAX, Compilation::Default),
        ] {
            let hook = Hook::change(regions, records, &selection, ScriptConfig::Defaults);
            assert_eq!(hook.compilation, expected);
            let mut cmd = Command::new("java");
            hook.configure(&mut cmd, false);
            assert_eq!(
                cmd.get_args().any(|arg| arg == "-XX:CICompilerCount=2"),
                expected == Compilation::SparseEdit
            );
            assert_eq!(
                cmd.get_args().any(|arg| arg == "-XX:TieredStopAtLevel=1"),
                expected == Compilation::Quick
            );
            let mut custom = Command::new("java");
            hook.configure(&mut custom, true);
            assert_eq!(custom.get_args().count(), 0);
        }
        selection.inverted = false;
        selection.set(0, 0, true);
        let small = Hook::change(1024, 1024, &selection, ScriptConfig::Defaults);
        assert_eq!(small.compilation, Compilation::Quick);
    }

    #[test]
    fn scattered_jobs_use_the_same_startup_budget_as_contiguous_ones() {
        let mut scattered = Selection::default();
        for x in -16..16 {
            scattered.set_mask(Region(x, -1), Mask([u64::MAX >> 32; 16]));
        }
        let check = |selection: &Selection, expected| {
            for hook in [
                Hook::filter(1000, Some(selection), ScriptConfig::Defaults),
                Hook::change(1000, 1000, selection, ScriptConfig::Defaults),
                Hook::overlay_job(1000, selection, ScriptConfig::Defaults),
            ] {
                let mut cmd = Command::new("java");
                hook.configure(&mut cmd, false);
                assert_eq!(
                    cmd.get_args().any(|arg| arg == "-XX:TieredStopAtLevel=1"),
                    expected
                );
                let mut custom = Command::new("java");
                hook.configure(&mut custom, true);
                assert_eq!(custom.get_args().count(), 0);
            }
        };
        check(&scattered, true); // 32 half regions, exactly 16,384 chunks
        scattered.set(0, 0, true);
        check(&scattered, false);
        scattered.set(0, 0, false);
        scattered.inverted = true;
        check(&scattered, false);
    }

    #[test]
    fn only_import_or_swap_may_change_chunk_coordinates() {
        let terrain = nbt!({"xPos":-4,"zPos":7});
        let old = nbt!({"Level":terrain.clone()});
        for changed in [
            nbt!({"xPos":-3,"zPos":7}),
            nbt!({"xPos":-4}),
            nbt!({"xPos":-4,"zPos":7i64}),
        ] {
            assert!(check_coordinates("region", &terrain, &changed).is_err());
            let legacy = nbt!({"Level":changed});
            assert!(check_coordinates("region", &old, &legacy).is_err());
        }
        let conflicting = nbt!({"xPos":-4,"zPos":7,"Level":{"zPos":9}});
        assert!(check_coordinates("region", &terrain, &conflicting).is_err());
        let edited = nbt!({"Level":{"xPos":-4,"zPos":7,"LastUpdate":1i64}});
        assert!(check_coordinates("region", &old, &edited).is_ok());
        let entity = nbt!({"Position":IntArray::new(vec![-4,7])});
        let moved = nbt!({"Position":IntArray::new(vec![-4,8])});
        assert!(check_coordinates("entities", &entity, &moved).is_err());
        assert!(check_coordinates("entities", &entity, &nbt!({})).is_err());
        assert!(check_coordinates("entities", &entity, &entity).is_ok());
    }

    #[test]
    fn reject_invalid_jar_before_starting_java() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("unrelated.txt");
        std::fs::write(&path, b"not a jar")?;
        let layers = Layers::standard(tmp.path());
        let error = Worker::start(
            &path,
            "true",
            Hook::filter(1, None, ScriptConfig::Defaults),
            &layers,
            &[],
            None,
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Expected a trusted MCA Selector jar")
        );
        Ok(())
    }
}
