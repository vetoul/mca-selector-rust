//! Opt-in timing log. Avoid logging source paths, command arguments,
//! script text, queries and chunk contents.
use anyhow::Result;
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
};

#[derive(Clone)]
pub struct Trace {
    // A pending filter or frame callback can still hold a clone after
    // the user disables logging. Close all of them at the same time.
    file: Arc<Mutex<Option<File>>>,
    started: Instant,
}

impl Trace {
    pub fn path() -> Result<PathBuf> {
        Ok(mca_selector::tiles::cache_path()?.with_file_name("cli.log"))
    }

    pub fn open(enabled: bool) -> Result<Self> {
        let file = if enabled {
            let path = Self::path()?;
            let file = OpenOptions::new().append(true).create(true).open(&path)?;
            eprintln!("Debug log at {}", path.display());
            Some(file)
        } else {
            None
        };
        Ok(Self::new(file))
    }

    fn new(file: Option<File>) -> Self {
        Self {
            file: Arc::new(Mutex::new(file)),
            started: Instant::now(),
        }
    }

    #[cfg(feature = "desktop")]
    pub fn enabled(&self) -> bool {
        self.file.lock().is_ok_and(|file| file.is_some())
    }

    #[cfg(feature = "desktop")]
    pub fn close(&self) {
        if let Ok(mut file) = self.file.lock() {
            *file = None;
        }
    }

    pub fn event(&self, text: std::fmt::Arguments<'_>) {
        if let Ok(mut handle) = self.file.lock()
            && let Some(file) = handle.as_mut()
        {
            let line = format!(
                "{} pid={} +{:.3}ms {text}\n",
                jiff::Timestamp::now(),
                std::process::id(),
                self.started.elapsed().as_secs_f64() * 1000.
            );
            if let Err(e) = file.write_all(line.as_bytes()) {
                eprintln!("Cannot write timing log: {e}");
            }
        }
    }
}

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;

    #[test]
    fn closing_a_log_disables_pending_callbacks() -> Result<()> {
        let output = tempfile::NamedTempFile::new()?;
        let log = Trace::new(Some(output.reopen()?));
        let callback = log.clone();
        callback.event(format_args!("before"));
        log.close();
        assert!(!callback.enabled());
        callback.event(format_args!("after"));
        let text = std::fs::read_to_string(output.path())?;
        assert!(text.ends_with("before\n"));
        assert_eq!(text.lines().count(), 1);
        Ok(())
    }
}
