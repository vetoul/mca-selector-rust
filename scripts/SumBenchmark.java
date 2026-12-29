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
    private static File layer(String root, String name) {
        var dir = new File(root, name);
        return dir.isDirectory() ? dir : null;
    }

    public static void main(String[] args) {
        try {
            VersionHandler.init();
            ConfigProvider.GLOBAL.setProcessThreads(1);
            ConfigProvider.GLOBAL.setWriteThreads(1);
            ConfigProvider.WORLD.setWorldDirs(new WorldDirectories(
                new File(args[0], "region"), layer(args[0], "poi"), layer(args[0], "entities")));
            var selection = Selection.readFromFile(new File(args[1]));
            var done = new CountDownLatch(1);
            var progress = new CLIProgress("sum");
            progress.onDone(done::countDown);
            var type = args.length == 2 ? OverlayType.INHABITED_TIME : switch (args[2]) {
                case "#Blocks" -> OverlayType.BLOCK_AMOUNT;
                case "AverageHeight" -> OverlayType.AVERAGE_HEIGHT;
                case "Path" -> OverlayType.PATH;
                case "Script" -> OverlayType.SCRIPT;
                case "#Entities" -> OverlayType.ENTITY_AMOUNT;
                default -> throw new IllegalArgumentException("Invalid overlay " + args[2]);
            };
            var overlay = type.instance();
            if (args.length == 4 && !overlay.setMultiValuesString(args[3])) {
                throw new IllegalArgumentException("Invalid overlay data " + args[3]);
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
