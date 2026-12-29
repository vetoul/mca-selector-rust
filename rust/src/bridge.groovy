// Adapter for the Groovy runtime and public chunk API in a user-supplied
// MCA Selector JAR. Selection, world I/O and staging stay in Rust.
import com.google.gson.JsonArray
import com.google.gson.JsonObject
import com.google.gson.JsonParser
import com.google.gson.JsonPrimitive
import groovy.transform.CompileDynamic
import groovy.transform.CompileStatic
import java.lang.invoke.MethodHandle
import java.lang.invoke.MethodHandles
import java.lang.invoke.MethodType
import java.util.concurrent.FutureTask
import javax.script.ScriptContext
import javax.script.ScriptException
import net.querz.mcaselector.ui.Color
import org.codehaus.groovy.runtime.MetaClassHelper
import javax.script.SimpleBindings
import org.codehaus.groovy.control.CompilerConfiguration
import org.codehaus.groovy.jsr223.GroovyCompiledScript
import org.codehaus.groovy.jsr223.GroovyScriptEngineImpl
import net.querz.mcaselector.config.ConfigProvider
import net.querz.mcaselector.config.GlobalConfig
import net.querz.mcaselector.config.WorldConfig
import net.querz.mcaselector.io.WorldDirectories
import net.querz.mcaselector.io.mca.*
import net.querz.mcaselector.overlay.Overlay
import net.querz.mcaselector.overlay.OverlayType
import net.querz.mcaselector.overlay.overlays.PathOverlay
import net.querz.mcaselector.util.point.Point2i
import net.querz.nbt.CollectionTag
import net.querz.nbt.CompoundTag
import net.querz.nbt.NumberTag
import net.querz.nbt.Tag

@CompileStatic
final class McaSelectorBridge {
    private static final int ACK = 0x4D434131
    private static final DataInputStream input = new DataInputStream(new BufferedInputStream(System.in))
    private static final DataOutputStream output = new DataOutputStream(new BufferedOutputStream(System.out))
    private final int[] results = new int[64]
    private byte[] scratch = new byte[8192]
    private GroovyScriptEngineImpl engine
    private MetaClass methods
    private String mode
    private boolean gate

    static void main(String[] args) {
        // Keep script input and diagnostics separate from the binary protocol.
        System.setOut(System.err)
        System.setIn(InputStream.nullInputStream())
        // The Windows parent verifies the launcher and JVM before sending paths.
        output.writeInt((int) ProcessHandle.current().pid())
        output.flush()
        try {
            // Rust always sends the terrain path first. Read it before starting
            // any helpers, without a dynamic Groovy cast for an optional path.
            File region = new File(text())
            // The bridge constructor initializes Groovy's metaclass registry.
            // Overlap just that work with Java's independent configuration.
            def startup = new FutureTask<McaSelectorBridge>(McaSelectorBridge::new)
            new Thread(startup, 'Groovy startup').start()
            ConfigProvider.WORLD.setWorldDirs(new WorldDirectories(region, directory(), directory()))
            McaSelectorBridge bridge = startup.get()
            bridge.start(args[0])
            bridge.serve()
        } catch (Throwable error) {
            // The desktop has no terminal. A bounded diagnostic takes the place
            // of a response header. Sample values and timestamps are unrestricted.
            byte[] message = error.toString().take(1024).getBytes('UTF-8')
            output.writeInt(-1)
            output.writeInt(message.length)
            output.write(message)
            output.flush()
            throw error
        }
    }

    private static String text() {
        byte[] bytes = new byte[input.readInt()]
        input.readFully(bytes)
        return new String(bytes, 'UTF-8')
    }

    private static File directory() {
        String path = text()
        return path.isEmpty() ? null : new File(path)
    }

    private void readView(WorldConfig world) {
        world.setRenderHeight(input.readInt())
        world.setRenderCaves(input.readBoolean())
        world.setRenderLayerOnly(input.readBoolean())
        world.setShade(input.readBoolean())
        world.setShadeWater(input.readBoolean())
        world.setShadeAltitude(input.readBoolean())
    }

    private void readPresets() {
        int count = input.readUnsignedByte()
        if (count == 0) return // Java's unconfigured list is null.
        List<Overlay> presets = new ArrayList<>(count)
        for (int i = 0; i < count; i++) {
            OverlayType type = OverlayType.getByName(text())
            if (type == null || type == OverlayType.SCRIPT) throw new IOException('Invalid overlay preset')
            Overlay preset = type == OverlayType.PATH ? new McaSelectorPath() : type.instance()
            preset.setActive(input.readBoolean())
            long low = input.readLong()
            long high = input.readLong()
            // Preserve wider native ranges as text. A value Java cannot
            // represent stays unset so isValid() cannot accept a wrapped range.
            preset.setRawMin(Long.toString(low))
            preset.setRawMax(Long.toString(high))
            if (low >= Integer.MIN_VALUE && low <= Integer.MAX_VALUE) preset.setMinInt((int) low)
            if (high >= Integer.MIN_VALUE && high <= Integer.MAX_VALUE) preset.setMaxInt((int) high)
            preset.setMinHue(input.readFloat())
            preset.setMaxHue(input.readFloat())
            String raw = text()
            if (type == OverlayType.BLOCK_AMOUNT) {
                preset.setRawMultiValues(raw)
                preset.setMultiValues(text().split(','))
            } else if (type == OverlayType.PATH) {
                ((McaSelectorPath) preset).install(raw, text())
            }
            presets.add(preset)
        }
        ConfigProvider.OVERLAY.setOverlays(presets)
    }

    @CompileDynamic
    private void readStyle(WorldConfig world) {
        world.setSmoothRendering(input.readBoolean())
        world.setSmoothOverlays(input.readBoolean())
        world.setShowNonexistentRegions(input.readBoolean())
        world.setStructureIconSize(input.readUnsignedByte())
        world.setStructureIconBorderSize(input.readUnsignedByte())
        world.setRenderHeaderOnlyZoomLevel(input.readUnsignedByte())
        world.setTileMapBackground(text())
        world.setZoomLevelLODColor(McaSelectorColors.fromRgba(input.readInt()))
    }

    @CompileDynamic
    private void readDesktop(boolean graphics) {
        def world = ConfigProvider.WORLD
        def global = ConfigProvider.GLOBAL
        readStyle(world)
        if (input.readBoolean()) {
            // A saved default is an independent view. Never open preferences
            // from the Java installation or attach the active world's paths.
            def saved = new WorldConfig()
            readView(saved)
            readStyle(saved)
            ConfigProvider.DEFAULT_WORLD = saved
        }
        global.setShowChunkGrid(input.readBoolean())
        global.setShowRegionGrid(input.readBoolean())
        global.setShowCoordinates(input.readBoolean())
        Locale locale = Locale.forLanguageTag(text().replace('_', '-'))
        String coordinates = text()
        if (!coordinates.isEmpty()) global.setCoordinateStyle(coordinates)
        global.setProcessThreads(input.readInt())
        global.setWriteThreads(input.readInt())
        global.setMaxLoadedFiles(input.readInt())
        setDebugFlag(global, input.readBoolean())
        int chunk = input.readInt()
        int region = input.readInt()
        int paste = input.readInt()

        // Loading Java's StructureRegistry would also load JavaFX images.
        // Rust sends the same menu keys, including the default-on entries.
        int groups = input.readInt()
        def icons = global.getStructureIcons()
        for (int i = 0; i < groups; i++) {
            String id = 'minecraft:' + text()
            icons.put(id, input.readBoolean())
        }

        readPresets()

        // WorldConfig has no setter for this transient list. Its load() would
        // also read unrelated Java preferences from the user's cache.
        world.@dimensionDirectories = directories()
        String saves = text()
        if (!saves.isEmpty()) global.setMcSavesDir(saves)
        global.setChunkSelectionColor(McaSelectorColors.fromRgba(chunk))
        global.setRegionSelectionColor(McaSelectorColors.fromRgba(region))
        global.setPasteChunksColor(McaSelectorColors.fromRgba(paste))
        // setLocale also loads the JavaFX translation classes.
        if (graphics) global.setLocale(locale)
        else global.@locale = locale
    }

    // Like Java 2.9, prefer a declared method over a closure in the
    // script context. Never probe for a hook by running user code.
    private boolean callback(String name, Class... types) {
        return methods.pickMethod(name, types) != null ||
            engine.getContext().getAttribute(name) instanceof Closure
    }

    private void initialize(String source) {
        // Compile once and keep the class for signature checks, even on an
        // empty selection. JSR 223 supplies the real context, out and binding.
        def loader = new McaSelectorScriptLoader(getClass().getClassLoader(), new CompilerConfiguration())
        engine = new GroovyScriptEngineImpl(loader)
        engine.setBindings(new SimpleBindings(), ScriptContext.GLOBAL_SCOPE)
        Class type = loader.compileScript(source)
        if (!Script.isAssignableFrom(type)) throw new IllegalArgumentException('Expected a Groovy script')
        methods = GroovySystem.getMetaClassRegistry().getMetaClass(type)
        new GroovyCompiledScript(engine, type).eval()
        // before() may install or replace the callbacks in the binding.
        if (mode != 'get' && callback('before')) engine.invokeFunction('before')
        if (!callback(mode, ChunkData)) {
            throw new IllegalArgumentException("Missing ${mode}(ChunkData) function")
        }
        gate = mode != 'get' && callback('matchesRegion', Integer, Integer)
    }

    // Populate the original sorted maps before script initialization. Calling
    // addRecentFile here would collapse paths received in the same millisecond.
    private void readRecent(Map<Long, File> files) {
        int count = input.readUnsignedByte()
        for (int i = 0; i < count; i++) {
            long key = input.readLong()
            File file = directory()
            if (file == null || files.put(key, file) != null) {
                throw new IOException('Invalid recent script entry')
            }
        }
    }

    private List<File> directories() {
        int count = input.readInt()
        List<File> paths = new ArrayList<>(count)
        for (int i = 0; i < count; i++) paths.add(directory())
        return paths
    }

    private void readWorlds() {
        int count = input.readUnsignedByte()
        for (int i = 0; i < count; i++) {
            long key = input.readLong()
            File folder = directory()
            def entry = new GlobalConfig.RecentWorld(folder, directories())
            ConfigProvider.GLOBAL.getRecentWorlds().put(key, entry)
        }
    }

    private GlobalConfig.TempScript draft() {
        return new GlobalConfig.TempScript(directory(), input.readBoolean(), text())
    }

    private void readDrafts() {
        int mask = input.readUnsignedByte()
        if (mask > 7) throw new IOException('Unknown editor mask')
        // Never pass companion text to the compiler or open the associated files.
        if ((mask & 1) != 0) ConfigProvider.GLOBAL.setFilterScript(draft())
        if ((mask & 2) != 0) ConfigProvider.GLOBAL.setChangeScript(draft())
        if ((mask & 4) != 0) ConfigProvider.GLOBAL.setOverlayScript(draft())
    }

    // The public setter would also change Java's logging level.
    @CompileDynamic
    private static void setDebugFlag(GlobalConfig global, boolean enabled) {
        global.@debug = enabled
    }

    private void start(String name) {
        mode = name
        boolean graphics = McaSelectorColors.configure()
        int config = input.readUnsignedByte()
        if (config == 3) {
            def global = ConfigProvider.GLOBAL
            int process = input.readUnsignedByte()
            int write = input.readUnsignedByte()
            if (process != 0) global.setProcessThreads(process)
            if (write != 0) global.setWriteThreads(write)
            boolean debug = input.readBoolean()
            if (debug != global.getDebug()) setDebugFlag(global, debug)
            config = input.readUnsignedByte()
            if (config > 1) throw new IOException('Invalid CLI view')
        }
        if (config > 2) throw new IOException('Unknown view configuration')
        if (config != 0) readView(ConfigProvider.WORLD)
        File file = null
        boolean saved = false
        if (config == 2) {
            readDesktop(graphics)
            file = directory()
            saved = input.readBoolean()
            readDrafts()
            def history = ConfigProvider.GLOBAL
            readRecent(history.getRecentFilterScripts())
            readRecent(history.getRecentChangeScripts())
            readRecent(history.getRecentOverlayScripts())
            readWorlds()
        }
        String source = text()
        if (config == 2) {
            // The active editor always receives the exact source that will run.
            def active = new GlobalConfig.TempScript(file, saved, source)
            switch (name) {
                case 'filter': ConfigProvider.GLOBAL.setFilterScript(active); break
                case 'apply': ConfigProvider.GLOBAL.setChangeScript(active); break
                case 'get': ConfigProvider.GLOBAL.setOverlayScript(active); break
                default: throw new IOException('Unknown script editor')
            }
        }
        initialize(source)
    }

    private Chunk load(int layer, Point2i pos) {
        int length = input.readInt()
        if (length == 0) return null
        Chunk chunk
        if (layer == 0) chunk = new RegionChunk(pos)
        else if (layer == 1) chunk = new EntitiesChunk(pos)
        else chunk = new PoiChunk(pos)
        chunk.setTimestamp(input.readInt())
        chunk.setCompressionType(CompressionType.fromByte(input.readByte()))
        // The reader decodes a new tree on every call. Reuse only the source
        // bytes, and never retain an oversized record for the entire session.
        if (length > scratch.length && length <= 262144) scratch = new byte[length]
        byte[] bytes = length <= scratch.length ? scratch : new byte[length]
        input.readFully(bytes, 0, length)
        // Already uncompressed and length-delimited. Read from this frame
        // with the JAR's normal tag reader, without another buffered copy.
        def record = new DataInputStream(new ByteArrayInputStream(bytes, 0, length))
        if (record.readUnsignedByte() != 10) throw new IOException('Expected a compound root')
        record.readUTF() // Rust preserves the original root name.
        chunk.setData(CompoundTag.READER.read(record, false, 0))
        if (record.available() != 0) throw new IOException('Trailing bytes in NBT record')
        return chunk
    }

    private ChunkData read(Point2i pos, boolean selected) {
        RegionChunk terrain = (RegionChunk) load(0, pos)
        EntitiesChunk entities = (EntitiesChunk) load(1, pos)
        PoiChunk poi = (PoiChunk) load(2, pos)
        return new ChunkData(pos, terrain, poi, entities, selected)
    }

    // DataOutputStream canonicalizes every NaN. Use the same big-endian
    // framing as NBTWriter, preserving the actual floating-point payload.
    @Delegate
    private DataOutput nbt
    private ByteArrayOutputStream encoded

    void writeFloat(float value) {
        nbt.writeInt(Float.floatToRawIntBits(value))
    }

    void writeDouble(double value) {
        nbt.writeLong(Double.doubleToRawLongBits(value))
    }

    private void save(Chunk chunk) {
        if (chunk == null) {
            output.writeInt(0)
            return
        }
        if (chunk.getData() == null) throw new IOException('Cannot remove a chunk in apply')
        // The worker serializes one layer at a time. writeTo finishes
        // copying it into the pipe before the next layer reuses the array.
        if (encoded == null) {
            encoded = new ByteArrayOutputStream(8192)
            nbt = new DataOutputStream(encoded)
        }
        nbt.writeByte(chunk.getData().getType().id)
        nbt.writeUTF('')
        chunk.getData().write(this)
        output.writeInt(encoded.size())
        output.writeInt(chunk.getTimestamp())
        output.writeByte(chunk.getCompressionType().getByte())
        encoded.writeTo(output)
        // Doubling can leave up to twice the written size in capacity.
        // Release both references after an unusually large record.
        if (encoded.size() > 131072) {
            nbt = null
            encoded = null
        } else {
            encoded.reset()
        }
    }

    private void discard() {
        // Seeking through a Windows pipe can misalign the next layer.
        for (int layer = 0; layer < 3; layer++) {
            int length = input.readInt()
            if (length == 0) continue
            int left = 5 + length
            while (left > 0) {
                int n = Math.min(left, scratch.length)
                input.readFully(scratch, 0, n)
                left -= n
            }
        }
    }

    private int sample(ChunkData data, boolean filter) {
        // Groovy truth would also select nonempty strings and numbers.
        if (filter) return Boolean.TRUE.equals(engine.invokeFunction('filter', data)) ? 1 : 0
        def result = engine.invokeFunction('get', data)
        if (result == null) return 0
        if (!(result instanceof Integer)) throw new IOException('Expected integer overlay result')
        return (Integer) result
    }

    private void scan() {
        int count = input.readUnsignedByte()
        boolean selected = input.readBoolean()
        if (count < 1 || count > results.length) throw new IOException('Invalid scan batch')
        boolean filter = mode == 'filter'
        Throwable failure = null
        for (int i = 0; i < count; i++) {
            int x = input.readInt()
            int z = input.readInt()
            // Drain the rest of a failed request before reporting its error.
            // Never run later callbacks or block both ends writing a full pipe.
            if (failure != null) {
                discard()
                continue
            }
            ChunkData data = read(new Point2i(x, z), selected)
            try {
                results[i] = sample(data, filter)
            } catch (Throwable error) {
                // Java filters return false and overlays return zero when a
                // callback assumes a terrain record at a sparse position.
                // Keep reading the batch, including any sidecar-only slots.
                if (error instanceof ScriptException && data.region() == null) {
                    results[i] = 0
                    continue
                }
                failure = new IOException("Groovy ${mode} at chunk ${x},${z}: ${error}", error)
            }
        }
        if (failure != null) throw failure
        output.writeInt(ACK)
        for (int i = 0; i < count; i++) output.writeInt(results[i])
    }

    // No layer exists at these positions, so there is nothing to serialize
    // back. Each callback still gets a distinct location and ChunkData.
    private void applyVacant() {
        int count = input.readUnsignedShort()
        boolean selected = input.readBoolean()
        if (count < 1 || count > 1024) throw new IOException('Invalid edit batch')
        Throwable failure = null
        for (int i = 0; i < count; i++) {
            int x = input.readInt()
            int z = input.readInt()
            if (failure != null) continue // drain without invoking more callbacks
            try {
                ChunkData data = new ChunkData(new Point2i(x, z), null, null, null, selected)
                engine.invokeFunction('apply', data)
            } catch (Throwable error) {
                failure = new IOException("Groovy apply at chunk ${x},${z}: ${error}", error)
            }
        }
        if (failure != null) throw failure
        output.writeInt(ACK)
    }

    private void serve() {
        output.writeInt(ACK)
        output.writeInt(gate ? 1 : 0)
        output.flush()
        while (true) {
            int op = input.readUnsignedByte()
            if (op == 3) {
                if (mode != 'get' && callback('after')) engine.invokeFunction('after')
                output.writeInt(ACK)
                output.flush()
                break
            }
            if (op == 1 && gate) {
                int x = input.readInt()
                int z = input.readInt()
                // Region predicates follow the same Boolean contract as filter().
                output.writeInt(Boolean.TRUE.equals(engine.invokeFunction('matchesRegion', x, z)) ? 1 : 0)
            } else if (op == 2 && mode == 'apply') {
                def pos = new Point2i(input.readInt(), input.readInt())
                ChunkData data = read(pos, input.readBoolean())
                engine.invokeFunction('apply', data)
                save(data.region())
                save(data.entities())
                save(data.poi())
            } else if (op == 4 && mode != 'apply') {
                scan()
            } else if (op == 5 && mode == 'apply') {
                applyVacant()
            } else {
                throw new IOException('Invalid operation')
            }
            output.flush()
        }
    }
}

// The JAR's Groovy reader cannot decode JDK 25 bytecode. During script
// compilation only, let the JVM resolve classes from a newer runtime.
// Keep bytecode resolution for the JAR itself. Reflecting on Color's
// overloaded constructors would require JavaFX even for Color.BLACK.
@CompileStatic
final class McaSelectorScriptLoader extends GroovyClassLoader {
    private boolean resolving

    McaSelectorScriptLoader(ClassLoader parent, CompilerConfiguration config) {
        super(parent, config)
    }

    Class compileScript(String text) {
        resolving = !CompilerConfiguration.JDK_TO_BYTECODE_VERSION_MAP.containsKey(
            Integer.toString(Runtime.version().feature()))
        try {
            return parseClass(text, 'Script1.groovy')
        } finally {
            resolving = false
        }
    }

    @Override
    URL getResource(String name) {
        URL resource = super.getResource(name)
        if (resolving && name.endsWith('.class') && resource?.protocol == 'jrt') return null
        return resource
    }
}

// Groovy inspects every constructor on the first dynamic call to Color,
// even for toInt(). One overload references JavaFX. Resolve just the
// public numeric signatures and constants, leaving color math in the JAR.
// Web literals use the same numeric constructor after parsing.
// The metaclass is local to one headless worker. With JavaFX present,
// scripts use Groovy's ordinary dispatch.
@CompileStatic
final class McaSelectorColors extends DelegatingMetaClass {
    private static final MethodHandles.Lookup API = MethodHandles.publicLookup()
    private static final MethodHandle RGBA = API.findConstructor(
        Color, MethodType.methodType(void.class, double.class, double.class, double.class, double.class))
    private static final MethodHandle PACKED = API.findVirtual(
        Color, 'toInt', MethodType.methodType(int.class))
    private static final MethodHandle ALPHA = API.findVirtual(
        Color, 'setAlphaPercent', MethodType.methodType(Color, double.class))
    private static final MethodHandle SHADE = API.findStatic(
        Color, 'shade', MethodType.methodType(int.class, int.class, int.class))
    private static final MethodHandle BLEND = API.findStatic(
        Color, 'blend', MethodType.methodType(int.class, int.class, int.class, float.class))

    // Accessing Color.BLACK directly would make the Groovy compiler
    // resolve the JavaFX overload, even in the headless adapter.
    private static final Map<String, Object> CONSTANTS = Map.of(
        'BLACK', API.findStaticGetter(Color, 'BLACK', Color).invokeWithArguments(),
        'DARK_GRAY', API.findStaticGetter(Color, 'DARK_GRAY', Color).invokeWithArguments(),
        'TRANSPARENT', API.findStaticGetter(Color, 'TRANSPARENT', Color).invokeWithArguments())

    McaSelectorColors() {
        super(Object)
    }

    static boolean configure() {
        try {
            Class.forName('javafx.scene.paint.Color', false, McaSelectorColors.classLoader)
            return true
        } catch (ClassNotFoundException ignored) {
            GroovySystem.metaClassRegistry.setMetaClass(Color, new McaSelectorColors())
            return false
        }
    }

    static Object fromRgba(int rgba) {
        return RGBA.invokeWithArguments((rgba >>> 24) / 255.0d, ((rgba >>> 16) & 255) / 255.0d,
            ((rgba >>> 8) & 255) / 255.0d, (rgba & 255) / 255.0d)
    }

    // Delegating a static property to Object asks Color's metaclass to
    // resolve it again. Handle constants and Class properties here so a
    // typo or an attempted write cannot recurse through the registry.
    @Override
    Object getProperty(Object receiver, String name) {
        Object color = CONSTANTS.get(name)
        if (color != null) return color
        if (receiver.is(Color)) {
            MetaProperty property = GroovySystem.metaClassRegistry.getMetaClass(Class).getMetaProperty(name)
            if (property != null) return property.getProperty(receiver)
            throw new MissingPropertyException(name, Color)
        }
        return super.getProperty(receiver, name)
    }

    @Override
    Object getAttribute(Object receiver, String name) {
        Object color = CONSTANTS.get(name)
        if (color != null) return color
        if (receiver.is(Color)) throw new MissingFieldException(name, Color)
        return super.getAttribute(receiver, name)
    }

    @Override
    void setProperty(Object receiver, String name, Object value) {
        if (CONSTANTS.containsKey(name)) throw new ReadOnlyPropertyException(name, Color)
        if (receiver.is(Color)) throw new MissingPropertyException(name, Color)
        super.setProperty(receiver, name, value)
    }

    @Override
    void setAttribute(Object receiver, String name, Object value) {
        if (CONSTANTS.containsKey(name)) throw new ReadOnlyPropertyException(name, Color)
        if (receiver.is(Color)) throw new MissingFieldException(name, Color)
        super.setAttribute(receiver, name, value)
    }

    @Override
    Object invokeConstructor(Object[] args) {
        MetaClassHelper.unwrap(args)
        if (args.length == 1 && (args[0] instanceof String || args[0] instanceof GString)) {
            double[] channels = McaSelectorWebColor.parse(args[0].toString())
            return RGBA.invokeWithArguments(channels[0], channels[1], channels[2], channels[3])
        }
        if (args.length != 4) throw new IllegalArgumentException('Expected a web color or four RGBA components')
        for (int n = 0; n < 4; n++) {
            if (!(args[n] instanceof Number)) throw new IllegalArgumentException('Expected RGBA components')
            args[n] = ((Number) args[n]).doubleValue()
        }
        return RGBA.invokeWithArguments(args)
    }

    @Override
    Object invokeStaticMethod(Object receiver, String method, Object[] args) {
        MetaClassHelper.unwrap(args)
        if (method == 'shade' && args.length == 2) return SHADE.invokeWithArguments(args)
        if (method == 'blend' && args.length == 3 && args[2] instanceof Number) {
            return BLEND.invokeWithArguments(args[0], args[1], ((Number) args[2]).floatValue())
        }
        throw new MissingMethodException(method, Color, args, true)
    }

    @Override
    Object invokeMethod(Object receiver, String method, Object[] args) {
        if (method == 'toInt' && args.length == 0) return PACKED.invokeWithArguments(receiver)
        MetaClassHelper.unwrap(args)
        if (method == 'setAlphaPercent' && args.length == 1 && args[0] instanceof Number) {
            return ALPHA.invokeWithArguments(receiver, ((Number) args[0]).doubleValue())
        }
        if (method == 'makeJavaFXColor') throw new IllegalStateException('Enable JavaFX for JavaFX colors')
        return super.invokeMethod(receiver, method, args)
    }
}

// Java 2.9 can drop a one-character final field when it splits a path.
// Use the editor's compiled path. JSON numbers are indices, strings are
// names (including literal "[1]"). The raw text stays available to scripts.
@CompileStatic
final class McaSelectorPath extends PathOverlay {
    private String layer
    private Object[] steps
    private boolean countEntries

    void install(String raw, String encoded) {
        applyPath(raw, JsonParser.parseString(encoded).getAsJsonObject())
    }

    private void applyPath(String raw, JsonObject spec) {
        layer = spec.get('root').getAsString()
        countEntries = spec.get('size').getAsBoolean()
        JsonArray path = spec.getAsJsonArray('path')
        steps = new Object[path.size()]
        String[] values = new String[steps.length + 1]
        values[0] = layer
        for (int i = 0; i < steps.length; i++) {
            JsonPrimitive part = path.get(i).getAsJsonPrimitive()
            if (part.isNumber()) {
                int index = part.getAsInt()
                steps[i] = Integer.valueOf(index)
                values[i + 1] = '[' + Integer.toString(index) + ']'
                path.set(i, new JsonPrimitive(values[i + 1]))
            } else {
                steps[i] = part.getAsString()
                values[i + 1] = (String) steps[i]
            }
        }
        // Keep PathOverlay's own state for its display and JSON methods.
        super.readCustomJSON(spec)
        if (countEntries) values[steps.length] += '.size'
        setMultiValues(values)
        setRawMultiValues(raw)
    }

    @Override
    int parseValue(ChunkData data) {
        if (steps == null) return super.parseValue(data)
        Chunk source = layer == 'region' ? data.region() : layer == 'poi' ? data.poi() : data.entities()
        Tag value = source?.getData()
        for (Object step : steps) {
            if (step instanceof String && value instanceof CompoundTag) {
                value = ((CompoundTag) value).get((String) step)
            } else if (step instanceof Integer && value instanceof CollectionTag) {
                int index = (Integer) step
                CollectionTag items = (CollectionTag) value
                if (index >= items.size()) return 0
                value = (Tag) items.get(index)
            } else {
                return 0
            }
        }
        if (!countEntries) return value instanceof NumberTag ? ((NumberTag) value).asInt() : 0
        if (value instanceof CompoundTag) return ((CompoundTag) value).size()
        return value instanceof CollectionTag ? ((CollectionTag) value).size() : 0
    }

    // A script may replace its own preset during a scan. The pipe can still
    // contain the rest of the current batch, so parse locally using the same
    // grammar and limits as overlay_data::NbtPath. Keep escaped "[1]" a name.
    private static final java.util.regex.Pattern INDEX =
        java.util.regex.Pattern.compile('\\[([0-9]+)\\]')

    private static JsonObject compilePath(String raw) {
        if (raw == null || raw.length() > 65536 || raw.getBytes('UTF-8').length > 65536) return null
        int slash = raw.indexOf('/')
        if (slash < 0) return null
        String root = raw.substring(0, slash)
        if (root != 'region' && root != 'entities' && root != 'poi') return null

        JsonArray parts = new JsonArray()
        boolean size = false
        boolean escaped = false
        StringBuilder field = new StringBuilder()
        for (int i = slash + 1; i <= raw.length(); i++) {
            if (i < raw.length()) {
                char ch = raw.charAt(i)
                if (ch == ('\\' as char)) {
                    if (++i == raw.length()) return null
                    escaped = true
                    field.append(raw.charAt(i))
                    continue
                }
                if (i == raw.length() - 5 && raw.startsWith('.size', i)) {
                    size = true
                    i = raw.length()
                } else if (ch != ('/' as char)) {
                    field.append(ch)
                    continue
                }
            }
            if (field.length() == 0 || parts.size() == 64) return null
            String name = field.toString()
            def index = INDEX.matcher(name)
            if (!escaped && index.matches()) {
                try {
                    parts.add(Integer.valueOf(index.group(1)))
                } catch (NumberFormatException overflow) {
                    return null
                }
            } else {
                parts.add(name)
            }
            field.setLength(0)
            escaped = false
        }
        JsonObject spec = new JsonObject()
        spec.addProperty('root', root)
        spec.addProperty('size', size)
        spec.add('path', parts)
        return spec
    }

    @Override
    boolean setMultiValuesString(String raw) {
        // PathOverlay.readCustomJSON appends to its private node list.
        // Clear both readers even on failure so no old path can run.
        super.setMultiValuesString(null)
        steps = null
        JsonObject spec = compilePath(raw)
        if (spec == null) {
            setRawMultiValues(raw)
            return false
        }
        applyPath(raw, spec)
        return true
    }

    @Override
    void readCustomJSON(JsonObject obj) {
        steps = null
        super.readCustomJSON(obj)
    }
}
