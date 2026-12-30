//! Value-returning Point2i operations used by Java chunk scripts.
//! Keep signed coordinates at Java int width, even when Rhai uses i64.
use super::{Chunk, Engine, Outcome};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Location(pub(super) i32, pub(super) i32);

fn coordinate(n: i64) -> Outcome<i32> {
    n.try_into()
        .map_err(|_| "Point2i coordinate outside signed 32-bit range".into())
}

impl Location {
    fn pair(x: i64, z: i64) -> Outcome<Self> {
        Ok(Self(coordinate(x)?, coordinate(z)?))
    }

    fn relative(self) -> Self {
        Self(self.0 & 31, self.1 & 31)
    }

    // The one-argument forms take either a point or a scalar for both axes.
    fn arithmetic(engine: &mut Engine, name: &str, op: fn(i32, i32) -> Outcome<i32>) {
        let apply = move |p: &mut Self, rhs: Self| -> Outcome<Self> {
            Ok(Self(op(p.0, rhs.0)?, op(p.1, rhs.1)?))
        };
        engine
            .register_fn(name, apply)
            .register_fn(name, move |p: &mut Self, n: i64| {
                let n = coordinate(n)?;
                apply(p, Self(n, n))
            })
            .register_fn(name, move |p: &mut Self, x: i64, z: i64| {
                apply(p, Self::pair(x, z)?)
            });
    }

    pub(super) fn register(engine: &mut Engine) {
        Self::arithmetic(engine, "add", |a, b| Ok(a.wrapping_add(b)));
        Self::arithmetic(engine, "sub", |a, b| Ok(a.wrapping_sub(b)));
        Self::arithmetic(engine, "mul", |a, b| Ok(a.wrapping_mul(b)));
        Self::arithmetic(engine, "div", |a, b| {
            if b == 0 {
                return Err("Point2i division by zero".into());
            }
            Ok(a.wrapping_div(b))
        });
        Self::arithmetic(engine, "mod", |a, b| {
            if b == 0 {
                return Err("Point2i remainder by zero".into());
            }
            Ok(a.wrapping_rem(b))
        });

        engine
            .register_type_with_name::<Self>("Point2i")
            .register_fn("Point2i", || Self(0, 0))
            .register_fn("Point2i", Self::pair)
            .register_get("x", |p: &mut Self| i64::from(p.0))
            .register_get("z", |p: &mut Self| i64::from(p.1))
            .register_fn("==", |a: Self, b: Self| a == b)
            .register_fn("!=", |a: Self, b: Self| a != b)
            .register_fn("equals", |p: &mut Self, b: Self| *p == b)
            .register_fn("clone", |p: &mut Self| *p)
            .register_fn("toString", |p: &mut Self| format!("<{}, {}>", p.0, p.1))
            .register_fn("hashCode", |p: &mut Self| {
                let hash = 31i32.wrapping_add(p.0).wrapping_mul(31).wrapping_add(p.1);
                i64::from(hash)
            })
            .register_fn("abs", |p: &mut Self| {
                Self(p.0.wrapping_abs(), p.1.wrapping_abs())
            })
            .register_fn("and", |p: &mut Self, n: i64| -> Outcome<Self> {
                let mask = coordinate(n)?;
                Ok(Self(p.0 & mask, p.1 & mask))
            })
            .register_fn("shiftRight", |p: &mut Self, n: i64| {
                Self(p.0.wrapping_shr(n as u32), p.1.wrapping_shr(n as u32))
            })
            .register_fn("shiftLeft", |p: &mut Self, n: i64| {
                Self(p.0.wrapping_shl(n as u32), p.1.wrapping_shl(n as u32))
            })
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
