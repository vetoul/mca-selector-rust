//! Keep command-line runs independent of the desktop preferences database.
use anyhow::Result;

#[derive(
    clap::Args, Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
pub(crate) struct Limits {
    /// Rayon workers (1–128). Defaults to automatic sizing.
    #[arg(long = "process-threads")]
    pub process: Option<usize>,
    /// Concurrent staged region file syncs (1–128). Defaults to 4.
    #[arg(long = "write-threads")]
    pub write: Option<usize>,
    /// Prepared region sources in the interactive viewer. Older preferences
    /// omit this field. It has no effect on command-line operations.
    #[arg(skip)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_loaded_files: Option<usize>,
}

impl Limits {
    pub fn validate(self) -> Result<Self> {
        for n in [self.process, self.write].into_iter().flatten() {
            anyhow::ensure!(
                (1..=128).contains(&n),
                "Thread counts must be between 1 and 128"
            );
        }
        anyhow::ensure!(
            self.max_loaded_files.is_none_or(|n| n <= 128),
            "File count must be between 0 and 128"
        );
        Ok(self)
    }
    pub fn writers(self) -> usize {
        self.write.unwrap_or(4)
    }
    #[cfg(feature = "desktop")]
    pub fn loaded_files(self) -> usize {
        self.max_loaded_files.unwrap_or(1)
    }
    #[cfg(feature = "desktop")]
    pub fn override_with(self, flags: Self) -> Self {
        Self {
            process: flags.process.or(self.process),
            write: flags.write.or(self.write),
            max_loaded_files: self.max_loaded_files,
        }
    }
    pub fn initialize(self) -> Result<()> {
        if let Some(n) = self.validate()?.process {
            rayon::ThreadPoolBuilder::new()
                .num_threads(n)
                .build_global()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn command_line_defaults_and_bounds() {
        let parse = |options: &[&str]| {
            crate::Args::try_parse_from(options)
                .unwrap()
                .threads
                .validate()
        };
        assert_eq!(parse(&["test"]).unwrap().writers(), 4);
        assert_eq!(
            parse(&["test", "--process-threads", "128", "--write-threads", "1"]).unwrap(),
            Limits {
                process: Some(128),
                write: Some(1),
                max_loaded_files: None,
            }
        );
        for flag in ["--process-threads", "--write-threads"] {
            for bad in ["0", "129"] {
                assert!(parse(&["test", flag, bad]).is_err());
            }
        }
    }
}
