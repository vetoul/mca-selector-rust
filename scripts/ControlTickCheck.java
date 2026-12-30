import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.List;
import java.util.Optional;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.Registries;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.entity.ai.village.poi.PoiTypes;
import net.minecraft.world.entity.decoration.ArmorStand;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.biome.Biomes;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.ButtonBlock;
import net.minecraft.world.level.block.SimpleWaterloggedBlock;
import net.minecraft.world.level.block.entity.ChestBlockEntity;
import net.minecraft.world.level.block.state.properties.AttachFace;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.material.Fluids;
import net.minecraft.world.level.storage.LevelStorageSource;

import static net.minecraft.world.level.block.state.properties.BlockStateProperties.ATTACH_FACE;
import static net.minecraft.world.level.block.state.properties.BlockStateProperties.DISTANCE;
import static net.minecraft.world.level.block.state.properties.BlockStateProperties.HORIZONTAL_FACING;
import static net.minecraft.world.level.block.state.properties.BlockStateProperties.LIT;
import static net.minecraft.world.level.block.state.properties.BlockStateProperties.PERSISTENT;
import static net.minecraft.world.level.block.state.properties.BlockStateProperties.POWERED;

/** Run only through validate_control_ticks.py in a fresh temporary directory. */
public final class ControlTickCheck {
    private static final BlockPos FENCE = new BlockPos(8, 80, 11);

    private static final BlockPos LEAF = new BlockPos(3, 80, 11);

    private static void installLeaf(ServerLevel level) {
        level.setBlockAndUpdate(LEAF, Blocks.OAK_LEAVES.defaultBlockState()
                .setValue(DISTANCE, 4).setValue(PERSISTENT, true));
        var leaves = (SimpleWaterloggedBlock) Blocks.OAK_LEAVES;
        if (!leaves.placeLiquid(level, LEAF, level.getBlockState(LEAF), Fluids.WATER.getSource())) {
            throw new AssertionError("Could not fill the leaf");
        }
        // Save before the new neighbor can change the distance to one.
        level.setBlockAndUpdate(LEAF.west(), Blocks.OAK_LOG.defaultBlockState());
        if (!level.getBlockTicks().hasScheduledTick(LEAF, Blocks.OAK_LEAVES)
                || !level.getFluidTicks().hasScheduledTick(LEAF, Fluids.WATER)) {
            throw new AssertionError("Expected independent leaf and water updates");
        }
    }

    private static void checkLeaf(ServerLevel level, boolean edited, long elapsed) {
        var state = level.getBlockState(LEAF);
        var block = edited ? Blocks.BIRCH_LEAVES : Blocks.OAK_LEAVES;
        boolean pending = level.getBlockTicks().hasScheduledTick(LEAF, block);
        boolean water = level.getFluidTicks().hasScheduledTick(LEAF, Fluids.WATER);
        // A one-tick update can wait for the chunk to become active on load.
        // It must run before the independent fluid tick. Unlike a fence,
        // a full leaf block keeps the water contained.
        if (!state.is(block) || state.getValue(PERSISTENT) == edited
                || (elapsed == 0 && !pending) || (elapsed >= 5 && pending)
                || state.getValue(DISTANCE) != (pending ? 4 : 1)
                || water != (elapsed < 5) || !state.getFluidState().isSourceOfType(Fluids.WATER)
                || !level.getFluidState(LEAF.below()).isEmpty()) {
            throw new AssertionError("Leaf at tick " + elapsed + ": " + state
                    + ", pending=" + pending + ", water=" + water);
        }
    }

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

    private static void installSite(ServerLevel level, BlockPos pos) {
        for (BlockPos support : new BlockPos[] {pos, pos.east(), pos.west()}) {
            level.setBlockAndUpdate(support.below(), Blocks.STONE.defaultBlockState());
        }
        level.setBlockAndUpdate(pos, Blocks.CHEST.defaultBlockState());
        if (!(level.getBlockEntity(pos) instanceof ChestBlockEntity chest)) {
            throw new AssertionError("No chest at " + pos);
        }
        chest.setItem(7, new ItemStack(Items.GOLD_INGOT, 27));
        level.setBlockAndUpdate(pos.east(), Blocks.BELL.defaultBlockState());
        var stand = new ArmorStand(level, pos.getX() - 0.5, pos.getY(), pos.getZ() + 0.5);
        if (!level.addFreshEntity(stand)) {
            throw new AssertionError("Could not place armor stand near " + pos);
        }
    }

    private static boolean checkSiteWhenReady(ServerLevel level, BlockPos pos, boolean trapped, long elapsed) {
        // Terrain can be available before the separate entity region has
        // loaded. Once Minecraft reports readiness, a missing stand fails
        // immediately. Never poll for the expected entity itself.
        var chunk = ChunkPos.containing(pos);
        if (!level.areEntitiesActuallyLoadedAndTicking(chunk)) {
            if (elapsed >= 100) {
                throw new AssertionError("Entities never ready in " + level.dimension() + " at " + chunk);
            }
            return false;
        }
        Block expected = trapped ? Blocks.TRAPPED_CHEST : Blocks.CHEST;
        if (!level.getBlockState(pos).is(expected)
                || !(level.getBlockEntity(pos) instanceof ChestBlockEntity chest)) {
            throw new AssertionError("Expected " + expected + " at " + pos);
        }
        var stack = chest.getItem(7);
        if (stack.getItem() != Items.GOLD_INGOT || stack.getCount() != 27) {
            throw new AssertionError("Wrong slot 7 contents at " + pos + ": " + stack);
        }
        if (!level.getBlockState(pos.east()).is(Blocks.BELL)
                || !level.getPoiManager().exists(pos.east(), PoiTypes.MEETING::equals)) {
            throw new AssertionError("Missing meeting point at " + pos.east());
        }
        int stands = 0;
        for (var entity : level.getAllEntities()) {
            if (entity instanceof ArmorStand && entity.blockPosition().equals(pos.west())) stands++;
        }
        if (stands != 1) {
            throw new AssertionError(stands + " armor stands in " + level.dimension() + " at " + pos.west());
        }
        return true;
    }

    // Exercise three different regions in each dimension on the same save.
    private void sites(GameTestServer server, String mode) {
        long time = server.overworld().getGameTime();
        if (start < 0) start = time;
        long elapsed = time - start;
        if (elapsed != 0 && elapsed < 12) return;
        for (var key : java.util.List.of(Level.OVERWORLD, Level.NETHER, Level.END)) {
            ServerLevel level = server.getLevel(key);
            if (level == null) throw new AssertionError("Missing " + key);
            for (int chunk : new int[] {-1, 0, 32}) {
                BlockPos pos = new BlockPos(chunk * 16 + 6, 74, chunk * 16 + 7);
                if (elapsed == 0) {
                    level.setChunkForced(chunk, chunk, true);
                    level.getChunk(chunk, chunk);
                    if (mode.equals("populate")) installSite(level, pos);
                } else if (!checkSiteWhenReady(level, pos, mode.equals("trapped") || mode.equals("shifted"), elapsed)) {
                    return;
                }
                if (mode.equals("shifted")) {
                    if (elapsed == 0) {
                        level.setChunkForced(chunk + 33, chunk - 35, true);
                        level.getChunk(chunk + 33, chunk - 35);
                    } else if (!checkSiteWhenReady(level, pos.offset(33 * 16, 0, -35 * 16), false, elapsed)) {
                        return;
                    }
                }
            }
        }
        if (elapsed == 0) return;
        System.out.println("CONTROL_OK " + mode + " " + elapsed);
        server.halt(false);
    }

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
            installLeaf(level);
            checkLeaf(level, false, 0);
        } else {
            checkWater(level, mode.equals("edited"), elapsed);
            checkLeaf(level, mode.equals("edited"), elapsed);
            for (int i = 0; i < circuits.length; i++) {
                circuits[i].check(level, mode.equals("edited"), elapsed,
                        elapsed < delays[i], elapsed < delays[i] + 4);
            }
            if (elapsed < Arrays.stream(delays).max().orElseThrow() + 6) return;
        }
        System.out.println("CONTROL_OK " + mode + " " + elapsed);
        server.halt(false);
    }

    private void lightingBorders(GameTestServer server, String mode) {
        ServerLevel level = server.overworld();
        if (start < 0) {
            level.setChunkForced(0, 0, true);
            level.getChunk(0, 0);
            start = level.getGameTime();
        }
        long elapsed = level.getGameTime() - start;
        int min = level.getMinY(), max = level.getMaxY();
        int[] positions = mode.equals("pasted")
                ? new int[] {min, min + 16, max - 16, max} : new int[] {min, max};
        for (int y : positions) {
            var pos = new BlockPos(8, y, 8);
            if (elapsed == 0 && mode.equals("borders")) {
                level.setBlockAndUpdate(pos, Blocks.GLOWSTONE.defaultBlockState());
            }
            if (elapsed < 12) continue;
            boolean cleared = mode.equals("cleared");
            if (!level.getBlockState(pos).is(cleared ? Blocks.AIR : Blocks.GLOWSTONE)
                    || level.getBrightness(LightLayer.BLOCK, pos) != (cleared ? 0 : 15)
                    || !level.getBiome(pos).is(mode.equals("relit") ? Biomes.FOREST : Biomes.DESERT)) {
                throw new AssertionError(pos + " block=" + level.getBlockState(pos)
                        + " light=" + level.getBrightness(LightLayer.BLOCK, pos) + " biome=" + level.getBiome(pos));
            }
        }
        if (elapsed < 12) return;
        System.out.println("CONTROL_OK " + mode + " " + elapsed);
        server.halt(false);
    }

    private static ServerLevel terrainLevel(GameTestServer server, String name, int top, boolean blended) {
        var key = ResourceKey.create(Registries.DIMENSION, Identifier.parse("mca:" + name));
        ServerLevel level = server.getLevel(key);
        if (level == null || level.getSeed() != 0) throw new AssertionError("Missing fixed-seed level " + name);
        var plateau = level.getChunk(0, 0);
        if (plateau.isOldNoiseGeneration() != blended) throw new AssertionError("Wrong blending flag in " + name);
        for (int x = 0; x < 16; x++) {
            for (int z = 0; z < 16; z++) {
                var pos = new BlockPos(x, top, z);
                if (!plateau.getBlockState(pos).is(Blocks.STONE) || !plateau.getBlockState(pos.above()).isAir()) {
                    throw new AssertionError(name + " plateau changed at " + pos);
                }
            }
        }
        return level;
    }

    private static void compareTerrain(GameTestServer server, String prefix, int top) {
        var control = terrainLevel(server, prefix + "_control", top, false);
        var edited = terrainLevel(server, prefix + "_blended", top, true);
        for (var side : Direction.Plane.HORIZONTAL) {
            int dx = side.getStepX(), dz = side.getStepZ();
            var original = control.getChunk(dx, dz);
            var generated = edited.getChunk(dx, dz);
            for (int i = 0; i < 16; i++) {
                int x = dx == 0 ? i : dx < 0 ? -1 : 16;
                int z = dz == 0 ? i : dz < 0 ? -1 : 16;
                int before = original.getHeight(Heightmap.Types.OCEAN_FLOOR, x, z);
                int after = generated.getHeight(Heightmap.Types.OCEAN_FLOOR, x, z);
                if (before < control.getMinY() || before >= top || after != top) {
                    throw new AssertionError(prefix + " " + side + " at " + i + " control=" + before
                            + " blended=" + after + " expected=" + top);
                }
            }
        }

        // Outside the blending radius the same seed must generate the same blocks.
        int distance = 12;
        var far = control.getChunk(distance, 0);
        var other = edited.getChunk(distance, 0);
        int start = distance * 16;
        for (var pos : BlockPos.betweenClosed(start, control.getMinY(), 0, start + 15, control.getMaxY(), 15)) {
            if (far.getBlockState(pos) != other.getBlockState(pos)) {
                throw new AssertionError(prefix + " distant block changed at " + pos + " from "
                        + far.getBlockState(pos) + " to " + other.getBlockState(pos));
            }
        }
        System.out.println(prefix + " matched all 64 border heights at Y=" + top + " and every distant block");
    }

    private static void terrain(GameTestServer server) {
        compareTerrain(server, "normal", 127);
        compareTerrain(server, "tall", 399);
        System.out.println("CONTROL_OK blending 0");
        server.halt(false);
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        String mode = args[0];
        int[] delays = Arrays.stream(args).skip(1).mapToInt(Integer::parseInt).toArray();
        var worlds = LevelStorageSource.createDefault(Files.createDirectories(Path.of("simulations")));
        var storage = worlds.createAccess("run");
        if (List.of("original", "edited", "relit", "pasted", "cleared").contains(mode)) {
            Path regions = Files.createDirectories(storage.getDimensionPath(Level.OVERWORLD).resolve("region"));
            Files.copy(Path.of("fixture.mca"), regions.resolve("r.0.0.mca"));
        }
        var packs = ServerPacksSource.createPackRepository(storage);
        var check = new ControlTickCheck();
        var server = MinecraftServer.spin(thread -> {
            var test = GameTestServer.create(thread, storage, packs, Optional.of("mca:controls"), false, 8);
            test.addTickable(() -> {
                try {
                    switch (mode) {
                        case "blending" -> terrain(test);
                        case "borders", "relit", "pasted", "cleared" -> check.lightingBorders(test, mode);
                        case "populate", "intact", "trapped", "shifted" -> check.sites(test, mode);
                        case "capture", "original", "edited" -> check.tick(test, mode, delays);
                        default -> throw new AssertionError("Unknown simulation " + mode);
                    }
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
