"""Compare selection sums with MCA Selector 2.9 on a disposable sparse dimension."""

import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import nbtlib as nbt

from validate_versions import fixture


def sparse_world(world):
    for layer, records in [
        ("region", [(0, 0, 19)]),
        ("entities", [(1, 0, 5), (-2, -1, 11)]),
        ("poi", [(2, 0, 7), (-2, -1, 13), (34, 0, 17)]),
    ]:
        (world / layer).mkdir(parents=True)
        for x, z, score in records:
            chunk = nbt.File(dict(DataVersion=nbt.Int(3465), score=nbt.Int(score)))
            if layer == "region":
                chunk.update(xPos=nbt.Int(x), zPos=nbt.Int(z), Status=nbt.String("minecraft:full"))
            elif layer == "entities":
                pigs = [nbt.Compound(id=nbt.String("minecraft:pig")) for _ in range(3 if x < 0 else 2)]
                chunk.update(Position=nbt.IntArray([x, z]), Entities=nbt.List(pigs))
            else:
                chunk.update(Sections=nbt.Compound())
            buf = io.BytesIO()
            chunk.write(buf)
            path = world / layer / f"r.{x // 32}.{z // 32}.mca"
            with path.open("xb") as output:
                output.write(fixture(buf.getvalue(), x % 32, z % 32))


def snapshot(world):
    return {p.relative_to(world): p.read_bytes() for p in world.rglob("*") if p.is_file()}


def compare_filters(root, world, exe, jar):
    script = root / "sidecars.groovy"
    selected = root / "limit.csv"
    standalone = {"-1;-1;-2;-1", "1;0;34;0"}
    sidecars = "data.region() == null && (data.entities() != null || data.poi() != null)"
    location = "data.location()"
    # The final missing slot reuses the first result in a 64-position batch.
    first_65 = "".join(f"0;0;{i % 32};{i // 32}\n" for i in range(65))
    for case, predicate, limit, expected in [
        ("all", "!data.selected() && " + sidecars, None, standalone | {"0;0;1;0", "0;0;2;0"}),
        ("subset", sidecars, "-1;-1;-2;-1\n1;0;34;0\n", standalone),
        ("inverted", "data.selected() && " + sidecars, "inverted\n0;0\n", standalone),
        ("vacant", f"{location}.getX() == -3 && {location}.getZ() == -4", None, {"-1;-1;-3;-4"}),
        ("relative", f"{location}.chunkToRegion().getX() == -1 && {location}.asChunkIndex() == 1022",
         None, {"-1;-1;-2;-1"}),
        ("mixed", "data.selected()", "0;0;0;0\n0;0;1;0\n0;0;3;0\n", {"0;0;0;0", "0;0;1;0", "0;0;3;0"}),
        # The two sidecar positions throw. Position three still matches.
        ("unguarded", f'{location}.getX() == 3 || data.region().getData().getInt("score") == 19',
         first_65, {"0;0;0;0", "0;0;3;0", "0;0;3;1"}),
    ]:
        script.write_text(
            "import net.querz.mcaselector.io.mca.ChunkData\n"
            f"boolean filter(ChunkData data) {{ return {predicate}; }}\n", encoding="ascii"
        )
        flags = ["-m", "select", "-w", world, "--script", script, "--process-threads", "1", "--write-threads", "1"]
        if limit:
            selected.write_text(limit, encoding="ascii")
            flags.extend(["-s", selected])
        for name, app in [
            ("java", ["java", "-Xmx512m", "-Djava.awt.headless=true", f"-Duser.home={root}",
                      f"-DlogDir={root}", "-jar", jar]),
            ("native", [exe]),
            ("bridge", [exe, "--trusted-groovy-jar", jar]),
        ]:
            csv = root / f"{case}-{name}.csv"
            subprocess.run([*app, *flags, "-o", csv], check=True, timeout=90, cwd=root)
            rows = csv.read_text(encoding="utf-8").splitlines()
            assert sorted(rows) == sorted(expected), (case, name, rows)
        print(f"Verified {case} Java, native and trusted filters across {len(expected)} selected coordinates")


def compare(root, exe, jar):
    world = root / "world"
    sparse_world(world)
    original = snapshot(world)
    csv = root / "selection.csv"
    selected = "0;0;0;0\n0;0;1;0\n0;0;2;0\n0;0;3;0\n-1;-1;-2;-1\n1;0;34;0\n"
    script = root / "scores.groovy"
    script.write_text("""import net.querz.mcaselector.io.mca.ChunkData
int get(ChunkData data) {
    if (!data.selected()) { return 0; }
    def value = 1;
    if (data.region() != null) { value += data.region().getData().getInt("score"); }
    if (data.entities() != null) { value += data.entities().getData().getInt("score"); }
    if (data.poi() != null) { value += data.poi().getData().getInt("score"); }
    return value;
}
""", encoding="ascii")
    helper = Path(__file__).resolve().with_name("SumBenchmark.java")
    subprocess.run(["javac", "-proc:none", "-cp", jar, "-d", root, helper], cwd=root, check=True)
    reference = ["java", "-Xmx512m", "-Djava.awt.headless=true", f"-Duser.home={root}",
                 f"-DlogDir={root}", "-cp", os.pathsep.join(map(str, (root, jar))), "SumBenchmark", world, csv]
    native = [exe, "-m", "sum", "-w", world, "-s", csv, "--overlay-type"]

    def total(cmd):
        stdout = subprocess.check_output(cmd, cwd=root, timeout=90)
        assert snapshot(world) == original, cmd
        return int(stdout.splitlines()[-1])

    # Explicitly visit six coordinates (one vacant). Inverting the single
    # terrain coordinate visits all other slots in three saved regions.
    for metric, data, inverted, expected in [
        ("Path", "entities/score", False, 16),
        ("Path", "poi/score", False, 37),
        ("#Entities", None, False, 5),
        ("Script", script, False, 78),
        ("Script", script, True, 3072 + 72 - 20),
    ]:
        csv.write_text("inverted\n0;0;0;0\n" if inverted else selected, encoding="ascii")
        java = [*reference, metric]
        rust = [*native, metric]
        if data:
            java.append(data)
            if metric == "Script":
                rust.extend(["--overlay-script", script])
            else:
                rust.extend(["--overlay-data", data])
        a, b = total(java), total(rust)
        assert a == b == expected, (metric, data, a, b, expected)
        name = f"Path {data}" if metric == "Path" else metric
        if metric == "Script":
            trusted = total([*rust, "--trusted-groovy-jar", jar])
            assert trusted == expected, (metric, inverted, trusted, expected)
        print(f"{name}{' inverted' if inverted else ''} Java {a} Rust {b}", flush=True)
    # Implicit full scans still run only on the one generated terrain chunk.
    for engine in [[], ["--trusted-groovy-jar", jar]]:
        result = total([exe, "-m", "sum", "-w", world, "--overlay-type", "Script",
                        "--overlay-script", script, *engine])
        assert result == 20, result
    print("Verified native and trusted sums on six explicit, 3071 inverted and one generated position")
    # A direct query and its saved CSV must cover exactly the same slots.
    for x, expected in [(-2, 25), (-3, 1)]:
        query = ["-q", f"Script: x == {x} && z == -1"]
        path = root / f"coordinate-{x}.csv"
        subprocess.run([exe, "-m", "select", "-w", world, *query, "-o", path],
                       cwd=root, check=True, timeout=90)
        args = [exe, "-m", "sum", "-w", world, "--overlay-type", "Script", "--overlay-script", script]
        direct = total([*args, *query])
        saved = total([*args, "-s", path])
        assert direct == saved == expected, (x, direct, saved, expected)
    print("Direct and saved script sums matched at a sidecar-only and a vacant coordinate")
    # Java treats script exceptions as zero for missing terrain. Include
    # callbacks that succeed after the missing layer in the same batch.
    csv.write_text(selected, encoding="ascii")
    script.write_text("""import net.querz.mcaselector.io.mca.ChunkData
int get(ChunkData data) {
    if (data.location().getX() == 3) { return 12; }
    return data.region().getData().getInt("score");
}
""", encoding="ascii")
    overlay = [*native, "Script", "--overlay-script", script]
    for command in ([*reference, "Script", script], overlay, [*overlay, "--trusted-groovy-jar", jar]):
        assert total(command) == 31
    print("Verified Java, native and trusted sums after missing terrain in a batch")
    compare_filters(root, world, exe, jar)
    assert snapshot(world) == original
    print("Verified generated-only default, explicit selections and unchanged input files")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    with tempfile.TemporaryDirectory() as directory:
        compare(Path(directory), *(Path(p).resolve(strict=True) for p in sys.argv[1:]))
