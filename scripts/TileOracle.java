// Run from the Rust preview test against the unmodified Java 2.9 JAR.
// The stdin protocol serializes the two renderers. Pixel readback and
// comparison take place after timing both sides.
import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.nio.file.Files;
import java.nio.file.Path;
import javafx.scene.image.PixelFormat;
import net.querz.mcaselector.config.ConfigProvider;
import net.querz.mcaselector.io.mca.RegionMCAFile;
import net.querz.mcaselector.tile.TileImage;
import net.querz.mcaselector.version.VersionHandler;

public final class TileOracle {
    public static void main(String[] args) {
        int code = 0;
        try {
            Path region = Path.of("world", "region", "r.0.0.mca");
            System.setProperty("logDir", Path.of(".").toAbsolutePath().toString());
            VersionHandler.init();
            var reader = new BufferedReader(new InputStreamReader(System.in));
            RegionMCAFile prepared = null;
            for (String line; (line = reader.readLine()) != null;) {
                String[] parts = line.split(" ");
                int stride = Integer.parseInt(parts[0]);
                int size = 512 / stride;
                boolean keep = parts.length == 3;
                if (keep) {
                    ConfigProvider.WORLD.setRenderLayerOnly(parts[1].equals("layer"));
                    ConfigProvider.WORLD.setRenderCaves(parts[1].equals("caves"));
                    ConfigProvider.WORLD.setRenderHeight(Integer.parseInt(parts[2]));
                }
                long begin = System.nanoTime();
                var file = keep ? prepared : null;
                if (file == null) {
                    file = new RegionMCAFile(region.toFile());
                    file.load(true);
                }
                var image = TileImage.generateImage(file, stride);
                if (keep && prepared == null) {
                    prepared = file.minimizeForRendering();
                }
                long elapsed = System.nanoTime() - begin;
                if (image == null || image.getWidth() != size || image.getHeight() != size) {
                    throw new AssertionError("Unexpected reference image");
                }
                byte[] pixels = new byte[size * size * 4];
                image.getPixelReader().getPixels(0, 0, size, size,
                        PixelFormat.getByteBgraInstance(), pixels, 0, size * 4);
                for (int i = 0; i < pixels.length; i += 4) {
                    byte blue = pixels[i];
                    pixels[i] = pixels[i + 2];
                    pixels[i + 2] = blue;
                }
                Files.write(Path.of("reference.rgba"), pixels);
                System.out.println("TILE " + elapsed);
                System.out.flush();
            }
        } catch (Exception | AssertionError e) {
            e.printStackTrace();
            code = 1;
        }
        System.exit(code);
    }
}
