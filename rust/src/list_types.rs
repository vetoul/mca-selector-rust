//! Track the wire location of typed empty lists through one editor change.
//! Key moves, list index changes and clipboard inserts must keep the
//! declared element type with its original subtree.
use super::Step;
use anyhow::{Context, Result, bail};
use fastnbt::Value;

pub(crate) enum Destination {
    Key(Vec<u8>),
    Index(usize),
}

impl Destination {
    fn step(&self) -> Step<'_> {
        match self {
            Self::Key(key) => Step::Key(key),
            Self::Index(i) => Step::Index(*i),
        }
    }
}

pub(crate) enum IndexEdit {
    Insert,
    Remove,
    Swap(usize),
    Move(usize),
}

pub(crate) enum ListEdit<'p> {
    Unchanged,
    Records(&'p super::Records, bool),
    Entries {
        parent: &'p [String],
        from: usize,
        edit: IndexEdit,
    },
    Graft {
        source: &'p [String],
        target: Vec<Destination>,
    },
    Relocate {
        source: &'p [String],
        target: Vec<Destination>,
    },
    Keys {
        parent: &'p [String],
        from: Vec<Vec<u8>>,
        to: Vec<Vec<u8>>,
    },
}

fn matches(path: &[Step<'_>], parent: &[String]) -> bool {
    path.len() >= parent.len()
        && path.iter().zip(parent).all(|(step, key)| match step {
            Step::Key(raw) => *raw == cesu8::to_java_cesu8(key).as_ref(),
            Step::Index(i) => key.parse::<usize>() == Ok(*i),
        })
}

impl<'p> ListEdit<'p> {
    pub(crate) fn keys(parent: &'p [String], from: &[&str], to: &[&str]) -> Self {
        let encode = |names: &[&str]| {
            names
                .iter()
                .map(|s| cesu8::to_java_cesu8(s).into_owned())
                .collect()
        };
        Self::Keys {
            parent,
            from: encode(from),
            to: encode(to),
        }
    }

    /// Keep only lists under source and place them under the new path.
    pub(crate) fn graft(source: &'p [String], root: &Value, path: &[String]) -> Result<Self> {
        Ok(Self::Graft {
            source,
            target: Self::destination(root, path)?,
        })
    }

    pub(crate) fn relocate(source: &'p [String], root: &Value, path: &[String]) -> Result<Self> {
        Ok(Self::Relocate {
            source,
            target: Self::destination(root, path)?,
        })
    }

    /// Resolve in the edited tree. A compound key "0" differs from a list index 0.
    fn destination(root: &Value, path: &[String]) -> Result<Vec<Destination>> {
        let mut node = root;
        let mut target = Vec::with_capacity(path.len());
        for key in path {
            node = match node {
                Value::Compound(map) => {
                    target.push(Destination::Key(cesu8::to_java_cesu8(key).into_owned()));
                    map.get(key).context("missing destination tag")?
                }
                Value::List(list) => {
                    let index: usize = key.parse()?;
                    target.push(Destination::Index(index));
                    list.get(index).context("missing destination list entry")?
                }
                _ => bail!("invalid path to destination container"),
            };
        }
        Ok(target)
    }

    pub(super) fn inserts_at(&self, path: &[Step<'_>]) -> bool {
        if let Self::Relocate { target, .. } = self {
            return matches!(target.split_last(), Some((Destination::Index(_), parent))
                if path.iter().copied().eq(parent.iter().map(Destination::step)));
        }
        matches!(self, Self::Entries{parent,edit:IndexEdit::Insert,..}
            if parent.len()==path.len() && matches(path,parent))
    }

    pub(super) fn empties(&self, path: &[Step<'_>]) -> bool {
        if let Self::Relocate { source, .. } = self {
            return source.len() == path.len() + 1 && matches(path, &source[..path.len()]);
        }
        if let Self::Records(records, _) = self {
            return records.list_root(path);
        }
        matches!(self, Self::Entries{parent,edit:IndexEdit::Remove,..}
            if parent.len()==path.len() && matches(path,parent))
    }

    /// Return false for metadata below a removed element. New key bytes
    /// borrow from the edit until the output has been patched.
    pub(super) fn remap<'a>(&'a self, path: &mut Vec<Step<'a>>) -> bool {
        match self {
            Self::Unchanged => {}
            Self::Graft { source, target } | Self::Relocate { source, target } => {
                if matches(path, source) {
                    path.splice(..source.len(), target.iter().map(Destination::step));
                } else if matches!(self, Self::Graft { .. }) {
                    return false;
                } else if let Some((key, parent)) = source.split_last()
                    && matches(path, parent)
                    && let Some(Step::Index(i)) = path.get_mut(parent.len())
                    && let Ok(removed) = key.parse::<usize>()
                    && *i > removed
                {
                    // A later sibling (possibly the destination itself) shifted left.
                    *i -= 1;
                }
            }
            Self::Records(records, incoming) => return records.remap(path, *incoming),
            Self::Keys { parent, from, to } if matches(path, parent) => {
                if path[parent.len()..]
                    .iter()
                    .copied()
                    .take(from.len())
                    .eq(from.iter().map(|s| Step::Key(s)))
                {
                    path.splice(
                        parent.len()..parent.len() + from.len(),
                        to.iter().map(|s| Step::Key(s)),
                    );
                }
            }
            Self::Entries { parent, from, edit } if matches(path, parent) => {
                let Some(Step::Index(index)) = path.get_mut(parent.len()) else {
                    return true;
                };
                let from = *from;
                *index = match *edit {
                    IndexEdit::Insert if *index >= from => *index + 1,
                    IndexEdit::Remove if *index == from => return false,
                    IndexEdit::Remove if *index > from => *index - 1,
                    IndexEdit::Move(to) | IndexEdit::Swap(to) if *index == from => to,
                    IndexEdit::Swap(to) if *index == to => from,
                    IndexEdit::Move(to) if from < *index && *index <= to => *index - 1,
                    IndexEdit::Move(to) if to <= *index && *index < from => *index + 1,
                    _ => *index,
                };
            }
            _ => {}
        }
        true
    }
}
