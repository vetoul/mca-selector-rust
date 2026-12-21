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
            output.println("BLOCK " + id + " " + aow.h.b(block) + " " + metadata);
        }
    }
}
