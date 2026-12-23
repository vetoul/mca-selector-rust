// Test helper for an optional, locally supplied Minecraft 1.12.2 client.
// Compiled in memory by the JDK source launcher. No save is opened.
public final class BlockDefaults112 {
    public static void main(String[] args) {
        // The game installs its own log streams during registry initialization.
        java.io.PrintStream output = System.out;
        ni.c();
        for (aow block : aow.h) {
            int id = aow.h.a(block);
            int metadata = block.e(block.t());
            // Chunk's height scan stops at the first state with nonzero
            // light opacity. Check that an ID-only lookup works for every state.
            int opacity = block.t().c();
            for (awt state : block.s().a()) {
                if ((state.c() == 0) != (opacity == 0)) {
                    throw new AssertionError("State-dependent light opacity for " + state);
                }
            }
            output.println("BLOCK " + id + " " + aow.h.b(block) + " " + metadata
                    + " " + opacity + " " + block.s().a().size());
        }
    }
}
