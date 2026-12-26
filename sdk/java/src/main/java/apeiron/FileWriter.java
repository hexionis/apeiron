package apeiron;

import static java.lang.foreign.ValueLayout.ADDRESS;
import static java.lang.foreign.ValueLayout.JAVA_BYTE;

import apeiron.Types.AddFileOutcome;
import java.io.OutputStream;
import java.lang.foreign.Arena;
import java.lang.foreign.MemorySegment;
import java.util.Objects;
import org.jspecify.annotations.NullMarked;

/**
 * A file being added to a backup (docs/SDK.md §2.3). Only {@link #finish} stores it; closing it before
 * stores nothing. Other writes to the repository wait until it is finished or closed, so the thread
 * that has it must not start one in between.
 */
@NullMarked
public final class FileWriter extends OutputStream {
    private static final int LARGEST = 1 << 20;

    private final Handle handle;

    FileWriter(MemorySegment address) {
        handle = new Handle("file", Native.library().writerFree, address);
    }

    @Override
    public void write(int value) {
        write(new byte[] {(byte) value}, 0, 1);
    }

    @Override
    public void write(byte[] data, int offset, int length) {
        Objects.checkFromIndexSize(offset, length, data.length);
        if (length == 0) {
            return;
        }
        try (Arena arena = Arena.ofConfined()) {
            Native library = Native.library();
            MemorySegment piece = arena.allocate(Math.min(length, LARGEST));
            for (int done = 0; done < length; ) {
                int size = Math.min(length - done, LARGEST);
                MemorySegment.copy(data, offset + done, piece, JAVA_BYTE, 0, size);
                handle.use(writer -> library.run(library.writerWrite, writer, piece, (long) size));
                done += size;
            }
        }
    }

    /** Ends the file and stores it. */
    public AddFileOutcome finish() {
        try (Arena arena = Arena.ofConfined()) {
            Native library = Native.library();
            MemorySegment out = arena.allocate(ADDRESS);
            handle.use(writer -> library.run(library.writerFinish, writer, out));
            return Native.GSON.fromJson(library.take(out), AddFileOutcome.class);
        }
    }

    @Override
    public void close() {
        handle.close();
    }
}
