//! Native bindings for the NBT methods used by standalone and inline scripts.
//! A typed tag getter checks the exact stored type. A numeric scalar getter
//! instead converts from any numeric tag using Java's narrowing rules.
use super::{Dynamic, Engine, Node, Outcome, Root, Value, tags};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kind(u8);
const TYPES: [&str; 13] = [
    "END",
    "BYTE",
    "SHORT",
    "INT",
    "LONG",
    "FLOAT",
    "DOUBLE",
    "BYTE_ARRAY",
    "STRING",
    "LIST",
    "COMPOUND",
    "INT_ARRAY",
    "LONG_ARRAY",
];

impl Kind {
    fn of(value: &Value) -> Self {
        Self(match value {
            Value::Byte(_) => 1,
            Value::Short(_) => 2,
            Value::Int(_) => 3,
            Value::Long(_) => 4,
            Value::Float(_) => 5,
            Value::Double(_) => 6,
            Value::ByteArray(_) => 7,
            Value::String(_) => 8,
            Value::List(_) => 9,
            Value::Compound(_) => 10,
            Value::IntArray(_) => 11,
            Value::LongArray(_) => 12,
        })
    }
    fn numeric(self) -> bool {
        (1..=6).contains(&self.0)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Tag;
#[derive(Clone, Copy)]
struct Types;

#[derive(Clone, Copy)]
enum Scalar {
    Byte,
    Short,
    Int,
    Long,
    Float,
    Double,
    Boolean,
    String,
}
impl Scalar {
    fn convert(self, v: &Value) -> Option<Dynamic> {
        // Byte and short cast through signed int for floating-point inputs.
        let int = || match v {
            Value::Double(f) => Some(*f as i32),
            Value::Float(f) => Some(*f as i32),
            _ => v.as_i64().map(|n| n as i32),
        };
        Some(match self {
            Self::Byte => Dynamic::from_int((int()? as i8).into()),
            Self::Short => Dynamic::from_int((int()? as i16).into()),
            Self::Int => Dynamic::from_int(int()?.into()),
            Self::Long => Dynamic::from_int(v.as_i64()?),
            Self::Float => Dynamic::from_float(match v {
                Value::Long(n) => *n as f32 as f64,
                _ => v.as_f64()? as f32 as f64,
            }),
            Self::Double => Dynamic::from_float(v.as_f64()?),
            Self::Boolean => Dynamic::from_bool(int()? as i8 != 0),
            Self::String => Dynamic::from(v.as_str()?.to_owned()),
        })
    }
}

impl Node {
    fn literal(value: Value) -> Node {
        Self {
            root: Root::Read(Arc::new(value)),
            path: Vec::new(),
        }
    }
    fn kind(&self, key: &str) -> Option<Kind> {
        self.read(|v| Some(Kind::of(tags::child(v, key).ok()?.as_ref())))
            .flatten()
    }
    // A typed tag lookup is nullable. The corresponding container getter
    // requires the exact type, unless its caller supplied a fallback.
    fn child(
        &self,
        key: &str,
        expected: Option<Kind>,
        fallback: Option<Dynamic>,
    ) -> Outcome<Dynamic> {
        if self.path.len() >= 64 || key.len() > 1024 {
            return Err("NBT path too long".into());
        }
        let found = self.kind(key).is_some_and(|kind| match expected {
            None => true,
            Some(Kind(0)) => kind.numeric(),
            Some(ty) => kind == ty,
        });
        if !found {
            return fallback
                .ok_or_else(|| format!("Missing or incompatible container tag {key}").into());
        }
        let mut child = self.clone();
        child.path.push(key.to_owned());
        Ok(Dynamic::from(child))
    }
    fn scalar_child(&self, name: &str, ty: Scalar) -> Option<Dynamic> {
        self.read(|v| ty.convert(tags::child(v, name).ok()?.as_ref()))
            .flatten()
    }
    fn required(&self, name: &str, ty: Scalar) -> Outcome<Dynamic> {
        self.scalar_child(name, ty)
            .ok_or_else(|| format!("Missing or incompatible scalar tag {name}").into())
    }
    fn scalar_copy(&self) -> Outcome<Value> {
        // Snapshot the needle before locking the containing document. Both
        // nodes may refer to the same editable root.
        self.read(|v| matches!(Kind::of(v), Kind(1..=6 | 8)).then(|| v.clone()))
            .flatten()
            .ok_or_else(|| "Expected a scalar tag".into())
    }
    fn contains_scalar(&self, needle: Node, compound: bool) -> Outcome<bool> {
        let needle = needle.scalar_copy()?;
        Ok(self
            .read(|v| match v {
                Value::List(list) if !compound => list.contains(&needle),
                Value::Compound(map) if compound => map.values().any(|v| v == &needle),
                _ => false,
            })
            .unwrap_or(false))
    }
}

const SCALARS: [(&str, Scalar); 8] = [
    ("Byte", Scalar::Byte),
    ("Short", Scalar::Short),
    ("Int", Scalar::Int),
    ("Long", Scalar::Long),
    ("Float", Scalar::Float),
    ("Double", Scalar::Double),
    ("Boolean", Scalar::Boolean),
    ("String", Scalar::String),
];

// These getters return a primitive value or a node of a known scalar
// type. In particular, getListTag and the array getters are excluded.
pub(super) fn scalar_getter(name: &str) -> bool {
    if name == "getNumberTag" {
        return true;
    }
    let Some(suffix) = name.strip_prefix("get") else {
        return false;
    };
    let suffix = suffix
        .strip_suffix("OrDefault")
        .or_else(|| suffix.strip_suffix("Tag"))
        .unwrap_or(suffix);
    SCALARS.iter().any(|(s, _)| *s == suffix)
}

pub(super) fn type_word(name: &str) -> bool {
    matches!(name, "Tag" | "Type" | "getType" | "id" | "isNumber") || TYPES.contains(&name)
}

fn numbers(engine: &mut Engine) {
    for (suffix, ty) in SCALARS {
        let name = format!("get{suffix}");
        let default = format!("{name}OrDefault");
        engine
            .register_fn(name.clone(), move |n: &mut Node, k: &str| n.required(k, ty))
            .register_fn(name, move |n: &mut Node, i: i64| {
                n.required(&i.to_string(), ty)
            })
            .register_fn(default.clone(), move |n: &mut Node, k: &str, d: Dynamic| {
                n.scalar_child(k, ty).unwrap_or(d)
            })
            .register_fn(default, move |n: &mut Node, i: i64, d: Dynamic| {
                n.scalar_child(&i.to_string(), ty).unwrap_or(d)
            });
        if !matches!(ty, Scalar::Boolean | Scalar::String) {
            engine.register_fn(
                format!("as{suffix}"),
                move |n: &mut Node| -> Outcome<Dynamic> {
                    n.read(|v| ty.convert(v))
                        .flatten()
                        .ok_or_else(|| "Expected numeric tag".into())
                },
            );
        }
    }
}

fn literals(engine: &mut Engine) {
    macro_rules! integer_tag {
        ($ctor:literal,$kind:ident) => {
            engine.register_fn($ctor, |n: i64| -> Outcome<Node> {
                let v = n.try_into().map_err(|_| "Tag literal out of range")?;
                Ok(Node::literal(Value::$kind(v)))
            });
        };
    }
    integer_tag!("ByteTag", Byte);
    integer_tag!("ShortTag", Short);
    integer_tag!("IntTag", Int);
    engine
        .register_fn("LongTag", |n: i64| Node::literal(Value::Long(n)))
        .register_fn("FloatTag", |n: f64| Node::literal(Value::Float(n as f32)))
        .register_fn("DoubleTag", |n: f64| Node::literal(Value::Double(n)))
        .register_fn("StringTag", |s: &str| {
            Node::literal(Value::String(s.into()))
        })
        .register_fn("contains", |n: &mut Node, needle: Node| {
            n.contains_scalar(needle, false)
        })
        .register_fn("containsValue", |n: &mut Node, needle: Node| {
            n.contains_scalar(needle, true)
        })
        .register_fn("put", |n: &mut Node, key: &str, needle: Node| {
            n.write(key, Some(needle.scalar_copy()?))
        });
}

pub(super) fn register(engine: &mut Engine) {
    numbers(engine);
    literals(engine);
    engine
        .register_get("Type", |_: &mut Tag| Types)
        .register_get("id", |kind: &mut Kind| i64::from(kind.0))
        .register_get("isNumber", |kind: &mut Kind| kind.numeric())
        .register_fn("==", |a: Kind, b: Kind| a == b)
        .register_fn("!=", |a: Kind, b: Kind| a != b)
        .register_fn("getType", |n: &mut Node| {
            n.read(Kind::of).unwrap_or(Kind(0))
        })
        .register_fn("containsNumber", |n: &mut Node, k: &str| {
            n.kind(k).is_some_and(Kind::numeric)
        })
        .register_fn("contains", |n: &mut Node, k: &str, ty: Kind| {
            n.kind(k) == Some(ty)
        })
        .register_fn("contains", |n: &mut Node, k: &str, id: i64| {
            n.kind(k).is_some_and(|ty| i64::from(ty.0) == id)
        })
        .register_fn("get", |n: &mut Node, k: &str| {
            n.child(k, None, Some(Dynamic::UNIT))
        })
        .register_fn("get", |n: &mut Node, i: i64| {
            n.child(&i.to_string(), None, Some(Dynamic::UNIT))
        })
        .register_fn("getOrDefault", |n: &mut Node, k: &str, d: Dynamic| {
            n.child(k, None, Some(d))
        });
    for (index, name) in TYPES.into_iter().enumerate() {
        engine.register_get(name, move |_: &mut Types| Kind(index as u8));
    }
    for (index, ty) in [
        "Number",
        "Byte",
        "Short",
        "Int",
        "Long",
        "Float",
        "Double",
        "ByteArray",
        "String",
        "List",
        "Compound",
        "IntArray",
        "LongArray",
    ]
    .into_iter()
    .enumerate()
    {
        let kind = Some(Kind(index as u8));
        engine.register_fn(format!("get{ty}Tag"), move |n: &mut Node, k: &str| {
            n.child(k, kind, Some(Dynamic::UNIT))
        });
        if matches!(
            ty,
            "List" | "Compound" | "ByteArray" | "IntArray" | "LongArray"
        ) {
            let name = format!("get{ty}");
            let default = format!("{name}OrDefault");
            engine
                .register_fn(name.clone(), move |n: &mut Node, k: &str| {
                    n.child(k, kind, None)
                })
                .register_fn(name, move |n: &mut Node, i: i64| {
                    n.child(&i.to_string(), kind, None)
                })
                .register_fn(default.clone(), move |n: &mut Node, k: &str, d: Dynamic| {
                    n.child(k, kind, Some(d))
                })
                .register_fn(default, move |n: &mut Node, i: i64, d: Dynamic| {
                    n.child(&i.to_string(), kind, Some(d))
                });
        }
    }
}
