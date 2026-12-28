//! Import Java translation batches without replacing a source checkout.
//! The 2.9 print commands keep their original 216 keys. The importer adds
//! the five newer entries from Querz/mcaselector 399704b5 (MIT, see credits).
use super::{LANGUAGES, index};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::Write,
    path::Path,
};

fn catalog(locale: usize) -> Vec<(&'static str, &'static str)> {
    let mut rows: Vec<_> = LANGUAGES[locale].rows().collect();
    for line in include_str!("../data/translation_additions.tsv")
        .lines()
        .skip(1)
    {
        let mut columns = line.split('\t');
        let after = columns.next().unwrap();
        let key = columns.next().unwrap();
        let value = columns.nth(locale).unwrap();
        let pos = rows.iter().position(|&(name, _)| name == after).unwrap();
        rows.insert(pos + 1, (key, value));
    }
    rows
}

type Updates<'a> = BTreeMap<usize, HashMap<&'a str, &'a str>>;

fn batch_lines(input: &str) -> impl Iterator<Item = &str> {
    input
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|line| line.trim_matches(|c: char| c <= ' '))
}

fn parse(input: &str) -> Result<Updates<'_>> {
    let mut updates = Updates::new();
    let mut current = None;
    let keys: HashSet<_> = catalog(0).into_iter().map(|(key, _)| key).collect();
    for (i, line) in batch_lines(input).enumerate() {
        if line.is_empty() {
            continue;
        }
        let number = i + 1;
        let Some((key, value)) = line.split_once(';') else {
            let locale = index(line).with_context(|| format!("Invalid locale on line {number}"))?;
            // A new header reloads that locale's bundled catalog in Java.
            current = Some(locale);
            updates.insert(locale, HashMap::new());
            continue;
        };
        let locale = current.with_context(|| format!("Expected a locale before line {number}"))?;
        ensure!(
            keys.contains(key),
            "Unknown translation key {key} on line {number}"
        );
        updates.entry(locale).or_default().insert(key, value);
    }
    ensure!(
        !updates.is_empty(),
        "No translation locales in the import file"
    );
    Ok(updates)
}

pub(crate) fn import(file: &Path, output: Option<&Path>) -> Result<()> {
    ensure!(
        file.is_file(),
        "Expected a translation file at {}",
        file.display()
    );
    let text = fs::read_to_string(file).with_context(|| format!("Read {}", file.display()))?;
    let updates = parse(&text)?;
    let path = if let Some(folder) = output {
        folder
    } else {
        fs::create_dir_all("src/main/resources")?;
        Path::new("src/main/resources/lang")
    };
    super::publish(path, |folder| {
        for (locale, changes) in updates {
            let name = format!("{}.txt", LANGUAGES[locale].code);
            let mut out = Vec::new();
            for (key, original) in catalog(locale) {
                let value = changes.get(key).copied().unwrap_or(original);
                if !out.is_empty() {
                    out.push(b'\n');
                }
                write!(out, "{key};{value}")?;
            }
            fs::write(folder.join(name), out)?;
        }
        Ok(())
    })?;
    let mut stdout = std::io::stdout().lock();
    for line in batch_lines(&text).filter(|line| line.contains(';')) {
        writeln!(stdout, "{line}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn additions_keep_translation_order_and_existing_catalogs() {
        let additions = include_str!("../data/translation_additions.tsv");
        let mut lines = additions.lines();
        assert!(
            lines
                .next()
                .unwrap()
                .split('\t')
                .skip(2)
                .eq(LANGUAGES.iter().map(|l| l.code))
        );
        assert!(lines.all(|line| line.split('\t').count() == LANGUAGES.len() + 2));
        let reference = catalog(0);
        assert_eq!(reference.len(), 221);
        assert_eq!(
            reference.iter().map(|r| r.0).collect::<HashSet<_>>().len(),
            221
        );
        assert_eq!(reference[48].0, "menu.selection.defragment_regions");
        assert_eq!(
            reference[110].0,
            "dialog.defragment_regions_confirmation.title"
        );
        assert_eq!(
            reference[111].0,
            "dialog.defragment_regions_confirmation.header_short"
        );
        assert_eq!(
            reference[112].0,
            "dialog.defragment_regions_confirmation.header_verbose"
        );
        assert_eq!(
            reference[195].0,
            "dialog.progress.title.defragmenting_regions"
        );
        for (i, lang) in LANGUAGES.iter().enumerate() {
            let rows = catalog(i);
            assert!(rows.iter().map(|r| r.0).eq(reference.iter().map(|r| r.0)));
            assert!(
                rows.into_iter()
                    .filter(|(key, _)| !key.contains("defragment"))
                    .eq(lang.rows())
            );
        }
    }

    #[test]
    fn repeated_headers_reset_one_locale_and_repeated_keys_keep_the_last_value() -> Result<()> {
        let changes = parse(
            "\u{feff}en_GB\r\nstatus.chunk;old\r\nfr_FR\nstatus.region;zone\nen_GB\nstatus.block;first\nstatus.block;  last; 雪  \nstatus.region;\n",
        )?;
        let english = &changes[&index("en_GB")?];
        assert!(!english.contains_key("status.chunk"));
        assert_eq!(english["status.region"], "");
        assert_eq!(english["status.block"], "  last; 雪");
        assert_eq!(changes[&index("fr_FR")?]["status.region"], "zone");
        Ok(())
    }
}
