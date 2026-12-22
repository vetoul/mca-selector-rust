"""Pixel-level Java 2.9 overlay comparisons on generated terrain. Requires Pillow."""
import argparse
import os
from pathlib import Path
import struct
import subprocess
import tempfile

from PIL import Image, ImageChops


def run(command, args, folder):
    env = dict(os.environ, LOCALAPPDATA=str(folder), APPDATA=str(folder))
    result = subprocess.run([*command, *args], capture_output=True, timeout=90, env=env)
    if result.returncode:
        raise RuntimeError((command[0], result.stdout[-500:], result.stderr[-500:]))


def check_render_settings(root, fixture, rust, java, jar):
    """Check the world configuration visible to a script before the first sample."""
    script = root / "view.groovy"
    observed = root / "observed.txt"
    script.write_text("""import net.querz.mcaselector.config.ConfigProvider
import net.querz.mcaselector.io.mca.ChunkData
import groovy.transform.Field
@Field def world = ConfigProvider.WORLD
@Field int height = world.renderHeight
@Field int flags = (world.renderCaves ? 1 : 0) + (world.renderLayerOnly ? 2 : 0) +
    (world.shade ? 4 : 0) + (world.shadeWater ? 8 : 0) + (world.shadeAltitude ? 16 : 0)
@Field boolean first = true
int get(ChunkData c) {
    if (first) {
        first = false
        File root = world.worldDirs.region.parentFile.parentFile
        new File(root, 'observed.txt').setText(height + ',' + flags, 'UTF-8')
    }
    return flags
}
""", encoding="utf-8")
    scope = root / "one.csv"
    scope.write_text("0;0\n", encoding="ascii")
    differences = []
    for name, options, expected in [
        ("surface", [], "319,28"),
        ("below", ["--render-height", "58", "--render-shade", "false",
                   "--render-water-shade", "true", "--render-height-shade", "false"], "58,8"),
        ("layer", ["--render-height", "51", "--render-layer-only"], "51,18"),
        ("caves", ["--render-height", "-17", "--render-caves"], "-17,17"),
    ]:
        images = []
        for label, command, extra in [
            ("java", java, ["--overlay-data", script.as_posix()]),
            ("rust", rust, ["--trusted-groovy-jar", jar, "--overlay-script", script]),
        ]:
            folder = root / f"view-{name}-{label}"
            folder.mkdir()
            out = folder / "view.png"
            run(command, ["-m", "image", "-w", fixture, "-s", scope, "--process-threads", "1",
                          "--overlay-type", "Script", "--overlay-min-value", "0", "--overlay-max-value",
                          "31", *options, *extra, "-o", out], folder)
            value = observed.read_text(encoding="utf-8")
            observed.unlink()
            if value != expected:
                differences.append((name, label, value, expected))
            with Image.open(out) as image:
                assert image.size == (512, 512)
                images.append(image.convert("RGBA").tobytes())
        if images[0] != images[1]:
            differences.append((name, "different pixels"))
        print(name, "checked script settings and 262,144 pixels", flush=True)
    if differences:
        raise AssertionError(differences)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("--javafx", required=True)
    args = parser.parse_args()
    java = ["java", "--module-path", args.javafx, "--add-modules", "javafx.controls,javafx.swing",
            "-jar", args.jar.resolve()]
    rust = [args.exe.resolve()]
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        fixture = root / "source"
        run(rust, ["-m", "fixture", "--side", "2", "--terrain", "-o", fixture], root)
        check_render_settings(root, fixture, rust, java, args.jar.resolve())
        full = root / "all.csv"
        full.write_text("-1;-1\n0;-1\n-1;0\n0;0\n", encoding="utf-8")
        sparse = root / "sparse.csv"
        chunks = [(-31, -31), (-1, -1), (-1, 0), (0, -1), (0, 0), (19, 14), (20, 14), (30, 30)]
        sparse.write_text("".join(f"{x // 32};{z // 32};{x};{z}\n" for x, z in chunks), encoding="utf-8")
        nullable = root / "signed or absent.groovy"
        nullable.write_text("""import net.querz.mcaselector.io.mca.ChunkData
Integer get(ChunkData c) {
    int x = c.location().getX()
    return x % 7 == 0 ? null : x - 2 * c.location().getZ()
}
""", encoding="utf-8")
        mismatch = []
        for name, selection, metric, low, high, flags in [
            ("ticks", full, "InhabitedTime", 0, 12000, []),
            ("reverse", full, "InhabitedTime", 499, 9415,
             ["--overlay-min-hue", "0.02", "--overlay-max-hue", "0.675"]),
            ("sparse", sparse, "InhabitedTime", 0, 12000, []),
            ("version", full, "DataVersion", 0, 5000, []),
            ("header", full, "Timestamp", 1700000000, 1700001023, []),
            ("layer", sparse, "InhabitedTime", 0, 12000, ["--render-height", "205", "--render-layer-only"]),
            ("nullable", full, "Script", -96, 96, []),
            ("signed", full, "Timestamp", -512, 511, []),
        ]:
            if name == "signed":
                # Last case only. Generate both sides of the epoch directly in each region.
                times = struct.pack(">1024i", *range(-512, 512))
                for path in (fixture / "region").glob("r.*.*.mca"):
                    with path.open("r+b") as stream:
                        stream.seek(4096)
                        stream.write(times)
            images = []
            programs = [("java", java, flags), ("rust", rust, flags)]
            if name == "nullable":
                # The third image is an independent control. It must also
                # catch both implementations silently returning only zeros.
                programs = [
                    ("java", java, ["--overlay-data", nullable.as_posix()]),
                    ("rust", rust, ["--trusted-groovy-jar", args.jar.resolve(),
                                    "--overlay-script", nullable]),
                    ("native", rust, ["--overlay-data", "if x % 7 == 0 { 0 } else { x - 2 * z }"]),
                ]
            for label, program, options in programs:
                folder = root / f"{label}-{name}"
                folder.mkdir()
                out = folder / "overlay.png"
                run(program, ["-m", "image", "--process-threads", "1", "-w", fixture, "-s", selection,
                              "--overlay-type", metric, "--overlay-min-value", str(low),
                              "--overlay-max-value", str(high), *options, "-o", out], folder)
                with Image.open(out) as image:
                    images.append(image.convert("RGBA"))
            a, b = images[:2]
            if len(images) == 3:
                reference = images[2]
                if a.size != reference.size or a.tobytes() != reference.tobytes():
                    raise AssertionError("Java nullable samples differ from explicit native zeros")
            if a.size != b.size:
                raise AssertionError((name, a.size, b.size))
            diff = ImageChops.difference(a, b)
            box = diff.getbbox(alpha_only=False)
            if box:
                p = box[:2]
                mismatch.append((name, box, p, a.getpixel(p), b.getpixel(p), diff.getextrema()))
            else:
                print(f"{name} matched all {a.width * a.height:,} RGBA pixels", flush=True)
        if mismatch:
            raise AssertionError(mismatch)


if __name__ == "__main__":
    main()
