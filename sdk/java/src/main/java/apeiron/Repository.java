package apeiron;

import static java.lang.foreign.ValueLayout.ADDRESS;

import apeiron.Types.AddFileOptions;
import apeiron.Types.ListRequest;
import com.google.gson.JsonElement;
import com.google.gson.reflect.TypeToken;
import java.lang.foreign.Arena;
import java.lang.foreign.MemorySegment;
import java.lang.invoke.MethodHandle;
import java.util.function.Consumer;
import org.jspecify.annotations.NullMarked;
import org.jspecify.annotations.Nullable;

/**
 * An open repository. Every operation has a method of its name ({@code switch} is {@code switchTo});
 * those that need no repository are static. It can be used from several threads at once.
 */
@NullMarked
public final class Repository extends Operations implements AutoCloseable {
    private final Handle handle;

    private Repository(MemorySegment out) {
        handle = new Handle("repository", Native.library().repoFree, out.get(ADDRESS, 0));
    }

    /** Creates a repository in a new or empty folder and opens it. */
    public static Repository init(String path) {
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment out = arena.allocate(ADDRESS);
            Native library = Native.library();
            library.run(library.repoInit, arena.allocateFrom(path), out);
            return new Repository(out);
        }
    }

    /** A new encrypted repository and its recovery key, to be shown to the user once. */
    public record Encrypted(Repository repository, String recoveryKey) {}

    /** Creates an encrypted repository. */
    public static Encrypted initEncrypted(String path, String password) {
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment out = arena.allocate(ADDRESS);
            MemorySegment key = arena.allocate(ADDRESS);
            Native library = Native.library();
            library.run(library.repoInitEncrypted, arena.allocateFrom(path), arena.allocateFrom(password), out, key);
            return new Encrypted(new Repository(out), library.take(key));
        }
    }

    /** Opens a repository that is not encrypted. */
    public static Repository open(String path) {
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment out = arena.allocate(ADDRESS);
            Native library = Native.library();
            library.run(library.repoOpen, arena.allocateFrom(path), out);
            return new Repository(out);
        }
    }

    /** Opens a repository with a password or its recovery key. */
    public static Repository open(String path, String password) {
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment out = arena.allocate(ADDRESS);
            Native library = Native.library();
            library.run(library.repoUnlock, arena.allocateFrom(path), arena.allocateFrom(password), out);
            return new Repository(out);
        }
    }

    /** Runs a short operation by its name, with any request that can be written as JSON. */
    public JsonElement call(String operation, @Nullable Object request) {
        return callOn(this, operation, request, TypeToken.get(JsonElement.class));
    }

    /** Starts a long operation by its name. */
    public Job<JsonElement> start(String operation, @Nullable Object request) {
        return startOn(this, operation, request, TypeToken.get(JsonElement.class));
    }

    /** Opens a file of a snapshot for reading (docs/SDK.md §2.3). */
    public FileReader openFile(ListRequest request) {
        try (Arena arena = Arena.ofConfined()) {
            return new FileReader(openStream(arena, Native.library().readerOpen, request));
        }
    }

    /** Starts adding a file to a backup, as a new snapshot of its ref. */
    public FileWriter addFile(AddFileOptions request) {
        try (Arena arena = Arena.ofConfined()) {
            return new FileWriter(openStream(arena, Native.library().writerOpen, request));
        }
    }

    private MemorySegment openStream(Arena arena, MethodHandle open, Object request) {
        MemorySegment out = arena.allocate(ADDRESS);
        MemorySegment text = arena.allocateFrom(Native.request(request));
        handle.use(repo -> Native.library().run(open, repo, text, out));
        return out.get(ADDRESS, 0);
    }

    /** Closes the repository, after the calls that use it have ended. Jobs it started go on. */
    @Override
    public void close() {
        handle.close();
    }

    private static void on(@Nullable Repository repository, Consumer<MemorySegment> action) {
        if (repository == null) {
            action.accept(MemorySegment.NULL);
        } else {
            repository.handle.use(action);
        }
    }

    static <T extends @Nullable Object> T callOn(
            @Nullable Repository repository, String operation, @Nullable Object request, TypeToken<T> type) {
        try (Arena arena = Arena.ofConfined()) {
            Native library = Native.library();
            MemorySegment out = arena.allocate(ADDRESS);
            MemorySegment name = arena.allocateFrom(operation);
            MemorySegment text = arena.allocateFrom(Native.request(request));
            on(repository, repo -> library.run(library.call, repo, name, text, out));
            return Native.GSON.fromJson(library.take(out), type);
        }
    }

    static <T> Job<T> startOn(
            @Nullable Repository repository, String operation, @Nullable Object request, TypeToken<T> type) {
        try (Arena arena = Arena.ofConfined()) {
            Native library = Native.library();
            MemorySegment out = arena.allocate(ADDRESS);
            MemorySegment name = arena.allocateFrom(operation);
            MemorySegment text = arena.allocateFrom(Native.request(request));
            on(repository, repo -> library.run(library.start, repo, name, text, out));
            return new Job<>(out.get(ADDRESS, 0), type);
        }
    }
}
