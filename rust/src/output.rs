//! Stage every output next to its final destination. A split export can
//! span volumes, so finish and sync all layers before publishing any one.
use crate::{
    region::LAYERS,
    world::{Overrides, World},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};
use tempfile::TempDir;

pub(crate) struct Output {
    pub root: TempDir,
    destination: PathBuf,
    layers: [PathBuf; 3],
    external: Vec<(TempDir, PathBuf)>,
}

fn stage(parent: &Path) -> Result<TempDir> {
    Ok(tempfile::Builder::new()
        .prefix(".mca-stage-")
        .tempdir_in(parent)?)
}

fn publish(from: &Path, to: &Path) -> Result<()> {
    ensure!(
        !to.try_exists()?,
        "destination appeared during operation: {}",
        to.display()
    );
    fs::rename(from, to).with_context(|| format!("publishing {}", to.display()))
}

impl Output {
    pub fn new(world: &World, output: &Path, parent: &Path, paths: Overrides) -> Result<Self> {
        let root = stage(parent)?;
        let mut layers = LAYERS.map(|name| root.path().join(name));
        let mut external = Vec::new();
        if paths.any() {
            let main = std::path::absolute(output)?;
            let mut used: Vec<PathBuf> = Vec::new();
            for (i, name) in LAYERS.iter().enumerate() {
                let target = match paths.get(name) {
                    None => main.join(name),
                    Some(path) => std::path::absolute(path)?,
                };
                ensure!(
                    !target.try_exists()?,
                    "output {name} must be a new directory"
                );
                ensure!(
                    !target.components().any(|c| c == Component::ParentDir),
                    "unresolved output parent"
                );
                ensure!(
                    target != main
                        && !used
                            .iter()
                            .any(|p| p.starts_with(&target) || target.starts_with(p)),
                    "overlapping output layer directories"
                );
                if let Ok(rel) = target.strip_prefix(&main) {
                    ensure!(
                        rel.components().all(|c| matches!(c, Component::Normal(_))),
                        "invalid layer path"
                    );
                    layers[i] = root.path().join(rel);
                } else {
                    let parent = target
                        .parent()
                        .context("missing output parent")?
                        .canonicalize()?;
                    ensure!(
                        !world.contains(&parent),
                        "output {name} inside source world"
                    );
                    let temp = stage(&parent)?;
                    layers[i] = temp.path().join("layer");
                    external.push((temp, target.clone()));
                }
                used.push(target);
            }
        }
        Ok(Self {
            root,
            destination: output.to_owned(),
            layers,
            external,
        })
    }

    pub fn layer(&self, index: usize) -> &Path {
        &self.layers[index]
    }

    pub fn finish(self) -> Result<()> {
        let mut done = 0;
        let result = (|| {
            for (temp, dest) in &self.external {
                publish(&temp.path().join("layer"), dest)?;
                done += 1;
            }
            publish(self.root.path(), &self.destination)
        })();
        if let Err(error) = result {
            // Multi-volume publication cannot be a single filesystem
            // transaction. Restore published layers if a later rename fails.
            let mut remaining = Vec::new();
            for (temp, dest) in self.external[..done].iter().rev() {
                if fs::rename(dest, temp.path().join("layer")).is_err() {
                    remaining.push(dest.display().to_string());
                }
            }
            ensure!(
                remaining.is_empty(),
                "{error:#}. Could not roll back: {}",
                remaining.join(", ")
            );
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_appearing_at_commit_restores_other_split_layers() -> Result<()> {
        for conflict in ["second", "main"] {
            let tmp = tempfile::tempdir()?;
            let dir = tmp.path();
            fs::create_dir_all(dir.join("src/region"))?;
            let src = World::open(&dir.join("src"))?;
            let (first, second, main) = (dir.join("first"), dir.join("second"), dir.join("main"));
            let output = Output::new(
                &src,
                &main,
                dir,
                Overrides {
                    region: Some(&first),
                    poi: Some(&second),
                    entities: None,
                },
            )?;
            for i in 0..2 {
                fs::create_dir(output.layer(i))?;
                fs::write(output.layer(i).join("ours"), b"staged")?;
            }
            let arrived = dir.join(conflict);
            fs::create_dir(&arrived)?;
            fs::write(arrived.join("other"), b"preserve")?;
            assert!(output.finish().is_err());
            assert!(!first.exists());
            assert_eq!(fs::read(arrived.join("other"))?, b"preserve");
            assert!(!arrived.join("ours").exists());
            assert_eq!(second.exists(), conflict == "second");
            assert_eq!(main.exists(), conflict == "main");
        }
        Ok(())
    }
}
