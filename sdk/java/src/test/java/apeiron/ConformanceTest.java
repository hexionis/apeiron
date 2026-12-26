package apeiron;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonNull;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.MethodSource;

/** The shared scenarios (docs/SDK.md §6). */
class ConformanceTest {
    // Maven runs the tests in the folder of its pom.xml.
    private static final Path SCENARIOS = Path.of("../conformance");

    @TempDir
    Path tmp;

    private Repository repo;

    static List<String> scenarios() throws Exception {
        try (var files = Files.list(SCENARIOS)) {
            return files.map(f -> f.getFileName().toString()).filter(n -> n.endsWith(".json")).sorted().toList();
        }
    }

    @AfterEach
    void close() {
        use(null);
    }

    private void use(Repository next) {
        if (repo != null) {
            repo.close();
        }
        repo = next;
    }

    @Test
    void thereAreScenarios() throws Exception {
        assertTrue(scenarios().size() >= 4);
    }

    @ParameterizedTest
    @MethodSource("scenarios")
    void holds(String file) throws Exception {
        String quoted = Native.GSON.toJson(tmp.toString());
        String text = Files.readString(SCENARIOS.resolve(file))
                .replace("$TMP", quoted.substring(1, quoted.length() - 1));
        for (JsonElement element : JsonParser.parseString(text).getAsJsonObject().getAsJsonArray("steps")) {
            JsonObject step = element.getAsJsonObject();
            JsonElement result;
            try {
                result = run(step);
            } catch (ApeironException e) {
                assertEquals(step.get("error"), Native.GSON.toJsonTree(e.kind()), step + ": " + e.getMessage());
                continue;
            }
            assertFalse(step.has("error"), step + ": expected an error");
            if (step.has("expect")) {
                assertTrue(has(result, step.get("expect")), step + "\ngot " + result);
            }
        }
    }

    private JsonElement run(JsonObject step) throws Exception {
        String password = step.has("password") ? step.get("password").getAsString() : null;
        String kind = step.keySet().stream()
                .filter(List.of("write", "remove", "read", "init", "open", "call", "start")::contains)
                .findFirst()
                .orElseThrow();
        String name = step.get(kind).getAsString();
        Path path = tmp.resolve(name);
        switch (kind) {
            case "write" -> {
                Files.createDirectories(path.getParent());
                Files.writeString(path, step.get("text").getAsString());
            }
            case "remove" -> Files.delete(path);
            case "read" -> assertEquals(step.get("text").getAsString(), Files.readString(path));
            case "init" -> {
                if (password == null) {
                    use(Repository.init(path.toString()));
                } else {
                    var made = Repository.initEncrypted(path.toString(), password);
                    assertFalse(made.recoveryKey().isEmpty());
                    use(made.repository());
                }
            }
            case "open" -> use(password == null
                    ? Repository.open(path.toString())
                    : Repository.open(path.toString(), password));
            case "call" -> {
                return repo.call(name, step.get("request"));
            }
            default -> {
                try (var job = repo.start(name, step.get("request"))) {
                    return job.await();
                }
            }
        }
        return JsonNull.INSTANCE;
    }

    /**
     * Whether {@code got} has everything in {@code want}: objects by key, lists element by element with
     * the same length, other values by equality.
     */
    private static boolean has(JsonElement got, JsonElement want) {
        if (want instanceof JsonObject object) {
            return got instanceof JsonObject g
                    && object.entrySet().stream().allMatch(e -> g.has(e.getKey()) && has(g.get(e.getKey()), e.getValue()));
        }
        if (want instanceof JsonArray array) {
            if (!(got instanceof JsonArray g) || g.size() != array.size()) {
                return false;
            }
            for (int i = 0; i < array.size(); i++) {
                if (!has(g.get(i), array.get(i))) {
                    return false;
                }
            }
            return true;
        }
        return want.equals(got);
    }
}
