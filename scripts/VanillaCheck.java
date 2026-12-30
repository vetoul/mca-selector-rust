// Optional integration test using a local Java Edition client.
// The Python runner supplies only disposable fixture copies. No game UI,
// world session, login or server is started.
import com.mojang.datafixers.DSL;
import com.mojang.serialization.Dynamic;
import com.mojang.serialization.Lifecycle;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.GlobalPos;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.MappedRegistry;
import net.minecraft.core.RegistrationInfo;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.UUIDUtil;
import net.minecraft.core.component.DataComponents;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.ListTag;
import net.minecraft.nbt.NbtAccounter;
import net.minecraft.nbt.NbtIo;
import net.minecraft.nbt.NbtOps;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.ProblemReporter;
import net.minecraft.util.Util;
import net.minecraft.util.datafix.DataFixTypes;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.util.datafix.fixes.References;
import net.minecraft.world.entity.EntityReference;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.ai.Brain;
import net.minecraft.world.entity.ai.memory.ExpirableValue;
import net.minecraft.world.entity.ai.memory.MemoryModuleType;
import net.minecraft.world.entity.ai.village.poi.PoiSection;
import net.minecraft.world.entity.ai.village.poi.PoiType;
import net.minecraft.world.entity.ai.village.poi.PoiTypes;
import net.minecraft.world.entity.monster.warden.AngerManagement;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.component.LodestoneTracker;
import net.minecraft.world.item.trading.MerchantOffers;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.ChestBlock;
import net.minecraft.world.level.block.EntityBlock;
import net.minecraft.world.level.block.entity.AbstractFurnaceBlockEntity;
import net.minecraft.world.level.block.entity.BannerBlockEntity;
import net.minecraft.world.level.block.entity.BarrelBlockEntity;
import net.minecraft.world.level.block.entity.BeehiveBlockEntity;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.entity.BrewingStandBlockEntity;
import net.minecraft.world.level.block.entity.BrushableBlockEntity;
import net.minecraft.world.level.block.entity.CampfireBlockEntity;
import net.minecraft.world.level.block.entity.ChestBlockEntity;
import net.minecraft.world.level.block.entity.ComparatorBlockEntity;
import net.minecraft.world.level.block.entity.CommandBlockEntity;
import net.minecraft.world.level.block.entity.CopperGolemStatueBlockEntity;
import net.minecraft.world.level.block.entity.DispenserBlockEntity;
import net.minecraft.world.level.block.entity.HopperBlockEntity;
import net.minecraft.world.level.block.entity.ShelfBlockEntity;
import net.minecraft.world.level.block.entity.ShulkerBoxBlockEntity;
import net.minecraft.world.level.block.entity.SignBlockEntity;
import net.minecraft.world.level.block.entity.SignTextSlot;
import net.minecraft.world.level.block.entity.SkullBlockEntity;
import net.minecraft.world.level.block.entity.trialspawner.TrialSpawnerConfig;
import net.minecraft.world.level.block.entity.trialspawner.TrialSpawnerStateData;
import net.minecraft.world.level.block.entity.vault.VaultConfig;
import net.minecraft.world.level.block.entity.vault.VaultServerData;
import net.minecraft.world.level.block.entity.vault.VaultSharedData;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.ChestType;
import net.minecraft.world.level.block.state.properties.Property;
import net.minecraft.world.level.chunk.LevelChunkSection;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.chunk.storage.RegionFile;
import net.minecraft.world.level.chunk.storage.RegionStorageInfo;
import net.minecraft.world.level.chunk.storage.SerializableChunkData;
import net.minecraft.world.level.gameevent.vibrations.VibrationSystem;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.blending.BlendingData;
import net.minecraft.world.level.storage.TagValueInput;
import net.minecraft.world.phys.Vec3;

class VanillaCheck {
    private final HolderLookup.Provider lookup;
    private final PalettedContainerFactory palettes;
    private final ChunkPos origin = new ChunkPos(0, 0);
    private final RegionStorageInfo info = new RegionStorageInfo("test", Level.OVERWORLD, "chunk");

    private VanillaCheck() {
        lookup = VanillaRegistries.createWorldLookup();
        BuiltInRegistries.DATA_COMPONENT_INITIALIZERS.build(lookup).forEach(pending -> pending.apply());
        var biomes = new MappedRegistry<Biome>(Registries.BIOME, Lifecycle.stable());
        lookup.lookupOrThrow(Registries.BIOME).listElements().forEach(entry ->
            biomes.register(entry.key(), entry.value(), RegistrationInfo.BUILT_IN));
        var access = new RegistryAccess.ImmutableRegistryAccess(List.of(biomes.freeze()));
        palettes = PalettedContainerFactory.create(access);
    }

    private static void check(boolean ok, Object detail) {
        if (!ok) throw new AssertionError(detail);
    }

    private RegionFile region(Path folder) throws IOException {
        return region(folder, "r.0.0.mca");
    }

    private RegionFile region(Path folder, String name) throws IOException {
        return new RegionFile(info, folder.resolve(name), folder, false);
    }

    private SerializableChunkData read(Path folder, boolean upgrade) throws IOException {
        try (var file = region(folder)) {
            return read(file, origin, upgrade);
        }
    }

    private SerializableChunkData read(RegionFile file, ChunkPos pos, boolean upgrade) throws IOException {
        try (var input = file.getChunkDataInputStream(pos)) {
            check(input != null, pos);
            var tag = NbtIo.read(input);
            int version = tag.getIntOr("DataVersion", -1);
            check(version > 0, pos);
            if (upgrade) {
                var context = new CompoundTag();
                context.putString("dimension", "minecraft:overworld");
                context.putString("generator", "minecraft:noise");
                tag.put("__context", context);
                tag = DataFixTypes.CHUNK.updateToCurrentVersion(DataFixers.getDataFixer(), tag, version);
            } else {
                check(version == SharedConstants.getCurrentVersion().dataVersion().version(), version);
            }
            var chunk = SerializableChunkData.parse(LevelHeightAccessor.create(-64, 384), palettes, tag);
            check(chunk != null && chunk.chunkPos().equals(pos), pos);
            return chunk;
        }
    }

    // Both pinned regions have 24 block sections per full chunk.
    // Light-only sections can extend one section beyond the build limits.
    private static LevelChunkSection[] fullSections(SerializableChunkData chunk) {
        var sections = new LevelChunkSection[24];
        for (var section : chunk.sectionData()) {
            int index = section.y() + 4;
            if (index < 0 || index >= sections.length) continue;
            check(sections[index] == null && section.chunkSection() != null, chunk.chunkPos());
            sections[index] = section.chunkSection();
        }
        for (var section : sections) check(section != null, chunk.chunkPos());
        return sections;
    }

    private void verifyRegion(String title, int rx, int rz, int chunks, int changes,
                              Map<Block, Block> rules) throws IOException {
        int changed = 0, entities = 0;
        var slots = Files.readAllLines(Path.of("full.txt"));
        check(slots.size() == chunks && Set.copyOf(slots).size() == chunks, slots.size());
        var name = "r." + rx + "." + rz + ".mca";
        try (var source = region(Path.of("input/region"), name);
             var edited = region(Path.of("edited/region"), name);
             var saved = region(Files.createDirectory(Path.of("resaved")), name)) {
            for (String slot : slots) {
                int i = Integer.parseInt(slot);
                check(i >= 0 && i < 1024, i);
                var pos = new ChunkPos(rx * 32 + i % 32, rz * 32 + i / 32);
                var before = read(source, pos, true);
                var after = read(edited, pos, true);
                try (var output = saved.getChunkDataOutputStream(pos)) {
                    NbtIo.write(after.write(), output);
                }
                var reloaded = read(saved, pos, false);
                for (var test : List.of(after, reloaded)) {
                    check(before.chunkStatus() == test.chunkStatus(), pos);
                    check(before.blockEntities().equals(test.blockEntities()), pos);
                }
                entities += before.blockEntities().size();
                var old = fullSections(before);
                var actual = fullSections(after);
                var again = fullSections(reloaded);
                for (int s = 0; s < old.length; s++) {
                    for (int b = 0; b < 4096; b++) {
                        int x = b & 15, y = b >> 8, z = (b >> 4) & 15;
                        var expected = old[s].getBlockState(x, y, z);
                        var target = rules.get(expected.getBlock());
                        if (target != null) {
                            expected = target.withPropertiesOf(expected);
                            changed++;
                        }
                        if (actual[s].getBlockState(x, y, z) != expected
                                || again[s].getBlockState(x, y, z) != expected) {
                            throw new AssertionError(pos + " section " + (s - 4) + " index " + b);
                        }
                    }
                }
            }
        }
        check(changed == changes, changed);
        System.out.println(title + " verified " + slots.size() + " chunks, " + changed
                + " replacements and " + entities + " block entities through upgrade and second save");
    }

    private static <T extends Comparable<T>> String property(BlockState state, Property<T> key) {
        return key.getName(state.getValue(key));
    }

    private static void verifyInventory(ItemStack stack, BlockPos pos) {
        verifyInventory(stack, pos, Items.DIAMOND);
    }

    private static void verifyInventory(ItemStack stack, BlockPos pos, Item item) {
        int x = pos.getX(), section = pos.getY() >> 4;
        check(stack.getItem() == item && stack.getCount() == 1 + x + section, pos);
        var data = stack.get(DataComponents.CUSTOM_DATA);
        String note = "地図 " + x + "," + section + "," + pos.getZ();
        check(data != null && note.equals(data.copyTag().getStringOr("note", "")), pos);
    }

    private static void verifyEntity(BlockEntity entity, BlockPos pos, int version) {
        int x = pos.getX(), y = pos.getY() >> 4;
        switch (entity) {
            case ShulkerBoxBlockEntity box -> verifyInventory(box.getItem(2), pos);
            case ChestBlockEntity chest -> verifyInventory(chest.getItem(2), pos);
            case ComparatorBlockEntity comparator ->
                check(comparator.getOutputSignal() == x + 8 * ((y - 1) % 2), pos);
            case CommandBlockEntity block -> {
                var saved = block.getCommandBlock();
                check(("fixture-" + x + "-" + y + "-\u96ea").equals(saved.getCommand()), pos);
                check(saved.getSuccessCount() == x + 1 && !block.isAutomatic() && !block.isPowered(), pos);
            }
            case DispenserBlockEntity device -> verifyInventory(device.getItem(2), pos);
            case AbstractFurnaceBlockEntity oven -> verifyInventory(oven.getItem(2), pos);
            case HopperBlockEntity hopper -> verifyInventory(hopper.getItem(2), pos);
            case BarrelBlockEntity barrel -> verifyInventory(barrel.getItem(2), pos);
            case BrewingStandBlockEntity stand -> verifyInventory(stand.getItem(4), pos, Items.BLAZE_POWDER);
            case ShelfBlockEntity shelf -> verifyInventory(shelf.getItems().get(2), pos);
            case CampfireBlockEntity fire -> verifyInventory(fire.getItems().get(2), pos);
            case BeehiveBlockEntity hive -> check(hive.getOccupantCount() == 1, pos);
            case BrushableBlockEntity soil -> {
                if (x % 4 == 0) verifyInventory(soil.getItem(), pos);
                else check(soil.getItem().isEmpty(), pos);
            }
            case CopperGolemStatueBlockEntity statue -> {
                var data = statue.components().get(DataComponents.CUSTOM_DATA);
                check(data != null && data.copyTag().getIntOr("mark", -1) == x, pos);
            }
            case SignBlockEntity sign -> {
                var front = sign.getText(SignTextSlot.FRONT);
                String line = "世界 " + x + "," + y;
                check(front.getMessages(false).getFirst().getString().equals(line), pos);
                if (version >= 3465) {
                    var back = sign.getText(SignTextSlot.BACK);
                    check(back.getMessages(false).get(1).getString().equals("back_text"), pos);
                    check(sign.isWaxed() && front.hasGlowingText() && back.hasGlowingText(), pos);
                }
            }
            case BannerBlockEntity banner -> {
                var layers = banner.getPatterns().layers();
                check(layers.size() == 1 && layers.getFirst().color().getId() == y, pos);
            }
            case SkullBlockEntity skull ->
                check(skull.getOwnerProfile().name().orElseThrow().equals("Player"), pos);
            default -> throw new AssertionError("Unexpected block entity " + entity);
        }
    }

    private static Map<String, String> properties(BlockState state) {
        Map<String, String> props = new HashMap<>();
        for (var key : state.getProperties()) props.put(key.getName(), property(state, key));
        return props;
    }

    private static Map<BlockPos, BlockState> states(Path expected, SerializableChunkData chunk) throws IOException {
        Map<BlockPos, BlockState> states = new HashMap<>();
        for (String row : Files.readAllLines(expected)) {
            String[] fields = row.split("\\t");
            int x = Integer.parseInt(fields[0]), y = Integer.parseInt(fields[1]), z = Integer.parseInt(fields[2]);
            var pos = new BlockPos(x, y, z);
            var section = chunk.sectionData().stream().filter(s -> s.y() == (y >> 4)).findFirst().orElseThrow();
            var state = section.chunkSection().getBlockState(x & 15, y & 15, z & 15);
            check(BuiltInRegistries.BLOCK.getKey(state.getBlock()).toString().equals(fields[3]), row + " got " + state);
            var props = properties(state);
            for (int i = 4; i < fields.length; i++) {
                String[] pair = fields[i].split("=");
                check(pair[1].equals(props.get(pair[0])), row + " got " + state);
            }
            check(states.put(pos, state) == null, pos);
        }
        return states;
    }

    private record Delay(int ticks, int priority) {}

    private static Map<BlockPos, Delay> controlTicks(SerializableChunkData chunk, Map<BlockPos, BlockState> states) {
        Map<BlockPos, Delay> ticks = new HashMap<>();
        for (var tick : chunk.packedTicks().blocks()) {
            var pos = tick.pos();
            check(states.containsKey(pos) && states.get(pos).is(tick.type()), "Tick target " + tick);
            check(ticks.put(pos, new Delay(tick.delay(), tick.priority().getValue())) == null, pos);
        }
        for (var entry : states.entrySet()) {
            var state = entry.getValue();
            String name = BuiltInRegistries.BLOCK.getKey(state.getBlock()).toString();
            if (name.endsWith("_button") || name.endsWith("_pressure_plate") || name.endsWith("lightning_rod")
                    || state.is(Blocks.DETECTOR_RAIL)) {
                var props = properties(state);
                boolean active = "true".equals(props.get("powered")) || !"0".equals(props.getOrDefault("power", "0"));
                check(active == ticks.containsKey(entry.getKey()), "Expected tick=" + active + " for " + entry);
            }
        }
        return ticks;
    }

    private static Map<BlockPos, Delay> waterTicks(SerializableChunkData chunk, Map<BlockPos, BlockState> states) {
        Map<BlockPos, Delay> ticks = new HashMap<>();
        for (var tick : chunk.packedTicks().fluids()) {
            var state = states.get(tick.pos());
            check(state != null && state.getFluidState().getType() == tick.type(), "Fluid target " + tick);
            check(ticks.put(tick.pos(), new Delay(tick.delay(), tick.priority().getValue())) == null, tick.pos());
        }
        return ticks;
    }

    private void verifyPlacements(int batches, boolean upgrade) throws IOException {
        int total = 0, normalized = 0;
        for (int i = 0; i < batches; i++) {
            var root = Path.of("placements", Integer.toString(i));
            var before = states(root.resolve("before.tsv"), read(root.resolve("input/region"), upgrade));
            var chunk = read(root.resolve("edited/region"), upgrade);
            var expected = root.resolve("after.tsv");
            var after = states(expected, chunk);
            check(before.keySet().equals(after.keySet()) && !before.isEmpty(), root);
            // Each historical fixture contains one edit. Both expected
            // states match when a game upgrade discards the changed field.
            boolean expectSame = upgrade && Files.mismatch(root.resolve("before.tsv"), expected) == -1;
            for (var pos : before.keySet()) {
                check((before.get(pos) == after.get(pos)) == expectSame, root + " " + pos);
                if (expectSame) normalized++;
            }
            var saved = Files.createDirectory(root.resolve("resaved"));
            try (var file = region(saved); var output = file.getChunkDataOutputStream(origin)) {
                NbtIo.write(chunk.write(), output);
            }
            check(after.equals(states(expected, read(saved, false))), root);
            total += after.size();
        }
        System.out.println("Minecraft reopened " + total + " placement edits");
        if (upgrade) System.out.println("Upgrades normalized " + normalized + " edits");
    }

    private void verifyMaterials(Path root) throws IOException {
        var original = read(root.resolve("control"), true);
        var control = states(root.resolve("before.tsv"), original);
        var updates = controlTicks(original, control);
        var water = waterTicks(original, control);
        var expected = root.resolve("after.tsv");
        var chunk = read(root.resolve("edited/region"), true);
        var edited = states(expected, chunk);
        check(control.keySet().equals(edited.keySet()), root);
        for (var pos : control.keySet()) {
            var before = control.get(pos);
            var after = edited.get(pos);
            var originalProps = properties(before);
            var editedProps = properties(after);
            if (root.getFileName().toString().startsWith("rails-")) {
                // Each rail rule changes exactly one property. Compare the rest,
                // including defaults added by the game's data fixer.
                String field = before.is(Blocks.POWERED_RAIL) ? "powered" : "shape";
                check(originalProps.remove(field) != null && editedProps.remove(field) != null, pos);
            }
            // In the door fixtures both TSVs specify all five door properties.
            // The requested edits can legitimately change any except the half.
            if (root.getFileName().toString().startsWith("doors-")
                    && BuiltInRegistries.BLOCK.getKey(before.getBlock()).getPath().endsWith("_door")) {
                check(originalProps.get("half").equals(editedProps.get("half")), pos);
                continue;
            }
            // The building fixture changes one field per family. Both
            // TSVs check that field. Compare all other game properties,
            // including values filled in by the numeric block data fixer.
            if (root.getFileName().toString().startsWith("buildings-")) {
                String name = BuiltInRegistries.BLOCK.getKey(before.getBlock()).getPath();
                String field = null;
                if (name.endsWith("_stairs")) field = "half";
                else if (name.endsWith("_slab")) field = "type";
                else if (name.endsWith("_trapdoor")) field = "facing";
                else if (name.endsWith("_fence_gate")) field = "open";
                else if (name.endsWith("_wall")) field = "west";
                else if (name.endsWith("_fence") || name.endsWith("_pane") || name.endsWith("_bars")) field = "north";
                else if (name.endsWith("candle")) field = "candles";
                else if (name.endsWith("candle_cake") || name.endsWith("copper_bulb")) field = "lit";
                else if (name.endsWith("lantern") && originalProps.containsKey("hanging")) field = "hanging";
                else if (name.endsWith("_chain")) field = "axis";
                else if (name.endsWith("lightning_rod")) field = "facing";
                if (field != null) {
                    check(originalProps.remove(field) != null && editedProps.remove(field) != null, pos);
                }
            }
            if (root.getFileName().toString().startsWith("notes-")) {
                // The TSVs check every pitch and power value before and after.
                originalProps.remove("note");
                editedProps.remove("note");
                originalProps.remove("powered");
                editedProps.remove("powered");
            }
            if (root.getFileName().toString().startsWith("mechanisms-")
                    || root.getFileName().toString().startsWith("attachments-")) {
                // Each TSV verifies the requested value. Compare the rest
                // after Minecraft has decoded and upgraded both chunks.
                String field = switch (BuiltInRegistries.BLOCK.getKey(before.getBlock()).getPath()) {
                    case "piston", "redstone_wall_torch", "observer", "ladder" -> "facing";
                    case "fire" -> "age";
                    case "vine", "chorus_plant", "glow_lichen" -> "north";
                    case "mushroom_stem", "sculk_vein" -> "up";
                    case "brown_mushroom_block" -> "east";
                    case "red_mushroom_block" -> "west";
                    case "bamboo" -> "leaves";
                    case "scaffolding" -> "distance";
                    case "pointed_dripstone" -> "thickness";
                    case "sticky_piston" -> "extended";
                    case "piston_head" -> "type";
                    case "end_portal_frame" -> "eye";
                    case "cocoa" -> "age";
                    case "daylight_detector", "redstone_wire" -> "power";
                    case "wall_torch" -> "lit";
                    default -> throw new AssertionError(before);
                };
                if (!before.is(Blocks.WALL_TORCH)) check(originalProps.remove(field) != null, pos);
                check(editedProps.remove(field) != null, pos);
                check(originalProps.equals(editedProps), root + " " + pos + " " + before + " -> " + after);
                continue;
            }
            // Only the redstone member of the wall torch family carries power.
            // Both the input and the new redstone targets in this fixture are lit.
            if (before.getBlock() == Blocks.REDSTONE_WALL_TORCH) {
                check("true".equals(originalProps.remove("lit")), before);
            }
            if (after.getBlock() == Blocks.REDSTONE_WALL_TORCH) {
                check("true".equals(editedProps.remove("lit")), after);
            }
            check(originalProps.equals(editedProps), root + " " + pos + " " + before + " -> " + after);
        }
        check(chunk.blockEntities().isEmpty(), root);
        var resaved = Files.createDirectory(root.resolve("resaved"));
        try (var file = region(resaved); var output = file.getChunkDataOutputStream(origin)) {
            NbtIo.write(chunk.write(), output);
        }
        var reloaded = read(resaved, false);
        check(edited.equals(states(expected, reloaded)), root);
        check(updates.equals(controlTicks(chunk, edited)), root + " edited control ticks");
        check(updates.equals(controlTicks(reloaded, edited)), root + " resaved control ticks");
        check(water.equals(waterTicks(chunk, edited)), root + " edited water ticks");
        check(water.equals(waterTicks(reloaded, edited)), root + " resaved water ticks");
        System.out.println("Verified " + root + " with " + edited.size() + " checked positions and a second save, "
                + updates.size() + " control ticks and " + water.size() + " water ticks");
    }

    private Map<BlockPos, CompoundTag> inspect(Path expected, SerializableChunkData chunk, int version)
        throws IOException {
        var states = states(expected, chunk);
        long beds = states.values().stream()
            .filter(s -> BuiltInRegistries.BLOCK.getKey(s.getBlock()).getPath().endsWith("_bed")).count();
        Map<BlockPos, CompoundTag> live = new HashMap<>();
        for (var tag : chunk.blockEntities()) {
            var pos = BlockEntity.getPosFromTag(origin, tag);
            var state = states.get(pos);
            check(state != null, pos);
            var entity = BlockEntity.loadStatic(pos, state, tag, lookup);
            check(entity != null && entity.getType().isValid(state), tag);
            verifyEntity(entity, pos, version);
            var saved = entity.saveWithFullMetadata(lookup);
            if (entity instanceof BrushableBlockEntity && pos.getX() % 4 != 0) {
                check("minecraft:archaeology/desert_pyramid".equals(saved.getStringOr("LootTable", "")), saved);
                check(saved.getLongOr("LootTableSeed", 0L) == (1L << 33) + pos.getX(), saved);
            }
            check(live.put(pos, saved) == null, pos);
        }
        // 26.3 upgrades beds to block states without a block entity.
        long repeaters = states.values().stream().filter(s -> s.is(Blocks.REPEATER)).count();
        check(!live.isEmpty() && live.size() + beds + repeaters == states.size(), expected);
        return live;
    }

    private static void checkChestPairs(Map<BlockPos, BlockState> states) {
        int halves = 0;
        for (var entry : states.entrySet()) {
            var pos = entry.getKey();
            var state = entry.getValue();
            if (state.getValue(ChestBlock.TYPE) == ChestType.SINGLE) continue;
            var other = pos.relative(ChestBlock.getConnectedDirection(state));
            var partner = states.get(other);
            check(partner != null && partner.getBlock() == state.getBlock()
                    && partner.getValue(ChestBlock.FACING) == state.getValue(ChestBlock.FACING)
                    && partner.getValue(ChestBlock.TYPE) != ChestType.SINGLE
                    && other.relative(ChestBlock.getConnectedDirection(partner)).equals(pos),
                    "Disconnected chest at " + pos + " facing " + other);
            halves++;
        }
        check(halves * 3 == states.size() * 2 && halves > 0, "Unexpected number of halves " + halves);
    }

    // This uses the game's block registry, independently of the Rust height table.
    // A facing change may keep a furnace lit. Changing lit itself must recompute light.
    private static void verifyStorageSettings() {
        var maps = List.of(Heightmap.Types.WORLD_SURFACE, Heightmap.Types.OCEAN_FLOOR,
                Heightmap.Types.MOTION_BLOCKING, Heightmap.Types.MOTION_BLOCKING_NO_LEAVES);
        int pairs = 0;
        for (var block : List.of(Blocks.BEE_NEST, Blocks.BEEHIVE, Blocks.BARREL, Blocks.HOPPER,
                Blocks.BREWING_STAND, Blocks.FURNACE, Blocks.SMOKER, Blocks.BLAST_FURNACE)) {
            var states = block.getStateDefinition().getPossibleStates();
            for (var before : states) {
                for (var after : states) {
                    if (before == after) continue;
                    if (!java.util.Objects.equals(properties(before).get("lit"), properties(after).get("lit"))) {
                        check(before.getLightEmission() != after.getLightEmission(), after);
                        continue;
                    }
                    for (var map : maps) {
                        check(map.isOpaque().test(before) == map.isOpaque().test(after), after);
                    }
                    check(before.getLightEmission() == after.getLightEmission()
                            && before.getLightDampening() == after.getLightDampening()
                            && before.propagatesSkylightDown() == after.propagatesSkylightDown()
                            && before.isLightPermeable() == after.isLightPermeable()
                            && before.getFluidState() == after.getFluidState()
                            && !before.useShapeForLightOcclusion() && !after.useShapeForLightOcclusion(),
                            before + " -> " + after);
                    pairs++;
                }
            }
        }
        System.out.println("Verified light and height rules for " + pairs + " storage state transitions");
    }

    private void verify(Path root, int version) throws IOException {
        var original = read(root.resolve("control"), true);
        var control = inspect(root.resolve("before.tsv"), original, version);
        var expected = root.resolve("after.tsv");
        var chunk = read(root.resolve("edited/region"), true);
        var live = inspect(expected, chunk, version);
        if (root.getFileName().toString().startsWith("mounted-") && version >= 2230) verifyBedClaims(root, chunk);
        boolean devices = root.getFileName().toString().startsWith("devices-");
        String sample = root.getFileName().toString();
        boolean chestEdit = sample.startsWith("chestturn-") || sample.startsWith("chestwater-");
        boolean furnishingEdit = sample.startsWith("furnishings-");
        if (chestEdit || furnishingEdit || sample.startsWith("storage-") || sample.startsWith("machines-")) {
            // Ask the target block which entity it creates. The entity ID is
            // the only part of each saved payload that may have changed.
            for (var entry : states(expected, chunk).entrySet()) {
                var state = entry.getValue();
                var entity = ((EntityBlock) state.getBlock()).newBlockEntity(entry.getKey(), state);
                var id = BuiltInRegistries.BLOCK_ENTITY_TYPE.getKey(entity.getType());
                control.get(entry.getKey()).putString("id", id.toString());
            }
        }
        if (devices || root.getFileName().toString().startsWith("chests-")) {
            // Compare the complete saved inventory after changing just the expected type.
            for (var tile : control.values()) {
                tile.putString("id", switch (tile.getStringOr("id", "")) {
                    case "minecraft:chest" -> "minecraft:trapped_chest";
                    case "minecraft:trapped_chest" -> "minecraft:chest";
                    case "minecraft:dispenser" -> "minecraft:dropper";
                    case "minecraft:dropper" -> "minecraft:dispenser";
                    default -> throw new AssertionError(tile);
                });
            }
        }
        check(live.equals(control), "Upgraded block entity differs from control in " + root);
        var roundTrip = Files.createDirectory(root.resolve("resaved"));
        try (var file = region(roundTrip); var output = file.getChunkDataOutputStream(origin)) {
            var tag = chunk.write();
            var entities = new ListTag();
            entities.addAll(live.values());
            tag.put("block_entities", entities);
            NbtIo.write(tag, output);
        }
        var saved = read(roundTrip, false);
        var reloaded = inspect(expected, saved, version);
        if (root.getFileName().toString().startsWith("diodes-")) {
            var updates = controlTicks(original, states(root.resolve("before.tsv"), original));
            // Upgrading the eight packed-zero positions in 1.12.2 drops
            // their ticks. The raw MCA comparison covers them all. Require
            // every other position, and identical game behavior on both saves.
            check(updates.keySet().stream().filter(pos -> pos.getZ() == 1).count() == 64,
                    root + " original diode ticks " + updates.size());
            check(updates.equals(controlTicks(chunk, states(expected, chunk))), root + " edited diode ticks");
            check(updates.equals(controlTicks(saved, states(expected, saved))), root + " resaved diode ticks");
        }
        if (chestEdit || furnishingEdit || sample.startsWith("signs-") || sample.startsWith("hanging-")) {
            var before = states(root.resolve("before.tsv"), original);
            if (chestEdit) checkChestPairs(before);
            var water = waterTicks(original, before);
            check(!water.isEmpty(), "Missing control water ticks " + root);
            if (sample.startsWith("chestwater-")) water = Map.of();
            for (var stage : List.of(chunk, saved)) {
                var after = states(expected, stage);
                if (chestEdit) checkChestPairs(after);
                check(water.equals(waterTicks(stage, after)), "Water ticks after a partial edit " + root);
            }
        }
        if (root.getFileName().toString().startsWith("storage-") && version >= 3465) {
            var updates = controlTicks(original, states(root.resolve("before.tsv"), original));
            check(updates.size() == 8, root + " original brushable block updates " + updates);
            check(updates.equals(controlTicks(chunk, states(expected, chunk))), root + " edited updates");
            check(updates.equals(controlTicks(saved, states(expected, saved))), root + " resaved updates");
        }
        if (devices) {
            var updates = controlTicks(original, states(root.resolve("before.tsv"), original));
            // The game's pre-1.13 upgrade can omit the zero packed position
            // and reset delays. Check the raw schedule separately in Python.
            for (int x = 0; x < 12; x++) {
                var pos = new BlockPos(x, 16, 0);
                if (version <= 1343 && x == 0 && !updates.containsKey(pos)) continue;
                check(updates.containsKey(pos), root + " missing original activation " + pos);
                if (version > 1343) {
                    check(new Delay(4 + x, x % 3 - 1).equals(updates.get(pos)), root + " activation " + pos);
                }
            }
            check(updates.keySet().stream().allMatch(pos -> pos.getY() == 16), root);
            check(updates.equals(controlTicks(chunk, states(expected, chunk))), root + " edited activations");
            check(updates.equals(controlTicks(saved, states(expected, saved))), root + " resaved activations");
        }
        check(reloaded.equals(live), root);
        System.out.println("Verified " + root + " with " + live.size() + " live block entities");
    }

    // Let the game's own block registry, data pack tags and heightmap
    // predicates supply a reference column for every possible block state.
    private void generateHeights() throws IOException {
        try (var resources = new MultiPackResourceManager(PackType.SERVER_DATA,
                List.of(ServerPacksSource.createVanillaPackSource().fullResources()))) {
            var registries = RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY);
            TagLoader.loadTagsForExistingRegistries(resources, registries).forEach(tags -> tags.apply());
        }
        var maps = List.of(Heightmap.Types.WORLD_SURFACE, Heightmap.Types.OCEAN_FLOOR,
                Heightmap.Types.MOTION_BLOCKING, Heightmap.Types.MOTION_BLOCKING_NO_LEAVES);
        var states = BuiltInRegistries.BLOCK.stream()
                .flatMap(block -> block.getStateDefinition().getPossibleStates().stream()).toList();
        var version = SharedConstants.getCurrentVersion().dataVersion().version();
        var root = Files.createDirectories(Path.of("heights", "input", "region"));
        try (var defaults = Files.newBufferedWriter(Path.of("heights", "defaults.txt"))) {
            for (var block : BuiltInRegistries.BLOCK) defaults.write(block.defaultBlockState() + "\n");
        }
        try (var file = region(root); var expected = Files.newBufferedWriter(Path.of("heights", "expected.tsv"))) {
            for (int first = 0; first < states.size(); first += 256) {
                int slot = first / 256;
                check(slot < 1024, slot);
                var pos = new ChunkPos(slot % 32, slot / 32);
                var section = new LevelChunkSection(palettes);
                for (int i = 0; i < 256 && first + i < states.size(); i++) {
                    var state = states.get(first + i);
                    section.setBlockState(i % 16, 15, i / 16, state);
                    int flags = 0;
                    for (int k = 0; k < maps.size(); k++) {
                        if (maps.get(k).isOpaque().test(state)) flags |= 1 << k;
                    }
                    expected.write(flags + "\t" + state + "\n");
                }
                var row = new CompoundTag();
                row.putByte("Y", (byte) 0);
                row.store("block_states", palettes.blockStatesContainerCodec(), section.getStates());
                var list = new ListTag();
                list.add(row);
                var chunk = new CompoundTag();
                chunk.put("sections", list);
                chunk.putInt("DataVersion", version);
                chunk.putInt("xPos", pos.x());
                chunk.putInt("yPos", -4);
                chunk.putInt("zPos", pos.z());
                chunk.putString(version >= 5116 ? "status" : "Status", "minecraft:full");
                try (var output = file.getChunkDataOutputStream(pos)) {
                    NbtIo.write(chunk, output);
                }
            }
        }
    }

    private static String uniformBiome(SerializableChunkData chunk) {
        var section = chunk.sectionData().stream().filter(s -> s.y() == 0).findFirst().orElseThrow();
        var grid = section.chunkSection().getBiomes();
        int side = SharedConstants.getCurrentVersion().dataVersion().version() >= 5116 ? 16 : 4;
        var entry = grid.get(0, 0, 0);
        for (int y = 0; y < side; y++)
            for (int z = 0; z < side; z++)
                for (int x = 0; x < side; x++)
                    check(grid.get(x, y, z).equals(entry), chunk.chunkPos());
        return entry.unwrapKey().orElseThrow().identifier().toString();
    }

    private static String upgradedBiome(SerializableChunkData chunk, CompoundTag saved) {
        // 26.4 stores the original biomes in noise_biomes pending regeneration.
        // Reading the ordinary grid here would report plains for every ID.
        if (SharedConstants.getCurrentVersion().dataVersion().version() < 5116) return uniformBiome(chunk);
        for (var row : saved.getList("sections").orElseThrow()) {
            var section = row.asCompound().orElseThrow();
            if (section.getIntOr("Y", -1) != 0) continue;
            var pending = section.getCompound("noise_biomes").orElseThrow();
            var palette = pending.getList("palette").orElseThrow();
            check(palette.size() == 1, section);
            return palette.getString(0).orElseThrow();
        }
        throw new AssertionError(chunk.chunkPos());
    }

    private void verifyBiomeUpgrades() throws IOException {
        var cases = Files.readAllLines(Path.of("upgrades.tsv"));
        int checked = 0;
        for (var row : cases) {
            String[] fields = row.split("\\t");
            var path = Path.of(fields[0], "region");
            var control = read(Path.of("original-" + fields[0], "region"), false);
            var output = Files.createDirectories(Path.of("upgraded-" + fields[0], "region"));
            try (var file = region(path); var result = region(output)) {
                String modern = uniformBiome(read(file, origin, false));
                check(!modern.equals(uniformBiome(control)), row);
                try (var out = result.getChunkDataOutputStream(origin)) {
                    NbtIo.write(control.write(), out);
                }
                for (int i = 1; i < fields.length; i++) {
                    var pos = new ChunkPos(i, 0);
                    var chunk = read(file, pos, true);
                    var saved = chunk.write();
                    var upgraded = upgradedBiome(chunk, saved);
                    check(upgraded.equals(modern), "Biome " + fields[0] + " from " + fields[i]
                            + " upgraded to " + upgraded + ", editor chose " + modern);
                    try (var out = result.getChunkDataOutputStream(pos)) {
                        NbtIo.write(saved, out);
                    }
                    checked++;
                }
            }
        }
        System.out.println("Minecraft matched " + checked + " upgrades against " + cases.size() + " palette edits");
    }

    private void verifyBiomeNames(Path root) throws IOException {
        var names = Files.readAllLines(root.resolve("names.txt"));
        var registry = lookup.lookupOrThrow(Registries.BIOME).listElements()
                .map(holder -> holder.key().identifier().toString()).sorted().toList();
        check(names.equals(registry), "files " + names + ", game " + registry);
        int side = SharedConstants.getCurrentVersion().dataVersion().version() >= 5116 ? 16 : 4;
        for (int i = 0; i < names.size(); i++) {
            var chunk = read(root.resolve(Integer.toString(i)).resolve("region"), false);
            var actual = uniformBiome(chunk);
            check(actual.equals(names.get(i)), names.get(i) + " loaded as " + actual);
        }
        System.out.println("Minecraft decoded " + names.size() + " biome names in "
                + names.size() * side * side * side + " cells");
    }

    private void verifyBlending(Path root) throws IOException {
        for (var line : Files.readAllLines(root.resolve("ranges.txt"))) {
            var parts = line.split(" ");
            int bottom = Integer.parseInt(parts[1]), end = Integer.parseInt(parts[2]);
            var height = LevelHeightAccessor.create(bottom * 16, (end - bottom) * 16);
            try (var file = region(root.resolve(parts[0]).resolve("region"));
                 var input = file.getChunkDataInputStream(origin)) {
                var data = NbtIo.read(input);
                for (int save = 0; save < 2; save++) {
                    var chunk = SerializableChunkData.parse(height, palettes, data);
                    check(chunk != null && chunk.blendingData() != null, line);
                    var area = BlendingData.unpack(chunk.blendingData()).getAreaWithOldGeneration();
                    check(area.getMinY() == height.getMinY() && area.getHeight() == height.getHeight(),
                            line + " got " + chunk.blendingData());
                    if (save == 0) data = chunk.write();
                }
            }
        }
        System.out.println("Minecraft decoded and resaved the expected blending height ranges");
    }

    private void verifyStatuses(Path root) throws IOException {
        var accepted = Files.readAllLines(root.resolve("accepted.txt"));
        var registry = BuiltInRegistries.CHUNK_STATUS;
        var expected = registry.keySet().stream().map(Object::toString).sorted().toList();
        check(accepted.stream().sorted().toList().equals(expected),
                "editor " + accepted + ", game " + expected);
        for (int i = 0; i < accepted.size(); i++) {
            var chunk = read(root.resolve("status-" + i).resolve("region"), false);
            var actual = registry.getKey(chunk.chunkStatus());
            check(accepted.get(i).equals(String.valueOf(actual)), accepted.get(i) + " loaded as " + actual);
        }
        System.out.println("Minecraft decoded all " + accepted.size() + " registered chunk stages");
    }

    private void verifyBiomeGrids() throws IOException {
        int side = SharedConstants.getCurrentVersion().dataVersion().version() >= 5116 ? 16 : 4;
        var names = List.of("plains", "badlands", "swamp", "jungle", "desert");
        int checked = 0;
        for (int size : List.of(2, 3, 5)) {
            for (String folder : List.of("input", "edited", "cleared", "resaved")) {
                var path = Path.of("grid-" + size, folder, "region");
                var chunk = read(path, false);
                if (folder.equals("cleared")) {
                    var resaved = Files.createDirectories(Path.of("grid-" + size, "resaved", "region"));
                    try (var file = region(resaved); var output = file.getChunkDataOutputStream(origin)) {
                        NbtIo.write(chunk.write(), output);
                    }
                }
                check(chunk.chunkStatus() == net.minecraft.world.level.chunk.status.ChunkStatus.FULL, path);
                var section = chunk.sectionData().stream().filter(s -> s.y() == 0).findFirst().orElseThrow();
                var grid = section.chunkSection().getBiomes();
                var block = folder.equals("cleared") || folder.equals("resaved") ? Blocks.AIR : Blocks.GRASS_BLOCK;
                for (int i = 0; i < 4096; i++) {
                    var state = section.chunkSection().getBlockState(i & 15, i >> 8, (i >> 4) & 15);
                    check(state.getBlock() == block, state);
                }
                for (int y = 0; y < side; y++) {
                    for (int z = 0; z < side; z++) {
                        for (int x = 0; x < side; x++) {
                            var actual = grid.get(x, y, z).unwrapKey().orElseThrow().identifier();
                            var expected = folder.equals("edited") ? "swamp" : names.get((x + 3 * z + y) % size);
                            check(actual.getPath().equals(expected), actual);
                            checked++;
                        }
                    }
                }
            }
        }
        System.out.println("Minecraft decoded " + checked + " biome cells across original, edited, cleared and resaved sections");
    }

    private void verifyRetrogen() throws IOException {
        if (SharedConstants.getCurrentVersion().dataVersion().version() < 5116) return;
        var root = Path.of("retrogen");
        for (String name : List.of("input", "edited", "expanded", "reduced", "completed", "rewound", "sparse", "filled")) {
            var chunk = read(root.resolve(name).resolve("region"), false);
            var resaved = Files.createDirectories(root.resolve(name + "-resaved").resolve("region"));
            try (var file = region(resaved); var output = file.getChunkDataOutputStream(origin)) {
                NbtIo.write(chunk.write(), output);
            }
            var reloaded = read(resaved, false);
            check(reloaded.chunkStatus() == chunk.chunkStatus(), name);
            if (name.equals("filled")) {
                for (var saved : List.of(chunk, reloaded)) {
                    int blocks = 0;
                    for (var section : saved.sectionData()) {
                        int y = section.y();
                        if (y < -4 || y > -2) continue;
                        for (int i = 0; i < 4096; i++) {
                            var state = section.chunkSection().getBlockState(i & 15, i >> 8, (i >> 4) & 15);
                            check(state.getBlock() == Blocks.GLASS, state);
                            blocks++;
                        }
                    }
                    check(blocks == 12288, blocks);
                }
            }
        }
    }

    private static void checkAirSections(SerializableChunkData chunk, int version) {
        int low = version < 2834 ? 0 : -4;
        int high = version < 2834 ? 15 : 5;
        int count = 0;
        for (var section : chunk.sectionData()) {
            int y = section.y();
            if (y < low || y > high) continue;
            var expected = y == 2 ? Blocks.STONE : Blocks.GLASS;
            for (int i = 0; i < 4096; i++) {
                var state = section.chunkSection().getBlockState(i & 15, i >> 8, (i >> 4) & 15);
                if (state.getBlock() != expected) {
                    throw new AssertionError(version + " section " + y + " index " + i + " got " + state);
                }
            }
            count++;
        }
        check(count == high - low + 1, version);
    }

    private void verifyAir(Path root, int version) throws IOException {
        var chunk = read(root.resolve("edited/region"), true);
        checkAirSections(chunk, version);
        var resaved = Files.createDirectory(root.resolve("resaved"));
        try (var file = region(resaved); var output = file.getChunkDataOutputStream(origin)) {
            NbtIo.write(chunk.write(), output);
        }
        checkAirSections(read(resaved, false), version);
        System.out.println("Verified " + root + " through upgrade and second save");
    }

    // A mixed edit invalidates the section. Let the game rescan actual edited
    // block states and check that it reuses each existing villager claim.
    private void verifyBedClaims(Path root, SerializableChunkData chunk) throws IOException {
        CompoundTag points;
        try (var file = region(root.resolve("edited/poi")); var input = file.getChunkDataInputStream(origin)) {
            var raw = NbtIo.read(input);
            points = DataFixTypes.POI_CHUNK.updateToCurrentVersion(
                    DataFixers.getDataFixer(), raw, raw.getInt("DataVersion").orElseThrow());
        }
        int count = 0;
        for (var terrain : chunk.sectionData()) {
            int y = terrain.y();
            if (y < 0 || y >= 16) continue;
            var sites = readSites(points, y);
            sites.refresh(add -> {
                for (var pos : BlockPos.betweenClosed(0, y * 16, 0, 15, y * 16 + 15, 15)) {
                    var state = terrain.chunkSection().getBlockState(pos.getX(), pos.getY() & 15, pos.getZ());
                    PoiTypes.forState(state).ifPresent(type -> add.accept(pos.immutable(), type));
                }
            });
            var homes = sites.pack().records();
            check(sites.isValid() && homes.size() == 1, root + " section " + y);
            var home = homes.getFirst();
            checkHome(home.poiType(), home.pos());
            check(home.pos().equals(new BlockPos(7, y * 16, 0)), home.pos());
            check(home.freeTickets() == 1 - (y & 1), root + " bed claim at " + home.pos());
            count++;
        }
        check(count == 16, root);
    }

    // PoiTypes.HOME changed from a key to a holder in 26.4. Check the
    // registered identifier directly on both versions.
    private static void checkHome(Holder<PoiType> type, BlockPos pos) {
        var id = type.unwrapKey().orElseThrow().identifier();
        check(id.toString().equals("minecraft:home"), pos + " has POI type " + id);
    }

    private static PoiSection readSites(CompoundTag chunk, int y) {
        var access = RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY);
        var ops = access.createSerializationContext(NbtOps.INSTANCE);
        var tag = chunk.getCompoundOrEmpty("Sections").getCompoundOrEmpty(Integer.toString(y));
        return PoiSection.Packed.CODEC.parse(ops, tag).getOrThrow().unpack(() -> {});
    }

    private static void verifyHomes(CompoundTag chunk, BlockPos bed) {
        var section = readSites(chunk, 5);
        check(section.isValid(), bed);
        // Unpacking indexes by position. Repacking must retain both distinct homes.
        var expected = new HashMap<>(Map.of(bed, 0, bed.west(), 1));
        for (var record : section.pack().records()) {
            checkHome(record.poiType(), record.pos());
            check(Integer.valueOf(record.freeTickets()).equals(expected.remove(record.pos())), record.pos());
        }
        check(expected.isEmpty(), expected);
    }

    private <T> void verifyMemory(CompoundTag mob, MemoryModuleType<T> type, T expected) {
        var ops = lookup.createSerializationContext(NbtOps.INSTANCE);
        var brain = mob.read(LivingEntity.TAG_BRAIN, Brain.Packed.CODEC, ops).orElseThrow();
        check(ExpirableValue.of(expected, 55L).equals(brain.memories().get(type)), mob);
    }

    private void verifyAnger(CompoundTag warden, UUID copy, UUID outside) {
        var codec = AngerManagement.codec(entity -> true);
        var anger = warden.read("anger", codec).orElseThrow();
        var saved = codec.encodeStart(NbtOps.INSTANCE, anger).getOrThrow().asCompound().orElseThrow();
        var suspects = saved.getList("suspects").orElseThrow();
        var scores = new HashMap<>(Map.of(copy, 75, outside, 50));
        for (var entry : suspects) {
            var suspect = entry.asCompound().orElseThrow();
            var id = suspect.read("uuid", UUIDUtil.CODEC).orElseThrow();
            check(suspect.getInt("anger").orElseThrow().equals(scores.remove(id)), suspect);
        }
        check(scores.isEmpty(), scores);
    }

    private void verifyTarget(CompoundTag tag, Block block, BlockPos pos, String field, UUID expected) {
        var state = block.defaultBlockState();
        check(tag.getInt("x").orElseThrow() == pos.getX() && tag.getInt("y").orElseThrow() == pos.getY()
                && tag.getInt("z").orElseThrow() == pos.getZ(), tag);
        var entity = BlockEntity.loadStatic(pos, state, tag, lookup);
        check(entity != null && entity.getType().isValid(state), tag);
        var saved = entity.saveWithFullMetadata(lookup);
        check(saved.read(field, UUIDUtil.CODEC).orElseThrow().equals(expected), saved);
    }

    private static CompoundTag upgradeTarget(DSL.TypeReference type, CompoundTag tag, int version) {
        var current = SharedConstants.getCurrentVersion().dataVersion().version();
        return DataFixers.getDataFixer().update(type, new Dynamic<>(NbtOps.INSTANCE, tag), version, current)
                .getValue().asCompound().orElseThrow();
    }

    private void verifyTargets() throws IOException {
        for (String name : List.of("stationary", "shifted")) {
            Path root = Path.of("targets", name);
            var heart = name.equals("stationary") ? new BlockPos(61, 93, 122) : new BlockPos(93, 93, 74);
            var conduit = heart.below(33);
            var actors = NbtIo.readCompressed(root.resolve("entities.dat"), NbtAccounter.create(1 << 20))
                    .getList("Entities").orElseThrow();
            var tiles = NbtIo.readCompressed(root.resolve("region.dat"), NbtAccounter.create(1 << 20))
                    .getList("block_entities").orElseThrow();
            var creaking = actors.getCompound(0).orElseThrow();
            var drowned = actors.getCompound(1).orElseThrow();
            var a = creaking.read("UUID", UUIDUtil.CODEC).orElseThrow();
            var b = drowned.read("UUID", UUIDUtil.CODEC).orElseThrow();
            check(!a.equals(b) && !a.equals(new UUID(1, 2)) && !b.equals(new UUID(3, 4)), actors);
            check(creaking.read("home_pos", BlockPos.CODEC).orElseThrow().equals(heart), creaking);
            verifyTarget(tiles.getCompound(0).orElseThrow(), Blocks.CREAKING_HEART, heart, "creaking", a);
            verifyTarget(tiles.getCompound(1).orElseThrow(), Blocks.CONDUIT, conduit, "Target", b);
            var first = TagValueInput.create(ProblemReporter.DISCARDING, lookup, creaking);
            var second = TagValueInput.create(ProblemReporter.DISCARDING, lookup, drowned);
            check(EntityReference.read(first, "last_hurt_by_mob").getUUID().equals(b), creaking);
            check(EntityReference.read(second, "last_hurt_by_mob").getUUID().equals(a), drowned);
            check(EntityReference.read(first, "last_hurt_by_player").getUUID().equals(new UUID(5, 6)), creaking);
            check(creaking.getInt("ticks_since_last_hurt_by_mob").orElseThrow() == 17, creaking);

            var old = NbtIo.readCompressed(root.resolve("legacy.dat"), NbtAccounter.create(1 << 20));
            int version = old.getInt("DataVersion").orElseThrow();
            var level = old.getCompound("Level").orElseThrow();
            var mob = upgradeTarget(References.ENTITY,
                    level.getList("Entities").orElseThrow().getCompound(0).orElseThrow(), version);
            var tile = upgradeTarget(References.BLOCK_ENTITY,
                    level.getList("TileEntities").orElseThrow().getCompound(0).orElseThrow(), version);
            var id = mob.read("UUID", UUIDUtil.CODEC).orElseThrow();
            check(!id.equals(new UUID(-1, 2)), mob);
            verifyTarget(tile, Blocks.CONDUIT, conduit, "Target", id);
            System.out.println("Minecraft reloaded " + name + " creaking heart, modern and legacy conduit targets and combat links");
        }
    }

    private static void checkCompass(LodestoneTracker tracker, GlobalPos expected) {
        check(tracker != null && !tracker.tracked() && tracker.target().orElseThrow().equals(expected), expected);
    }

    private void verifyCompasses() throws IOException {
        var ops = lookup.createSerializationContext(NbtOps.INSTANCE);
        var origin = new BlockPos(61, 93, 122);
        var remote = GlobalPos.of(Level.END, origin);
        for (String name : List.of("copy", "shift")) {
            var local = GlobalPos.of(Level.OVERWORLD, name.equals("copy") ? origin : origin.offset(32, 0, -48));
            for (int version : new int[]{3819, 3821, 3953}) {
                var chest = NbtIo.readCompressed(Path.of(name, Integer.toString(version), "tile.dat"),
                        NbtAccounter.create(1 << 20));
                var items = chest.getList("Items").orElseThrow();
                for (int slot = 0; slot < 2; slot++) {
                    var raw = items.getCompound(slot).orElseThrow();
                    var upgraded = upgradeTarget(References.ITEM_STACK, raw, version);
                    var stack = ItemStack.CODEC.parse(ops, upgraded).getOrThrow();
                    var tracker = version == 3953
                            ? stack.get(DataComponents.USE_REMAINDER).convertInto().get(DataComponents.LODESTONE_TRACKER)
                            : stack.get(DataComponents.LODESTONE_TRACKER);
                    checkCompass(tracker, slot == 0 ? local : remote);
                }
            }
            for (String folder : List.of("legacy-nest", "nest")) {
                var chest = NbtIo.readCompressed(Path.of(name, folder, "tile.dat"), NbtAccounter.create(1 << 20));
                var raw = chest.getList("Items").orElseThrow().getCompound(0).orElseThrow();
                var item = folder.equals("legacy-nest") ? upgradeTarget(References.ITEM_STACK, raw, 3700) : raw;
                var stack = ItemStack.CODEC.parse(ops, item).getOrThrow();
                var saved = ItemStack.CODEC.encodeStart(ops, stack).getOrThrow().asCompound().orElseThrow();
                var parts = saved.getCompound("components").orElseThrow();
                var hive = parts.getCompound("minecraft:block_entity_data").orElseThrow();
                var bee = parts.getList("minecraft:bees").orElseThrow().getCompound(0).orElseThrow()
                        .getCompound("entity_data").orElseThrow();
                var target = local.pos();
                check(hive.read("flower_pos", BlockPos.CODEC).orElseThrow().equals(target.west(2)), saved);
                check(bee.read("flower_pos", BlockPos.CODEC).orElseThrow().equals(target.west()), saved);
                check(bee.read("hive_pos", BlockPos.CODEC).orElseThrow().equals(target), saved);
            }
            var vault = NbtIo.readCompressed(Path.of(name, "vault", "tile.dat"), NbtAccounter.create(1 << 20));
            var key = vault.read("config", VaultConfig.CODEC, ops).orElseThrow().keyItem();
            var display = vault.read("shared_data", VaultSharedData.CODEC, ops).orElseThrow().getDisplayItem();
            var server = vault.read("server_data", VaultServerData.CODEC, ops).orElseThrow();
            var rewards = VaultServerData.CODEC.encodeStart(ops, server).getOrThrow().asCompound()
                    .orElseThrow().getList("items_to_eject").orElseThrow();
            check(rewards.size() == 2, rewards);
            var first = ItemStack.CODEC.parse(ops, rewards.get(0)).getOrThrow();
            var second = ItemStack.CODEC.parse(ops, rewards.get(1)).getOrThrow();
            for (var stack : List.of(key, display, first)) {
                checkCompass(stack.get(DataComponents.LODESTONE_TRACKER), local);
            }
            checkCompass(second.get(DataComponents.LODESTONE_TRACKER), remote);
        }
        System.out.println("Minecraft verified 20 compass targets and 12 links in carried nests after copies and offset imports");
    }

    private void verifyListeners(Path root, Vec3 expected) throws IOException {
        var ops = lookup.createSerializationContext(NbtOps.INSTANCE);
        var actors = NbtIo.readCompressed(root.resolve("entities.dat"), NbtAccounter.create(1 << 20))
                .getList("Entities").orElseThrow();
        var tiles = NbtIo.readCompressed(root.resolve("region.dat"), NbtAccounter.create(1 << 20))
                .getList("block_entities").orElseThrow();
        var stand = actors.getCompound(0).orElseThrow();
        var copy = stand.read("UUID", UUIDUtil.CODEC).orElseThrow();
        var outside = new UUID(3, 4);
        check(!copy.equals(new UUID(1, 2)), copy);
        check(stand.read("current_explosion_impact_pos", Vec3.CODEC).orElseThrow().equals(expected), stand);

        var warden = actors.getCompound(1).orElseThrow();
        verifyAnger(warden, copy, outside);
        verifyMemory(actors.getCompound(3).orElseThrow(), MemoryModuleType.ANGRY_AT, copy);
        verifyMemory(actors.getCompound(4).orElseThrow(), MemoryModuleType.LIKED_PLAYER, outside);
        var golem = actors.getCompound(5).orElseThrow();
        var sites = Set.of(GlobalPos.of(Level.OVERWORLD, BlockPos.containing(expected)),
                GlobalPos.of(Level.END, new BlockPos(61, 93, 122)));
        verifyMemory(golem, MemoryModuleType.VISITED_BLOCK_POSITIONS, sites);
        verifyMemory(golem, MemoryModuleType.UNREACHABLE_TRANSPORT_BLOCK_POSITIONS, sites);
        verifyMemory(actors.getCompound(6).orElseThrow(), MemoryModuleType.BREEZE_JUMP_TARGET,
                BlockPos.containing(expected));

        verifyMemory(actors.getCompound(8).orElseThrow(), MemoryModuleType.ANGRY_AT, copy);
        var villager = actors.getCompound(7).orElseThrow();
        var village = GlobalPos.of(Level.OVERWORLD, BlockPos.containing(expected));
        verifyMemory(villager, MemoryModuleType.HOME, village);
        verifyMemory(villager, MemoryModuleType.JOB_SITE, village);
        verifyMemory(villager, MemoryModuleType.MEETING_POINT, village);
        verifyMemory(villager, MemoryModuleType.POTENTIAL_JOB_SITE,
                GlobalPos.of(Level.END, new BlockPos(61, 93, 122)));

        for (var listener : List.of(warden, tiles.getCompound(0).orElseThrow())) {
            var data = listener.read("listener", VibrationSystem.Data.CODEC, ops).orElseThrow();
            var active = data.getCurrentVibration();
            var queued = data.getSelectionStrategy().chosenCandidate(15).orElseThrow();
            check(data.getTravelTimeInTicks() == 2, listener);
            check(active.pos().equals(expected) && queued.pos().equals(expected), listener);
            check(copy.equals(active.uuid()) && outside.equals(active.projectileOwnerUuid()), active);
            check(outside.equals(queued.uuid()) && copy.equals(queued.projectileOwnerUuid()), queued);
        }

        var trader = actors.getCompound(2).orElseThrow();
        var offers = trader.read("Offers", MerchantOffers.CODEC, ops).orElseThrow();
        check(offers.size() == 3, trader);
        for (var offer : offers) {
            var local = offer.getBaseCostA().get(DataComponents.LODESTONE_TRACKER).target().orElseThrow();
            var remote = offer.getCostB().get(DataComponents.LODESTONE_TRACKER).target().orElseThrow();
            var crossbow = offer.getResult().get(DataComponents.BUNDLE_CONTENTS).items().getFirst();
            var arrow = crossbow.get(DataComponents.CHARGED_PROJECTILES).items().getFirst();
            var compass = arrow.get(DataComponents.USE_REMAINDER).convertInto();
            var nested = compass.get(DataComponents.LODESTONE_TRACKER).target().orElseThrow();
            check(local.dimension().equals(Level.OVERWORLD) && local.pos().equals(BlockPos.containing(expected)), local);
            check(remote.dimension().equals(Level.END) && remote.pos().equals(new BlockPos(61, 93, 122)), remote);
            check(nested.equals(local), nested);
        }

        var spawner = tiles.getCompound(1).orElseThrow();
        var state = spawner.read(TrialSpawnerStateData.Packed.MAP_CODEC, ops).orElseThrow();
        check(state.currentMobs().equals(Set.of(copy)), state);
        var config = spawner.read("normal_config", TrialSpawnerConfig.DIRECT_CODEC, ops).orElseThrow();
        var potential = config.spawnPotentialsDefinition().unwrap().getFirst().value();
        for (var spawn : List.of(state.nextSpawnData().orElseThrow(), potential)) {
            check(spawn.entityToSpawn().read("Pos", Vec3.CODEC).orElseThrow().equals(expected), spawn);
        }
    }

    private static CompoundTag upgrade(DataFixTypes type, Path input, Path output) throws IOException {
        var record = NbtIo.readCompressed(input, NbtAccounter.create(1 << 20));
        int version = record.getInt("DataVersion").orElseThrow();
        var updated = type.updateToCurrentVersion(DataFixers.getDataFixer(), record, version);
        updated.putInt("DataVersion", SharedConstants.getCurrentVersion().dataVersion().version());
        Files.createDirectories(output.getParent());
        try (var out = Files.newOutputStream(output, java.nio.file.StandardOpenOption.CREATE_NEW)) {
            NbtIo.writeCompressed(updated, out);
        }
        return updated;
    }

    public static void main(String[] args) throws IOException {
        try {
            SharedConstants.tryDetectVersion();
            Bootstrap.bootStrap();
            var test = new VanillaCheck();
            if (args.length == 1 && args[0].equals("--placements")) {
                test.generateHeights();
                return;
            }
            if (args.length == 2 && List.of("--verify-placements", "--upgrade-placements").contains(args[0])) {
                test.verifyPlacements(Integer.parseInt(args[1]), args[0].equals("--upgrade-placements"));
                return;
            }
            if (args.length > 1 && args[0].equals("--materials")) {
                for (int i = 1; i < args.length; i++) {
                    check(args[i].matches("(materials|doors|buildings|mechanisms|attachments|notes|rails)-[0-9]{3,4}"), args[i]);
                    test.verifyMaterials(Path.of(args[i]));
                }
                return;
            }
            if (args.length > 1 && List.of("--storage", "--command-modes", "--diodes", "--signs").contains(args[0])) {
                if (args[0].equals("--storage")) verifyStorageSettings();
                String prefix = args[0].equals("--command-modes") ? "commands-" : args[0].substring(2) + "-";
                for (int i = 1; i < args.length; i++) {
                    String kind = prefix.equals("storage-") ? "(storage|machines|chestwater|chestturn|furnishings)-" : prefix;
                    if (prefix.equals("signs-")) kind = "(signs|hanging)-";
                    check(args[i].matches(kind + "[0-9]{4}"), args[i]);
                    test.verify(Path.of(args[i]), Integer.parseInt(args[i].substring(args[i].lastIndexOf('-') + 1)));
                }
                return;
            }
            if (args.length == 1 && args[0].equals("--biome-upgrades")) {
                test.verifyBiomeUpgrades();
                return;
            }
            if (args.length == 1 && args[0].equals("--biome-names")) {
                test.verifyBiomeNames(Path.of("."));
                return;
            }
            if (args.length == 1 && args[0].equals("--blending")) {
                test.verifyBlending(Path.of("."));
                return;
            }
            if (args.length == 1 && args[0].equals("--chunk-status")) {
                test.verifyStatuses(Path.of("."));
                return;
            }
            if (args.length == 1 && args[0].equals("--biome-grids")) {
                test.verifyBiomeGrids();
                return;
            }
            if (args.length == 1 && args[0].equals("--fastanvil")) {
                test.verifyRegion("FastAnvil", 0, 0, 225, 1546603, Map.of(Blocks.STONE, Blocks.GOLD_BLOCK));
                return;
            }
            if (args.length == 1 && args[0].equals("--rust-anvil")) {
                test.verifyRegion("rust-anvil", 8, -9, 1024, 69609, Map.of(
                        Blocks.WHEAT, Blocks.CARROTS,
                        Blocks.MELON_STEM, Blocks.PUMPKIN_STEM,
                        Blocks.PUMPKIN_STEM, Blocks.MELON_STEM,
                        Blocks.SMOOTH_STONE_SLAB, Blocks.QUARTZ_SLAB,
                        Blocks.PRISMARINE_BRICK_SLAB, Blocks.QUARTZ_SLAB,
                        Blocks.OAK_FENCE, Blocks.SPRUCE_FENCE,
                        Blocks.OAK_LEAVES, Blocks.DARK_OAK_LEAVES,
                        Blocks.ACACIA_LEAVES, Blocks.DARK_OAK_LEAVES,
                        Blocks.CHIPPED_ANVIL, Blocks.ANVIL,
                        Blocks.DAMAGED_ANVIL, Blocks.ANVIL));
                return;
            }
            if (args.length == 1 && args[0].equals("--compasses")) {
                test.verifyCompasses();
                return;
            }
            test.verifyTargets();
            test.verifyListeners(Path.of("copy"), new Vec3(61.5, 93.25, 122.75));
            test.verifyListeners(Path.of("shift"), new Vec3(93.5, 93.25, 74.75));
            System.out.println("Minecraft decoded copied and shifted memories, anger, listeners, impact positions, trades and trial spawners");
            if (args.length == 1 && args[0].equals("--entity-links")) return;
            String player = "00000000-0000-0002-0000-000000000003.dat";
            upgrade(DataFixTypes.PLAYER, Path.of("old/playerdata").resolve(player),
                    Path.of("upgraded/players/data").resolve(player));
            for (String name : List.of("stationary", "moved")) {
                upgrade(DataFixTypes.ENTITY_CHUNK, Path.of("old", name + ".dat"), Path.of("upgraded", name + ".dat"));
                upgrade(DataFixTypes.CHUNK, Path.of("old", name + "-spawners.dat"),
                        Path.of("upgraded", name + "-spawners.dat"));
                var points = upgrade(DataFixTypes.POI_CHUNK, Path.of("old", name + "-poi.dat"),
                        Path.of("upgraded", name + "-poi.dat"));
                verifyHomes(points, name.equals("moved") ? new BlockPos(93, 93, 74) : new BlockPos(61, 93, 122));
            }
            test.verifyBiomeGrids();
            test.verifyBiomeNames(Path.of("biome-names"));
            test.verifyBlending(Path.of("blending"));
            test.verifyStatuses(Path.of("statuses"));
            test.verifyRetrogen();
            test.verifyCompasses();
            for (String sample : args) {
                check(sample.matches("(shulkers|chests|devices|storage|machines|chestwater|chestturn|furnishings|commands|diodes|mounted|signs|hanging|materials|doors|buildings|mechanisms|attachments|notes|rails|air)-[0-9]{3,4}"), sample);
                int version = Integer.parseInt(sample.split("-")[1]);
                if (sample.startsWith("air-")) test.verifyAir(Path.of(sample), version);
                else if (sample.matches("(materials|doors|buildings|mechanisms|attachments|notes|rails)-[0-9]{3,4}")) test.verifyMaterials(Path.of(sample));
                else test.verify(Path.of(sample), version);
            }
            test.generateHeights();
        } finally {
            Util.shutdownExecutors();
        }
    }
}
