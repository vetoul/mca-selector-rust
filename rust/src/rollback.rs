//! Split exports can expose completed layers before the last rename. Only
//! remove a layer on rollback if it is still the directory we published.
use crate::publish::move_directory;
use anyhow::{Result, ensure};
use same_file::Handle;
use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
};
use tempfile::TempDir;

#[derive(PartialEq)]
struct Snapshot {
    // Keep the original directory open so its identity cannot be recycled.
    directory: Handle,
    entries: u64,
}

impl Snapshot {
    fn read(path: &Path) -> Result<Self> {
        ensure!(fs::symlink_metadata(path)?.is_dir(), "Expected a layer");
        let directory = Handle::from_path(path)?;
        // Exported layers are flat. Check every entry, including files with
        // non-Anvil names. A change in enumeration order conservatively
        // preserves the layer. Memory stays constant even for many .mcc files.
        let mut entries = DefaultHasher::new();
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            ensure!(meta.is_file(), "Unexpected entry in exported layer");
            entry.file_name().hash(&mut entries);
            meta.len().hash(&mut entries);
            meta.modified()?.hash(&mut entries);
        }
        Ok(Self {
            directory,
            entries: entries.finish(),
        })
    }

    fn matches(&self, path: &Path) -> bool {
        Self::read(path).is_ok_and(|current| current == *self)
    }
}

pub(super) struct Layer {
    temp: TempDir,
    destination: PathBuf,
    original: Snapshot,
}

impl Layer {
    pub(super) fn prepare((temp, destination): (TempDir, PathBuf)) -> Result<Self> {
        let original = Snapshot::read(&temp.path().join("layer"))?;
        Ok(Self {
            temp,
            destination,
            original,
        })
    }

    pub(super) fn publish(&self) -> Result<()> {
        move_directory(&self.temp.path().join("layer"), &self.destination)
    }

    pub(super) fn complete(self) {
        // Only remove the empty parent. Never recurse through a reused name.
        let _ = fs::remove_dir(self.temp.keep());
    }

    /// On failure report the path the user needs to inspect.
    pub(super) fn rollback(self) -> Option<PathBuf> {
        let staged = self.temp.path().join("layer");
        if !self.original.matches(&self.destination)
            || move_directory(&self.destination, &staged).is_err()
        {
            let destination = self.destination.clone();
            self.complete();
            return Some(destination);
        }
        // The destination could have changed during a retry. Never drop a
        // temporary directory containing an unrecognized layer.
        if self.original.matches(&staged) {
            drop(self.original);
            return self.temp.close().err().map(|_| staged);
        }
        if move_directory(&staged, &self.destination).is_ok() {
            let destination = self.destination.clone();
            self.complete();
            Some(destination)
        } else {
            Some(self.temp.keep().join("layer"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reused_staging_path_is_never_cleaned_recursively() -> Result<()> {
        for rollback in [true, false] {
            let root = tempfile::tempdir()?;
            let temp = super::super::stage(root.path())?;
            let staged = temp.path().join("layer");
            let dest = root.path().join("region");
            fs::create_dir(&staged)?;
            let layer = Layer::prepare((temp, dest.clone()))?;
            layer.publish()?;
            fs::create_dir(&staged)?;
            fs::write(staged.join("other"), b"preserve")?;
            if rollback {
                assert_eq!(layer.rollback().as_deref(), Some(dest.as_path()));
            } else {
                layer.complete();
            }
            assert_eq!(fs::read(staged.join("other"))?, b"preserve");
            assert!(dest.is_dir());
        }
        Ok(())
    }

    #[test]
    fn rollback_keeps_new_files_changed_regions_and_replaced_folders() -> Result<()> {
        for change in ["extra", "edit", "replace", "empty"] {
            let root = tempfile::tempdir()?;
            let temp = super::super::stage(root.path())?;
            let staged = temp.path().join("layer");
            let dest = root.path().join("region");
            fs::create_dir(&staged)?;
            if change != "empty" {
                fs::write(staged.join("r.0.0.mca"), b"original")?;
            }
            let layer = Layer::prepare((temp, dest.clone()))?;
            layer.publish()?;
            match change {
                "extra" => fs::write(dest.join("extra.txt"), b"other")?,
                "edit" => fs::write(dest.join("r.0.0.mca"), b"changed")?,
                _ => {
                    fs::rename(&dest, root.path().join("moved"))?;
                    fs::create_dir(&dest)?;
                    if change == "replace" {
                        fs::write(dest.join("marker"), b"other")?;
                    }
                }
            }
            assert_eq!(layer.rollback().as_deref(), Some(dest.as_path()));
            match change {
                "extra" => assert_eq!(fs::read(dest.join("extra.txt"))?, b"other"),
                "edit" => assert_eq!(fs::read(dest.join("r.0.0.mca"))?, b"changed"),
                "replace" => assert_eq!(fs::read(dest.join("marker"))?, b"other"),
                _ => assert!(dest.is_dir()),
            }
        }
        Ok(())
    }
}
