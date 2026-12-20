//! Opt-in CLI timing log. Avoid logging source paths, command arguments,
//! script text, queries and chunk contents.
use anyhow::Result;
use std::{
    fs::{File, OpenOptions},
    io::Write,
    time::Instant,
};

pub struct Trace {
    file: Option<File>,
    started: Instant,
}

impl Trace {
    pub fn open(enabled: bool) -> Result<Self> {
        let file = if enabled {
            let path = mca_selector::tiles::cache_path()?.with_file_name("cli.log");
            let file = OpenOptions::new().append(true).create(true).open(&path)?;
            eprintln!("Debug log at {}", path.display());
            Some(file)
        } else {
            None
        };
        Ok(Self {
            file,
            started: Instant::now(),
        })
    }
    pub fn event(&self, text: std::fmt::Arguments<'_>) {
        if let Some(mut file) = self.file.as_ref() {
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
