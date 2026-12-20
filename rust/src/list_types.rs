//! Track the wire location of typed empty lists through one editor change.
//! Only a subtree move changes key names. Reordering touches one list index
//! and leaves the rest of the path, including nested indices, untouched.
use super::Step;

pub(crate) enum IndexEdit {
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

    pub(super) fn empties(&self, path: &[Step<'_>]) -> bool {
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
