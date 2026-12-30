// Test helper for an optional, locally supplied Minecraft 1.12.2 client.
// Compiled in memory by the JDK source launcher. No save is opened.
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;

public final class BlockDefaults112 {
    private record StoredState(int metadata, Map<?, ?> properties) {}

    // Read every raw nibble, including values that cannot be produced by
    // the state registry. A material swap must write the decoded placement.
    @SuppressWarnings("deprecation")
    private static void placements(java.io.PrintStream output, aow block, int id) {
        for (int meta = 0; meta < 16; meta++) {
            output.println("PLACEMENT " + id + " " + meta + " " + block.e(block.a(meta)));
        }
    }

    public static void main(String[] args) {
        // The game installs its own log streams during registry initialization.
        java.io.PrintStream output = System.out;
        ni.c();
        // One stored metadata value may represent several runtime states.
        // A repeater's locked property, for example, depends on its neighbors.
        var pairs = Map.of(93, 94, 149, 150, 151, 178);
        Map<Integer, Set<StoredState>> devices = new HashMap<>();
        for (aow block : aow.h) {
            int id = aow.h.a(block);
            String name = aow.h.b(block).toString();
            if (name.endsWith("_stairs") || name.endsWith("_door") || id == 54 || id == 146 || id == 155) {
                placements(output, block, id);
            }
            int metadata = block.e(block.t());
            // Chunk's height scan stops at the first state with nonzero
            // light opacity. Check that an ID-only lookup works for every state.
            int opacity = block.t().c();
            int stored = 0;
            for (awt state : block.s().a()) {
                int data = block.e(state);
                if (data < 0 || data > 15) throw new AssertionError(state);
                stored |= 1 << data;
                if (id == 26) {
                    output.println("BED " + data + " " + state);
                }
                if (id == 144) {
                    output.println("SKULL " + (id * 16 + data) + " " + state);
                }
                if (id == 176 || id == 177) {
                    output.println("BANNER " + (id * 16 + data) + " " + state);
                }
                if (id == 149 || id == 150) {
                    output.println("COMPARATOR " + (id * 16 + data) + " " + state);
                }
                if (pairs.containsKey(id) || pairs.containsValue(id)) {
                    devices.computeIfAbsent(id, key -> new HashSet<>())
                           .add(new StoredState(data, state.t()));
                }
                if ((state.c() == 0) != (opacity == 0)) {
                    throw new AssertionError("State-dependent light opacity for " + state);
                }
            }
            output.println("BLOCK " + id + " " + aow.h.b(block) + " " + metadata
                    + " " + opacity + " " + block.s().a().size() + " " + stored);
        }
        for (var pair : pairs.entrySet()) {
            var states = devices.get(pair.getKey());
            if (states.stream().map(StoredState::metadata).distinct().count() != 16
                    || !states.equals(devices.get(pair.getValue()))) {
                throw new AssertionError("Incompatible redstone metadata for ID pair " + pair);
            }
        }
    }
}
