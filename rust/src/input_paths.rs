//! Only explicitly redirected layers belong in the local history and clipboard.
//! Missing standard POI and entity folders are valid, missing overrides are errors.
use mca_selector::world::Overrides;
use std::path::PathBuf;

#[derive(
    Clone, Debug, Default, PartialEq, Eq, clap::Args, serde::Deserialize, serde::Serialize,
)]
pub(crate) struct InputPaths {
    /// Override the active dimension's terrain directory.
    #[arg(long, requires = "world")]
    pub region: Option<PathBuf>,
    /// Override the active dimension's POI directory.
    #[arg(long, requires = "world")]
    pub poi: Option<PathBuf>,
    /// Override the active dimension's entity directory.
    #[arg(long, requires = "world")]
    pub entities: Option<PathBuf>,
}

impl InputPaths {
    pub fn paths(&self) -> Overrides<'_> {
        Overrides {
            region: self.region.as_deref(),
            poi: self.poi.as_deref(),
            entities: self.entities.as_deref(),
        }
    }
}

#[cfg(feature = "desktop")]
impl InputPaths {
    pub fn custom(world: &mca_selector::world::World) -> bool {
        let changed = |path: &PathBuf, name: &str| {
            path.strip_prefix(&world.root).ok() != Some(std::path::Path::new(name))
        };
        changed(&world.layers.region, "region")
            || changed(&world.layers.poi, "poi")
            || changed(&world.layers.entities, "entities")
    }

    pub fn current(world: &mca_selector::world::World) -> Self {
        let paths = &world.layers;
        Self {
            region: (paths.region != world.root.join("region")).then(|| paths.region.clone()),
            poi: (paths.poi != world.root.join("poi")).then(|| paths.poi.clone()),
            entities: (paths.entities != world.root.join("entities"))
                .then(|| paths.entities.clone()),
        }
    }

    pub fn stored(&self) -> anyhow::Result<String> {
        if self.paths().any() {
            self.validate_absolute()?;
            Ok(serde_json::to_string(self)?)
        } else {
            Ok(String::new())
        }
    }

    pub fn parse(body: &str) -> anyhow::Result<Self> {
        if body.is_empty() {
            return Ok(Self::default());
        }
        anyhow::ensure!(
            body.len() <= 1_048_576,
            "Layer paths exceed the local storage limit"
        );
        let paths: Self = serde_json::from_str(body)?;
        paths.validate_absolute()?;
        Ok(paths)
    }

    fn validate_absolute(&self) -> anyhow::Result<()> {
        for path in [&self.region, &self.poi, &self.entities]
            .into_iter()
            .flatten()
        {
            anyhow::ensure!(path.is_absolute(), "Expected an absolute input directory");
        }
        Ok(())
    }
}
