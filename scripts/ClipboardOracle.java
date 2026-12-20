// Reference oracle for the Windows clipboard codec. This test reads only
// streams built in the private test directory. Never open clipboard bytes here.
import net.querz.mcaselector.io.WorldDirectories;
import net.querz.mcaselector.selection.ClipboardSelection;
import net.querz.mcaselector.selection.Selection;
import net.querz.mcaselector.selection.SelectionData;
import java.awt.datatransfer.SystemFlavorMap;
import sun.awt.datatransfer.DataTransferer;
import java.io.*;
import java.nio.file.*;

class ClipboardOracle {
    public static void main(String[] args) throws Exception {
        Path dir = Path.of(args[0]);
        var map = (SystemFlavorMap) SystemFlavorMap.getDefaultFlavorMap();
        var formats = map.getNativesForFlavor(ClipboardSelection.SELECTION_DATA_FLAVOR);
        if (!formats.contains(args[1])) throw new AssertionError(formats);
        File root = new File(Files.readString(dir.resolve("expected-path.txt")));
        var folders = new WorldDirectories(new File(root, "region"), new File(root, "poi"), new File(root, "entities"));
        var allowed = ObjectInputFilter.Config.createFilter(
            "maxdepth=12;maxbytes=33554432;maxarray=16;" +
            "net.querz.mcaselector.selection.*;net.querz.mcaselector.io.WorldDirectories;" +
            "it.unimi.dsi.fastutil.longs.*;java.io.File;!*");
        ObjectInputFilter.Config.setSerialFilter(allowed);
        // Use the installed JDK's platform transfer code without opening
        // the interactive Windows clipboard or starting the Java editor.
        var transfer = DataTransferer.getInstance();
        long format = Long.parseLong(args[3]);
        var flavor = ClipboardSelection.SELECTION_DATA_FLAVOR;
        var received = transfer.getFlavorsForFormatsAsArray(new long[]{format}, map);
        if (received.length != 1 || !received[0].equals(flavor))
            throw new AssertionError("The Java editor requires exactly one matching flavor");
        System.out.println("Testing " + transfer.getClass().getName() + " format " + format);
        for (int i = 0; i < Integer.parseInt(args[2]); i++) {
            var input = Selection.readFromFile(dir.resolve(i + ".csv").toFile());
            var source = i == 0
                    ? new WorldDirectories(new File(root, "external terrain"), dir.resolve("POI data").toFile(), dir.resolve("extra mobs").toFile())
                    : folders;
            var data = new SelectionData(input, source);
            var sender = new ClipboardSelection(data);
            var encoded = transfer.getFormatsForTransferable(sender, map);
            if (encoded.size() != 1 || !flavor.equals(encoded.get(format)))
                throw new AssertionError(encoded);
            Files.write(dir.resolve(i + ".java.bin"), transfer.translateTransferable(sender, flavor, format));
            var bytes = Files.readAllBytes(dir.resolve(i + ".rust.bin"));
            var decoded = (SelectionData) transfer.translateBytes(bytes, flavor, format, null);
            var world = decoded.getWorld();
            if (!source.getRegion().equals(world.getRegion())
                    || !source.getPoi().equals(world.getPoi())
                    || !source.getEntities().equals(world.getEntities())) {
                throw new AssertionError("Mismatched world folders");
            }
            decoded.getSelection().saveToFile(dir.resolve(i + ".java.csv").toFile());
        }
    }
}
