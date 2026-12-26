package apeiron;

import static java.lang.foreign.ValueLayout.JAVA_BYTE;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

import java.io.InputStream;
import java.lang.foreign.Arena;
import java.lang.foreign.MemorySegment;
import java.util.Objects;
import org.jspecify.annotations.NullMarked;

/**
 * A file of a snapshot (docs/SDK.md §2.3). After an error, every later read fails too. Use it from one
 * thread at a time.
 */
@NullMarked
public final class FileReader extends InputStream {
    private static final int LARGEST = 1 << 20;

    private final Handle handle;

    FileReader(MemorySegment address) {
        handle = new Handle("file", Native.library().readerFree, address);
    }

    @Override
    public int read() {
        byte[] one = new byte[1];
        return read(one, 0, 1) < 0 ? -1 : one[0] & 0xff;
    }

    @Override
    public int read(byte[] buffer, int offset, int length) {
        Objects.checkFromIndexSize(offset, length, buffer.length);
        if (length == 0) {
            return 0;
        }
        try (Arena arena = Arena.ofConfined()) {
            Native library = Native.library();
            long capacity = Math.min(length, LARGEST);
            MemorySegment piece = arena.allocate(capacity);
            MemorySegment out = arena.allocate(JAVA_LONG);
            handle.use(reader -> library.run(library.readerRead, reader, piece, capacity, out));
            int read = (int) out.get(JAVA_LONG, 0);
            MemorySegment.copy(piece, JAVA_BYTE, 0, buffer, offset, read);
            return read == 0 ? -1 : read;
        }
    }

    @Override
    public void close() {
        handle.close();
    }
}
