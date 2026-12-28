use anyhow::Result;
use std::{fs, process::Command};

const FLAG: &str = "--use-alternative-command-parsing";

#[test]
fn single_command_and_split_arguments_preserve_quoted_paths() -> Result<()> {
    let work = tempfile::tempdir()?;
    fs::write(
        work.path().join("雪 file.txt"),
        "en_GB\nstatus.region;new\n",
    )?;
    for (dest, args) in [
        (
            "a b",
            vec![
                FLAG,
                r#"-m importTranslations --import-file '雪 file.txt' -o "a b""#,
            ],
        ),
        (
            "c d",
            vec![
                "-m",
                "importTranslations",
                "--import-file",
                "'雪",
                "file.txt'",
                "-o",
                r#""c"#,
                r#"d""#,
                FLAG,
            ],
        ),
        (
            "e f",
            vec![
                "-m",
                "importTranslations",
                "--import-file",
                "雪 file.txt",
                "-o",
                "e f",
            ],
        ),
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_mca-selector"))
            .current_dir(work.path())
            .args(args)
            .output()?;
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let text = fs::read_to_string(work.path().join(dest).join("en_GB.txt"))?;
        assert!(text.starts_with("status.region;new\n"));
    }
    Ok(())
}

#[test]
fn bad_quotes_and_trusted_groovy_are_rejected_before_dispatch() -> Result<()> {
    let work = tempfile::tempdir()?;
    for (line, error) in [
        ("-m printTranslation --locale 'en_GB", "Missing end quote"),
        (r#"-m printTranslation --locale "en\_GB""#, "can be escaped"),
        (
            "-m select --script a --trusted-groovy-jar dummy",
            "cannot be used with",
        ),
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_mca-selector"))
            .current_dir(work.path())
            .args([FLAG, line])
            .output()?;
        assert!(!run.status.success());
        let message = String::from_utf8_lossy(&run.stderr);
        assert!(message.contains(error), "{message}");
    }
    assert_eq!(fs::read_dir(work.path())?.count(), 0);
    Ok(())
}
