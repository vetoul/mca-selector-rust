// Adapter for the Groovy runtime and public chunk API in a user-supplied
// MCA Selector jar. All application I/O, selection and staging stay in Rust.
import net.querz.mcaselector.config.ConfigProvider
import net.querz.mcaselector.io.WorldDirectories
import net.querz.mcaselector.io.mca.*
import net.querz.mcaselector.util.point.Point2i
import net.querz.nbt.CompoundTag
import net.querz.nbt.io.NBTReader
import net.querz.nbt.io.NBTWriter

// Keep println and other script diagnostics out of the binary response.
def input = new DataInputStream(new BufferedInputStream(System.in))
def output = new DataOutputStream(new BufferedOutputStream(System.out))
System.setOut(System.err)
System.setIn(InputStream.nullInputStream())

// The Windows parent checks that even a launcher-spawned JVM can be
// stopped before it sends any world paths or user script.
output.writeInt((int) ProcessHandle.current().pid())
output.flush()
def mode = args[0]
def readText = {
    byte[] bytes = new byte[input.readInt()]
    input.readFully(bytes)
    new String(bytes, 'UTF-8')
}
def directory = {
    String path = readText()
    path.isEmpty() ? null : new File(path)
}
def load = { Class kind, Point2i pos ->
    int length = input.readInt()
    if (!length) return null
    def chunk = kind.newInstance(pos)
    chunk.setTimestamp(input.readInt())
    chunk.setCompressionType(CompressionType.fromByte(input.readByte()))
    byte[] bytes = new byte[length]
    input.readFully(bytes)
    def data = new NBTReader().read(new DataInputStream(new ByteArrayInputStream(bytes)))
    if (!(data instanceof CompoundTag)) throw new IOException('Expected a compound root')
    chunk.setData(data)
    chunk
}
def save = { Chunk chunk ->
    if (chunk == null) {
        output.writeInt(0)
        return
    }
    if (chunk.getData() == null) throw new IOException('Cannot remove a chunk in apply')
    def bytes = new ByteArrayOutputStream()
    new NBTWriter().write(new DataOutputStream(bytes), chunk.getData())
    output.writeInt(bytes.size())
    output.writeInt(chunk.getTimestamp())
    output.writeByte(chunk.getCompressionType().getByte())
    bytes.writeTo(output)
}

try {
    // Match the CLI's world context before initializers or before() can run.
    ConfigProvider.WORLD.setWorldDirs(new WorldDirectories(directory(), directory(), directory()))
    def script = new GroovyShell(getClass().getClassLoader()).parse(readText())
    script.run()
    if (!script.metaClass.respondsTo(script, mode, ChunkData)) {
        throw new IllegalArgumentException("Missing ${mode}(ChunkData) function")
    }
    def hooks = mode != 'get'
    if (hooks && script.metaClass.respondsTo(script, 'before')) script.before()
    def gate = hooks && script.metaClass.respondsTo(script, 'matchesRegion', 0, 0)
    output.writeInt(0x4D434131)
    output.flush()

    // One binding, ordered callbacks. Stream each slot and retain only the
    // integer results for one batch. A failed callback stops script execution
    // immediately. Drain the rest of its request before sending the error so
    // the two ends can never both be waiting to write a full pipe.
    int[] results = new int[64]
    byte[] discard = new byte[8192]
    while (true) {
        int op = input.readUnsignedByte()
        if (op == 3) {
            if (hooks && script.metaClass.respondsTo(script, 'after')) script.after()
            output.writeInt(0x4D434131)
            output.flush()
            break
        }
        if (op == 1) {
            int x = input.readInt()
            int z = input.readInt()
            output.writeInt(!gate || script.matchesRegion(x, z) ? 1 : 0)
        } else if (op == 2 && mode == 'apply') {
            def pos = new Point2i(input.readInt(), input.readInt())
            boolean selected = input.readBoolean()
            def region = load(RegionChunk, pos)
            def entities = load(EntitiesChunk, pos)
            def poi = load(PoiChunk, pos)
            script.apply(new ChunkData(pos, region, poi, entities, selected))
            save(region)
            save(entities)
            save(poi)
        } else if (op == 4 && mode != 'apply') {
            int count = input.readUnsignedByte()
            boolean selected = input.readBoolean()
            if (count < 1 || count > results.length) throw new IOException('Invalid scan batch')
            Throwable failure = null
            for (int i = 0; i < count; i++) {
                int x = input.readInt()
                int z = input.readInt()
                if (failure != null) {
                    for (int layer = 0; layer < 3; layer++) {
                        int length = input.readInt()
                        // stdin is a pipe. Seeking past the buffer can leave
                        // the next layer misaligned on Windows. Consume the
                        // timestamp, codec and payload with bounded reads.
                        if (length) {
                            int left = 5 + length
                            while (left > 0) {
                                int n = Math.min(left, discard.length)
                                input.readFully(discard, 0, n)
                                left -= n
                            }
                        }
                    }
                    continue
                }
                def pos = new Point2i(x, z)
                def region = load(RegionChunk, pos)
                def entities = load(EntitiesChunk, pos)
                def poi = load(PoiChunk, pos)
                def data = new ChunkData(pos, region, poi, entities, selected)
                try {
                    if (mode == 'filter') {
                        def result = script.filter(data)
                        // Match GroovyScriptEngine.test. Groovy truth would
                        // select chunks for nonempty strings and numbers.
                        results[i] = Boolean.TRUE.equals(result) ? 1 : 0
                    } else {
                        def result = script.get(data)
                        // ScriptOverlay uses zero for a missing sample.
                        if (result == null) results[i] = 0
                        else if (result instanceof Integer) results[i] = result
                        else throw new IOException('Expected integer overlay result')
                    }
                } catch (Throwable ex) {
                    failure = new IOException("Groovy ${mode} at chunk ${x},${z}: ${ex}", ex)
                }
            }
            if (failure != null) throw failure
            output.writeInt(0x4D434131)
            for (int i = 0; i < count; i++) output.writeInt(results[i])
        } else {
            throw new IOException('Invalid operation')
        }
        output.flush()
    }
} catch (Throwable error) {
    // The desktop has no terminal. Return a bounded diagnostic in place
    // of the response header. Sample values and timestamps are unrestricted.
    byte[] message = error.toString().take(1024).getBytes('UTF-8')
    output.writeInt(-1)
    output.writeInt(message.length)
    output.write(message)
    output.flush()
    throw error
}
