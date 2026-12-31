//! Terrain directories explicitly opened without an enclosing save.
//! Keep the input path distinct from the conventional region/ of a world.
use super::*;

impl World {
    /// Reserved history key outside the Minecraft dimension name syntax.
    pub const TERRAIN_ONLY: &'static str = "@terrain";

    /// Open just the terrain stored directly in a nonstandard folder. The
    /// folder is also the outer boundary for output and input validation.
    pub fn open_terrain(path: &Path, progress: &Progress) -> Result<Self> {
        check_open(progress)?;
        let dir = path
            .canonicalize()
            .with_context(|| WorldPathError::Inaccessible(path.to_owned()))?;
        WorldFiles::terrain(dir, progress)?.index_tracked(progress)
    }

    /// A bare directory named "region" need not belong to the surrounding
    /// folder. Only an actual save or one of its dimensions identifies it.
    pub fn has_terrain_parent(dir: &Path) -> Result<bool> {
        if dir.file_name().is_none_or(|n| n != "region") {
            return Ok(false);
        }
        let canonical = dir.canonicalize()?;
        Ok(canonical.file_name().is_some_and(|n| n == "region")
            && canonical.parent().is_some_and(|base| {
                base.join("level.dat").is_file() || standalone_id(base).is_some()
            }))
    }

    pub fn is_terrain_only(&self) -> bool {
        // Normal layer overrides cannot contain their own world.
        self.base == self.layers.region && self.root == self.base
    }
}

pub(super) fn check_folder(dir: &Path) -> Result<()> {
    let auxiliary = dir
        .file_name()
        .is_none_or(|n| n.eq_ignore_ascii_case("poi") || n.eq_ignore_ascii_case("entities"));
    ensure!(
        dir.is_dir() && !auxiliary,
        WorldPathError::NoRegions(dir.to_owned())
    );
    // The standard sidecar paths must remain absent. Never treat an
    // ordinary world or its nested layers as a folder of loose files.
    for name in [
        "level.dat",
        "region",
        "entities",
        "poi",
        "dimensions",
        "DIM-1",
        "DIM1",
    ] {
        match fs::symlink_metadata(dir.join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
            Ok(_) => anyhow::bail!(WorldPathError::NoRegions(dir.to_owned())),
        }
    }
    Ok(())
}

impl WorldFiles {
    pub(super) fn terrain(base: PathBuf, progress: &Progress) -> Result<Self> {
        check_open(progress)?;
        check_folder(&base)?;
        let layers = Layers {
            region: base.clone(),
            ..Layers::standard(&base)
        };
        let revision = Revision::read(&base, &layers, &|| check_open(progress))?;
        check_folder(&base)?;
        ensure!(
            revision.terrain().next().is_some(),
            WorldPathError::NoRegions(base)
        );
        Ok(Self {
            root: base.clone(),
            dimensions: vec![("minecraft:overworld".into(), base.clone())],
            dimension: 0,
            layers,
            revision,
            base,
        })
    }
}
