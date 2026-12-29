//! Primitive NBT arrays keep their original width. Indexing works on the
//! document itself, including large arrays that exceed Rhai's array limit.
use super::{CHANGE_LIMIT, Engine, Node, Outcome, Value};
use fastnbt::{ByteArray, IntArray, LongArray};
use rhai::Array;

fn offset(index: i64) -> Outcome<usize> {
    usize::try_from(index).map_err(|_| "Negative NBT array index".into())
}

fn read(node: &mut Node, index: i64) -> Outcome<i64> {
    let i = offset(index)?;
    node.read(|value| match value {
        Value::ByteArray(a) => a.get(i).copied().map(i64::from),
        Value::IntArray(a) => a.get(i).copied().map(i64::from),
        Value::LongArray(a) => a.get(i).copied(),
        _ => None,
    })
    .flatten()
    .ok_or_else(|| "Missing NBT array or index out of range".into())
}

fn replace<T: TryFrom<i64> + Eq>(values: &mut [T], i: usize, n: i64) -> Outcome<bool> {
    let item = values.get_mut(i).ok_or("NBT array index out of range")?;
    let value = T::try_from(n).map_err(|_| "NBT array element out of range")?;
    let changed = *item != value;
    *item = value;
    Ok(changed)
}

fn write(node: &mut Node, index: i64, n: i64) -> Outcome<()> {
    let i = offset(index)?;
    node.update(None, 8, |v| match v {
        Value::ByteArray(a) => replace(a, i, n),
        Value::IntArray(a) => replace(a, i, n),
        Value::LongArray(a) => replace(a, i, n),
        _ => Err("Expected an NBT array".into()),
    })
}

fn integers<T: TryFrom<i64>>(values: Array) -> Outcome<Vec<T>> {
    values
        .into_iter()
        .map(|v| {
            let n = v.as_int().map_err(|_| "Expected an integer in NBT array")?;
            T::try_from(n).map_err(|_| "NBT array element out of range".into())
        })
        .collect()
}

pub(super) fn register(engine: &mut Engine) {
    engine.register_indexer_get_set(read, write).register_get(
        "length",
        |n: &mut Node| -> Outcome<i64> {
            n.read(|v| match v {
                Value::ByteArray(a) => Some(a.len() as i64),
                Value::IntArray(a) => Some(a.len() as i64),
                Value::LongArray(a) => Some(a.len() as i64),
                _ => None,
            })
            .flatten()
            .ok_or_else(|| "Expected an NBT array".into())
        },
    );

    // Release the source document before locking the destination. Both
    // handles can refer to the same chunk or even the very same tag.
    macro_rules! put {
        ($name:literal, $kind:ident, $width:literal) => {
            engine
                .register_fn($name, |n: &mut Node, key: &str, values: Array| {
                    n.write(key, Some(Value::$kind($kind::new(integers(values)?))))
                })
                .register_fn(
                    $name,
                    |n: &mut Node, key: &str, source: Node| -> Outcome<()> {
                        let copy = source
                            .read(|v| -> Outcome<Value> {
                                let Value::$kind(a) = v else {
                                    return Err(concat!("Expected ", stringify!($kind)).into());
                                };
                                if a.len() > CHANGE_LIMIT / $width {
                                    return Err("Script exceeds 1 MiB of changes per chunk".into());
                                }
                                Ok(v.clone())
                            })
                            .ok_or("Missing NBT array")??;
                        n.write(key, Some(copy))
                    },
                );
        };
    }
    put!("putByteArray", ByteArray, 1);
    put!("putIntArray", IntArray, 4);
    put!("putLongArray", LongArray, 8);
}
