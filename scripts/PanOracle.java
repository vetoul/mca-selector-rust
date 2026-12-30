// Use the unmodified Java 2.9 map canvas. See preview_jump::pan_views for the GPUI route.
import java.io.File;
import java.lang.reflect.Field;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.Locale;
import java.util.Map;
import java.util.zip.CRC32;
import javafx.application.Platform;
import javafx.scene.Group;
import javafx.scene.Scene;
import javafx.scene.image.PixelFormat;
import net.querz.mcaselector.config.ConfigProvider;
import net.querz.mcaselector.io.WorldDirectories;
import net.querz.mcaselector.tile.ImagePool;
import net.querz.mcaselector.tile.Tile;
import net.querz.mcaselector.tile.TileMap;
import net.querz.mcaselector.version.VersionHandler;

public final class PanOracle {
    private final TileMap map;
    private final Map<?, ?> tiles;
    private final long[] hashes = new long[13];
    private final long[] firstTripMicros = new long[13];
    private int round, step;
    private long started, elapsed, candidate, candidateTime;
    private int attempts, retries;

    // TileMap exposes a count but no readiness query per visible tile.
    private Object field(String name) throws ReflectiveOperationException {
        Field f = TileMap.class.getDeclaredField(name);
        f.setAccessible(true);
        return f.get(map);
    }

    private PanOracle(File region) throws Exception {
        map = new TileMap(null, 1008, 724);
        new Scene(new Group(map));
        ConfigProvider.WORLD.setWorldDirs(new WorldDirectories(region, null, null));
        map.getOverlayPool().switchTo(new File(ConfigProvider.WORLD.getCacheDir(), "cache").toString());
        ((ImagePool) field("imgPool")).loadRegions(null);
        tiles = (Map<?, ?>) field("tiles");
        map.setScale(16f / 6f);
        // In 2.9 the draw service invokes hover listeners immediately after
        // draw(context) on the FX thread, including on a hidden canvas.
        map.setOnHover(ignored -> {
            try {
                afterDraw();
            } catch (Throwable t) {
                fail(t);
            }
        });
        move();
    }

    private void move() {
        int x = 3 - Math.abs(step - 6);
        attempts = 0;
        started = System.nanoTime();
        map.goTo(x * 512, 0);
    }

    private void afterDraw() {
        if (started == 0) return;
        long drawn = System.nanoTime();
        var visible = map.getVisibleRegions();
        if (visible.size() != 24) throw new AssertionError(visible);
        int x = 3 - Math.abs(step - 6);
        for (var p : visible) {
            if (p.getX() < x - 3 || p.getX() >= x + 3 || p.getZ() < -2 || p.getZ() >= 2) {
                throw new AssertionError(p);
            }
            Tile tile = (Tile) tiles.get(p.asLong());
            if (tile == null || !tile.isLoaded() || tile.getImage() == null
                    || !tile.matchesZoomLevel(map.getZoomLevel())) return;
        }
        // A loader can publish an image between the canvas draw and this
        // callback. Confirm the first frame at each position with a second
        // draw. Time the first matching draw, excluding snapshot readback.
        var image = map.snapshot(null, null);
        int w = (int) image.getWidth(), h = (int) image.getHeight();
        byte[] bytes = new byte[w * h * 4];
        image.getPixelReader().getPixels(0, 0, w, h, PixelFormat.getByteBgraInstance(), bytes, 0, w * 4);
        CRC32 crc = new CRC32();
        crc.update(bytes);
        long hash = crc.getValue();
        if (++attempts > 4) throw new AssertionError("Unstable frame " + round + "/" + step);
        long duration;
        if (round == 0 && step <= 6) {
            if (attempts == 1 || candidate != hash) {
                if (attempts > 1) retries++;
                candidate = hash;
                candidateTime = drawn - started;
                started += System.nanoTime() - drawn;
                map.draw();
                return;
            }
            hashes[step] = hash;
            duration = candidateTime;
        } else {
            hashes[step] = hashes[Math.min(step, 12 - step)];
            if (hashes[step] != hash) {
                retries++;
                started += System.nanoTime() - drawn;
                map.draw();
                return;
            }
            duration = drawn - started;
        }
        elapsed += duration;
        if (round == 0) firstTripMicros[step] = duration / 1000;
        started = 0;
        if (++step == 13) {
            if (hashes[0] == hashes[1]) throw new AssertionError("Empty map");
            System.out.printf(Locale.ROOT, "pass %d ms=%.3f%n", round, elapsed / 1e6);
            step = 0;
            elapsed = 0;
            if (++round == 8) {
                System.out.println("First trip by stop (us) " + Arrays.toString(firstTripMicros));
                System.out.println("Retried " + retries);
                System.out.println("Frames " + Arrays.toString(hashes));
                System.exit(0);
            }
        }
        Platform.runLater(this::move);
    }

    private static void fail(Throwable e) {
        e.printStackTrace();
        System.exit(1);
    }

    public static void main(String[] args) {
        System.setProperty("logDir", Path.of(".").toAbsolutePath().toString());
        Thread.setDefaultUncaughtExceptionHandler((t, e) -> fail(e));
        int threads = args.length > 1 ? Integer.parseInt(args[1]) : 12;
        if (threads < 1 || threads > 128) throw new IllegalArgumentException("Invalid worker count");
        ConfigProvider.GLOBAL.setProcessThreads(threads);
        ConfigProvider.GLOBAL.setWriteThreads(4);
        VersionHandler.init();
        Platform.startup(() -> {
            try {
                new PanOracle(new File(args[0], "region"));
            } catch (Throwable t) {
                fail(t);
            }
        });
    }
}
