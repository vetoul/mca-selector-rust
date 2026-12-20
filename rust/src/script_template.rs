//! Extract the entry points in MCA Selector's script editor templates.
//! Bodies are still compiled by Rhai. Unknown imports, callbacks and top-level
//! statements must fail instead of silently changing a script's meaning.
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
                "import net.querz.nbt.*" | "import net.querz.mcaselector.io.mca.ChunkData"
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
