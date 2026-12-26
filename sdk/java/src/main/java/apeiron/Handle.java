package apeiron;

import apeiron.Types.ErrorKind;
import java.lang.foreign.MemorySegment;
import java.lang.invoke.MethodHandle;
import java.util.concurrent.locks.Lock;
import java.util.concurrent.locks.ReentrantReadWriteLock;
import java.util.function.Consumer;
import org.jspecify.annotations.NullMarked;

/** Something of the library that is freed once, after the calls that use it. */
@NullMarked
final class Handle {
    private final String what;
    private final MethodHandle free;
    private final ReentrantReadWriteLock lock = new ReentrantReadWriteLock();
    private MemorySegment address;

    Handle(String what, MethodHandle free, MemorySegment address) {
        this.what = what;
        this.free = free;
        this.address = address;
    }

    void use(Consumer<MemorySegment> action) {
        Lock used = lock.readLock();
        used.lock();
        try {
            if (address.address() == 0) {
                throw Native.error(ErrorKind.INVALID_INPUT, 4, "the " + what + " is closed");
            }
            action.accept(address);
        } finally {
            used.unlock();
        }
    }

    void close() {
        lock.writeLock().lock();
        try {
            if (address.address() != 0) {
                Native.invoke(free, address);
                address = MemorySegment.NULL;
            }
        } finally {
            lock.writeLock().unlock();
        }
    }
}
