"""Check Java 2.9 CLI names and catalog output against the Windows package.

Use only a trusted Java jar and module path. All exports go to a temporary
directory, including Java's updateResources operation.
"""
import argparse
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory


def check_options(exe, checkout):
    src = checkout / "src/main/java/net/querz/mcaselector/cli/ParamExecutor.java"
    definitions = src.read_text(encoding="utf8")
    help_text = subprocess.check_output([exe, "--help"], encoding="utf8", timeout=30)
    flags = set(re.findall(r'\.longOpt\("([^"]+)"\)', definitions))
    short = set(re.findall(r'Option\.builder\("([a-z])"\)\s*\.longOpt\("([a-z-]+)"\)', definitions))
    modes = set(re.findall(r'case "([^"]+)" ->', definitions))
    assert (len(flags), len(short), len(modes)) == (45, 9, 10), "Expected MCA Selector 2.9"
    exposed = set(re.findall(r"^ +(?:-\w, )?--([\w-]+)", help_text, re.M))
    exposed.update(re.findall(r"\[alias: --([\w-]+)\]", help_text))
    shortcuts = set(re.findall(r"^ +-(\w), --([\w-]+)", help_text, re.M))
    operations = set(re.findall(r"^ +\- ([\w-]+):", help_text, re.M))
    assert flags <= exposed, flags - exposed
    assert short <= shortcuts, short - shortcuts
    assert modes <= operations, modes - operations
    print(f"Found {len(flags)} long options, {len(short)} short options and {len(modes)} modes")


def check_catalogs(exe, jar, javafx, root):
    rust = [exe]
    java = ["java", "-Dfile.encoding=UTF-8", "-Dstdout.encoding=UTF-8",
            "--module-path", javafx, "--add-modules", "javafx.controls", "-jar", jar]

    def run(program, *args):
        return subprocess.check_output([*program, "-m", *args], cwd=root,
                                       encoding="utf8", timeout=30).splitlines()

    keys = run(java, "printTranslationKeys")
    assert len(set(keys)) == len(keys) == 216
    assert keys == run(rust, "printTranslationKeys")
    assert run(java, "printMissingTranslations") == run(rust, "printMissingTranslations") == []
    original = root / "src/main/resources/lang"
    original.mkdir(parents=True)
    copy = root / "exported languages"
    update = ["printTranslation", "--locale", "updateResources"]
    run(java, *update)
    run(rust, *update, "-o", copy)
    names = {p.name for p in original.iterdir()}
    assert len(names) == 19 and names == {p.name for p in copy.iterdir()}
    for name in sorted(names):
        args = ["printTranslation", "--locale", Path(name).stem]
        expected = run(java, *args)
        assert len(expected) == len(keys) and expected == run(rust, *args), name
        for folder in (original, copy):
            assert expected == (folder / name).read_text(encoding="utf8").splitlines(), name
    print(f"Matched keys, missing entries, {len(names) * len(keys):,} translations and both exports")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("checkout", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("--javafx", required=True, help="absolute JavaFX module path")
    args = parser.parse_args()
    check_options(args.exe.resolve(), args.checkout)
    with TemporaryDirectory(prefix="mca-cli-") as tmp:
        check_catalogs(args.exe.resolve(), args.jar.resolve(), args.javafx, Path(tmp))
