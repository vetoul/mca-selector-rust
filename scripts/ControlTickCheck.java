import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.Optional;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.ButtonBlock;
import net.minecraft.world.level.block.SimpleWaterloggedBlock;
import net.minecraft.world.level.block.state.properties.AttachFace;
import net.minecraft.world.level.material.Fluids;
import net.minecraft.world.level.storage.LevelStorageSource;

import static net.minecraft.world.level.block.state.properties.BlockStateProperties.ATTACH_FACE;
import static net.minecraft.world.level.block.state.properties.BlockStateProperties.HORIZONTAL_FACING;
import static net.minecraft.world.level.block.state.properties.BlockStateProperties.LIT;
import static net.minecraft.world.level.block.state.properties.BlockStateProperties.POWERED;

/** Run only through validate_control_ticks.py in a fresh temporary directory. */
public final class ControlTickCheck {
    private static final BlockPos FENCE = new BlockPos(8, 80, 11);

    private static void fillFence(ServerLevel level) {
        level.setBlockAndUpdate(FENCE, Blocks.OAK_FENCE.defaultBlockState());
        var fence = (SimpleWaterloggedBlock) Blocks.OAK_FENCE;
        if (!fence.placeLiquid(level, FENCE, level.getBlockState(FENCE), Fluids.WATER.getSource())
                || !level.getFluidTicks().hasScheduledTick(FENCE, Fluids.WATER)) {
            throw new AssertionError("Filling the fence did not schedule water");
        }
    }

    private static void checkWater(ServerLevel level, boolean edited, long elapsed) {
        var fence = level.getBlockState(FENCE);
        var below = level.getFluidState(FENCE.below());
        boolean correctFlow = elapsed < 5 ? below.isEmpty() : below.getType() == Fluids.WATER && below.isFalling();
        if (!fence.is(edited ? Blocks.SPRUCE_FENCE : Blocks.OAK_FENCE)
                || !fence.getFluidState().isSourceOfType(Fluids.WATER) || !correctFlow) {
            throw new AssertionError("Water at tick " + elapsed + ": " + fence + ", below=" + below);
        }
    }

    private record Circuit(int x, Block original, Block replacement, Direction facing) {
        BlockPos position() {
            return new BlockPos(x, 80, 3);
        }

        void install(ServerLevel level) {
            BlockPos pos = position();
            // Both the original and the rotated button must have solid backing.
            for (Direction side : new Direction[] {Direction.NORTH, facing}) {
                level.setBlockAndUpdate(pos.relative(side.getOpposite()), Blocks.STONE.defaultBlockState());
            }
            level.setBlockAndUpdate(pos.above(), Blocks.REDSTONE_LAMP.defaultBlockState());
            level.setBlockAndUpdate(pos, original.defaultBlockState()
                    .setValue(ATTACH_FACE, AttachFace.WALL).setValue(HORIZONTAL_FACING, Direction.NORTH));
            ((ButtonBlock) original).press(level.getBlockState(pos), level, pos, null);
        }

        void check(ServerLevel level, boolean edited, long elapsed, boolean powered, boolean lit) {
            BlockPos pos = position();
            Block expected = edited ? replacement : original;
            var button = level.getBlockState(pos);
            var lamp = level.getBlockState(pos.above());
            boolean pending = level.getBlockTicks().hasScheduledTick(pos, expected);
            if (!button.is(expected) || button.getValue(ATTACH_FACE) != AttachFace.WALL
                    || button.getValue(HORIZONTAL_FACING) != (edited ? facing : Direction.NORTH)
                    || button.getValue(POWERED) != powered || (!powered && pending)
                    || !lamp.is(Blocks.REDSTONE_LAMP) || lamp.getValue(LIT) != lit) {
                throw new AssertionError(pos + " at tick " + elapsed + " expected powered=" + powered
                        + ", lit=" + lit + ": " + button + ", pending=" + pending + ", " + lamp);
            }
        }
    }

    private final Circuit[] circuits = {
        new Circuit(3, Blocks.STONE_BUTTON, Blocks.OAK_BUTTON, Direction.EAST),
        new Circuit(8, Blocks.OAK_BUTTON, Blocks.STONE_BUTTON, Direction.WEST),
        new Circuit(13, Blocks.POLISHED_BLACKSTONE_BUTTON, Blocks.POLISHED_BLACKSTONE_BUTTON, Direction.NORTH)
    };

    private long start = -1;

    private void tick(GameTestServer server, String mode, int[] delays) {
        ServerLevel level = server.overworld();
        if (start < 0) {
            level.setChunkForced(0, 0, true);
            level.getChunk(0, 0);
            start = level.getGameTime();
        }
        long elapsed = level.getGameTime() - start;
        if (mode.equals("capture")) {
            if (elapsed < 5) return;
            for (Circuit circuit : circuits) {
                if (elapsed == 5) circuit.install(level);
                circuit.check(level, false, elapsed, true, true);
                if (!level.getBlockTicks().hasScheduledTick(circuit.position(), circuit.original())) {
                    throw new AssertionError("Missing release for " + circuit.position());
                }
            }
            // Save partway through the press, so restarting a timer at its full duration fails.
            if (elapsed < 12) return;
            fillFence(level);
            checkWater(level, false, 0);
        } else {
            checkWater(level, mode.equals("edited"), elapsed);
            for (int i = 0; i < circuits.length; i++) {
                circuits[i].check(level, mode.equals("edited"), elapsed,
                        elapsed < delays[i], elapsed < delays[i] + 4);
            }
            if (elapsed < Arrays.stream(delays).max().orElseThrow() + 6) return;
        }
        System.out.println("CONTROL_OK " + mode + " " + elapsed);
        server.halt(false);
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        String mode = args[0];
        int[] delays = Arrays.stream(args).skip(1).mapToInt(Integer::parseInt).toArray();
        var worlds = LevelStorageSource.createDefault(Files.createDirectory(Path.of("simulations")));
        var storage = worlds.createAccess("run");
        if (!mode.equals("capture")) {
            Path regions = Files.createDirectories(storage.getDimensionPath(Level.OVERWORLD).resolve("region"));
            Files.copy(Path.of("fixture.mca"), regions.resolve("r.0.0.mca"));
        }
        var packs = ServerPacksSource.createPackRepository(storage);
        var check = new ControlTickCheck();
        var server = MinecraftServer.spin(thread -> {
            var test = GameTestServer.create(thread, storage, packs, Optional.empty(), false, 8);
            test.addTickable(() -> {
                try {
                    check.tick(test, mode, delays);
                } catch (AssertionError failure) {
                    // Stop normally so a failed assertion does not generate a server crash dump.
                    System.err.println("CONTROL_FAILED " + mode + " " + failure.getMessage());
                    test.halt(false);
                }
            });
            return test;
        });
        server.getRunningThread().join();
    }
}
