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
while (true) {
    int op = input.readUnsignedByte()
    if (op == 3) {
        if (hooks && script.metaClass.respondsTo(script, 'after')) script.after()
        output.writeInt(0x4D434131)
        output.flush()
        break
    }
    int x = input.readInt()
    int z = input.readInt()
    if (op == 1) {
        output.writeInt(!gate || script.matchesRegion(x, z) ? 1 : 0)
    } else if (op == 2) {
        def pos = new Point2i(x, z)
        boolean selected = input.readBoolean()
        def region = load(RegionChunk, pos)
        def entities = load(EntitiesChunk, pos)
        def poi = load(PoiChunk, pos)
        def data = new ChunkData(pos, region, poi, entities, selected)
        switch (mode) {
            case 'filter':
                def result = script.filter(data)
                if (!(result instanceof Boolean)) throw new IOException('Expected boolean filter result')
                output.writeInt(result ? 1 : 0)
                break
            case 'get':
                def value = script.get(data)
                if (!(value instanceof Integer)) throw new IOException('Expected integer overlay result')
                output.writeInt(value)
                break
            case 'apply':
                script.apply(data)
                save(region)
                save(entities)
                save(poi)
                break
        }
    } else {
        throw new IOException('Invalid operation')
    }
    output.flush()
}
