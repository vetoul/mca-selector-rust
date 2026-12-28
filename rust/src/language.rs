//! Original MCA Selector 2.9 translation keys, in the order used by its
//! CLI. Source 88884a9b41dc834189eb90a872388fb226d77985, MIT, see
//! licenses/mca-selector.txt. Native-only controls use a separate table.
use anyhow::{Context, Result, ensure};
use std::{io::Write, path::Path};

#[derive(Clone, Copy, Debug)]
pub struct Language {
    pub code: &'static str,
    #[cfg(feature = "desktop")]
    pub name: &'static str,
    pub text: &'static str,
}

macro_rules! catalog {
    ($code:literal,$name:literal) => {
        Language {
            code: $code,
            #[cfg(feature = "desktop")]
            name: $name,
            text: include_str!(concat!("../data/lang/", $code, ".txt")),
        }
    };
}

pub const LANGUAGES: &[Language] = &[
    catalog!("en_GB", "English"),
    catalog!("cs_CZ", "Čeština"),
    catalog!("de_DE", "Deutsch"),
    catalog!("es_ES", "Español"),
    catalog!("fr_FR", "Français"),
    catalog!("hu_HU", "Magyar"),
    catalog!("it_IT", "Italiano"),
    catalog!("ja_JP", "日本語"),
    catalog!("ko_KR", "한국어"),
    catalog!("nl_NL", "Nederlands"),
    catalog!("pl_PL", "Polski"),
    catalog!("pt_BR", "Português (Brasil)"),
    catalog!("pt_PT", "Português (Portugal)"),
    catalog!("ru_RU", "Русский"),
    catalog!("sv_SE", "Svenska"),
    catalog!("tr_TR", "Türkçe"),
    catalog!("uk_UA", "Українська"),
    catalog!("zh_CN", "简体中文"),
    catalog!("zh_TW", "繁體中文"),
];

pub fn index(locale: &str) -> Result<usize> {
    let locale = locale.replace('-', "_");
    LANGUAGES
        .iter()
        .position(|lang| lang.code.eq_ignore_ascii_case(&locale))
        .with_context(|| {
            format!(
                "Unknown locale {locale}. Supported locales: {}",
                LANGUAGES
                    .iter()
                    .map(|l| l.code)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

impl Language {
    pub fn rows(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        self.text.lines().filter_map(|line| line.split_once(';'))
    }
}

pub fn print_keys(mut out: impl Write) -> Result<()> {
    for (key, _) in LANGUAGES[0].rows() {
        writeln!(out, "{key};")?;
    }
    Ok(())
}

pub fn print_missing(mut out: impl Write) -> Result<()> {
    for &lang in LANGUAGES {
        let table: std::collections::HashMap<_, _> = lang.rows().collect();
        let mut first = true;
        for (key, _) in LANGUAGES[0].rows() {
            if table.get(key).is_none_or(|s| s.is_empty()) {
                if first {
                    writeln!(out, "{}:", lang.code)?;
                    first = false;
                }
                writeln!(out, "  {key}")?;
            }
        }
    }
    Ok(())
}

#[path = "translation_import.rs"]
mod translation_import;
pub(crate) use translation_import::import;

fn publish(path: &Path, write: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    ensure!(
        !path.try_exists()?,
        "translation output must be a new folder"
    );
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let tmp = tempfile::tempdir_in(parent)?;
    write(tmp.path())?;
    mca_selector::publish_directory(tmp, path)
}

pub fn export(path: &Path) -> Result<()> {
    publish(path, |folder| {
        for lang in LANGUAGES {
            std::fs::write(folder.join(format!("{}.txt", lang.code)), lang.text)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogs_are_complete_ordered_and_unique() -> Result<()> {
        let keys = |lang: Language| lang.rows().map(|(key, _)| key).collect::<Vec<_>>();
        let reference = keys(LANGUAGES[0]);
        assert_eq!(reference.len(), 216);
        assert_eq!(
            reference
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            216
        );
        for (i, &language) in LANGUAGES.iter().enumerate() {
            assert_eq!(index(language.code)?, i);
            assert_eq!(keys(language), reference, "{}", language.code);
        }
        let mut missing = Vec::new();
        print_missing(&mut missing)?;
        assert!(missing.is_empty());
        assert!(index("../unknown").is_err());
        assert_eq!(index("zh-tw")?, index("zh_TW")?);
        Ok(())
    }
}
