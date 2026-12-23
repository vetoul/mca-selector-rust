// Optional JDK source launcher test against a locally supplied 1.13.2 client.
// The registry runs headlessly and the block view contains only air.
public final class BlockHeights113 {
    public static void main(String[] args) {
        java.io.PrintStream out = System.out;
        pf.c();  // Bootstrap the game before consulting the block state registry.
        axk world = new axk() {
            public bji f(el pos) { return null; }
            public blc a_(el pos) { return bcs.a(0); }
            public byw b(el pos) { return bcs.a(0).s(); }
        };
        var checks = new java.util.ArrayList<blm<blc>>();
        for (String name : new String[]{"WORLD_SURFACE", "OCEAN_FLOOR", "MOTION_BLOCKING",
                "MOTION_BLOCKING_NO_LEAVES", "LIGHT_BLOCKING"}) {
            // Use the same combined predicate as the game's heightmap constructor.
            checks.add(blq.a(blq.b(bor.a.a(name).a())));
        }
        for (Object value : bcs.e) {
            blc state = (blc) value;
            int mask = 0;
            for (int i = 0; i < checks.size(); i++) {
                if (checks.get(i).test(state, world, el.a)) mask |= 1 << i;
            }
            out.println("STATE " + mask + " " + state);
            if (state.c().p() == state) out.println("DEFAULT " + mask + " " + state);
        }
    }
}
