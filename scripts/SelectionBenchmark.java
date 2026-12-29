import java.util.Locale;
import net.querz.mcaselector.selection.Selection;
import net.querz.mcaselector.util.point.Point2i;

/** Repeat the Rust time_selection_history fixture through the Java 2.9 selection API. */
public final class SelectionBenchmark {
    private static final int HALF = 128;
    private static final int SIDE = 2 * HALF;

    private static long region(int x, int z) {
        return new Point2i(x, z).asLong();
    }

    public static void main(String[] args) {
        var selection = new Selection();
        for (int x = -HALF; x < HALF; ++x) {
            for (int z = -HALF; z < HALF; ++z) {
                if (selection.addRegion(region(x, z)) != 1024) throw new AssertionError();
            }
        }
        int count = SIDE * SIDE * 1024;
        long elapsed = 0;
        for (int n = 0; n < 20; ++n) {
            int end = 32 + 4 * (n / 2);
            boolean fill = n % 2 == 1;
            long start = System.nanoTime();
            for (int x = -HALF; x < end; ++x) {
                for (int z = -HALF; z < HALF; ++z) {
                    long r = region(x, z);
                    if (fill) count += selection.addRegion(r);
                    else count -= selection.removeRegion(r);
                }
            }
            elapsed += System.nanoTime() - start;

            int cut = fill ? -HALF : end;
            int expected = (HALF - cut) * SIDE;
            if (selection.isInverted() || selection.size() != expected
                    || count != expected * 1024 || selection.count() != count) {
                throw new AssertionError("Incorrect selection count after edit " + n);
            }
            for (int x = -HALF; x < HALF; ++x) {
                for (int z = -HALF; z < HALF; ++z) {
                    if (selection.isRegionSelected(region(x, z)) != (x >= cut)) {
                        throw new AssertionError("Incorrect region " + x + "," + z + " after edit " + n);
                    }
                }
            }
        }
        System.out.printf(Locale.ROOT, "verified 20 edits apply_ms=%.4f%n", elapsed / 1_000_000.);
    }
}
