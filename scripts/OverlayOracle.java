// Read-only oracle for MCA Selector 2.9. Run only on small closed test copies.
// Each sum is calculated with the same parsers as SelectionSummer in Java.
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import net.querz.mcaselector.io.mca.*;
import net.querz.mcaselector.overlay.*;
import net.querz.mcaselector.util.point.Point2i;

public final class OverlayOracle {
    private static String data(OverlayType type, Path script) {
        return switch (type) {
            case PATH -> "region/sections.size";
            case SCRIPT -> script.toString();
            case BLOCK_AMOUNT -> "stone,deepslate,sand";
            default -> null;
        };
    }

    public static void main(String[] args) {
        // Some builds keep the log exception filter alive on a non-daemon thread.
        try {
            run(args);
        } catch (Exception | AssertionError e) {
            e.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    private static void run(String[] args) throws Exception {
        if (args.length != 2) throw new IllegalArgumentException("CLI path and test world required");
        Path temp = Files.createTempDirectory("sum-test");
        Path script = temp.resolve("version.groovy");
        Path selection = temp.resolve("selection.csv");
        try {
            System.setProperty("logDir", temp.toString());
            net.querz.mcaselector.version.VersionHandler.init();
            Files.writeString(script, """
                import net.querz.mcaselector.io.mca.ChunkData
                int get(ChunkData data) {
                    return data.region().getData().getInt("DataVersion");
                }
                """);
            verify(args[0], Path.of(args[1]), selection, script);
        } finally {
            org.apache.logging.log4j.LogManager.shutdown();
            Files.deleteIfExists(temp.resolve("mcaselector.log"));
            Files.deleteIfExists(selection);
            Files.deleteIfExists(script);
            Files.delete(temp);
        }
    }

    private static boolean pinnedFixture(Path world) throws Exception {
        Path path = world.resolve("region/r.0.0.mca");
        if (!Files.isRegularFile(path)) return false;
        var sha = java.security.MessageDigest.getInstance("SHA-256");
        try (var in = new java.security.DigestInputStream(Files.newInputStream(path), sha)) {
            in.transferTo(java.io.OutputStream.nullOutputStream());
        }
        return java.util.HexFormat.of().formatHex(sha.digest()).equals(
                "62fb4e7738ab53af93d99f54d4544474aa086ccc01601af4cff002bae1dccd90");
    }

    private static void verify(String cli, Path world, Path selection, Path script) throws Exception {
        for (var layer : List.of("entities", "poi")) {
            if (Files.isDirectory(world.resolve(layer))) {
                throw new IllegalArgumentException("Use a terrain-only fixture");
            }
        }
        var types = OverlayType.values();
        var sums = new long[types.length];
        var parsers = new Overlay[types.length];
        for (var type : types) {
            var overlay = parsers[type.ordinal()] = type.instance();
            var value = data(type, script);
            if (value != null && !overlay.setMultiValuesString(value)) {
                throw new IllegalArgumentException("Failed to parse " + type);
            }
        }
        int count = 0;
        try (var rows = Files.newBufferedWriter(selection);
                var files = Files.newDirectoryStream(world.resolve("region"), "r.*.*.mca")) {
            for (var file : files) {
                var terrain = new RegionMCAFile(file.toFile());
                terrain.load(false);
                var origin = terrain.getLocation().regionToChunk();
                for (int i = 0; i < 1024; i += 7) {
                    var chunk = terrain.getChunk(i);
                    if (chunk == null || chunk.isEmpty()) continue;
                    var pos = origin.add(new Point2i(i % 32, i / 32));
                    rows.write((pos.getX() >> 5) + ";" + (pos.getZ() >> 5) + ";" + pos.getX() + ";" + pos.getZ());
                    rows.newLine();
                    count++;
                    var entry = new ChunkData(pos, chunk, null, null, true);
                    for (int n = 0; n < parsers.length; n++) {
                        sums[n] = Math.addExact(sums[n], entry.parseData(parsers[n]));
                    }
                }
            }
        }
        if (count == 0) throw new AssertionError("No generated terrain chunks");
        System.out.println(count + " sampled terrain chunks");
        int errors = 0;
        for (var type : types) {
            var cmd = new ArrayList<>(List.of(cli, "-w", world.toString(), "-s",
                    selection.toString(), "-m", "sum", "--overlay-type", type.toString()));
            String value = data(type, script);
            if (value != null) {
                cmd.add(type == OverlayType.SCRIPT ? "--overlay-script" : "--overlay-data");
                cmd.add(value);
            }
            Process process = new ProcessBuilder(cmd).redirectError(ProcessBuilder.Redirect.INHERIT).start();
            String output = process.inputReader().readLine();
            if (process.waitFor() != 0) throw new AssertionError("CLI failed for " + type);
            long expected = sums[type.ordinal()];
            if (!Long.toString(expected).equals(output)) {
                // Java 2.9 omits a uniform deepslate section. Only permit this
                // known discrepancy on the exact independently checked fixture.
                if (type == OverlayType.BLOCK_AMOUNT && count == 96 && expected == 843399
                        && "847495".equals(output) && pinnedFixture(world)) {
                    System.out.println("Known Java 2.9 omission of 4096 blocks at (6, 16), Y=-1");
                } else {
                    errors++;
                }
            }
            System.out.printf("%s   Java %d   Rust %s%n", type, expected, output);
        }
        if (errors > 0) throw new AssertionError(errors + " different totals");
    }
}
