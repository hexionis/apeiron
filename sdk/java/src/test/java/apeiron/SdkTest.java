package apeiron;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import apeiron.Types.*;
import java.io.ByteArrayInputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeoutException;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

class SdkTest {
    @TempDir
    Path dir;

    private String source;
    private Repository repo;

    @BeforeEach
    void setUp() throws Exception {
        source = Files.createDirectory(dir.resolve("src")).toString();
        Files.writeString(dir.resolve("src/a.txt"), "hello");
        repo = Repository.init(dir.resolve("repo").toString());
    }

    @AfterEach
    void tearDown() {
        repo.close();
    }

    @Test
    void operationsGiveTheirResults() throws Exception {
        try (var job = repo.backup(new BackupOptions(source, "main"))) {
            BackupOutcome done = job.await();
            assertEquals(1, done.files());
            assertEquals(done, job.await());
            EntryInfo entry = repo.list(new ListRequest("main")).getFirst();
            assertEquals("a.txt", entry.name().toString());
            assertEquals(5, entry.size());
            assertEquals(Kind.FILE, entry.kind());
            assertEquals(List.of(), entry.tags());
            assertEquals(done.snapshot(), repo.log(new LogRequest("main").limit(1)).snapshots().getFirst().id());
            assertNull(repo.preview(new ListRequest("main").path("a.txt")));
            repo.deleteRef(new DeleteRefRequest("main", done.snapshot()));
        }
        assertEquals(List.of(), repo.refs());
        assertEquals(List.of(), Repository.plugins(new PluginDirRequest().dir(dir.toString())));
    }

    @Test
    void eachKindOfErrorHasAClass() {
        var missing = assertThrows(ApeironException.NotFound.class, () -> repo.resolve(new SpecRequest("main")));
        assertEquals(ErrorKind.NOT_FOUND, missing.kind());
        assertTrue(missing.code() > 0);
        assertFalse(missing.getMessage().isEmpty());
        var job = repo.backup(new BackupOptions(source + "-missing", "main"));
        assertThrows(ApeironException.NotFound.class, job::await);
        assertThrows(ApeironException.NotFound.class, job::await);
        job.close();
        job.close();
        assertThrows(ApeironException.InvalidInput.class, job::progress);
        repo.close();
        assertThrows(ApeironException.InvalidInput.class, repo::info);
    }

    @Test
    void jobsShowProgressAndStop() throws Exception {
        List<Progress> shown = new ArrayList<>();
        try (var job = repo.backup(new BackupOptions(source, "main"))) {
            assertEquals(1, job.watch(Duration.ofMillis(1), shown::add).files());
        }
        assertFalse(shown.isEmpty());
        shown.forEach(p -> assertNotNull(p.phase()));

        // The writer holds the repository, so the backup cannot end before it.
        try (var writer = repo.addFile(new AddFileOptions("other", "x"));
                var held = repo.backup(new BackupOptions(source, "main").reread(true))) {
            assertThrows(TimeoutException.class, () -> held.await(Duration.ofMillis(30)));
            held.cancel();
            writer.close();
            assertThrows(ApeironException.Cancelled.class, held::await);
        }
    }

    @Test
    void filesAreStreams() throws Exception {
        byte[] content = "0123456789abcdef".repeat(200_000).getBytes();
        try (var writer = repo.addFile(new AddFileOptions("main", "big.bin").folder("in"))) {
            new ByteArrayInputStream(content).transferTo(writer);
            writer.write('!');
            assertEquals(content.length + 1, writer.finish().size());
        }
        // Closed without finish, it stores nothing.
        try (var half = repo.addFile(new AddFileOptions("main", "half.bin").folder("in"))) {
            half.write('x');
        }
        try (var reader = repo.openFile(new ListRequest("main").path("in/big.bin"))) {
            assertEquals('0', reader.read());
            byte[] rest = reader.readAllBytes();
            assertEquals(content.length, rest.length);
            assertEquals('!', rest[rest.length - 1]);
            assertEquals(-1, reader.read());
        }
        var half = new ListRequest("main").path("in/half.bin");
        assertThrows(ApeironException.NotFound.class, () -> repo.openFile(half));
    }

    @Test
    void namesNeedNotBeText() {
        for (Name name : List.of(Name.of("plain"), Name.of("ğüş"), Name.of(new byte[] {(byte) 0xff, 0}))) {
            Name back = Native.GSON.fromJson(Native.GSON.toJson(name), Name.class);
            assertArrayEquals(name.bytes(), back.bytes());
        }
    }

    // Each thread gets its own error, virtual ones too.
    @Test
    void manyThreads() throws Exception {
        try (var job = repo.backup(new BackupOptions(source, "main"));
                var threads = Executors.newVirtualThreadPerTaskExecutor()) {
            job.await();
            List<Future<?>> all = new ArrayList<>();
            for (int i = 0; i < 1000; i++) {
                boolean there = i % 2 == 0;
                all.add(threads.submit(() -> {
                    if (there) {
                        repo.resolve(new SpecRequest("main"));
                    } else {
                        assertThrows(ApeironException.NotFound.class, () -> repo.resolve(new SpecRequest("missing")));
                    }
                }));
            }
            for (Future<?> one : all) {
                one.get();
            }
        }
    }
}
