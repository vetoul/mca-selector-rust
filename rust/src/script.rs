//! Native NBT expression host. Compile once, then use fresh variables per
//! chunk and share the immutable syntax tree across Rayon workers.
use crate::{
    region::Reader,
    selection::{Mask, Region},
    tags,
};
use anyhow::{Context, Result, ensure};
use fastnbt::Value;
use rhai::{AST, Dynamic, Engine, EvalAltResult, Scope};
use std::{
    io::{Read, Write},
    path::Path,
    sync::{Arc, LazyLock, Mutex},
};

#[cfg(windows)]
#[path = "script_replace.rs"]
mod replace;
#[cfg(windows)]
pub use replace::{replace_file, script_path};
#[path = "script_tags.rs"]
mod access;
#[path = "script_arrays.rs"]
mod arrays;
#[path = "script_template.rs"]
mod template;
pub(crate) use template::Purpose;

type Outcome<T> = std::result::Result<T, Box<EvalAltResult>>;

#[derive(Clone)]
enum Root {
    Read(Arc<Value>),
    Edit(Arc<Mutex<Document>>),
}
/// Load text only after an explicit file choice. Never interpret paths in a query.
pub fn read_file(path: &Path) -> Result<String> {
    let file = std::fs::File::open(path).with_context(|| format!("Open {}", path.display()))?;
    ensure!(file.metadata()?.is_file(), "Expected a regular script file");
    let mut bytes = vec![];
    file.take(65540).read_to_end(&mut bytes)?;
    let text = std::str::from_utf8(&bytes)
        .context("Expected UTF-8 script text")?
        .trim_start_matches('\u{feff}');
    validate_text(text)?;
    Ok(text.to_owned())
}

/// Save a draft as a new UTF-8 file without compiling or running it.
pub fn save_file(path: &Path, text: &str) -> Result<()> {
    save_file_tracked(path, text, &crate::write_progress::WriteProgress::default())
}

pub fn save_file_tracked(
    path: &Path,
    text: &str,
    progress: &crate::write_progress::WriteProgress,
) -> Result<()> {
    validate_text(text)?;
    progress.save_file(path, |out| {
        out.write_all(text.as_bytes())?;
        out.sync_all()?;
        Ok(())
    })
}

fn validate_text(text: &str) -> Result<()> {
    ensure!(
        text.len() <= 65536 && !text.trim().is_empty(),
        "Expected a script up to 64 KiB"
    );
    ensure!(!text.contains('\0'), "Script contains a NUL byte");
    Ok(())
}

const CHANGE_LIMIT: usize = 1024 * 1024;

struct Document {
    terrain: bool,
    entities: bool,
    root: Value,
    dirty: bool,
    written: usize,
}

#[derive(Clone)]
struct Node {
    root: Root,
    path: Vec<String>,
}

fn visit<R>(tag: &Value, path: &[String], f: impl FnOnce(&Value) -> R) -> Option<R> {
    if let Some((first, rest)) = path.split_first() {
        let next = tags::child(tag, first).ok()?;
        visit(&next, rest, f)
    } else {
        Some(f(tag))
    }
}
impl Node {
    fn read<R>(&self, f: impl FnOnce(&Value) -> R) -> Option<R> {
        match &self.root {
            Root::Read(value) => visit(value, &self.path, f),
            Root::Edit(doc) => visit(&doc.lock().ok()?.root, &self.path, f),
        }
    }
    /// Resolve editable paths afresh under the document lock. Array writes and
    /// compound writes share the per-chunk budget and coordinate guards.
    fn update(
        &self,
        key: Option<&str>,
        bytes: usize,
        mutate: impl FnOnce(&mut Value) -> Outcome<bool>,
    ) -> Outcome<()> {
        let Root::Edit(doc) = &self.root else {
            return Err("NBT is read-only during a query or overlay".into());
        };
        let mut data = doc.lock().map_err(|_| "NBT editing failed")?;
        let top = self.path.is_empty();
        let level = self.path.len() == 1 && self.path[0] == "Level";
        let position = self.path.first().map(String::as_str).or(key);
        if (data.terrain
            && ((top || level) && matches!(key, Some("xPos" | "zPos"))
                || top && key == Some("Level")))
            || (data.entities && position == Some("Position"))
        {
            return Err("Use import or swap to relocate chunks".into());
        }
        data.written += bytes;
        if data.written > CHANGE_LIMIT {
            return Err("Script exceeds 1 MiB of changes per chunk".into());
        }
        let mut node = &mut data.root;
        for step in &self.path {
            node = match node {
                Value::Compound(m) => m.get_mut(step),
                Value::List(l) => step.parse::<usize>().ok().and_then(|i| l.get_mut(i)),
                _ => None,
            }
            .ok_or("Parent no longer exists")?;
        }
        let changed = mutate(node)?;
        data.dirty |= changed;
        Ok(())
    }

    fn write(&self, key: &str, value: Option<Value>) -> Outcome<()> {
        if key.len() > 1024 {
            return Err("Tag name too long".into());
        }
        let size = match &value {
            Some(Value::String(s)) => s.len(),
            Some(Value::ByteArray(a)) => a.len(),
            Some(Value::IntArray(a)) => a.len() * 4,
            Some(Value::LongArray(a)) => a.len() * 8,
            _ => 0,
        };
        self.update(Some(key), key.len() + 16 + size, |node| {
            let Value::Compound(tags) = node else {
                return Err("Changes require a compound".into());
            };
            let Some(value) = value else {
                return Ok(tags.remove(key).is_some());
            };
            if tags
                .get(key)
                .is_some_and(|old| crate::nbt_wire::same_tags(old, &value))
            {
                return Ok(false);
            }
            tags.insert(key.into(), value);
            Ok(true)
        })
    }
}

static ENGINE: LazyLock<Engine> = LazyLock::new(|| {
    let mut e = Engine::new();
    e.set_max_operations(50000)
        .set_max_variables(96)
        .set_max_call_levels(16)
        .set_max_expr_depths(64, 32)
        .set_max_functions(16)
        .set_max_string_size(65536)
        .set_max_array_size(4096)
        .set_max_map_size(1024)
        .disable_symbol("eval")
        .disable_symbol("print")
        .disable_symbol("debug");
    e.register_type_with_name::<Node>("NBT")
        .register_fn("size", |n: &mut Node| {
            n.read(tags::length).flatten().unwrap_or(0) as i64
        })
        .register_fn("isEmpty", |n: &mut Node| {
            n.read(tags::length).flatten().unwrap_or(0) == 0
        })
        .register_fn("containsKey", |n: &mut Node, k: &str| {
            n.read(|v| crate::query::get(v, k).is_some())
                .unwrap_or(false)
        })
        .register_fn("getData", |n: &mut Node| n.clone())
        .register_fn("getValue", |n: &mut Node| {
            n.read(|v| match v {
                Value::ByteArray(_) | Value::IntArray(_) | Value::LongArray(_) => {
                    Dynamic::from(n.clone())
                }
                _ => scalar(v),
            })
            .unwrap_or(Dynamic::UNIT)
        })
        .register_fn("remove", |n: &mut Node, key: &str| n.write(key, None))
        .register_fn("putBoolean", |n: &mut Node, key: &str, v: bool| {
            n.write(key, Some(Value::Byte(i8::from(v))))
        })
        .register_fn("putString", |n: &mut Node, key: &str, v: &str| {
            n.write(key, Some(Value::String(v.to_owned())))
        })
        .register_fn("putLong", |n: &mut Node, key: &str, v: i64| {
            n.write(key, Some(Value::Long(v)))
        })
        .register_fn("putDouble", |n: &mut Node, key: &str, v: f64| {
            n.write(key, Some(Value::Double(v)))
        })
        .register_fn("putFloat", |n: &mut Node, key: &str, v: f64| {
            n.write(key, Some(Value::Float(v as f32)))
        });
    macro_rules! put {
        ($name:literal,$kind:ident) => {
            e.register_fn($name, |n: &mut Node, key: &str, v: i64| {
                let v = v.try_into().map_err(|_| "NBT integer overflow")?;
                n.write(key, Some(Value::$kind(v)))
            });
        };
    }
    put!("putByte", Byte);
    put!("putShort", Short);
    put!("putInt", Int);
    access::register(&mut e);
    arrays::register(&mut e);
    Location::register(&mut e);
    e.register_fn("selected", |data: &mut Chunk| data.selected);
    for (i, layer) in LAYERS.iter().enumerate() {
        e.register_fn(*layer, move |input: &mut Chunk| input.layers[i].clone());
    }
    e
});
fn scalar(v: &Value) -> Dynamic {
    if matches!(v, Value::Double(_) | Value::Float(_)) {
        Dynamic::from_float(v.as_f64().unwrap())
    } else if let Some(i) = v.as_i64() {
        Dynamic::from_int(i)
    } else if let Some(s) = v.as_str() {
        Dynamic::from(s.to_owned())
    } else {
        Dynamic::UNIT
    }
}

/// This order is shared by the script scope, the filter and the change writer.
pub(crate) const LAYERS: [&str; 3] = ["region", "entities", "poi"];

/// Request scalars only when a read-only script is the sole consumer.
/// Other predicates in a combined query may need the entire tree.
pub(crate) fn read_root(bytes: &[u8], scalars: bool) -> Result<Arc<Value>> {
    if scalars && let Ok(fields) = crate::nbt_wire::script_scalars(bytes) {
        return Ok(Arc::new(fields));
    }
    Ok(Arc::new(fastnbt::from_bytes(bytes)?))
}

#[derive(Clone)]
struct Chunk {
    layers: [Dynamic; 3],
    location: Location,
    selected: bool,
}

/// Java Point2i coordinates are signed 32-bit values. Division by a
/// power of two rounds toward negative infinity, including west of zero.
#[derive(Clone, Copy)]
struct Location(i32, i32);

impl Location {
    fn relative(self) -> Self {
        Self(self.0 & 31, self.1 & 31)
    }
    fn register(engine: &mut Engine) {
        engine
            .register_type_with_name::<Self>("Point2i")
            .register_fn("location", |data: &mut Chunk| data.location)
            .register_fn("getX", |p: &mut Self| i64::from(p.0))
            .register_fn("getZ", |p: &mut Self| i64::from(p.1))
            .register_fn("asLong", |p: &mut Self| {
                (i64::from(p.0) << 32) | i64::from(p.1 as u32)
            })
            .register_fn("asRelativeChunk", |p: &mut Self| p.relative())
            .register_fn("asChunkIndex", |p: &mut Self| {
                let Self(x, z) = p.relative();
                i64::from(z * 32 + x)
            });
        for (smaller, larger, shift) in [
            ("chunkToBlock", "blockToChunk", 4),
            ("regionToChunk", "chunkToRegion", 5),
            ("regionToBlock", "blockToRegion", 9),
        ] {
            engine.register_fn(smaller, move |p: &mut Self| {
                Self(p.0 << shift, p.1 << shift)
            });
            engine.register_fn(larger, move |p: &mut Self| Self(p.0 >> shift, p.1 >> shift));
        }
    }
}

#[derive(Debug)]
pub(crate) struct Program {
    source: String,
    ast: AST,
    tag_types: bool,
    region: Option<AST>,
    layers: [bool; 3],
    scalar_reads: bool,
    uniform_vacant: bool,
    pub(crate) edit_selected: bool,
}
impl PartialEq for Program {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source && self.edit_selected == other.edit_selected
    }
}

impl Program {
    pub fn compile(text: &str) -> Result<Self> {
        Self::build(text, None)
    }

    pub fn standalone(text: &str, purpose: Purpose) -> Result<Self> {
        Self::build(text, Some(purpose))
    }

    fn build(text: &str, purpose: Option<Purpose>) -> Result<Self> {
        ensure!(
            !text.trim().is_empty() && text.len() <= 65536,
            "expected an expression up to 64 KiB"
        );
        let template = template::parse(text, purpose)?;
        let compile = |body: &str| {
            let native = template::native_body(body)?;
            let ast = ENGINE
                .compile(&native.text)
                .map_err(|err| anyhow::anyhow!("Invalid script: {err}"))?;
            Ok::<_, anyhow::Error>((ast, native))
        };
        let (ast, native) = compile(template.body)?;
        Ok(Self {
            source: text.to_owned(),
            ast,
            layers: native.layers,
            scalar_reads: native.scalar_reads,
            edit_selected: false,
            uniform_vacant: native.scalar_reads && !native.reads_position,
            tag_types: template.body.contains("Tag"),
            region: template
                .region
                .map(|text| compile(text).map(|(ast, _)| ast))
                .transpose()
                .context("matchesRegion")?,
        })
    }

    pub(crate) fn scalar_reads(&self) -> bool {
        self.scalar_reads
    }

    /// Direct reads with no position inputs have the same outcome wherever
    /// all referenced layers are missing. Other scripts run at every slot.
    pub(crate) fn uniform_vacant(&self) -> bool {
        self.uniform_vacant
    }

    pub fn matches_region(&self, Region(x, z): Region) -> Result<bool> {
        let Some(predicate) = &self.region else {
            return Ok(true);
        };
        let mut scope = Scope::new();
        scope.push("x", i64::from(x)).push("z", i64::from(z));
        ENGINE
            .eval_ast_with_scope::<bool>(&mut scope, predicate)
            .map_err(|err| anyhow::anyhow!("matchesRegion({x}, {z}): {err}"))
    }
    pub fn mentions(&self, layer: &str) -> bool {
        LAYERS
            .iter()
            .position(|&name| name == layer)
            .is_some_and(|i| self.layers[i])
    }
    pub(crate) fn edit_layers(&self) -> [bool; 3] {
        // Keep the existing per-coordinate behavior for scripts with no NBT
        // references, e.g. a guard that rejects an invalid coordinate.
        if self.layers.contains(&true) {
            self.layers
        } else {
            [true; 3]
        }
    }

    fn evaluate(
        &self,
        roots: [Option<Root>; 3],
        pos: (i32, i32),
        selected: bool,
    ) -> Result<Dynamic> {
        let mut scope = Scope::new();
        if self.tag_types {
            scope.push_constant("Tag", access::Tag);
        }
        let layers = roots.map(|root| {
            root.map_or(Dynamic::UNIT, |root| {
                Dynamic::from(Node {
                    root,
                    path: Vec::new(),
                })
            })
        });
        let data = Chunk {
            layers,
            location: Location(pos.0, pos.1),
            selected,
        };
        for (name, value) in LAYERS.iter().zip(&data.layers) {
            scope.push_dynamic(*name, value.clone());
        }
        scope
            .push("data", data)
            .push("x", i64::from(pos.0))
            .push("z", i64::from(pos.1));
        ENGINE
            .eval_ast_with_scope::<Dynamic>(&mut scope, &self.ast)
            .map_err(|err| anyhow::anyhow!("Script at chunk {}, {}: {err}", pos.0, pos.1))
    }
    pub fn test(
        &self,
        region: &Arc<Value>,
        entities: Option<&Arc<Value>>,
        poi: Option<&Arc<Value>>,
        pos: (i32, i32),
        selected: bool,
    ) -> Result<bool> {
        self.evaluate(
            [Some(region), entities, poi].map(|opt| opt.map(|v| Root::Read(v.clone()))),
            pos,
            selected,
        )?
        .try_cast::<bool>()
        .context("Filter script must return a boolean")
    }

    /// Java evaluates filter callbacks even without a terrain record.
    /// Dereferencing a missing layer or returning a non-boolean is a failed
    /// equality test there. File and NBT errors are handled before this call.
    pub(crate) fn test_vacant(
        &self,
        entities: Option<&Arc<Value>>,
        poi: Option<&Arc<Value>>,
        pos: (i32, i32),
        selected: bool,
    ) -> bool {
        self.evaluate(
            [None, entities, poi].map(|opt| opt.cloned().map(Root::Read)),
            pos,
            selected,
        )
        .is_ok_and(|value| value.try_cast::<bool>() == Some(true))
    }

    pub fn change(&self, layer: &str, value: Value, pos: (i32, i32)) -> Result<(Value, bool)> {
        let index = LAYERS
            .iter()
            .position(|&name| name == layer)
            .context("Invalid layer")?;
        let mut inputs = [None, None, None];
        inputs[index] = Some(value);
        self.change_layers(inputs, pos)?[index]
            .take()
            .context("Lost script document")
    }

    /// Run once per selected coordinate. Wrappers and direct variables point
    /// into the same document, so reads observe earlier writes in the script.
    pub(crate) fn change_layers(
        &self,
        values: [Option<Value>; 3],
        pos: (i32, i32),
    ) -> Result<[Option<(Value, bool)>; 3]> {
        let mut docs = [None, None, None];
        for ((dest, value), layer) in docs.iter_mut().zip(values).zip(LAYERS) {
            *dest = value.map(|root| {
                Arc::new(Mutex::new(Document {
                    terrain: layer == "region",
                    entities: layer == "entities",
                    root,
                    dirty: false,
                    written: 0,
                }))
            });
        }
        let roots = docs.each_ref().map(|doc| doc.clone().map(Root::Edit));
        let _ = self.evaluate(roots, pos, self.edit_selected)?;
        let mut output = [None, None, None];
        let mut written = 0;
        for (dest, doc) in output.iter_mut().zip(docs) {
            let Some(doc) = doc else { continue };
            let doc = Arc::try_unwrap(doc)
                .map_err(|_| anyhow::anyhow!("Script held an unfinished edit"))?
                .into_inner()
                .map_err(|_| anyhow::anyhow!("Script interrupted"))?;
            written += doc.written;
            ensure!(
                written <= CHANGE_LIMIT,
                "Script exceeds 1 MiB of changes per chunk"
            );
            *dest = Some((doc.root, doc.dirty));
        }
        Ok(output)
    }

    fn overlay_value(
        &self,
        roots: [Option<Root>; 3],
        pos: (i32, i32),
        selected: bool,
    ) -> Result<i64> {
        let missing_terrain = roots[0].is_none();
        let result = self.evaluate(roots, pos, selected);
        // SelectionSummer counts a failed callback on a vacant slot as
        // zero. Keep I/O and NBT errors outside this fallback.
        if missing_terrain && result.is_err() {
            return Ok(0);
        }
        result?
            .try_cast::<i64>()
            .context("Overlay script must return an integer")
    }

    pub(crate) fn overlay_layers(
        &self,
        path: &crate::world::Layers,
        r: Region,
        scope: crate::overlay::Scope<'_>,
        sampled: Option<&mut Mask>,
    ) -> Result<Box<[i64; 1024]>> {
        let mut values = Box::new([0; 1024]);
        let mut regions = if sampled.as_deref().is_some_and(Mask::is_empty) {
            None
        } else {
            Some(scope.reader(&path.region, r)?)
        };
        let mut entities = scope.sidecar(&path.entities, r, self.mentions("entities"))?;
        let mut poi = scope.sidecar(&path.poi, r, self.mentions("poi"))?;
        let (mut buf, mut bytes) = (Vec::new(), Vec::new());
        let terrain = regions
            .as_ref()
            .map_or_else(Mask::default, |file| scope.mask(file.mask));
        let mut extra = Mask::default();
        if let Some(sampled) = sampled {
            *sampled = scope.mask(Mask::FULL);
            extra = sampled.intersect(terrain.inverted());
            if self.uniform_vacant() {
                let mut records = Mask::default();
                for file in [&entities, &poi].into_iter().flatten() {
                    records = records.union(file.mask);
                }
                let vacant = extra.intersect(records.inverted());
                if let Some(first) = vacant.indices().next() {
                    scope.check()?;
                    let value = self.overlay_value([None, None, None], r.chunk(first), true)?;
                    if value != 0 {
                        for i in vacant.indices() {
                            values[i] = value;
                        }
                    }
                }
                extra = extra.intersect(records);
            }
        }
        let order = regions.as_ref().map(|file| file.scan_order(terrain));
        for i in order.into_iter().flatten().chain(extra.indices()) {
            scope.check()?;
            let mut load = |reader: Option<&mut Reader>| -> Result<_> {
                let Some(file) = reader.filter(|f| f.mask.contains(i)) else {
                    return Ok(None);
                };
                let (_, slice) = file.decode_view(i, &mut buf, &mut bytes)?;
                Ok(Some(Root::Read(read_root(slice, self.scalar_reads)?)))
            };
            values[i] = self.overlay_value(
                [
                    load(regions.as_mut())?,
                    load(entities.as_mut())?,
                    load(poi.as_mut())?,
                ],
                r.chunk(i),
                scope.chunks.is_some(),
            )?;
        }
        Ok(values)
    }
}
