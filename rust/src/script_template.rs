//! Extract the entry points in MCA Selector's script editor templates.
//! Bodies are still compiled by Rhai. Unknown imports, callbacks and top-level
//! statements must fail instead of silently changing a script's meaning.
use super::ScriptFields;
use anyhow::{Context, Result, bail, ensure};

pub(super) struct Template<'a> {
    pub body: &'a str,
    pub region: Option<&'a str>,
}

/// Ignore comments between declarations, but keep function bodies verbatim.
fn skip(mut s: &str) -> Result<&str> {
    loop {
        s = s.trim_start();
        if let Some(comment) = s.strip_prefix("//") {
            s = comment.split_once('\n').map_or("", |(_, tail)| tail);
        } else if let Some(comment) = s.strip_prefix("/*") {
            s = comment
                .split_once("*/")
                .context("Unclosed script comment")?
                .1;
        } else {
            return Ok(s);
        }
    }
}

fn block(input: &str) -> Result<(&str, &str)> {
    let body = skip(input)?
        .strip_prefix('{')
        .context("Expected script function body")?;
    // Scan only ASCII delimiters. Every split below is on a UTF-8 boundary.
    let bytes = body.as_bytes();
    let mut offset = 0;
    let mut braces = 1;
    let mut quote = None;
    while let Some(&c) = bytes.get(offset) {
        if let Some(q) = quote {
            if c == b'\\' {
                offset += 1;
            } else if c == q {
                quote = None;
            }
        } else {
            match c {
                b'/' if matches!(bytes.get(offset + 1), Some(b'/' | b'*')) => {
                    offset = body.len() - skip(&body[offset..])?.len();
                    continue;
                }
                b'"' | b'\'' | b'`' => quote = Some(c),
                b'{' => braces += 1,
                b'}' => {
                    braces -= 1;
                    if braces == 0 {
                        return Ok((body[..offset].trim(), &body[offset + 1..]));
                    }
                }
                _ => {}
            }
        }
        offset += 1;
    }
    bail!("Unclosed script function")
}

const FILTER: &str = "boolean filter(ChunkData data)";
const APPLY: &str = "void apply(ChunkData data)";
const GET: &str = "int get(ChunkData data)";
const REGION: &str = "boolean matchesRegion(int x, int z)";
const BEFORE: &str = "void before()";
const AFTER: &str = "void after()";

#[derive(Clone, Copy)]
pub(crate) enum Purpose {
    Filter,
    Change,
}

pub(super) fn parse(text: &str, purpose: Option<Purpose>) -> Result<Template<'_>> {
    let mut input = skip(text)?;
    while input.starts_with("import ") {
        let (line, tail) = input
            .split_once([';', '\n'])
            .context("Expected a terminated import")?;
        ensure!(
            matches!(
                line.trim(),
                "import net.querz.nbt.*"
                    | "import net.querz.mcaselector.io.mca.ChunkData"
                    | "import net.querz.mcaselector.util.point.Point2i"
                    | "import net.querz.mcaselector.util.point.Point3i"
                    | "import net.querz.mcaselector.util.point.*"
            ),
            "Unsupported script import"
        );
        input = skip(tail)?;
    }
    let mut body = None;
    let mut region = None;
    let mut wrapped = false;
    let mut hooks = [false; 2];
    while !input.is_empty() {
        let Some(header) = [FILTER, APPLY, GET, REGION, BEFORE, AFTER]
            .into_iter()
            .find(|name| input.starts_with(name))
        else {
            ensure!(!wrapped, "Unsupported declaration in script template");
            return Ok(Template {
                body: input,
                region: None,
            });
        };
        wrapped = true;
        let (code, tail) = block(&input[header.len()..])?;
        match header {
            BEFORE | AFTER => {
                let seen = &mut hooks[usize::from(header == AFTER)];
                ensure!(!*seen, "Duplicate {header}");
                *seen = true;
                ensure!(
                    skip(code)?.is_empty(),
                    "Only empty {header} hooks are supported"
                );
            }
            REGION => {
                ensure!(
                    purpose.is_some(),
                    "matchesRegion requires a standalone filter or change script"
                );
                ensure!(!skip(code)?.is_empty(), "Empty matchesRegion function");
                ensure!(
                    region.replace(code).is_none(),
                    "Duplicate matchesRegion function"
                );
            }
            _ => {
                match purpose {
                    Some(Purpose::Filter) => ensure!(header == FILTER, "Expected {FILTER}"),
                    Some(Purpose::Change) => ensure!(header == APPLY, "Expected {APPLY}"),
                    None => {}
                }
                ensure!(!skip(code)?.is_empty(), "Empty script body");
                ensure!(
                    body.replace(code).is_none(),
                    "Expected one script entry point"
                );
            }
        }
        input = skip(tail)?;
    }
    Ok(Template {
        body: body.context("Missing script entry point")?,
        region,
    })
}

pub(super) struct NativeBody {
    pub text: String,
    pub layers: [bool; 3],
    pub fields: Option<ScriptFields>,
    pub validate_only: bool,
    pub reads_position: bool,
}

// Keep this allowlist conservative. The only NBT handles returned to
// these scripts are compounds and scalar tags. Generic getters, dynamic
// dispatch, and list or array access all require the complete tree.
fn field_word(name: &str) -> bool {
    matches!(
        name,
        "x" | "z"
            | "if"
            | "else"
            | "return"
            | "true"
            | "false"
            | "null"
            | "data"
            | "region"
            | "entities"
            | "poi"
            | "getData"
            | "selected"
            | "location"
            | "getX"
            | "getY"
            | "Point3i"
            | "toPoint2i"
            | "toPoint3i"
            | "blockToSection"
            | "sectionToBlock"
            | "getZ"
            | "asByte"
            | "asShort"
            | "asInt"
            | "asLong"
            | "asFloat"
            | "asDouble"
            | "getValue"
            | "containsNumber"
            | "asRelativeChunk"
            | "asChunkIndex"
            | "chunkToBlock"
            | "blockToChunk"
            | "chunkToRegion"
            | "regionToChunk"
            | "blockToRegion"
            | "regionToBlock"
            | "Point2i"
            | "add"
            | "sub"
            | "mul"
            | "div"
            | "mod"
            | "and"
            | "abs"
            | "shiftLeft"
            | "shiftRight"
            | "equals"
    ) || super::access::type_word(name)
        || super::access::scalar_getter(name)
        || name.bytes().all(|b| b.is_ascii_digit() || b == b'_')
}

/// Record layer references while translating tokens. A key such as
/// "block_entities" or a commented-out expression is not a sidecar read.
pub(super) fn native_body(body: &str) -> Result<NativeBody> {
    let mut layers = [false; 3];
    let mut reads_position = false;
    // Leave nested block comments, escapes and interpolated strings to Rhai.
    let simple_tokens = !body.contains("/*") && !body.contains(['#', '\\', '`', '\'']);
    let mut fields = simple_tokens.then(ScriptFields::default);
    let mut locals = std::collections::HashSet::new();
    let mut after_dot = false;
    fn word(input: &str) -> &str {
        let n = input
            .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$')))
            .unwrap_or(input.len());
        &input[..n]
    }
    // Groovy's F suffix selects a single-precision literal. Promote that
    // rounded value to Rhai's f64, keeping 2f distinct from the integer 2.
    static FLOAT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^([0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)[fF](?-u:\b)").unwrap()
    });
    let mut output = String::with_capacity(body.len());
    let mut rest = body;
    while !rest.is_empty() {
        let next = skip(rest)?;
        output.push_str(&rest[..rest.len() - next.len()]);
        rest = next;
        let Some(c) = rest.chars().next() else { break };
        let member = std::mem::replace(&mut after_dot, c == '.');
        if matches!(c, '"' | '\'' | '\x60') {
            let mut it = rest[1..].char_indices();
            let mut end = rest.len();
            while let Some((i, inner)) = it.next() {
                if inner == '\\' {
                    it.next();
                } else if inner == c {
                    end = i + 2;
                    break;
                }
            }
            // Rhai backticks can interpolate arbitrary expressions.
            if c == '\x60' && rest[..end].contains("${") {
                layers.fill(true);
            }
            output.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        if c.is_ascii_digit()
            && let Some(caps) = FLOAT.captures(rest)
        {
            let value = caps[1].parse::<f32>()?;
            ensure!(value.is_finite(), "Float literal outside the finite range");
            output.push_str(&format!("{:?}", f64::from(value)));
            rest = &rest[caps[0].len()..];
            continue;
        }
        let name = word(rest);
        if name.is_empty() {
            output.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        reads_position |= matches!(name, "x" | "z" | "location");
        if let Some(i) = super::LAYERS.iter().position(|&layer| layer == name) {
            layers[i] = true;
        } else if matches!(name, "Fn" | "call" | "curry") {
            // A dynamically chosen method may access any layer of data.
            layers.fill(true);
        }
        rest = &rest[name.len()..];
        let next = rest.trim_start();
        let after = word(next);
        if let Some(plan) = &mut fields {
            // A variable named "getList" must never authorize a getList()
            // call, even with whitespace or comments around the dot.
            if matches!(
                name,
                "getCompound" | "getCompoundTag" | "getCompoundOrDefault"
            ) {
                plan.nested = true;
            } else if matches!(name, "containsKey" | "contains" | "size" | "isEmpty") {
                plan.keys = true;
            } else if !member
                && matches!(name, "let" | "var" | "def")
                && !after.is_empty()
                && next[after.len()..].trim_start().starts_with('=')
            {
                locals.insert(after);
            } else if !(field_word(name)
                || (!member && locals.contains(name) && !skip(rest)?.starts_with('(')))
            {
                fields = None;
            }
        }
        let class = |s: &str| {
            matches!(
                s,
                "StringTag"
                    | "ByteTag"
                    | "ShortTag"
                    | "IntTag"
                    | "LongTag"
                    | "FloatTag"
                    | "DoubleTag"
            )
        };
        match name {
            "var" | "def" | "Point2i" | "Point3i"
                if !after.is_empty() && next[after.len()..].trim_start().starts_with('=') =>
            {
                output.push_str("let")
            }
            "null" => output.push_str("()"),
            "new"
                if (class(after) || matches!(after, "Point2i" | "Point3i"))
                    && next[after.len()..].trim_start().starts_with('(') => {}
            t if class(t)
                && rest
                    .strip_prefix(".valueOf")
                    .is_some_and(|tail| tail.trim_start().starts_with('(')) =>
            {
                output.push_str(t);
                rest = &rest[".valueOf".len()..];
            }
            _ => output.push_str(name),
        }
    }
    Ok(NativeBody {
        text: output,
        // Do not project terrain away if the token scan is ambiguous.
        validate_only: simple_tokens && !layers[0],
        layers,
        fields,
        reads_position,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_can_be_discarded_only_when_inaccessible() -> Result<()> {
        for body in [
            "def center = data.location().chunkToBlock().add(8); center.getZ() > 3",
            r#"entities.getInt("region") == 7"#,
            "data.selected()",
            "// region\nx < 0",
        ] {
            assert!(native_body(body)?.validate_only, "{body}");
        }
        for body in [
            "region",
            "data.region()",
            "let r = data; r.region()",
            r#"Fn("region").call(data)"#,
            "data /* comment */ .region()",
            "`${region.size()}`",
            "/* nested /* comment */ */ x < 0",
        ] {
            assert!(!native_body(body)?.validate_only, "{body}");
        }
        Ok(())
    }

    #[test]
    fn scalar_projection_rejects_calls_that_can_inspect_skipped_tags() -> Result<()> {
        for body in [
            r#"return data.region().getData().getLong("InhabitedTime") < 1200"#,
            r#"region.getLongOrDefault("sections", -1) == -1"#,
            r#"x + z - entities.getInt("offset") + poi.getByte("count")"#,
            r#"region.getString("getList") == "region""#,
            "data.location().chunkToBlock().add(8).sub(32, 16).abs().getX() <= 64",
        ] {
            assert!(native_body(body)?.fields.is_some(), "{body}");
        }
        for body in [
            "let size = 1; region.size() == size",
            "def size = 1; region. // check\n size() == size",
            "let n = 1; size // check\n (region) == n",
            r#"let a = region.getCompound("Level"); a.containsKey("Sections")"#,
            r#"region.contains("sections", Tag.Type.LIST)"#,
            r#"region.containsKey("sections")"#,
            "data.region().getData().size()",
            "let r = region; r.isEmpty()",
        ] {
            assert!(
                native_body(body)?.fields.is_some_and(|plan| plan.keys),
                "{body}"
            );
        }
        for body in [
            r#"let getList = 1; region.getList("sections").size() == getList"#,
            "def getList = 1; region. // check\n getList(\"sections\").size() == getList",
            "let getList = 1; getList // check\n (region, \"sections\").size() == getList",
            r#"region.get("key").getValue()"#,
            r#"region.getOrDefault("sections", region).isEmpty()"#,
            r#"region.getByteArrayTag("b")?.size()"#,
            r#"region.getLongArray("data")[0]"#,
            r#"region.containsKey("data") && region.getList("data").isEmpty()"#,
            r#"Fn("getList").call(region, "sections")"#,
            r#"`${region.size()}`"#,
            r#"region.getListTag("sections")"#,
        ] {
            assert!(native_body(body)?.fields.is_none(), "{body}");
        }
        Ok(())
    }

    #[test]
    fn typed_compound_reads_work_through_aliases() -> Result<()> {
        for body in [
            r#"region.getCompound("Level").getLong("InhabitedTime")"#,
            r#"def root = data.region().getData(); def level = root.getCompoundTag("Level");
               return level != null && level.getLong("InhabitedTime") >= 900;"#,
            r#"var a = poi.getCompound("Sections"); a.getCompound("2").getBoolean("Valid")"#,
            r#"let r = region.getCompoundOrDefault("Level", region); r.getInt("xPos") == x"#,
        ] {
            let native = native_body(body)?;
            assert!(native.fields.is_some_and(|plan| plan.nested), "{body}");
        }
        Ok(())
    }

    #[test]
    fn layer_access_uses_tokens_and_handles_indirect_calls() -> Result<()> {
        for (body, layers) in [
            (
                r#"region.getList("block_entities") // poi"#,
                [true, false, false],
            ),
            (
                "let points = 1; /* region */ data.entities()",
                [false, true, false],
            ),
            ("poi?.getData()?.size()", [false, false, true]),
            (r#"Fn("poi").call(data)"#, [true; 3]),
            ("`${poi?.size()}`", [true; 3]),
        ] {
            assert_eq!(native_body(body)?.layers, layers, "{body}");
        }
        Ok(())
    }

    #[test]
    fn groovy_bindings_and_constructors_never_change_literals_or_comments() -> Result<()> {
        let src = r#"// new StringTag("null")
var a = "var a = null; \"def b = new LongTag(1)\"";
def café = new StringTag(a); /* def text = null */
let default_tag = StringTag.valueOf(a);
return café != null;"#;
        assert_eq!(
            native_body(src)?.text,
            r#"// new StringTag("null")
let a = "var a = null; \"def b = new LongTag(1)\"";
let café =  StringTag(a); /* def text = null */
let default_tag = StringTag(a);
return café != ();"#
        );
        assert_eq!(
            native_body("let var=1; var == 1")?.text,
            "let var=1; var == 1"
        );
        assert_eq!(native_body("new File(name)")?.text, "new File(name)");
        Ok(())
    }
}
