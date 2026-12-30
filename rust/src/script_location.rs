//! Value-returning Point2i and Point3i operations used by Java chunk scripts.
//! Coordinates stay at Java int width, even when Rhai uses i64.
use super::{Chunk, Dynamic, Engine, Outcome};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Point<const N: usize>([i32; N]);

pub(super) type Location = Point<2>;
type Position = Point<3>;
type IntegerOp = fn(i32, i32) -> Outcome<i32>;
type FloatOp = fn(f32, f32) -> f32;

fn coordinate(n: i64) -> Outcome<i32> {
    n.try_into()
        .map_err(|_| "Point coordinate outside signed 32-bit range".into())
}

impl<const N: usize> Point<N> {
    fn combine(mut self, rhs: Self, op: IntegerOp) -> Outcome<Self> {
        for (a, b) in self.0.iter_mut().zip(rhs.0) {
            *a = op(*a, b)?;
        }
        Ok(self)
    }

    fn fraction(mut self, values: [Dynamic; N], op: FloatOp) -> Outcome<Self> {
        // Java picks the float overload for the entire call if any divisor
        // is fractional. Even the axes with integer arguments round via f32.
        for (a, b) in self.0.iter_mut().zip(values) {
            let b = if let Ok(n) = b.as_int() {
                coordinate(n)? as f32
            } else {
                b.as_float()
                    .map_err(|_| "Expected a numeric point divisor")? as f32
            };
            *a = op(*a as f32, b) as i32;
        }
        Ok(self)
    }

    fn register_common(engine: &mut Engine, class: &'static str) {
        engine
            .register_type_with_name::<Self>(class)
            .register_fn(class, || Self([0; N]))
            .register_get("x", |p: &mut Self| i64::from(p.0[0]))
            .register_get("z", |p: &mut Self| i64::from(p.0[N - 1]))
            .register_fn("getX", |p: &mut Self| i64::from(p.0[0]))
            .register_fn("getZ", |p: &mut Self| i64::from(p.0[N - 1]))
            .register_fn("==", |a: Self, b: Self| a == b)
            .register_fn("!=", |a: Self, b: Self| a != b)
            .register_fn("equals", |p: &mut Self, b: Self| *p == b)
            .register_fn("clone", |p: &mut Self| *p)
            .register_fn("hashCode", |p: &mut Self| {
                i64::from(
                    p.0.iter()
                        .fold(1i32, |h, &n| h.wrapping_mul(31).wrapping_add(n)),
                )
            })
            .register_fn("abs", |p: &mut Self| Self(p.0.map(i32::wrapping_abs)))
            .register_fn("and", |p: &mut Self, n: i64| -> Outcome<Self> {
                let mask = coordinate(n)?;
                Ok(Self(p.0.map(|v| v & mask)))
            })
            .register_fn("shiftRight", |p: &mut Self, n: i64| {
                Self(p.0.map(|v| v.wrapping_shr(n as u32)))
            })
            .register_fn("shiftLeft", |p: &mut Self, n: i64| {
                Self(p.0.map(|v| v.wrapping_shl(n as u32)))
            });

        // Chunk and region conversions affect only the horizontal plane.
        for (smaller, larger, shift) in [
            ("chunkToBlock", "blockToChunk", 4),
            ("regionToChunk", "chunkToRegion", 5),
            ("regionToBlock", "blockToRegion", 9),
        ] {
            engine.register_fn(smaller, move |p: &mut Self| {
                let mut result = *p;
                result.0[0] <<= shift;
                result.0[N - 1] <<= shift;
                result
            });
            engine.register_fn(larger, move |p: &mut Self| {
                let mut result = *p;
                result.0[0] >>= shift;
                result.0[N - 1] >>= shift;
                result
            });
        }
    }
}

impl Location {
    pub(super) fn new(x: i32, z: i32) -> Self {
        Self([x, z])
    }

    fn pair(x: i64, z: i64) -> Outcome<Self> {
        Ok(Self([coordinate(x)?, coordinate(z)?]))
    }

    fn register_horizontal(engine: &mut Engine) {
        Self::register_common(engine, "Point2i");
        engine
            .register_fn("Point2i", Self::pair)
            .register_fn("toString", |p: &mut Self| {
                format!("<{}, {}>", p.0[0], p.0[1])
            })
            .register_fn("location", |data: &mut Chunk| data.location)
            .register_fn("asLong", |p: &mut Self| {
                (i64::from(p.0[0]) << 32) | i64::from(p.0[1] as u32)
            })
            .register_fn("asRelativeChunk", |p: &mut Self| Self(p.0.map(|n| n & 31)))
            .register_fn("asChunkIndex", |p: &mut Self| {
                i64::from((p.0[1] & 31) * 32 + (p.0[0] & 31))
            })
            .register_fn("toPoint3i", |p: &mut Self| Point([p.0[0], 0, p.0[1]]))
            .register_fn("toPoint3i", |p: &mut Self, y: i64| -> Outcome<Position> {
                Ok(Point([p.0[0], coordinate(y)?, p.0[1]]))
            });
    }
}

impl Position {
    fn triple(x: i64, y: i64, z: i64) -> Outcome<Self> {
        Ok(Self([coordinate(x)?, coordinate(y)?, coordinate(z)?]))
    }

    fn register_vertical(engine: &mut Engine) {
        Self::register_common(engine, "Point3i");
        engine
            .register_fn("Point3i", Self::triple)
            .register_get("y", |p: &mut Self| i64::from(p.0[1]))
            .register_fn("getY", |p: &mut Self| i64::from(p.0[1]))
            .register_fn("toString", |p: &mut Self| {
                let [x, y, z] = p.0;
                format!("<{x}, {y}, {z}>")
            })
            .register_fn("toPoint2i", |p: &mut Self| Location::new(p.0[0], p.0[2]))
            .register_fn("sectionToBlock", |p: &mut Self| Self(p.0.map(|v| v << 4)))
            .register_fn("blockToSection", |p: &mut Self| Self(p.0.map(|v| v >> 4)));
    }
}

fn arithmetic(engine: &mut Engine, name: &str, op: IntegerOp) {
    engine
        .register_fn(name, move |p: &mut Location, v: Location| p.combine(v, op))
        .register_fn(name, move |p: &mut Location, a: i64| {
            p.combine(Point([coordinate(a)?; 2]), op)
        })
        .register_fn(name, move |p: &mut Location, x: i64, z: i64| {
            p.combine(Location::pair(x, z)?, op)
        })
        .register_fn(name, move |p: &mut Position, v: Position| p.combine(v, op))
        .register_fn(name, move |p: &mut Position, a: i64| {
            p.combine(Point([coordinate(a)?; 3]), op)
        })
        .register_fn(name, move |p: &mut Position, x: i64, y: i64, z: i64| {
            p.combine(Position::triple(x, y, z)?, op)
        });
}

fn fractional(engine: &mut Engine, name: &str, op: FloatOp) {
    // Exact integer signatures take priority over the mixed-argument fallback.
    engine
        .register_fn(name, move |p: &mut Location, n: f64| {
            Point(p.0.map(|v| op(v as f32, n as f32) as i32))
        })
        .register_fn(name, move |p: &mut Location, x: Dynamic, z: Dynamic| {
            p.fraction([x, z], op)
        })
        .register_fn(name, move |p: &mut Position, n: f64| {
            Point(p.0.map(|v| op(v as f32, n as f32) as i32))
        })
        .register_fn(
            name,
            move |p: &mut Position, x: Dynamic, y: Dynamic, z: Dynamic| p.fraction([x, y, z], op),
        );
}

pub(super) fn register(engine: &mut Engine) {
    Location::register_horizontal(engine);
    Position::register_vertical(engine);
    arithmetic(engine, "add", |a, b| Ok(a.wrapping_add(b)));
    arithmetic(engine, "sub", |a, b| Ok(a.wrapping_sub(b)));
    arithmetic(engine, "mul", |a, b| Ok(a.wrapping_mul(b)));
    arithmetic(engine, "div", |a, b| {
        if b == 0 {
            return Err("Point division by zero".into());
        }
        Ok(a.wrapping_div(b))
    });
    arithmetic(engine, "mod", |a, b| {
        if b == 0 {
            return Err("Point remainder by zero".into());
        }
        Ok(a.wrapping_rem(b))
    });
    fractional(engine, "div", |a, b| a / b);
    fractional(engine, "mod", |a, b| a % b);
}
