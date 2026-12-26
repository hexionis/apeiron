package apeiron;

import static java.lang.foreign.ValueLayout.ADDRESS;
import static java.lang.foreign.ValueLayout.JAVA_INT;
import static java.lang.foreign.ValueLayout.JAVA_LONG;

import apeiron.Types.ErrorInfo;
import apeiron.Types.ErrorKind;
import com.google.gson.Gson;
import java.lang.foreign.Arena;
import java.lang.foreign.FunctionDescriptor;
import java.lang.foreign.Linker;
import java.lang.foreign.MemoryLayout;
import java.lang.foreign.MemorySegment;
import java.lang.foreign.SymbolLookup;
import java.lang.invoke.MethodHandle;
import java.nio.file.Path;
import org.jspecify.annotations.NullMarked;
import org.jspecify.annotations.Nullable;

/** The C ABI (docs/SDK.md §2) and the values that cross it. */
@NullMarked
final class Native {
    // The ABI version this SDK is written for.
    private static final int ABI_MAJOR = 0;
    private static final int ABI_MINOR = 2;

    static final int PENDING = -1;
    static final Gson GSON = new Gson();

    private static @Nullable Native loaded;

    private final MethodHandle lastError;
    private final MethodHandle stringFree;
    final MethodHandle repoInit;
    final MethodHandle repoInitEncrypted;
    final MethodHandle repoOpen;
    final MethodHandle repoUnlock;
    final MethodHandle repoFree;
    final MethodHandle call;
    final MethodHandle start;
    final MethodHandle jobProgress;
    final MethodHandle jobCancel;
    final MethodHandle jobWait;
    final MethodHandle jobFree;
    final MethodHandle readerOpen;
    final MethodHandle readerRead;
    final MethodHandle readerFree;
    final MethodHandle writerOpen;
    final MethodHandle writerWrite;
    final MethodHandle writerFinish;
    final MethodHandle writerFree;

    private Native(SymbolLookup library) {
        int version = (int) invoke(function(library, "abi_version", JAVA_INT));
        int major = version >>> 16;
        int minor = version & 0xffff;
        if (major != ABI_MAJOR || minor < ABI_MINOR) {
            throw error(ErrorKind.UNSUPPORTED, 10, "this SDK needs ABI %d.%d or a later %d.x; the library has %d.%d"
                    .formatted(ABI_MAJOR, ABI_MINOR, ABI_MAJOR, major, minor));
        }
        lastError = function(library, "last_error", ADDRESS);
        stringFree = function(library, "string_free", null, ADDRESS);
        repoInit = function(library, "repo_init", JAVA_INT, ADDRESS, ADDRESS);
        repoInitEncrypted = function(library, "repo_init_encrypted", JAVA_INT, ADDRESS, ADDRESS, ADDRESS, ADDRESS);
        repoOpen = function(library, "repo_open", JAVA_INT, ADDRESS, ADDRESS);
        repoUnlock = function(library, "repo_unlock", JAVA_INT, ADDRESS, ADDRESS, ADDRESS);
        repoFree = function(library, "repo_free", null, ADDRESS);
        call = function(library, "call", JAVA_INT, ADDRESS, ADDRESS, ADDRESS, ADDRESS);
        start = function(library, "start", JAVA_INT, ADDRESS, ADDRESS, ADDRESS, ADDRESS);
        jobProgress = function(library, "job_progress", JAVA_INT, ADDRESS, ADDRESS);
        jobCancel = function(library, "job_cancel", JAVA_INT, ADDRESS);
        jobWait = function(library, "job_wait", JAVA_INT, ADDRESS, JAVA_LONG, ADDRESS);
        jobFree = function(library, "job_free", null, ADDRESS);
        readerOpen = function(library, "reader_open", JAVA_INT, ADDRESS, ADDRESS, ADDRESS);
        readerRead = function(library, "reader_read", JAVA_INT, ADDRESS, ADDRESS, JAVA_LONG, ADDRESS);
        readerFree = function(library, "reader_free", null, ADDRESS);
        writerOpen = function(library, "writer_open", JAVA_INT, ADDRESS, ADDRESS, ADDRESS);
        writerWrite = function(library, "writer_write", JAVA_INT, ADDRESS, ADDRESS, JAVA_LONG);
        writerFinish = function(library, "writer_finish", JAVA_INT, ADDRESS, ADDRESS);
        writerFree = function(library, "writer_free", null, ADDRESS);
    }

    /** Loads the library once: from {@code APEIRON_LIB}, or from the system's library path. */
    static synchronized Native library() {
        if (loaded == null) {
            String path = System.getenv("APEIRON_LIB");
            loaded = new Native(path == null || path.isEmpty()
                    ? SymbolLookup.libraryLookup(System.mapLibraryName("apeiron"), Arena.global())
                    : SymbolLookup.libraryLookup(Path.of(path).toAbsolutePath(), Arena.global()));
        }
        return loaded;
    }

    private static MethodHandle function(
            SymbolLookup library, String name, @Nullable MemoryLayout result, MemoryLayout... arguments) {
        return Linker.nativeLinker().downcallHandle(
                library.find("apeiron_" + name)
                        .orElseThrow(() -> new UnsatisfiedLinkError("the library has no apeiron_" + name)),
                result == null ? FunctionDescriptor.ofVoid(arguments) : FunctionDescriptor.of(result, arguments));
    }

    static Object invoke(MethodHandle function, Object... arguments) {
        try {
            return function.invokeWithArguments(arguments);
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable e) {
            throw new AssertionError(e);
        }
    }

    /**
     * Runs a function that gives a code, and throws its error. The library keeps the error of each
     * thread, so it is asked for right after the call.
     */
    void run(MethodHandle function, Object... arguments) {
        check((int) invoke(function, arguments));
    }

    void check(int code) {
        if (code == 0) {
            return;
        }
        MemorySegment last = (MemorySegment) invoke(lastError);
        if (last.address() == 0) {
            throw error(ErrorKind.INTERNAL, code, "unknown error");
        }
        throw ApeironException.of(GSON.fromJson(text(last), ErrorInfo.class));
    }

    static ApeironException error(ErrorKind kind, int code, String message) {
        return ApeironException.of(new ErrorInfo(code, kind, message, null));
    }

    private static String text(MemorySegment address) {
        return address.reinterpret(Long.MAX_VALUE).getString(0);
    }

    /** Reads and frees the string of the library that {@code out} points to. */
    String take(MemorySegment out) {
        MemorySegment address = out.get(ADDRESS, 0);
        try {
            return text(address);
        } finally {
            invoke(stringFree, address);
        }
    }

    static String request(@Nullable Object request) {
        return request == null ? "{}" : GSON.toJson(request);
    }
}
