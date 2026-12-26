package apeiron;

import static java.lang.foreign.ValueLayout.ADDRESS;

import apeiron.Types.ErrorInfo;
import apeiron.Types.Progress;
import com.google.gson.reflect.TypeToken;
import java.lang.foreign.Arena;
import java.lang.foreign.MemorySegment;
import java.time.Duration;
import java.util.concurrent.TimeoutException;
import java.util.function.Consumer;
import org.jspecify.annotations.NullMarked;
import org.jspecify.annotations.Nullable;

/** A running long operation whose result is a {@code T}. */
@NullMarked
public final class Job<T> implements AutoCloseable {
    private final Handle handle;
    private final TypeToken<T> type;
    private boolean done;
    private @Nullable T result;
    private @Nullable ApeironException error;

    Job(MemorySegment address, TypeToken<T> type) {
        handle = new Handle("job", Native.library().jobFree, address);
        this.type = type;
    }

    // The library takes one call at a time, so those of a job are synchronized.

    /** How far the job is. */
    public synchronized Progress progress() {
        try (Arena arena = Arena.ofConfined()) {
            Native library = Native.library();
            MemorySegment out = arena.allocate(ADDRESS);
            handle.use(job -> library.run(library.jobProgress, job, out));
            return Native.GSON.fromJson(library.take(out), Progress.class);
        }
    }

    /** Asks the job to stop; waiting for it then throws {@link ApeironException.Cancelled}. */
    public synchronized void cancel() {
        Native library = Native.library();
        handle.use(job -> library.run(library.jobCancel, job));
    }

    /**
     * Waits for the result, which can be asked for again. If the thread is interrupted, the job goes
     * on.
     */
    public T await() throws InterruptedException {
        for (long pause = 1; !poll(); pause = nextPause(pause)) {
            Thread.sleep(pause);
        }
        return outcome();
    }

    /** Waits at most {@code timeout} for the result; the job goes on when that passes. */
    public T await(Duration timeout) throws InterruptedException, TimeoutException {
        long end = System.nanoTime() + timeout.toNanos();
        for (long pause = 1; !poll(); pause = nextPause(pause)) {
            if (System.nanoTime() - end >= 0) {
                throw new TimeoutException("the job is still running");
            }
            Thread.sleep(pause);
        }
        return outcome();
    }

    /** Waits for the result and gives the progress about every {@code interval} meanwhile. */
    public T watch(Duration interval, Consumer<Progress> onProgress) throws InterruptedException {
        onProgress.accept(progress());
        long shown = System.nanoTime();
        for (long pause = 1; !poll(); pause = nextPause(pause)) {
            Thread.sleep(pause);
            if (System.nanoTime() - shown >= interval.toNanos()) {
                onProgress.accept(progress());
                shown = System.nanoTime();
            }
        }
        return outcome();
    }

    /** Releases the job; one that still runs is cancelled and waited for. */
    @Override
    public synchronized void close() {
        handle.close();
    }

    // Looks often at first, so that a short job is not made longer.
    private static long nextPause(long pause) {
        return Math.min(pause * 2, 50);
    }

    /** Whether the job ended. The library gives its result or error once, so it is kept. */
    private synchronized boolean poll() {
        if (done) {
            return true;
        }
        try (Arena arena = Arena.ofConfined()) {
            Native library = Native.library();
            MemorySegment out = arena.allocate(ADDRESS);
            handle.use(job -> {
                int code = (int) Native.invoke(library.jobWait, job, 0L, out);
                if (code == Native.PENDING) {
                    return;
                }
                done = true;
                try {
                    library.check(code);
                } catch (ApeironException e) {
                    error = e;
                }
            });
            if (done && error == null) {
                result = Native.GSON.fromJson(library.take(out), type);
            }
            return done;
        }
    }

    // Every long operation gives a value.
    @SuppressWarnings("NullAway")
    private synchronized T outcome() {
        if (error != null) {
            // A new one each time, so that it shows who asked.
            throw ApeironException.of(new ErrorInfo(error.code(), error.kind(), error.getMessage(), error.path()));
        }
        return result;
    }
}
