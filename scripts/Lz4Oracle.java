import net.jpountz.lz4.LZ4BlockInputStream;
import net.jpountz.lz4.LZ4Factory;
import net.jpountz.xxhash.XXHashFactory;
import java.io.IOException;

// Decode a single Minecraft block stream through the library in MCA Selector 2.9.
public final class Lz4Oracle {
    public static void main(String[] args) throws IOException {
        var decoder = LZ4Factory.safeInstance().fastDecompressor();
        var checksum = XXHashFactory.safeInstance().newStreamingHash32(0x9747b28c).asChecksum();
        try (var input = new LZ4BlockInputStream(System.in, decoder, checksum)) {
            byte[] nbt = input.readNBytes(2 * 1024 * 1024);
            if (input.read() != -1) {
                throw new IOException("Fixture chunk exceeds the test limit");
            }
            System.out.write(nbt);
            System.out.flush();
        }
    }
}
