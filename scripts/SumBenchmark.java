// Run the unmodified MCA Selector 2.9 desktop sum on a closed test fixture.
// The 2.9 CLI provides the settings and progress handler but no sum command.
import java.io.File;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import net.querz.mcaselector.cli.CLIProgress;
import net.querz.mcaselector.config.ConfigProvider;
import net.querz.mcaselector.io.WorldDirectories;
import net.querz.mcaselector.io.job.SelectionSummer;
import net.querz.mcaselector.overlay.OverlayType;
import net.querz.mcaselector.selection.Selection;
import net.querz.mcaselector.version.VersionHandler;

public final class SumBenchmark {
    public static void main(String[] args) {
        try {
            VersionHandler.init();
            ConfigProvider.GLOBAL.setProcessThreads(1);
            ConfigProvider.GLOBAL.setWriteThreads(1);
            ConfigProvider.WORLD.setWorldDirs(new WorldDirectories(new File(args[0], "region"), null, null));
            var selection = Selection.readFromFile(new File(args[1]));
            var done = new CountDownLatch(1);
            var progress = new CLIProgress("sum");
            progress.onDone(done::countDown);
            var overlay = args.length == 3 ? OverlayType.BLOCK_AMOUNT.instance() : OverlayType.INHABITED_TIME.instance();
            if (args.length == 3 && !overlay.setMultiValuesString(args[2])) {
                throw new IllegalArgumentException("Invalid block filter " + args[2]);
            }
            var sum = SelectionSummer.sumSelection(selection, overlay, progress);
            if (!done.await(180, TimeUnit.SECONDS) || progress.taskCancelled() || sum.get() < 0) {
                throw new IllegalStateException("Java sum failed or timed out");
            }
            System.out.println(sum.get());
        } catch (Exception | AssertionError e) {
            e.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }
}
